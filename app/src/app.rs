//! App state and the views.
//!
//! Layout rule: the **overlay** draws only HUD content and never takes the
//! pointer; anything interactive lives in the **control window**. That keeps
//! click-through a window property instead of per-pixel hit-testing.
//!
//! The control window is paged (`Campaign` / `Regex`) rather than scrolled, so
//! each page fits a normal window without a scroll viewport to get wrong.
//!
//! Note on `live_text`: a bound text element re-wraps inside its own width, so a live
//! field that may grow to several lines needs an explicit width (`w_full()`) and
//! `max_lines` to cap it. Single-line fields use `truncate` / `truncate_fade`.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Mutex};

use rune::tok::{self, type_};
use rune::{
    Beat, Color, Cursor, Cx, Drag, El, Phase, ScrollSpec, Sequence, TextCase, TextEdit,
    Transition, Tx, canvas, col, el, row, text, text_input,
};

use crate::config::Settings;
use crate::engine::{Cmd, Hud};
use crate::ui;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Controls,
    /// Campaign HUD over the game.
    Overlay,
    /// Regex cheatsheet over the game.
    RegexOverlay,
    /// Editable note over the game (interactive, so not click-through).
    Notes,
    /// Stopwatch over the game.
    Speedrun,
    /// Freehand drawing over the game.
    Whiteboard,
    /// Radial action menu.
    Wheel,
    /// Click-through keybinding map.
    Keyboard,
    /// The last item read from the clipboard.
    Item,
    /// Text read off the screen by OCR.
    ScanOverlay,
    /// Single per-display composite surface holding all click-through HUD cards.
    HudComposite,
    /// Radial Class & Ascendancy picker.
    ClassPicker,
    /// Left-edge collapsible overlay dock.
    Dock,
    /// The full-size passive tree, in its own window.
    TreeWindow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Campaign,
    Economy,
    Regex,
    Macros,
    Filter,
    Craft,
    Tree,
    Guides,
    Build,
    Settings,
    Scanner,
    Souls,
    Liquids,
    Diagnostics,
}

/// The two halves of the combined Search page.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SearchMode {
    Saved,
    Builder,
}

impl Page {
    /// Stable identifier for the saved state. `label` is display text and may change;
    /// this may not, or every restart forgets the page.
    pub fn key(self) -> &'static str {
        match self {
            Page::Campaign => "campaign",
            Page::Economy => "economy",
            Page::Regex => "search",
            Page::Macros => "macros",
            Page::Filter => "filter",
            Page::Craft => "craft",
            Page::Tree => "tree",
            Page::Guides => "guides",
            Page::Build => "build",
            Page::Settings => "settings",
            Page::Scanner => "scanner",
            Page::Souls => "souls",
            Page::Liquids => "liquids",
            Page::Diagnostics => "diagnostics",
        }
    }

    /// The inverse of `key`; `None` for an unknown or older name.
    pub fn from_key(key: &str) -> Option<Page> {
        Some(match key {
            "campaign" => Page::Campaign,
            "economy" => Page::Economy,
            "search" => Page::Regex,
            "macros" => Page::Macros,
            "filter" => Page::Filter,
            "craft" => Page::Craft,
            "tree" => Page::Tree,
            "guides" => Page::Guides,
            "build" => Page::Build,
            "settings" => Page::Settings,
            "scanner" => Page::Scanner,
            "souls" => Page::Souls,
            "liquids" => Page::Liquids,
            "diagnostics" => Page::Diagnostics,
            _ => return None,
        })
    }

    pub fn index(self) -> usize {
        match self {
            Page::Campaign => 0,
            Page::Regex => 1,
            Page::Macros => 2,
            Page::Filter => 3,
            Page::Craft => 4,
            Page::Tree => 5,
            Page::Guides => 6,
            Page::Build => 7,
            Page::Settings => 8,
            Page::Scanner => 9,
            Page::Souls => 10,
            Page::Liquids => 11,
            Page::Diagnostics => 12,
            Page::Economy => 13,
        }
    }

    pub fn from_index(index: usize) -> Page {
        match index {
            1 => Page::Regex,
            2 => Page::Macros,
            3 => Page::Filter,
            4 => Page::Craft,
            5 => Page::Tree,
            6 => Page::Guides,
            7 => Page::Build,
            8 => Page::Settings,
            9 => Page::Scanner,
            10 => Page::Souls,
            11 => Page::Liquids,
            12 => Page::Diagnostics,
            13 => Page::Economy,
            _ => Page::Campaign,
        }
    }

    /// The name the user knows this page by. `Regex` is the combined Search page.
    pub fn label(self) -> &'static str {
        match self {
            Page::Campaign => "Campaign",
            Page::Economy => "Economy",
            Page::Regex => "Search",
            Page::Macros => "Macros",
            Page::Filter => "Filter",
            Page::Craft => "Craft",
            Page::Tree => "Tree",
            Page::Guides => "Guides",
            Page::Build => "Build",
            Page::Settings => "Settings",
            Page::Scanner => "Scanner",
            Page::Souls => "Souls",
            Page::Liquids => "Liquids",
            Page::Diagnostics => "Diagnostics",
        }
    }

    /// The page's glyph in the navigation rail.
    pub fn icon(self) -> ui::Icon {
        match self {
            Page::Campaign => ui::Icon::Campaign,
            Page::Economy => ui::Icon::Economy,
            Page::Regex => ui::Icon::Search,
            Page::Macros => ui::Icon::Macros,
            Page::Filter => ui::Icon::Filter,
            Page::Craft => ui::Icon::Craft,
            Page::Tree => ui::Icon::Tree,
            Page::Guides => ui::Icon::Guides,
            Page::Build => ui::Icon::Build,
            Page::Settings => ui::Icon::Settings,
            Page::Scanner => ui::Icon::Scanner,
            Page::Souls => ui::Icon::Souls,
            Page::Liquids => ui::Icon::Liquids,
            Page::Diagnostics => ui::Icon::Info,
        }
    }

    /// Whether this page is currently enabled for user navigation.
    pub fn is_enabled(self) -> bool {
        match self {
            Page::Economy => crate::features::ECONOMY,
            Page::Tree => crate::features::TREE,
            Page::Liquids => crate::features::LIQUIDS,
            _ => true,
        }
    }

    /// Sidebar keyboard shortcut hint (`Ctrl+1..9`, `Ctrl+0`, `Ctrl+,`).
    pub fn shortcut_hint(self) -> Option<&'static str> {
        if !self.is_enabled() {
            return None;
        }
        Some(match self {
            Page::Campaign => "^1",
            Page::Build => "^2",
            Page::Tree => "^3",
            Page::Regex => "^4",
            Page::Macros => "^5",
            Page::Filter => "^6",
            Page::Craft => "^7",
            Page::Guides => "^8",
            Page::Souls => "^9",
            Page::Economy => "^0",
            Page::Settings => "^,",
            Page::Scanner | Page::Liquids | Page::Diagnostics => return None,
        })
    }
}

// ------------------------------------------------------------- overlay layout

/// Live placements for the in-game overlay cards, shared by every window.
///
/// A process-wide store rather than a `State` field: each overlay is its own `State`, and
/// the Settings card must edit the same map the overlays read every frame.
type LayoutMap = std::collections::BTreeMap<String, crate::overlay_layout::Placement>;

static LAYOUT: std::sync::OnceLock<std::sync::Mutex<LayoutMap>> = std::sync::OnceLock::new();

fn layout_store() -> &'static std::sync::Mutex<LayoutMap> {
    LAYOUT.get_or_init(|| std::sync::Mutex::new(LayoutMap::new()))
}

/// The campaign HUD's designed height; the story card and the timer both measure from it.
const HUD_BASE_HEIGHT: f32 = 240.0;

/// The designed size of each overlay card, before scaling. Only the anchors that measure
/// from the far edge depend on it, which is why an estimate is enough.
pub fn overlay_base(key: &str) -> (f32, f32) {
    match key {
        "hud" => (560.0, HUD_BASE_HEIGHT),
        "regex" => (520.0, 300.0),
        "item" => (520.0, 260.0),
        "timer" => (260.0, 165.0),
        "scan" => (520.0, 280.0),
        _ => (480.0, 240.0),
    }
}

/// The area the overlay is pinned inside: the primary display, in the points Rune lays
/// the overlay out in (Win32 reports pixels, so the DPI scale is divided out).
fn overlay_area() -> (f32, f32) {
    let (w, h) = crate::capture::primary_display_size();
    let scale = crate::platform::primary_dpi_scale().max(0.1);
    (w as f32 / scale, h as f32 / scale)
}

/// The stored placement for one card, clamped to the screen.
pub fn layout_placement(key: &str) -> crate::overlay_layout::Placement {
    let map = layout_store().lock().unwrap_or_else(|e| e.into_inner());
    let placement = map.get(key).copied().unwrap_or_default();
    crate::overlay_layout::clamped(&placement, overlay_base(key), overlay_area())
}

/// Top-left pin for a card inside its overlay, from the stored placement.
pub fn layout_point(key: &str) -> (f32, f32) {
    crate::overlay_layout::point(&layout_placement(key), overlay_base(key), overlay_area())
}

/// Vertical inset below `offset.1` where `"timer"` starts by default so it clears the
/// campaign HUD even on a three-line objective.
const DEFAULT_TIMER_DY: f32 = 204.0;

/// Defaults older builds wrote. A timer still parked exactly on one of these was never moved
/// by the user, so it is migrated to the current default.
const LEGACY_TIMER_DYS: [f32; 2] = [
    132.0,
    HUD_BASE_HEIGHT + LORE_GAP + LORE_HEIGHT_ESTIMATE + LORE_GAP,
];

/// Designed starting placement for one overlay card relative to `offset`.
pub fn default_placement(key: &str, offset: (f32, f32)) -> crate::overlay_layout::Placement {
    let (ox, oy) = offset;
    let dy = match key {
        "hud" => 0.0,
        "regex" => 340.0,
        "item" => 0.0,
        "timer" => DEFAULT_TIMER_DY,
        "scan" => 470.0,
        _ => 0.0,
    };
    crate::overlay_layout::Placement {
        anchor: crate::overlay_layout::Anchor::TopLeft,
        dx: ox,
        dy: oy + dy,
        ..Default::default()
    }
}

fn is_legacy_overlapping_timer(
    timer: &crate::overlay_layout::Placement,
    hud: Option<&crate::overlay_layout::Placement>,
    offset: (f32, f32),
) -> bool {
    if timer.anchor != crate::overlay_layout::Anchor::TopLeft {
        return false;
    }
    let is_legacy_dy = |dy: f32, base: f32| {
        LEGACY_TIMER_DYS
            .iter()
            .any(|legacy| (dy - (base + legacy)).abs() < 1.0)
    };
    let matches_seeded = (timer.dx - offset.0).abs() < 1.0
        && is_legacy_dy(timer.dy, offset.1);
    let matches_hud = hud.is_some_and(|h| {
        h.anchor == crate::overlay_layout::Anchor::TopLeft
            && (timer.dx - h.dx).abs() < 1.0
            && (is_legacy_dy(timer.dy, h.dy) || (timer.dy - h.dy).abs() < 1.0)
    });
    matches_seeded || matches_hud
}

fn resolve_layout(
    saved: &std::collections::BTreeMap<String, crate::overlay_layout::Placement>,
    offset: (f32, f32),
) -> LayoutMap {
    if !saved.is_empty() {
        let mut map = saved.clone();
        let hud = map.get("hud").copied();
        if let Some(timer) = map.get_mut("timer") {
            if is_legacy_overlapping_timer(timer, hud.as_ref(), offset) {
                let anchor_base = hud
                    .filter(|h| h.anchor == crate::overlay_layout::Anchor::TopLeft)
                    .map(|h| (h.dx, h.dy))
                    .unwrap_or(offset);
                let mut migrated = default_placement("timer", anchor_base);
                migrated.scale = timer.scale;
                migrated.opacity = timer.opacity;
                *timer = migrated;
            }
        }
        return map;
    }
    let mut map = LayoutMap::new();
    for key in ["hud", "regex", "item", "timer", "scan"] {
        map.insert(key.to_string(), default_placement(key, offset));
    }
    map
}

/// Seed the store (startup): saved placements win, else the designed defaults.
pub fn seed_layout(
    saved: &std::collections::BTreeMap<String, crate::overlay_layout::Placement>,
    offset: (f32, f32),
) {
    let resolved = resolve_layout(saved, offset);
    let mut map = layout_store().lock().unwrap_or_else(|e| e.into_inner());
    *map = resolved;
}

