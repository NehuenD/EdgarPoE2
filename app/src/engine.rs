//! The engine: one thread that owns campaign progress and is the only writer of
//! the overlay's displayed state.
//!
//! Views never mutate the domain model — they read `LiveText` values and send
//! [`Cmd`]s. That keeps every read lock-free on the frame path and gives a single
//! place where "what should the HUD say" is decided.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::time::Duration;

use rune::LiveText;

use crate::clientlog::{LogEvent, LogWatcher, detect};
use crate::config::Settings;
use crate::paths;
use crate::route::{Route, canonical_zone_id};

const TICK: Duration = Duration::from_millis(250);

/// How often a missing `Client.txt` is looked for again while the engine runs.
const WATCHER_RETRY: Duration = Duration::from_secs(1);

/// Everything the UI reads. Written only by the engine thread.
///
/// Text goes through `LiveText` so the HUD updates without re-running a view.
/// Visibility goes through an atomic that the overlay window samples in `poll`,
/// because show/hide changes the element tree.
#[derive(Clone)]
pub struct Hud {
    pub scene: LiveText,
    /// "ACT 1" — the number only. The act's name is a second place name and the HUD
    /// already has one place on the line.
    pub act: LiveText,
    /// The one place that matters for this step ("The Riverbank"). Never combined with
    /// a second location: mid-fight, one spatial reference is orientation, two is noise.
    pub zone: LiveText,
    /// The verb: what to do right now. Drawn in caps, brighter and larger than anything
    /// else on the card.
    pub action: LiveText,
    /// The step's prize, framed as a reward ("Skill Gem"). Empty when the data has none.
    pub reward: LiveText,
    /// Dim preview of what comes after the current step. Empty at the end of the route.
    pub next_step: LiveText,
    /// The lore companion: a heading and three short lines for the zone just entered.
    /// Empty until the first campaign zone (and in endgame), which is what keeps the
    /// timed card from showing with nothing to say.
    pub lore_title: LiveText,
    pub lore_zone: LiveText,
    pub lore_place: LiveText,
    pub lore_now: LiveText,
    pub lore_thread: LiveText,
    /// Layout tip, shown on the Campaign page rather than in the HUD.
    pub hint: LiveText,
    /// "LV 4 · XP+" — recommended level and farming flag, both quiet.
    pub badges: LiveText,
    pub status: LiveText,
    pub enabled: Arc<AtomicBool>,
    /// Regex cheatsheet overlay, toggled independently of the campaign HUD.
    pub regex_enabled: Arc<AtomicBool>,
    /// Notes editor and speedrun timer windows.
    pub notes_enabled: Arc<AtomicBool>,
    pub speedrun_enabled: Arc<AtomicBool>,
    pub whiteboard_enabled: Arc<AtomicBool>,
    pub wheel_enabled: Arc<AtomicBool>,
    pub keyboard_enabled: Arc<AtomicBool>,
    /// Completed step ids and the current index, published so the campaign page can
    /// show tick boxes and correct a mis-tracked log.
    pub done: Arc<Mutex<std::collections::HashSet<String>>>,
    pub current: Arc<AtomicUsize>,
    /// Progress *inside the current mission*: a 1-based position and the number of steps
    /// in this zone. The global "step 86 of 374" counter is deliberately not published.
    pub quest_pos: Arc<AtomicUsize>,
    pub quest_len: Arc<AtomicUsize>,
    /// Incremented whenever `publish` updates campaign HUD/route state so UI polls redraw.
    pub campaign_version: Arc<AtomicU64>,
    /// Incremented whenever the preset list is edited so Dock and HudComposite reload it.
    pub preset_version: Arc<AtomicU64>,
    /// Incremented only when a *new* lore card is published, so re-publishing a step
    /// change does not restart the timed card.
    pub lore_version: Arc<AtomicU64>,
    /// The lore companion is its own switch: the campaign HUD can stay, the story can go.
    pub lore_enabled: Arc<AtomicBool>,
    /// Manual requests from the dock, a hotkey, or the Campaign page. They are counters
    /// rather than booleans so a repeated press always replays or dismisses.
    pub lore_show_request: Arc<AtomicU64>,
    pub lore_dismiss_request: Arc<AtomicU64>,
    /// Published by the overlay: whether the card is actually on screen. The dock and the
    /// hotkey read it to decide between "show again" and "dismiss".
    pub lore_showing: Arc<AtomicBool>,
    /// Last item read from the clipboard.
    /// Screen-read lines, published for the overlay.
    pub scan_enabled: Arc<AtomicBool>,
    pub scan_line: [LiveText; 6],
    /// Recognised desecrated modifiers: "Name — text (range)".
    pub scan_matched: [LiveText; 3],
    pub scan_footer: LiveText,
    pub item_enabled: Arc<AtomicBool>,
    pub item_title: LiveText,
    pub item_facts: LiveText,
    pub item_body: LiveText,
    /// Full structured item captured on `F12`, plus status/version for multi-line overlay rendering.
    pub last_item: Arc<Mutex<Option<crate::itemtext::Item>>>,
    pub last_item_status: Arc<Mutex<String>>,
    pub item_version: Arc<AtomicU64>,
    /// Equipped items from the currently loaded PoB build, for offline item comparison.
    pub build_items: Arc<Mutex<Vec<crate::itemtext::Item>>>,
    /// Temporary hide while Alt is held.
    pub alt_hidden: Arc<AtomicBool>,
    /// Campaign HUD compact mode.
    pub compact: Arc<AtomicBool>,
    /// Class/Ascendancy picker & top-center overlay dock visibility.
    pub class_picker_enabled: Arc<AtomicBool>,
    pub dock_enabled: Arc<AtomicBool>,
    pub dock_expanded: Arc<AtomicBool>,
    /// Live hotkey bindings so overlay hints stay accurate without restarting.
    pub hotkeys_live: Arc<Mutex<crate::config::Hotkeys>>,
    /// When true, `HudComposite` becomes interactive and lets you drag cards cleanly.
    pub layout_edit_mode: Arc<AtomicBool>,
    /// Incremented whenever any overlay placement changes (e.g. from dragging).
    pub layout_version: Arc<AtomicU64>,
    /// True while Path of Exile 2 is the foreground window.
    pub game_focused: Arc<AtomicBool>,
    /// The game's client rectangle in overlay-local points, while the window is up.
    /// The story card anchors to its top-right corner so windowed play keeps the card
    /// over the game rather than over the desktop.
    pub game_rect: Arc<Mutex<Option<(f32, f32, f32, f32)>>>,
    /// Bumped only when that rectangle moves or changes size, so a visible card follows it.
    pub game_rect_version: Arc<AtomicU64>,
    /// True while the current area is an Endgame map or hideout (pauses Campaign quests).
    pub in_endgame: Arc<AtomicBool>,
    /// Whether online economy/price lookups are active.
    pub online_enabled: Arc<AtomicBool>,
    /// Latest live Trade2 price-check summary and status note for the overlay card.
    pub last_item_trade: Arc<Mutex<Option<crate::economy::TradeListingSummary>>>,
    pub last_item_trade_note: Arc<Mutex<String>>,
    /// The actual human-readable zone name reported by `Client.txt` (empty in lobby/before game).
    pub current_area: Arc<Mutex<String>>,
}

impl Default for Hud {
    fn default() -> Self {
        Self {
            scene: LiveText::new("hud"),
            act: LiveText::new("ACT 1"),
            zone: LiveText::new("Waiting for the game"),
            action: LiveText::new("Start Path of Exile 2"),
            reward: LiveText::new(""),
            next_step: LiveText::new(""),
            lore_title: LiveText::new(""),
            lore_zone: LiveText::new(""),
            lore_place: LiveText::new(""),
            lore_now: LiveText::new(""),
            lore_thread: LiveText::new(""),
            hint: LiveText::new(""),
            badges: LiveText::new(""),
            status: LiveText::new("starting"),
            enabled: Arc::new(AtomicBool::new(true)),
            done: Arc::new(Mutex::new(std::collections::HashSet::new())),
            current: Arc::new(AtomicUsize::new(0)),
            quest_pos: Arc::new(AtomicUsize::new(0)),
            quest_len: Arc::new(AtomicUsize::new(0)),
            campaign_version: Arc::new(AtomicU64::new(0)),
            preset_version: Arc::new(AtomicU64::new(0)),
            lore_version: Arc::new(AtomicU64::new(0)),
            lore_enabled: Arc::new(AtomicBool::new(true)),
            lore_show_request: Arc::new(AtomicU64::new(0)),
            lore_dismiss_request: Arc::new(AtomicU64::new(0)),
            lore_showing: Arc::new(AtomicBool::new(false)),
            regex_enabled: Arc::new(AtomicBool::new(false)),
            notes_enabled: Arc::new(AtomicBool::new(false)),
            speedrun_enabled: Arc::new(AtomicBool::new(false)),
            whiteboard_enabled: Arc::new(AtomicBool::new(false)),
            wheel_enabled: Arc::new(AtomicBool::new(false)),
            keyboard_enabled: Arc::new(AtomicBool::new(false)),
            scan_enabled: Arc::new(AtomicBool::new(false)),
            scan_line: std::array::from_fn(|_| LiveText::new("")),
            scan_matched: std::array::from_fn(|_| LiveText::new("")),
            scan_footer: LiveText::new(""),
            item_enabled: Arc::new(AtomicBool::new(false)),
            item_title: LiveText::new(""),
            item_facts: LiveText::new(""),
            item_body: LiveText::new(""),
            last_item: Arc::new(Mutex::new(None)),
            last_item_status: Arc::new(Mutex::new(String::new())),
            item_version: Arc::new(AtomicU64::new(0)),
            build_items: Arc::new(Mutex::new(Vec::new())),
            alt_hidden: Arc::new(AtomicBool::new(false)),
            compact: Arc::new(AtomicBool::new(false)),
            class_picker_enabled: Arc::new(AtomicBool::new(false)),
            dock_enabled: Arc::new(AtomicBool::new(true)),
            dock_expanded: Arc::new(AtomicBool::new(false)),
            hotkeys_live: Arc::new(Mutex::new(crate::config::Hotkeys::default())),
            layout_edit_mode: Arc::new(AtomicBool::new(false)),
            layout_version: Arc::new(AtomicU64::new(0)),
            game_focused: Arc::new(AtomicBool::new(false)),
            game_rect: Arc::new(Mutex::new(None)),
            game_rect_version: Arc::new(AtomicU64::new(0)),
            in_endgame: Arc::new(AtomicBool::new(false)),
            online_enabled: Arc::new(AtomicBool::new(true)),
            last_item_trade: Arc::new(Mutex::new(None)),
            last_item_trade_note: Arc::new(Mutex::new(String::new())),
            current_area: Arc::new(Mutex::new(String::new())),
        }
    }
}

impl Hud {
    pub fn overlay_enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    pub fn regex_overlay_enabled(&self) -> bool {
        self.regex_enabled.load(Ordering::Relaxed)
    }

    pub fn lore_enabled(&self) -> bool {
        self.lore_enabled.load(Ordering::Relaxed)
    }

    /// Ask the overlay to replay the current zone's card.
    pub fn request_lore_show(&self) {
        self.lore_show_request.fetch_add(1, Ordering::Release);
    }

    /// Ask the overlay to take the card down now.
    pub fn request_lore_dismiss(&self) {
        self.lore_dismiss_request.fetch_add(1, Ordering::Release);
    }

    /// Whether the card is on screen, as published by the overlay itself.
    pub fn lore_showing(&self) -> bool {
        self.lore_showing.load(Ordering::Relaxed)
    }

    /// Publish the card's visibility for the dock button and the hotkey.
    pub fn set_lore_showing(&self, showing: bool) {
        self.lore_showing.store(showing, Ordering::Relaxed);
    }

    pub fn notes_enabled(&self) -> bool {
        self.notes_enabled.load(Ordering::Relaxed)
    }

    pub fn speedrun_enabled(&self) -> bool {
        self.speedrun_enabled.load(Ordering::Relaxed)
    }

    pub fn whiteboard_enabled(&self) -> bool {
        self.whiteboard_enabled.load(Ordering::Relaxed)
    }

    pub fn wheel_enabled(&self) -> bool {
        self.wheel_enabled.load(Ordering::Relaxed)
    }

    pub fn keyboard_enabled(&self) -> bool {
        self.keyboard_enabled.load(Ordering::Relaxed)
    }

    pub fn scan_enabled(&self) -> bool {
        self.scan_enabled.load(Ordering::Relaxed)
    }

    pub fn item_enabled(&self) -> bool {
        self.item_enabled.load(Ordering::Relaxed)
    }

    pub fn alt_hidden(&self) -> bool {
        self.alt_hidden.load(Ordering::Relaxed)
    }

    pub fn compact(&self) -> bool {
        self.compact.load(Ordering::Relaxed)
    }

    pub fn class_picker_enabled(&self) -> bool {
        self.class_picker_enabled.load(Ordering::Relaxed)
    }

    pub fn dock_enabled(&self) -> bool {
        self.dock_enabled.load(Ordering::Relaxed)
    }

    pub fn game_focused(&self) -> bool {
        self.game_focused.load(Ordering::Relaxed)
    }

    pub fn in_endgame(&self) -> bool {
        self.in_endgame.load(Ordering::Relaxed)
    }

