//! The user's own guide library.
//!
//! Guides are third-party writing, so the app never bundles any: you drop your own
//! Markdown into the guides folder and this module indexes and reads it.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{OnceLock, RwLock};

use crate::paths;

/// Where the user's guides live.
pub fn guides_dir() -> PathBuf {
    let dir = paths::app_dir().join("guides");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

#[derive(Debug, Clone)]
pub struct Guide {
    /// File stem, stable across imports — used as the key.
    pub key: String,
    pub title: String,
    #[allow(dead_code)] // shown once the list gets a detail column
    pub bytes: usize,
    pub language: Language,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    English,
    Other,
}

impl Language {
    pub fn label(self) -> &'static str {
        match self {
            Language::English => "EN",
            Language::Other => "?",
        }
    }
}

/// How many opening lines of a guide can hold its first heading. The guides put the title
/// on the first or second line; twenty is the window `title_of` has always used.
const HEADING_SCAN_LINES: usize = 20;

/// How much of a matching line a library row shows. A guide can hold a whole paragraph on
/// one line, and the row is 360 points wide, so a snippet is a hint, not the paragraph.
const SNIPPET_CHARS: usize = 120;

/// The guide index, shared by every window in the process.
///
/// `OnceLock` gives one initialisation per process; the lock inside it is only there so
/// [`invalidate`] can empty the slot after an import. A bare `OnceLock<Vec<Guide>>` cannot
/// be reset without unique access, and the importer only holds a shared reference.
static GUIDE_INDEX: OnceLock<RwLock<Option<Vec<Guide>>>> = OnceLock::new();

/// Bumped whenever the index is dropped, so views holding a cached search can tell that
/// the library they searched is not the library any more.
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// The cached index, or the empty slot the first [`list`] fills.
fn index_cell() -> &'static RwLock<Option<Vec<Guide>>> {
    GUIDE_INDEX.get_or_init(|| RwLock::new(None))
}

/// Every guide already in the folder, ordered by title.
///
/// The index is built once per process and cloned out. `State::new` runs for every window —
/// thirteen at startup — and each call used to walk the folder and open every guide, so the
/// same 771 KB of Markdown was read thirteen times before the first frame.
///
/// Only metadata is kept: title, language and size. A guide's text is never cached; the
/// reader reads the one guide on screen, and a body search reads only the files it opens.
pub fn list() -> Vec<Guide> {
    let index = index_cell();
    let cached = {
        let guard = index.read().unwrap_or_else(|e| e.into_inner());
        guard.as_ref().cloned()
    };
    if let Some(guides) = cached {
        return guides;
    }
    // Built outside the write lock: two windows racing on the first call each pay for a
    // build, but only one's result is stored and both see the same folder.
    let fresh = build_index();
    let mut guard = index.write().unwrap_or_else(|e| e.into_inner());
    guard.get_or_insert(fresh).clone()
}

/// Drop the cached index so the next [`list`] sees files added since it was built.
///
/// A rescan calls this; guides are otherwise only picked up when the app starts.
pub fn invalidate() {
    if let Some(index) = GUIDE_INDEX.get() {
        *index.write().unwrap_or_else(|e| e.into_inner()) = None;
    }
    GENERATION.fetch_add(1, Ordering::Relaxed);
}

/// How many times the index has been dropped. A view that caches a search result compares
/// this before reusing it.
pub fn generation() -> u64 {
    GENERATION.load(Ordering::Relaxed)
}

/// Read the folder into fresh guide metadata.
fn build_index() -> Vec<Guide> {
    let Ok(entries) = std::fs::read_dir(guides_dir()) else {
        return Vec::new();
    };
    let mut guides: Vec<Guide> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if !path.is_file() || !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("md")) {
                return None;
            }
            let key = path.file_stem()?.to_string_lossy().to_string();
            let bytes = entry.metadata().ok().map(|m| m.len() as usize).unwrap_or(0);
            Some(Guide {
                title: title_from_file(&path, &key),
                language: language_of(&key),
                key,
                bytes,
            })
        })
        .collect();
    guides.sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase()));
    guides
}

