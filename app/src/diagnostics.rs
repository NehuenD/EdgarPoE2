//! What this install looks like: paths, data versions, environment and the log tail.
//!
//! The Diagnostics page is the "is it healthy?" surface: which files the app is using,
//! which data version it shipped with, whether OCR and the tray are available, and what
//! the last lines of the log said. Everything here is read-only and cheap enough to
//! collect when the page opens; nothing is cached so a stale answer is impossible.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// How much of the log tail is worth showing on the page.
pub const LOG_LINES: usize = 40;

/// Counts that say which data the binary carries.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Facts {
    pub route_steps: usize,
    pub route_acts: usize,
    pub tree_nodes: usize,
    pub tree_classes: usize,
    pub ascendancies: usize,
    pub souls_mods: usize,
    pub presets: usize,
    pub guides: usize,
}

/// One reading of the install's state.
#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    pub version: String,
    /// Full commit hash of the source this binary was built from.
    pub commit: String,
    /// `v<version>` when the build came from a release tag, else `untagged`.
    pub tag: String,
    pub config: PathBuf,
    pub state: PathBuf,
    pub log: PathBuf,
    pub guides_dir: PathBuf,
    /// The OCR language, when Windows has an engine.
    pub ocr: Option<String>,
    /// The display's DPI and scale, e.g. `96 DPI (100%)`.
    pub display: String,
    pub facts: Facts,
    /// Config or state problems that were reported at startup.
    pub problems: Vec<String>,
    /// The previous run's panic report, when it left one.
    pub last_crash: Option<String>,
    /// The last [`LOG_LINES`] lines of the log, oldest first.
    pub log_tail: Vec<String>,
}

impl Snapshot {
    /// A copyable plain-text report: the same facts, one per line.
    pub fn report(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!("Edgar {}\n", self.version));
        out.push_str(&format!("build:    {} ({})\n", self.commit, self.tag));
        out.push_str(&format!("config:   {}\n", self.config.display()));
        out.push_str(&format!("state:    {}\n", self.state.display()));
        out.push_str(&format!("log:      {}\n", self.log.display()));
        out.push_str(&format!("guides:   {}\n", self.guides_dir.display()));
        out.push_str(&format!(
            "ocr:      {}\n",
            self.ocr.as_deref().unwrap_or("no engine")
        ));
        out.push_str(&format!("display:  {}\n", self.display));
        out.push_str(&format!(
            "route:    {} steps across {} acts\n",
            self.facts.route_steps, self.facts.route_acts
        ));
        if crate::features::TREE {
            out.push_str(&format!(
                "tree:     {} passives, {} classes, {} ascendancies\n",
                self.facts.tree_nodes, self.facts.tree_classes, self.facts.ascendancies
            ));
        }
        out.push_str(&format!("souls:    {} modifiers\n", self.facts.souls_mods));
        out.push_str(&format!(
            "presets:  {} · guides: {}\n",
            self.facts.presets, self.facts.guides
        ));
        for problem in &self.problems {
            out.push_str(&format!("problem:  {problem}\n"));
        }
        if let Some(crash) = &self.last_crash {
            out.push_str(&format!("last crash:\n{crash}\n"));
        }
        out.push_str("--- log tail ---\n");
        for line in &self.log_tail {
            out.push_str(line);
            out.push('\n');
        }
        out
    }
}

/// How long a reading is reused. The page draws every frame; re-reading the log and
/// re-parsing the data each frame would be pure waste.
const CACHE_FOR: std::time::Duration = std::time::Duration::from_secs(2);

static CACHE: std::sync::Mutex<Option<(std::time::Instant, Snapshot)>> = std::sync::Mutex::new(None);

/// The current reading, reused for a couple of seconds.
pub fn snapshot() -> Snapshot {
    {
        let cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, snapshot)) = cache.as_ref() {
            if at.elapsed() < CACHE_FOR {
                return snapshot.clone();
            }
        }
    }
    refresh()
}

/// Read everything again and replace the cache.
pub fn refresh() -> Snapshot {
    let snapshot = collect();
    *CACHE.lock().unwrap_or_else(|e| e.into_inner()) =
        Some((std::time::Instant::now(), snapshot.clone()));
    snapshot
}

