//! Everything the app remembers between runs that is not settings.
//!
//! `config.json` stays small and hand-editable. Window geometry, the last page,
//! the passive-tree plan, owned liquids, an imported build and speedrun history
//! change constantly and are not meant to be edited by hand. Keeping them apart
//! means a bad state file can be moved aside without touching the configuration.
//!
//! A bad state file must never stop the app from starting. A file that cannot be
//! read is renamed with a timestamp and defaults are returned together with a
//! warning the caller can show. Files written by a newer build are treated the
//! same way, because silently downgrading and then saving would lose whatever
//! that newer build stored.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::config::write_atomic;
use crate::paths;

/// On-disk layout version. Bump it when a field changes meaning so that an older
/// build refuses the file instead of interpreting the new value wrongly.
pub const SCHEMA: u32 = 1;

/// The state a session starts with, plus the schema stamped into the file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AppState {
    pub schema: u32,
    pub window: Option<WindowState>,
    pub page: Option<String>,
    pub plan: Option<PlanState>,
    pub liquids: Vec<String>,
    /// Owned liquid emotion counts keyed by short emotion name ("Ire" -> 2).
    #[serde(default)]
    pub liquid_counts: std::collections::BTreeMap<String, u32>,
    pub build: Option<BuildState>,
    pub guide: Option<String>,
    pub speedrun: Option<SpeedrunState>,
    /// Overlay card placements, keyed by card ("hud", "regex", "item", "timer", "scan").
    pub overlays: std::collections::BTreeMap<String, crate::overlay_layout::Placement>,
    #[serde(default)]
    pub campaign_compact: bool,
    /// The story card follows the campaign HUD unless this is switched off. Defaults to
    /// on for older state files that never heard of it.
    #[serde(default = "lore_on")]
    pub campaign_lore: bool,
    #[serde(default)]
    pub mascot: Option<MascotState>,
    #[serde(default)]
    pub filter: Option<FilterState>,
}

fn lore_on() -> bool {
    true
}

/// Position and visibility of Edgar's interactive mascot inside the control window.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MascotState {
    pub visible: bool,
    pub right: f32,
    pub bottom: f32,
}

impl Default for MascotState {
    fn default() -> Self {
        Self {
            visible: true,
            right: 18.0,
            bottom: 18.0,
        }
    }
}

/// The main window's last position and size, in physical pixels.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct WindowState {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

/// The passive-tree plan left open, with the choices made around it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PlanState {
    pub class: usize,
    pub ascendancy: Option<usize>,
    pub level: u32,
    pub quests: bool,
    pub boon: bool,
    pub martyr: bool,
    pub allocated: Vec<u32>,
}

/// An imported Path of Building code and the nodes it highlights.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct BuildState {
    pub code: String,
    pub allocated: Vec<u32>,
}

/// The speedrun best time and its named splits.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SpeedrunState {
    pub best_ms: Option<u64>,
    pub splits: Vec<(String, u64)>,
}

/// Persisted loot filter selection and per-file disabled rule keys.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct FilterState {
    pub path: Option<String>,
    pub disabled_by_path: std::collections::BTreeMap<String, Vec<String>>,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            schema: SCHEMA,
            window: None,
            page: None,
            plan: None,
            liquids: Vec::new(),
            liquid_counts: std::collections::BTreeMap::new(),
            build: None,
            guide: None,
            speedrun: None,
            overlays: std::collections::BTreeMap::new(),
            campaign_compact: false,
            campaign_lore: true,
            mascot: None,
            filter: None,
        }
    }
}

// `#[serde(default)]` on the structs above needs a Default implementation even
// when every field is present in the JSON. These two are optional parts of the
// state, so all-zero is the honest starting value.
impl Default for WindowState {
    fn default() -> Self {
        Self {
            x: 0,
            y: 0,
            w: 0,
            h: 0,
        }
    }
}

impl Default for PlanState {
    fn default() -> Self {
        Self {
            class: 0,
            ascendancy: None,
            level: 0,
            quests: false,
            boon: false,
            martyr: false,
            allocated: Vec::new(),
        }
    }
}