/// Copy the live placements out for saving.
pub fn layout_snapshot() -> LayoutMap {
    layout_store().lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Edit one placement, clamp it, and mark the saved state dirty.
pub fn layout_edit(
    s: &mut State,
    key: &str,
    f: impl FnOnce(&mut crate::overlay_layout::Placement),
) {
    {
        let mut map = layout_store().lock().unwrap_or_else(|e| e.into_inner());
        let mut placement = map.get(key).copied().unwrap_or_default();
        f(&mut placement);
        let clamped = crate::overlay_layout::clamped(&placement, overlay_base(key), overlay_area());
        map.insert(key.to_string(), clamped);
    }
    s.hud.layout_version.fetch_add(1, Ordering::Relaxed);
    s.mark_state_dirty();
}

/// Set one placement directly (used while dragging overlays interactively).
pub fn layout_set(s: &mut State, key: &str, placement: crate::overlay_layout::Placement) {
    let clamped = crate::overlay_layout::clamped(&placement, overlay_base(key), overlay_area());
    {
        let mut map = layout_store().lock().unwrap_or_else(|e| e.into_inner());
        map.insert(key.to_string(), clamped);
    }
    s.hud.layout_version.fetch_add(1, Ordering::Relaxed);
    s.mark_state_dirty();
}

/// Reset every overlay card placement back to default.
pub fn layout_reset_all(s: &mut State) {
    let offset = s.settings.overlay_offset;
    {
        let mut map = layout_store().lock().unwrap_or_else(|e| e.into_inner());
        for key in ["hud", "regex", "item", "timer", "scan"] {
            map.insert(key.to_string(), default_placement(key, offset));
        }
    }
    s.hud.layout_version.fetch_add(1, Ordering::Relaxed);
    s.mark_state_dirty();
}

pub struct State {
    pub mode: Mode,
    /// Shared with the wheel window, so a menu click changes the control window's page.
    pub page_index: Arc<AtomicUsize>,
    pub hud: Hud,
    pub tx: SyncSender<Cmd>,
    pub settings: Settings,
    #[allow(dead_code)] // used once the hotkey editor can talk to windows
    pub overlays: crate::platform::OverlayWindows,
    /// Overlay visibility, sampled in `poll` because it changes the element tree.
    pub visible: bool,
    /// Signature sampled by `Mode::HudComposite` so any flag, item, preset, Alt, focus, or layout change redraws.
    pub composite_sig: (u16, u64, usize, bool, u64, bool, u64, Option<u8>, u64, u64),
    /// Last seen `item_version` so `Controls` refreshes its compare strip on F12.
    pub item_version_seen: u64,
    /// Last seen `layout_version` so `Controls` persists overlay drags cleanly.
    pub layout_version_seen: u64,
    /// Initial placement at drag start when repositioning cards in `layout_edit_mode`.
    pub layout_drag_start: Option<(&'static str, crate::overlay_layout::Placement)>,
    /// Page the control window last rendered, to spot changes made elsewhere.
    pub page_seen: usize,
    /// Saved regex presets, loaded once at startup.
    pub presets: Vec<crate::regex::Preset>,
    pub regex_filter: crate::regex::RegexFilter,
    pub search_mode: SearchMode,
    /// Shared with the hotkey thread so `Shift+N` pastes the preset you are looking at.
    pub preset_index: Arc<AtomicUsize>,
    /// The preset editor: open state, which preset the drafts belong to, and the drafts.
    pub preset_editing: bool,
    pub preset_edit_for: usize,
    pub preset_name: TextEdit,
    pub preset_category: TextEdit,
    pub preset_slots: Vec<TextEdit>,
    pub preset_enabled: bool,
    /// Shared with the hotkey thread so an edit applies without a restart.
    pub preset_shared: Arc<Mutex<Vec<crate::regex::Preset>>>,
    /// Last seen `hud.preset_version` so Dock and HudComposite reload edited presets.
    pub preset_version_seen: u64,
    pub preset_status: String,
    /// Deleting a preset asks once: the first press arms it, the second deletes.
    pub preset_confirm_delete: bool,
    /// Last user-visible result of a copy/paste.
    pub last_action: String,
    /// Increments on each successful copy/paste, so one-shot feedback can replay.
    pub feedback_gen: u64,
    /// Last seen `hud.campaign_version`, so a new step redraws the HUD (the mission bar
    /// is structure, not text) and the Campaign page.
    pub campaign_version_seen: u64,
    /// Last seen `hud.lore_version`: a new place restarts the timed card.
    pub lore_version_seen: u64,
    /// Last seen manual show/dismiss requests from the dock, a hotkey, or this page.
    pub lore_show_seen: u64,
    pub lore_dismiss_seen: u64,
    /// Last published visibility, so the Campaign page's Dismiss button appears at once.
    pub lore_showing_seen: bool,
    /// When the timed lore card should disappear. `None` means it is not on screen.
    pub lore_until: Option<Instant>,
    /// When the folded reminder under the campaign HUD stops. `None` means no reminder.
    ///
    /// The reminder is the card's own top edge: a place the player already walked into, so
    /// they can finish reading it, without leaving a permanent control over the game.
    pub lore_sliver_until: Option<Instant>,
    /// The area the story surface belongs to, as `Client.txt` last named it.
    ///
    /// A revisit publishes no card, so `lore_version` never moves; comparing this with the
    /// live area is what retires a reminder for a place the player has already left.
    pub lore_area: String,
    /// The pointer has rested on the reminder long enough to unfold the card again.
    pub lore_peeking: bool,
    /// When the pointer arrived on the reminder; the unfold waits for a pause.
    pub lore_lip_hover_since: Option<Instant>,
    /// When the last unfold began, so one stray sample cannot snap it shut again.
    pub lore_peek_since: Option<Instant>,
    /// The story surface's laid-out rect in the overlay's points, reported by `on_layout`.
    ///
    /// The overlay is click-through, so this is the only way to know where the card is:
    /// there are no mouse events to hit-test with.
    pub lore_rect: Option<[f32; 4]>,
    /// The last pointer sample, in the overlay's points, so a tab that the pointer merely
    /// sweeps across does not unfold.
    pub lore_pointer: Option<(f32, f32)>,
    /// Replay key for the card: a new zone, or the toggle turned back on, remounts it so
    /// the fade-in plays again.
    pub lore_epoch: u64,
    /// Previous value of the shared lore switch. The dock lives in another window, so the
    /// control window samples it here and persists the change.
    pub lore_enabled_seen: bool,
    /// Last seen `hud.game_rect_version`: a moved game window must move the story card.
    pub game_rect_seen: u64,
    /// "Start over" is destructive, so it asks once before it resets the route.
    pub confirm_campaign: bool,
    /// Resetting every hotkey asks once as well.
    pub confirm_settings: bool,
    /// Regex builder state and its text fields.
    pub builder: crate::regex::Builder,
    pub builder_search: TextEdit,
    pub builder_custom: TextEdit,
    pub builder_status: String,
    pub builder_save_slot_open: bool,
    /// Modifier catalogues, parsed once (each is a JSON file of a few hundred rows).
    pub tablet_mods: Vec<crate::regex::Modifier>,
    pub waystone_mods: Vec<crate::regex::Modifier>,
    pub relic_mods: Vec<crate::regex::Modifier>,
    /// Notes editor.
    pub notes: TextEdit,
    pub notes_saved: String,
    /// The note on disk could not be read at startup, so autosave must not write over it.
    pub notes_load_failed: bool,
    pub notes_dirty_at: Option<Instant>,
    pub notes_checklist_mode: bool,
    pub notes_click_through: bool,
    /// Shared helper window handles, so Wheel / Dock / Notes can toggle & lock windows.
    pub helper_windows: Option<crate::platform::HelperWindows>,
    /// Shared configurable selection wheel slots, updated live by Settings.
    pub wheel_shared: Arc<Mutex<Vec<crate::config::WheelSlot>>>,
    /// Shared Alt-hide and dock toggles, updated live by Settings.
    pub alt_hide_shared: Option<Arc<std::sync::atomic::AtomicBool>>,
    pub dock_enabled_shared: Option<Arc<std::sync::atomic::AtomicBool>>,
    /// Selected class index inside the Class/Ascendancy picker.
    pub class_picker_class: Option<usize>,
    /// Signature sampled by `Mode::Dock`: visibility flags, expansion, lore switch,
    /// selected preset, and preset edits.
    pub dock_sig: (u8, bool, usize, u64),
    /// Stopwatch, shared with the hotkey thread, engine, Dock, and HudComposite.
    pub speedrun: crate::speedrun::Shared,
    pub speedrun_text: String,
    pub speedrun_version_seen: u64,
    pub speedrun_best_version_seen: u64,
    pub speedrun_enabled_seen: bool,
    pub speedrun_new_pb_seen: bool,
    pub speedrun_pb_flash_until: Option<Instant>,
    pub speedrun_hotkeys_open: bool,
    pub confirm_clear_pb: bool,
    /// Chat macros, index N-1 fired by Ctrl+Shift+N; the editor's live working copy.
    pub macros: Vec<String>,
    /// One editable field per macro, and the shared list the hotkey thread reads.
    pub macro_edits: Vec<TextEdit>,
    pub macros_shared: Arc<Mutex<Vec<String>>>,
    pub macro_status: String,
    /// Whiteboard strokes.
    pub whiteboard: crate::whiteboard::Board,
    /// Crafting simulator.
    pub craft_class: String,
    pub craft_base: Option<String>,
    pub craft_search: TextEdit,
    pub craft_ilvl: u32,
    pub craft_rarity: crate::crafting::ItemRarity,
    pub craft_rolls: Vec<crate::crafting::Rolled>,
    pub craft_seed: u64,
    pub craft_status: String,
    pub craft_omen: crate::crafting::CraftOmen,
    pub craft_essence_idx: usize,
    pub craft_essence_search: TextEdit,
    pub craft_show_pool: bool,
    pub craft_history: Vec<Vec<crate::crafting::Rolled>>,
    pub craft_sim_target: TextEdit,
    pub craft_sim_result: Option<crate::crafting::ChaosSimResult>,
    /// Tree camera, per surface: zoom (1 frames the whole tree),
    /// reference-space pan, the pan at the last drag press, and the
    /// pointer's last camera-local position.
    pub tree_zoom: f32,
    pub tree_pan: (f32, f32),
    pub tree_drag_pan: (f32, f32),
    pub tree_pointer: (f32, f32),
    /// The passive under the pointer, and the one the inspector shows.
    pub tree_hover: Option<u32>,
    pub tree_selected: Option<u32>,
    /// Passive search.
    pub tree_search: TextEdit,
    /// The plan version this window last rendered; `poll` compares it.
    pub tree_plan_seen: u64,
    /// Instilling: which liquids you own, the recipe table, and the last status.
    pub liquid_owned: Vec<String>,
    pub liquid_counts: std::collections::BTreeMap<String, u32>,
    pub liquid_custom_recipes: Vec<crate::instilling::Recipe>,
    pub liquid_recipes: Vec<crate::instilling::Recipe>,
    pub liquid_search: TextEdit,
    pub liquid_craftable_only: bool,
    pub liquid_status: String,
    /// The recipe being written on the Liquids page, when one is open.
    pub liquid_draft: Option<crate::liquids_page::Draft>,
    /// Well of Souls: matched modifiers and the lines they came from.
    pub souls_matches: Vec<crate::souls::Match>,
    pub souls_lines: Vec<String>,
    pub souls_status: String,
    pub souls_tier: crate::souls::DesecrateTier,
    pub souls_omen: crate::souls::OmenFilter,
    pub souls_tag: Option<String>,
    pub souls_compact: bool,
    pub souls_browse_pool: bool,
    pub souls_expanded: std::collections::HashSet<String>,
    pub souls_search: TextEdit,
    /// Scanner: the last OCR reading, its rectangle fields and status.
    pub scan_lines: Vec<crate::ocr::Line>,
    pub scan_text: String,
    pub scan_status: String,
    pub scan_language: String,
    pub scan_x: TextEdit,
    pub scan_y: TextEdit,
    pub scan_w: TextEdit,
    pub scan_h: TextEdit,
    /// The tight box around the last reading, in desktop pixels (calibration).
    pub scan_content: Option<crate::scanner::Rect>,
    /// Reads run off the UI thread; these are polled once per frame.
    pub scan_job: Arc<crate::scanner::Job<crate::scanner::ScanOutcome>>,
    pub souls_job: Arc<crate::scanner::Job<crate::souls_page::SoulsOutcome>>,
    /// Diagnostics page: last action result and the tray check running in the background.
    pub diag_status: String,
    pub diag_job: Arc<crate::scanner::Job<String>>,
    /// Which overlay the Settings layout card is editing.
    pub layout_card: &'static str,
    /// The state that outlives a run (plan, liquids, build, page), shared with `main`
    /// so the exit path can write it once more. `None` in tests and extra windows.
    pub saved: Option<Arc<Mutex<crate::state_store::AppState>>>,
    /// Set when something in `saved` changed; `poll` debounces the write.
    pub state_dirty: bool,
    pub state_written_at: Option<Instant>,
    /// Settings: one text field per hotkey, active sub-tab, custom log path, online fields, and status.
    pub settings_edits: Vec<TextEdit>,
    pub hotkey_recording: Option<usize>,
    pub settings_client_log: TextEdit,
    pub settings_league: TextEdit,
    pub settings_poesessid: TextEdit,
    pub settings_tab: usize,
    pub settings_status: String,
    /// Economy & Online Tools state.
    pub econ_tab: usize,
    pub econ_category: Option<crate::economy::Category>,
    pub econ_sort: usize,
    pub econ_search: TextEdit,
    pub econ_version_seen: u64,
    /// The title bar's one-word economy state, refreshed only when the market or the
    /// league setting changes: reading it used to clone the whole snapshot per rebuild.
    pub econ_league: String,
    pub econ_has_prices: bool,
    /// The economy version and settings league the cached label was built from.
    pub econ_label_version: u64,
    pub econ_label_league: String,
    pub econ_status: String,
    pub econ_refresh_job: Arc<crate::scanner::Job<Result<crate::economy::EconomySnapshot, String>>>,
    pub econ_trade_job: Arc<crate::scanner::Job<Result<crate::economy::TradeListingSummary, String>>>,
    pub econ_trade_result: Option<crate::economy::TradeListingSummary>,
    pub econ_trade_status: String,
    pub econ_trade_ilvl: bool,
    pub econ_stash_entries: Vec<crate::economy::ValuedEntry>,
    pub econ_link_label: TextEdit,
    pub econ_link_url: TextEdit,
    /// Build screen: the imported build, its code field, and the highlighted nodes.
    pub build: Option<crate::build::Build>,
    pub build_code: TextEdit,
    pub build_status: String,
    pub build_allocated: std::collections::HashSet<u32>,
    pub ggg_build_path: TextEdit,
    pub ggg_build_status: String,
    /// Guides: imported index, current selection, search, and last status.
    pub guide_keys: Vec<crate::guides::Guide>,
    pub guide_selected: Option<String>,
    pub guide_search: TextEdit,
    /// The block a guide's reader starts at (a contents jump), not persisted.
    pub guide_from: Option<usize>,
    pub guides_status: String,
    /// The library rows matching the search, built in `guides_page::poll` so a redraw does
    /// not read the guides off disk, and the query + library generation they were built for.
    pub guide_matches: Vec<crate::guides_page::GuideMatch>,
    pub guide_matches_query: String,
    pub guide_matches_generation: u64,
    /// The selected guide's text, kept so a redraw does not re-read it either.
    pub guide_text: String,
    pub guide_text_key: Option<String>,
    pub guide_text_generation: u64,
    /// Loot filter editor.
    pub filter: Option<crate::filter::FilterFile>,
    pub filter_path: Option<std::path::PathBuf>,
    pub filter_search: TextEdit,
    pub filter_rejects_only: bool,
    pub filter_disabled_only: bool,
    pub filter_alerts_only: bool,
    pub filter_kind: Option<crate::filter::Kind>,
    pub filter_section: Option<String>,
    pub filter_selected: Option<usize>,
    pub filter_applied_keys: Vec<String>,
    pub filter_saved_disabled: std::collections::BTreeMap<String, Vec<String>>,
    pub filter_test_match: Option<crate::filter::ItemMatch>,
    pub filter_reload_job: Arc<crate::scanner::Job<String>>,
    pub filter_show_raw: bool,
    pub filter_status: String,
    /// Interactive mascot in the control window.
    pub mascot: crate::mascot::Mascot,
    /// The control window's client size in points, reported by `on_layout`. The mascot
    /// stays inside it, so it can be neither dragged nor restored out of the window.
    pub window_size: Option<(f32, f32)>,
}

impl State {
    pub fn new(
        mode: Mode,
        hud: Hud,
        tx: SyncSender<Cmd>,
        settings: Settings,
        overlays: crate::platform::OverlayWindows,
        preset_index: Arc<AtomicUsize>,
        page_index: Arc<AtomicUsize>,
    ) -> Self {
        let macros = settings.macros.clone();
        let macro_edits: Vec<TextEdit> = macros.iter().map(|m| TextEdit::new(m.as_str())).collect();
        // Built before `settings` is moved into the struct.
        let settings_edits = crate::settings_page::edits_from(&settings);
        let settings_client_log =
            TextEdit::new(settings.client_log.clone().unwrap_or_default());
        let settings_league = TextEdit::new(settings.league.clone());
        let settings_poesessid = TextEdit::new(settings.poesessid.clone());
        let visible = match mode {
            Mode::Controls => false,
            Mode::TreeWindow => false,
            Mode::Overlay => hud.overlay_enabled(),
            Mode::RegexOverlay => hud.regex_overlay_enabled(),
            Mode::Notes => hud.notes_enabled(),
            Mode::Speedrun => hud.speedrun_enabled(),
            Mode::Whiteboard => hud.whiteboard_enabled(),
            Mode::Wheel => hud.wheel_enabled(),
            Mode::Keyboard => hud.keyboard_enabled(),
            Mode::Item => hud.item_enabled(),
            Mode::ScanOverlay => hud.scan_enabled(),
            Mode::HudComposite => true,
            Mode::ClassPicker => hud.class_picker_enabled(),
            Mode::Dock => hud.dock_enabled(),
        };
        let wheel_items = settings.wheel_items.clone();
        // Read the note once: a file that cannot be decoded is `None`, and the flag stops
        // `poll_notes` from writing the empty text back over the only copy.
        let notes_text = crate::notes::load();
        let notes_load_failed = notes_text.is_none();
        let notes_text = notes_text.unwrap_or_default();
        Self {
            mode,
            page_index,
            hud,
            tx,
            settings,
            overlays,
            visible,
            composite_sig: (0, 0, 0, false, 0, false, 0, None, 0, 0),
            item_version_seen: 0,
            layout_version_seen: 0,
            layout_drag_start: None,
            page_seen: Page::Campaign.index(),
            presets: crate::regex::load_presets(),
            regex_filter: crate::regex::RegexFilter::All,
            search_mode: SearchMode::Saved,
            preset_index,
            preset_editing: false,
            preset_edit_for: usize::MAX,
            preset_name: TextEdit::new(""),
            preset_category: TextEdit::new(""),
            preset_slots: (0..8).map(|_| TextEdit::new("")).collect(),
            preset_enabled: true,
            preset_shared: Arc::new(Mutex::new(Vec::new())),
            preset_version_seen: 0,
            preset_status: String::new(),
            preset_confirm_delete: false,
            last_action: String::new(),
            feedback_gen: 0,
            campaign_version_seen: 0,
            lore_version_seen: 0,
            lore_show_seen: 0,
            lore_dismiss_seen: 0,
            lore_showing_seen: false,
            lore_until: None,
            lore_sliver_until: None,
            lore_area: String::new(),
            lore_peeking: false,
            lore_lip_hover_since: None,
            lore_peek_since: None,
            lore_rect: None,
            lore_pointer: None,
            lore_epoch: 0,
            lore_enabled_seen: true,
            game_rect_seen: 0,
            confirm_campaign: false,
            confirm_settings: false,
            builder: crate::regex::Builder::default(),
            builder_search: TextEdit::new(""),
            builder_custom: TextEdit::new(""),
            builder_status: String::new(),
            builder_save_slot_open: false,
            tablet_mods: crate::regex::modifiers(crate::regex::Mode::Tablet),
            waystone_mods: crate::regex::modifiers(crate::regex::Mode::Waystone),
            relic_mods: crate::regex::modifiers(crate::regex::Mode::Relic),
            notes: {
                let mut edit = TextEdit::new(notes_text.clone());
                edit.text = notes_text.clone();
                edit
            },
            notes_saved: notes_text,
            notes_load_failed,
            notes_dirty_at: None,
            notes_checklist_mode: false,
            notes_click_through: false,
            helper_windows: None,
            wheel_shared: Arc::new(Mutex::new(wheel_items)),
            alt_hide_shared: None,
            dock_enabled_shared: None,
            class_picker_class: None,
            dock_sig: (0, false, 0, 0),
            speedrun: crate::speedrun::Shared::new(),
            speedrun_text: crate::speedrun::format(Duration::ZERO),
            speedrun_version_seen: 0,
            speedrun_best_version_seen: 0,
            speedrun_enabled_seen: false,
            speedrun_new_pb_seen: false,
            speedrun_pb_flash_until: None,
            speedrun_hotkeys_open: false,
            confirm_clear_pb: false,
            macros: macros.clone(),
            macro_edits,
            macros_shared: Arc::new(Mutex::new(macros)),
            macro_status: String::new(),
            craft_class: "Ring".to_string(),
            craft_base: None,
            craft_search: TextEdit::new(""),
            craft_ilvl: 80,
            craft_rarity: crate::crafting::ItemRarity::Rare,
            craft_rolls: Vec::new(),
            craft_seed: 1,
            craft_status: String::new(),
            craft_omen: crate::crafting::CraftOmen::None,
            craft_essence_idx: 0,
            craft_essence_search: TextEdit::new(""),
            craft_show_pool: false,
            craft_history: Vec::new(),
            craft_sim_target: TextEdit::new(""),
            craft_sim_result: None,
            tree_zoom: 1.0,
            tree_pan: (0.0, 0.0),
            tree_drag_pan: (0.0, 0.0),
            tree_pointer: (0.0, 0.0),
            tree_hover: None,
            tree_selected: None,
            tree_search: TextEdit::new(""),
            tree_plan_seen: crate::tree::plan_version(),
            liquid_owned: Vec::new(),
            liquid_counts: std::collections::BTreeMap::new(),
            liquid_custom_recipes: Vec::new(),
            liquid_recipes: crate::instilling::merged_recipes(&[]),
            liquid_search: TextEdit::new(""),
            liquid_craftable_only: false,
            liquid_status: String::new(),
            liquid_draft: None,
            souls_matches: Vec::new(),
            souls_lines: Vec::new(),
            souls_status: String::new(),
            souls_tier: crate::souls::DesecrateTier::All,
            souls_omen: crate::souls::OmenFilter::All,
            souls_tag: None,
            souls_compact: true,
            souls_browse_pool: false,
            souls_expanded: std::collections::HashSet::new(),
            souls_search: TextEdit::new(""),
            scan_lines: Vec::new(),
            scan_text: String::new(),
            scan_status: String::new(),
            scan_content: None,
            scan_job: Arc::new(Default::default()),
            souls_job: Arc::new(Default::default()),
            // Deliberately not probed here: State is built for every window, and the
            // OCR engine is a COM object. The scanner asks when it needs to.
            scan_language: String::new(),
            scan_x: TextEdit::new(""),
            scan_y: TextEdit::new(""),
            scan_w: TextEdit::new(""),
            scan_h: TextEdit::new(""),
            settings_edits,
            hotkey_recording: None,
            settings_client_log,
            settings_league,
            settings_poesessid,
            settings_tab: 0,
            settings_status: String::new(),
            econ_tab: 0,
            econ_category: None,
            econ_sort: 0,
            econ_search: TextEdit::new(""),
            econ_version_seen: crate::economy::version(),
            econ_league: "Standard".to_string(),
            econ_has_prices: false,
            // Never equal to a real version, so the first poll fills the label in.
            econ_label_version: u64::MAX,
            econ_label_league: String::new(),
            econ_status: String::new(),
            econ_refresh_job: Arc::new(Default::default()),
            econ_trade_job: Arc::new(Default::default()),
            econ_trade_result: None,
            econ_trade_status: String::new(),
            econ_trade_ilvl: true,
            econ_stash_entries: Vec::new(),
            econ_link_label: TextEdit::new(""),
            econ_link_url: TextEdit::new(""),
            build: None,
            build_code: TextEdit::new(""),
            build_status: String::new(),
            build_allocated: std::collections::HashSet::new(),
            ggg_build_path: TextEdit::new(""),
            ggg_build_status: String::new(),
            guide_keys: crate::guides::list(),
            guide_selected: None,
            guide_matches: Vec::new(),
            guide_matches_query: String::new(),
            // Never equal to a real generation, so the first poll builds the rows.
            guide_matches_generation: u64::MAX,
            guide_text: String::new(),
            guide_text_key: None,
            guide_text_generation: u64::MAX,
            layout_card: "hud",
            diag_status: String::new(),
            diag_job: Arc::new(Default::default()),
            saved: None,
            state_dirty: false,
            state_written_at: None,
            guide_search: TextEdit::new(""),
            guide_from: None,
            guides_status: String::new(),
            whiteboard: crate::whiteboard::Board::default(),
            filter: None,
            filter_path: None,
            filter_search: TextEdit::new(""),
            filter_rejects_only: false,
            filter_disabled_only: false,
            filter_alerts_only: false,
            filter_kind: None,
            filter_section: None,
            filter_selected: None,
            filter_applied_keys: Vec::new(),
            filter_saved_disabled: std::collections::BTreeMap::new(),
            filter_test_match: None,
            filter_reload_job: Arc::new(Default::default()),
            filter_show_raw: false,
            filter_status: String::new(),
            mascot: crate::mascot::Mascot::new(),
            window_size: None,
        }
    }

    fn send(&self, cmd: Cmd) {
        crate::engine::send_cmd(&self.tx, cmd);
    }

    /// Send an engine command from a page (settings, scanner calibration).
    pub fn command(&self, cmd: Cmd) {
        self.send(cmd);
    }

    /// Take the values that were saved last run into this window's fields.
    pub fn apply_saved(&mut self, saved: &crate::state_store::AppState) {
        self.liquid_owned = saved.liquids.clone();
        self.liquid_counts = saved.liquid_counts.clone();
        if self.liquid_counts.is_empty() && !self.liquid_owned.is_empty() {
            for key in &self.liquid_owned {
                if let Some(found) = crate::instilling::emotion(key) {
                    self.liquid_counts.insert(found.key.to_string(), 1);
                }
            }
        }
        crate::liquids_page::reload(self);
        self.hud.compact.store(saved.campaign_compact, Ordering::Relaxed);
        self.hud.lore_enabled.store(saved.campaign_lore, Ordering::Relaxed);
        self.lore_enabled_seen = saved.campaign_lore;
        self.mascot.apply_saved(saved.mascot.as_ref());
        // A saved key that is a path (`..\\x`, an absolute path) is not a guide: the reader
        // would open it, so it is dropped rather than selected.
        self.guide_selected = saved
            .guide
            .clone()
            .filter(|key| crate::guides::valid_key(key));
        if let Some(speedrun) = &saved.speedrun {
            self.speedrun
                .restore_best(speedrun.best_ms, &speedrun.splits);
        }
        if let Some(build) = &saved.build {
            if !build.code.trim().is_empty() {
                self.build_code.text = build.code.clone();
                crate::build_page::import(self);
            }
            if !build.allocated.is_empty() {
                self.build_allocated = build.allocated.iter().copied().collect();
            }
        }
        if let Some(filter) = &saved.filter {
            self.filter_path = filter.path.as_ref().map(std::path::PathBuf::from);
            self.filter_saved_disabled = filter.disabled_by_path.clone();
        }
    }

    /// Note that something worth remembering changed.
    pub fn mark_state_dirty(&mut self) {
        self.state_dirty = true;
    }

    /// Copy the current values into the shared state and write it, at most twice a second.
    pub fn flush_state(&mut self) {
        let Some(shared) = self.saved.clone() else {
            self.state_dirty = false;
            return;
        };
        let plan = crate::tree::plan_snapshot();
        let snapshot = {
            let mut guard = shared.lock().unwrap_or_else(|e| e.into_inner());
            guard.schema = crate::state_store::SCHEMA;
            guard.page = Some(self.page().key().to_string());
            guard.liquids = self.liquid_owned.clone();
            guard.liquid_counts = self.liquid_counts.clone();
            guard.guide = self.guide_selected.clone();
            guard.plan = Some(crate::state_store::PlanState {
                class: plan.class,
                ascendancy: plan.ascendancy,
                level: plan.level,
                quests: plan.quests,
                boon: plan.boon,
                martyr: plan.martyr,
                allocated: plan.allocated.iter().copied().collect(),
            });
            guard.build = Some(crate::state_store::BuildState {
                code: self.build_code.text.clone(),
                allocated: self.build_allocated.iter().copied().collect(),
            });
            guard.overlays = crate::app::layout_snapshot();
            guard.campaign_compact = self.hud.compact();
            guard.campaign_lore = self.hud.lore_enabled();
            guard.mascot = Some(self.mascot.to_saved());
            guard.speedrun = Some(crate::state_store::SpeedrunState {
                best_ms: self.speedrun.publish_best(),
                splits: self.speedrun.publish_best_splits(),
            });
            guard.filter = Some(crate::state_store::FilterState {
                path: self
                    .filter_path
                    .as_ref()
                    .map(|p| p.to_string_lossy().to_string()),
                disabled_by_path: self.filter_saved_disabled.clone(),
            });
            guard.clone()
        };
        if let Err(error) = crate::state_store::save(&snapshot) {
            crate::log::line(format!("state: could not save: {error:#}"));
        }
        self.state_dirty = false;
        self.state_written_at = Some(Instant::now());
    }

    pub fn selected_preset(&self) -> usize {
        self.preset_index.load(Ordering::Relaxed)
    }

    pub fn page(&self) -> Page {
        let page = Page::from_index(self.page_index.load(Ordering::Relaxed));
        if page.is_enabled() {
            page
        } else {
            Page::Campaign
        }
    }

    /// Used by the wheel, which runs in its own window's state.
    pub fn open_page(&self, page: Page) {
        let target = if page.is_enabled() { page } else { Page::Campaign };
        self.page_index.store(target.index(), Ordering::Relaxed);
    }

    pub fn toggle_campaign_hud(&self) {
        let now = self.hud.overlay_enabled();
        let next = !now;
        self.hud.enabled.store(next, Ordering::Relaxed);
        self.send(Cmd::SetOverlay(next));
    }

    pub fn toggle_regex_overlay(&self) {
        let next = !self.hud.regex_overlay_enabled();
        self.hud.regex_enabled.store(next, Ordering::Relaxed);
        crate::log::line(format!(
            "regex: cheatsheet {}",
            if next { "on" } else { "off" }
        ));
    }

    pub fn toggle_notes(&self) {
        let now = self.hud.notes_enabled();
        let next = !now;
        self.hud.notes_enabled.store(next, Ordering::Relaxed);
        if let Some(helpers) = &self.helper_windows {
            crate::platform::set_helper_click_through(helpers, crate::platform::Helper::Notes, false);
            crate::platform::set_helper_visible(helpers, crate::platform::Helper::Notes, next);
        }
    }

    pub fn toggle_timer(&self) {
        let now = self.hud.speedrun_enabled();
        let next = !now;
        self.hud.speedrun_enabled.store(next, Ordering::Relaxed);
        crate::log::line(format!(
            "speedrun: overlay {}",
            if next { "on" } else { "off" }
        ));
    }

    pub fn speedrun_toggle_run(&self) {
        let mut now_running = false;
        let mut elapsed = Duration::ZERO;
        self.speedrun.update(|t| {
            t.toggle();
            now_running = t.is_running();
            elapsed = t.elapsed();
        });
        if now_running {
            self.hud.speedrun_enabled.store(true, Ordering::Relaxed);
        }
        crate::log::line(format!(
            "speedrun: {} at {}",
            if now_running { "running" } else { "paused" },
            crate::speedrun::format_clock(elapsed),
        ));
    }

    pub fn speedrun_manual_split(&self) {
        let area = self.hud.current_area_name();
        let mut recorded = None;
        self.speedrun.update(|t| {
            let label = if area.trim().is_empty() {
                format!("Split {}", t.snapshot().splits.len() + 1)
            } else {
                area.clone()
            };
            recorded = t.split_on(&label);
        });
        if let Some(split) = recorded {
            crate::log::line(format!(
                "speedrun: manual split on {} at {}",
                split.zone,
                crate::speedrun::format_clock(split.at),
            ));
        }
    }

    pub fn speedrun_finish_run(&self) {
        let area = self.hud.current_area_name();
        let mut done = None;
        let mut is_pb = false;
        self.speedrun.update(|t| {
            let final_zone = (!area.trim().is_empty()).then_some(area.as_str());
            done = t.finish_run(final_zone);
            is_pb = t.snapshot().new_pb;
        });
        if let Some(total) = done {
            crate::log::line(format!(
                "speedrun: finished at {}{}",
                crate::speedrun::format_clock(total),
                if is_pb { " (NEW PB)" } else { "" },
            ));
        }
    }

    pub fn speedrun_reset_run(&self) {
        self.speedrun.update(|t| t.reset());
        crate::log::line("speedrun: reset");
    }

    pub fn speedrun_clear_pb(&mut self) {
        self.confirm_clear_pb = false;
        self.speedrun.update(|t| t.clear_best());
        self.mark_state_dirty();
        crate::log::line("speedrun: cleared PB");
    }

    pub fn toggle_whiteboard(&self) {
        let now = self.hud.whiteboard_enabled();
        let next = !now;
        self.hud.whiteboard_enabled.store(next, Ordering::Relaxed);
        if let Some(helpers) = &self.helper_windows {
            crate::platform::set_helper_visible(helpers, crate::platform::Helper::Whiteboard, next);
        }
    }

    pub fn toggle_wheel(&self) {
        let now = self.hud.wheel_enabled();
        let next = !now;
        self.hud.wheel_enabled.store(next, Ordering::Relaxed);
        if let Some(helpers) = &self.helper_windows {
            crate::platform::set_helper_visible(helpers, crate::platform::Helper::Wheel, next);
        }
    }

    pub fn toggle_keyboard(&self) {
        let now = self.hud.keyboard_enabled();
        self.hud.keyboard_enabled.store(!now, Ordering::Relaxed);
    }

    pub fn toggle_class_picker(&self) {
        if !crate::features::CLASS_PICKER {
            return;
        }
        let now = self.hud.class_picker_enabled();
        let next = !now;
        self.hud.class_picker_enabled.store(next, Ordering::Relaxed);
        if let Some(helpers) = &self.helper_windows {
            crate::platform::set_helper_visible(helpers, crate::platform::Helper::ClassPicker, next);
        }
    }

    /// Paste regex slot `slot` of the selected preset into whatever window has focus.
    ///
    /// The dock is a non-activating window, so clicking one of its chips keeps Path of Exile 2
    /// in front; the clipboard plus `Ctrl+A`/`Ctrl+V` therefore land in the game's open search
    /// box. This is the click-only route to the cheatsheet, for when the `Shift+N` chord does
    /// not fire (or for anyone who would rather not use it).
    pub fn paste_regex_slot(&mut self, slot: u8) {
        let index = self.selected_preset();
        let text = self
            .preset_shared
            .lock()
            .ok()
            .and_then(|list| crate::regex::slot_text(&list, index, slot));
        let Some(text) = text else {
            self.last_action = format!("Search {slot} is empty");
            crate::log::line(format!("dock: search {slot} is empty"));
            return;
        };
        if crate::platform::copy_to_clipboard(&text) {
            crate::platform::send_paste(true);
            self.last_action = format!("Pasted search {slot} into the game");
            crate::log::line(format!("dock: pasted search {slot} ({} chars)", text.len()));
        } else {
            self.last_action = "Clipboard is busy — try again".into();
        }
    }

    /// Put the current zone's story back on screen: the dock button and `Shift+F2`.
    ///
    /// One gesture, one meaning. The automatic switch lives on the Campaign page, so
    /// pressing this can never silently turn the companion off, which is what made the old
    /// toggle so easy to get wrong when the card had already timed out.
    pub fn show_lore(&mut self) {
        self.hud.request_lore_show();
        crate::log::line("lore: show requested");
    }

    /// The Lore companion's automatic switch: the Campaign page's "Lore" toggle.
    ///
    /// It flips the stored setting and nothing else, so its highlight always says what the
    /// next click will do. Switching on replays the current card; switching off also takes
    /// down whatever is showing, folded reminder included.
    ///
    /// This is deliberately *not* what the dock button or `Shift+F2` do: those are "show
    /// this zone's story", which is the action a player reaches for after missing the card.
    pub fn toggle_lore(&mut self) {
        let next = !self.hud.lore_enabled();
        self.hud.lore_enabled.store(next, Ordering::Relaxed);
        if next {
            self.hud.request_lore_show();
            crate::log::line("lore: companion on (showing the current card)");
        } else {
            self.hud.request_lore_dismiss();
            crate::log::line("lore: companion off");
        }
        self.mark_state_dirty();
    }

    /// Unlock overlays for direct dragging, or return them to click-through HUD mode.
    pub fn set_layout_edit_mode(&mut self, enabled: bool) {
        self.hud.layout_edit_mode.store(enabled, Ordering::Relaxed);
        self.hud.layout_version.fetch_add(1, Ordering::Relaxed);
        if !enabled {
            self.layout_drag_start = None;
        }
        if let Ok(handles) = self.overlays.lock() {
            for entry in handles.iter() {
                let _ = entry.handle.set_click_through(!enabled);
                if let Some(hwnd) = entry.raw().or_else(|| crate::platform::hwnd_of(&entry.handle)) {
                    crate::platform::enforce_overlay_styles(hwnd, !enabled);
                }
            }
        }
    }
}

fn live_hotkeys(s: &State) -> crate::config::Hotkeys {
    s.hud
        .hotkeys_live
        .lock()
        .map(|g| g.clone())
        .unwrap_or_else(|_| s.settings.hotkeys.clone())
}

/// Write a composed regex search string directly into slot `slot` (1..=8) of the active preset.
pub fn save_builder_to_slot(s: &mut State, slot: usize, value: String) {
    let index = s.selected_preset();
    let Some(preset) = s.presets.get_mut(index) else {
        s.builder_status = "No regex preset selected".into();
        return;
    };
    let preset_name = preset.name.clone();
    crate::regex::set_slot_text(preset, slot, value);
    if s.preset_editing && s.preset_edit_for == index {
        preset_load_fields(s, index);
    }
    *s.preset_shared.lock().unwrap_or_else(|e| e.into_inner()) = s.presets.clone();
    s.hud.preset_version.fetch_add(1, Ordering::Release);
    match crate::regex::save_presets(&s.presets) {
        Ok(()) => {
            s.builder_save_slot_open = false;
            s.builder_status.clear();
            s.feedback_gen = s.feedback_gen.wrapping_add(1);
            s.last_action = format!("Saved to {preset_name} · Shift+{slot}");
        }
        Err(error) => {
            s.builder_status = format!("Could not save slot {slot}: {error:#}");
        }
    }
}

/// Re-read externally-owned state once per frame; `true` re-runs the view.
pub fn poll(s: &mut State, _t: f64, tx: &mut Tx) -> bool {
    let wake_ms = match s.mode {
        Mode::HudComposite => {
            if s.hud.speedrun_enabled() && s.speedrun.with(|t| t.is_running()) {
                50
            } else {
                80
            }
        }
        Mode::Dock
        | Mode::Overlay
        | Mode::RegexOverlay
        | Mode::Item
        | Mode::ScanOverlay => 80,
        Mode::Speedrun => {
            if s.speedrun.with(|t| t.is_running()) {
                50
            } else {
                120
            }
        }
        Mode::Controls => {
            if s.page() == Page::Campaign && s.speedrun.with(|t| t.is_running()) {
                80
            } else {
                120
            }
        }
        Mode::TreeWindow
        | Mode::Notes
        | Mode::Whiteboard
        | Mode::Wheel
        | Mode::Keyboard
        | Mode::ClassPicker => 120,
    };
    tx.wake_after(Duration::from_millis(wake_ms));
    match s.mode {
        // The wheel can change the page, so the control window must notice.
        Mode::Controls => {
            poll_state(s);
            preset_sync(s);
            if let Some(text) = s.diag_job.take() {
                s.diag_status = text;
            }
            let mut redraw = poll_scan(s);
            redraw |= s.mascot.poll();
            if let Some((width, height)) = s.window_size {
                if s.mascot.clamp_to(width, height) {
                    s.mark_state_dirty();
                    redraw = true;
                }
            }
            redraw |= crate::souls_page::poll(s);
            if crate::features::ECONOMY {
                redraw |= crate::economy_page::poll(s);
                redraw |= poll_economy_label(s);
            }
            redraw |= crate::guides_page::poll(s);
            redraw |= crate::filter_page::poll(s);
            redraw |= poll_campaign(s);
            // Persist any PB change recorded from hotkeys, Dock, or auto-finish immediately.
            let pb_ver = s.speedrun.best_version();
            if pb_ver != s.speedrun_best_version_seen {
                s.speedrun_best_version_seen = pb_ver;
                s.flush_state();
                redraw = true;
            }
            let timer_on = s.hud.speedrun_enabled();
            if timer_on != s.speedrun_enabled_seen {
                s.speedrun_enabled_seen = timer_on;
                redraw = true;
            }
            if s.page() == Page::Campaign && poll_speedrun_tick(s) {
                redraw = true;
            }
            // The dock switches the shared lore flag from another window; persist it here.
            let lore_on = s.hud.lore_enabled();
            if lore_on != s.lore_enabled_seen {
                s.lore_enabled_seen = lore_on;
                // Write now rather than debounce: the click happened in a window that
                // cannot save, and closing the app right after must keep the choice.
                s.flush_state();
                redraw = true;
            }
            // The overlay owns the card's clock; mirror its visibility so the Story card
            // can offer Dismiss only while there is something to dismiss.
            let lore_showing = s.hud.lore_showing();
            if lore_showing != s.lore_showing_seen {
                s.lore_showing_seen = lore_showing;
                redraw = true;
            }
            if s.hotkey_recording.is_some() && s.hud.game_focused() {
                s.hotkey_recording = None;
                crate::hotkeys::set_capturing(false);
                redraw = true;
            }
            let now = s.page().index();
            if now != s.page_seen {
                s.page_seen = now;
                if s.hotkey_recording.is_some() {
                    s.hotkey_recording = None;
                    crate::hotkeys::set_capturing(false);
                }
                s.mark_state_dirty();
                redraw = true;
            }
            if plan_changed(s) {
                s.mark_state_dirty();
                redraw = true;
            }
            let iv = s.hud.item_version.load(Ordering::Relaxed);
            if iv != s.item_version_seen {
                s.item_version_seen = iv;
                redraw = true;
            }
            let lv = s.hud.layout_version.load(Ordering::Relaxed);
            if lv != s.layout_version_seen {
                s.layout_version_seen = lv;
                s.mark_state_dirty();
                redraw = true;
            }
            redraw
        }
        // The other tree window may have changed the shared plan.
        Mode::TreeWindow => plan_changed(s),
        Mode::Notes => poll_notes(s),
        Mode::Speedrun => poll_speedrun(s),
        Mode::Whiteboard => poll_flag(s.hud.whiteboard_enabled(), &mut s.visible),
        Mode::Wheel => poll_flag(s.hud.wheel_enabled(), &mut s.visible),
        Mode::Keyboard => poll_flag(s.hud.keyboard_enabled(), &mut s.visible),
        Mode::Item => poll_flag(s.hud.item_enabled(), &mut s.visible),
        Mode::ScanOverlay => poll_flag(s.hud.scan_enabled(), &mut s.visible),
        Mode::Overlay => {
            let campaign_changed = poll_campaign(s);
            let lore_changed = poll_lore(s);
            let moved = poll_game_rect(s);
            poll_flag(s.hud.overlay_enabled(), &mut s.visible)
                || campaign_changed
                || lore_changed
                || moved
        }
        Mode::RegexOverlay => {
            sync_presets_from_shared(s) | poll_flag(s.hud.regex_overlay_enabled(), &mut s.visible)
        }
        Mode::ClassPicker => poll_flag(s.hud.class_picker_enabled(), &mut s.visible),
        Mode::Dock => {
            let presets_changed = sync_presets_from_shared(s);
            let expanded = s.hud.dock_expanded.load(Ordering::Relaxed);
            let timer_changed = expanded && s.hud.speedrun_enabled() && poll_speedrun_tick(s);
            let mask = u8::from(s.hud.overlay_enabled())
                | (u8::from(s.hud.regex_overlay_enabled()) << 1)
                | (u8::from(s.hud.notes_enabled()) << 2)
                | (u8::from(s.hud.speedrun_enabled()) << 3)
                | (u8::from(s.hud.whiteboard_enabled()) << 4)
                | (u8::from(s.hud.wheel_enabled()) << 5)
                | (u8::from(s.hud.class_picker_enabled()) << 6)
                | (u8::from(s.hud.dock_enabled()) << 7);
            let sig = (
                mask,
                expanded,
                s.selected_preset(),
                s.hud.preset_version.load(Ordering::Acquire),
            );
            // The Lore button lights while a card is up, so the dock has to notice the
            // overlay's flag changing even when nothing else moved.
            let lore_showing = s.hud.lore_showing();
            let lore_changed = lore_showing != s.lore_showing_seen;
            if lore_changed {
                s.lore_showing_seen = lore_showing;
            }
            let vis_changed = poll_flag(s.hud.dock_enabled(), &mut s.visible);
            if vis_changed || presets_changed || timer_changed || lore_changed || sig != s.dock_sig {
                s.dock_sig = sig;
                true
            } else {
                false
            }
        }
        Mode::HudComposite => {
            let presets_changed = sync_presets_from_shared(s);
            let lore_changed = poll_lore(s);
            let moved = poll_game_rect(s);
            let speedrun_on = s.hud.speedrun_enabled();
            let edit_mode = s.hud.layout_edit_mode.load(Ordering::Relaxed);
            let speedrun_changed = (speedrun_on || edit_mode) && poll_speedrun_tick(s);
            let mask = u16::from(s.hud.overlay_enabled())
                | (u16::from(s.hud.regex_overlay_enabled()) << 1)
                | (u16::from(s.hud.item_enabled()) << 2)
                | (u16::from(s.hud.scan_enabled()) << 3)
                | (u16::from(s.hud.keyboard_enabled()) << 4)
                | (u16::from(s.hud.alt_hidden()) << 5)
                | (u16::from(edit_mode) << 6)
                | (u16::from(s.hud.game_focused()) << 7)
                | (u16::from(speedrun_on) << 8);
            let sig = (
                mask,
                s.hud.item_version.load(Ordering::Relaxed),
                s.selected_preset(),
                s.hud.compact(),
                s.hud.layout_version.load(Ordering::Relaxed),
                s.hud.in_endgame(),
                // The mission bar and the conditional reward / next rows are structure,
                // not live text, so a new step must rebuild this view.
                s.hud.campaign_version.load(Ordering::Relaxed),
                // The story surface is structure too: which shape, and which beat.
                lore_surface_kind(s).map(|kind| kind as u8),
                s.lore_epoch,
                s.hud.preset_version.load(Ordering::Acquire),
            );
            let econ_ver = crate::economy::version();
            if presets_changed || sig != s.composite_sig || econ_ver != s.econ_version_seen {
                s.composite_sig = sig;
                s.econ_version_seen = econ_ver;
                true
            } else {
                lore_changed || moved || speedrun_changed
            }
        }
    }
}

/// Pull updated presets from `preset_shared` when `hud.preset_version` advances.
fn sync_presets_from_shared(s: &mut State) -> bool {
    let ver = s.hud.preset_version.load(Ordering::Acquire);
    if ver != s.preset_version_seen {
        s.preset_version_seen = ver;
        if let Ok(list) = s.preset_shared.lock() {
            if !list.is_empty() {
                s.presets = list.clone();
                return true;
            }
        }
    }
    false
}

/// The shared tree plan changed since this window last rendered it.
fn plan_changed(s: &mut State) -> bool {
    let now = crate::tree::plan_version();
    if now != s.tree_plan_seen {
        s.tree_plan_seen = now;
        return true;
    }
    false
}

/// `hud.campaign_version` changed: the route moved, a step was ticked, or the mission
/// changed. The mission bar is structure rather than text, so the view has to re-run.
fn poll_campaign(s: &mut State) -> bool {
    let ver = s.hud.campaign_version.load(Ordering::Acquire);
    if ver != s.campaign_version_seen {
        s.campaign_version_seen = ver;
        return true;
    }
    false
}

/// Refresh the title bar's two economy facts when the market or the league setting changed.
///
/// `economy::snapshot` clones every `MarketItem` (three Strings each), so it must not run
/// from the view: a rebuild happens on every keystroke and every mascot blink, and the title
/// bar only needs the league name and whether there are prices at all.
fn poll_economy_label(s: &mut State) -> bool {
    let version = crate::economy::version();
    let league = s.settings.league.trim().to_string();
    if version == s.econ_label_version && league == s.econ_label_league {
        return false;
    }
    let snap = crate::economy::snapshot();
    s.econ_has_prices = !snap.items.is_empty();
    s.econ_league = crate::economy_page::active_league(s, &snap);
    s.econ_label_version = version;
    s.econ_label_league = league;
    true
}

/// How long the story card stays on screen. Long enough to read three short lines,
/// short enough that it is gone before the next pack of monsters.
pub const LORE_SECONDS: u64 = 10;

/// How long the folded reminder stays under the campaign HUD after the card expires.
///
/// Long enough to finish reading at the next calm moment, short enough that it is gone
/// before the next zone: the reminder is a courtesy, not furniture.
pub const LORE_SLIVER_SECONDS: u64 = 30;

/// A pause on the folded reminder that unfolds the card again.
const LORE_PEEK_DWELL: Duration = Duration::from_millis(300);
/// An unfold lasts at least this long, so one stray sample cannot snap it shut.
const LORE_PEEK_MIN: Duration = Duration::from_millis(1200);
/// While the pointer rests on a live card the clock never runs closer than this, so the
/// card cannot disappear under someone who is reading it.
const LORE_HOLD: Duration = Duration::from_millis(2000);
/// Gap between the campaign HUD card and the story surface when stacked; kept for legacy timer migration.
const LORE_GAP: f32 = 10.0;
/// Inset from the game window's top-right corner for the story card and folded tab.
const LORE_INSET: f32 = 24.0;
/// The folded reminder is a tab, not a card: one line, one glyph.
const LORE_LIP_W: f32 = 168.0;
/// Slack around the tab for the hit test. It is a small target and there is no window
/// under it to catch a near miss.
const LORE_LIP_SLOP: f32 = 6.0;
/// Safe upper bound for the card's height, used to keep it above the screen's bottom edge.
const LORE_HEIGHT_ESTIMATE: f32 = 240.0;

/// How far the pointer may drift between two samples and still count as resting. A hand
/// on a mouse is never perfectly still; a sweep across the corner moves far more.
const LORE_JITTER: f32 = 4.0;

/// The story surface's clock: start a beat when a new place is published, fold it into the
/// reminder when it expires, unfold it while the player pauses on the reminder, and hold it
/// while they read it.
///
/// Re-publishing a step change never restarts the card. The pointer is sampled here once
/// per frame because the overlay is click-through: there are no mouse events to rely on.
fn poll_lore(s: &mut State) -> bool {
    let now = Instant::now();
    let pointer = overlay_pointer(s);
    // Sweeping across the tab is not a request to read: the pause has to be a pause.
    let steady = match (pointer, s.lore_pointer) {
        (Some(now_at), Some(before)) => (now_at.0 - before.0).hypot(now_at.1 - before.1) <= LORE_JITTER,
        // The first sample has nothing to compare with, so it counts as still.
        (Some(_), None) => true,
        _ => false,
    };
    s.lore_pointer = pointer;
    let hovered = lore_hovered(s, pointer);
    let redraw = step_lore(s, now, hovered, steady);
    // Whether the full card is up, for the dock highlight and the Campaign page's Dismiss.
    // The unfolded reminder counts: the card really is on screen while the player reads it.
    let showing = lore_surface_kind(s) == Some(LoreSurface::Card);
    s.hud.set_lore_showing(showing);
    redraw
}

/// [`poll_lore`] without the clock or the pointer, so the state machine is testable.
/// `hovered` is "the pointer is on the surface", `steady` is "it is resting there".
fn step_lore(s: &mut State, now: Instant, hovered: bool, steady: bool) -> bool {
    let mut redraw = false;
    // A beat should never burn while the game is behind the control window. Leaving the
    // request unconsumed means the card plays the moment the player comes back.
    let visible_surface = s.mode == Mode::Overlay || s.hud.game_focused();
    let has_story = !s.hud.in_endgame() && !s.hud.lore_title.get().trim().is_empty();

    // A new place, a manual show, or a manual dismiss replaces the whole surface: a
    // reminder belongs to one zone, and the player has moved on from it.
    let forget_surface = |s: &mut State| {
        s.lore_until = None;
        s.lore_sliver_until = None;
        s.lore_area.clear();
        s.lore_peeking = false;
        s.lore_lip_hover_since = None;
        s.lore_peek_since = None;
        s.lore_rect = None;
    };

    // Manual replay. It ignores the automatic switch: asking for the card is explicit.
    let show = s.hud.lore_show_request.load(Ordering::Acquire);
    if show != s.lore_show_seen && visible_surface {
        s.lore_show_seen = show;
        if has_story {
            forget_surface(s);
            s.lore_epoch = s.lore_epoch.wrapping_add(1);
            s.lore_until = Some(now + Duration::from_secs(LORE_SECONDS));
            s.lore_area = s.hud.current_area_name();
            crate::log::line(format!("lore: manual show ({})", s.hud.lore_zone.get()));
            redraw = true;
        } else {
            crate::log::line("lore: manual show ignored (no zone story)");
        }
    }

    // Manual dismiss works whether or not a card is up, and never leaves a reminder
    // behind: the player just said they do not want it.
    let dismiss = s.hud.lore_dismiss_request.load(Ordering::Acquire);
    if dismiss != s.lore_dismiss_seen {
        s.lore_dismiss_seen = dismiss;
        let was_up = s.lore_until.is_some() || s.lore_sliver_until.is_some();
        forget_surface(s);
        if was_up {
            crate::log::line("lore: dismissed");
            redraw = true;
        }
    }

    // Automatic card for a new place, but only while the companion is switched on.
    let version = s.hud.lore_version.load(Ordering::Acquire);
    if version != s.lore_version_seen && visible_surface {
        s.lore_version_seen = version;
        forget_surface(s);
        if s.hud.lore_enabled() && has_story {
            s.lore_epoch = s.lore_epoch.wrapping_add(1);
            s.lore_until = Some(now + Duration::from_secs(LORE_SECONDS));
            s.lore_area = s.hud.current_area_name();
            redraw = true;
        }
    }

    // The surface belongs to the area it was made in. Walking into a zone this run has
    // already visited publishes no card, so `lore_version` cannot retire the previous one:
    // without this the tab keeps naming — and the hover keeps reopening — a place the player
    // has left. Pairing the surface with the live area name (rather than with `lore_zone`)
    // keeps zones whose route name differs from the zone table from looking abandoned. An
    // empty area name (a lobby, or a test) says nothing about where the player is.
    let area = s.hud.current_area_name();
    let area = area.trim();
    if !area.is_empty()
        && !s.lore_area.is_empty()
        && !area.eq_ignore_ascii_case(s.lore_area.trim())
        && (s.lore_until.is_some() || s.lore_sliver_until.is_some())
    {
        forget_surface(s);
        redraw = true;
    }

    // Reading holds the card open: the clock never gets closer than `LORE_HOLD`, so it
    // cannot vanish mid-sentence under a pointer that is resting on it. No redraw here:
    // the deadline moving changes nothing that is drawn until it actually expires.
    if let Some(until) = s.lore_until {
        if hovered && until.saturating_duration_since(now) < LORE_HOLD {
            s.lore_until = Some(now + LORE_HOLD);
        }
    }

    // Expiry folds the card into the reminder under the HUD, unless the player took it
    // down on purpose (that path already cleared the reminder) or the campaign is over.
    if let Some(until) = s.lore_until {
        if now >= until || s.hud.in_endgame() {
            s.lore_until = None;
            s.lore_rect = None;
            s.lore_peeking = false;
            s.lore_peek_since = None;
            s.lore_lip_hover_since = None;
            if !s.hud.in_endgame() && s.hud.lore_enabled() && has_story {
                s.lore_sliver_until = Some(now + Duration::from_secs(LORE_SLIVER_SECONDS));
            }
            redraw = true;
        }
    }

    // The reminder is allowed to expire, and goes at once when the companion is off. A
    // pause on it holds the clock, the way resting on the card does.
    if let Some(until) = s.lore_sliver_until {
        if (now >= until && !s.lore_peeking) || s.hud.in_endgame() || !s.hud.lore_enabled() {
            s.lore_sliver_until = None;
            s.lore_peeking = false;
            s.lore_peek_since = None;
            s.lore_lip_hover_since = None;
            s.lore_rect = None;
            redraw = true;
        }
    }

    // Pausing on the reminder unfolds the card again. `lore_rect` is the surface's own
    // laid-out box, which is all a click-through window can offer.
    if s.lore_sliver_until.is_some() && !s.lore_peeking {
        if hovered && steady {
            let since = *s.lore_lip_hover_since.get_or_insert(now);
            if now.saturating_duration_since(since) >= LORE_PEEK_DWELL {
                s.lore_peeking = true;
                s.lore_peek_since = Some(now);
                s.lore_lip_hover_since = None;
                crate::log::line(format!("lore: unfolded ({})", s.hud.lore_zone.get()));
                redraw = true;
            }
        } else if hovered {
            // On the tab but still moving: the pause has not started yet.
            s.lore_lip_hover_since = Some(now);
        } else {
            s.lore_lip_hover_since = None;
        }
    }

    // The unfold follows the pointer: leave the card and it folds back to the reminder.
    // `LORE_PEEK_MIN` keeps a single lost sample from snapping it shut.
    if s.lore_peeking {
        let since = *s.lore_peek_since.get_or_insert(now);
        if !hovered && now.saturating_duration_since(since) >= LORE_PEEK_MIN {
            s.lore_peeking = false;
            s.lore_peek_since = None;
            s.lore_rect = None;
            redraw = true;
        }
    }

    redraw
}

/// Whether the full card is the surface right now. The folded reminder is a different
/// shape, and the view asks [`lore_surface_kind`] for it.
fn lore_visible(s: &State) -> bool {
    s.lore_until.is_some() && !s.hud.in_endgame()
}

/// Which shape the story surface takes right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LoreSurface {
    /// The full card: the beat is playing, or the player unfolded the reminder.
    Card,
    /// The folded tab under the campaign HUD: the beat is over, the reminder is not.
    Lip,
}

/// The surface to draw, or `None` when there is nothing to say.
///
/// The reminder only exists while the companion is switched on; a manual replay ignores the
/// switch, because asking for the card is explicit.
fn lore_surface_kind(s: &State) -> Option<LoreSurface> {
    if s.hud.in_endgame() || s.hud.lore_title.get().trim().is_empty() {
        return None;
    }
    if lore_visible(s) || s.lore_peeking {
        return Some(LoreSurface::Card);
    }
    if s.hud.lore_enabled() && s.lore_sliver_until.is_some() {
        return Some(LoreSurface::Lip);
    }
    None
}

/// The pointer in the overlay's own points, the space `on_layout` reports, or `None` when
/// there is no pointer to ask about.
fn overlay_pointer(s: &State) -> Option<(f32, f32)> {
    let (px, py) = crate::platform::cursor_pos()?;
    let dpi = crate::platform::primary_dpi_scale().max(0.1);
    // The composite window sits on the game's client rectangle, so its origin is the
    // window's top-left in these points.
    let (gx, gy) = match s.hud.game_rect() {
        Some((x, y, _, _)) => (x, y),
        None => (0.0, 0.0),
    };
    Some((px as f32 / dpi - gx, py as f32 / dpi - gy))
}

/// Whether the pointer rests on the story surface that is currently drawn.
fn lore_hovered(s: &State, pointer: Option<(f32, f32)>) -> bool {
    // The surface is only drawn while the game has focus and Alt is up; a stale rect from
    // before an Alt-Tab must not hold the clock or unfold the reminder.
    if s.mode != Mode::Overlay && (!s.hud.game_focused() || s.hud.alt_hidden()) {
        return false;
    }
    let (Some([x, y, w, h]), Some((px, py))) = (s.lore_rect, pointer) else {
        return false;
    };
    // The folded tab is a small target, so it forgives a near miss. The card does not need
    // to: it is big enough to aim at, and slack there would hold the clock from next door.
    let slop = if lore_surface_kind(s) == Some(LoreSurface::Lip) {
        LORE_LIP_SLOP
    } else {
        0.0
    };
    px >= x - slop && px <= x + w + slop && py >= y - slop && py <= y + h + slop
}

/// Where the story surface sits: the game window's top-right corner, in overlay points.
///
/// Both the full card and the folded reminder tab align to the same top-right corner so
/// hovering the tab unfolds the card in place.
fn lore_anchor(s: &State) -> (f32, f32) {
    let frame = match s.hud.game_rect() {
        Some((_, _, w, h)) => (w, h),
        // No game window yet: the display is the honest fallback.
        None => overlay_area(),
    };
    let surface_w = match lore_surface_kind(s) {
        Some(LoreSurface::Lip) => LORE_LIP_W,
        _ => {
            if s.hud.compact() {
                350.0
            } else {
                420.0
            }
        }
    };
    let x = (frame.0 - surface_w - LORE_INSET)
        .clamp(8.0, (frame.0 - surface_w - 8.0).max(8.0));
    let y = LORE_INSET.clamp(8.0, (frame.1 - LORE_HEIGHT_ESTIMATE).max(8.0));
    (x, y)
}

/// The game window moved or resized: the story card follows its corner.
fn poll_game_rect(s: &mut State) -> bool {
    let version = s.hud.game_rect_version.load(Ordering::Acquire);
    if version != s.game_rect_seen {
        s.game_rect_seen = version;
        return true;
    }
    false
}

fn poll_flag(now: bool, visible: &mut bool) -> bool {
    if now != *visible {
        *visible = now;
        return true;
    }
    false
}

/// Write the remembered state shortly after it changes, not on every keystroke.
fn poll_state(s: &mut State) {
    if !s.state_dirty {
        return;
    }
    let ready = s
        .state_written_at
        .is_none_or(|at| at.elapsed() >= Duration::from_millis(400));
    if ready {
        s.flush_state();
    }
}

/// Collect a finished screen read, if one landed since the last frame.
fn poll_scan(s: &mut State) -> bool {
    let Some(outcome) = s.scan_job.take() else {
        return false;
    };
    // Calibration: where the text actually was, in desktop coordinates. Computed before
    // the fields are moved out of the outcome.
    let content = outcome.content_rect(12.0);
    s.scan_status = outcome.status;
    s.scan_lines = outcome.lines;
    s.scan_text = outcome.text;
    s.scan_content = content;
    // Cached inside the OCR module, so this costs nothing after the first read.
    s.scan_language = crate::ocr::available_language().unwrap_or_else(|| "none".into());
    true
}

/// Autosave the note a moment after typing stops, and close the window when the
/// hotkey toggles it off.
fn poll_notes(s: &mut State) -> bool {
    if poll_flag(s.hud.notes_enabled(), &mut s.visible) {
        // The window is going away, so the 600 ms debounce will never run. Write the
        // pending edit now: losing the last line typed is worse than an early save.
        // A note that could not be read is left alone: the empty text is not the user's,
        // and the file on disk is the only copy of it.
        if !s.notes_load_failed && crate::notes::save(&s.notes.text).is_ok() {
            s.notes_saved = s.notes.text.clone();
            s.notes_dirty_at = None;
        }
        return true;
    }
    if !s.visible {
        return false;
    }
    if s.notes.text == s.notes_saved {
        s.notes_dirty_at = None;
        return false;
    }
    if s.notes_load_failed {
        return false;
    }
    match s.notes_dirty_at {
        None => {
            s.notes_dirty_at = Some(Instant::now());
            true
        }
        Some(at) if at.elapsed() >= Duration::from_millis(600) => {
            if crate::notes::save(&s.notes.text).is_ok() {
                s.notes_saved = s.notes.text.clone();
            }
            s.notes_dirty_at = None;
            true
        }
        Some(_) => true,
    }
}

/// True while the brief New PB highlight (~1s lighter amber tint) is active.
fn speedrun_pb_flashing(s: &State, snap: &crate::speedrun::Snapshot) -> bool {
    snap.new_pb
        && (!s.speedrun_new_pb_seen
            || s.speedrun_pb_flash_until
                .is_some_and(|until| Instant::now() < until))
}

/// True whenever the speedrun clock display or timer state changed since last checked.
fn poll_speedrun_tick(s: &mut State) -> bool {
    let (ver, text, new_pb) = s.speedrun.with(|t| {
        (
            t.version(),
            crate::speedrun::format_clock(t.elapsed()),
            t.is_new_pb(),
        )
    });
    let mut changed = false;
    if ver != s.speedrun_version_seen {
        s.speedrun_version_seen = ver;
        changed = true;
    }
    if text != s.speedrun_text {
        s.speedrun_text = text;
        changed = true;
    }
    if new_pb && !s.speedrun_new_pb_seen {
        s.speedrun_new_pb_seen = true;
        s.speedrun_pb_flash_until = Some(Instant::now() + Duration::from_secs(1));
        changed = true;
    } else if !new_pb && (s.speedrun_new_pb_seen || s.speedrun_pb_flash_until.is_some()) {
        s.speedrun_new_pb_seen = false;
        s.speedrun_pb_flash_until = None;
        changed = true;
    } else if s
        .speedrun_pb_flash_until
        .is_some_and(|until| Instant::now() >= until)
    {
        s.speedrun_pb_flash_until = None;
        changed = true;
    }
    changed
}

/// The stopwatch display has to advance every frame while it runs.
fn poll_speedrun(s: &mut State) -> bool {
    if poll_flag(s.hud.speedrun_enabled(), &mut s.visible) {
        let _ = poll_speedrun_tick(s);
        return true;
    }
    if !s.visible {
        return false;
    }
    poll_speedrun_tick(s)
}

// --------------------------------------------------------------------- overlay

/// The HUD's single context line: act, the one place that matters, and the level.
///
/// One place only. "ACT 1 · Grelwood · The Riverbank" mixes the act's name with the
/// area's name, and for someone still learning the acts that is two answers to one
/// question. The verb below the line is what has to be readable mid-fight; this row is
/// dim on purpose.
///
/// The initial text is seeded from the live value: an element laid out as "" has no
/// intrinsic width, and `live_text` only replaces the content later, so an empty
/// seed renders as a ~3.5pt sliver.
fn hud_context_row(hud: &Hud, t: &tok::Theme) -> El {
    let mut line = row()
        .w_full()
        .gap(6.0)
        .items_center()
        .child(
            text(hud.act.get().to_string())
                .font(ui::HUD_CONTEXT)
                .color(ui::text_muted())
                .single_line()
                .live_text(&hud.act),
        )
        .child(text("·").font(ui::HUD_CONTEXT).color(ui::text_muted()))
        .child(
            text(hud.zone.get().to_string())
                .font(ui::HUD_CONTEXT)
                .color(t.text_secondary)
                .truncate_fade()
                .live_text(&hud.zone),
        );
    // The level is optional (an endgame card without a reported level), so the
    // separator is only drawn when there is something after it.
    if !hud.badges.get().trim().is_empty() {
        line = line
            .child(text("·").font(ui::HUD_CONTEXT).color(ui::text_muted()))
            .child(
                text(hud.badges.get().to_string())
                    .font(ui::HUD_CONTEXT)
                    .color(ui::text_muted())
                    .single_line()
                    .live_text(&hud.badges),
            );
    }
    line
}

/// The picture beside a reward line, read from the reward's own words.
fn reward_art(reward: &str) -> Option<El> {
    let lower = reward.to_ascii_lowercase();
    lower
        .contains("skill gem")
        .then(|| ui::skill_gem_icon(18.0))
}

/// "REWARD  Skill Gem" — the prize, not the instruction.
///
/// The old hint line ("Starting boss. Use your first skill gem after the kill") was a
/// manual page floating over the game. A reward states the same fact as something the
/// player wants, which is what makes a co-pilot feel like a co-pilot.
fn hud_reward_row(hud: &Hud, t: &tok::Theme) -> El {
    let reward = hud.reward.get().to_string();
    // The art sits next to the noun it illustrates, half a gap closer than the label.
    let mut value = row().grow(1.0).min_w(0.0).gap(6.0).items_center();
    if let Some(art) = reward_art(&reward) {
        value = value.child(art);
    }
    value = value.child(
        text(reward)
            .font(ui::HUD_SUPPORT)
            .color(t.text_secondary)
            .truncate()
            .live_text(&hud.reward),
    );
    row()
        .w_full()
        .gap(9.0)
        .items_center()
        .child(
            text("REWARD")
                .font(ui::HUD_EYEBROW)
                .color(ui::accent())
                .single_line(),
        )
        .child(value)
}

/// "1 of 2 ────────": progress inside this mission only, never across the campaign.
fn hud_mission_row(hud: &Hud, t: &tok::Theme) -> El {
    let len = hud.quest_len.load(Ordering::Relaxed);
    let pos = hud.quest_pos.load(Ordering::Relaxed).clamp(1, len.max(1));
    // The bar counts finished errands, so landing on the first task starts empty: the
    // count says where you are, the bar says how much is behind you.
    let fraction = (pos.saturating_sub(1)) as f32 / len.max(1) as f32;
    row()
        .w_full()
        .gap(10.0)
        .items_center()
        .child(
            text(format!("{pos} of {len}"))
                .font(ui::CAPTION)
                .color(t.text_secondary)
                .single_line(),
        )
        .child(ui::progress_thin(fraction))
}

/// "then: Enter Clearfell Encampment" — a dim preview so the route feels like a flow.
fn hud_next_row(hud: &Hud) -> El {
    row()
        .w_full()
        .gap(6.0)
        .items_center()
        .child(
            text("then:")
                .font(ui::CAPTION)
                .color(ui::text_muted())
                .single_line(),
        )
        .child(
            text(hud.next_step.get().to_string())
                .font(ui::HUD_SUPPORT)
                .color(ui::text_muted())
                .truncate()
                .live_text(&hud.next_step),
        )
}

/// The overlay's content, without the card surface around it.
///
/// Shared by the overlay window, the Campaign page's hero card and its preview, so the
/// three can never drift apart. Order is the co-pilot's sentence: where, what, why,
/// how far, then what.
fn hud_content(hud: &Hud, t: &tok::Theme, compact: bool) -> El {
    let hero = if compact { ui::HUD_HERO_COMPACT } else { ui::HUD_HERO };
    let mut body = col()
        .w_full()
        .min_w(0.0)
        .gap(if compact { 6.0 } else { 8.0 })
        .child(hud_context_row(hud, t))
        .child(
            text(hud.action.get().to_string())
                .font(hero)
                .color(t.text)
                // Caps give the one verb a silhouette you can catch without reading.
                .text_case(TextCase::Uppercase)
                .w_full()
                // Two lines covers almost every step; the longest transitions get a
                // third. Middle elision keeps both ends of a list-shaped objective
                // ("Complete 3 tests … (Str/Fire)") instead of dropping the last one.
                .max_lines(3)
                .elide_middle()
                .live_text(&hud.action),
        );
    if !hud.reward.get().trim().is_empty() {
        body = body.child(hud_reward_row(hud, t));
    }
    if hud.quest_len.load(Ordering::Relaxed) > 1 {
        body = body.child(hud_mission_row(hud, t));
    }
    if !hud.next_step.get().trim().is_empty() {
        body = body.child(hud_next_row(hud));
    }
    body
}

/// The HUD block, shared by the overlay window and the in-app preview so the two
/// can never drift apart.
fn hud_body(hud: &Hud, t: &tok::Theme) -> El {
    let compact = hud.compact();
    col()
        .key("hud")
        // Fixed width: the text children shrink and elide instead of contributing an
        // intrinsic width, so an auto-width card would collapse to a sliver.
        .w(if compact { 350.0 } else { 420.0 })
        .padding(if compact { 11.0 } else { 14.0 })
        .radius(tok::radius::LG)
        .fill(t.bg)
        .border(1.0, t.card_border)
        .shadow(6.0, 24.0, Color::BLACK.alpha(0.36))
        .child(hud_content(hud, t, compact))
}

/// The campaign HUD's card surface, sized by its content but not pinned.
///
/// Shared by the standalone overlay view and the HUD + lore stack, so the two can never
/// disagree about the card's fill or padding.
fn hud_surface(s: &State, t: &tok::Theme) -> El {
    hud_body(&s.hud, t).fill(t.bg.alpha(0.60))
}

pub fn overlay_card(s: &State, t: &tok::Theme) -> El {
    let placement = crate::app::layout_placement("hud");
    let (ox, oy) = crate::app::layout_point("hud");
    hud_surface(s, t)
        .scale(placement.scale)
        .opacity(placement.opacity)
        .pin(Some(ox), Some(oy), None, None)
}

/// The live lore card's text, when the engine has published one.
fn hud_lore(s: &State) -> Option<crate::lore::Card> {
    let hud = &s.hud;
    if hud.lore_title.get().trim().is_empty() {
        return None;
    }
    Some(crate::lore::Card {
        title: hud.lore_title.get().to_string(),
        zone: hud.lore_zone.get().to_string(),
        place: hud.lore_place.get().to_string(),
        now: hud.lore_now.get().to_string(),
        thread: hud.lore_thread.get().to_string(),
    })
}

/// The story companion's card: where you are, what is happening, and the thread you are
/// pulling. It draws only while the beat lasts; `poll_lore` owns the clock, so this view
/// never schedules anything itself.
fn lore_card(card: &crate::lore::Card, s: &State, t: &tok::Theme) -> El {
    let compact = s.hud.compact();
    let width = if compact { 350.0 } else { 420.0 };
    col()
        .key(format!("lore-{}", s.lore_epoch))
        .w(width)
        .gap(if compact { 6.0 } else { 8.0 })
        .padding(if compact { 11.0 } else { 14.0 })
        .radius(tok::radius::LG)
        .fill(t.bg.alpha(0.68))
        .border(1.0, ui::accent().alpha(0.26))
        .shadow(6.0, 24.0, Color::BLACK.alpha(0.42))
        .transition(
            Transition::offset(0.0, 6.0).combined(Transition::opacity()),
        )
        .child(
            row()
                .w_full()
                .items_center()
                .justify_between()
                .gap(10.0)
                .child(
                    text("LORE")
                        .font(ui::HUD_EYEBROW)
                        .color(ui::accent())
                        .single_line(),
                )
                .child(
                    text(card.title.clone())
                        .font(ui::HUD_CONTEXT)
                        .color(ui::text_muted())
                        .single_line()
                        .truncate_fade(),
                ),
        )
        .child(
            text(card.zone.clone())
                .font(ui::HEADING)
                .color(t.text)
                .single_line()
                .truncate_fade(),
        )
        .child(
            text(card.place.clone())
                .font(ui::META)
                .color(t.text_secondary)
                .w_full()
                .max_lines(2),
        )
        .child(
            text(card.now.clone())
                .font(ui::META)
                .color(t.text_secondary)
                .w_full()
                .max_lines(3),
        )
        .child(
            row()
                .w_full()
                .items_start()
                .gap(8.0)
                .child(
                    text("THREAD")
                        .font(ui::HUD_EYEBROW)
                        .color(ui::accent())
                        .single_line()
                        .pt(2.0),
                )
                .child(
                    text(card.thread.clone())
                        .font(ui::HUD_SUPPORT)
                        .color(ui::text_muted())
                        .grow(1.0)
                        .min_w(0.0)
                        .max_lines(2),
                ),
        )
        // The card can be reopened, so it says how once, at the moment the player is
        // looking at it — no permanent furniture, no second surface to discover.
        .child({
            // An empty hotkey means the chord is switched off, so the reminder's own
            // hover is the only path left to teach. Read the shared copy, not this
            // window's startup snapshot: the overlay is another window, so a rebind in
            // Settings must show up here without a restart.
            let hotkeys = live_hotkeys(s);
            let key = hotkeys.lore_cue.trim();
            let hint = if key.is_empty() {
                "hover the tab to reopen".to_string()
            } else {
                format!("{key} · reopen")
            };
            row().w_full().justify_end().child(
                text(hint)
                    .font(ui::HUD_EYEBROW)
                    .color(ui::text_muted().alpha(0.72))
                    .single_line(),
            )
        })
}

/// The story surface over the game: the card while a beat plays, the folded reminder after.
///
/// The overlay surface is moved onto the game's client rectangle, so [`lore_anchor`] pins
/// both the card and folded tab to the window's top-right corner. `on_layout` reports the
/// finished rect back, which is the only hit test a click-through window can offer.
fn lore_overlay(s: &State, t: &tok::Theme) -> Option<El> {
    let inner = match lore_surface_kind(s)? {
        LoreSurface::Card => lore_card(&hud_lore(s)?, s, t),
        LoreSurface::Lip => lore_lip(s, t),
    };
    let (x, y) = lore_anchor(s);
    Some(
        col()
            .key("lore-surface")
            .on_layout(|s: &mut State, rect: [f32; 4]| {
                if s.lore_rect != Some(rect) {
                    s.lore_rect = Some(rect);
                }
            })
            .child(inner)
            .pin(Some(x), Some(y), None, None),
    )
}

/// The folded reminder: the card's own top edge, left under the campaign HUD for half a
/// minute. Its only job is to say the story is still there and to unfold on a pause.
///
/// Deliberately not a button: no chevron, no hit target look. The overlay passes every
/// click to the game, so a control that looks pressable would be a broken promise.
fn lore_lip(s: &State, t: &tok::Theme) -> El {
    row()
        .key("lore-lip")
        .w(LORE_LIP_W)
        .items_center()
        .gap(7.0)
        .px(9.0)
        .py(3.0)
        .radius(tok::radius::SM)
        .fill(t.bg.alpha(0.62))
        .border(1.0, ui::accent().alpha(0.34))
        .shadow(3.0, 10.0, Color::BLACK.alpha(0.34))
        .transition(Transition::offset(0.0, -4.0).combined(Transition::opacity()))
        .child(el().size(5.0, 5.0).radius(2.5).fill(ui::accent()))
        .child(
            text(s.hud.lore_zone.get().to_string())
                .font(ui::HUD_EYEBROW)
                .color(ui::text_secondary())
                .grow(1.0)
                .min_w(0.0)
                .single_line()
                .truncate_fade(),
        )
}

pub fn overlay_view(s: &State, _cx: &mut Cx<State>) -> El {
    // Root is full-size and deliberately unfilled: the window stays transparent
    // and the game shows through. Nothing here is `.hit()`, so the whole surface
    // passes clicks straight to the game.
    let mut root = col().w_full().h_full();
    if !s.visible {
        return root;
    }
    let t = crate::ui::theme();
    root = root.child(overlay_card(s, &t));
    if let Some(surface) = lore_overlay(s, &t) {
        root = root.child(surface);
    }
    root
}

// -------------------------------------------------------------------- controls

/// The full-size tree window's own view: the tree page in its window profile.
pub fn tree_window_view(s: &State, _cx: &mut Cx<State>) -> El {
    let t = ui::theme();
    crate::tree_page::window_page(s, &t)
}

pub fn controls_view(s: &State, cx: &mut Cx<State>) -> El {
    let t = ui::theme();
    let insets = cx.chrome_insets();
    cx.caption_color(ui::text_secondary());

    let page = s.page();
    let body = match page {
        Page::Campaign => campaign_page(s, &t),
        Page::Economy => crate::economy_page::page(s, &t),
        Page::Regex => search_page(s, &t),
        Page::Macros => macros_page(s, &t),
        Page::Filter => crate::filter_page::page(s, &t),
        Page::Craft => crate::crafting_page::page(s, &t),
        Page::Tree => crate::tree_page::page(s, &t),
        Page::Guides => crate::guides_page::page(s, &t),
        Page::Build => crate::build_page::page(s, &t),
        Page::Settings => crate::settings_page::page(s, &t),
        Page::Scanner => crate::scanner_page::page(s, &t),
        Page::Souls => crate::souls_page::page(s, &t),
        Page::Liquids => crate::liquids_page::page(s, &t),
        Page::Diagnostics => crate::diagnostics_page::page(s, &t),
    };

    let content = col()
        .w_full()
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .padding(ui::GUTTER)
        // The page owns the area under the title bar, and cross-fades with a small lift
        // when the rail changes page.
        .child(
            body.key(format!("page-{}", page.index()))
                .transition(Transition::offset(0.0, 5.0).combined(Transition::opacity()))
                .grow(1.0)
                .min_h(0.0),
        );

    let mut root = col().w_full().h_full().fill(ui::bg());
    // Candlelight aged-brass glow top-right paired with a quiet Victorian burgundy wash
    // bottom-left echoes Edgar's palette, with fine grain to hide gradient banding.
    root = root
        .child(
            el()
                .absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .radial_gradient(
                    [1.04, -0.08],
                    640.0,
                    [(0.0, ui::accent().alpha(0.052)), (1.0, Color::TRANSPARENT)],
                ),
        )
        .child(
            el()
                .absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .radial_gradient(
                    [-0.08, 1.06],
                    520.0,
                    [(0.0, ui::cravat().alpha(0.058)), (1.0, Color::TRANSPARENT)],
                ),
        )
        .child(
            el()
                .absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .pixels(ui::grain_texture())
                .opacity(0.016),
        );

    root = root
        // The mascot is pinned from the window's right/bottom edges, so it needs the live
        // window size to clamp against — a fixed bound let it be dragged out of the window.
        .on_layout(|s: &mut State, rect: [f32; 4]| {
            let size = (rect[2], rect[3]);
            if s.window_size != Some(size) {
                s.window_size = Some(size);
            }
        })
        .focusable(true)
        .on_key_preview(|s: &mut State, ev: &rune::KeyEvent, _tx: &mut Tx| {
            if s.hotkey_recording.is_some()
                && !matches!(s.page(), Page::Campaign | Page::Settings)
            {
                s.hotkey_recording = None;
                crate::hotkeys::set_capturing(false);
                return false;
            }
            crate::settings_page::handle_hotkey_capture(s, ev)
        })
        .on_key(|s: &mut State, ev: &rune::KeyEvent, _tx: &mut Tx| {
            let page = if ev.is_command('1') {
                Some(Page::Campaign)
            } else if ev.is_command('2') {
                Some(Page::Build)
            } else if ev.is_command('3') {
                crate::features::TREE.then_some(Page::Tree)
            } else if ev.is_command('4') {
                Some(Page::Regex)
            } else if ev.is_command('5') {
                Some(Page::Macros)
            } else if ev.is_command('6') {
                Some(Page::Filter)
            } else if ev.is_command('7') {
                Some(Page::Craft)
            } else if ev.is_command('8') {
                Some(Page::Guides)
            } else if ev.is_command('9') {
                Some(Page::Souls)
            } else if ev.is_command('0') {
                crate::features::ECONOMY.then_some(Page::Economy)
            } else if ev.is_command(',') {
                Some(Page::Settings)
            } else {
                None
            };
            if let Some(target) = page {
                s.open_page(target);
                true
            } else {
                false
            }
        })
        .child(titlebar(s, insets.trailing))
        .child(el().w_full().h(1.0).fill(ui::line(0.06)))
        .child(
            row()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .child(sidebar(s))
                .child(el().w(1.0).h_full().fill(ui::line(0.055)))
                .child(content.grow(1.0).min_w(0.0)),
        );
    if let Some(m) = crate::mascot::view(s) {
        root = root.child(m);
    }
    if let Some(toast) = toast(s) {
        root = root.child(toast);
    }
    root
}

/// The custom title bar: identity, where you are, the app's honest state, and the drag
/// region. Windows' caption buttons are drawn by Rune over the trailing edge.
fn titlebar(s: &State, trailing: f32) -> El {
    let active_overlays = usize::from(s.hud.overlay_enabled())
        + usize::from(s.hud.regex_overlay_enabled())
        + usize::from(s.hud.notes_enabled())
        + usize::from(s.hud.speedrun_enabled())
        + usize::from(s.hud.whiteboard_enabled())
        + usize::from(s.hud.wheel_enabled())
        + usize::from(s.hud.keyboard_enabled())
        + usize::from(s.hud.class_picker_enabled())
        + usize::from(s.hud.item_enabled())
        + usize::from(s.hud.scan_enabled());
    let mut bar = row()
        .key("titlebar")
        .w_full()
        .h(ui::TITLEBAR)
        .items_center()
        .gap(9.0)
        .pl(14.0)
        .pr(trailing + 10.0)
        .fill(ui::bg())
        .window_drag()
        .child(ui::brand_mark(20.0))
        .child(ui::brand_wordmark(22.0))
        .child(el().w(1.0).h(14.0).fill(ui::accent().alpha(0.32)))
        .child(
            text(s.page().label())
                .font(ui::LABEL)
                .color(ui::text_secondary()),
        )
        .child(el().grow(1.0));
    if s.hud.layout_edit_mode.load(Ordering::Relaxed) {
        bar = bar.child(
            ui::button("Finish overlay drag", ui::ButtonKind::Primary)
                .on_press(|s: &mut State| s.set_layout_edit_mode(false)),
        );
    } else if active_overlays > 0 {
        let label = if active_overlays == 1 {
            "1 overlay active".to_string()
        } else {
            format!("{active_overlays} overlays active")
        };
        bar = bar.child(
            ui::chip(label, true)
                .help("Configure active overlays and positions")
                .on_press(|s: &mut State| {
                    s.settings_tab = 1;
                    s.open_page(Page::Settings);
                }),
        );
    }
    bar = bar.child(
        text(concat!("v", env!("CARGO_PKG_VERSION")))
            .font(ui::CAPTION)
            .color(ui::text_muted()),
    );
    if crate::features::ECONOMY {
        // Cached by `poll_economy_label`: cloning the market snapshot here cost thousands of
        // Strings on every rebuild to show one word.
        let online_label = if s.hud.online_enabled.load(Ordering::Relaxed) {
            if s.econ_has_prices {
                format!("Online · {}", s.econ_league)
            } else {
                "Online · Ready".to_string()
            }
        } else {
            "Offline".to_string()
        };
        bar = bar.child(
            ui::status(online_label)
                .hit()
                .cursor(Cursor::Pointer)
                .help("Open Economy & Online Tools")
                .on_press(|s: &mut State| s.open_page(Page::Economy)),
        );
    }
    bar
}

/// The navigation rail: four groups that match how the tools are used, then Settings.
fn sidebar(s: &State) -> El {
    let mut rail = col()
        .w(ui::SIDEBAR)
        .min_w(ui::SIDEBAR)
        .h_full()
        .fill(ui::sunken())
        .px(10.0)
        .pt(10.0)
        .pb(10.0)
        .gap(2.0);

    rail = rail.child(nav_group("Play"));
    for page in [Page::Campaign, Page::Economy, Page::Build, Page::Tree]
        .into_iter()
        .filter(|page| page.is_enabled())
    {
        rail = rail.child(nav_row(s, page));
    }
    rail = rail.child(nav_group("Tools"));
    for page in [Page::Regex, Page::Macros, Page::Filter, Page::Craft] {
        rail = rail.child(nav_row(s, page));
    }
    rail = rail.child(nav_group("Reference"));
    for page in [Page::Guides] {
        rail = rail.child(nav_row(s, page));
    }
    rail = rail.child(nav_group("Capture"));
    for page in [Page::Scanner, Page::Souls, Page::Liquids] {
        if page.is_enabled() {
            rail = rail.child(nav_row(s, page));
        }
    }

    let online = crate::features::ECONOMY && s.hud.online_enabled.load(Ordering::Relaxed);
    let mascot_visible = s.mascot.visible;
    let mut mascot_bar = row()
        .w_full()
        .items_center()
        .gap(6.0)
        .px(10.0)
        .pt(8.0)
        .child(
            el().px(7.0)
                .py(3.0)
                .radius(5.0)
                .gap(6.0)
                .items_center()
                .fill(ui::line(0.04))
                .border(1.0, ui::line(0.08))
                .hover(ui::line(0.09))
                .hit()
                .cursor(Cursor::Pointer)
                .on_press(|st: &mut State| {
                    st.mascot.visible = !st.mascot.visible;
                    st.mark_state_dirty();
                })
                .child(
                    el().size(5.0, 5.0)
                        .radius(2.5)
                        .fill(if mascot_visible { ui::accent() } else { ui::line(0.24) }),
                )
                .child(
                    text(if mascot_visible {
                        "Edgar · On"
                    } else {
                        "Edgar · Off"
                    })
                    .font(ui::CAPTION)
                    .color(ui::text_secondary()),
                ),
        );
    if mascot_visible {
        mascot_bar = mascot_bar.child(
            el().px(6.0)
                .py(3.0)
                .radius(5.0)
                .hover(ui::line(0.07))
                .hit()
                .cursor(Cursor::Pointer)
                .on_press(|st: &mut State| {
                    st.mascot.reset_position();
                    st.mark_state_dirty();
                })
                .child(
                    text("Reset")
                        .font(ui::CAPTION)
                        .color(ui::text_muted()),
                ),
        );
    }
    rail.child(el().grow(1.0))
        .child(ui::rule())
        .child(el().h(6.0))
        .child(nav_row(s, Page::Diagnostics))
        .child(nav_row(s, Page::Settings))
        .child(mascot_bar)
        .child(
            row()
                .w_full()
                .items_center()
                .gap(6.0)
                .px(10.0)
                .pt(8.0)
                .child(
                    el().size(5.0, 5.0)
                        .radius(2.5)
                        .fill(if online { ui::accent() } else { ui::ok().alpha(0.85) }),
                )
                .child(
                    text(if online {
                        "Online · Live rates"
                    } else {
                        "Offline · Local only"
                    })
                    .font(ui::CAPTION)
                    .color(ui::text_muted().alpha(0.8))
                    .truncate_fade()
                    .grow(1.0)
                    .min_w(0.0),
                ),
        )
}

fn nav_group(label: &'static str) -> El {
    row()
        .w_full()
        .items_center()
        .pt(10.0)
        .pb(4.0)
        .px(10.0)
        .child(ui::eyebrow(label))
}

fn nav_row(s: &State, page: Page) -> El {
    let active = s.page() == page;
    ui::nav_item(page.icon(), page.label(), page.shortcut_hint(), active)
        .on_press(move |st: &mut State| st.open_page(page))
}

/// A one-line confirmation that something happened, bottom-right, keyed by the action so a
/// second copy replays it. It fades itself out; nothing else has to schedule a timer.
fn toast(s: &State) -> Option<El> {
    if s.feedback_gen == 0 || s.last_action.is_empty() {
        return None;
    }
    Some(
        el()
            .pin(None, None, Some(24.0), Some(22.0))
            .child(
                ui::toast(&s.last_action, ui::accent(), s.feedback_gen)
                    .sequence(Sequence::new(TOAST_BEATS)),
            ),
    )
}

const TOAST_BEATS: &[Beat] = &[
    Beat::new(0.0).opacity(0.0),
    Beat::new(0.16).opacity(1.0),
    Beat::new(2.6).opacity(1.0),
    Beat::new(3.0).opacity(0.0),
];


fn campaign_page(s: &State, t: &tok::Theme) -> El {
    let hud = &s.hud;
    let enabled = hud.overlay_enabled();
    let route = crate::route::Route::shared();
    let total_steps = route.steps.len();
    let current_index = hud
        .current
        .load(Ordering::Relaxed)
        .min(total_steps.saturating_sub(1));
    let done_steps = hud
        .done
        .lock()
        .map(|set| set.clone())
        .unwrap_or_default();
    let done_count = route
        .steps
        .iter()
        .filter(|e| done_steps.contains(&e.step.id))
        .count();
    let current_done = route
        .steps
        .get(current_index)
        .is_some_and(|e| done_steps.contains(&e.step.id));
    let current_act = route
        .steps
        .get(current_index)
        .map_or(1, |e| e.act_number);
    let total_acts = route
        .steps
        .iter()
        .map(|e| e.act_number)
        .max()
        .unwrap_or(1);
    let (act_start, act_end) = route.act_bounds(current_index);

    let compact = hud.compact();
    let head = ui::head_with(
        ui::page_head(
            "Campaign",
            "Following Client.txt so you never lose the trail through Wraeclast.",
        ),
        row()
            .items_center()
            .gap(8.0)
            .child(ui::segmented(
                &[("Normal", !compact), ("Compact", compact)],
                |s: &mut State, idx: usize| {
                    s.hud.compact.store(idx == 1, Ordering::Relaxed);
                    s.mark_state_dirty();
                },
            ))
            .child(ui::toggle("In-game HUD", enabled).on_press(|s: &mut State| {
                s.send(Cmd::ToggleOverlay)
            }))
            .child(
                ui::toggle("Timer", hud.speedrun_enabled())
                    .help("Show the click-through speedrun timer over the game")
                    .on_press(|s: &mut State| s.toggle_timer()),
            )
            .child(
                ui::toggle("Lore", hud.lore_enabled())
                    .help("Automatic story cards when you enter a zone")
                    .on_press(|s: &mut State| s.toggle_lore()),
            ),
    );

    // The hero: where you are, what to do next, and the controls that move or tick the route.
    let mark_btn = if current_done {
        ui::button_with_icon(ui::Icon::Check, "Done", ui::ButtonKind::Secondary)
            .border(1.0, ui::accent().alpha(0.45))
            .help("Step marked done — click to unmark")
    } else {
        ui::button("Mark done", ui::ButtonKind::Ghost)
            .help("Mark the current step done without advancing")
    }
    .key("campaign-mark-done")
    .on_press(|s: &mut State| {
        let index = s.hud.current.load(Ordering::Relaxed);
        s.send(Cmd::ToggleStepDone(index));
    });

    let mut actions = row()
        .w_full()
        .items_center()
        .gap(8.0)
        .flex_wrap()
        .pt(6.0)
        .child(mark_btn)
        .child(
            ui::button_with_icon(ui::Icon::ChevronLeft, "Previous step", ui::ButtonKind::Ghost)
                .key("campaign-prev-step")
                .on_press(|s: &mut State| s.send(Cmd::PrevStep)),
        )
        .child(
            ui::button_with_icon(ui::Icon::Play, "Next step", ui::ButtonKind::Primary)
                .key("campaign-next-step")
                .on_press(|s: &mut State| s.send(Cmd::NextStep)),
        )
        .child(el().grow(1.0));
    actions = if s.confirm_campaign {
        actions
            .child(
                ui::button("Keep going", ui::ButtonKind::Ghost)
                    .on_press(|s: &mut State| s.confirm_campaign = false),
            )
            .child(ui::button("Reset to step 1", ui::ButtonKind::Danger).on_press(|s: &mut State| {
                s.confirm_campaign = false;
                s.send(Cmd::ResetCampaign);
            }))
    } else {
        actions.child(
            ui::button("Start over", ui::ButtonKind::Ghost)
                .on_press(|s: &mut State| s.confirm_campaign = true),
        )
    };

    // The hint stays on this page. The HUD is for mid-fight reading and frames rewards
    // as prizes; a page you opened on purpose is the right place for the longer,
    // manual-style tip, so it sits here as a footnote under the controls.
    let mut step_body = col()
        .w_full()
        .gap(14.0)
        .padding(20.0)
        .child(hud_content(hud, t, false))
        .child(actions);
    if !hud.hint.get().trim().is_empty() {
        step_body = step_body.child(
            row()
                .w_full()
                .gap(8.0)
                .items_start()
                .child(
                    text("TIP")
                        .font(ui::MICRO)
                        .color(ui::text_muted())
                        .single_line()
                        .pt(4.0),
                )
                .child(
                    text(hud.hint.get().to_string())
                        .font(ui::META)
                        .color(ui::text_muted())
                        .w_full()
                        .max_lines(3)
                        .live_text(&hud.hint),
                ),
        );
    }
    let current = ui::card()
        .w_full()
        .child(ui::pane_head(
            "Current step",
            if current_done { "completed" } else { "live" },
        ))
        .child(ui::rule())
        .child(step_body);

    // The preview shows the real HUD at its real proportions instead of stretching a
    // mostly empty card to the bottom of the window.
    let preview = ui::card()
        .w_full()
        .child(ui::pane_head("Overlay preview", "what draws over the game"))
        .child(ui::rule())
        .child(
            el()
                .w_full()
                // Tall enough for the longest card (a three-line hero) without leaving
                // a mostly empty frame around a short one.
                .h(210.0)
                .fill(ui::sunken())
                .center()
                .child(
                    el()
                        .absolute(0.0, 0.0)
                        .w_full()
                        .h_full()
                        .radial_gradient(
                            [0.74, 0.20],
                            420.0,
                            [(0.0, ui::accent().alpha(0.07)), (1.0, Color::TRANSPARENT)],
                        ),
                )
                .child(
                    hud_body(hud, t)
                        .backdrop_blur(18.0)
                        .fill(ui::bg().alpha(0.72)),
                ),
        );

    // The story card is the "read on purpose" copy of what the overlay shows for ten
    // seconds. It is resolved from the current step rather than from the last published
    // card, so it is there even when the game is not running yet.
    let story = (!hud.in_endgame())
        .then_some(current_index)
        .and_then(|index| route.steps.get(index))
        .and_then(|entry| {
            crate::lore::Lore::shared().card(&entry.step.zone, entry.act_number)
        })
        .map(|card| {
            let mut actions = row()
                .w_full()
                .gap(8.0)
                .items_center()
                .flex_wrap()
                .child(
                    ui::ghost_button("Show over the game")
                        .help("Replay the current zone's card for ten seconds")
                        .on_press(|s: &mut State| s.hud.request_lore_show()),
                );
            if hud.lore_showing() {
                actions = actions.child(
                    ui::ghost_button("Dismiss now")
                        .help("Take the card down immediately")
                        .on_press(|s: &mut State| s.hud.request_lore_dismiss()),
                );
            }
            ui::card()
                .w_full()
                .child(ui::pane_head("Story", card.title))
                .child(ui::rule())
                .child(
                    col()
                        .w_full()
                        .gap(8.0)
                        .padding(16.0)
                        .child(
                            text(card.zone)
                                .font(ui::TITLE)
                                .color(ui::text_primary()),
                        )
                        .child(
                            text(card.place)
                                .font(ui::BODY)
                                .color(ui::text_secondary())
                                .wrap()
                                .w_full(),
                        )
                        .child(
                            text(card.now)
                                .font(ui::META)
                                .color(ui::text_secondary())
                                .wrap()
                                .w_full(),
                        )
                        .child(
                            row()
                                .w_full()
                                .items_start()
                                .gap(8.0)
                                .child(ui::eyebrow("Thread"))
                                .child(
                                    text(card.thread)
                                        .font(ui::META)
                                        .color(ui::text_muted())
                                        .wrap()
                                        .grow(1.0)
                                        .min_w(0.0),
                                ),
                        )
                        .child(
                            text(format!(
                                "Also appears over the game for {LORE_SECONDS} seconds when you enter a zone, then folds into a tab under the campaign HUD. Hover the tab, press {}, or use the dock to open it again.",
                                s.settings.hotkeys.lore_cue
                            ))
                            .font(ui::META)
                            .color(ui::text_muted())
                            .wrap()
                            .w_full(),
                        )
                        .child(actions),
                )
        });

    let fraction = if total_steps > 0 {
        done_count as f32 / total_steps as f32
    } else {
        0.0
    };
    const ROUTE_WINDOW: usize = 7;
    let max_first = act_end.saturating_sub(ROUTE_WINDOW).max(act_start);
    let first = current_index
        .saturating_sub(1)
        .max(act_start)
        .min(max_first);
    let last = (first + ROUTE_WINDOW).min(act_end);

    let mut up_next = col().w_full().gap(2.0).px(8.0).py(6.0);
    for index in first..last {
        let entry = &route.steps[index];
        let step_done = done_steps.contains(&entry.step.id);
        let is_current = index == current_index;
        let row_fill = if is_current {
            ui::accent().alpha(0.08)
        } else {
            Color::TRANSPARENT
        };
        let row_border = if is_current {
            ui::accent().alpha(0.28)
        } else {
            Color::TRANSPARENT
        };
        let tick_control = el()
            .key(format!("route-tick-{index}"))
            .role("checkbox")
            .label(format!("Mark step {} done", index + 1))
            .checked(step_done)
            .size(26.0, 26.0)
            .center()
            .radius(6.0)
            .hover(ui::line(0.06))
            .press(ui::line(0.10))
            .hit()
            .focusable(true)
            .focus_ring(2.0, 1.0, ui::accent().alpha(0.55))
            .cursor(Cursor::Pointer)
            .on_press(move |s: &mut State| s.send(Cmd::ToggleStepDone(index)))
            .child(ui::tick(step_done).inert());

        let body_control = col()
            .key(format!("route-body-{index}"))
            .gap(2.0)
            .grow(1.0)
            .min_w(0.0)
            .hit()
            .cursor(Cursor::Pointer)
            .on_press(move |s: &mut State| s.send(Cmd::JumpToStep(index)))
            .child(
                text(entry.step.description.clone())
                    .font(ui::LABEL)
                    .color(if is_current {
                        ui::text_primary()
                    } else if step_done {
                        ui::text_muted()
                    } else {
                        ui::text_secondary()
                    })
                    .max_lines(1)
                    .truncate_fade(),
            )
            .child(
                text(format!("#{} · {}", index - act_start + 1, entry.step.zone))
                    .font(ui::CAPTION)
                    .color(ui::text_muted())
                    .truncate_fade()
                    .single_line(),
            );

        let trailing = if is_current {
            ui::badge("Now", ui::accent())
        } else {
            ui::ghost_button("Go")
                .key(format!("route-go-{index}"))
                .on_press(move |s: &mut State| s.send(Cmd::JumpToStep(index)))
        };

        up_next = up_next.child(
            row()
                .key(format!("route-step-{index}"))
                .w_full()
                .gap(8.0)
                .px(8.0)
                .py(6.0)
                .radius(6.0)
                .fill(row_fill)
                .border(1.0, row_border)
                .items_center()
                .child(tick_control)
                .child(body_control)
                .child(trailing),
        );
    }
    if route.steps.is_empty() {
        up_next = up_next.child(
            text("No route steps loaded.")
                .font(ui::META)
                .color(ui::text_muted())
                .padding(16.0),
        );
    }

    let progress_card = ui::card().w_full().child(ui::pane_head("Progress", "this run")).child(ui::rule()).child(
        col()
            .w_full()
            .gap(14.0)
            .padding(16.0)
            .child(
                row()
                    .w_full()
                    .items_end()
                    .gap(4.0)
                    .child(
                        text(if total_steps > 0 {
                            (current_index + 1).to_string()
                        } else {
                            "—".into()
                        })
                        .font(ui::VALUE)
                        .color(ui::text_primary()),
                    )
                    .child(
                        text(if total_steps > 0 {
                            format!(" / {total_steps}")
                        } else {
                            String::new()
                        })
                        .font(ui::NUMBER)
                        .color(ui::text_muted())
                        .pb(5.0),
                    )
                    .child(el().grow(1.0))
                    .child(
                        text(format!("{:.0}%", fraction * 100.0))
                            .font(ui::NUMBER)
                            .color(ui::accent_soft())
                            .pb(4.0),
                    ),
            )
            .child(ui::progress(fraction))
            .child(
                row()
                    .w_full()
                    .gap(20.0)
                    .child(ui::stat(done_count.to_string(), "steps done"))
                    .child(ui::stat(
                        total_steps.saturating_sub(done_count).to_string(),
                        "steps left",
                    ))
                    .child(ui::stat(
                        format!("{current_act} of {total_acts}"),
                        "act",
                    )),
            ),
    );

    let hotkeys = ui::card()
        .w_full()
        .child(ui::pane_head("Hotkeys", "while the game is focused"))
        .child(ui::rule())
        .child(
            col()
                .w_full()
                .gap(2.0)
                .px(8.0)
                .py(8.0)
                .child(ui::key_row(
                    "Campaign HUD",
                    &s.settings.hotkeys.toggle_overlay,
                ))
                .child(ui::key_row("Next step", &s.settings.hotkeys.next_step))
                .child(ui::key_row(
                    "Previous step",
                    &s.settings.hotkeys.prev_step,
                ))
                .child(ui::key_row(
                    "Timer overlay",
                    &s.settings.hotkeys.toggle_speedrun,
                ))
                .child(ui::key_row(
                    "Timer start/stop",
                    &s.settings.hotkeys.speedrun_start_stop,
                ))
                .child(ui::key_row(
                    "Timer split",
                    &s.settings.hotkeys.speedrun_split,
                ))
                .child(ui::key_row(
                    "Timer finish",
                    &s.settings.hotkeys.speedrun_finish,
                ))
                .child(ui::key_row(
                    "Timer reset",
                    &s.settings.hotkeys.speedrun_reset,
                ))
                .child(
                    row()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap(8.0)
                        .px(4.0)
                        .pt(8.0)
                        .child(
                            ui::button("Edit hotkeys in Settings", ui::ButtonKind::Ghost)
                                .on_press(|s: &mut State| {
                                    s.open_page(Page::Settings);
                                    s.settings_tab = 0;
                                }),
                        ),
                ),
        );

    let mut act_jump = row().w_full().gap(4.0).flex_wrap().px(14.0).py(8.0);
    for (act_num, act_name, start_idx) in route.act_starts() {
        let chip_label = if act_num <= 4 {
            format!("Act {act_num}")
        } else {
            format!("Int {}", act_num - 4)
        };
        act_jump = act_jump.child(
            ui::chip(chip_label, act_num == current_act)
                .key(format!("route-act-{act_num}"))
                .help(act_name)
                .on_press(move |s: &mut State| s.send(Cmd::JumpToStep(start_idx))),
        );
    }

    let up_next_card = ui::card()
        .w_full()
        .child(ui::pane_head(
            "Route",
            format!("step {} of {}", current_index + 1, total_steps),
        ))
        .child(ui::rule())
        .child(act_jump)
        .child(ui::rule())
        .child(up_next);

    let mut left_column = col()
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0)
        .gap(16.0)
        .child(current)
        .child(campaign_speedrun_card(s, t));
    if let Some(story) = story {
        left_column = left_column.child(story);
    }
    left_column = left_column
        .child(preview)
        .scroll(ScrollSpec { stick_bottom: false })
        .scroll_edge_fade(14.0);

    col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(18.0)
        .child(head)
        .child(
            row()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .gap(16.0)
                .child(left_column)
                .child(
                    // A short window cannot show all three cards; the rail scrolls
                    // instead of clipping the last one.
                    col()
                        .w(320.0)
                        .min_w(320.0)
                        .min_h(0.0)
                        .gap(16.0)
                        .child(progress_card)
                        .child(up_next_card)
                        .child(hotkeys)
                        .scroll(ScrollSpec { stick_bottom: false })
                        .scroll_edge_fade(14.0),
                ),
        )
}