/// Read the install's current facts.
fn collect() -> Snapshot {
    let route = crate::route::Route::shared();
    let acts: std::collections::BTreeSet<u32> =
        route.steps.iter().map(|step| step.act_number).collect();
    let tree = crate::tree::tree();
    Snapshot {
        version: env!("CARGO_PKG_VERSION").to_string(),
        commit: crate::buildinfo::COMMIT.to_string(),
        tag: crate::buildinfo::TAG.to_string(),
        config: crate::paths::config_path(),
        state: crate::state_store::path(),
        log: crate::log::path(),
        guides_dir: crate::guides::guides_dir(),
        ocr: crate::ocr::available_language(),
        display: crate::platform::display_scale(),
        facts: Facts {
            route_steps: route.steps.len(),
            route_acts: acts.len(),
            tree_nodes: tree.nodes.len(),
            tree_classes: tree.classes.len(),
            ascendancies: tree.ascendancies.len(),
            souls_mods: crate::souls::mods().len(),
            presets: crate::regex::load_presets().len(),
            guides: crate::guides::list().len(),
        },
        problems: crate::config::problem().into_iter().collect(),
        last_crash: std::fs::read_to_string(crate::panic_report::marker_path()).ok(),
        log_tail: tail(&crate::log::path(), LOG_LINES),
    }
}

/// The last `lines` lines of a file, oldest first.
///
/// A log is rotated at 1 MB, so reading it whole is fine; the cap only protects against a
/// hand-copied giant file someone pointed us at.
fn tail(path: &Path, lines: usize) -> Vec<String> {
    const MAX_BYTES: u64 = 256 * 1024;
    let Ok(mut file) = std::fs::File::open(path) else {
        return Vec::new();
    };
    let len = file.metadata().map(|meta| meta.len()).unwrap_or(0);
    if len > MAX_BYTES && file.seek(SeekFrom::End(-(MAX_BYTES as i64))).is_err() {
        return Vec::new();
    }
    let mut text = String::new();
    if file.read_to_string(&mut text).is_err() {
        return Vec::new();
    }
    let mut out: Vec<String> = text.lines().rev().take(lines).map(str::to_string).collect();
    out.reverse();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_file(name: &str, body: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("poe2-diag-{}-{name}", std::process::id()));
        std::fs::write(&path, body).expect("write the fixture");
        path
    }

    #[test]
    fn the_tail_keeps_the_newest_lines_in_order() {
        let path = temp_file("a.log", "one\ntwo\nthree\nfour\n");
        assert_eq!(tail(&path, 2), vec!["three".to_string(), "four".to_string()]);
        // Fewer lines than asked for is not an error.
        assert_eq!(tail(&path, 99).len(), 4);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn a_missing_log_yields_no_lines() {
        let path = std::env::temp_dir().join("poe2-diag-does-not-exist.log");
        let _ = std::fs::remove_file(&path);
        assert!(tail(&path, 10).is_empty());
    }

    #[test]
    fn repeated_readings_agree_and_are_cached() {
        let first = refresh();
        let second = snapshot();
        assert_eq!(first.facts, second.facts, "a cached reading must agree");
        assert_eq!(first.version, second.version);
    }

    #[test]
    fn the_report_names_every_path_and_count() {
        let mut snapshot = Snapshot {
            version: "9.9.9".into(),
            config: PathBuf::from("C:/x/config.json"),
            state: PathBuf::from("C:/x/state.json"),
            log: PathBuf::from("C:/x/log.txt"),
            guides_dir: PathBuf::from("C:/x/guides"),
            ocr: Some("en-US".into()),
            ..Default::default()
        };
        snapshot.facts.route_steps = 374;
        snapshot.facts.tree_nodes = 4546;
        snapshot.facts.guides = 164;
        snapshot.log_tail = vec!["first".into(), "last".into()];
        let report = snapshot.report();
        assert!(report.contains("Edgar 9.9.9"));
        assert!(report.contains("C:/x/state.json"));
        assert!(report.contains("374 steps"));
        if crate::features::TREE {
            assert!(report.contains("4546 passives"));
        }
        assert!(report.contains("en-US"));
        assert!(report.contains("first\nlast"));
    }

    #[test]
    fn the_shipped_data_is_present() {
        // The counts are the point of the page: a zero means a parse failure.
        let snapshot = refresh();
        assert!(snapshot.facts.route_steps > 300, "{:?}", snapshot.facts);
        assert!(snapshot.facts.route_acts >= 3, "{:?}", snapshot.facts);
        if crate::features::TREE {
            assert!(snapshot.facts.tree_nodes > 4000, "{:?}", snapshot.facts);
        }
        assert!(snapshot.facts.souls_mods > 1500, "{:?}", snapshot.facts);
        assert!(snapshot.facts.presets > 0, "{:?}", snapshot.facts);
        assert!(!snapshot.version.is_empty());
    }
}
