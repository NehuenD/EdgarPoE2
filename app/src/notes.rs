//! The in-game notes overlay.
//!
//! One personally-owned text file, autosaved. The overlay window is a normal
//! interactive window (not click-through), because a note you cannot type into is
//! not a note.

use std::path::PathBuf;

use anyhow::Result;

use crate::config::write_atomic;
use crate::paths;

fn path() -> PathBuf {
    paths::app_dir().join("notes.txt")
}

/// Load the saved note.
///
/// `Some` is the note (empty when there is no file yet); `None` means the file exists but
/// could not be decoded — a sharing violation or a non-UTF-8 byte. The difference matters:
/// an unreadable note must never be written back as an empty one, because the file on disk
/// is the only copy.
pub fn load() -> Option<String> {
    match std::fs::read_to_string(path()) {
        Ok(text) => Some(
            // A saved note should never carry a stray BOM into the editor.
            text.trim_start_matches('\u{feff}').to_string(),
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Some(String::new()),
        Err(_) => None,
    }
}

pub fn save(text: &str) -> Result<()> {
    write_atomic(&path(), text)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckItem {
    pub line_index: usize,
    pub checked: bool,
    pub label: String,
}

/// Extract `- [ ]` / `- [x]` / `* [ ]` / `* [x]` checklist lines from `text`.
pub fn parse_checklist(text: &str) -> Vec<CheckItem> {
    let mut out = Vec::new();
    for (idx, line) in text.lines().enumerate() {
        let trimmed = line.trim_start();
        let rest = if let Some(r) = trimmed.strip_prefix("- ") {
            r
        } else if let Some(r) = trimmed.strip_prefix("* ") {
            r
        } else {
            continue;
        };
        if let Some(label) = rest.strip_prefix("[ ] ") {
            out.push(CheckItem {
                line_index: idx,
                checked: false,
                label: label.to_string(),
            });
        } else if let Some(label) = rest
            .strip_prefix("[x] ")
            .or_else(|| rest.strip_prefix("[X] "))
        {
            out.push(CheckItem {
                line_index: idx,
                checked: true,
                label: label.to_string(),
            });
        }
    }
    out
}

/// Toggle `[ ]` <-> `[x]` on `line_index`, preserving all other lines and line endings.
pub fn toggle_check_line(text: &str, line_index: usize) -> String {
    let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let trailing_eol = text.ends_with('\n');
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    if let Some(line) = lines.get_mut(line_index) {
        if let Some(pos) = line.find("[ ] ") {
            line.replace_range(pos..pos + 3, "[x]");
        } else if let Some(pos) = line.find("[x] ").or_else(|| line.find("[X] ")) {
            line.replace_range(pos..pos + 3, "[ ]");
        }
    }
    let mut out = lines.join(eol);
    if trailing_eol && !out.is_empty() {
        out.push_str(eol);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// The tests below share one notes file, so they take turns rather than one test's
    /// restore landing between another's write and its read.
    static TURN: Mutex<()> = Mutex::new(());

    fn solo() -> std::sync::MutexGuard<'static, ()> {
        TURN.lock().unwrap_or_else(|e| e.into_inner())
    }

    #[test]
    fn save_and_load_round_trip() {
        let _turn = solo();
        // Uses the real app dir; restore whatever bytes were there.
        let p = path();
        let backup = std::fs::read(&p).ok();
        let marker = format!("notes-test-{}", std::process::id());
        save(&marker).unwrap();
        assert_eq!(load().as_deref(), Some(marker.as_str()));
        put_back(&p, backup);
    }

    #[test]
    fn missing_file_reads_as_empty() {
        let _turn = solo();
        let p = path();
        let backup = std::fs::read(&p).ok();
        std::fs::remove_file(&p).ok();
        assert_eq!(load().as_deref(), Some(""));
        put_back(&p, backup);
    }

    #[test]
    fn an_unreadable_note_is_not_an_empty_one() {
        let _turn = solo();
        let p = path();
        let backup = std::fs::read(&p).ok();
        // Not valid UTF-8: `read_to_string` reports this the same way it reports a locked
        // file, and both used to collapse into "" — which the next save wrote back over it.
        std::fs::write(&p, &[0xffu8, 0xfe, 0x00, 0x41]).unwrap();
        assert_eq!(load(), None, "a corrupt note must not read as empty");
        put_back(&p, backup);
    }

    /// Restore the file's exact bytes (or its absence) after a test wrote to it.
    fn put_back(p: &std::path::Path, backup: Option<Vec<u8>>) {
        match backup {
            Some(bytes) => {
                let _ = std::fs::write(p, bytes);
            }
            None => {
                let _ = std::fs::remove_file(p);
            }
        }
    }

    #[test]
    fn checklist_parses_and_toggles_preserving_crlf() {
        let raw = "# Act 1\r\n- [ ] Mud Burrow\r\n* [x] Clearfell\r\nPlain note\r\n";
        let items = parse_checklist(raw);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0], CheckItem { line_index: 1, checked: false, label: "Mud Burrow".into() });
        assert_eq!(items[1], CheckItem { line_index: 2, checked: true, label: "Clearfell".into() });

        let toggled = toggle_check_line(raw, 1);
        assert!(toggled.contains("- [x] Mud Burrow\r\n"));
        assert!(toggled.contains("* [x] Clearfell\r\n"));
        let back = toggle_check_line(&toggled, 1);
        assert_eq!(back, raw);
    }
}