// ----------------------------------------------------------------------- regex

/// Compact one-line label for a regex, used in the copy/paste feedback.
fn short(value: &str) -> String {
    let trimmed = value.trim();
    if trimmed.chars().count() <= 42 {
        return trimmed.to_string();
    }
    let head: String = trimmed.chars().take(39).collect();
    format!("{head}…")
}

/// Paste a slot into whatever window has focus, after the copy succeeds. The value is
/// moved in, so the handler owns the string it needs.
fn copy_slot(value: String) -> impl Fn(&mut State) + 'static {
    move |s: &mut State| {
        let copied = crate::platform::copy_to_clipboard(&value);
        if copied {
            s.feedback_gen = s.feedback_gen.wrapping_add(1);
        }
        s.last_action = if copied {
            format!("Copied: {}", short(&value))
        } else {
            "Clipboard is busy — try again".to_string()
        };
    }
}

fn paste_slot(value: String) -> impl Fn(&mut State) + 'static {
    move |s: &mut State| {
        let copied = crate::platform::copy_to_clipboard(&value);
        if copied {
            crate::platform::send_paste(true);
            s.feedback_gen = s.feedback_gen.wrapping_add(1);
        }
        s.last_action = if copied {
            "Pasted into the focused search box".to_string()
        } else {
            "Clipboard is busy — try again".to_string()
        };
    }
}