    /// The game's client rectangle in overlay points, when it is up.
    pub fn game_rect(&self) -> Option<(f32, f32, f32, f32)> {
        *self.game_rect.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Publish the game rectangle; a no-op (and no version bump) when it has not moved,
    /// so the overlay does not redraw twice a second for nothing.
    pub fn set_game_rect(&self, rect: Option<(f32, f32, f32, f32)>) {
        let changed = {
            let mut guard = self.game_rect.lock().unwrap_or_else(|e| e.into_inner());
            if *guard != rect {
                *guard = rect;
                true
            } else {
                false
            }
        };
        if changed {
            self.game_rect_version.fetch_add(1, Ordering::Release);
        }
    }

    /// The real zone name last reported by `Client.txt`, or empty if in lobby / unknown.
    pub fn current_area_name(&self) -> String {
        self.current_area
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn set_current_area(&self, name: impl Into<String>) {
        let mut guard = self.current_area.lock().unwrap_or_else(|e| e.into_inner());
        *guard = name.into();
    }
}

/// Engine commands. Some are not wired to UI yet (log path, redetect, shutdown),
/// which the builder and settings pages will use.
#[allow(dead_code)]
#[derive(Debug, Clone)]
pub enum Cmd {
    NextStep,
    PrevStep,
    ToggleOverlay,
    ToggleRegexOverlay,
    ToggleNotes,
    ToggleSpeedrun,
    /// Copy the hovered item, parse the clipboard, and publish it.
    CaptureItem,
    /// Copy the hovered item and run live economy / PoE2 Trade price lookup.
    PriceCheck,
    HideItem,
    /// Read the configured screen region and publish the text.
    ScanScreen,
    SetOverlay(bool),
    /// Point the watcher at a specific `Client.txt`.
    SetClientLog(PathBuf),
    /// Replace the settings this engine reads. Without it, edits saved from the Settings
    /// or Scanner page only took effect after a restart, because the engine owns a copy.
    ReloadSettings(Box<Settings>),
    /// Re-run auto-detection.
    Redetect,
    /// Clear the run and restart at the current zone.
    ResetCampaign,
    /// Tick or untick one route step, so a mis-tracked log can be corrected.
    ToggleStepDone(usize),
    /// Move the tracker to one route step without touching completion.
    JumpToStep(usize),
    Shutdown,
}

/// How many commands may wait for the engine before it is considered saturated.
///
/// The engine is one thread and some commands are expensive; a growing backlog is a
/// symptom, not a queue to indulge. Past this depth the UI is asking for more than the
/// engine can do, so the newest command is dropped and logged instead of pushing every
/// later command further into the future.
pub const CMD_BACKLOG: usize = 64;

/// Post a command without ever blocking the caller.
///
/// The senders are the UI thread, the tray and the hotkey adapter; none of them may
/// stall because the engine is busy.
pub fn send_cmd(tx: &SyncSender<Cmd>, cmd: Cmd) -> bool {
    // Shutdown must not be dropped, and by then the process is leaving: blocking is
    // the correct behaviour.
    if matches!(cmd, Cmd::Shutdown) {
        return tx.send(cmd).is_ok();
    }
    match tx.try_send(cmd) {
        Ok(()) => true,
        Err(TrySendError::Full(cmd)) => {
            crate::log::line(format!("engine: backlog full; dropped {cmd:?}"));
            false
        }
        Err(TrySendError::Disconnected(_)) => false,
    }
}

/// Persisted progress, so closing the app doesn't lose your place.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct Progress {
    current: usize,
    zone_id: Option<String>,
    done: Vec<String>,
}

fn progress_path() -> PathBuf {
    paths::app_dir().join("progress.json")
}

fn load_progress() -> Progress {
    std::fs::read_to_string(progress_path())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn save_progress(p: &Progress) {
    if let Ok(text) = serde_json::to_string_pretty(p) {
        let _ = crate::config::write_atomic(&progress_path(), &text);
    }
}

/// Step ids that changed when the shipped route was corrected.
///
/// A saved run keeps its ticks: the id is the identity, so a rename must carry the done
/// mark across rather than present the errand as unfinished on the next start.
const RENAMED_STEPS: &[(&str, &str)] = &[
    // The Red Vale entrance was filed under The Grim Tangle. The two areas are not
    // connected (the vale is reached from The Grelwood), so the row moved and was renamed.
    ("poe2_a1_grimtangle_3", "poe2_a1_grelwood_redvale_1"),
];

fn migrate_step_id(id: String) -> String {
    RENAMED_STEPS
        .iter()
        .find(|(old, _)| id.eq_ignore_ascii_case(old))
        .map(|(_, new)| (*new).to_string())
        .unwrap_or(id)
}

struct Inner {
    route: Route,
    watcher: Option<LogWatcher>,
    zone_id: Option<String>,
    area_level: Option<u32>,
    scene_name: Option<String>,
    /// True while the client is on the Login / Character Selection screen before loading an area.
    in_lobby: bool,
    in_endgame: bool,
    endgame_hud_override: bool,
    current: usize,
    done: HashSet<String>,
    enabled: bool,
    /// Zone cards already shown this run. The companion introduces a place once; walking
    /// back through it later stays quiet.
    lore_seen: HashSet<String>,
    /// A card waiting for the next `publish`. Drained exactly once so the timed view only
    /// restarts on a genuinely new place.
    lore_release: Option<crate::lore::Card>,
}

/// Whether `Client.txt` area ids should be kept when rebuilding the campaign history.
///
/// Zone aliases and the Act 2 trial hub are campaign areas even though the route table
/// names them differently; everything else the route does not know is endgame noise.
fn is_campaign_area_for_scan(route: &Route, zone_id: &str) -> bool {
    route.knows_zone(canonical_zone_id(zone_id)) || zone_id.eq_ignore_ascii_case("g2_13")
}

fn is_endgame_zone(route: &Route, zone_id: &str, level: Option<u32>) -> bool {
    let canonical = canonical_zone_id(zone_id);
    if route.knows_zone(canonical) || zone_id.eq_ignore_ascii_case("g2_13") {
        return false;
    }
    // Sanctum foyer lvl < 60 (campaign Act 2 Trial of the Sekhemas runs) stays out of endgame.
    if zone_id.to_ascii_lowercase().starts_with("sanctum_") && level.is_some_and(|l| l < 60) {
        return false;
    }
    let lower = zone_id.to_ascii_lowercase();
    let known_prefix = [
        "map",
        "hideout",
        "endgame",
        "pinnacle",
        "citadel",
        "delirium",
        "breach",
        "expedition",
    ]
    .iter()
    .any(|p| lower.starts_with(p));
    known_prefix || level.is_some_and(|l| l >= 65)
}

impl Inner {
    fn persist(&self) {
        let mut done: Vec<String> = self.done.iter().cloned().collect();
        done.sort();
        save_progress(&Progress { current: self.current, zone_id: self.zone_id.clone(), done });
    }

    fn step(&self) -> Option<&crate::route::FlatStep> {
        self.route.steps.get(self.current)
    }

    fn complete_step_by_id(&mut self, step_id: &str) -> bool {
        self.done.insert(step_id.to_string())
    }

    /// Queue the lore card for the zone just entered, the first time this run sees it.
    ///
    /// The act comes from the nearest step in that zone whether it is ticked or not: zone ids
    /// repeat across acts, and filtering by open-ness first sends a zone whose current visit
    /// is finished to a later act's occurrence. Open-ness only chooses the name to draw.
    fn remember_lore(&mut self, route_zone: &str) {
        let index = self
            .route
            .nearest_step_in_zone(route_zone, self.current)
            .or_else(|| self.route.last_step_in_zone(route_zone))
            .unwrap_or(self.current);
        let Some(flat) = self.route.steps.get(index) else {
            return;
        };
        let act = flat.act_number;
        let name = self
            .route
            .open_in_zone_near(route_zone, &self.done, self.current)
            .and_then(|open| self.route.steps.get(open))
            .unwrap_or(flat)
            .step
            .zone
            .clone();
        if !self
            .lore_seen
            .insert(format!("{act}|{}", name.to_ascii_lowercase()))
        {
            return;
        }
        if let Some(card) = crate::lore::Lore::shared().card(&name, act) {
            self.lore_release = Some(card);
        }
    }

    fn advance_off_done_step(&mut self, preferred_zone: Option<&str>) {
        if self.step().is_some_and(|s| self.done.contains(&s.step.id)) {
            // Forward only: a step behind the cursor is finished business, not the next
            // thing to do. This is the same rule zone following uses.
            if let Some(next) = preferred_zone
                .and_then(|z| self.route.first_open_in_zone_from(z, &self.done, self.current))
                .or_else(|| self.route.next_open(self.current, &self.done))
            {
                self.current = next;
            }
        }
    }

    /// Standing in a zone settles every earlier step that leads into it.
    ///
    /// A "go to X" step's objective is "be in X", and being in X meets it — even when the
    /// log missed the zone change in between, or the cursor had drifted away from the
    /// step. Only steps before `horizon` qualify: a later visit to the same zone is a
    /// different errand, and settling it early would skip real work.
    fn complete_steps_leading_to(&mut self, route_zone: &str, horizon: usize) {
        let limit = horizon.min(self.route.len());
        let ids: Vec<String> = self.route.steps[..limit]
            .iter()
            .filter(|flat| {
                !self.done.contains(&flat.step.id)
                    && flat.step.next_zone_id.as_deref().is_some_and(|next| {
                        canonical_zone_id(next).eq_ignore_ascii_case(route_zone)
                    })
            })
            .map(|flat| flat.step.id.clone())
            .collect();
        for id in ids {
            self.done.insert(id);
        }
    }

    /// True when the visit the cursor sits in has a step that leads into `route_zone`.
    fn visit_leads_to(&self, route_zone: &str) -> bool {
        let (start, end) = self.route.mission_bounds(self.current);
        (start..end).any(|i| {
            self.route.steps[i]
                .step
                .next_zone_id
                .as_deref()
                .is_some_and(|next| canonical_zone_id(next).eq_ignore_ascii_case(route_zone))
        })
    }

    /// True when the next run of steps after the cursor's visit is in `route_zone`.
    ///
    /// Act transitions land in a town with no portal step in the previous act ("Proceed to
    /// Act 5" is itself a town step); this is the plan's own next stop, not a detour.
    fn next_visit_is_zone(&self, route_zone: &str) -> bool {
        let (_, end) = self.route.mission_bounds(self.current);
        if end >= self.route.len() {
            return false;
        }
        let (start, _) = self.route.mission_bounds(end);
        self.route.steps[start]
            .step
            .zone_id
            .as_deref()
            .is_some_and(|zone| zone.eq_ignore_ascii_case(route_zone))
    }

    /// The step to move to after entering `route_zone`, if following is the right call.
    ///
    /// Forward only: the first open step of the zone at or after the cursor, never one
    /// behind it. A town is held stricter — entering a town is usually a vendor detour, so
    /// the cursor only follows when the visit it is in already leads there (a portal or
    /// waypoint step) or the town is the plan's very next stop (an act transition).
    /// Without that, a shopping trip would race the itinerary ahead and the HUD would
    /// stop matching the zone the player is standing in.
    fn zone_entry_target(&self, route_zone: &str) -> Option<usize> {
        // Already tracking a step in this zone: the visit has not changed, so stay on it.
        if self
            .step()
            .and_then(|s| s.step.zone_id.as_deref())
            .is_some_and(|zone| zone.eq_ignore_ascii_case(route_zone))
        {
            return None;
        }
        let is_town = route_zone.to_ascii_lowercase().ends_with("_town");
        if is_town && !self.visit_leads_to(route_zone) && !self.next_visit_is_zone(route_zone) {
            return None;
        }
        self.route
            .first_open_in_zone_from(route_zone, &self.done, self.current)
    }

    fn complete_transition_steps(
        &mut self,
        prev_zone: Option<&str>,
        raw_entered: &str,
        route_zone: &str,
    ) {
        // Direct entry into `G2_3` (without `a` suffix) means Halani Gates are already open.
        if raw_entered.eq_ignore_ascii_case("g2_3") {
            self.complete_step_by_id("poe2_a2_gates1_1");
            self.complete_step_by_id("poe2_a2_gates1_2");
        }
        // Modern PoE 2 merges Dreadnought into `G2_12`, skipping `g2_12_1 -> g2_12_2`.
        if raw_entered.eq_ignore_ascii_case("g2_12") {
            self.complete_step_by_id("poe2_a2_dreadnought_1");
        }

        let Some(prev_canon) = prev_zone.map(canonical_zone_id) else {
            return;
        };
        if prev_canon.eq_ignore_ascii_case(route_zone) {
            return;
        }
        let Some(cur_zone) = self.step().and_then(|s| s.step.zone_id.as_deref()) else {
            return;
        };
        if !cur_zone.eq_ignore_ascii_case(prev_canon) {
            return;
        }

        let (m_start, m_end) = self.route.mission_bounds(self.current);
        let Some(exit_idx) = (m_start..m_end).find(|&i| {
            let st = &self.route.steps[i].step;
            !self.done.contains(&st.id)
                && st
                    .next_zone_id
                    .as_deref()
                    .is_some_and(|next| canonical_zone_id(next).eq_ignore_ascii_case(route_zone))
        }) else {
            return;
        };

        let is_town_dest = route_zone.to_ascii_lowercase().ends_with("_town");
        let prior_required_done = (m_start..exit_idx).all(|i| {
            let st = &self.route.steps[i].step;
            st.kind == "optional" || self.done.contains(&st.id)
        });
        if !is_town_dest || exit_idx == self.current || prior_required_done {
            let id = self.route.steps[exit_idx].step.id.clone();
            self.done.insert(id);
        }
    }

    /// Game launched or exited back to Login / Character Selection.
    fn on_lobby(&mut self) -> bool {
        if self.in_lobby {
            return false;
        }
        self.in_lobby = true;
        self.in_endgame = false;
        self.endgame_hud_override = false;
        self.scene_name = None;
        self.lore_release = None;
        true
    }

    /// Zone changed: enter campaign tracking for route zones, or pause cleanly in endgame.
    fn on_zone(&mut self, zone_id: String, level: Option<u32>) {
        let came_from_lobby = self.in_lobby;
        self.in_lobby = false;
        let same_zone = self
            .zone_id
            .as_deref()
            .is_some_and(|prev| prev.eq_ignore_ascii_case(&zone_id));
        if !came_from_lobby && same_zone && self.area_level == level {
            return;
        }
        let prev_zone = self.zone_id.clone();
        self.zone_id = Some(zone_id.clone());
        if level.is_some() {
            self.area_level = level;
        }

        // Act 4's Shoreline Hideout unlock occurs at level 65 before endgame mapping starts.
        if zone_id.eq_ignore_ascii_case("HideoutShoreline")
            && !self.in_endgame
            && self.step().is_some_and(|s| s.act_number == 4)
            && !self.done.contains("poe2_a4_shoreline_hideout_1")
        {
            self.complete_step_by_id("poe2_a4_town_hideout_1");
            if let Some(idx) = self
                .route
                .steps
                .iter()
                .position(|s| s.step.id == "poe2_a4_shoreline_hideout_1")
            {
                self.current = idx;
            }
            self.persist();
            return;
        }

        // Once cleared, Shoreline Hideout is the player's hideout. Like every other
        // hideout it pauses the campaign card; the route knows the area only because the
        // Act 4 quest happens there.
        if zone_id.eq_ignore_ascii_case("HideoutShoreline")
            && self.done.contains("poe2_a4_shoreline_hideout_1")
        {
            self.in_endgame = true;
            self.lore_release = None;
            self.persist();
            return;
        }

        // Entering Trial of the Sekhemas outer hub (`G2_13`) in Act 2 completes the waypoint detour step.
        if zone_id.eq_ignore_ascii_case("g2_13") && level.is_none_or(|l| l < 65) {
            self.in_endgame = false;
            self.endgame_hud_override = false;
            if self.complete_step_by_id("poe2_a2_town4_2") {
                self.advance_off_done_step(None);
            }
            self.persist();
            return;
        }

        let route_zone = canonical_zone_id(&zone_id).to_string();
        if self.route.knows_zone(&route_zone) {
            self.in_endgame = false;
            self.endgame_hud_override = false;

            // `g1_1` (The Riverbank) is only ever entered by a brand-new level 1 character:
            // always start clean from step 1 so a new run never inherits stale progress.
            if route_zone.eq_ignore_ascii_case("g1_1") {
                if self.current > 0 || !self.done.is_empty() {
                    self.done.clear();
                    self.current = 0;
                    // A character that came through character select is a fresh introduction,
                    // exactly as `reset_campaign` says. Walking back into the Riverbank
                    // mid-run is not a new character, so its cards stay quiet.
                    if came_from_lobby {
                        self.lore_seen.clear();
                        self.lore_release = None;
                    }
                    crate::log::line(format!(
                        "campaign: new character on The Riverbank ({zone_id}); reset to step 1"
                    ));
                }
                self.remember_lore(&route_zone);
                self.persist();
                return;
            }

            // Reset campaign progress when a *character switch through the menu* lands on
            // an Act 1 field zone: the saved route belongs to the character that was
            // playing a moment ago. A waypoint trip back to Act 1 mid-run is not a new
            // character (waypoints travel between acts) and must never wipe progress.
            if let Some(nearby) = self.route.first_open_in_zone(&route_zone, &HashSet::new()) {
                let first_act = self.route.steps[nearby].act_number;
                let current_act = self.step().map(|s| s.act_number);
                let switched_character = came_from_lobby
                    && current_act.is_some_and(|act| act > 1)
                    && !route_zone.ends_with("_town");
                if first_act == 1 && switched_character {
                    self.done.clear();
                    self.current = nearby;
                    // The saved run's cards belong to the character that just left.
                    self.lore_seen.clear();
                    self.lore_release = None;
                    crate::log::line(format!(
                        "campaign: new character in {zone_id}; reset to step {}",
                        nearby + 1
                    ));
                    self.remember_lore(&route_zone);
                    self.persist();
                    return;
                }
            }

            self.complete_transition_steps(prev_zone.as_deref(), &zone_id, &route_zone);
            // Standing in the zone settles every earlier "go to it" step, so a transition
            // the log did not see cannot leave a finished errand looking undone.
            self.complete_steps_leading_to(&route_zone, self.current + 1);

            if zone_id.eq_ignore_ascii_case("p2_2") && !self.done.contains("poe2_a6_crossing_4") {
                if let Some(idx) = self
                    .route
                    .steps
                    .iter()
                    .position(|s| s.step.id == "poe2_a6_crossing_4")
                {
                    self.current = idx;
                }
            } else if let Some(idx) = self.zone_entry_target(&route_zone) {
                // The step that leads into the zone sits between the old cursor and the
                // step being followed; being here meets it as well.
                self.complete_steps_leading_to(&route_zone, idx);
                self.current = idx;
            }
            // Never leave the cursor on a step that is already ticked: the HUD would
            // present finished work as the next thing to do, which is the report this
            // whole path exists to prevent.
            self.advance_off_done_step(Some(route_zone.as_str()));
            self.remember_lore(&route_zone);
            self.persist();
        } else if is_endgame_zone(&self.route, &zone_id, level) {
            self.in_endgame = true;
            // The story pauses with the campaign. A stale card must not reappear when the
            // player comes back to Act 1.
            self.lore_release = None;
            self.persist();
        }
    }

    /// Advance intra-zone campaign steps when an NPC milestone or reward line appears in `Client.txt`.
    fn on_client_msg(&mut self, msg: &str) -> bool {
        let Some(zone_id) = self.zone_id.clone() else {
            return false;
        };
        self.apply_client_cue(&zone_id, msg)
    }

    /// Apply a campaign cue recorded for `zone_id`, completing matched steps and advancing if needed.
    fn apply_client_cue(&mut self, zone_id: &str, msg: &str) -> bool {
        if self.in_lobby || self.in_endgame {
            return false;
        }
        let (step_ids, dialogue) = cue_step_ids(zone_id, msg);
        if step_ids.is_empty() {
            return false;
        }
        // A cue is evidence about the zone the player is in *now*. Unique NPC dialogue
        // ("Una: If the fey spirits...") is evidence about one quest moment and may name a
        // step a visit ahead. Generic reward lines ("You have received 2 Passive Skill
        // Points") repeat every visit, so they may only settle the visit the cursor is in
        // or work already behind it; otherwise an early-town line would tick a step that
        // belongs to a later visit and silently skip content there.
        let (visit_start, visit_end) = self.route.mission_bounds(self.current);
        let mut changed = false;
        for id in step_ids {
            let Some(index) = self.route.steps.iter().position(|s| s.step.id == *id) else {
                continue;
            };
            let in_current_visit = index >= visit_start && index < visit_end;
            if dialogue || index <= self.current || in_current_visit {
                changed |= self.done.insert((*id).to_string());
            }
        }
        if !changed {
            return false;
        }
        self.advance_off_done_step(Some(canonical_zone_id(zone_id)));
        crate::log::line(format!(
            "campaign: cue in {zone_id} completed {:?}; step {}",
            step_ids,
            self.current + 1
        ));
        self.persist();
        true
    }

    /// Start the campaign over from step 1.
    fn reset_campaign(&mut self) {
        self.done.clear();
        self.in_endgame = false;
        self.endgame_hud_override = false;
        self.zone_id = None;
        self.current = 0;
        // A restart is a fresh introduction: the next zone should speak again.
        self.lore_seen.clear();
        self.lore_release = None;
        self.persist();
    }

    fn next(&mut self) {
        self.in_endgame = false;
        self.endgame_hud_override = false;
        let was_done = self.step().is_some_and(|s| self.done.contains(&s.step.id));
        if let Some(s) = self.step() {
            self.done.insert(s.step.id.clone());
        }
        if was_done {
            if self.current + 1 < self.route.len() {
                self.current += 1;
            }
        } else if let Some(i) = self
            .route
            .next_open(self.current, &self.done)
            .or_else(|| (self.current + 1 < self.route.len()).then_some(self.current + 1))
        {
            self.current = i;
        }
        self.persist();
    }

    fn prev(&mut self) {
        self.in_endgame = false;
        self.endgame_hud_override = false;
        if self.current > 0 {
            self.current -= 1;
        }
        self.persist();
    }

    fn toggle_step_done(&mut self, index: usize) {
        if let Some(flat) = self.route.steps.get(index) {
            self.in_endgame = false;
            self.endgame_hud_override = false;
            let id = flat.step.id.clone();
            if !self.done.remove(&id) {
                self.done.insert(id);
            }
            self.persist();
        }
    }

    fn jump_to_step(&mut self, index: usize) {
        if index < self.route.steps.len() {
            self.in_endgame = false;
            self.endgame_hud_override = false;
            self.current = index;
            self.persist();
        }
    }
}

/// Spawn the engine thread. Returns immediately.
pub fn spawn(
    route: Route,
    settings: Settings,
    hud: Hud,
    rx: Receiver<Cmd>,
    speedrun: crate::speedrun::Shared,
) {
    std::thread::Builder::new()
        .name("engine".into())
        .spawn(move || run(route, settings, hud, rx, speedrun))
        .expect("spawn engine thread");
}

/// Apply a live `Client.txt` area load to the speedrun timer.
///
/// - Entering `g1_1` (The Riverbank) with the timer visible and idle auto-starts the run.
/// - While running, every area load records a named split using the route's display name.
/// - Entering `g_endgame_town` (The Ziggurat Refuge) directly from Act 4 / Interlude
///   completes the run and records the PB.
pub(crate) fn on_speedrun_area(
    speedrun: &crate::speedrun::Shared,
    route: &Route,
    zone_id: &str,
    was_in_campaign_finale: bool,
    overlay_visible: bool,
) -> Option<String> {
    let canonical = canonical_zone_id(zone_id);
    let display = route.zone_name(canonical);

    if canonical.eq_ignore_ascii_case("g1_1") {
        let mut auto_started = false;
        speedrun.update(|timer| {
            if overlay_visible && !timer.is_started() {
                auto_started = timer.start();
            }
        });
        if auto_started {
            return Some(format!("speedrun: auto-started on {display}"));
        }
    }

    if !speedrun.with(|t| t.is_running()) {
        return None;
    }

    if canonical.eq_ignore_ascii_case("g_endgame_town") && was_in_campaign_finale {
        let mut finished_at = None;
        let mut is_pb = false;
        speedrun.update(|timer| {
            finished_at = timer.finish_run(Some(display));
            is_pb = timer.snapshot().new_pb;
        });
        return finished_at.map(|total| {
            format!(
                "speedrun: finished on {display} at {}{}",
                crate::speedrun::format_clock(total),
                if is_pb { " (NEW PB)" } else { "" }
            )
        });
    }

    let mut split_at = None;
    speedrun.update(|timer| {
        if let Some(split) = timer.split_on(display) {
            split_at = Some(split.at);
        }
    });
    split_at.map(|at| {
        format!(
            "speedrun: split on {display} at {}",
            crate::speedrun::format_clock(at)
        )
    })
}

/// Deterministic first state for headless snapshots, with no threads involved.
pub fn publish_preview(hud: &Hud, route: &Route) {
    let mut inner = Inner {
        route: route.clone(),
        watcher: None,
        zone_id: Some("g1_1".into()),
        area_level: Some(1),
        scene_name: None,
        in_lobby: false,
        in_endgame: false,
        endgame_hud_override: false,
        current: 0,
        done: HashSet::new(),
        enabled: true,
        lore_seen: HashSet::new(),
        lore_release: None,
    };
    // The preview scene should show the companion too: the Riverbank is step 1's zone,
    // so seed its card the same way `on_zone` would on a real first visit.
    inner.remember_lore("g1_1");
    publish(hud, &mut inner, "preview (headless) — no log watched");
}

/// First area of the latest character run in the log, as an index into `areas`.
///
/// A run starts at The Riverbank: that is the only area a brand-new character ever sees
/// first, and it is not reachable later in the campaign. An earlier version also treated
/// "an act 1 area after an act 3+ area" as a new run, which turned every waypoint trip
/// back to Ogham into a character reroll and wiped the saved route on the next start.
fn find_run_start(route: &Route, areas: &[String]) -> usize {
    let mut run_start = 0;
    for (i, zone) in areas.iter().enumerate() {
        // `knows_zone` keeps endgame areas from resetting the run; the Riverbank itself
        // is the marker, so a character that logs in there again starts clean.
        if !route.knows_zone(canonical_zone_id(zone)) {
            continue;
        }
        let returned_to_riverbank =
            zone.eq_ignore_ascii_case("g1_1") && i > 0 && !areas[i - 1].eq_ignore_ascii_case("g1_1");
        if returned_to_riverbank {
            run_start = i;
        }
    }
    run_start
}

/// Cues recorded after the first area of the latest run.
///
/// `campaign_recovery_scan` numbers each cue by how many campaign areas preceded it, so a
/// cue logged while the *previous* character was still in its last area carries exactly
/// `run_start`. It belongs to that character and must not settle a step in the new run.
fn cues_after_run_start(
    cues: Vec<(usize, String, String)>,
    run_start: usize,
) -> impl Iterator<Item = (String, String)> {
    cues.into_iter()
        .filter(move |(area_idx, _, _)| *area_idx > run_start)
        .map(|(_, zone, msg)| (zone, msg))
}

fn recover_campaign_from_log(
    inner: &mut Inner,
    areas: &[String],
    last_area: Option<&(String, Option<u32>)>,
) -> usize {
    let run_start = find_run_start(&inner.route, areas);
    if let Some((zone, lvl)) = last_area {
        if zone.eq_ignore_ascii_case("g1_1") {
            inner.done.clear();
            inner.current = 0;
            inner.in_endgame = false;
            inner.endgame_hud_override = false;
            inner.zone_id = Some(zone.clone());
            if lvl.is_some() {
                inner.area_level = *lvl;
            }
            // This branch returns before the generic `on_zone` below, so the story card
            // for the starting zone has to be queued here or the overlay starts with no
            // lore text at all.
            inner.remember_lore("g1_1");
            inner.persist();
            crate::log::line(format!(
                "campaign: new character on The Riverbank ({zone}); reset to step 1"
            ));
            return run_start;
        }
    }

    let new_run = run_start > 0;
    let furthest = areas[run_start..]
        .iter()
        .filter_map(|zone| {
            inner
                .route
                .first_open_in_zone(canonical_zone_id(zone), &HashSet::new())
        })
        .max();

    if new_run {
        if let Some(furthest) = furthest {
            inner.done.clear();
            for step in inner.route.steps.iter().take(furthest) {
                inner.done.insert(step.step.id.clone());
            }
            inner.current = furthest;
            inner.persist();
            crate::log::line(format!(
                "campaign: new character; reset to step {} of {}",
                furthest + 1,
                inner.route.len()
            ));
        }
    } else if let Some(furthest) = furthest {
        if furthest > inner.current {
            crate::log::line(format!(
                "campaign: recovered step {} of {} from the log",
                furthest + 1,
                inner.route.len()
            ));
            for step in inner.route.steps.iter().take(furthest) {
                inner.done.insert(step.step.id.clone());
            }
            inner.current = furthest;
        }
    }

    if let Some((z, lvl)) = last_area {
        inner.on_zone(z.clone(), *lvl);
        // Startup is not a zone change, so `on_zone` can legitimately return early on
        // the saved zone/level. Queue the starting place's story card anyway.
        let zone = canonical_zone_id(z);
        if inner.route.knows_zone(zone) {
            inner.remember_lore(zone);
        }
    }
    run_start
}

/// Single-flight guards for the engine's blocking work.
///
/// Capture, OCR, the clipboard and HTTP all take hundreds of milliseconds, and can take
/// far longer (a whole-display read, a slow trade query). Running them on the engine
/// thread froze the HUD and the `Client.txt` watcher for that whole time, and every
/// repeat queued another one. Each kind now runs on its own thread, at most once at a
/// time; a repeat while one is in flight is logged and dropped.
#[derive(Default)]
struct Blocking {
    scan: Arc<AtomicBool>,
    capture: Arc<AtomicBool>,
    price: Arc<AtomicBool>,
}

/// Clears its slot on drop, so a panicking job cannot leave the engine permanently busy.
struct BusyGuard(Arc<AtomicBool>);

impl Drop for BusyGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

impl Blocking {
    fn run(&self, slot: &Arc<AtomicBool>, name: &'static str, job: impl FnOnce() + Send + 'static) {
        if slot.swap(true, Ordering::AcqRel) {
            crate::log::line(format!("engine: {name} still running; skipped"));
            return;
        }
        let guard = BusyGuard(Arc::clone(slot));
        let spawned = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                let _guard = guard;
                job();
            });
        // On a failed spawn the closure is returned inside the error and dropped here,
        // which drops the guard with it and releases the slot either way.
        if let Err(error) = spawned {
            crate::log::line(format!("engine: could not start {name}: {error}"));
        }
    }
}