/// `state.json` in the writable app directory.
pub fn path() -> PathBuf {
    paths::app_dir().join("state.json")
}

/// Load the remembered state.
///
/// A missing file is normal on first run and returns defaults without a warning.
/// Anything else that fails to load is moved aside, and the warning names the
/// backup so a user can recover it by hand.
pub fn load() -> (AppState, Option<String>) {
    load_from(&path())
}

/// Save the state, stamped with the current schema.
///
/// The caller's struct is left alone: the schema is applied to a copy on its way
/// to disk.
pub fn save(state: &AppState) -> Result<()> {
    save_to(&path(), state)
}

/// `load` for an explicit path, so tests exercise the same logic without touching
/// the real app directory.
fn load_from(path: &Path) -> (AppState, Option<String>) {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return (AppState::default(), None);
        }
        Err(error) => {
            return (
                AppState::default(),
                Some(warn_about_backup(path, &format!("read failed: {error}"))),
            );
        }
    };

    // A BOM is valid UTF-8 but not valid JSON. A BOM already broke config.json
    // once, so strip it before serde ever sees it.
    let text = text.strip_prefix('\u{feff}').unwrap_or(text.as_str());

    match serde_json::from_str::<AppState>(text) {
        Ok(state) if state.schema <= SCHEMA => (state, None),
        Ok(state) => (
            AppState::default(),
            Some(warn_about_backup(
                path,
                &format!("schema {} is newer than this build's {SCHEMA}", state.schema),
            )),
        ),
        Err(error) => (
            AppState::default(),
            Some(warn_about_backup(path, &format!("invalid JSON: {error}"))),
        ),
    }
}

/// `save` for an explicit path.
fn save_to(path: &Path, state: &AppState) -> Result<()> {
    let mut stamped = state.clone();
    stamped.schema = SCHEMA;
    let text = serde_json::to_string_pretty(&stamped).context("serialise app state")?;
    write_atomic(path, &text)
}

/// Move an unreadable state file aside and build the warning the caller shows.
///
/// A failed rename does not hide the warning: the file still exists and the
/// caller is told that defaults were used instead.
fn warn_about_backup(path: &Path, reason: &str) -> String {
    let backup = backup_path(path);
    let outcome = match std::fs::rename(path, &backup) {
        Ok(()) => format!("it was kept as {} and defaults were used", backup.display()),
        Err(error) => format!(
            "it could not be moved to {} ({error}) and defaults were used",
            backup.display()
        ),
    };
    let name = path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    );
    format!("{name} could not be read ({reason}); {outcome}")
}