// ----------------------------------------------------------------------- regex

/// The combined Search page: saved regex slots or a generated builder search.
fn search_page(s: &State, _t: &tok::Theme) -> El {
    let saved = s.search_mode == SearchMode::Saved;
    let head = ui::head_with(
        ui::page_head(
            "Search",
            "Eight paste-ready regex slots per preset, or compose one from modifiers.",
        ),
        ui::segmented(
            &[("Saved", saved), ("Compose", !saved)],
            |s: &mut State, index: usize| {
                s.search_mode = if index == 0 {
                    SearchMode::Saved
                } else {
                    SearchMode::Builder
                };
                s.last_action.clear();
            },
        ),
    );

    let body = if saved {
        regex_body(s)
    } else {
        crate::builders::builders_body(s)
    };

    col()
        .w_full()
        .h_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(16.0)
        .child(head)
        .child(body)
}

/// Saved-regex half of the Search page.
fn regex_body(s: &State) -> El {
    let selected = s.selected_preset();
    let main = if s.regex_filter == crate::regex::RegexFilter::All {
        row()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .gap(16.0)
            .child(preset_rail(s, selected))
            .child(slot_table(s, selected))
    } else {
        regex_filter_results(s, s.regex_filter)
    };

    col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(14.0)
        .child(regex_filter_bar(s))
        .child(if s.preset_editing { preset_editor(s) } else { row() })
        .child(main)
}