fn run(
    route: Route,
    mut settings: Settings,
    hud: Hud,
    rx: Receiver<Cmd>,
    speedrun: crate::speedrun::Shared,
) {
    let progress = load_progress();
    let mut watcher = open_watcher(&settings);
    // Expensive commands leave this thread; see [`Blocking`].
    let blocking = Blocking::default();

    let mut inner = Inner {
        route,
        zone_id: progress.zone_id.clone(),
        area_level: None,
        scene_name: None,
        in_lobby: false,
        in_endgame: false,
        endgame_hud_override: false,
        current: progress.current,
        done: progress.done.into_iter().map(migrate_step_id).collect(),
        enabled: settings.overlay_enabled,
        lore_seen: HashSet::new(),
        lore_release: None,
        watcher: None,
    };
    inner.current = inner.current.min(inner.route.len().saturating_sub(1));

    // Recover current zone/endgame state from the tail first, only falling back to
    // campaign-history recovery when the character is currently in a campaign area.
    if let Some(w) = watcher.as_ref() {
        if w.in_lobby() {
            let (areas, cues) = w.campaign_recovery_scan(|zone| {
                is_campaign_area_for_scan(&inner.route, zone)
            });
            let run_start = recover_campaign_from_log(&mut inner, &areas, None);
            for (zone, msg) in cues_after_run_start(cues, run_start) {
                inner.apply_client_cue(&zone, &msg);
            }
            inner.on_lobby();
            crate::log::line("campaign: game at Login / Character Select; waiting for area load");
        } else {
            let last_area = w.recover_last_area();
            inner.scene_name = w.recover_scene();

            if let Some((ref zone, lvl)) = last_area {
                if is_endgame_zone(&inner.route, zone, lvl) {
                    inner.zone_id = Some(zone.clone());
                    inner.area_level = lvl;
                    inner.in_endgame = true;
                    crate::log::line(format!(
                        "campaign: in endgame area {zone} (level {:?}); pausing quest HUD",
                        lvl
                    ));
                }
            }

            if !inner.in_endgame {
                let (areas, cues) = w.campaign_recovery_scan(|zone| {
                    is_campaign_area_for_scan(&inner.route, zone)
                });
                let run_start = recover_campaign_from_log(&mut inner, &areas, last_area.as_ref());
                for (zone, msg) in cues_after_run_start(cues, run_start) {
                    inner.apply_client_cue(&zone, &msg);
                }
            } else {
                // The HUD is paused in a map, but the campaign position must still follow
                // the log: the next Act 1 area should resume where the player really is,
                // not where the app last saw them. No zone is entered here (the endgame
                // area is not a campaign step), so the pause itself is untouched.
                let (areas, _cues) = w.campaign_recovery_scan(|zone| {
                    is_campaign_area_for_scan(&inner.route, zone)
                });
                recover_campaign_from_log(&mut inner, &areas, None);
            }
        }
    }
    let mut status = describe_watcher(&watcher);
    // A saved cursor can point at a step that was already ticked (the app closed right
    // after "Mark done", or the route shipped with a corrected order). The HUD must not
    // open on finished work.
    inner.advance_off_done_step(None);
    if inner.in_lobby {
        hud.set_current_area("");
    } else if inner.in_endgame {
        if let Some(scene) = inner.scene_name.as_deref() {
            hud.set_current_area(scene);
        } else if let Some(zone) = inner.zone_id.as_deref() {
            hud.set_current_area(inner.route.zone_name(canonical_zone_id(zone)));
        }
    } else if let Some(zone) = inner.zone_id.as_deref() {
        hud.set_current_area(inner.route.zone_name(canonical_zone_id(zone)));
    }
    publish(&hud, &mut inner, &status);
    inner.watcher = watcher.take();
    let mut dirty = false;
    // The watcher was opened once above, but on a machine that has never run the game the
    // log does not exist yet. Retrying from the tick is what makes tracking start by itself
    // once the game creates it; retrying every tick would stat four install paths a second.
    let mut watcher_retry_at = std::time::Instant::now() + WATCHER_RETRY;

    loop {
        match rx.recv_timeout(TICK) {
            Ok(Cmd::Shutdown) | Err(RecvTimeoutError::Disconnected) => break,
            Ok(cmd) => {
                match cmd {
                    Cmd::NextStep => inner.next(),
                    Cmd::PrevStep => inner.prev(),
                    Cmd::ToggleOverlay => {
                        if inner.in_endgame {
                            inner.endgame_hud_override = !inner.endgame_hud_override;
                            if inner.endgame_hud_override {
                                inner.enabled = true;
                            }
                        } else {
                            inner.enabled = !inner.enabled;
                        }
                    }
                    Cmd::ToggleRegexOverlay => {
                        let next = !hud.regex_enabled.load(Ordering::Relaxed);
                        hud.regex_enabled.store(next, Ordering::Relaxed);
                        crate::log::line(format!(
                            "regex: cheatsheet {}",
                            if next { "on" } else { "off" }
                        ));
                    }
                    Cmd::ToggleNotes => {
                        let now = hud.notes_enabled.load(Ordering::Relaxed);
                        hud.notes_enabled.store(!now, Ordering::Relaxed);
                    }
                    Cmd::CaptureItem => {
                        let job_hud = hud.clone();
                        blocking.run(&blocking.capture, "engine-capture", move || {
                            let _ = capture_item(&job_hud);
                        });
                        continue;
                    }
                    Cmd::PriceCheck => {
                        let job_hud = hud.clone();
                        let job_settings = settings.clone();
                        blocking.run(&blocking.price, "engine-price", move || {
                            price_check_item(&job_hud, &job_settings)
                        });
                        continue;
                    }
                    Cmd::ScanScreen => {
                        let job_hud = hud.clone();
                        let job_settings = settings.clone();
                        blocking.run(&blocking.scan, "engine-scan", move || {
                            read_screen(&job_hud, &job_settings)
                        });
                        continue;
                    }
                    Cmd::HideItem => {
                        hud.item_enabled.store(false, Ordering::Relaxed);
                        continue;
                    }
                    Cmd::ToggleSpeedrun => {
                        let now = hud.speedrun_enabled.load(Ordering::Relaxed);
                        hud.speedrun_enabled.store(!now, Ordering::Relaxed);
                    }
                    Cmd::SetOverlay(on) => inner.enabled = on,
                    Cmd::SetClientLog(p) => {
                        inner.watcher = Some(LogWatcher::open(p));
                        status = describe_watcher(&inner.watcher);
                    }
                    Cmd::Redetect => {
                        inner.watcher = open_watcher(&settings);
                        status = describe_watcher(&inner.watcher);
                    }
                    Cmd::ReloadSettings(next) => {
                        // The engine owns a copy: picking up the new one here is what
                        // makes a saved `scan_rect`, `online_enabled`, or log path apply without a restart.
                        settings = *next;
                        hud.online_enabled.store(settings.online_enabled, Ordering::Relaxed);
                        inner.watcher = open_watcher(&settings);
                        status = describe_watcher(&inner.watcher);
                    }
                    Cmd::ResetCampaign => inner.reset_campaign(),
                    Cmd::ToggleStepDone(index) => inner.toggle_step_done(index),
                    Cmd::JumpToStep(index) => inner.jump_to_step(index),
                    Cmd::Shutdown => break,
                }
                dirty = true;
            }
            Err(RecvTimeoutError::Timeout) => {}
        }

        if let Some(w) = inner.watcher.as_mut() {
            for ev in w.poll() {
                match ev {
                    LogEvent::Area { zone_id, level } => {
                        let was_in_campaign_finale = !inner.in_endgame
                            && !inner.in_lobby
                            && inner.step().is_some_and(|s| s.act_number >= 4);
                        let area_display = inner
                            .route
                            .zone_name(canonical_zone_id(&zone_id))
                            .to_string();
                        hud.set_current_area(area_display);
                        if let Some(msg) = on_speedrun_area(
                            &speedrun,
                            &inner.route,
                            &zone_id,
                            was_in_campaign_finale,
                            hud.speedrun_enabled(),
                        ) {
                            crate::log::line(msg);
                        }
                        inner.on_zone(zone_id, level);
                        dirty = true;
                    }
                    LogEvent::ClientMsg { text } => {
                        if inner.on_client_msg(&text) {
                            dirty = true;
                        }
                    }
                    LogEvent::Lobby => {
                        hud.set_current_area("");
                        if inner.on_lobby() {
                            dirty = true;
                        }
                    }
                    // The scene name is a display string, not an id. It is the only
                    // signal that keeps working outside the campaign.
                    LogEvent::Scene { area_name } => {
                        if crate::clientlog::is_lobby_scene(&area_name) {
                            hud.set_current_area("");
                            if inner.on_lobby() {
                                dirty = true;
                            }
                        } else if crate::clientlog::is_meaningful_scene(&area_name) {
                            if inner.in_endgame {
                                hud.set_current_area(area_name.clone());
                            }
                            inner.scene_name = Some(area_name.clone());
                            dirty = true;
                        }
                    }
                }
            }
        }

        if inner.watcher.is_none() && std::time::Instant::now() >= watcher_retry_at {
            watcher_retry_at = std::time::Instant::now() + WATCHER_RETRY;
            if let Some(found) = open_watcher(&settings) {
                crate::log::line(format!(
                    "campaign: found {} while running; watching it now",
                    found.path().display()
                ));
                inner.watcher = Some(found);
                status = describe_watcher(&inner.watcher);
                dirty = true;
            }
        }

        if dirty {
            publish(&hud, &mut inner, &status);
            dirty = false;
        }
    }
    inner.persist();
}

