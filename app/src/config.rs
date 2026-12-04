//! User settings, stored as one JSON file.
//!
//! Deliberately not a database: one JSON file that is diff-able, hand-editable and
//! trivially backed up.

use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::paths;

fn default_true() -> bool {
    true
}

fn default_stash_search() -> String {
    "Ctrl+Shift+F".into()
}

fn default_class_picker() -> String {
    "Shift+K".into()
}

fn default_price_check() -> String {
    "Ctrl+E".into()
}

fn default_lore_cue() -> String {
    // F2 already owns the campaign HUD; Shift+F2 is the story card's own show/dismiss.
    "Shift+F2".into()
}

fn default_speedrun_split() -> String {
    "Shift+F6".into()
}

fn default_speedrun_finish() -> String {
    "Ctrl+F7".into()
}

/// One saved PoE2 Trade bookmark on the Economy -> Trade Links tab.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TradeLink {
    pub label: String,
    pub url: String,
}

impl Default for TradeLink {
    fn default() -> Self {
        Self {
            label: "PoE2 Trade".into(),
            url: "https://www.pathofexile.com/trade2".into(),
        }
    }
}

pub fn default_trade_links() -> Vec<TradeLink> {
    vec![
        TradeLink {
            label: "PoE2 Trade Search".into(),
            url: "https://www.pathofexile.com/trade2/search/poe2".into(),
        },
        TradeLink {
            label: "PoE2 Currency Exchange".into(),
            url: "https://www.pathofexile.com/trade2/exchange/poe2".into(),
        },
        TradeLink {
            label: "poe2scout Economy".into(),
            url: "https://poe2scout.com".into(),
        },
    ]
}

/// One configurable entry on the selection wheel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct WheelSlot {
    pub label: String,
    pub action: String,
}

impl Default for WheelSlot {
    fn default() -> Self {
        Self { label: "Campaign".into(), action: "page:campaign".into() }
    }
}