/// The preset editor card: name, category, enabled, and the eight slots.
fn preset_editor(s: &State) -> El {
    let mut slots = col().w_full().gap(6.0);
    for (index, edit) in s.preset_slots.iter().enumerate() {
        let len = edit.text.trim().chars().count();
        slots = slots.child(
            row()
                .w_full()
                .items_center()
                .gap(10.0)
                .child(ui::keycap(format!("{}", index + 1), false))
                .child(
                    ui::field(format!("preset-slot-{index}"))
                        .grow(1.0)
                        .min_w(0.0)
                        .child(
                            text_input(edit, type_::MONO_CAPTION)
                                .color(ui::text_primary())
                                .single_line()
                                .w_full()
                                .min_w(0.0)
                                .on_edit(move |s: &mut State| &mut s.preset_slots[index]),
                        ),
                )
                .child(ui::badge(
                    format!("{len}/250"),
                    if len > 250 { ui::warn() } else { ui::text_muted() },
                )),
        );
    }

    ui::card()
        .w_full()
        .child(ui::pane_head(
            "Edit preset",
            "saved to regex-presets.json; the copy/paste hotkeys use it at once",
        ))
        .child(ui::rule())
        .child(
            col()
                .w_full()
                .gap(8.0)
                .padding(14.0)
                .child(
                    row()
                        .w_full()
                        .items_center()
                        .gap(10.0)
                        .child(
                            ui::field("preset-name")
                                .grow(1.0)
                                .min_w(0.0)
                                .child(
                                    text_input(&s.preset_name, type_::LABEL)
                                        .color(ui::text_primary())
                                        .single_line()
                                        .w_full()
                                        .min_w(0.0)
                                        .on_edit(|s: &mut State| &mut s.preset_name),
                                ),
                        )
                        .child(
                            ui::field("preset-category")
                                .w(180.0)
                                .child(
                                    text_input(&s.preset_category, type_::LABEL)
                                        .color(ui::text_primary())
                                        .single_line()
                                        .w_full()
                                        .min_w(0.0)
                                        .on_edit(|s: &mut State| &mut s.preset_category),
                                ),
                        )
                        .child(ui::chip("Enabled", s.preset_enabled).on_press(|s: &mut State| {
                            s.preset_enabled = !s.preset_enabled;
                        })),
                )
                .child(slots)
                .child(
                    row()
                        .w_full()
                        .items_center()
                        .gap(8.0)
                        .child(
                            ui::button("Save preset", ui::ButtonKind::Primary)
                                .on_press(|s: &mut State| preset_save(s)),
                        )
                        .child(
                            ui::ghost_button("Duplicate")
                                .on_press(|s: &mut State| preset_duplicate(s)),
                        )
                        .child(
                            ui::ghost_button(if s.preset_confirm_delete {
                                "Delete — click again"
                            } else {
                                "Delete"
                            })
                            .on_press(|s: &mut State| {
                                if s.preset_confirm_delete {
                                    preset_delete(s);
                                } else {
                                    s.preset_confirm_delete = true;
                                    let name = s
                                        .presets
                                        .get(s.selected_preset())
                                        .map(|preset| preset.name.clone())
                                        .unwrap_or_default();
                                    s.preset_status =
                                        format!("Press Delete again to remove {name}");
                                }
                            }),
                        )
                        .child(el().grow(1.0))
                        .child(
                            ui::ghost_button("Close")
                                .on_press(|s: &mut State| s.preset_editing = false),
                        ),
                )
                .child(
                    text(if s.preset_status.is_empty() {
                        "Editing the selected preset".to_string()
                    } else {
                        s.preset_status.clone()
                    })
                    .font(ui::META)
                    .color(ui::text_muted())
                    .truncate_fade(),
                ),
        )
}

/// Load the drafts from one preset.
fn preset_load_fields(s: &mut State, index: usize) {
    let Some(preset) = s.presets.get(index) else {
        return;
    };
    s.preset_name = TextEdit::new(preset.name.as_str());
    s.preset_category = TextEdit::new(preset.category.as_str());
    s.preset_enabled = preset.is_enabled;
    s.preset_slots = (1..=8)
        .map(|slot| TextEdit::new(crate::regex::slot_text_of(preset, slot)))
        .collect();
    s.preset_edit_for = index;
}

/// Open the editor on the selected preset.
fn preset_open(s: &mut State) {
    s.preset_confirm_delete = false;
    let index = s.selected_preset();
    preset_load_fields(s, index);
    s.preset_editing = true;
    s.preset_status = "Editing the selected preset".into();
}

/// Write the list to disk and hand it to the hotkey thread.
fn preset_commit(s: &mut State) {
    *s.preset_shared.lock().unwrap_or_else(|e| e.into_inner()) = s.presets.clone();
    s.hud.preset_version.fetch_add(1, Ordering::Release);
    match crate::regex::save_presets(&s.presets) {
        Ok(()) => s.preset_status = format!("Saved {} presets", s.presets.len()),
        Err(error) => s.preset_status = format!("Could not save: {error:#}"),
    }
}

/// Keep the drafts pointing at the selected preset when the selection changes.
fn preset_sync(s: &mut State) {
    if !s.preset_editing {
        return;
    }
    let selected = s.selected_preset();
    if selected != s.preset_edit_for {
        preset_load_fields(s, selected);
    }
}

fn preset_save(s: &mut State) {
    let index = s.selected_preset();
    let name = s.preset_name.text.trim().to_string();
    if name.is_empty() {
        s.preset_status = "The preset needs a name".into();
        return;
    }
    let category = s.preset_category.text.trim().to_string();
    let enabled = s.preset_enabled;
    let slots: Vec<String> = s
        .preset_slots
        .iter()
        .map(|edit| edit.text.trim().to_string())
        .collect();
    let Some(preset) = s.presets.get_mut(index) else {
        return;
    };
    preset.name = name;
    preset.category = category;
    preset.is_enabled = enabled;
    for (slot, text) in slots.into_iter().enumerate() {
        crate::regex::set_slot_text(preset, slot + 1, text);
    }
    preset_commit(s);
}

fn preset_new(s: &mut State) {
    s.preset_confirm_delete = false;
    s.presets.push(crate::regex::blank_preset("New preset"));
    let index = s.presets.len() - 1;
    s.preset_index.store(index, Ordering::Relaxed);
    preset_load_fields(s, index);
    s.preset_editing = true;
    preset_commit(s);
    s.preset_status = "New preset — type a name and its searches, then Save".into();
}

fn preset_duplicate(s: &mut State) {
    let index = s.selected_preset();
    let Some(original) = s.presets.get(index).cloned() else {
        return;
    };
    let mut copy = original;
    copy.name = format!("{} copy", copy.name);
    s.presets.insert(index + 1, copy);
    s.preset_index.store(index + 1, Ordering::Relaxed);
    preset_load_fields(s, index + 1);
    s.preset_editing = true;
    preset_commit(s);
}

fn preset_delete(s: &mut State) {
    s.preset_confirm_delete = false;
    if s.presets.len() <= 1 {
        s.preset_status = "At least one preset has to stay".into();
        return;
    }
    let index = s.selected_preset().min(s.presets.len() - 1);
    let removed = s.presets.remove(index);
    let next = index.min(s.presets.len() - 1);
    s.preset_index.store(next, Ordering::Relaxed);
    preset_load_fields(s, next);
    preset_commit(s);
    s.preset_status = format!("Removed {}", removed.name);
}

/// Filter chips for the Regex page: each narrows the list to searches that look
/// for that thing, across every preset.
fn regex_filter_bar(s: &State) -> El {
    let mut bar = ui::toolbar();
    for filter in crate::regex::RegexFilter::ALL {
        bar = bar.child(
            ui::chip(filter.label(), s.regex_filter == filter)
                .on_press(move |s: &mut State| s.regex_filter = filter),
        );
    }

    let count = if s.regex_filter == crate::regex::RegexFilter::All {
        format!("{} presets", s.presets.len())
    } else {
        format!(
            "{} searches",
            crate::regex::filter_slots(&s.presets, s.regex_filter).len()
        )
    };
    bar.child(el().grow(1.0)).child(
        text(count)
            .font(ui::META)
            .color(ui::text_muted()),
    )
}

/// One search: its chord, the regex, what it looks for, and the two actions.
fn search_row(
    key: String,
    slot: usize,
    value: &str,
    context: Option<String>,
    on_copy: impl Fn(&mut State) + 'static,
    on_paste: impl Fn(&mut State) + 'static,
) -> El {
    let looks_for = crate::regex::looks_for(value);
    let mut text_col = col().grow(1.0).min_w(0.0).gap(3.0);
    if let Some(context) = context {
        text_col = text_col.child(
            text(context)
                .font(ui::META)
                .color(ui::text_muted())
                .truncate()
                .single_line(),
        );
    }
    text_col = text_col
        .child(
            text(value.to_string())
                .font(ui::CODE)
                .color(ui::text_primary())
                .wrap_anywhere()
                .max_lines(2)
                .help(value.to_string()),
        )
        .child(
            text(looks_for)
                .font(ui::META)
                .color(ui::text_muted())
                .truncate()
                .single_line(),
        );

    row()
        .key(key)
        .w_full()
        .items_center()
        .gap(12.0)
        .px(16.0)
        .py(10.0)
        .hover(ui::line(0.03))
        .hover_group()
        .child(
            ui::keycap(slot.to_string(), true)
                .help(format!("Shift+{slot} pastes this search")),
        )
        .child(text_col)
        .child(
            row()
                .gap(6.0)
                .items_center()
                // At rest the actions recede; they come forward on hover.
                .group_opacity(0.82, 1.0)
                .child(
                    ui::button_with_icon(ui::Icon::Copy, "Copy", ui::ButtonKind::Ghost)
                        .on_press(on_copy),
                )
                .child(
                    ui::button_with_icon(ui::Icon::Paste, "Paste", ui::ButtonKind::Secondary)
                        .on_press(on_paste),
                ),
        )
}

/// A filtered, cross-preset list of usable searches.
fn regex_filter_results(s: &State, filter: crate::regex::RegexFilter) -> El {
    let matches = crate::regex::filter_slots(&s.presets, filter);
    let mut list = col().w_full();
    for (n, (preset_index, slot)) in matches.iter().enumerate() {
        let preset = &s.presets[*preset_index];
        let value = preset.slot(*slot).trim().to_string();
        list = list.child(search_row(
            format!("regex-filter-{preset_index}-{slot}"),
            *slot,
            &value,
            Some(format!("{}", preset.name)),
            copy_slot(value.clone()),
            paste_slot(value.clone()),
        ));
        if n + 1 < matches.len() {
            list = list.child(ui::rule());
        }
    }

    let body = if matches.is_empty() {
        col()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .child(ui::empty_state(
                "Filter",
                "No searches match",
                "Try another category, or All to go back to the presets.",
            ))
    } else {
        list.scroll(ScrollSpec { stick_bottom: false })
            .scroll_edge_fade(16.0)
            .grow(1.0)
            .min_h(0.0)
    };

    ui::card()
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0)
        .child(ui::pane_head(
            "Filtered searches",
            format!("{} categories · {} searches", filter.label(), matches.len()),
        ))
        .child(ui::rule())
        .child(body)
}

/// The preset list. A preset's name is the only way to tell two campaign presets apart,
/// so it wraps to two lines instead of truncating.
fn preset_rail(s: &State, selected: usize) -> El {
    let mut list = col().w_full().gap(1.0);
    for (i, preset) in s.presets.iter().enumerate() {
        list = list.child(preset_row(preset, i, i == selected));
    }

    ui::card()
        .w(252.0)
        .min_w(252.0)
        .min_h(0.0)
        .self_start()
        .padding(8.0)
        .gap(8.0)
        .child(
            row()
                .w_full()
                .items_center()
                .justify_between()
                .px(6.0)
                .pt(2.0)
                .child(ui::eyebrow("Presets"))
                .child(ui::badge(s.presets.len().to_string(), ui::text_muted())),
        )
        .child(
            list.scroll(ScrollSpec { stick_bottom: false })
                .scroll_edge_fade(12.0)
                .min_h(0.0),
        )
        .child(
            row()
                .w_full()
                .items_center()
                .gap(6.0)
                .px(6.0)
                .child(
                    ui::ghost_button("Edit preset")
                        .grow(1.0)
                        .on_press(|s: &mut State| preset_open(s)),
                )
                .child(ui::icon_button(ui::Icon::Plus).on_press(|s: &mut State| preset_new(s))),
        )
        .child(ui::rule())
        .child(
            row()
                .w_full()
                .items_center()
                .gap(7.0)
                .px(6.0)
                .py(6.0)
                .child(ui::keycap("⇧1–8", false))
                .child(
                    text("pastes the slot")
                        .font(ui::META)
                        .color(ui::text_muted()),
                ),
        )
}

fn preset_row(preset: &crate::regex::Preset, index: usize, selected: bool) -> El {
    let filled = (1..=8).filter(|slot| preset.slot_is_usable(*slot)).count();
    let name = preset.name.clone();

    row()
        .key(format!("preset-{index}"))
        .w_full()
        .min_h(44.0)
        .items_center()
        .gap(9.0)
        .px(8.0)
        .py(5.0)
        .radius(7.0)
        .fill(if selected { ui::raised() } else { Color::TRANSPARENT })
        .border(1.0, if selected { ui::line(0.10) } else { Color::TRANSPARENT })
        .hover(ui::line(0.04))
        .press(ui::line(0.06))
        .press_scale(0.99)
        .hit()
        .focusable(true)
        .focus_ring(2.0, 1.0, ui::accent().alpha(0.55))
        .cursor(Cursor::Pointer)
        .role("tab")
        .label(name.clone())
        .checked(selected)
        .motion(tok::motion::SNAPPY)
        .on_press(move |st: &mut State| {
            st.preset_index.store(index, Ordering::Relaxed);
            st.last_action.clear();
        })
        .child(
            el()
                .w(2.0)
                .h(16.0)
                .radius(1.0)
                .fill(if selected { ui::accent() } else { Color::TRANSPARENT }),
        )
        .child(
            text(name)
                .font(if selected { ui::LABEL_ON } else { ui::LABEL })
                .color(if selected {
                    ui::text_primary()
                } else {
                    ui::text_secondary()
                })
                .wrap()
                .max_lines(2)
                .grow(1.0)
                .min_w(0.0),
        )
        .child(ui::badge(filled.to_string(), if selected { ui::accent() } else { ui::text_muted() }))
}

/// The selected preset's eight slots.
fn slot_table(s: &State, selected: usize) -> El {
    let Some(preset) = s.presets.get(selected) else {
        return no_presets();
    };
    let filled = (1..=8).filter(|slot| preset.slot_is_usable(*slot)).count();

    let header = row()
        .w_full()
        .items_center()
        .justify_between()
        .gap(16.0)
        .px(16.0)
        .h(ui::CARD_HEAD)
        .child(
            col()
                .gap(2.0)
                .child(
                    text(preset.name.clone())
                        .font(ui::HEADING)
                        .color(ui::text_primary())
                        .truncate()
                        .max_w(420.0),
                )
                .child(
                    text(if preset.category.is_empty() {
                        "Saved preset".to_string()
                    } else {
                        format!("{} preset", preset.category)
                    })
                    .font(ui::META)
                    .color(ui::text_muted())
                    .truncate()
                    .single_line(),
                ),
        )
        .child(ui::slot_meter(filled, 8));

    let mut cells = col().w_full();
    for slot in 1..=8usize {
        cells = cells.child(slot_row(preset, slot));
        if slot < 8 {
            cells = cells.child(ui::rule());
        }
    }

    ui::card()
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0)
        .child(header)
        .child(ui::rule())
        .child(
            cells
                .scroll(ScrollSpec { stick_bottom: false })
                .scroll_edge_fade(16.0)
                .grow(1.0)
                .min_h(0.0),
        )
        .child(ui::rule())
        .child(regex_footer(s, filled))
}