/// Capture the configured region and publish what OCR finds.
///
/// Runs on the engine thread because capture plus OCR takes a couple of hundred
/// milliseconds and would stutter the UI.
pub fn read_screen(hud: &Hud, settings: &Settings) {
    hud.scan_enabled.store(true, Ordering::Relaxed);
    let started = std::time::Instant::now();

    let rect = crate::scanner_page::parse_rect_text(&settings.hotkeys.scan_rect);
    // Configured region, else the game window, else the whole display — and the footer
    // says which, because a whole-display read is the slow, noisy case.
    let captured = match crate::scanner::capture_scan(rect) {
        Ok(captured) => captured,
        Err(error) => {
            hud.scan_line[0].set(format!("Capture failed: {error:#}"));
            for line in hud.scan_line.iter().skip(1) {
                line.set("");
            }
            hud.scan_footer.set("read failed".to_string());
            return;
        }
    };
    let source = captured.source;
    let frame = captured.frame;

    match crate::ocr::recognize_frame(&frame) {
        Ok(reading) => {
            let text: Vec<&str> = reading
                .lines
                .iter()
                .map(|line| line.text.trim())
                .filter(|text| !text.is_empty())
                .collect();
            for (index, slot) in hud.scan_line.iter().enumerate() {
                slot.set(text.get(index).copied().unwrap_or(""));
            }

            // The useful half: look the lines up in the Well of Souls catalogue. Showing
            // raw OCR text is not the feature the panel needs; showing what the offers do
            // is, and the tiers come for free from the same lookup.
            let matched = crate::souls::match_lines(&text, 0.6, hud.scan_matched.len());
            for (index, slot) in hud.scan_matched.iter().enumerate() {
                let value = matched.get(index).and_then(|found| {
                    crate::souls::mods().get(found.index).map(|definition| {
                        match definition.range() {
                            Some(range) => format!(
                                "{} — {} (rolls {range})",
                                definition.name, definition.text
                            ),
                            None => format!("{} — {}", definition.name, definition.text),
                        }
                    })
                });
                slot.set(value.unwrap_or_default());
            }
            // The time is shown because it is not free: a full-screen read costs about a
            // second, and a smaller region is the lever that fixes it. The region source
            // is named so "nothing matched" reads as "I looked in the wrong place" when
            // that is what happened.
            let elapsed = started.elapsed().as_millis();
            let recognised = matched.len();
            hud.scan_footer.set(if recognised > 0 {
                format!("{recognised} known modifier(s) · {} · {elapsed} ms", source.label())
            } else if text.is_empty() {
                format!(
                    "{}x{} — no text in the {} · {elapsed} ms",
                    frame.width,
                    frame.height,
                    source.label()
                )
            } else if text.len() > hud.scan_line.len() {
                format!(
                    "{} lines (showing {}) in the {} · {elapsed} ms",
                    text.len(),
                    hud.scan_line.len(),
                    source.label()
                )
            } else {
                format!("{} lines in the {} · {elapsed} ms", text.len(), source.label())
            });
        }
        Err(error) => {
            hud.scan_line[0].set(format!("OCR failed: {error:#}"));
            for line in hud.scan_line.iter().skip(1) {
                line.set("");
            }
            hud.scan_footer.set("");
        }
    }
}