/// A guide's title, read from the head of its file and then dropped.
///
/// The reader stops at the first heading or [`HEADING_SCAN_LINES`], whichever comes first,
/// so the index never loads a whole guide: a title is all it keeps.
fn title_from_file(path: &Path, key: &str) -> String {
    let Ok(file) = std::fs::File::open(path) else {
        return title_of("", key);
    };
    let mut head = String::new();
    for line in BufReader::new(file).lines().take(HEADING_SCAN_LINES) {
        let Ok(line) = line else { break };
        let heading = heading_text(&line).is_some();
        head.push_str(&line);
        head.push('\n');
        if heading {
            break;
        }
    }
    title_of(&head, key)
}

/// Whether `key` names one file in the guides folder rather than a path.
///
/// Keys come from `state.json` (the last selection) as well as from the index, so a value
/// like `..\..\notes` or an absolute path must never be joined onto the folder: it would
/// read any `*.md` file on the disk. One plain component is the whole contract.
pub fn valid_key(key: &str) -> bool {
    // Both separators, whatever the host: the guide folder is the only place a key may
    // reach, and a key that parses as a path must never be joined onto it.
    if key.contains(['/', '\\']) {
        return false;
    }
    let mut parts = Path::new(key).components();
    matches!(parts.next(), Some(std::path::Component::Normal(_))) && parts.next().is_none()
}

pub fn read(key: &str) -> Option<String> {
    if !valid_key(key) {
        return None;
    }
    std::fs::read_to_string(guides_dir().join(format!("{key}.md"))).ok()
}

/// The first line of `text` that contains `needle`, ignoring case.
///
/// Returns the 1-based line number and the trimmed line, so the library can show where a
/// match is. A `needle` holding a line break never matches: no single line contains it.
pub fn find_in_text(text: &str, needle: &str) -> Option<(usize, String)> {
    let needle = needle.trim();
    if needle.is_empty() {
        return None;
    }
    let needle = needle.to_lowercase();
    text.lines()
        .enumerate()
        .find(|(_, line)| line.to_lowercase().contains(&needle))
        .map(|(index, line)| (index + 1, snippet(line)))
}

/// A line cut to [`SNIPPET_CHARS`] characters, ending in an ellipsis when there was more.
///
/// The cut is by `char`, never by byte, so a snippet with non-ASCII text cannot end halfway
/// through a multi-byte character.
fn snippet(line: &str) -> String {
    let line = line.trim();
    if line.chars().count() <= SNIPPET_CHARS {
        return line.to_string();
    }
    let mut out: String = line.chars().take(SNIPPET_CHARS - 1).collect();
    out.push('…');
    out
}

/// The first Markdown heading, else a prettified file stem.
fn title_of(text: &str, key: &str) -> String {
    for line in text.lines().take(HEADING_SCAN_LINES) {
        if let Some(heading) = heading_text(line) {
            return heading;
        }
    }
    key.replace(['_', '-'], " ")
}

/// A heading line's text: `## Farming` -> `Farming`; `None` for any other line.
fn heading_text(line: &str) -> Option<String> {
    let heading = line.trim().strip_prefix('#')?;
    let heading = heading.trim_start_matches('#').trim();
    (!heading.is_empty()).then(|| heading.to_string())
}