fn slot_row(preset: &crate::regex::Preset, slot: usize) -> El {
    let usable = preset.slot_is_usable(slot);
    let value = preset.slot(slot).trim().to_string();
    let placeholder = !usable && !value.is_empty();

    if usable {
        return search_row(
            format!("slot-{slot}"),
            slot,
            &value,
            None,
            copy_slot(value.clone()),
            paste_slot(value.clone()),
        );
    }

    row()
        .key(format!("slot-{slot}"))
        .w_full()
        .min_h(38.0)
        .items_center()
        .gap(12.0)
        .px(16.0)
        .py(8.0)
        .child(ui::keycap(slot.to_string(), false))
        .child(
            text(if placeholder {
                "Placeholder text — not a search"
            } else {
                "No search saved"
            })
            .font(ui::META)
            .color(ui::text_muted())
            .truncate()
            .grow(1.0)
            .min_w(0.0),
        )
}

fn regex_footer(_s: &State, filled: usize) -> El {
    // Confirmations are toasts now; the footer only states the preset's readiness.
    let message = if filled == 0 {
        "No usable searches in this preset".to_string()
    } else {
        format!("{filled} of 8 searches ready to paste")
    };

    row()
        .w_full()
        .items_center()
        .gap(8.0)
        .px(16.0)
        .py(11.0)
        .child(ui::status_dot(filled > 0))
        .child(
            text(message)
                .font(ui::META)
                .color(ui::text_muted())
                .truncate_fade()
                .grow(1.0)
                .min_w(0.0),
        )
}

fn no_presets() -> El {
    ui::card()
        .grow(1.0)
        .min_h(0.0)
        .child(ui::empty_state(
            "Search",
            "No presets loaded",
            "The preset file is missing or unreadable. The shipped defaults are written back on the next start.",
        ))
}

pub fn regex_overlay_card(s: &State, t: &tok::Theme) -> El {
    let mut card = col()
        .key("regex-hud")
        .w(470.0)
        .gap(3.0)
        .padding(12.0)
        .radius(tok::radius::LG)
        .fill(t.bg.alpha(0.62))
        .border(1.0, t.card_border)
        .shadow(6.0, 24.0, Color::BLACK.alpha(0.36))
        .child(
            row()
                .w_full()
                .gap(8.0)
                .child(text("REGEX").font(type_::MONO_CAPTION).color(crate::ui::accent()))
                .child(
                    text(
                        s.presets
                            .get(s.selected_preset())
                            .map(|p| p.name.clone())
                            .unwrap_or_default(),
                    )
                    .font(type_::MONO_CAPTION)
                    .color(t.text_secondary)
                    .truncate_fade()
                    .grow(1.0)
                    .min_w(0.0),
                ),
        );

    match s.presets.get(s.selected_preset()) {
        None => {
            card = card.child(
                text("No presets")
                    .font(type_::LABEL)
                    .color(t.text_secondary),
            );
        }
        Some(preset) => {
            for slot in 1..=8usize {
                if !preset.slot_is_usable(slot) {
                    continue;
                }
                card = card.child(
                    row()
                        .key(format!("regex-slot-{slot}"))
                        .w_full()
                        .gap(8.0)
                        .items_center()
                        .child(
                            text(format!("⇧{slot}"))
                                .font(type_::MONO_CAPTION)
                                .color(crate::ui::accent_soft())
                                .w(24.0),
                        )
                        .child(
                            text(preset.slot(slot).to_string())
                                .font(type_::MONO_CAPTION)
                                .color(t.text)
                                .truncate_fade()
                                .grow(1.0)
                                .min_w(0.0),
                        ),
                );
            }
        }
    }

    let placement = crate::app::layout_placement("regex");
    let (ox, oy) = crate::app::layout_point("regex");
    card.scale(placement.scale)
        .opacity(placement.opacity)
        .pin(Some(ox), Some(oy), None, None)
}

/// The in-game regex cheatsheet: the eight slots of the selected preset, with the
/// `Shift+1..8` chord that pastes each one. Click-through, so it never blocks a click.
pub fn regex_overlay_view(s: &State, _cx: &mut Cx<State>) -> El {
    let root = col().w_full().h_full();
    if !s.visible {
        return root;
    }
    let t = crate::ui::theme();
    root.child(regex_overlay_card(s, &t))
}

// ----------------------------------------------------------------------- notes

/// The note editor. Its window is interactive (not click-through), so it cannot be
/// one of the HUD surfaces.
pub fn notes_view(s: &State, _cx: &mut Cx<State>) -> El {
    let t = crate::ui::theme();
    let dirty = s.notes.text != s.notes_saved;

    let mut header = row()
        .w_full()
        .gap(8.0)
        .items_center()
        .child(text("Notes").font(type_::SECTION).color(t.text))
        .child(
            text(if dirty { "editing…" } else { "saved" })
                .font(type_::MONO_CAPTION)
                .color(crate::ui::accent_soft()),
        )
        .child(ui::segmented(
            &[
                ("Edit", !s.notes_checklist_mode),
                ("Checklist", s.notes_checklist_mode),
            ],
            |s: &mut State, idx: usize| {
                s.notes_checklist_mode = idx == 1;
                if !s.notes_checklist_mode && s.notes_click_through {
                    s.notes_click_through = false;
                    if let Some(helpers) = &s.helper_windows {
                        crate::platform::set_helper_click_through(
                            helpers,
                            crate::platform::Helper::Notes,
                            false,
                        );
                    }
                }
            },
        ));
    if s.notes_checklist_mode {
        header = header.child(
            ui::toggle("Click-through", s.notes_click_through).on_press(|s: &mut State| {
                s.notes_click_through = !s.notes_click_through;
                if let Some(helpers) = &s.helper_windows {
                    crate::platform::set_helper_click_through(
                        helpers,
                        crate::platform::Helper::Notes,
                        s.notes_click_through,
                    );
                }
            }),
        );
    }
    let hk = live_hotkeys(s);
    header = header.child(
        text(if s.notes_click_through {
            format!("Locked · {} unlocks", hk.toggle_notes)
        } else {
            format!("{} hides", hk.toggle_notes)
        })
        .font(type_::MONO_CAPTION)
        .color(t.text_secondary)
        .truncate_fade()
        .grow(1.0)
        .min_w(0.0),
    );

    let body = if s.notes_checklist_mode {
        let items = crate::notes::parse_checklist(&s.notes.text);
        if items.is_empty() {
            ui::empty_state(
                "Checklist",
                "No checklist lines yet",
                "Add `- [ ] task` or `- [x] done` lines in Edit mode to tick them interactively here.",
            )
        } else {
            let mut list = col().w_full().gap(4.0);
            for item in items {
                let idx = item.line_index;
                list = list.child(
                    ui::list_row(format!("note-chk-{idx}"))
                        .child(ui::tick(item.checked))
                        .child(
                            text(item.label)
                                .font(type_::BODY)
                                .color(if item.checked {
                                    t.text_secondary
                                } else {
                                    t.text
                                })
                                .truncate_fade()
                                .grow(1.0)
                                .min_w(0.0),
                        )
                        .on_press(move |s: &mut State| {
                            s.notes.text = crate::notes::toggle_check_line(&s.notes.text, idx);
                            if !s.notes_load_failed && crate::notes::save(&s.notes.text).is_ok() {
                                s.notes_saved = s.notes.text.clone();
                                s.notes_dirty_at = None;
                            }
                        }),
                );
            }
            list.scroll(ScrollSpec { stick_bottom: false })
                .scroll_edge_fade(12.0)
                .w_full()
                .grow(1.0)
                .min_h(0.0)
        }
    } else {
        text_input(&s.notes, type_::BODY)
            .w_full()
            .h_full()
            .color(t.text)
            .on_edit(|s: &mut State| &mut s.notes)
    };

    col()
        .w_full()
        .h_full()
        .gap(8.0)
        .padding(12.0)
        .fill(if s.notes_click_through {
            t.bg.alpha(0.68)
        } else {
            t.bg
        })
        .child(header)
        .child(
            el()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .padding(10.0)
                .radius(tok::radius::LG)
                .fill(if s.notes_click_through {
                    t.card.alpha(0.75)
                } else {
                    t.card
                })
                .border(1.0, t.card_border)
                .child(body),
        )
}

/// When the collapsed dock tab was last used to open the bar, on a process-relative clock.
///
/// The tab sits in the middle of the bar, so the click that opens it is released over the
/// button the expanded layout puts under the pointer (the Speedrun button, today). One
/// click must not toggle two things, so the buttons ignore presses for a moment after the
/// bar opens.
static DOCK_OPENED_AT_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// How long after the bar opens a press is treated as the opening click rather than a new one.
const DOCK_OPEN_GUARD_MS: u64 = 300;

fn dock_ms_since_start() -> u64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_millis() as u64
}

/// True while the press that opened the bar is still the event being delivered.
fn dock_opening_press() -> bool {
    let opened = DOCK_OPENED_AT_MS.load(Ordering::Relaxed);
    opened != 0 && dock_ms_since_start().saturating_sub(opened) < DOCK_OPEN_GUARD_MS
}

/// Collapsible top-center overlay dock for quick one-click overlay toggles in game.
pub fn dock_view(s: &State, _cx: &mut Cx<State>) -> El {
    let root = col().w_full().h_full().items_center();
    if !s.visible {
        return root;
    }
    let t = crate::ui::theme();
    let expanded = s.hud.dock_expanded.load(Ordering::Relaxed);
    if !expanded {
        return root.child(
            el()
                .key("dock-tab")
                .w(76.0)
                .h(22.0)
                .center()
                .radius(tok::radius::MD)
                .fill(t.bg.alpha(0.84))
                .border(1.0, ui::accent().alpha(0.55))
                .hover(ui::accent().alpha(0.28))
                .hit()
                .cursor(Cursor::Pointer)
                .on_press(|s: &mut State| {
                    DOCK_OPENED_AT_MS.store(dock_ms_since_start(), Ordering::Relaxed);
                    s.hud.dock_expanded.store(true, Ordering::Relaxed);
                    crate::log::line("dock: expanded by click");
                })
                .child(ui::icon(ui::Icon::ChevronDown, 14.0, ui::accent())),
        );
    }

    // Every button runs one action and then collapses the bar, so each call site below is a
    // single line and the open-click guard cannot be forgotten.
    let dock_btn = |key: &'static str,
                    icon: ui::Icon,
                    active: bool,
                    label: &'static str,
                    action: fn(&mut State)| {
        el()
            .key(key)
            .label(label)
            .help(label)
            .size(34.0, 32.0)
            .center()
            .radius(tok::radius::SM)
            .fill(if active { ui::accent().alpha(0.22) } else { t.card })
            .border(1.0, if active { ui::accent() } else { t.card_border })
            .hover(if active {
                ui::accent().alpha(0.32)
            } else {
                ui::line(0.10)
            })
            .press(ui::accent().alpha(0.36))
            .hit()
            .cursor(Cursor::Pointer)
            .on_press(move |s: &mut State| {
                if dock_opening_press() {
                    return;
                }
                action(s);
                s.hud.dock_expanded.store(false, Ordering::Relaxed);
            })
            .child(ui::icon(
                icon,
                15.0,
                if active { ui::accent() } else { t.text_secondary },
            ))
    };

    let mut body = col()
        .gap(6.0)
        .items_center()
        .child(
            row()
                .key("dock-bar")
                .h(44.0)
                .gap(6.0)
                .padding(6.0)
                .items_center()
                .radius(tok::radius::LG)
                .fill(t.bg.alpha(0.68))
                .border(1.0, t.card_border)
                .shadow(4.0, 16.0, Color::BLACK.alpha(0.45))
                .child(dock_btn(
                    "dock-hud",
                    ui::Icon::Campaign,
                    s.hud.overlay_enabled(),
                    "Campaign HUD",
                    |s| s.toggle_campaign_hud(),
                ))
                .child(dock_btn(
                    "dock-lore",
                    ui::Icon::Info,
                    s.hud.lore_showing(),
                    "Story card · show this zone's story",
                    |s| s.show_lore(),
                ))
                .child(dock_btn(
                    "dock-regex",
                    ui::Icon::Search,
                    s.hud.regex_overlay_enabled(),
                    "Regex Cheatsheet",
                    |s| s.toggle_regex_overlay(),
                ))
                .child(dock_btn(
                    "dock-notes",
                    ui::Icon::Guides,
                    s.hud.notes_enabled(),
                    "Notes",
                    |s| s.toggle_notes(),
                ))
                .child(dock_btn(
                    "dock-timer",
                    ui::Icon::Play,
                    s.hud.speedrun_enabled(),
                    "Speedrun Timer",
                    |s| s.toggle_timer(),
                ))
                .child(dock_btn(
                    "dock-board",
                    ui::Icon::Craft,
                    s.hud.whiteboard_enabled(),
                    "Whiteboard",
                    |s| s.toggle_whiteboard(),
                ))
                .child(dock_btn(
                    "dock-wheel",
                    ui::Icon::Dot,
                    s.hud.wheel_enabled(),
                    "Selection Wheel",
                    |s| s.toggle_wheel(),
                ))
                .children(crate::features::CLASS_PICKER.then(|| {
                    dock_btn(
                        "dock-classes",
                        ui::Icon::Tree,
                        s.hud.class_picker_enabled(),
                        "Class Picker",
                        |s| s.toggle_class_picker(),
                    )
                }))
                .child(el().w(1.0).h(20.0).fill(ui::line(0.10)))
                .child(
                    el()
                        .key("dock-collapse")
                        .size(24.0, 32.0)
                        .center()
                        .radius(tok::radius::SM)
                        .hit()
                        .cursor(Cursor::Pointer)
                        .on_press(|s: &mut State| {
                            if dock_opening_press() {
                                return;
                            }
                            s.hud.dock_expanded.store(false, Ordering::Relaxed);
                        })
                        .child(ui::icon(ui::Icon::ChevronUp, 13.0, t.text_secondary)),
                ),
        )
        .child(dock_search_row(s, &t));
    // Always shown, not only while the timer overlay is on: while the game holds the
    // keyboard, this strip is the only way to control the timer without leaving the
    // game (the global keys cannot reach us then, but clicks do).
    body = body.child(dock_timer_row(s, &t));
    root.child(body)
}

/// Compact clickable timer strip in the expanded dock: a focus-safe workaround when
/// global hotkeys are unavailable or inconvenient mid-run.
fn dock_timer_row(s: &State, t: &tok::Theme) -> El {
    let snap = s.speedrun.snapshot();
    let chip = |key: &'static str,
                label: &'static str,
                accent: bool,
                enabled: bool,
                action: fn(&mut State)| {
        let base = el()
            .key(key)
            .label(label)
            .h(18.0)
            .px(7.0)
            .center()
            .radius(tok::radius::SM)
            .fill(if !enabled {
                Color::TRANSPARENT
            } else if accent {
                ui::accent().alpha(0.22)
            } else {
                t.card
            })
            .border(
                1.0,
                if !enabled {
                    ui::line(0.06)
                } else if accent {
                    ui::accent()
                } else {
                    t.card_border
                },
            )
            .child(
                text(label).font(type_::MONO_CAPTION).color(if !enabled {
                    t.text_secondary.alpha(0.35)
                } else if accent {
                    ui::accent()
                } else {
                    t.text
                }),
            );
        if enabled {
            base.hover(ui::accent().alpha(0.30))
                .press(ui::accent().alpha(0.40))
                .hit()
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut State| {
                    if dock_opening_press() {
                        return;
                    }
                    action(s);
                })
        } else {
            base
        }
    };

    row()
        .key("dock-timer-controls")
        .h(26.0)
        .gap(5.0)
        .padding(4.0)
        .items_center()
        .radius(tok::radius::MD)
        .fill(t.bg.alpha(0.68))
        .border(1.0, t.card_border)
        .child(
            text("TIMER")
                .font(type_::MONO_CAPTION)
                .color(ui::accent()),
        )
        .child(
            text(crate::speedrun::format_clock(snap.total))
                .font(type_::MONO_CAPTION)
                .color(if snap.running { t.text } else { t.text_secondary }),
        )
        .child(el().w(2.0))
        .child(chip(
            "dock-timer-run",
            if snap.running { "Pause" } else { "Start" },
            snap.running,
            true,
            |s| s.speedrun_toggle_run(),
        ))
        .child(chip(
            "dock-timer-split",
            "Split",
            false,
            snap.running,
            |s| s.speedrun_manual_split(),
        ))
        .child(chip(
            "dock-timer-finish",
            "Finish",
            false,
            snap.started && !snap.finished,
            |s| s.speedrun_finish_run(),
        ))
        .child(chip(
            "dock-timer-reset",
            "Reset",
            false,
            snap.started || snap.total > Duration::ZERO,
            |s| s.speedrun_reset_run(),
        ))
}

/// Ordered `(slot, usable)` descriptors for all 8 dock search slots so numbers never skip.
fn dock_search_slots(preset: &crate::regex::Preset) -> [(usize, bool); 8] {
    std::array::from_fn(|i| {
        let slot = i + 1;
        (slot, preset.slot_is_usable(slot))
    })
}

/// The dock's second row: slots 1..=8 of the selected preset, with usable slots clickable
/// and empty/placeholder slots visibly dimmed so slot numbers stay sequential (`1 2 3 4 5 6 7 8`).
///
/// Redundant with `Shift+1..8` on purpose. The low-level keyboard hook is the one part of the
/// hotkey path that cannot be verified from outside the game, and a global hook can be starved
/// by another hook; a click on the dock always works, and the dock never takes focus from the
/// game, so the paste still lands in the game's search box.
fn dock_search_row(s: &State, t: &tok::Theme) -> El {
    let mut row = row()
        .key("dock-searches")
        .h(26.0)
        .gap(4.0)
        .padding(4.0)
        .items_center()
        .radius(tok::radius::MD)
        .fill(t.bg.alpha(0.68))
        .border(1.0, t.card_border)
        .child(
            text("REGEX")
                .font(type_::MONO_CAPTION)
                .color(ui::accent()),
        )
        .child(el().w(4.0));
    let Some(preset) = s.presets.get(s.selected_preset()) else {
        return row.child(
            text("no searches")
                .font(type_::MONO_CAPTION)
                .color(t.text_secondary),
        );
    };
    for (slot, usable) in dock_search_slots(preset) {
        let label = format!("{slot}");
        if usable {
            let summary = crate::regex::looks_for(preset.slot(slot));
            row = row.child(
                el()
                    .key(format!("dock-search-{slot}"))
                    .label(label.clone())
                    .help(format!("Paste slot {slot}: {summary}"))
                    .size(26.0, 18.0)
                    .center()
                    .radius(tok::radius::SM)
                    .fill(t.card)
                    .border(1.0, t.card_border)
                    .hover(ui::accent().alpha(0.30))
                    .press(ui::accent().alpha(0.40))
                    .hit()
                    .cursor(Cursor::Pointer)
                    .on_press(move |s: &mut State| {
                        if dock_opening_press() {
                            return;
                        }
                        s.paste_regex_slot(slot as u8);
                        s.hud.dock_expanded.store(false, Ordering::Relaxed);
                    })
                    .child(
                        text(label)
                            .font(type_::MONO_CAPTION)
                            .color(t.text),
                    ),
            );
        } else {
            row = row.child(
                el()
                    .key(format!("dock-search-{slot}"))
                    .label(label.clone())
                    .help(format!("Slot {slot} is empty"))
                    .size(26.0, 18.0)
                    .center()
                    .radius(tok::radius::SM)
                    .fill(Color::TRANSPARENT)
                    .border(1.0, ui::line(0.06))
                    .child(
                        text(label)
                            .font(type_::MONO_CAPTION)
                            .color(t.text_secondary.alpha(0.35)),
                    ),
            );
        }
    }
    row
}

// -------------------------------------------------------------------- speedrun

const SPEEDRUN_CLOCK: tok::TextStyle = tok::TextStyle::new(26.0, 700.0).mono();
const SPEEDRUN_HUD_CLOCK: tok::TextStyle = tok::TextStyle::new(21.0, 700.0).mono();
const SPEEDRUN_HUD_EYEBROW: tok::TextStyle = tok::TextStyle::new(9.0, 600.0).tracking(0.8);
const SPEEDRUN_HUD_DELTA: tok::TextStyle = tok::TextStyle::new(10.0, 500.0).mono();
const SPEEDRUN_HUD_CAPTION: tok::TextStyle = tok::TextStyle::new(9.5, 500.0).mono();

fn speedrun_status_badge(
    snap: &crate::speedrun::Snapshot,
    pb_flashing: bool,
    t: &tok::Theme,
) -> (&'static str, Color) {
    if snap.running {
        ("RUNNING", ui::accent())
    } else if snap.finished && snap.new_pb {
        (
            "NEW PB",
            if pb_flashing {
                ui::accent_soft()
            } else {
                ui::accent()
            },
        )
    } else if snap.finished {
        ("FINISHED", t.text_secondary)
    } else if snap.started {
        ("PAUSED", t.text_secondary)
    } else {
        ("READY", t.text_secondary)
    }
}

fn speedrun_delta_color(ms: i64, t: &tok::Theme) -> Color {
    if ms <= 0 {
        ui::accent()
    } else {
        t.text_secondary
    }
}

fn speedrun_clock_color(
    snap: &crate::speedrun::Snapshot,
    pb_flashing: bool,
    t: &tok::Theme,
) -> Color {
    if pb_flashing {
        ui::accent_soft()
    } else if snap.running || (snap.finished && snap.new_pb) {
        ui::accent()
    } else {
        t.text_secondary
    }
}

/// Click-through speedrun stopwatch card, rendered inside `HudComposite` (and headless preview).
pub fn speedrun_card(s: &State, t: &tok::Theme) -> El {
    let snap = s.speedrun.snapshot();
    let rows = snap.split_rows();
    let pb_flashing = speedrun_pb_flashing(s, &snap);
    let pl = crate::app::layout_placement("timer");
    let (px, py) = crate::app::layout_point("timer");
    let (status_label, status_color) = speedrun_status_badge(&snap, pb_flashing, t);
    let pb_label = match snap.best {
        Some(best) => format!("PB {}", crate::speedrun::format_clock(best)),
        None => "NO PB".to_string(),
    };

    let border_color = if pb_flashing {
        ui::accent_soft().alpha(0.55)
    } else if snap.running || (snap.finished && snap.new_pb) {
        ui::accent().alpha(0.26)
    } else {
        t.card_border
    };

    let mut clock_row = row()
        .w_full()
        .items_end()
        .gap(6.0)
        .child(
            text(crate::speedrun::format_clock(snap.total))
                .font(SPEEDRUN_HUD_CLOCK)
                .color(speedrun_clock_color(&snap, pb_flashing, t)),
        )
        .child(el().grow(1.0));
    if let Some(delta_ms) = snap.live_pb_delta_ms() {
        clock_row = clock_row.child(
            text(crate::speedrun::format_delta_signed(delta_ms))
                .font(SPEEDRUN_HUD_DELTA)
                .color(speedrun_delta_color(delta_ms, t)),
        );
    }

    let mut card = col()
        .key("speedrun-hud")
        .w(260.0)
        .gap(4.0)
        .padding(9.0)
        .radius(tok::radius::LG)
        .fill(t.bg.alpha(0.76))
        .border(1.0, border_color)
        .shadow(6.0, 24.0, Color::BLACK.alpha(0.42))
        .scale(pl.scale)
        .opacity(pl.opacity)
        .pin(Some(px), Some(py), None, None)
        .child(
            row()
                .w_full()
                .items_center()
                .gap(5.0)
                .child(el().size(5.0, 5.0).radius(2.5).fill(status_color))
                .child(
                    text(status_label)
                        .font(SPEEDRUN_HUD_EYEBROW)
                        .color(status_color),
                )
                .child(el().grow(1.0))
                .child(
                    text(pb_label)
                        .font(SPEEDRUN_HUD_CAPTION)
                        .color(t.text_secondary),
                ),
        )
        .child(clock_row);

    if !rows.is_empty() {
        let mut splits_col = col().w_full().gap(2.0);
        let skip = rows.len().saturating_sub(5);
        for split in rows.iter().skip(skip) {
            let mut split_row = row()
                .w_full()
                .items_center()
                .gap(6.0)
                .child(
                    text(split.zone.clone())
                        .font(SPEEDRUN_HUD_CAPTION)
                        .color(t.text)
                        .grow(1.0)
                        .min_w(0.0)
                        .single_line()
                        .truncate_fade(),
                );
            if let Some(delta_ms) = split.delta_ms {
                split_row = split_row.child(
                    text(crate::speedrun::format_delta_signed(delta_ms))
                        .font(SPEEDRUN_HUD_CAPTION)
                        .color(speedrun_delta_color(delta_ms, t)),
                );
            }
            split_row = split_row.child(
                text(crate::speedrun::format_clock(split.total))
                    .font(SPEEDRUN_HUD_CAPTION)
                    .color(t.text_secondary),
            );
            splits_col = splits_col.child(split_row);
        }
        card = card
            .child(el().w_full().h(1.0).fill(ui::line(0.08)))
            .child(splits_col);
    }

    card
}

/// Standalone scene wrapper for headless `--screenshot speedrun` verification.
pub fn speedrun_view(s: &State, _cx: &mut Cx<State>) -> El {
    let root = col().w_full().h_full();
    if !s.visible {
        return root;
    }
    let t = crate::ui::theme();
    root.child(speedrun_card(s, &t))
}

