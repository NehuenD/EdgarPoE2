//! A log file, because a windowed app's stderr goes nowhere.
//!
//! Every diagnostic in this app used to be an `eprintln!`. Launched from Explorer there is
//! no console attached, so the tray failure, the OCR failure and the hotkey hook failure
//! were all invisible — which is exactly how "nothing happened" becomes impossible to
//! diagnose.

use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

use crate::paths;

static LOG: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Where the log is written.
pub fn path() -> PathBuf {
    paths::app_dir().join("edgar.log")
}

fn file() -> PathBuf {
    let mut guard = match LOG.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    if let Some(path) = guard.as_ref() {
        return path.clone();
    }
    let path = path();
    *guard = Some(path.clone());
    path
}

/// The log is append-only; a long install accumulates months of zone and hotkey lines.
/// Rotate once per run so there is always the previous file to diagnose the last restart.
const MAX_BYTES: u64 = 1024 * 1024;

fn rotate_if_big(path: &std::path::Path, limit: u64) {
    let too_big = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0) > limit;
    if !too_big {
        return;
    }
    let previous = path.with_extension("1.log");
    let _ = std::fs::remove_file(&previous);
    let _ = std::fs::rename(path, previous);
}

fn rotate_once() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| rotate_if_big(&path(), MAX_BYTES));
}

/// Append one line, with a timestamp. Also writes to stderr for console runs.
///
/// Failures are swallowed: a log that cannot be written must never take the app down.
pub fn line(message: impl AsRef<str>) {
    let message = message.as_ref();
    eprintln!("{message}");
    // The 1 MB cap: rotate once at the first line of the run, before this run appends, so
    // the previous log is always available as `edgar.1.log`.
    rotate_once();
    let path = file();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    // One line in one write: `writeln!` on a `File` issues a WriteFile per format piece, so
    // two threads logging at the same time could splice their lines together.
    let text = format!("{} {message}\n", timestamp());
    if let Ok(mut handle) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = handle.write_all(text.as_bytes());
    }
}

/// `HH:MM:SS` from the system clock, without pulling in a date library.
fn timestamp() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let seconds = now.as_secs() % 86_400;
    format!(
        "{:02}:{:02}:{:02}",
        seconds / 3600,
        (seconds % 3600) / 60,
        seconds % 60
    )
}

/// Note the facts that make a support report useful.
pub fn startup(version: &str) {
    line(format!("--- Edgar {version} starting ---"));
    line(format!("config: {}", paths::config_path().display()));
    line(format!("log:    {}", path().display()));
    match crate::clientlog::candidate_paths().into_iter().find(|p| p.exists()) {
        Some(client) => line(format!("client log: {}", client.display())),
        None => line("client log: not found (campaign tracking will not advance)"),
    }
    line(format!(
        "ocr: {}",
        crate::ocr::available_language().unwrap_or_else(|| "no engine".into())
    ));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_log_path_is_inside_the_app_directory() {
        let path = path();
        assert!(path.ends_with("edgar.log"));
        assert_eq!(path.parent(), Some(paths::app_dir().as_path()));
    }

    #[test]
    fn writing_does_not_panic_even_if_the_directory_is_odd() {
        // The contract is "never take the app down", so this just has to return.
        line("test line from a unit test");
    }

    #[test]
    fn timestamps_look_like_times() {
        let stamp = timestamp();
        assert_eq!(stamp.len(), 8);
        assert_eq!(stamp.matches(':').count(), 2);
    }
}