fn set_item_error(hud: &Hud, title: &str, facts: &str) {
    hud.item_title.set(title);
    hud.item_facts.set(facts);
    hud.item_body.set("");
    if let Ok(mut guard) = hud.last_item.lock() {
        *guard = None;
    }
    if let Ok(mut guard) = hud.last_item_status.lock() {
        *guard = if facts.is_empty() { title.to_string() } else { format!("{title} — {facts}") };
    }
    if let Ok(mut guard) = hud.last_item_trade.lock() {
        *guard = None;
    }
    if let Ok(mut guard) = hud.last_item_trade_note.lock() {
        guard.clear();
    }
    hud.item_version.fetch_add(1, Ordering::Relaxed);
}

/// Ask the game for the hovered item, then read it back off the clipboard.
///
/// Runs on the engine thread, so the sleeps do not stall the UI.
fn capture_item(hud: &Hud) -> Option<crate::itemtext::Item> {
    hud.item_enabled.store(true, Ordering::Relaxed);
    hud.item_title.set("Reading the hovered item…");
    hud.item_facts.set("");
    hud.item_body.set("");
    if let Ok(mut guard) = hud.last_item_trade.lock() {
        *guard = None;
    }
    if let Ok(mut guard) = hud.last_item_trade_note.lock() {
        guard.clear();
    }

    // Clear first: the game only writes the clipboard when an item is hovered, so
    // without this the previous item is read back and shown as the hovered one.
    if !crate::platform::clear_clipboard() {
        set_item_error(hud, "Clipboard is busy — try again", "");
        return None;
    }
    crate::platform::send_copy();
    let deadline = std::time::Instant::now() + Duration::from_millis(360);
    std::thread::sleep(Duration::from_millis(60));
    let text = loop {
        if let Some(copied) = crate::platform::read_clipboard() {
            if !copied.trim().is_empty() {
                break copied;
            }
        }
        if std::time::Instant::now() >= deadline {
            set_item_error(hud, "Nothing copied — hover an item", "");
            return None;
        }
        std::thread::sleep(Duration::from_millis(25));
    };
    match crate::itemtext::parse(&text) {
        Some(item) => {
            hud.item_title.set(item.title());
            hud.item_facts.set(item.facts());
            let body = item
                .modifiers
                .iter()
                .filter(|m| !m.trim().is_empty())
                .take(6)
                .cloned()
                .collect::<Vec<_>>()
                .join("   ·   ");
            hud.item_body.set(body);
            let parsed = item.clone();
            if let Ok(mut guard) = hud.last_item.lock() {
                *guard = Some(item);
            }
            if let Ok(mut guard) = hud.last_item_status.lock() {
                guard.clear();
            }
            hud.item_version.fetch_add(1, Ordering::Relaxed);
            Some(parsed)
        }
        None => {
            set_item_error(
                hud,
                "No item on the clipboard",
                "Hover an item in game, then press the key again",
            );
            None
        }
    }
}

/// Capture hovered item (`Ctrl+E`) and query live economy + PoE2 Trade listings if online.
fn price_check_item(hud: &Hud, settings: &Settings) {
    let Some(item) = capture_item(hud) else {
        return;
    };
    if !settings.online_enabled {
        if let Ok(mut note) = hud.last_item_trade_note.lock() {
            *note = "Online Tools disabled — enable in Economy or Settings".into();
        }
        hud.item_version.fetch_add(1, Ordering::Relaxed);
        return;
    }

    let is_unique = item.rarity == crate::itemtext::Rarity::Unique;
    let instant_hit = crate::economy::lookup_item(&item).is_some();
    if instant_hit && !is_unique {
        if let Ok(mut note) = hud.last_item_trade_note.lock() {
            *note = "Instant economy match".into();
        }
        hud.item_version.fetch_add(1, Ordering::Relaxed);
        return;
    }

    if let Ok(mut note) = hud.last_item_trade_note.lock() {
        *note = "Querying PoE2 Trade…".into();
    }
    hud.item_version.fetch_add(1, Ordering::Relaxed);

    let snap_league = crate::economy::snapshot().league;
    let league = if !settings.league.trim().is_empty() {
        settings.league.trim().to_string()
    } else if !snap_league.trim().is_empty() {
        snap_league
    } else {
        "Standard".to_string()
    };
    let poesessid = settings.poesessid.clone();
    let hud_bg = hud.clone();
    let query = crate::economy::build_trade_query_json(
        &item,
        &crate::economy::TradeQueryOptions::default(),
    );

    let _ = std::thread::Builder::new()
        .name("trade-price-check".into())
        .spawn(move || {
            let sess = if poesessid.trim().is_empty() {
                None
            } else {
                Some(poesessid.as_str())
            };
            match crate::economy::live_trade_price_check(&league, &query, sess) {
                Ok(summary) => {
                    if let Ok(mut guard) = hud_bg.last_item_trade.lock() {
                        *guard = Some(summary);
                    }
                    if let Ok(mut note) = hud_bg.last_item_trade_note.lock() {
                        note.clear();
                    }
                }
                Err(err) => {
                    if let Ok(mut note) = hud_bg.last_item_trade_note.lock() {
                        *note = err.to_string();
                    }
                }
            }
            hud_bg.item_version.fetch_add(1, Ordering::Relaxed);
        });
}

fn open_watcher(settings: &Settings) -> Option<LogWatcher> {
    if let Some(p) = settings.client_log.as_ref() {
        let p = PathBuf::from(p);
        if p.is_file() {
            return Some(LogWatcher::open(p));
        }
    }
    detect().map(LogWatcher::open)
}

fn describe_watcher(w: &Option<LogWatcher>) -> String {
    match w {
        Some(w) if w.exists() => format!("Watching {}", w.path().display()),
        _ => "Client.txt not found — set the path in Settings".to_string(),
    }
}

fn publish(hud: &Hud, inner: &mut Inner, status: &str) {
    let show_hud = if inner.in_lobby {
        false
    } else if inner.in_endgame {
        inner.enabled && inner.endgame_hud_override
    } else {
        inner.enabled
    };
    hud.scene.set(if show_hud { "hud" } else { "hidden" });
    hud.enabled.store(show_hud, Ordering::Relaxed);
    hud.in_endgame.store(inner.in_endgame, Ordering::Relaxed);
    hud.status.set(status.to_string());
    hud.current.store(inner.current, Ordering::Relaxed);
    if let Ok(mut done) = hud.done.lock() {
        *done = inner.done.clone();
    }
    publish_lore(hud, inner);

    if inner.in_lobby {
        hud.act.set("CHARACTER SELECT");
        hud.zone.set("Waiting to enter Wraeclast");
        hud.badges.set("");
        hud.action.set("Pick a character in Path of Exile 2");
        hud.reward.set("");
        hud.next_step.set("Your campaign step updates automatically when you load into an area");
        hud.hint.set("Overlay hidden on Login / Character Select");
        hud.quest_pos.store(0, Ordering::Relaxed);
        hud.quest_len.store(0, Ordering::Relaxed);
        hud.campaign_version.fetch_add(1, Ordering::Release);
        return;
    }

    if inner.in_endgame {
        let raw_id = inner.zone_id.as_deref().unwrap_or("");
        let place = inner
            .scene_name
            .clone()
            .unwrap_or_else(|| if raw_id.is_empty() { "Endgame".to_string() } else { raw_id.to_string() });
        hud.act.set("ENDGAME");
        hud.zone.set(place);
        hud.badges.set(
            inner
                .area_level
                .map(|l| format!("AREA LV {l}"))
                .unwrap_or_default(),
        );
        // There is no verb in endgame, so the card says what state it is in and how to
        // get the campaign back. It stays quiet: this is not a call to action.
        hud.action.set("Campaign paused");
        hud.reward.set("");
        hud.next_step.set("Enter Act 1 to resume the campaign");
        hud.hint
            .set("F2 toggles this Endgame card · entering Act 1 resumes campaign tracking");
        hud.quest_pos.store(0, Ordering::Relaxed);
        hud.quest_len.store(0, Ordering::Relaxed);
        hud.campaign_version.fetch_add(1, Ordering::Release);
        return;
    }

    let Some(flat) = inner.step() else {
        hud.act.set("—");
        hud.zone.set("No route data");
        hud.action.set("Campaign data failed to load");
        hud.hint.set("");
        hud.reward.set("");
        hud.next_step.set("");
        hud.badges.set("");
        hud.quest_pos.store(0, Ordering::Relaxed);
        hud.quest_len.store(0, Ordering::Relaxed);
        hud.campaign_version.fetch_add(1, Ordering::Release);
        return;
    };

    let min_lvl = inner.route.min_level(inner.current);
    let badge_text = if flat.step.is_xp_zone() {
        format!("LV {min_lvl} · XP+")
    } else {
        format!("LV {min_lvl}")
    };
    hud.act.set(format!("ACT {}", flat.act_number));
    hud.zone.set(flat.step.zone.clone());
    hud.badges.set(badge_text);
    hud.action.set(flat.step.description.clone());
    hud.reward.set(flat.step.reward.clone().unwrap_or_default());
    hud.hint.set(flat.step.hint.clone().unwrap_or_default());

    // "2 of 4" inside this zone, never "step 86 of 374" across the campaign: the
    // global number is true but it is a checklist's anxiety, not a co-pilot's help.
    let (mission_start, mission_end) = inner.route.mission_bounds(inner.current);
    let len = mission_end.saturating_sub(mission_start);
    let pos = (inner.current.saturating_sub(mission_start) + 1).min(len.max(1));
    hud.quest_pos.store(pos, Ordering::Relaxed);
    hud.quest_len.store(len, Ordering::Relaxed);

    let next = inner
        .route
        .next_open(inner.current, &inner.done)
        .or_else(|| (inner.current + 1 < inner.route.len()).then_some(inner.current + 1));
    hud.next_step
        .set(next.map_or_else(String::new, |i| inner.route.steps[i].step.description.clone()));
    hud.campaign_version.fetch_add(1, Ordering::Release);
}