/// Interactive speedrun controls and splits table on the Campaign page.
///
/// Works both out of game and alongside the in-game overlay, giving a direct
/// mouse fallback for Start/Pause, Split, Finish (PB), Reset, and Clear PB.
fn campaign_speedrun_card(s: &State, t: &tok::Theme) -> El {
    let snap = s.speedrun.snapshot();
    let rows = snap.split_rows();
    let pb_flashing = speedrun_pb_flashing(s, &snap);
    let (status_label, status_color) = speedrun_status_badge(&snap, pb_flashing, t);
    let area = s.hud.current_area_name();
    let subtitle = if !area.is_empty() {
        format!("auto-splits on Client.txt · {area}")
    } else {
        "auto-splits on Client.txt zone loads".to_string()
    };

    let mut header_row = row()
        .w_full()
        .items_center()
        .gap(12.0)
        .flex_wrap()
        .child(
            text(crate::speedrun::format_clock(snap.total))
                .font(SPEEDRUN_CLOCK)
                .color(speedrun_clock_color(&snap, pb_flashing, t)),
        )
        .child(ui::badge(status_label, status_color));

    if let Some(delta_ms) = snap.live_pb_delta_ms() {
        header_row = header_row.child(
            text(crate::speedrun::format_delta_signed(delta_ms))
                .font(ui::NUMBER)
                .color(speedrun_delta_color(delta_ms, t)),
        );
    }
    header_row = header_row.child(el().grow(1.0)).child(
        text(match snap.best {
            Some(best) => format!("PB {}", crate::speedrun::format_clock(best)),
            None => "No PB yet".to_string(),
        })
        .font(ui::NUMBER)
        .color(ui::text_secondary()),
    );

    let mut actions = row()
        .w_full()
        .items_center()
        .gap(8.0)
        .flex_wrap()
        .child(
            ui::button_with_icon(
                ui::Icon::Play,
                if snap.running { "Pause" } else if snap.started && !snap.finished { "Resume" } else { "Start" },
                if snap.running { ui::ButtonKind::Secondary } else { ui::ButtonKind::Primary },
            )
            .key("speedrun-btn-toggle")
            .on_press(|s: &mut State| s.speedrun_toggle_run()),
        );

    if snap.running {
        actions = actions.child(
            ui::button("Split", ui::ButtonKind::Secondary)
                .key("speedrun-btn-split")
                .help("Record a split at the current time")
                .on_press(|s: &mut State| s.speedrun_manual_split()),
        );
    }
    if snap.started && !snap.finished {
        actions = actions.child(
            ui::button_with_icon(ui::Icon::Check, "Finish", ui::ButtonKind::Secondary)
                .key("speedrun-btn-finish")
                .help("Stop the run and save Personal Best if faster")
                .on_press(|s: &mut State| s.speedrun_finish_run()),
        );
    }
    if snap.started || snap.total > Duration::ZERO {
        actions = actions.child(
            ui::button("Reset", ui::ButtonKind::Ghost)
                .key("speedrun-btn-reset")
                .help("Reset the current run (keeps Personal Best)")
                .on_press(|s: &mut State| s.speedrun_reset_run()),
        );
    }
    actions = actions
        .child(el().grow(1.0))
        .child(
            ui::toggle("Hotkeys", s.speedrun_hotkeys_open)
                .help("Configure timer start/stop, split, finish, reset, and visibility hotkeys")
                .on_press(|s: &mut State| {
                    s.speedrun_hotkeys_open = !s.speedrun_hotkeys_open;
                    if !s.speedrun_hotkeys_open && s.hotkey_recording.is_some() {
                        s.hotkey_recording = None;
                        crate::hotkeys::set_capturing(false);
                    }
                }),
        );
    if snap.best.is_some() {
        actions = if s.confirm_clear_pb {
            actions
                .child(
                    ui::button("Keep PB", ui::ButtonKind::Ghost)
                        .on_press(|s: &mut State| s.confirm_clear_pb = false),
                )
                .child(
                    ui::button("Clear PB", ui::ButtonKind::Danger)
                        .on_press(|s: &mut State| s.speedrun_clear_pb()),
                )
        } else {
            actions.child(
                ui::button("Clear PB", ui::ButtonKind::Ghost)
                    .help("Erase the saved Personal Best and PB splits")
                    .on_press(|s: &mut State| s.confirm_clear_pb = true),
            )
        };
    }

    let mut body = col()
        .w_full()
        .gap(12.0)
        .padding(18.0)
        .child(header_row)
        .child(actions);

    if s.speedrun_hotkeys_open {
        body = body
            .child(ui::rule())
            .child(crate::settings_page::speedrun_hotkey_editor(s));
    }

    if !rows.is_empty() {
        let mut list = col().w_full().gap(4.0);
        let skip = rows.len().saturating_sub(8);
        list = list.child(
            row()
                .w_full()
                .items_center()
                .gap(8.0)
                .px(8.0)
                .child(ui::eyebrow(&format!("Splits ({})", rows.len())))
                .child(el().grow(1.0))
                .child(ui::eyebrow("Segment"))
                .child(el().w(62.0).child(ui::eyebrow("Total"))),
        );
        for (idx, split) in rows.iter().enumerate().skip(skip) {
            let mut r = row()
                .key(format!("sr-split-{idx}"))
                .w_full()
                .items_center()
                .gap(8.0)
                .px(8.0)
                .py(5.0)
                .radius(6.0)
                .fill(if idx + 1 == rows.len() {
                    ui::accent().alpha(0.08)
                } else {
                    ui::line(0.025)
                })
                .child(
                    text(format!("#{}", idx + 1))
                        .font(ui::CAPTION)
                        .color(ui::text_muted())
                        .w(26.0),
                )
                .child(
                    text(split.zone.clone())
                        .font(ui::LABEL)
                        .color(ui::text_primary())
                        .grow(1.0)
                        .min_w(0.0)
                        .single_line()
                        .truncate_fade(),
                );
            if let Some(delta_ms) = split.delta_ms {
                r = r.child(
                    text(crate::speedrun::format_delta_signed(delta_ms))
                        .font(ui::CAPTION)
                        .color(speedrun_delta_color(delta_ms, t)),
                );
            }
            r = r
                .child(
                    text(crate::speedrun::format_clock(split.segment))
                        .font(ui::CAPTION)
                        .color(ui::text_muted()),
                )
                .child(
                    text(crate::speedrun::format_clock(split.total))
                        .font(ui::NUMBER)
                        .color(ui::text_secondary())
                        .w(62.0),
                );
            list = list.child(r);
        }
        body = body.child(ui::rule()).child(list);
    } else if !snap.best_splits.is_empty() {
        let mut list = col().w_full().gap(4.0);
        let mut pb_acc = Duration::ZERO;
        let skip = snap.best_splits.len().saturating_sub(6);
        list = list.child(
            row()
                .w_full()
                .items_center()
                .gap(8.0)
                .px(8.0)
                .child(ui::eyebrow(&format!(
                    "Saved PB splits ({})",
                    snap.best_splits.len()
                )))
                .child(el().grow(1.0))
                .child(ui::eyebrow("PB time")),
        );
        for (idx, (zone, seg)) in snap.best_splits.iter().enumerate() {
            pb_acc += *seg;
            if idx < skip {
                continue;
            }
            list = list.child(
                row()
                    .key(format!("sr-pb-split-{idx}"))
                    .w_full()
                    .items_center()
                    .gap(8.0)
                    .px(8.0)
                    .py(4.0)
                    .radius(6.0)
                    .fill(ui::line(0.02))
                    .child(
                        text(format!("#{}", idx + 1))
                            .font(ui::CAPTION)
                            .color(ui::text_muted())
                            .w(26.0),
                    )
                    .child(
                        text(zone.clone())
                            .font(ui::META)
                            .color(ui::text_secondary())
                            .grow(1.0)
                            .min_w(0.0)
                            .single_line()
                            .truncate_fade(),
                    )
                    .child(
                        text(crate::speedrun::format_clock(pb_acc))
                            .font(ui::CAPTION)
                            .color(ui::text_muted()),
                    ),
            );
        }
        body = body.child(ui::rule()).child(list);
    } else {
        body = body.child(
            text(format!(
                "Entering The Riverbank auto-starts the clock while the Timer overlay is on, and every Client.txt zone change records a split. In-game, use the dock's TIMER strip (click the tab at the top) — the game hides your keypresses from other apps, so clicks are the only input that reaches us mid-run. {} works outside the game.",
                s.settings.hotkeys.speedrun_start_stop
            ))
            .font(ui::META)
            .color(ui::text_muted())
            .wrap()
            .w_full(),
        );
    }

    ui::card()
        .w_full()
        .child(ui::pane_head("Speedrun", subtitle))
        .child(ui::rule())
        .child(body)
}

// ---------------------------------------------------------------------- macros

/// Chat macros: `Ctrl+Shift+N` fires entry N.
///
/// Deliberately no "Send" buttons: clicking one would focus this window, so the
/// keystrokes would land here instead of in the game. The hotkey path is the only
/// one that can target the game reliably.
pub fn macros_page(s: &State, _t: &tok::Theme) -> El {
    let head = ui::head_with(
        ui::page_head(
            "Chat macros",
            "Press Ctrl+Shift+N in-game to send chat commands on cue.",
        ),
        row()
            .items_center()
            .gap(8.0)
            .child(
                ui::button_with_icon(ui::Icon::Plus, "Add", ui::ButtonKind::Ghost)
                    .on_press(|s: &mut State| macro_add(s)),
            )
            .child(
                ui::button("Save macros", ui::ButtonKind::Primary)
                    .on_press(|s: &mut State| macro_save(s)),
            ),
    );

    let mut rows = col().w_full().gap(2.0);
    if s.macro_edits.is_empty() {
        rows = rows.child(ui::empty_state(
            "Macros",
            "No incantations bound",
            "Press Add, enter a chat command like /hideout, and save up to nine chords.",
        ));
    }
    for (i, edit) in s.macro_edits.iter().enumerate() {
        let chord = format!("Ctrl+Shift+{}", i + 1);
        rows = rows.child(
            row()
                .key(format!("macro-{i}"))
                .w_full()
                .min_h(46.0)
                .items_center()
                .gap(12.0)
                .px(16.0)
                .py(8.0)
                .child(ui::keycap(chord, true))
                .child(
                    ui::field(format!("macro-field-{i}"))
                        .grow(1.0)
                        .min_w(0.0)
                        .child(
                            text_input(edit, type_::MONO_CAPTION)
                                .color(ui::text_primary())
                                .single_line()
                                .w_full()
                                .min_w(0.0)
                                .on_edit(move |s: &mut State| &mut s.macro_edits[i]),
                        ),
                )
                .child(
                    ui::icon_button(ui::Icon::Close).on_press(move |s: &mut State| {
                        if i < s.macro_edits.len() {
                            s.macro_edits.remove(i);
                            s.macro_status = "Entry removed — press Save to keep it".into();
                        }
                    }),
                ),
        );
        if i + 1 < s.macro_edits.len() {
            rows = rows.child(ui::rule());
        }
    }

    let table = ui::pane()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(ui::pane_head(
            "Bindings",
            format!("{} of 9 configured", s.macro_edits.len()),
        ))
        .child(ui::rule())
        .child(
            col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .child(rows.scroll(ScrollSpec { stick_bottom: false }))
                .child(ui::rule())
                .child(
                    col()
                        .w_full()
                        .gap(5.0)
                        .px(16.0)
                        .py(14.0)
                        .child(ui::eyebrow("Scope"))
                        .child(
                            text(
                                "Sent as keystrokes to Path of Exile 2 while it has focus — the app never \
                                 reads game memory. Chords are fixed to Ctrl+Shift+1..9 and only fire while \
                                 Path of Exile 2 is focused. If PoE2 runs as Administrator, run Edgar \
                                 as Administrator too so Windows allows keystrokes.",
                            )
                            .font(ui::META)
                            .color(ui::text_muted())
                            .wrap(),
                        ),
                ),
        );

    col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(16.0)
        .child(head)
        .child(table)
        .child(ui::status_bar(
            if s.macro_status.is_empty() {
                "Macros live in config.json, saved here so you never edit it by hand."
            } else {
                &s.macro_status
            },
            !s.macro_status.is_empty(),
        ))
}

fn macro_add(s: &mut State) {
    if s.macro_edits.len() >= 9 {
        s.macro_status = "Nine macros at most: Ctrl+Shift+1..9".into();
        return;
    }
    s.macro_edits.push(TextEdit::new("/"));
    s.macro_status = "Entry added — press Save to keep it".into();
}

fn macro_save(s: &mut State) {
    let mut list: Vec<String> = Vec::new();
    for (index, edit) in s.macro_edits.iter().enumerate() {
        let text = edit.text.trim().to_string();
        if text.is_empty() || text == "/" {
            continue;
        }
        if !text.starts_with('/') {
            s.macro_status = format!("Entry {} must start with /", index + 1);
            return;
        }
        if text.chars().count() > 200 {
            s.macro_status = format!("Entry {} is longer than 200 characters", index + 1);
            return;
        }
        list.push(text);
    }
    if list.len() > 9 {
        s.macro_status = "Nine macros at most: Ctrl+Shift+1..9".into();
        return;
    }
    *s.macros_shared.lock().unwrap_or_else(|e| e.into_inner()) = list.clone();
    s.macros = list.clone();
    s.settings.macros = list.clone();
    match s.settings.save() {
        Ok(()) => {
            s.command(Cmd::ReloadSettings(Box::new(s.settings.clone())));
            s.macro_status = format!("Saved {} macro(s) — the hotkeys use them now", list.len());
        }
        Err(error) => s.macro_status = format!("Could not save: {error:#}"),
    }
    s.macro_edits = s.macros.iter().map(|m| TextEdit::new(m.as_str())).collect();
}

// -------------------------------------------------------------------- whiteboard

/// Freehand drawing over the game.
///
/// This is the one surface that is transparent *and* takes the pointer: you cannot
/// draw on something that passes clicks through. While it is open the game is not
/// clickable underneath, which is why it is a mode you toggle on, use, and toggle off.
pub fn whiteboard_view(s: &State, _cx: &mut Cx<State>) -> El {
    let root = col().w_full().h_full();
    if !s.visible {
        return root;
    }
    let t = crate::ui::theme();
    let shape = s.whiteboard.shape_colored();

    let mut swatches = row().gap(5.0).items_center();
    for (i, (name, color)) in crate::whiteboard::PALETTE.iter().enumerate() {
        let active = s.whiteboard.color_index == i;
        swatches = swatches.child(
            el()
                .key(format!("wb-color-{i}"))
                .label(*name)
                .size(20.0, 20.0)
                .radius(10.0)
                .fill(*color)
                .border(if active { 2.0 } else { 1.0 }, if active { t.text } else { t.card_border })
                .hit()
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut State| s.whiteboard.set_color(i)),
        );
    }

    let mut widths = row().gap(4.0).items_center();
    for (i, (label, _)) in crate::whiteboard::WIDTHS.iter().enumerate() {
        let active = s.whiteboard.width_index == i;
        widths = widths.child(
            el()
                .key(format!("wb-width-{i}"))
                .h(24.0)
                .px(8.0)
                .center()
                .radius(tok::radius::SM)
                .fill(if active { ui::accent().alpha(0.22) } else { t.card })
                .border(1.0, if active { ui::accent() } else { t.card_border })
                .hit()
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut State| s.whiteboard.set_width(i))
                .child(text(*label).font(type_::MONO_CAPTION).color(t.text)),
        );
    }

    let action_btn = |label: &'static str, enabled: bool| {
        el()
            .h(24.0)
            .px(8.0)
            .center()
            .radius(tok::radius::SM)
            .fill(t.bg.alpha(0.9))
            .border(1.0, t.card_border)
            .hit()
            .cursor(Cursor::Pointer)
            .child(
                text(label)
                    .font(type_::MONO_CAPTION)
                    .color(if enabled { t.text } else { t.text_secondary.alpha(0.5) }),
            )
    };

    let hk = live_hotkeys(s);
    root.focusable(true)
        .on_key(|s: &mut State, ev: &rune::KeyEvent, _tx: &mut Tx| {
            if ev.key == rune::Key::Escape {
                s.toggle_whiteboard();
                true
            } else if ev.is_command('z') {
                if ev.mods.shift {
                    s.whiteboard.redo();
                } else {
                    s.whiteboard.undo();
                }
                true
            } else if ev.is_command('y') {
                s.whiteboard.redo();
                true
            } else {
                false
            }
        })
        .child(
            el()
                .key("board")
                .w_full()
                .h_full()
                .child(canvas(shape).w_full().h_full())
                .on_drag(|s: &mut State, drag: &mut Drag, _tx: &mut Tx| match drag.phase {
                    Phase::Down => s.whiteboard.begin(drag.x, drag.y),
                    Phase::Move => s.whiteboard.extend(drag.x, drag.y),
                    Phase::Up => s.whiteboard.end(),
                }),
        )
        .child(
            row()
                .gap(8.0)
                .padding(8.0)
                .items_center()
                .radius(tok::radius::MD)
                .fill(t.bg.alpha(0.88))
                .border(1.0, t.card_border)
                .child(swatches)
                .child(el().w(1.0).h(18.0).fill(t.card_border))
                .child(widths)
                .child(el().w(1.0).h(18.0).fill(t.card_border))
                .child(action_btn("Undo", s.whiteboard.can_undo()).on_press(|s: &mut State| {
                    s.whiteboard.undo();
                }))
                .child(action_btn("Redo", s.whiteboard.can_redo()).on_press(|s: &mut State| {
                    s.whiteboard.redo();
                }))
                .child(action_btn("Clear", !s.whiteboard.is_empty()).on_press(|s: &mut State| {
                    s.whiteboard.clear();
                }))
                .child(action_btn("Close", true).on_press(|s: &mut State| {
                    s.toggle_whiteboard();
                }))
                .child(
                    text(format!("Ctrl+Z/Y · Esc / {} closes", hk.toggle_whiteboard))
                        .font(type_::MONO_CAPTION)
                        .color(t.text_secondary),
                )
                .pin(None, None, Some(12.0), Some(12.0)),
        )
}

// ------------------------------------------------------------------- item info

pub fn item_card(s: &State, t: &tok::Theme) -> El {
    let hud = &s.hud;
    let parsed = hud.last_item.lock().ok().and_then(|g| g.clone());
    let status = hud
        .last_item_status
        .lock()
        .ok()
        .map(|g| g.clone())
        .unwrap_or_default();

    let mut card = col()
        .key("item-hud")
        .w(460.0)
        .gap(5.0)
        .padding(12.0)
        .radius(tok::radius::LG)
        .fill(t.bg.alpha(0.70))
        .border(1.0, t.card_border)
        .shadow(6.0, 24.0, Color::BLACK.alpha(0.5))
        .scale(crate::app::layout_placement("item").scale)
        .opacity(crate::app::layout_placement("item").opacity)
        .pin(
            Some(crate::app::layout_point("item").0),
            Some(crate::app::layout_point("item").1),
            None,
            None,
        );

    if let Some(item) = parsed {
        let title_color = match item.rarity {
            crate::itemtext::Rarity::Unique | crate::itemtext::Rarity::Rare => ui::accent(),
            crate::itemtext::Rarity::Magic => ui::accent_soft(),
            _ => t.text,
        };
        card = card
            .child(
                text(item.title())
                    .font(type_::SECTION)
                    .color(title_color)
                    .w_full()
                    .wrap(),
            )
            .child(
                text(item.facts())
                    .font(type_::MONO_CAPTION)
                    .color(ui::accent_soft())
                    .w_full()
                    .wrap(),
            );
        if crate::features::ECONOMY && hud.online_enabled.load(Ordering::Relaxed) {
            if let Some(pm) = crate::economy::lookup_item(&item) {
                let mut val_row = row().w_full().gap(6.0).flex_wrap().items_center().child(
                    ui::badge(crate::economy::format_ex(pm.item.exalted_value), ui::accent()),
                );
                if pm.item.divine_value >= 0.05 {
                    val_row = val_row.child(ui::badge(
                        crate::economy::format_div(pm.item.divine_value),
                        ui::ok(),
                    ));
                }
                if pm.item.change_pct.abs() >= 0.1 {
                    val_row = val_row.child(ui::badge(
                        format!("{:+.1}%", pm.item.change_pct),
                        if pm.item.change_pct >= 0.0 {
                            ui::ok()
                        } else {
                            ui::warn()
                        },
                    ));
                }
                if pm.stack > 1 {
                    val_row = val_row.child(ui::badge(
                        format!(
                            "x{} = {}",
                            pm.stack,
                            crate::economy::format_ex(pm.total_exalted)
                        ),
                        ui::accent_soft(),
                    ));
                }
                card = card.child(val_row);
            }
            let trade_summary = hud.last_item_trade.lock().ok().and_then(|g| g.clone());
            let trade_note = hud
                .last_item_trade_note
                .lock()
                .ok()
                .map(|g| g.clone())
                .unwrap_or_default();
            if let Some(sum) = trade_summary {
                card = card.child(
                    text(format!(
                        "Trade ({}): {} results · min {} · med {}",
                        sum.league, sum.total, sum.min_label, sum.median_label
                    ))
                    .font(type_::MONO_CAPTION)
                    .color(ui::ok())
                    .w_full()
                    .wrap(),
                );
            } else if !trade_note.is_empty() {
                card = card.child(
                    text(trade_note)
                        .font(type_::MONO_CAPTION)
                        .color(t.text_secondary)
                        .w_full()
                        .wrap(),
                );
            }
        }
        if !item.requirements.is_empty() {
            card = card.child(
                text(item.requirements.join(" · "))
                    .font(type_::MONO_CAPTION)
                    .color(t.text_secondary)
                    .w_full()
                    .wrap(),
            );
        }
        if !item.implicits.is_empty() {
            card = card.child(ui::rule());
            for imp in item.implicits.iter().take(3) {
                card = card.child(
                    text(imp.clone())
                        .font(type_::LABEL)
                        .color(ui::accent_soft())
                        .w_full()
                        .wrap(),
                );
            }
        }
        let explicits = item.explicit_modifiers();
        if !explicits.is_empty() {
            card = card.child(ui::rule());
            for line in explicits.iter().take(10) {
                card = card.child(
                    text((*line).to_string())
                        .font(type_::LABEL)
                        .color(t.text)
                        .w_full()
                        .wrap(),
                );
            }
            if explicits.len() > 10 {
                card = card.child(
                    text(format!("+{} more modifier(s)", explicits.len() - 10))
                        .font(type_::MONO_CAPTION)
                        .color(t.text_secondary),
                );
            }
        }
        let comparison = hud.build_items.lock().ok().and_then(|items| {
            crate::build::matching_equipped(&items, &item)
                .map(|eq| crate::itemtext::compare_items(&item, eq))
        });
        if let Some(cmp) = comparison {
            card = card.child(ui::rule()).child(
                text(format!("Compare vs {}", cmp.equipped_title))
                    .font(type_::MONO_CAPTION)
                    .color(ui::accent())
                    .w_full()
                    .truncate_fade(),
            );
            let mut summary = row().w_full().gap(6.0).flex_wrap();
            if let Some(d) = cmp.ilvl_diff {
                summary = summary.child(ui::badge(
                    format!("iLvl {d:+}"),
                    if d >= 0 { ui::ok() } else { ui::warn() },
                ));
            }
            for delta in cmp.deltas.iter().take(4) {
                summary = summary.child(ui::badge(
                    format!("{:+.0} {}", delta.diff, delta.label),
                    if delta.diff > 0.0 { ui::ok() } else { ui::warn() },
                ));
            }
            card = card.child(summary).child(
                text(format!(
                    "+{} new · -{} lost mod(s)",
                    cmp.candidate_only.len(),
                    cmp.equipped_only.len()
                ))
                .font(type_::MONO_CAPTION)
                .color(t.text_secondary),
            );
        }
        let hk = live_hotkeys(s);
        let footer = if crate::features::ECONOMY {
            format!(
                "Stash term: {} · {} price · {} search · {} hide",
                item.stash_search_term(),
                hk.price_check,
                hk.stash_search,
                hk.hide_item
            )
        } else {
            format!(
                "Stash term: {} · {} search · {} hide",
                item.stash_search_term(),
                hk.stash_search,
                hk.hide_item
            )
        };
        card = card.child(ui::rule()).child(
            text(footer)
            .font(type_::MONO_CAPTION)
            .color(t.text_secondary)
            .w_full()
            .truncate_fade(),
        );
    } else if !status.is_empty() {
        card = card.child(text(status).font(type_::LABEL).color(t.text).w_full().wrap());
    } else {
        card = card
            .child(
                text(hud.item_title.get().to_string())
                    .font(type_::SECTION)
                    .color(t.text)
                    .single_line()
                    .truncate_fade()
                    .live_text(&hud.item_title),
            )
            .child(
                text(hud.item_facts.get().to_string())
                    .font(type_::MONO_CAPTION)
                    .color(crate::ui::accent())
                    .single_line()
                    .truncate_fade()
                    .live_text(&hud.item_facts),
            )
            .child(
                text(hud.item_body.get().to_string())
                    .font(type_::LABEL)
                    .color(t.text_secondary)
                    .single_line()
                    .truncate_fade()
                    .live_text(&hud.item_body),
            );
    }
    card
}

/// The last item read from the clipboard: title, facts, and mods.
///
/// Click-through, because it is there to be read while you keep playing.
pub fn item_view(s: &State, _cx: &mut Cx<State>) -> El {
    let root = col().w_full().h_full();
    if !s.visible {
        return root;
    }
    let t = crate::ui::theme();
    root.child(item_card(s, &t))
}

// ---------------------------------------------------------------- screen text

pub fn scan_overlay_card(s: &State, t: &tok::Theme) -> El {
    let hud = &s.hud;

    let mut card = col()
        .key("scan-hud")
        .w(520.0)
        .gap(2.0)
        .padding(12.0)
        .radius(tok::radius::LG)
        .fill(t.bg.alpha(0.70))
        .border(1.0, t.card_border)
        .shadow(6.0, 24.0, Color::BLACK.alpha(0.5))
        .scale(crate::app::layout_placement("scan").scale)
        .opacity(crate::app::layout_placement("scan").opacity)
        .pin(
            Some(crate::app::layout_point("scan").0),
            Some(crate::app::layout_point("scan").1),
            None,
            None,
        );

    // Recognised offers first: that is what the panel is asking you to choose between.
    // The card is 520 wide with 12 of padding: 496 of content. The width has to be stated
    // because a live text does not take it from truncate_fade and would run past the card.
    const LINE_WIDTH: f32 = 490.0;
    for slot in hud.scan_matched.iter() {
        card = card.child(
            text(slot.get().to_string())
                .font(type_::LABEL)
                .color(crate::ui::accent_soft())
                .w(LINE_WIDTH)
                .single_line()
                .truncate_fade()
                .live_text(slot),
        );
    }
    for slot in hud.scan_line.iter() {
        card = card.child(
            text(slot.get().to_string())
                .font(type_::MONO_CAPTION)
                .color(t.text_secondary)
                .w(LINE_WIDTH)
                .single_line()
                .truncate_fade()
                .live_text(slot),
        );
    }
    card.child(
        text(hud.scan_footer.get().to_string())
            .font(type_::MONO_CAPTION)
            .color(crate::ui::accent())
            .single_line()
            .truncate_fade()
            .live_text(&hud.scan_footer),
    )
}

/// Text read off the screen, shown beside the game.
///
/// Click-through: it is a reading aid for panels the game will not let you copy, so it
/// must never take the pointer.
pub fn scan_overlay_view(s: &State, _cx: &mut Cx<State>) -> El {
    let root = col().w_full().h_full();
    if !s.visible {
        return root;
    }
    let t = crate::ui::theme();
    root.child(scan_overlay_card(s, &t))
}

fn editable_card(card: El, key: &'static str, editing: bool) -> El {
    if !editing {
        return card;
    }
    card.border(1.5, ui::accent())
        .hit()
        .cursor(Cursor::Grab)
        .on_drag(move |s: &mut State, d: &mut Drag, tx: &mut Tx| match d.phase {
            Phase::Down => {
                s.layout_drag_start = Some((key, layout_placement(key)));
            }
            Phase::Move => {
                if let Some((k, start)) = s.layout_drag_start {
                    if k == key {
                        let next = crate::overlay_layout::dragged(
                            &start,
                            (d.dx, d.dy),
                            overlay_base(key),
                            overlay_area(),
                        );
                        layout_set(s, key, next);
                        tx.instant();
                    }
                }
            }
            Phase::Up => {
                s.layout_drag_start = None;
            }
        })
}

