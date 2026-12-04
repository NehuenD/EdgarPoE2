//! Where the app keeps its files.
//!
//! Everything writable lives under `%APPDATA%\Edgar`. Bundled read-only
//! data (campaign routes) sits next to the executable in `data/`, and falls back
//! to the build-time source tree during development.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub const APP_DIR: &str = "Edgar";

static APP_DIR_PATH: OnceLock<PathBuf> = OnceLock::new();

/// The writable app directory.
///
/// Preference order:
/// 1. `%APPDATA%\Edgar` — the normal case.
/// 2. `<exe dir>\Edgar` — portable mode, and the fallback when AppData is
///    not writable (locked-down machines, sandboxes, roaming-profile policies).
/// 3. `<temp>\Edgar` — last resort, never fails.
///
/// A directory only counts if we can actually create a file in it: a read-only or
/// missing directory would silently lose settings.
pub fn app_dir() -> PathBuf {
    APP_DIR_PATH
        .get_or_init(|| {
            let mut candidates: Vec<PathBuf> = Vec::new();
            if let Ok(base) = std::env::var("APPDATA") {
                candidates.push(PathBuf::from(base).join(APP_DIR));
            }
            if let Ok(exe) = std::env::current_exe() {
                if let Some(dir) = exe.parent() {
                    candidates.push(dir.join(APP_DIR));
                }
            }
            candidates.push(std::env::temp_dir().join(APP_DIR));

            for dir in candidates {
                if is_writable_dir(&dir) {
                    return dir;
                }
            }
            // Unreachable in practice: the temp dir almost always works.
            std::env::temp_dir().join(APP_DIR)
        })
        .clone()
}

/// True when `dir` exists (or can be created) and we can write a file into it.
fn is_writable_dir(dir: &Path) -> bool {
    if std::fs::create_dir_all(dir).is_err() {
        return false;
    }
    let probe = dir.join(format!(".write-probe-{}.tmp", std::process::id()));
    let ok = std::fs::write(&probe, b"x").is_ok();
    let _ = std::fs::remove_file(&probe);
    ok
}

pub fn config_path() -> PathBuf {
    app_dir().join("config.json")
}

#[allow(dead_code)] // used once presets/cache/logs land
pub fn presets_path() -> PathBuf {
    app_dir().join("presets.json")
}

#[allow(dead_code)] // used once presets/cache/logs land
pub fn cache_dir() -> PathBuf {
    let dir = app_dir().join("cache");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

#[allow(dead_code)] // used once presets/cache/logs land
pub fn log_dir() -> PathBuf {
    let dir = app_dir().join("logs");
    let _ = std::fs::create_dir_all(&dir);
    dir
}