fn language_of(key: &str) -> Language {
    if key.is_ascii() {
        Language::English
    } else {
        Language::Other
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// The tests below share one guides folder and one process-wide index, so they take
    /// turns rather than racing each other for the cache.
    static TURN: Mutex<()> = Mutex::new(());

    fn solo() -> std::sync::MutexGuard<'static, ()> {
        TURN.lock().unwrap_or_else(|e| e.into_inner())
    }

    #[test]
    fn titles_come_from_the_first_heading() {
        assert_eq!(title_of("# Farming Delirium\n\nbody\n", "farming_delirium"), "Farming Delirium");
        assert_eq!(title_of("no heading here\n", "farming_delirium"), "farming delirium");
    }

    #[test]
    fn languages_distinguish_ascii_from_non_ascii() {
        assert_eq!(language_of("atlas_endgame_atlas_progression"), Language::English);
        assert_eq!(language_of("guia_español"), Language::Other);
    }

    #[test]
    fn a_guide_key_names_one_file_in_the_folder() {
        assert!(valid_key("atlas_endgame_atlas_progression"));
        assert!(valid_key("atlas_endgame.notes"));
        assert!(valid_key("poe..notes"), "dots inside a name are still one component");

        assert!(!valid_key(""), "an empty key has no file to read");
        assert!(!valid_key(".."), "the parent directory is not a guide");
        assert!(!valid_key("../secrets"));
        assert!(!valid_key("..\\secrets"));
        assert!(!valid_key("sub/dir"), "a nested path leaves the folder");
        assert!(!valid_key("sub\\dir"));
        assert!(!valid_key("/etc/passwd"), "an absolute path is not a key");
        assert!(!valid_key("C:\\Windows\\win.ini"));
        assert_eq!(read("../secrets"), None, "the reader refuses a path, not just the UI");
    }

    #[test]
    fn a_search_finds_the_first_matching_line_ignoring_case() {
        let text = "# Farming\n\nAlpha line\nbeta GAMMA ray\ngamma again\n";
        assert_eq!(
            find_in_text(text, "gamma"),
            Some((4, "beta GAMMA ray".to_string())),
            "the first matching line, numbered from one"
        );
        assert_eq!(find_in_text(text, "FARMING").map(|(line, _)| line), Some(1));
        assert_eq!(find_in_text(text, "delirium"), None);
        assert_eq!(find_in_text(text, "   "), None, "whitespace is not a search");
    }

    #[test]
    fn a_search_does_not_span_lines() {
        // Both words are in the guide, but never on one line.
        assert_eq!(find_in_text("Alpha\nbeta\n", "Alpha\nbeta"), None);
    }

    #[test]
    fn a_long_matching_line_is_cut_on_a_character_boundary() {
        // Two bytes per letter: a byte-wise cut would slice an `é` in half.
        let line = "é".repeat(300);
        let (_, snippet) = find_in_text(&line, "é").expect("matches");
        assert_eq!(snippet.chars().count(), SNIPPET_CHARS);
        let body = snippet.strip_suffix('…').expect("a cut line ends in an ellipsis");
        assert!(line.starts_with(body), "the cut falls between characters");
        assert_eq!(body.chars().count(), SNIPPET_CHARS - 1);

        let mixed = format!("{}{}", "a".repeat(118), "é".repeat(50));
        let (_, snippet) = find_in_text(&mixed, "a").expect("matches");
        let body = snippet.strip_suffix('…').expect("a cut line ends in an ellipsis");
        assert!(mixed.starts_with(body));
        assert_eq!(body.chars().last(), Some('é'), "the last kept character is whole");
    }

    #[test]
    fn the_index_is_built_once_and_invalidate_sees_new_files() {
        let _turn = solo();
        let probe = guides_dir().join("zz_cache_probe.md");
        let headingless = guides_dir().join("zz_cache_probe_no_heading.md");
        let _ = std::fs::remove_file(&probe);
        let _ = std::fs::remove_file(&headingless);
        invalidate();

        let first = list();
        assert!(!first.iter().any(|g| g.key == "zz_cache_probe"), "clean start");

        // Written after the index was built, so the cached answer must not see them.
        std::fs::write(&probe, "# Cache Probe\n\nbody\n").unwrap();
        std::fs::write(&headingless, "no heading in this guide\n").unwrap();
        let second = list();
        assert_eq!(titles(&first), titles(&second), "the second call serves the same titles");
        assert!(!second.iter().any(|g| g.key == "zz_cache_probe"), "still the cached index");

        // This is what a rescan does, and what lets the newly added guides appear.
        invalidate();
        let third = list();
        assert_eq!(
            third.iter().find(|g| g.key == "zz_cache_probe").map(|g| g.title.as_str()),
            Some("Cache Probe"),
            "the written guide appears after invalidate"
        );
        assert_eq!(
            third
                .iter()
                .find(|g| g.key == "zz_cache_probe_no_heading")
                .map(|g| g.title.as_str()),
            Some("zz cache probe no heading"),
            "a guide without a heading still falls back to its file stem"
        );

        let _ = std::fs::remove_file(&probe);
        let _ = std::fs::remove_file(&headingless);
        invalidate();
    }

    /// Titles in order, to compare two index snapshots.
    fn titles(guides: &[Guide]) -> Vec<String> {
        guides.iter().map(|guide| guide.title.clone()).collect()
    }
}