/// Composite per-display click-through overlay: holds all active HUD cards on one GPU surface.
pub fn hud_composite_view(s: &State, _cx: &mut Cx<State>) -> El {
    let mut root = col().w_full().h_full();
    let edit_mode = s.hud.layout_edit_mode.load(Ordering::Relaxed);
    if !edit_mode && (!s.hud.game_focused() || s.hud.alt_hidden()) {
        return root;
    }
    let t = crate::ui::theme();
    if edit_mode {
        root = root
            .fill(Color::BLACK.alpha(0.28))
            .focusable(true)
            .on_key(|s: &mut State, ev: &rune::KeyEvent, _tx: &mut Tx| {
                if ev.key == rune::Key::Escape {
                    s.set_layout_edit_mode(false);
                    true
                } else {
                    false
                }
            });
    }
    if edit_mode {
        root = root.child(editable_card(overlay_card(s, &t), "hud", true));
    } else {
        if s.hud.overlay_enabled() {
            root = root.child(overlay_card(s, &t));
        }
        // The story surface is its own switch: keeping the mission card and dropping the
        // story (or the other way around) are both legitimate choices, and before this it
        // was nested inside the HUD, so turning the HUD off silently killed the lore.
        if let Some(surface) = lore_overlay(s, &t) {
            root = root.child(surface);
        }
    }
    if edit_mode || s.hud.regex_overlay_enabled() {
        root = root.child(editable_card(regex_overlay_card(s, &t), "regex", edit_mode));
    }
    if edit_mode || s.hud.item_enabled() {
        root = root.child(editable_card(item_card(s, &t), "item", edit_mode));
    }
    if edit_mode || s.hud.scan_enabled() {
        root = root.child(editable_card(scan_overlay_card(s, &t), "scan", edit_mode));
    }
    if edit_mode || s.hud.speedrun_enabled() {
        root = root.child(editable_card(speedrun_card(s, &t), "timer", edit_mode));
    }
    if !edit_mode && s.hud.keyboard_enabled() {
        root = root.child(crate::keyboard::card(s, &t));
    }
    if edit_mode {
        let (area_w, _) = overlay_area();
        let bar_x = ((area_w - 520.0) / 2.0).max(24.0);
        let edit_bar = row()
            .key("layout-edit-toolbar")
            .w(520.0)
            .items_center()
            .gap(10.0)
            .px(14.0)
            .py(10.0)
            .radius(tok::radius::LG)
            .fill(t.bg.alpha(0.94))
            .border(1.5, ui::accent())
            .shadow(6.0, 24.0, Color::BLACK.alpha(0.55))
            .pin(Some(bar_x), Some(20.0), None, None)
            .child(
                text("Drag any card to reposition · Esc finishes")
                    .font(type_::LABEL)
                    .color(t.text)
                    .grow(1.0)
                    .min_w(0.0),
            )
            .child(
                ui::button("Reset all", ui::ButtonKind::Ghost)
                    .on_press(|s: &mut State| layout_reset_all(s)),
            )
            .child(
                ui::button("Done", ui::ButtonKind::Primary)
                    .on_press(|s: &mut State| s.set_layout_edit_mode(false)),
            );
        root = root.child(edit_bar);
    }
    root
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A story surface with a fresh beat, published the way the engine publishes one: the
    /// text is in place and `lore_version` has just advanced.
    fn lore_state_with_story() -> State {
        let mut s = state_with(Hud::default());
        s.mode = Mode::HudComposite;
        s.hud.game_focused.store(true, Ordering::Relaxed);
        s.hud.lore_title.set("ACT 1 · OGHAM COUNTY");
        s.hud.lore_zone.set("The Riverbank");
        s.hud.lore_place.set("A corpse-strewn shore below Ogham.");
        s.hud.lore_now.set("Count Geonor loosed the Beast.");
        s.hud.lore_thread.set("Reach Ogham Manor.");
        // Requests from a previous test would otherwise fire on the first step.
        s.lore_show_seen = s.hud.lore_show_request.load(Ordering::Relaxed);
        s.lore_dismiss_seen = s.hud.lore_dismiss_request.load(Ordering::Relaxed);
        s.hud.lore_version.fetch_add(1, Ordering::Release);
        s
    }

    /// The story surface sits in the game window's top-right corner, both for the full card
    /// and the folded reminder tab.
    #[test]
    fn the_story_surface_sits_at_the_window_top_right() {
        let s = state_with(Hud::default());
        s.hud.set_game_rect(Some((0.0, 0.0, 1280.0, 720.0)));
        let (x, y) = lore_anchor(&s);
        assert_eq!(x, 1280.0 - 420.0 - LORE_INSET);
        assert_eq!(y, LORE_INSET);

        // Compact mode keeps the same top-right inset.
        s.hud.compact.store(true, Ordering::Relaxed);
        let (cx, cy) = lore_anchor(&s);
        assert_eq!(cx, 1280.0 - 350.0 - LORE_INSET);
        assert_eq!(cy, LORE_INSET);
    }

    /// A narrow or short game window never pushes the story surface off-screen.
    #[test]
    fn the_story_surface_never_leaves_the_game_window() {
        let s = state_with(Hud::default());
        s.hud.set_game_rect(Some((0.0, 0.0, 400.0, 200.0)));
        let (x, y) = lore_anchor(&s);
        assert_eq!(x, 8.0);
        assert_eq!(y, 8.0);
    }

    /// When folded to the reminder tab, the tab stays pinned to the same top-right corner.
    #[test]
    fn the_folded_lore_lip_aligns_to_the_top_right_corner() {
        let mut s = lore_state_with_story();
        s.hud.set_game_rect(Some((0.0, 0.0, 1280.0, 720.0)));
        let t0 = Instant::now();
        step(&mut s, t0, false);
        step(&mut s, t0 + Duration::from_secs(LORE_SECONDS + 1), false);
        assert_eq!(lore_surface_kind(&s), Some(LoreSurface::Lip));
        let (x, y) = lore_anchor(&s);
        assert_eq!(x, 1280.0 - LORE_LIP_W - LORE_INSET);
        assert_eq!(y, LORE_INSET);
    }

    /// The dock, the hotkey, and the Story card all use the same request counters.
    #[test]
    fn a_manual_show_works_with_automatic_lore_off_and_dismiss_takes_it_down() {
        let mut s = crate::main_test_support::state();
        s.mode = Mode::Overlay; // a surface that can actually draw
        s.hud.lore_title.set("ACT 1 · OGHAM COUNTY");
        s.hud.lore_zone.set("The Riverbank");
        s.hud.lore_place.set("A shore.");
        s.hud.lore_now.set("The Beast is loose.");
        s.hud.lore_thread.set("Reach the manor.");
        s.hud.lore_enabled.store(false, Ordering::Relaxed);
        s.lore_version_seen = s.hud.lore_version.load(Ordering::Relaxed);

        s.hud.request_lore_show();
        assert!(poll_lore(&mut s), "the first show request must draw");
        assert!(s.lore_until.is_some());
        assert!(s.hud.lore_showing());
        assert_eq!(LORE_SECONDS, 10);
        assert!(
            lore_visible(&s),
            "a manual card must render even with automatic lore switched off"
        );

        // Polling again must not restart the beat.
        let epoch = s.lore_epoch;
        assert!(!poll_lore(&mut s));
        assert_eq!(s.lore_epoch, epoch);

        s.hud.request_lore_dismiss();
        assert!(poll_lore(&mut s), "dismissing must redraw");
        assert!(s.lore_until.is_none());
        assert!(!s.hud.lore_showing());
        assert!(!lore_visible(&s));
    }

    /// The failure this whole affordance exists for: the card timed out mid-fight, so it
    /// folds into a reminder instead of vanishing without a trace.
    #[test]
    fn an_expired_card_folds_into_a_reminder_under_the_hud() {
        let mut s = lore_state_with_story();
        let t0 = Instant::now();
        assert!(step(&mut s, t0, false), "a new zone draws the card");
        assert_eq!(lore_surface_kind(&s), Some(LoreSurface::Card));

        // Still playing: the same beat, no reminder yet.
        assert!(!step(&mut s, t0 + Duration::from_secs(5), false));
        assert_eq!(lore_surface_kind(&s), Some(LoreSurface::Card));
        assert!(s.lore_sliver_until.is_none());

        // Expired: the card becomes the folded reminder, and Dismiss stops being offered.
        assert!(step(&mut s, t0 + Duration::from_secs(LORE_SECONDS + 1), false));
        assert_eq!(lore_surface_kind(&s), Some(LoreSurface::Lip));
        assert!(!s.hud.lore_showing());
    }

    /// A pointer resting on the card holds it open: the clock never runs its last two
    /// seconds under someone who is reading.
    #[test]
    fn a_resting_pointer_holds_the_card_open() {
        let mut s = lore_state_with_story();
        let t0 = Instant::now();
        assert!(step(&mut s, t0, false));

        let mut now = t0;
        for second in 1..=12 {
            now = t0 + Duration::from_secs(second);
            step(&mut s, now, true);
            assert_eq!(
                lore_surface_kind(&s),
                Some(LoreSurface::Card),
                "still reading at {second}s"
            );
        }

        // Leaving it lets the two-second tail run out, then it folds.
        step(&mut s, now, false);
        assert!(step(&mut s, now + Duration::from_secs(3), false));
        assert_eq!(lore_surface_kind(&s), Some(LoreSurface::Lip));
    }

    /// A pause on the reminder unfolds the card; a pointer merely passing over it does not.
    #[test]
    fn pausing_on_the_reminder_unfolds_the_card() {
        let mut s = lore_state_with_story();
        let t0 = Instant::now();
        step(&mut s, t0, false);
        step(&mut s, t0 + Duration::from_secs(LORE_SECONDS + 1), false);
        assert_eq!(lore_surface_kind(&s), Some(LoreSurface::Lip));

        // Crossing it on the way to the minimap is not a request: the pointer is on the
        // tab, but it is still moving, so no pause has begun.
        assert!(!step_lore(
            &mut s,
            t0 + Duration::from_millis(11_100),
            true,
            false
        ));
        assert_eq!(lore_surface_kind(&s), Some(LoreSurface::Lip));

        // A pause longer than the dwell is.
        assert!(!step(&mut s, t0 + Duration::from_millis(11_200), true));
        assert!(step(&mut s, t0 + Duration::from_millis(11_500), true));
        assert_eq!(lore_surface_kind(&s), Some(LoreSurface::Card));
        assert!(s.lore_peeking, "the unfold is the reminder's hover state");

        // It follows the pointer: held while over the card...
        assert!(!step(&mut s, t0 + Duration::from_millis(12_000), true));
        assert_eq!(lore_surface_kind(&s), Some(LoreSurface::Card));

        // ...and folding back after the grace period, with the reminder returning.
        assert!(!step(&mut s, t0 + Duration::from_millis(12_100), false));
        assert_eq!(
            lore_surface_kind(&s),
            Some(LoreSurface::Card),
            "one lost sample must not snap it shut"
        );
        assert!(step(&mut s, t0 + Duration::from_millis(13_500), false));
        assert_eq!(lore_surface_kind(&s), Some(LoreSurface::Lip));
    }

    /// The reminder expires. It is a courtesy, not furniture, so nothing is left behind.
    #[test]
    fn the_reminder_expires_after_its_half_minute() {
        let mut s = lore_state_with_story();
        let t0 = Instant::now();
        step(&mut s, t0, false);
        let folded_at = t0 + Duration::from_secs(LORE_SECONDS + 1);
        step(&mut s, folded_at, false);
        assert_eq!(lore_surface_kind(&s), Some(LoreSurface::Lip));

        assert!(!step(
            &mut s,
            folded_at + Duration::from_secs(LORE_SLIVER_SECONDS - 1),
            false
        ));
        assert_eq!(lore_surface_kind(&s), Some(LoreSurface::Lip));

        assert!(step(
            &mut s,
            folded_at + Duration::from_secs(LORE_SLIVER_SECONDS + 1),
            false
        ));
        assert_eq!(lore_surface_kind(&s), None);
    }

    /// The dock button and `Shift+F2` bring the card back from the reminder.
    #[test]
    fn the_show_action_reopens_the_card_from_the_reminder() {
        let mut s = lore_state_with_story();
        let t0 = Instant::now();
        step(&mut s, t0, false);
        step(&mut s, t0 + Duration::from_secs(LORE_SECONDS + 1), false);
        assert_eq!(lore_surface_kind(&s), Some(LoreSurface::Lip));

        s.hud.request_lore_show();
        assert!(step(&mut s, t0 + Duration::from_secs(12), false));
        assert_eq!(lore_surface_kind(&s), Some(LoreSurface::Card));
        assert!(s.lore_sliver_until.is_none(), "the reminder is spent");
    }

    /// Taking the card down on purpose is not an unfinished read: no reminder follows.
    #[test]
    fn dismissing_the_card_on_purpose_leaves_no_reminder() {
        let mut s = lore_state_with_story();
        let t0 = Instant::now();
        step(&mut s, t0, false);
        s.hud.request_lore_dismiss();
        assert!(step(&mut s, t0 + Duration::from_secs(1), false));
        assert_eq!(lore_surface_kind(&s), None);
        assert!(s.lore_sliver_until.is_none());
    }

    /// A card shown while the companion is switched off is a one-off: no automatic reminder.
    #[test]
    fn a_card_shown_while_the_companion_is_off_folds_away_instead_of_lingering() {
        let mut s = lore_state_with_story();
        s.hud.lore_enabled.store(false, Ordering::Relaxed);
        s.lore_version_seen = s.hud.lore_version.load(Ordering::Relaxed);
        let t0 = Instant::now();
        s.hud.request_lore_show();
        assert!(step(&mut s, t0, false));
        assert_eq!(lore_surface_kind(&s), Some(LoreSurface::Card));

        assert!(step(&mut s, t0 + Duration::from_secs(LORE_SECONDS + 1), false));
        assert_eq!(lore_surface_kind(&s), None);
    }

    /// The next zone retires the previous reminder and plays its own beat.
    #[test]
    fn walking_into_the_next_zone_retires_the_reminder() {
        let mut s = lore_state_with_story();
        let t0 = Instant::now();
        s.hud.set_current_area("The Riverbank");
        step(&mut s, t0, false);
        step(&mut s, t0 + Duration::from_secs(LORE_SECONDS + 1), false);
        assert_eq!(lore_surface_kind(&s), Some(LoreSurface::Lip));

        s.hud.set_current_area("Clearfell Encampment");
        s.hud.lore_zone.set("Clearfell Encampment");
        s.hud.lore_title.set("ACT 1 · CLEARFELL");
        s.hud.lore_version.fetch_add(1, Ordering::Release);
        assert!(step(&mut s, t0 + Duration::from_secs(20), false));
        assert_eq!(lore_surface_kind(&s), Some(LoreSurface::Card));
        assert!(s.lore_sliver_until.is_none());
    }

    /// A zone this run has already visited publishes no card, so the previous reminder has
    /// to be retired by leaving: otherwise the tab keeps naming the place you walked out of.
    #[test]
    fn leaving_the_zone_retires_the_reminder_even_without_a_new_card() {
        let mut s = lore_state_with_story();
        let t0 = Instant::now();
        s.hud.set_current_area("The Riverbank");
        step(&mut s, t0, false);
        step(&mut s, t0 + Duration::from_secs(LORE_SECONDS + 1), false);
        assert_eq!(lore_surface_kind(&s), Some(LoreSurface::Lip));

        // Still the same zone: the reminder stands.
        assert!(!step(&mut s, t0 + Duration::from_secs(12), false));
        assert_eq!(lore_surface_kind(&s), Some(LoreSurface::Lip));

        // A revisit: no new card (the engine publishes a card once per zone per run), so
        // `lore_version` never moves — the reminder must go anyway.
        let version = s.hud.lore_version.load(Ordering::Acquire);
        s.hud.set_current_area("Clearfell Encampment");
        assert!(step(&mut s, t0 + Duration::from_secs(14), false));
        assert_eq!(s.hud.lore_version.load(Ordering::Acquire), version, "no card was published");
        assert_eq!(lore_surface_kind(&s), None, "the reminder belongs to the zone we left");
    }

    /// Swimming off the story takes the reminder with it.
    #[test]
    fn switching_the_companion_off_takes_the_reminder_with_it() {
        let mut s = lore_state_with_story();
        let t0 = Instant::now();
        step(&mut s, t0, false);
        step(&mut s, t0 + Duration::from_secs(LORE_SECONDS + 1), false);
        assert_eq!(lore_surface_kind(&s), Some(LoreSurface::Lip));

        s.hud.lore_enabled.store(false, Ordering::Relaxed);
        assert!(step(&mut s, t0 + Duration::from_secs(13), false));
        assert_eq!(lore_surface_kind(&s), None);
    }

    /// Endgame has no story to offer, so it must not leave a reminder either.
    #[test]
    fn endgame_never_leaves_a_reminder() {
        let mut s = lore_state_with_story();
        let t0 = Instant::now();
        step(&mut s, t0, false);
        s.hud.in_endgame.store(true, Ordering::Relaxed);
        assert!(step(&mut s, t0 + Duration::from_secs(1), false));
        assert_eq!(lore_surface_kind(&s), None);
        assert!(s.lore_sliver_until.is_none());
    }

    /// A read that outlasts the reminder keeps the page: the text wins over the clock.
    #[test]
    fn an_unfolded_card_outlives_the_reminder() {
        let mut s = lore_state_with_story();
        let t0 = Instant::now();
        step(&mut s, t0, false);
        step(&mut s, t0 + Duration::from_secs(LORE_SECONDS + 1), false);

        // Dwell on the folded tab until it unfolds.
        let hover_from = t0 + Duration::from_secs(11);
        step(&mut s, hover_from, true);
        assert!(step(&mut s, hover_from + LORE_PEEK_DWELL, true));
        assert_eq!(lore_surface_kind(&s), Some(LoreSurface::Card));

        // Well past the reminder's own half minute, still reading: it stays.
        let late = t0 + Duration::from_secs(LORE_SECONDS + LORE_SLIVER_SECONDS + 10);
        assert!(!step(&mut s, late, true));
        assert_eq!(lore_surface_kind(&s), Some(LoreSurface::Card));

        // Leaving spends the reminder for good: it folds, then goes.
        let left = late + Duration::from_secs(1);
        assert!(step(&mut s, left, false), "leaving folds the page");
        assert_eq!(lore_surface_kind(&s), Some(LoreSurface::Lip));
        assert!(step(&mut s, left + Duration::from_millis(200), false));
        assert_eq!(lore_surface_kind(&s), None, "an expired reminder goes");
    }

    /// One step of the story clock with the pointer resting. In a test, hovering a surface
    /// means the player is on it, not sweeping across it.
    fn step(s: &mut State, now: Instant, hovered: bool) -> bool {
        step_lore(s, now, hovered, hovered)
    }

    fn state_with(hud: Hud) -> State {        let (tx, rx) = std::sync::mpsc::sync_channel(crate::engine::CMD_BACKLOG);
        std::mem::forget(rx);
        State::new(
            Mode::Controls,
            hud,
            tx,
            Settings::default(),
            Arc::new(Mutex::new(Vec::new())),
            Arc::new(AtomicUsize::new(0)),
            Arc::new(AtomicUsize::new(0)),
        )
    }

    /// Two controls, two meanings: the Campaign page's Lore toggle is the automatic switch,
    /// while the dock button and `Shift+F2` only ever show the story. The old single toggle
    /// meant that pressing "show me that again" while a card was up switched the whole
    /// feature off — exactly the gesture a player makes after missing the card.
    #[test]
    fn the_campaign_toggle_is_the_switch_and_showing_never_flips_it() {
        let hud = Hud::default();
        // Start from a known state: `Hud` defaults the companion on.
        hud.lore_enabled.store(false, Ordering::Relaxed);
        let mut dock = state_with(hud.clone());
        let mut overlay = state_with(hud.clone());
        overlay.mode = Mode::HudComposite;
        overlay.hud.game_focused.store(true, Ordering::Relaxed);
        overlay.lore_version_seen = hud.lore_version.load(Ordering::Relaxed);
        overlay.lore_dismiss_seen = hud.lore_dismiss_request.load(Ordering::Relaxed);
        hud.lore_title.set("ACT 1 · OGHAM COUNTY");
        hud.lore_zone.set("The Riverbank");
        hud.lore_place.set("A shore.");
        hud.lore_now.set("The Beast is loose.");
        hud.lore_thread.set("Reach the manor.");

        // Show: the card comes up and the switch is untouched.
        dock.show_lore();
        assert!(
            !hud.lore_enabled(),
            "showing a card must never turn the companion on"
        );
        assert!(poll_lore(&mut overlay), "the overlay must answer the click");
        assert!(hud.lore_showing(), "the dock reads this flag");

        // The page's toggle is the switch: on replays the current card.
        dock.toggle_lore();
        assert!(hud.lore_enabled());
        assert!(poll_lore(&mut overlay));
        assert!(hud.lore_showing());

        // And off takes the card down, so a missed card cannot cost twice.
        dock.toggle_lore();
        assert!(!hud.lore_enabled());
        assert!(poll_lore(&mut overlay));
        assert!(!hud.lore_showing());

        // Showing again still works with the companion off: the request is explicit.
        dock.show_lore();
        assert!(!hud.lore_enabled());
        assert!(poll_lore(&mut overlay));
        assert!(hud.lore_showing());
    }

    #[test]
    fn dock_search_slots_keep_all_eight_numbers_sequential() {
        let presets: Vec<crate::regex::Preset> =
            serde_json::from_str(include_str!("../data/regex/regex-presets.json"))
                .expect("shipped presets JSON parses");
        let waystones = presets
            .iter()
            .find(|p| p.name == "Waystones — Mapping")
            .expect("Waystones — Mapping preset present");
        let slots = dock_search_slots(waystones);
        assert_eq!(
            slots,
            [
                (1, true),
                (2, true),
                (3, true),
                (4, true),
                (5, true),
                (6, true),
                (7, false),
                (8, false),
            ]
        );
    }

    #[test]
    fn dock_and_composite_sync_presets_and_toggle_regex_overlay() {
        let hud = Hud::default();
        let initial_presets: Vec<crate::regex::Preset> =
            serde_json::from_str(include_str!("../data/regex/regex-presets.json"))
                .expect("shipped presets JSON parses");
        let presets_shared = Arc::new(Mutex::new(initial_presets));
        let preset_index = Arc::new(AtomicUsize::new(0));
        let (tx_chan, rx) = std::sync::mpsc::sync_channel(crate::engine::CMD_BACKLOG);
        std::mem::forget(rx);

        let mut dock = State::new(
            Mode::Dock,
            hud.clone(),
            tx_chan.clone(),
            Settings::default(),
            Arc::new(Mutex::new(Vec::new())),
            preset_index.clone(),
            Arc::new(AtomicUsize::new(0)),
        );
        dock.preset_shared = presets_shared.clone();

        let mut composite = State::new(
            Mode::HudComposite,
            hud.clone(),
            tx_chan,
            Settings::default(),
            Arc::new(Mutex::new(Vec::new())),
            preset_index.clone(),
            Arc::new(AtomicUsize::new(0)),
        );
        composite.preset_shared = presets_shared.clone();
        composite.hud.game_focused.store(true, Ordering::Relaxed);

        let mut rune_tx = Tx::default();
        assert!(poll(&mut dock, 0.0, &mut rune_tx), "initial dock poll redraws");
        assert!(
            poll(&mut composite, 0.0, &mut rune_tx),
            "initial composite poll redraws"
        );
        assert!(!poll(&mut dock, 0.1, &mut rune_tx));
        assert!(!poll(&mut composite, 0.1, &mut rune_tx));

        // Toggling the cheatsheet on and off must wake HudComposite both times.
        dock.toggle_regex_overlay();
        assert!(hud.regex_overlay_enabled());
        assert!(
            poll(&mut composite, 0.2, &mut rune_tx),
            "enabling cheatsheet must redraw composite"
        );
        assert!(poll(&mut dock, 0.2, &mut rune_tx));

        dock.toggle_regex_overlay();
        assert!(!hud.regex_overlay_enabled());
        assert!(
            poll(&mut composite, 0.3, &mut rune_tx),
            "disabling cheatsheet must redraw composite"
        );
        assert!(poll(&mut dock, 0.3, &mut rune_tx));

        // Selecting a different preset must redraw Dock.
        preset_index.store(1, Ordering::Relaxed);
        assert!(poll(&mut dock, 0.4, &mut rune_tx));

        // Editing presets and bumping preset_version must update both Dock and HudComposite.
        {
            let mut guard = presets_shared.lock().unwrap();
            guard[1].set_slot(6, "\"mov\"".into());
        }
        hud.preset_version.fetch_add(1, Ordering::Release);
        assert!(poll(&mut dock, 0.5, &mut rune_tx));
        assert!(poll(&mut composite, 0.5, &mut rune_tx));
        assert!(dock.presets[1].slot_is_usable(6));
        assert!(composite.presets[1].slot_is_usable(6));
    }

    #[test]
    fn speedrun_layout_clears_campaign_hud_and_migrates_legacy_seed() {
        let offset = (28.0, 28.0);
        let fresh = resolve_layout(&LayoutMap::new(), offset);
        let hud = fresh.get("hud").expect("hud seeded");
        let timer = fresh.get("timer").expect("timer seeded");
        assert_eq!(hud.dx, 28.0);
        assert_eq!(hud.dy, 28.0);
        assert_eq!(timer.dx, 28.0);
        assert!(
            timer.dy >= hud.dy + 200.0 && timer.dy < hud.dy + HUD_BASE_HEIGHT,
            "timer dy ({}) must sit directly underneath the campaign HUD ({})",
            timer.dy,
            hud.dy
        );

        // Existing state.json seeded with any old default (132 or 204) migrates cleanly.
        for legacy_dy in LEGACY_TIMER_DYS {
            let mut legacy = LayoutMap::new();
            legacy.insert(
                "hud".into(),
                crate::overlay_layout::Placement {
                    anchor: crate::overlay_layout::Anchor::TopLeft,
                    dx: 28.0,
                    dy: 28.0,
                    scale: 1.0,
                    opacity: 1.0,
                },
            );
            legacy.insert(
                "timer".into(),
                crate::overlay_layout::Placement {
                    anchor: crate::overlay_layout::Anchor::TopLeft,
                    dx: 28.0,
                    dy: 28.0 + legacy_dy,
                    scale: 1.0,
                    opacity: 0.9,
                },
            );
            let migrated = resolve_layout(&legacy, offset);
            let migrated_timer = migrated.get("timer").expect("timer present");
            assert_eq!(migrated_timer.dy, 28.0 + DEFAULT_TIMER_DY);
            assert_eq!(migrated_timer.opacity, 0.9);
        }

        // User-customized timer placement is preserved untouched.
        let mut custom = LayoutMap::new();
        custom.insert(
            "hud".into(),
            crate::overlay_layout::Placement {
                anchor: crate::overlay_layout::Anchor::TopLeft,
                dx: 28.0,
                dy: 28.0,
                scale: 1.0,
                opacity: 1.0,
            },
        );
        custom.insert(
            "timer".into(),
            crate::overlay_layout::Placement {
                anchor: crate::overlay_layout::Anchor::TopRight,
                dx: 40.0,
                dy: 120.0,
                scale: 0.9,
                opacity: 1.0,
            },
        );
        let kept = resolve_layout(&custom, offset);
        assert_eq!(kept.get("timer"), custom.get("timer"));
    }

    #[test]
    fn hidden_pages_cannot_be_opened_and_have_no_shortcut_hint() {
        let s = crate::main_test_support::state();
        s.open_page(Page::Economy);
        if crate::features::ECONOMY {
            assert_eq!(s.page(), Page::Economy);
            assert_eq!(Page::Economy.shortcut_hint(), Some("^0"));
        } else {
            assert_eq!(s.page(), Page::Campaign);
            assert_eq!(Page::Economy.shortcut_hint(), None);
        }

        s.open_page(Page::Tree);
        if crate::features::TREE {
            assert_eq!(s.page(), Page::Tree);
            assert_eq!(Page::Tree.shortcut_hint(), Some("^3"));
        } else {
            assert_eq!(s.page(), Page::Campaign);
            assert_eq!(Page::Tree.shortcut_hint(), None);
        }

        s.open_page(Page::Liquids);
        if crate::features::LIQUIDS {
            assert_eq!(s.page(), Page::Liquids);
        } else {
            assert_eq!(s.page(), Page::Campaign);
            assert_eq!(Page::Liquids.shortcut_hint(), None);
        }
    }
}