/// `state.broken-<unix-seconds>.json` beside the original.
///
/// A suffix is added only if this second already produced a backup, so repeated
/// failures cannot overwrite the first one.
fn backup_path(path: &Path) -> PathBuf {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs());
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("state");
    let mut candidate = path.with_file_name(format!("{stem}.broken-{seconds}.json"));
    let mut suffix = 2;
    while candidate.exists() {
        candidate = path.with_file_name(format!("{stem}.broken-{seconds}-{suffix}.json"));
        suffix += 1;
    }
    candidate
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A scratch directory unique to one test and this process.
    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "poe2-state-store-{}-{name}",
                std::process::id()
            ));
            // A previous run may have died before cleaning up.
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self { path }
        }

        fn state(&self) -> PathBuf {
            self.path.join("state.json")
        }

        fn path(&self) -> &Path {
            &self.path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    /// The one `state.broken-*.json` file a failed load leaves behind.
    fn backup_of(dir: &TempDir) -> PathBuf {
        std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .find(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("state.broken-"))
            })
            .expect("a state.broken-*.json backup")
    }

    #[test]
    fn defaults_round_trip() {
        let dir = TempDir::new("round-trip");
        let path = dir.state();
        let state = AppState::default();
        assert_eq!(state.schema, SCHEMA);

        save_to(&path, &state).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"schema\": 1"), "serialised state: {text}");

        let (loaded, warning) = load_from(&path);
        assert_eq!(warning, None);
        assert_eq!(loaded, state);
        assert_eq!(loaded.schema, SCHEMA);
    }

    #[test]
    fn save_stamps_the_file_without_mutating_the_caller() {
        let dir = TempDir::new("stamp");
        let state = AppState {
            schema: 0,
            ..AppState::default()
        };

        save_to(&dir.state(), &state).unwrap();
        assert_eq!(state.schema, 0, "save must not touch the caller's struct");

        let (loaded, warning) = load_from(&dir.state());
        assert_eq!(warning, None);
        assert_eq!(loaded.schema, SCHEMA);
    }

    #[test]
    fn missing_file_yields_defaults_without_a_warning() {
        let dir = TempDir::new("missing");
        let (state, warning) = load_from(&dir.state());
        assert_eq!(state, AppState::default());
        assert_eq!(warning, None);
        assert!(!dir.state().exists(), "load must not create the file");
    }

    #[test]
    fn corrupt_file_is_backed_up_and_reported() {
        let dir = TempDir::new("corrupt");
        let path = dir.state();
        let original = b"{ this is not json";
        std::fs::write(&path, original).unwrap();

        let (state, warning) = load_from(&path);
        assert_eq!(state, AppState::default());
        let warning = warning.expect("a corrupt file must not fail silently");
        let backup = backup_of(&dir);
        assert_eq!(std::fs::read(&backup).unwrap().as_slice(), original.as_slice());
        assert!(
            warning.contains(&backup.display().to_string()),
            "warning should name the backup, got {warning:?}"
        );
        assert!(warning.contains("defaults were used"), "{warning:?}");
        assert!(!path.exists(), "the corrupt file was not moved aside");
    }

    #[test]
    fn older_state_files_get_the_lore_companion_on() {
        let dir = TempDir::new("lore-default");
        let path = dir.state();
        std::fs::write(&path, r#"{"schema":1,"page":"campaign"}"#).unwrap();

        let (state, warning) = load_from(&path);
        assert_eq!(warning, None);
        assert!(
            state.campaign_lore,
            "a state written before the story card existed should default to on"
        );
    }

    #[test]
    fn a_leading_bom_is_ignored() {
        let dir = TempDir::new("bom");
        let path = dir.state();
        std::fs::write(
            &path,
            "\u{feff}{\"schema\":1,\"page\":\"tree\",\"liquids\":[\"Ire\"]}",
        )
        .unwrap();

        let (state, warning) = load_from(&path);
        assert_eq!(warning, None);
        assert_eq!(state.schema, SCHEMA);
        assert_eq!(state.page.as_deref(), Some("tree"));
        assert_eq!(state.liquids, vec!["Ire".to_string()]);
    }

    #[test]
    fn a_newer_schema_is_treated_as_unreadable() {
        let dir = TempDir::new("future");
        let path = dir.state();
        let original = format!("{{\"schema\":{},\"page\":\"tree\"}}", SCHEMA + 1);
        std::fs::write(&path, &original).unwrap();

        let (state, warning) = load_from(&path);
        assert_eq!(state, AppState::default());
        let warning = warning.expect("a newer schema must not be silently downgraded");
        let backup = backup_of(&dir);
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), original);
        assert!(warning.contains("newer"), "{warning:?}");
        assert!(
            warning.contains(&backup.display().to_string()),
            "warning should name the backup, got {warning:?}"
        );
        assert!(!path.exists(), "the newer file was not moved aside");
    }

    #[test]
    fn unknown_fields_are_ignored() {
        let dir = TempDir::new("unknown-fields");
        let path = dir.state();
        std::fs::write(
            &path,
            r#"{"schema":1,"page":"tree","someFutureKey":{"nested":true},"window":{"x":1,"y":2,"w":3,"h":4}}"#,
        )
        .unwrap();

        let (state, warning) = load_from(&path);
        assert_eq!(warning, None);
        assert_eq!(state.page.as_deref(), Some("tree"));
        assert_eq!(
            state.window,
            Some(WindowState {
                x: 1,
                y: 2,
                w: 3,
                h: 4,
            })
        );
    }
}