/// The lore companion's text, and the one place that says "a new card starts now".
///
/// Re-publishing a step change must not restart the timed card, so only a drained
/// `lore_release` bumps `lore_version`. Endgame and a missing route clear the text
/// without a bump: the view hides a card whose place is no longer part of the story.
fn publish_lore(hud: &Hud, inner: &mut Inner) {
    if inner.in_lobby || inner.in_endgame || inner.step().is_none() {
        // Drop a queued card too: it belongs to a story zone we are no longer in.
        inner.lore_release = None;
        hud.lore_title.set(String::new());
        hud.lore_zone.set(String::new());
        hud.lore_place.set(String::new());
        hud.lore_now.set(String::new());
        hud.lore_thread.set(String::new());
        return;
    }
    let Some(card) = inner.lore_release.take() else {
        return;
    };
    hud.lore_title.set(card.title);
    hud.lore_zone.set(card.zone);
    hud.lore_place.set(card.place);
    hud.lore_now.set(card.now);
    hud.lore_thread.set(card.thread);
    hud.lore_version.fetch_add(1, Ordering::Release);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn route() -> Route {
        Route::embedded().unwrap()
    }

    fn inner() -> Inner {
        Inner {
            route: route(),
            watcher: None,
            zone_id: None,
            area_level: None,
            scene_name: None,
            in_lobby: false,
            in_endgame: false,
            endgame_hud_override: false,
            current: 0,
            done: HashSet::new(),
            enabled: true,
            lore_seen: HashSet::new(),
            lore_release: None,
        }
    }

    #[test]
    fn entering_a_zone_jumps_to_its_first_open_step() {
        let mut i = inner();
        i.on_zone("g1_town".into(), Some(1));
        assert_eq!(i.step().unwrap().step.zone_id.as_deref(), Some("g1_town"));
        assert_eq!(i.zone_id.as_deref(), Some("g1_town"));
    }

    #[test]
    fn speedrun_auto_starts_on_riverbank_and_splits_on_real_zones() {
        let r = route();
        let timer = crate::speedrun::Shared::new();

        // Hidden overlay: entering Riverbank does not silently start the clock.
        assert_eq!(on_speedrun_area(&timer, &r, "g1_1", false, false), None);
        assert!(!timer.with(|t| t.is_running()));

        // Visible overlay: entering Riverbank auto-starts the clock without a bogus split.
        let started = on_speedrun_area(&timer, &r, "g1_1", false, true);
        assert!(started.is_some());
        assert!(timer.with(|t| t.is_running()));
        assert!(timer.snapshot().splits.is_empty());

        // Real zone transition records the route's display name.
        std::thread::sleep(Duration::from_millis(8));
        let split = on_speedrun_area(&timer, &r, "g1_town", false, true);
        assert!(split.is_some());
        let snap = timer.snapshot();
        assert_eq!(snap.splits.len(), 1);
        assert_eq!(snap.splits[0].0, r.zone_name("g1_town"));

        // Entering Ziggurat Refuge from campaign finale finishes the run and records PB.
        std::thread::sleep(Duration::from_millis(8));
        let finished = on_speedrun_area(&timer, &r, "g_endgame_town", true, true);
        assert!(finished.is_some());
        let final_snap = timer.snapshot();
        assert!(final_snap.finished);
        assert!(!final_snap.running);
        assert!(final_snap.best.is_some());
        assert_eq!(final_snap.splits.len(), 2);
        assert_eq!(final_snap.splits[1].0, r.zone_name("g_endgame_town"));
    }

    #[test]
    fn next_completes_and_advances() {
        let mut i = inner();
        i.on_zone("g1_1".into(), Some(1));
        let first = i.current;
        let id = i.step().unwrap().step.id.clone();
        i.next();
        assert!(i.done.contains(&id));
        assert!(i.current > first);
    }

    #[test]
    fn re_entering_the_same_zone_does_not_move_the_cursor() {
        let mut i = inner();
        i.on_zone("g1_2".into(), Some(2));
        i.next();
        let after = i.current;
        i.on_zone("g1_2".into(), Some(2));
        assert_eq!(i.current, after);
    }

    #[test]
    fn previous_never_goes_below_zero() {
        let mut i = inner();
        i.current = 0;
        i.prev();
        assert_eq!(i.current, 0);
    }

    #[test]
    fn publishing_fills_every_field() {
        let hud = Hud::default();
        let mut i = inner();
        i.on_zone("g1_1".into(), Some(1));
        publish(&hud, &mut i, "watching");
        assert!(hud.act.get().starts_with("ACT 1"));
        assert!(!hud.action.get().is_empty());
        assert_eq!(&*hud.scene.get(), "hud");
        i.enabled = false;
        publish(&hud, &mut i, "watching");
        assert_eq!(&*hud.scene.get(), "hidden");
    }

    /// The overlay's job is "what now, what is it worth, what next" — the middle of the
    /// card must not carry the campaign-wide step number.
    #[test]
    fn the_hud_counts_inside_the_mission_and_frames_the_reward() {
        let hud = Hud::default();
        let mut i = inner();
        i.on_zone("g1_1".into(), Some(1));
        publish(&hud, &mut i, "watching");

        assert_eq!(&*hud.act.get(), "ACT 1", "the act name would be a second place name");
        assert_eq!(&*hud.zone.get(), "The Riverbank");
        assert_eq!(&*hud.action.get(), "Kill The Bloated Miller");
        assert_eq!(&*hud.reward.get(), "Skill Gem");
        assert_eq!(&*hud.next_step.get(), "Enter Clearfell Encampment");
        assert_eq!(hud.quest_pos.load(Ordering::Relaxed), 1);
        assert_eq!(hud.quest_len.load(Ordering::Relaxed), 2);

        i.next();
        publish(&hud, &mut i, "watching");
        assert_eq!(hud.quest_pos.load(Ordering::Relaxed), 2);
        assert_eq!(hud.quest_len.load(Ordering::Relaxed), 2);
        assert_eq!(&*hud.next_step.get(), "Talk to Renly (first visit)");
    }

    /// The card is an introduction: the first visit publishes it and bumps the version,
    /// while later step changes and revisits stay quiet.
    #[test]
    fn lore_is_published_once_per_zone_per_run() {
        let hud = Hud::default();
        let mut i = inner();

        i.on_zone("g1_1".into(), Some(1));
        publish(&hud, &mut i, "watching");
        let first = hud.lore_version.load(Ordering::Acquire);
        assert_eq!(&*hud.lore_zone.get(), "The Riverbank");
        assert_eq!(&*hud.lore_title.get(), "ACT 1 · OGHAM COUNTY");
        assert!(!hud.lore_place.get().is_empty());
        assert!(!hud.lore_now.get().is_empty());
        assert!(!hud.lore_thread.get().is_empty());
        assert!(first > 0);

        // A new step inside the same zone keeps the same card.
        i.next();
        publish(&hud, &mut i, "watching");
        assert_eq!(hud.lore_version.load(Ordering::Acquire), first);

        // A new zone is a new introduction.
        i.on_zone("g1_town".into(), Some(1));
        publish(&hud, &mut i, "watching");
        let second = hud.lore_version.load(Ordering::Acquire);
        assert!(second > first);
        assert_eq!(&*hud.lore_zone.get(), "Clearfell Encampment");

        // Walking back into the Riverbank this run stays quiet.
        i.on_zone("g1_1".into(), Some(1));
        publish(&hud, &mut i, "watching");
        assert_eq!(hud.lore_version.load(Ordering::Acquire), second);
    }

    #[test]
    fn reset_lets_the_story_introduce_itself_again() {
        let hud = Hud::default();
        let mut i = inner();
        i.on_zone("g1_1".into(), Some(1));
        publish(&hud, &mut i, "watching");
        let first = hud.lore_version.load(Ordering::Acquire);
        i.reset_campaign();
        i.on_zone("g1_1".into(), Some(1));
        publish(&hud, &mut i, "watching");
        assert!(hud.lore_version.load(Ordering::Acquire) > first);
    }

    /// Rerolling must not leave the new run's zones marked as already introduced: the
    /// automatic reset is the same fresh start `reset_campaign` is.
    #[test]
    fn a_new_character_on_the_riverbank_lets_the_story_speak_again() {
        let hud = Hud::default();
        let mut i = inner();
        i.on_zone("g1_1".into(), Some(1));
        publish(&hud, &mut i, "watching");
        let first = hud.lore_version.load(Ordering::Acquire);
        assert!(first > 0);

        // Play on, then come back through the character menu onto the Riverbank.
        i.current = 3;
        i.done.insert(i.route.steps[0].step.id.clone());
        i.in_lobby = true;
        i.on_zone("g1_1".into(), Some(1));
        publish(&hud, &mut i, "watching");

        assert!(i.done.is_empty(), "a new character starts clean");
        assert!(i.lore_seen.contains("1|the riverbank"), "the card was queued again");
        assert!(
            hud.lore_version.load(Ordering::Acquire) > first,
            "the story card must show again on the new run"
        );
    }

    /// The same fresh start for the character-switch branch: an Act 1 field zone entered
    /// from the menu after playing a later act.
    #[test]
    fn a_character_switch_into_an_act_one_zone_lets_the_story_speak_again() {
        let hud = Hud::default();
        let mut i = inner();
        i.on_zone("g1_2".into(), Some(2));
        publish(&hud, &mut i, "watching");
        let first = hud.lore_version.load(Ordering::Acquire);
        assert!(first > 0);

        let act_two = i
            .route
            .steps
            .iter()
            .position(|s| s.act_number == 2)
            .expect("the route has act 2");
        i.current = act_two;
        i.done.insert(i.route.steps[act_two].step.id.clone());
        i.zone_id = Some("g2_1".into());
        i.in_lobby = true;
        i.on_zone("g1_2".into(), Some(2));
        publish(&hud, &mut i, "watching");

        assert!(i.done.is_empty(), "the saved run's ticks are gone");
        assert!(
            hud.lore_version.load(Ordering::Acquire) > first,
            "the switched character gets the introduction again"
        );
    }

    /// Once a visit's steps are ticked, an open-only search for the zone falls through to a
    /// later act's occurrence of the same id: the card would be titled for the wrong act and
    /// would burn the real visit's key, so it could never appear.
    #[test]
    fn a_repeated_zone_takes_its_act_from_the_nearest_step_not_an_open_one() {
        let mut i = inner();
        let occurrences: Vec<usize> = i
            .route
            .steps
            .iter()
            .enumerate()
            .filter(|(_, s)| {
                s.step
                    .zone_id
                    .as_deref()
                    .is_some_and(|id| id.eq_ignore_ascii_case("g4_town"))
            })
            .map(|(index, _)| index)
            .collect();
        let act_four: Vec<usize> = occurrences
            .iter()
            .copied()
            .filter(|index| i.route.steps[*index].act_number == 4)
            .collect();
        assert!(
            occurrences.iter().any(|index| i.route.steps[*index].act_number == 7),
            "the fixture repeats Kingsmarch in act 7"
        );
        for index in &act_four {
            i.done.insert(i.route.steps[*index].step.id.clone());
        }
        i.current = *act_four.last().expect("act 4 has Kingsmarch steps");

        i.remember_lore("g4_town");

        assert!(
            i.lore_seen.contains("4|kingsmarch"),
            "the act 4 visit is the one the cursor is in"
        );
        assert!(
            !i.lore_seen.contains("7|kingsmarch"),
            "the act 7 card must still be available for its own visit"
        );
        let card = i.lore_release.expect("Kingsmarch has act 4 story text");
        assert!(card.title.starts_with("ACT 4"), "{}", card.title);
    }

    #[test]
    fn endgame_clears_lore_and_the_preview_seeds_it() {
        let hud = Hud::default();
        let mut i = inner();
        i.on_zone("g1_1".into(), Some(1));
        publish(&hud, &mut i, "watching");
        assert!(!hud.lore_zone.get().is_empty());

        i.on_zone("MapUberBoss_Delirium".into(), Some(79));
        publish(&hud, &mut i, "watching");
        assert!(hud.in_endgame());
        assert!(hud.lore_zone.get().is_empty());
        assert!(hud.lore_place.get().is_empty());

        let preview = Hud::default();
        publish_preview(&preview, &route());
        assert_eq!(&*preview.lore_zone.get(), "The Riverbank");
    }

    #[test]
    fn the_endgame_card_has_no_reward_or_mission_counter() {
        let hud = Hud::default();
        let mut i = inner();
        i.scene_name = Some("The Withered Willow".into());
        i.on_zone("MapUberBoss_Delirium".into(), Some(79));
        publish(&hud, &mut i, "watching");

        assert_eq!(&*hud.act.get(), "ENDGAME");
        assert_eq!(&*hud.action.get(), "Campaign paused");
        assert_eq!(&*hud.reward.get(), "");
        assert_eq!(hud.quest_len.load(Ordering::Relaxed), 0);
        assert_eq!(&*hud.next_step.get(), "Enter Act 1 to resume the campaign");
    }

    #[test]
    fn endgame_maps_pause_campaign_hud_and_act3_does_not_wipe_progress() {
        let hud = Hud::default();
        let mut i = inner();
        // Simulate an endgame player whose progress reached step 250.
        i.current = 250;
        i.scene_name = Some("The Withered Willow".into());
        i.on_zone("MapUberBoss_Delirium".into(), Some(79));
        publish(&hud, &mut i, "watching");

        assert!(i.in_endgame);
        assert!(hud.in_endgame());
        assert!(!hud.overlay_enabled(), "quest HUD auto-pauses in endgame maps");
        assert!(hud.act.get().starts_with("ENDGAME"));
        assert_eq!(&*hud.zone.get(), "The Withered Willow");
        assert_eq!(&*hud.badges.get(), "AREA LV 79");

        // Toggling F2 while in endgame lets you peek at the Endgame card.
        i.endgame_hud_override = true;
        publish(&hud, &mut i, "watching");
        assert!(hud.overlay_enabled());

        // Visiting Act 3 does NOT wipe progress; only Act 1 does.
        let before = i.current;
        i.on_zone("G3_9".into(), Some(40));
        assert!(!i.in_endgame);
        assert!(i.current >= before.min(i.route.len() - 1) || !i.done.is_empty() || i.current > 150);

        i.on_zone("g1_1".into(), Some(1));
        assert!(i.current < 10, "entering Act 1 starts fresh character tracking");
    }

    #[test]
    fn prev_steps_back_through_completed_steps_and_next_steps_forward() {
        let mut i = inner();
        i.next();
        i.next();
        assert_eq!(i.current, 2);
        assert_eq!(i.done.len(), 2);

        i.prev();
        assert_eq!(i.current, 1);
        assert_eq!(i.done.len(), 2, "prev should preserve completed ticks");

        i.prev();
        assert_eq!(i.current, 0);

        i.next();
        assert_eq!(i.current, 1, "next from completed step advances by one");
        i.next();
        assert_eq!(i.current, 2);
    }

    #[test]
    fn toggle_step_done_does_not_move_current_or_change_act() {
        let mut i = inner();
        let act2_start = i.route.act_starts()[1].2;
        i.jump_to_step(act2_start);
        assert_eq!(i.current, act2_start);

        let act2_id = i.route.steps[act2_start].step.id.clone();
        i.toggle_step_done(act2_start);
        assert!(i.done.contains(&act2_id));
        assert_eq!(i.current, act2_start);
        assert_eq!(i.step().unwrap().act_number, 2);

        let act1_idx = act2_start - 1;
        let act1_id = i.route.steps[act1_idx].step.id.clone();
        i.toggle_step_done(act1_idx);
        assert!(i.done.contains(&act1_id));
        assert_eq!(i.current, act2_start);
        assert_eq!(i.step().unwrap().act_number, 2);

        i.toggle_step_done(act2_start);
        assert!(!i.done.contains(&act2_id));
        assert_eq!(i.current, act2_start);
    }

    #[test]
    fn jump_to_step_exits_endgame_publishes_step_zone_and_bumps_version() {
        let hud = Hud::default();
        let mut i = inner();
        i.zone_id = Some("MapWillow".into());
        i.in_endgame = true;
        publish(&hud, &mut i, "watching");
        let before_ver = hud.campaign_version.load(Ordering::Acquire);

        let act2_start = i.route.act_starts()[1].2;
        let expected_zone = i.route.steps[act2_start].step.zone.clone();
        i.jump_to_step(act2_start);
        assert!(!i.in_endgame);
        assert_eq!(i.current, act2_start);

        publish(&hud, &mut i, "watching");
        assert_eq!(&*hud.zone.get(), &expected_zone);
        assert!(hud.campaign_version.load(Ordering::Acquire) > before_ver);
    }

    #[test]
    fn reset_campaign_resets_to_step_zero_even_with_saved_zone() {
        let mut i = inner();
        i.zone_id = Some("g2_1".into());
        i.current = 90;
        i.done.insert(i.route.steps[0].step.id.clone());
        i.done.insert(i.route.steps[1].step.id.clone());

        i.reset_campaign();
        assert_eq!(i.current, 0);
        assert!(i.done.is_empty());
        assert!(i.zone_id.is_none());
        assert!(!i.in_endgame);
    }

    #[test]
    fn entering_riverbank_from_act1_resets_to_step_one() {
        let mut i = inner();
        i.current = 4;
        for step in i.route.steps.iter().take(4) {
            i.done.insert(step.step.id.clone());
        }
        i.zone_id = Some("G1_2".into());

        i.on_zone("G1_1".into(), Some(1));
        assert_eq!(i.current, 0);
        assert!(i.done.is_empty());
        assert!(!i.in_endgame);
    }

    #[test]
    fn startup_recovery_resets_when_log_ends_on_riverbank() {
        let mut i = inner();
        i.current = 4;
        for step in i.route.steps.iter().take(4) {
            i.done.insert(step.step.id.clone());
        }
        let areas = vec!["G1_2".to_string(), "G1_1".to_string()];
        let last = ("G1_1".to_string(), Some(1));

        recover_campaign_from_log(&mut i, &areas, Some(&last));
        assert_eq!(i.current, 0);
        assert!(i.done.is_empty());
    }

    #[test]
    fn startup_recovery_lands_on_first_step_of_zone_not_last() {
        let mut i = inner();
        let areas = vec!["G1_1".to_string(), "G1_town".to_string(), "G1_2".to_string()];
        let last = ("G1_2".to_string(), Some(2));

        recover_campaign_from_log(&mut i, &areas, Some(&last));
        assert_eq!(i.current, 4);
        assert_eq!(i.done.len(), 4);
    }

    #[test]
    fn starting_play_on_the_riverbank_publishes_its_story_card() {
        let hud = Hud::default();
        let mut i = inner();
        let areas = vec!["G1_1".to_string()];
        let last = ("G1_1".to_string(), Some(1));

        recover_campaign_from_log(&mut i, &areas, Some(&last));
        publish(&hud, &mut i, "watching");

        assert_eq!(&*hud.lore_zone.get(), "The Riverbank");
        assert!(!hud.lore_place.get().is_empty());
        assert!(hud.lore_version.load(Ordering::Acquire) > 0);
    }

    #[test]
    fn grelwood_una_dialogue_completes_waypoint_and_summon_steps() {
        let mut i = inner();
        i.on_zone("G1_4".into(), Some(4));
        assert_eq!(i.step().unwrap().step.id, "poe2_a1_grelwood_1");

        assert!(i.on_client_msg(
            "Una: I'll wait here. The old magicks will protect me."
        ));
        assert!(i.done.contains("poe2_a1_grelwood_1"));
        assert!(i.done.contains("poe2_a1_grelwood_2"));
        assert_eq!(i.step().unwrap().step.id, "poe2_a1_grelwood_hut_1");
    }

    #[test]
    fn zone_transitions_auto_complete_exit_steps_and_prevent_backtracking() {
        let mut i = inner();
        i.on_zone("G1_4".into(), Some(4));
        i.on_client_msg("Una: I'll wait here. The old magicks will protect me.");
        // Walk directly from the Grelwood's optional step into The Grim Tangle.
        i.on_zone("G1_6".into(), Some(6));
        assert!(i.done.contains("poe2_a1_grelwood_3"));
        assert_eq!(i.step().unwrap().step.id, "poe2_a1_grimtangle_1");

        // Returning to The Grelwood continues forward to the Red Vale entrance. It must
        // not fall back to the optional hut the playthrough already walked past: that
        // backwards jump is what put a finished quest back on the HUD.
        i.on_zone("G1_4".into(), Some(4));
        assert_eq!(i.step().unwrap().step.id, "poe2_a1_grelwood_redvale_1");
        assert!(
            !i.done.contains("poe2_a1_grelwood_redvale_1"),
            "the entrance step is still open; it is the next thing to do"
        );
    }

    /// The reported bug, end to end: The Red Vale is reached from The Grelwood, and coming
    /// back into The Grim Tangle used to snap the cursor back to "Enter The Red Vale" —
    /// a step the player had just completed — because the tracker searched for the open
    /// step nearest the cursor instead of the next one ahead.
    #[test]
    fn coming_back_from_the_red_vale_never_reopens_the_entrance_step() {
        let mut i = inner();
        i.on_zone("G1_4".into(), Some(4));
        // Walk the Grelwood errands up to the Red Vale entrance.
        let mut guard = 0;
        while i.step().unwrap().step.id != "poe2_a1_grelwood_redvale_1" {
            i.next();
            guard += 1;
            assert!(guard <= i.route.len(), "the route must contain the Red Vale entrance");
        }
        let entrance = i.current;

        // Enter The Red Vale from The Grelwood: the entrance step is met by being there.
        i.on_zone("G1_5".into(), Some(5));
        assert!(i.done.contains("poe2_a1_grelwood_redvale_1"));
        assert_eq!(i.step().unwrap().step.zone_id.as_deref(), Some("g1_5"));
        assert!(i.current > entrance);

        // Back into The Grim Tangle: the next thing to do is ahead in the route, never the
        // Red Vale entrance that was just completed.
        i.on_zone("G1_6".into(), Some(6));
        assert_ne!(
            i.step().unwrap().step.id,
            "poe2_a1_grelwood_redvale_1",
            "the completed entrance step must not come back"
        );
        assert!(i.current > entrance);
        assert_eq!(i.step().unwrap().step.zone_id.as_deref(), Some("g1_6"));
    }

    /// The exact HUD the report showed: the player is back in The Grim Tangle after the
    /// Red Vale, and the card must describe that zone's next errand, not "Enter The Red
    /// Vale" at "3 of 3".
    #[test]
    fn the_reported_screenshot_state_is_gone() {
        let hud = Hud::default();
        let mut i = inner();
        i.on_zone("G1_4".into(), Some(4));
        let mut guard = 0;
        while i.step().unwrap().step.id != "poe2_a1_grelwood_redvale_1" {
            i.next();
            guard += 1;
            assert!(guard <= i.route.len(), "the route must contain the Red Vale entrance");
        }
        i.on_zone("G1_5".into(), Some(5));
        i.on_zone("G1_6".into(), Some(6));
        publish(&hud, &mut i, "watching");

        assert_eq!(&*hud.zone.get(), "The Grim Tangle");
        assert_ne!(&*hud.action.get(), "Enter The Red Vale");
        assert_eq!(i.step().unwrap().step.zone_id.as_deref(), Some("g1_6"));
        assert!(!i.done.contains(&i.step().unwrap().step.id));
    }

    /// Startup after the reported session: the log ends in The Grim Tangle, with the Red
    /// Vale visited earlier. Recovery must not open on the completed entrance step.
    #[test]
    fn startup_in_the_grim_tangle_does_not_resume_on_a_completed_step() {
        let hud = Hud::default();
        let mut i = inner();
        let areas: Vec<String> = [
            "G1_1", "G1_town", "G1_2", "G1_3", "G1_town", "G1_2", "G1_4", "G1_6", "G1_4", "G1_5",
            "G1_6",
        ]
        .iter()
        .map(|zone| zone.to_string())
        .collect();
        let last = ("G1_6".to_string(), Some(6));
        assert_eq!(recover_campaign_from_log(&mut i, &areas, Some(&last)), 0);
        publish(&hud, &mut i, "watching");

        let step = i.step().expect("the route has steps");
        assert!(!i.done.contains(&step.step.id), "the card opened on finished work");
        assert_eq!(step.step.zone_id.as_deref(), Some("g1_6"));
        assert_ne!(&*hud.action.get(), "Enter The Red Vale");
    }

    /// A vendor trip is not progress. Entering a town mid-zone must not race the itinerary
    /// forward to the town errands that belong to a later visit.
    #[test]
    fn a_vendor_trip_into_town_does_not_advance_the_itinerary() {
        let mut i = inner();
        i.on_zone("G1_2".into(), Some(2));
        // Walk past the Clearfell optional to the first required errand.
        let mut guard = 0;
        while i.step().unwrap().step.kind == "optional" {
            i.next();
            guard += 1;
            assert!(guard <= i.route.len(), "the route must contain a required Clearfell step");
        }
        let before = i.current;
        let before_id = i.step().unwrap().step.id.clone();

        i.on_zone("G1_town".into(), Some(1));
        assert_eq!(i.current, before);
        assert_eq!(i.step().unwrap().step.id, before_id);
        assert!(!i.in_endgame);
    }

    /// Arriving in a zone meets every earlier "go to it" step, even when the log missed
    /// the transition that the itinerary models (login, alt-tab, a portal chain).
    #[test]
    fn arriving_in_a_zone_settles_an_earlier_entrance_step() {
        let mut i = inner();
        i.on_zone("G1_4".into(), Some(4));
        // Put the cursor on the Red Vale entrance without walking the simulated log.
        let entrance = i
            .route
            .steps
            .iter()
            .position(|s| s.step.id == "poe2_a1_grelwood_redvale_1")
            .unwrap();
        i.current = entrance;
        assert!(!i.done.contains("poe2_a1_grelwood_redvale_1"));

        // The enter step was never processed from the Grelwood, but the player is in the
        // zone it leads to: the step's objective is met.
        i.on_zone("G1_5".into(), Some(5));
        assert!(i.done.contains("poe2_a1_grelwood_redvale_1"));
    }

    /// An act transition lands in a town with no portal step in the previous act; the
    /// next act's town is the plan's own next stop, so the tracker follows it.
    #[test]
    fn entering_the_next_acts_town_follows_the_act_transition() {
        let mut i = inner();
        let first_act4_town = i
            .route
            .steps
            .iter()
            .position(|s| s.act_number == 4 && s.step.zone_id.as_deref() == Some("g4_town"))
            .expect("act 4 starts in Kingsmarch");
        i.jump_to_step(first_act4_town - 1);
        i.zone_id = Some("g3_town".into());

        i.on_zone("G4_town".into(), Some(47));
        assert_eq!(i.current, first_act4_town);
        assert_eq!(i.step().unwrap().step.zone_id.as_deref(), Some("g4_town"));
    }

    /// A generic reward line fires on every quest in every visit of the same town. It may
    /// settle the visit the player is in, never a later visit's step.
    #[test]
    fn a_reward_cue_cannot_tick_a_step_from_a_later_visit_of_the_same_town() {
        let mut i = inner();
        i.on_zone("G1_town".into(), Some(1));
        assert_eq!(i.step().unwrap().step.id, "poe2_a1_town1_1");
        let later_town_step = "poe2_a1_town5_1";
        assert!(!i.done.contains(later_town_step));

        i.on_client_msg(": You have received 2 Passive Skill Points.");
        assert!(
            !i.done.contains(later_town_step),
            "the first visit must not tick a step from the fifth"
        );
    }

    /// Waypoints travel between acts. A player who goes back to Act 1 mid-run is farming
    /// or shopping, not rolling a new character, and must not lose the route.
    #[test]
    fn waypointing_back_to_act_one_does_not_wipe_progress() {
        let mut i = inner();
        let act3_start = i.route.act_starts()[2].2;
        i.jump_to_step(act3_start + 5);
        let before_current = i.current;
        for flat in i.route.steps.iter().take(before_current) {
            i.done.insert(flat.step.id.clone());
        }
        let before_done = i.done.len();

        i.on_zone("G1_4".into(), Some(4));
        assert_eq!(i.current, before_current, "the cursor must not jump back to Act 1");
        assert_eq!(i.done.len(), before_done, "a revisit must not clear progress");
        assert!(!i.zone_id.as_deref().unwrap_or("").is_empty());
    }

    /// The same trip in the log must not be read as a second character on startup.
    #[test]
    fn a_waypoint_trip_back_to_act_one_is_not_a_new_run() {
        let areas: Vec<String> = [
            "G1_1", "G1_town", "G1_2", "G1_4", "G1_6", "G2_1", "G3_1", "G4_town", "G1_town",
        ]
        .iter()
        .map(|zone| zone.to_string())
        .collect();
        assert_eq!(find_run_start(&route(), &areas), 0);
    }

    /// Zone aliases (`G2_3a` is the blocked stage of `G2_3`) must settle the step that
    /// sent the player there, even though the ids differ.
    #[test]
    fn a_zone_alias_settles_the_step_that_led_there() {
        let mut i = inner();
        let waypoint = i
            .route
            .steps
            .iter()
            .position(|s| s.step.id == "poe2_a2_town2_2")
            .expect("the Halani Gates waypoint step exists");
        i.current = waypoint;
        i.zone_id = Some("g2_town".into());

        i.on_zone("G2_3a".into(), Some(20));
        assert!(
            i.done.contains("poe2_a2_town2_2"),
            "standing in G2_3a meets the step whose next zone is G2_3"
        );
    }

    /// The Mysterious Shade asks Una to clear the roots that block the Cemetery; the cue
    /// belongs to the Grim Tangle's own step, not to the Grelwood's rune errand. Players
    /// meet the roots on the way down from the waypoint, so the cue points at a step a
    /// visit ahead of the cursor — unique dialogue is allowed to do that.
    #[test]
    fn una_clearing_the_roots_ticks_the_grim_tangle_step() {
        let mut i = inner();
        let waypoint = i
            .route
            .steps
            .iter()
            .position(|s| s.step.id == "poe2_a1_grimtangle_1")
            .expect("the Grim Tangle waypoint exists");
        i.jump_to_step(waypoint);
        i.zone_id = Some("g1_6".into());
        i.area_level = Some(6);

        assert!(i.on_client_msg(
            "Una: If the fey spirits are still watching, I believe they will help us. Please wait a moment."
        ));
        assert!(i.done.contains("poe2_a1_grimtangle_una_1"));
        assert!(!i.done.contains("poe2_a1_grelwood_4"), "the Grelwood rune errand is a different quest");
    }

    /// A renamed route row keeps the tick a saved run already earned.
    #[test]
    fn a_renamed_step_keeps_its_tick() {
        let done: HashSet<String> = ["poe2_a1_grimtangle_3".to_string()]
            .into_iter()
            .map(migrate_step_id)
            .collect();
        assert!(done.contains("poe2_a1_grelwood_redvale_1"));
    }

    /// A cue logged in the area the previous character logged out in belongs to that
    /// character, not to the new run that starts right after it.
    #[test]
    fn cues_from_the_previous_characters_last_area_are_not_replayed() {
        let cues = vec![
            (2usize, "G1_2".to_string(), "old character".to_string()),
            (3usize, "G1_1".to_string(), "new character".to_string()),
        ];
        let kept: Vec<(String, String)> = cues_after_run_start(cues, 2).collect();
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].0, "G1_1");
        assert_eq!(kept[0].1, "new character");
    }

    /// The whole Act 1 road, as the zone log reports it, including the detour that
    /// reproduced the report: the card must never describe a completed step, and the
    /// cursor must never walk backwards.
    #[test]
    fn walking_act_one_never_shows_a_finished_step_or_moves_backwards() {
        let mut i = inner();
        let road = [
            ("G1_1", 1u32),
            ("G1_town", 1),
            ("G1_2", 2),
            ("G1_3", 3),
            ("G1_town", 1),
            ("G1_2", 2),
            ("G1_4", 4),
            ("G1_6", 5),
            ("G1_4", 4),
            ("G1_5", 5),
            ("G1_6", 6), // back into the tangle after the vale: the reported case
            ("G1_4", 4),
            ("G1_5", 5),
            ("G1_town", 1),
            ("G1_4", 4),
            ("G1_town", 1),
            ("G1_6", 6),
            ("G1_7", 7),
        ];
        let mut highest = 0usize;
        for (zone, level) in road {
            i.on_zone(zone.to_string(), Some(level));
            let step = i.step().expect("the route has steps");
            assert!(
                !i.done.contains(&step.step.id),
                "{} said {:?} after entering {zone}",
                step.step.id,
                step.step.description
            );
            assert!(
                i.current >= highest,
                "entering {zone} moved the cursor backwards from {highest} to {}",
                i.current
            );
            highest = i.current;
        }
    }

    #[test]
    fn alternate_poe2_zone_ids_and_act4_hideout_resolve_to_campaign_steps() {
        let mut i = inner();
        // Blocked Halani Gates first, then open Halani Gates skips gates1 steps.
        i.on_zone("G2_3a".into(), Some(20));
        assert_eq!(i.step().unwrap().step.id, "poe2_a2_gates1_1");
        i.on_zone("G2_3".into(), Some(20));
        assert_eq!(i.step().unwrap().step.id, "poe2_a2_gates2_1");

        // Trial of the Sekhemas outer hub completes town4_2 without triggering endgame.
        i.jump_to_step(
            i.route
                .steps
                .iter()
                .position(|s| s.step.id == "poe2_a2_town4_2")
                .unwrap(),
        );
        i.on_zone("G2_13".into(), Some(22));
        assert!(!i.in_endgame);
        assert!(i.done.contains("poe2_a2_town4_2"));

        // Merged Dreadnought (`G2_12`) and Temple of Chaos Airlock (`G3_10_Airlock`).
        i.on_zone("G2_12".into(), Some(31));
        assert_eq!(i.step().unwrap().step.id, "poe2_a2_vanguard_1");
        i.on_zone("G3_10_Airlock".into(), Some(38));
        assert_eq!(i.step().unwrap().step.id, "poe2_a3_temple_1");

        // Act 4 Shoreline Hideout stays in campaign instead of pausing as endgame.
        i.jump_to_step(
            i.route
                .steps
                .iter()
                .position(|s| s.step.id == "poe2_a4_town_hideout_1")
                .unwrap(),
        );
        i.on_zone("HideoutShoreline".into(), Some(65));
        assert!(!i.in_endgame);
        assert_eq!(i.step().unwrap().step.id, "poe2_a4_shoreline_hideout_1");
    }

    /// Once cleared, that same area is the player's hideout and must pause like any
    /// other hideout instead of pinning the Act 4 quest to the HUD forever.
    #[test]
    fn the_unlocked_shoreline_hideout_pauses_the_campaign_card() {
        let mut i = inner();
        let shoreline = i
            .route
            .steps
            .iter()
            .position(|s| s.step.id == "poe2_a4_shoreline_hideout_1")
            .expect("the route has the Shoreline Hideout step");
        i.current = shoreline;
        i.done.insert("poe2_a4_shoreline_hideout_1".into());
        i.zone_id = Some("HideoutShoreline".into());
        i.area_level = Some(65);

        i.on_zone("HideoutShoreline".into(), Some(66));
        assert!(i.in_endgame);
        assert_eq!(i.current, shoreline, "the route cursor is left alone");
    }

    #[test]
    fn new_run_recovery_returning_to_town_keeps_furthest_act1_progress() {
        let mut i = inner();
        let areas = vec![
            "G3_17".to_string(),
            "G1_1".to_string(),
            "G1_town".to_string(),
            "G1_2".to_string(),
            "G1_4".to_string(),
            "G1_town".to_string(),
        ];
        let last = ("G1_town".to_string(), Some(1));
        let run_start = recover_campaign_from_log(&mut i, &areas, Some(&last));
        assert_eq!(run_start, 1);
        // Recovery must keep the whole new run, not reset back to the first town visit.
        // The furthest area the log proves is The Grelwood, so the cursor is at (or past)
        // its first step.
        let grelwood = i
            .route
            .steps
            .iter()
            .position(|s| s.step.id == "poe2_a1_grelwood_1")
            .expect("the route knows the Grelwood");
        assert!(
            i.current >= grelwood,
            "returning to town in a new run must not reset back to step 3 (got {})",
            i.current + 1
        );
    }

    #[test]
    fn lobby_hides_stale_quest_overlay_and_resumes_when_entering_area() {
        let hud = Hud::default();
        let mut i = inner();
        i.on_zone("G2_1".into(), Some(16));
        publish(&hud, &mut i, "watching");
        assert!(hud.overlay_enabled());
        let saved_zone = i.zone_id.clone().unwrap();

        // Exiting to Character Select pauses the overlay instead of showing old quest text.
        assert!(i.on_lobby());
        publish(&hud, &mut i, "watching");
        assert!(!hud.overlay_enabled());
        assert_eq!(&*hud.act.get(), "CHARACTER SELECT");

        // Picking the same character back into `G2_1` restores the HUD cleanly.
        i.on_zone(saved_zone, Some(16));
        publish(&hud, &mut i, "watching");
        assert!(!i.in_lobby);
        assert!(hud.overlay_enabled());

        // Switching via Character Select to an Act 1 field character resets Act 2 progress.
        assert!(i.on_lobby());
        i.on_zone("G1_4".into(), Some(4));
        assert_eq!(i.step().unwrap().act_number, 1);
        assert_eq!(i.step().unwrap().step.id, "poe2_a1_grelwood_1");
    }
}