pub fn default_wheel_items() -> Vec<WheelSlot> {
    [
        ("Campaign", "page:campaign"),
        ("Search", "page:search"),
        ("Build", "page:build"),
        ("Filter", "page:filter"),
        ("Timer", "toggle:timer"),
        ("HUD", "toggle:hud"),
        ("Cheatsheet", "toggle:regex"),
        ("Notes", "toggle:notes"),
    ]
    .into_iter()
    .map(|(label, action)| WheelSlot { label: label.into(), action: action.into() })
    .collect()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    /// Show the campaign HUD overlay.
    pub overlay_enabled: bool,
    /// Offset of the HUD from the top-left of the overlay surface, in points.
    pub overlay_offset: (f32, f32),
    /// Explicit path to the game's `Client.txt`. `None` means auto-detect.
    pub client_log: Option<String>,
    pub hotkeys: Hotkeys,
    /// `Ctrl+Shift+N` sends entry N (1-based). Editable in config.json.
    pub macros: Vec<String>,
    /// Hide the control window while the game has focus, so it never covers the game.
    /// Off by default: a window that disappears on its own is surprising the first time.
    pub hide_control_in_game: bool,
    /// Temporarily hide click-through overlays while holding Alt.
    #[serde(default = "default_true")]
    pub alt_hide_overlays: bool,
    /// Show the collapsible top-center overlay dock while the game is focused.
    #[serde(default = "default_true")]
    pub show_dock: bool,
    /// Configurable radial selection wheel slots.
    #[serde(default = "default_wheel_items")]
    pub wheel_items: Vec<WheelSlot>,
    /// Online market / PoE2 Trade integration (enabled by default; toggle off for offline use).
    #[serde(default = "default_true")]
    pub online_enabled: bool,
    /// Selected league for economy & Trade queries (empty = auto-detect latest softcore league).
    #[serde(default)]
    pub league: String,
    /// Optional POESESSID session cookie used only for direct Trade2 API queries.
    #[serde(default)]
    pub poesessid: String,
    /// Saved PoE2 Trade URL bookmarks.
    #[serde(default = "default_trade_links")]
    pub trade_links: Vec<TradeLink>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Hotkeys {
    pub toggle_overlay: String,
    /// Replay the current story card, or dismiss it while it is showing.
    #[serde(default = "default_lore_cue")]
    pub lore_cue: String,
    pub toggle_regex_overlay: String,
    pub next_step: String,
    pub prev_step: String,
    pub toggle_notes: String,
    pub toggle_speedrun: String,
    pub speedrun_start_stop: String,
    #[serde(default = "default_speedrun_split")]
    pub speedrun_split: String,
    #[serde(default = "default_speedrun_finish")]
    pub speedrun_finish: String,
    pub speedrun_reset: String,
    pub toggle_whiteboard: String,
    pub scroll_down: String,
    pub scroll_up: String,
    pub toggle_wheel: String,
    pub toggle_keyboard: String,
    pub capture_item: String,
    #[serde(default = "default_price_check")]
    pub price_check: String,
    pub hide_item: String,
    #[serde(default = "default_stash_search")]
    pub stash_search: String,
    #[serde(default = "default_class_picker")]
    pub toggle_class_picker: String,
    pub scan_screen: String,
    /// Region for OCR, as "x,y,w,h"; empty means the whole display.
    #[serde(default)]
    pub scan_rect: String,
    /// Show/hide the control window while playing.
    pub toggle_control_window: String,
    /// One key that hides every overlay and the control window.
    pub panic_hide: String,
}

impl Default for Hotkeys {
    fn default() -> Self {
        Self {
            toggle_overlay: "F2".into(),
            lore_cue: default_lore_cue(),
            toggle_regex_overlay: "F4".into(),
            next_step: "F3".into(),
            prev_step: "Shift+F3".into(),
            toggle_notes: "F5".into(),
            toggle_speedrun: "F6".into(),
            speedrun_start_stop: "F7".into(),
            speedrun_split: default_speedrun_split(),
            speedrun_finish: default_speedrun_finish(),
            speedrun_reset: "Shift+F7".into(),
            toggle_whiteboard: "F10".into(),
            scroll_down: "F8".into(),
            scroll_up: "Shift+F8".into(),
            toggle_wheel: "F9".into(),
            toggle_keyboard: "F11".into(),
            capture_item: "F12".into(),
            price_check: default_price_check(),
            hide_item: "Shift+F12".into(),
            stash_search: default_stash_search(),
            toggle_class_picker: default_class_picker(),
            scan_screen: "Ctrl+F12".into(),
            toggle_control_window: "F1".into(),
            panic_hide: "Ctrl+F1".into(),
            scan_rect: String::new(),
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            overlay_enabled: true,
            overlay_offset: (28.0, 28.0),
            client_log: None,
            hotkeys: Hotkeys::default(),
            // The nine most useful stock commands; `Ctrl+Shift+N` fires entry N.
            macros: [
                "/hideout",
                "/remaining",
                "/deaths",
                "/played",
                "/dnd",
                "/invite @last",
                "/kick @last",
                "/leave",
                "/exit",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect(),
            hide_control_in_game: false,
            alt_hide_overlays: true,
            show_dock: true,
            wheel_items: default_wheel_items(),
            online_enabled: true,
            league: String::new(),
            poesessid: String::new(),
            trade_links: default_trade_links(),
        }
    }
}

/// The last config problem worth showing to the user: a file that could not be read.
static PROBLEM: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

fn set_problem(message: String) {
    *PROBLEM.lock().unwrap_or_else(|e| e.into_inner()) = Some(message);
}

/// The current warning without consuming it, for a banner that redraws every frame.
pub fn problem() -> Option<String> {
    PROBLEM.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Note a problem from somewhere else (a bad state file), so one banner covers both.
pub fn note_problem(message: impl Into<String>) {
    set_problem(message.into());
}

/// Dismiss the banner.
pub fn clear_problem() {
    *PROBLEM.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// `config.broken-<unix-seconds>.json` beside the original.
///
/// Both arms of `load_or_create` move a file they cannot understand here instead of
/// overwriting it, so a bad byte never costs the user every setting.
fn backup_path(path: &Path) -> PathBuf {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    path.with_file_name(format!("config.broken-{stamp}.json"))
}

impl Settings {
    /// Load, creating the file with defaults on first run.
    pub fn load_or_create() -> Self {
        let path = paths::config_path();
        match std::fs::read_to_string(&path) {
            Ok(raw) => {
                // A UTF-8 BOM (Notepad, PowerShell) is not JSON; one already reset every
                // setting once because the failure was silent.
                let text = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
                match serde_json::from_str(text) {
                    Ok(s) => s,
                    Err(error) => {
                        // Keep the unreadable file instead of overwriting it on the next
                        // save, and say so where the UI can show it.
                        let backup = backup_path(&path);
                        let _ = std::fs::rename(&path, &backup);
                        let message = format!(
                            "config.json could not be read ({}); it was kept as {} and defaults are in use",
                            error,
                            backup.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()
                        );
                        eprintln!("config: {message}");
                        crate::log::line(format!("config: {message}"));
                        set_problem(message);
                        Settings::default()
                    }
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                // First run: there is nothing to keep, so creating the file is right.
                let s = Settings::default();
                if let Err(e) = s.save() {
                    eprintln!("config: could not write {}: {e:#}", path.display());
                }
                s
            }
            Err(error) => {
                // The file exists but could not be read: a UTF-16 save from PowerShell, a
                // byte that is not UTF-8, a file another process is holding. Writing the
                // defaults here would destroy every setting with no backup, so keep the
                // file, exactly as the invalid-JSON arm above does.
                let backup = backup_path(&path);
                let message = match std::fs::rename(&path, &backup) {
                    Ok(()) => format!(
                        "config.json could not be read ({error}); it was kept as {} and defaults are in use",
                        backup.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()
                    ),
                    Err(move_error) => format!(
                        "config.json could not be read ({error}); it could not be moved to {} ({move_error}) and defaults are in use",
                        backup.display()
                    ),
                };
                eprintln!("config: {message}");
                crate::log::line(format!("config: {message}"));
                set_problem(message);
                Settings::default()
            }
        }
    }

    pub fn save(&self) -> Result<()> {
        let path = paths::config_path();
        let text = serde_json::to_string_pretty(self).context("serialise settings")?;
        write_atomic(&path, &text)
    }
}

/// Write via a temp file so a crash mid-write can't truncate the config.
///
/// The temp data is flushed to disk before the rename: the rename itself is journaled,
/// the bytes behind it are not, so a power loss could otherwise publish the new name over
/// empty content. The directory entry is flushed best-effort — Windows cannot open a
/// directory as a file, so that half only does anything where the OS allows it.
pub fn write_atomic(path: &Path, text: &str) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
    }
    let tmp = path.with_extension("tmp");
    {
        let mut file =
            std::fs::File::create(&tmp).with_context(|| format!("write {}", tmp.display()))?;
        file.write_all(text.as_bytes())
            .with_context(|| format!("write {}", tmp.display()))?;
        file.sync_all()
            .with_context(|| format!("sync {}", tmp.display()))?;
    }
    std::fs::rename(&tmp, path).with_context(|| format!("rename to {}", path.display()))?;
    if let Some(dir) = path.parent() {
        if let Ok(handle) = std::fs::File::open(dir) {
            let _ = handle.sync_all();
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_round_trip() {
        let s = Settings::default();
        let json = serde_json::to_string(&s).unwrap();
        let back: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(back.hotkeys.next_step, "F3");
        assert!(back.overlay_enabled);
    }

    #[test]
    fn older_configs_get_the_lore_hotkey() {
        // A config written before the story card existed must not reset every setting
        // just because the new field is missing.
        let settings: Settings = serde_json::from_str(
            r#"{"hotkeys":{"toggleOverlay":"F2","toggleRegexOverlay":"F4"}}"#,
        )
        .expect("an older config still parses");
        assert_eq!(settings.hotkeys.lore_cue, "Shift+F2");
        assert_eq!(settings.hotkeys.toggle_overlay, "F2");
    }

    #[test]
    fn unknown_fields_do_not_break_loading() {
        // Forward compatibility: a newer build's extra keys must not stop an
        // older one from loading its own settings.
        let json = r#"{"overlayEnabled":false,"someFutureKey":42}"#;
        let s: Settings = serde_json::from_str(json).unwrap();
        assert!(!s.overlay_enabled);
        assert!(s.alt_hide_overlays);
        assert!(s.show_dock);
        assert_eq!(s.wheel_items.len(), 8);
        assert_eq!(s.hotkeys.stash_search, "Ctrl+Shift+F");
        assert_eq!(s.hotkeys.toggle_class_picker, "Shift+K");
    }
}