struct CueRule {
    zone: &'static str,
    patterns: &'static [&'static str],
    steps: &'static [&'static str],
}

const CUE_RULES: &[CueRule] = &[
    CueRule { zone: "g1_1", patterns: &["Mortimer: Well done!"], steps: &["poe2_a1_riverbank_1"] },
    CueRule {
        zone: "g1_2",
        patterns: &["has received +10% to [Resistances|Cold Resistance]"],
        steps: &["poe2_a1_clearfell_2"],
    },
    CueRule {
        zone: "g1_4",
        patterns: &[
            "Una: What happened here",
            "Una: I'll wait here. The old magicks will protect me.",
        ],
        steps: &["poe2_a1_grelwood_1", "poe2_a1_grelwood_2"],
    },
    CueRule {
        zone: "g1_4",
        patterns: &["Una: The old magicks still thrive! The way is open."],
        steps: &["poe2_a1_grelwood_4"],
    },
    // The Mysterious Shade: Una is summoned in the Grim Tangle and clears the roots that
    // block the way to the Cemetery. This used to be mapped onto the Grelwood's rune
    // step, which is a different quest in a different zone.
    CueRule {
        zone: "g1_6",
        patterns: &["Una: If the fey spirits are still watching"],
        steps: &["poe2_a1_grimtangle_una_1"],
    },
    CueRule { zone: "g1_11", patterns: &["Delwyn: "], steps: &["poe2_a1_hunting_1"] },
    CueRule {
        zone: "g1_11",
        patterns: &["You have received 2 Passive Skill Points"],
        steps: &["poe2_a1_hunting_2"],
    },
    CueRule {
        zone: "g1_12",
        patterns: &["has received +30 to [Spirit|Spirit]"],
        steps: &["poe2_a1_freythorn_2"],
    },
    CueRule {
        zone: "g1_15",
        patterns: &["has received +20 to maximum Life"],
        steps: &["poe2_a1_manor_1"],
    },
    CueRule {
        zone: "g1_town",
        patterns: &["You have received 2 Passive Skill Points"],
        steps: &["poe2_a1_town5_1"],
    },
    CueRule {
        zone: "g2_3",
        patterns: &["Sekhema Asala: Hold them back while I open the gate!"],
        steps: &["poe2_a2_gates2_1", "poe2_a2_gates2_2"],
    },
    CueRule {
        zone: "g2_3",
        patterns: &["Sekhema Asala: Advance with me! There are two more gates we must open!"],
        steps: &["poe2_a2_gates2_3"],
    },
    CueRule {
        zone: "g2_4_1",
        patterns: &["You have received 2 Passive Skill Points"],
        steps: &["poe2_a2_keth_2"],
    },
    CueRule {
        zone: "g2_4_3",
        patterns: &["The Water Goddess: At last... death... Thank you..."],
        steps: &["poe2_a2_heart_1", "poe2_a2_heart_2", "poe2_a2_heart_3"],
    },
    CueRule {
        zone: "g2_6",
        patterns: &[
            "has received +1 [Charm] Slot",
            "increased [Charm] Effect Duration",
            "increased [Charm] Charges gained",
        ],
        steps: &["poe2_a2_valley_2"],
    },
    CueRule {
        zone: "g2_9_2",
        patterns: &["has received +10% to [Resistances|Lightning Resistance]"],
        steps: &["poe2_a2_spires_2"],
    },
    CueRule {
        zone: "g2_town",
        patterns: &["You have received 2 Passive Skill Points"],
        steps: &["poe2_a2_town9_1"],
    },
    CueRule {
        zone: "g3_3",
        patterns: &["You have received 2 Passive Skill Points"],
        steps: &["poe2_a3_ruins_2"],
    },
    CueRule {
        zone: "g3_6_1",
        patterns: &["has received +10% to [Resistances|Fire Resistance]"],
        steps: &["poe2_a3_machinarium_5"],
    },
    CueRule {
        zone: "g3_7",
        patterns: &["has received +30 to [Spirit|Spirit]"],
        steps: &["poe2_a3_bog_2"],
    },
    CueRule {
        zone: "g3_12",
        patterns: &["Alva: The apex - it's opening! Goodness me!"],
        steps: &["poe2_a3_kopec_1", "poe2_a3_kopec_2"],
    },
    CueRule {
        zone: "g3_16",
        patterns: &["You have received 2 Passive Skill Points"],
        steps: &["poe2_a3_aggorat_3"],
    },
    CueRule {
        zone: "HideoutShoreline",
        patterns: &["Ange: Look at this! Isn't it wonderful!"],
        steps: &["poe2_a4_shoreline_hideout_1"],
    },
    CueRule {
        zone: "g4_1_2",
        patterns: &["The Hooded One: This is the final piece. We have succeeded."],
        steps: &["poe2_a4_warrens_1"],
    },
    CueRule {
        zone: "g4_4_1",
        patterns: &["has received 5% increased maximum Mana"],
        steps: &["poe2_a4_hinekora_2"],
    },
    CueRule {
        zone: "g4_4_2",
        patterns: &[
            "has received +5 to [Dexterity|Dexterity]",
            "has received +5 to [Intelligence|Intelligence]",
            "has received +5 to [Strength|Strength]",
            "has received +5% to [Resistances|",
        ],
        steps: &["poe2_a4_halls_2"],
    },
    CueRule {
        zone: "g4_4_2",
        patterns: &["Yama The White: Ahhh! Okay, okay. Yama sees you. You are worthy."],
        steps: &["poe2_a4_halls_3"],
    },
    CueRule {
        zone: "g4_4_3",
        patterns: &["You have received 2 Passive Skill Points"],
        steps: &["poe2_a4_trial_1"],
    },
    CueRule {
        zone: "g4_5_1",
        patterns: &[
            "Life Recovery from [Flask|Flasks]",
            "Mana Recovery from [Flask|Flasks]",
        ],
        steps: &["poe2_a4_prison_return_2"],
    },
    CueRule {
        zone: "p1_2",
        patterns: &["Una: It worked! They will guide you."],
        steps: &["poe2_a5_serle_1", "poe2_a5_serle_2"],
    },
    CueRule {
        zone: "p1_5",
        patterns: &["You have received 2 Passive Skill Points"],
        steps: &["poe2_a5_wolvenhold_1"],
    },
    CueRule {
        zone: "p2_1",
        patterns: &["has received 5% increased maximum Life"],
        steps: &["poe2_a6_crossing_2"],
    },
    CueRule {
        zone: "p2_6",
        patterns: &[
            "has received +5% to all [ElementalDamage|Elemental]",
            "increased [CooldownRecovery|Cooldown Recovery Rate]",
        ],
        steps: &["poe2_a6_qimah_1"],
    },
    CueRule {
        zone: "p2_town",
        patterns: &["You have received 2 Passive Skill Points"],
        steps: &["poe2_a6_town2_1"],
    },
    CueRule {
        zone: "p3_2",
        patterns: &[
            "has received +40 to [Spirit|Spirit]",
            "Lythara, The Wayward Spear: Argh... was I...?",
        ],
        steps: &["poe2_a7_village_2"],
    },
    CueRule {
        zone: "p3_5",
        patterns: &["Elder Madox: The Winter Owl has heard your name."],
        steps: &["poe2_a7_peaks_1"],
    },
    CueRule {
        zone: "p3_town",
        patterns: &["You have received 2 Passive Skill Points"],
        steps: &["poe2_a7_town2_1"],
    },
];

/// Campaign step IDs proven completed by an observed non-chat `Client.txt` line.
///
/// Path of Exile 2 doesn't write waypoint-activation or quest-step lines directly,
/// so we match exact NPC milestones and permanent-reward lines inside the active zone.
/// The second value says whether the matched line is NPC dialogue: dialogue is one event
/// and may name a step outside the current visit, while reward lines repeat every visit
/// and must stay scoped to the visit the player is in.
fn cue_step_ids(zone_id: &str, msg: &str) -> (&'static [&'static str], bool) {
    let canonical = canonical_zone_id(zone_id);
    for rule in CUE_RULES {
        if (zone_id.eq_ignore_ascii_case(rule.zone) || canonical.eq_ignore_ascii_case(rule.zone))
            && let Some(pattern) = rule.patterns.iter().find(|p| msg.contains(*p))
        {
            return (rule.steps, pattern.contains(": "));
        }
    }
    (&[], false)
}
