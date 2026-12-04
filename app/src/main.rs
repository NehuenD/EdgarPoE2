//! Edgar — Path of Exile 2 desktop companion and overlay.
//!
//! M0/M1: app shell, per-display click-through overlay, global hotkeys and the
//! campaign tracker driven by the game's `Client.txt`.

// A GUI app must not open a console: debug builds keep one for the eprintln diagnostics,
// the shipped binary gets none. Without this every double-click showed a black window.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod builders;
mod build;
mod buildinfo;
mod capture;
mod build_page;
mod clientlog;
mod crafting;
mod crafting_page;
mod config;
mod diagnostics;
mod diagnostics_page;
mod economy;
mod economy_page;
mod engine;
mod features;
mod filter;
mod filter_page;
mod guides;
mod guides_page;
mod hotkeys;
mod http;
mod instilling;
mod itemtext;
mod keyboard;
mod log;
mod lore;
mod mascot;
mod notes;
mod ocr;
mod paths;
mod platform;
mod regex;
mod route;
mod scanner;
mod state_store;
mod instance;
mod overlay_layout;
mod panic_report;
mod scanner_page;
mod settings_page;
mod liquids_page;
mod souls;
mod souls_page;
mod speedrun;
mod tray;
mod tree;
mod tree_page;
mod ui;
mod wheel;
mod whiteboard;
mod win32;

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rune::{AppSpec, Cx, El, WindowHandle, WindowOptions, WindowSpec, WindowsWindowOptions};

use app::{Mode, Page, State};
use config::Settings;
use engine::Hud;
use hotkeys::{Action, Bind};

static HEADLESS: AtomicBool = AtomicBool::new(false);

/// Where the overlay dock waits while Path of Exile 2 is not focused. Far outside the
/// virtual desktop, so neither the card nor its click area is reachable there.
const PARKED_OFFSCREEN: i32 = -32_000;


fn is_headless_args() -> bool {
    std::env::args().any(|a| {
        matches!(
            a.as_str(),
            "--snap" | "--trace" | "--tree" | "--frames" | "--strip" | "--script" | "--list-scenes"
                | "--list-windows"
        )
    })
}

fn view(s: &State, cx: &mut Cx<State>) -> El {
    match s.mode {
        Mode::Controls => app::controls_view(s, cx),
        Mode::TreeWindow => app::tree_window_view(s, cx),
        Mode::Overlay => app::overlay_view(s, cx),
        Mode::RegexOverlay => app::regex_overlay_view(s, cx),
        Mode::Notes => app::notes_view(s, cx),
        Mode::Speedrun => app::speedrun_view(s, cx),
        Mode::Whiteboard => app::whiteboard_view(s, cx),
        Mode::Wheel => wheel::view(s, cx),
        Mode::Keyboard => keyboard::view(s, cx),
        Mode::Item => app::item_view(s, cx),
        Mode::ScanOverlay => app::scan_overlay_view(s, cx),
        Mode::HudComposite => app::hud_composite_view(s, cx),
        Mode::ClassPicker => wheel::class_picker_view(s, cx),
        Mode::Dock => app::dock_view(s, cx),
    }
}

/// `AppSpec::init` cannot capture, and is unused once `WindowSpec::state` supplies
/// the real state; this keeps the type system happy.
fn placeholder_state() -> State {
    let (tx, rx) = mpsc::sync_channel(engine::CMD_BACKLOG);
    std::mem::forget(rx);
    State::new(
        Mode::Controls,
        Hud::default(),
        tx,
        Settings::default(),
        Arc::new(Mutex::new(Vec::new())),
        Arc::new(AtomicUsize::new(0)),
        Arc::new(AtomicUsize::new(0)),
    )
}

fn spec(title: &'static str, size: (f32, f32)) -> AppSpec<State> {
    AppSpec {
        poll: Some(app::poll),
        // Below this the two-column pages stop being readable; the window is a desktop
        // tool beside a game, not a phone layout. Only the control window is affected.
        min_size: (title == "Edgar").then_some((1000.0, 660.0)),
        // Named states for headless snapshots: `--scene overlay` renders the HUD
        // view, `--scene regex` the preset page.
        scenes: &[
            ("overlay", |s: &mut State| {
                s.mode = Mode::Overlay;
                // The HUD itself is seeded by `engine::publish_preview` at step 1:
                // "Kill The Bloated Miller" with its reward and the next step, which is
                // the shape the overlay is designed around.
            }),
            ("lore", |s: &mut State| {
                s.mode = Mode::Overlay;
                s.visible = true;
                // The preview seeded the Riverbank card already; hold it open long
                // enough for a deterministic headless capture.
                s.lore_version_seen = s.hud.lore_version.load(Ordering::Relaxed);
                s.lore_epoch = 1;
                s.lore_until = Some(Instant::now() + Duration::from_secs(60));
                // Headless has no game window; stand one in at the captured frame's size so
                // the card anchors to a window corner instead of the (larger) desktop one.
                s.hud
                    .set_game_rect(Some((0.0, 0.0, 1120.0, 780.0)));
            }),
            ("lore-folded", |s: &mut State| {
                // The card has just timed out: what is left is the folded reminder that
                // hangs under the campaign HUD, which is what the capture has to show.
                s.mode = Mode::Overlay;
                s.visible = true;
                s.lore_version_seen = s.hud.lore_version.load(Ordering::Relaxed);
                s.lore_epoch = 1;
                s.lore_until = None;
                s.lore_sliver_until = Some(Instant::now() + Duration::from_secs(30));
                s.hud
                    .set_game_rect(Some((0.0, 0.0, 1120.0, 780.0)));
            }),
            ("regex", |s: &mut State| {
                s.open_page(app::Page::Regex);
                s.search_mode = app::SearchMode::Saved;
            }),
            ("regex-filters", |s: &mut State| {
                s.open_page(app::Page::Regex);
                s.search_mode = app::SearchMode::Saved;
                s.regex_filter = crate::regex::RegexFilter::Movement;
            }),
            // Same page with the one-shot confirmation lit, for snapshotting the feedback.
            ("feedback", |s: &mut State| {
                s.open_page(app::Page::Regex);
                s.feedback_gen = 1;
                s.last_action = "Copied: 30% i.+mov|25% i.+mov|20% i.+mov".into();
            }),
            ("builders", |s: &mut State| {
                s.open_page(app::Page::Regex);
                s.search_mode = app::SearchMode::Builder;
            }),
            ("notes", |s: &mut State| {
                s.mode = Mode::Notes;
                s.hud.notes_enabled.store(true, Ordering::Relaxed);
                s.visible = true;
                // Sample text for the snapshot. `notes_saved` is set to match so the
                // scene is not "dirty" and cannot autosave over a real note.
                let sample = "Act 1 checklist
- Mud Burrow: skill point
- Clearfell: waypoint

Trade note: 3 exalted for the ring";
                s.notes.text = sample.to_string();
                s.notes_saved = sample.to_string();
            }),
            ("speedrun", |s: &mut State| {
                s.mode = Mode::Speedrun;
                s.hud.speedrun_enabled.store(true, Ordering::Relaxed);
                s.visible = true;
            }),
            ("macros", |s: &mut State| s.open_page(app::Page::Macros)),
            ("tree", |s: &mut State| s.open_page(app::Page::Tree)),
            // A genuine plan on the real tree: class, ascendancy, five real
            // passives allocated out of the Witch start, zoomed to the cluster.
            ("tree-plan", |s: &mut State| {
                s.open_page(app::Page::Tree);
                let t = crate::tree::tree();
                let class = t
                    .classes
                    .iter()
                    .position(|c| c.name == "Witch")
                    .unwrap_or(0);
                let asc = t.classes[class].ascendancies.first().map(|&a| a as usize);
                let start = t.classes[class].start;
                // Walk outward from the start, allocating a real path of
                // passives, exactly as the game's adjacency rule allows.
                let mut frontier: Vec<u32> = t.neighbours[&start].clone();
                let mut allocated = std::collections::HashSet::new();
                let mut taken = 0;
                while taken < 12 && !frontier.is_empty() {
                    let hash = frontier.remove(0);
                    let Some(n) = t.node(hash) else { continue };
                    if n.kind == crate::tree::NodeKind::Start || n.branch.is_some() {
                        continue;
                    }
                    if allocated.insert(hash) {
                        taken += 1;
                        if let Some(next) = t.neighbours.get(&hash) {
                            frontier.extend(next.iter().copied());
                        }
                    }
                }
                // Select a real allocated notable if the walk found one, else
                // the walk's first passive, so the inspector shows node detail.
                s.tree_selected = allocated
                    .iter()
                    .copied()
                    .find(|&h| t.node(h).is_some_and(|n| n.kind == crate::tree::NodeKind::Notable))
                    .or_else(|| allocated.iter().copied().next());
                crate::tree::plan_with(|p| {
                    p.class = class;
                    p.ascendancy = asc;
                    p.allocated = allocated;
                    p.level = 92;
                });
                let profile = crate::tree_page::Profile::Embedded;
                s.tree_zoom = 9.0;
                let (cw, ch) = profile.canvas();
                let r = crate::tree_page::ref_of_node(profile, start);
                s.tree_pan = (cw / 2.0 - s.tree_zoom * r[0], ch / 2.0 - s.tree_zoom * r[1]);
            }),
            // The dedicated tree window's view, on the primary window's state.
            ("tree-window", |s: &mut State| {
                s.mode = Mode::TreeWindow;
            }),
            // The ascendancy cluster region: every ascendancy is laid out in
            // the same central area, so this is where overlap shows.
            ("tree-asc", |s: &mut State| {
                s.open_page(app::Page::Tree);
                let t = crate::tree::tree();
                let class = t.classes.iter().position(|c| c.name == "Witch").unwrap_or(0);
                let asc = t
                    .ascendancies
                    .iter()
                    .position(|a| a.name == "Infernalist")
                    .unwrap_or(0);
                crate::tree::plan_with(|p| {
                    p.class = class;
                    p.ascendancy = Some(asc);
                    crate::tree::prune_allocations(p);
                    p.level = 92;
                });
                // Centre on the cluster's own centroid.
                let cluster: Vec<_> = t
                    .nodes
                    .iter()
                    .filter(|n| n.branch == Some(asc as u16))
                    .collect();
                let (cx, cy) = cluster.iter().fold((0.0, 0.0), |(ax, ay), n| {
                    (ax + n.x / cluster.len() as f32, ay + n.y / cluster.len() as f32)
                });
                let profile = crate::tree_page::Profile::Embedded;
                s.tree_zoom = 10.0;
                s.tree_pan = crate::tree_page::pan_for_tree_point(profile, cx, cy, s.tree_zoom);
            }),
            ("tree-close", |s: &mut State| {
                s.open_page(app::Page::Tree);
                let t = crate::tree::tree();
                let target = t
                    .nodes
                    .iter()
                    .find(|n| n.name == "Zealot's Oath")
                    .map(|n| n.hash)
                    .unwrap_or(t.nodes[0].hash);
                let profile = crate::tree_page::Profile::Embedded;
                let (cw, ch) = profile.canvas();
                s.tree_zoom = 14.0;
                let r = crate::tree_page::ref_of_node(profile, target);
                s.tree_pan = (cw / 2.0 - s.tree_zoom * r[0], ch / 2.0 - s.tree_zoom * r[1]);
                s.tree_selected = Some(target);
            }),
            ("liquids", |s: &mut State| {
                s.open_page(app::Page::Liquids);
                // Mark a couple owned so the ladder shows both states.
                s.liquid_owned = vec!["Ire".into(), "Contempt".into()];
                crate::liquids_page::reload(s);
            }),
            ("souls", |s: &mut State| {
                s.open_page(app::Page::Souls);
                // Match against a real modifier's own text, as a live read would.
                if let Some(target) = crate::souls::mods()
                    .iter()
                    .find(|m| m.name == "Amanamu's" && m.text.contains("Fully Broken Armour"))
                {
                    s.souls_lines = vec![target.text.clone()];
                    let lines = [target.text.as_str()];
                    s.souls_matches = crate::souls::match_lines(&lines, 0.6, 3);
                    s.souls_status = "Read 1 line — 1 modifier matched".into();
                }
            }),
            ("scanner", |s: &mut State| {
                s.open_page(app::Page::Scanner);
                // Read a real region so the snapshot shows actual OCR output.
                s.scan_w.text = "800".into();
                s.scan_h.text = "300".into();
                crate::scanner_page::scan(s);
            }),
            ("settings", |s: &mut State| {
                s.open_page(app::Page::Settings);
                // Show the validation path: one typo and one duplicate.
                s.settings_edits[4].text = "Fnotakey".into();
                s.settings_edits[12].text = s.settings_edits[0].text.clone();
                s.settings = crate::settings_page::draft(&s.settings, &s.settings_edits);
            }),
            ("tree-build", |s: &mut State| {
                // A code whose node ids are real nodes in the bundled tree, so the
                // highlight is genuine rather than decorative.
                s.build_code.text =
                    include_str!("../tests/fixtures/pob-code-tree.txt").trim().to_string();
                crate::build_page::import(s);
                s.open_page(app::Page::Tree);
            }),
            ("build", |s: &mut State| {
                s.open_page(app::Page::Build);
                // Snapshot scene: import the fixture, then highlight real tree nodes so
                // the Tree page has something to show.
                s.build_code.text = include_str!("../tests/fixtures/pob-code.txt").trim().to_string();
                crate::build_page::import(s);
            }),
            ("guides", |s: &mut State| {
                s.open_page(app::Page::Guides);
                // Snapshot scene: rescan so the page reflects whatever is in the folder.
                crate::guides_page::run_rescan(s);
                if let Some(first) = s.guide_keys.iter().find(|g| g.language == crate::guides::Language::English) {
                    s.guide_selected = Some(first.key.clone());
                }
            }),
            ("craft", |s: &mut State| {
                s.open_page(app::Page::Craft);
                // Deterministic sample so the page is reviewable headlessly.
                if let Some(base) = crate::crafting::catalog().bases_of("Ring").first() {
                    s.craft_base = Some(base.id.clone());
                    let mut rng = crate::crafting::Rng::new(s.craft_seed);
                    s.craft_rolls = crate::crafting::simulate(
                        crate::crafting::catalog(),
                        base,
                        s.craft_ilvl,
                        s.craft_rarity,
                        3,
                        3,
                        &mut rng,
                    );
                    s.craft_status = format!("seed {}", s.craft_seed);
                }
            }),
            ("wheel", |s: &mut State| {
                s.mode = Mode::Wheel;
                s.hud.wheel_enabled.store(true, Ordering::Relaxed);
                s.visible = true;
            }),
            ("scan", |s: &mut State| {
                s.mode = Mode::ScanOverlay;
                s.hud.scan_enabled.store(true, Ordering::Relaxed);
                s.visible = true;
                // Real reading from this desktop, captured at snapshot time.
                // Decoded offers first: that is what the panel is for.
                if let Some(target) = crate::souls::mods()
                    .iter()
                    .find(|m| m.name == "Amanamu's" && m.text.contains("Fully Broken Armour"))
                {
                    s.hud.scan_matched[0].set(format!(
                        "{} — {} (rolls {})",
                        target.name,
                        target.text,
                        target.range().unwrap_or_default()
                    ));
                }
                s.hud.scan_line[0].set("Path of Exile 2");
                s.hud.scan_line[1].set("+25% to Cold Resistance");
                s.hud.scan_line[2].set("+40 to maximum Life");
                s.hud.scan_line[3].set("Adds 12 to 24 Fire Damage");
                s.hud.scan_footer.set("4 lines");
            }),
            ("item", |s: &mut State| {
                s.mode = Mode::Item;
                s.hud.item_enabled.store(true, Ordering::Relaxed);
                s.visible = true;
                // Sample item so the panel is reviewable headlessly.
                if let Some(parsed) = crate::itemtext::parse(
                    "Item Class: Rings\nRarity: Rare\nDoom Circle\nSapphire Ring\n--------\nRequirements:\nLevel: 65\n--------\nItem Level: 80\n--------\n+25% to Cold Resistance\n--------\n+15 to Dexterity\n+40 to maximum Life\n--------\nCorrupted\n",
                ) {
                    if let Ok(mut guard) = s.hud.last_item.lock() {
                        *guard = Some(parsed);
                    }
                }
                s.hud.item_title.set("Doom Circle — Sapphire Ring");
                s.hud.item_facts.set("Rare · Rings · iLvl 80 · Corrupted");
                s.hud.item_body.set(
                    "+25% to Cold Resistance   ·   +15 to Dexterity   ·   +40 to maximum Life",
                );
            }),
            ("hud-composite", |s: &mut State| {
                s.mode = Mode::HudComposite;
                s.visible = true;
                s.hud.enabled.store(true, Ordering::Relaxed);
                s.hud.regex_enabled.store(true, Ordering::Relaxed);
                // The composite draws only while the game is focused; the headless run has
                // no game to focus, so the scene stands in for it.
                s.hud.game_focused.store(true, Ordering::Relaxed);
                s.lore_version_seen = s.hud.lore_version.load(Ordering::Relaxed);
                s.lore_epoch = 1;
                s.lore_until = Some(Instant::now() + Duration::from_secs(60));
                s.hud
                    .set_game_rect(Some((0.0, 0.0, 1120.0, 780.0)));
            }),
            ("keyboard", |s: &mut State| {
                s.mode = Mode::Keyboard;
                s.hud.keyboard_enabled.store(true, Ordering::Relaxed);
                s.visible = true;
            }),
            ("whiteboard", |s: &mut State| {
                s.mode = Mode::Whiteboard;
                s.hud.whiteboard_enabled.store(true, Ordering::Relaxed);
                s.visible = true;
                // A sample scribble so the canvas rendering is visible headlessly.
                s.whiteboard.begin(120.0, 140.0);
                for i in 1..60 {
                    let t = i as f32 / 59.0;
                    s.whiteboard.extend(120.0 + 420.0 * t, 140.0 + 90.0 * (t * 9.0).sin());
                }
                s.whiteboard.end();
                s.whiteboard.begin(120.0, 260.0);
                for i in 1..40 {
                    let t = i as f32 / 39.0;
                    s.whiteboard.extend(120.0 + 300.0 * t, 260.0 + 40.0 * t);
                }
                s.whiteboard.end();
            }),
            ("campaign", |s: &mut State| {
                s.open_page(app::Page::Campaign);
            }),
            ("mascot", |s: &mut State| {
                s.open_page(app::Page::Craft);
                // The longest quips live on the Craft page; the second one wraps to three
                // lines, which is the stress case for the bubble width.
                s.mascot.poke(app::Page::Craft);
                s.mascot.poke(app::Page::Craft);
            }),
            ("filter", |s: &mut State| {
                s.open_page(app::Page::Filter);
                // Snapshot scene: load a real filter when one is available, so the
                // page is reviewable without shipping a third-party file.
                load_snapshot_filter(s);
                // Disable a couple of rules so the toggled state is visible.
                if let Some(parsed) = s.filter.as_mut() {
                    for i in [2usize, 7] {
                        if let Some(block) = parsed.blocks.get_mut(i) {
                            block.disabled = true;
                        }
                    }
                }
            }),
            ("filter-rejects", |s: &mut State| {
                s.open_page(app::Page::Filter);
                load_snapshot_filter(s);
                s.filter_rejects_only = true;
            }),
            ("regex-overlay", |s: &mut State| {
                s.mode = Mode::RegexOverlay;
                s.hud.regex_enabled.store(true, Ordering::Relaxed);
                s.visible = true;
            }),
            ("class-picker", |s: &mut State| {
                s.mode = Mode::ClassPicker;
                s.hud.class_picker_enabled.store(true, Ordering::Relaxed);
                s.visible = true;
            }),
            ("dock", |s: &mut State| {
                s.mode = Mode::Dock;
                s.hud.dock_enabled.store(true, Ordering::Relaxed);
                s.visible = true;
            }),
        ],
        ..AppSpec::new(title, size, placeholder_state, view)
    }
}

/// Load the real filter used by the snapshot scenes, when one is available.
fn load_snapshot_filter(s: &mut State) {
    let candidate = std::env::var("EDGAR_TEST_FILTER")
        .map(std::path::PathBuf::from)
        .ok();
    if let Some(path) = candidate.filter(|p| p.is_file()) {
        crate::filter_page::open(s, path);
    }
}

fn main() {
    // Before any window exists: otherwise Windows bitmap-scales the app on a scaled
    // display instead of letting the UI render at the real DPI.
    platform::enable_dpi_awareness();
    // CLI modes print to the terminal that launched us; a GUI-subsystem binary has to
    // attach to it first.
    platform::attach_parent_console();
    // `--check-tray` answers "did the tray icon install, and if not why" without starting
    // the app: a silent tray failure is the worst possible outcome.
    if std::env::args().any(|a| a == "--check-tray") {
        println!("{}", tray::check());
        return;
    }

    // `--ocr <image>` reads text out of a picture. It exists so the OCR path can be
    // exercised on its own, on any image, without starting the app.
    let args: Vec<String> = std::env::args().collect();


    // `--check-dpi` prints the display scale the overlays are measured against.
    if args.iter().any(|a| a == "--check-dpi") {
        println!("display: {}", platform::display_scale());
        return;
    }

    // `--audit-log [--log <file>]` reports areas in the game's log that the shipped route
    // no longer knows — the fastest way to see that a patch changed zone ids.
    if args.iter().any(|a| a == "--audit-log") {
        let explicit = args
            .iter()
            .position(|a| a == "--log")
            .and_then(|index| args.get(index + 1))
            .map(std::path::PathBuf::from);
        let path = explicit.or_else(|| {
            clientlog::candidate_paths()
                .into_iter()
                .find(|candidate| candidate.exists())
        });
        let Some(path) = path else {
            println!("no Client.txt found; pass --log <path>");
            return;
        };
        let shared = route::Route::shared();
        match clientlog::audit_client_log(&path, &|zone| {
            shared.knows_zone(route::canonical_zone_id(zone))
        }) {
            Ok(audit) => {
                println!(
                    "{}\n{} area lines: {} known, {} unknown",
                    path.display(),
                    audit.lines,
                    audit.known,
                    audit.unknown.len()
                );
                for (name, count) in audit.unknown.iter().take(40) {
                    println!("  {count:>4}  {name}");
                }
                if audit.unknown.len() > 40 {
                    println!("  … {} more", audit.unknown.len() - 40);
                }
            }
            Err(error) => println!("audit failed: {error:#}"),
        }
        return;
    }

    // `--scan-now` runs exactly what the hotkey runs: capture, OCR, and the Well of
    // Souls lookup. It exists so the path can be verified without a keyboard hook.
    if args.iter().any(|a| a == "--scan-now") {
        let settings = config::Settings::load_or_create();
        let hud = engine::Hud::default();
        let started = std::time::Instant::now();
        engine::read_screen(&hud, &settings);
        println!("scan took {} ms", started.elapsed().as_millis());
        println!("footer: {}", hud.scan_footer.get());
        for slot in hud.scan_matched.iter() {
            let value = slot.get();
            if !value.is_empty() {
                println!("match:  {value}");
            }
        }
        for slot in hud.scan_line.iter() {
            let value = slot.get();
            if !value.is_empty() {
                println!("line:   {value}");
            }
        }
        return;
    }

    if args.iter().any(|a| a == "--ocr") {
        println!("engine language: {:?}", ocr::available_language());
        // Optional `--rect x,y,w,h`; without it the whole primary display is read. A
        // malformed rectangle is reported rather than quietly reading the whole screen.
        let rect = match args.iter().position(|a| a == "--rect") {
            None => None,
            Some(index) => {
                let spec = args.get(index + 1).map(String::as_str).unwrap_or("");
                match scanner_page::parse_rect_text(spec) {
                    Some(rect) => Some(rect),
                    None => {
                        println!(
                            "--rect needs x,y,w,h with a positive width and height (got {spec:?})"
                        );
                        return;
                    }
                }
            }
        };
        match capture::capture(rect) {
            Ok(frame) => {
                println!("captured {}x{}", frame.width, frame.height);
                if let Some(path) = args
                    .iter()
                    .position(|a| a == "--save")
                    .and_then(|i| args.get(i + 1))
                {
                    if let Err(error) = capture::save_bmp(&frame, std::path::Path::new(path)) {
                        println!("could not save: {error:#}");
                    } else {
                        println!("saved {path}");
                    }
                }
                // `--anchor "<text>"` reports where that phrase was found, which is how
                // a panel's rectangle gets derived from its own label.
                let anchor = args
                    .iter()
                    .position(|a| a == "--anchor")
                    .and_then(|i| args.get(i + 1))
                    .cloned();
                match ocr::recognize_frame(&frame) {
                    Ok(reading) => {
                        println!("--- text ---
{}", reading.text.trim());
                        println!("--- {} lines ---", reading.lines.len());
                        if let Some(anchor) = &anchor {
                            match ocr::crop_around(
                                &reading,
                                anchor,
                                24.0,
                                (frame.width, frame.height),
                            ) {
                                Some((x, y, w, h)) => {
                                    println!("anchor {anchor:?} -> rect {x},{y},{w},{h}");
                                }
                                None => println!("anchor {anchor:?} not found"),
                            }
                        }
                        for line in reading.lines.iter().take(20) {
                            println!(
                                "  ({:.0},{:.0} {:.0}x{:.0}) {}",
                                line.rect.0, line.rect.1, line.rect.2, line.rect.3, line.text
                            );
                        }
                    }
                    Err(error) => println!("OCR failed: {error:?}"),
                }
            }
            Err(error) => println!("capture failed: {error:?}"),
        }
        return;
    }

    HEADLESS.store(is_headless_args(), Ordering::Relaxed);

    // A windowed panic otherwise disappears. The hook writes it to the log and leaves a
    // marker that the next start reports once.
    panic_report::install();
    if let Some(crash) = panic_report::take_last_crash() {
        log::line(format!("previous run ended with a panic: {crash}"));
    }
    // One copy at a time: a second copy would register every hotkey twice and fight the
    // first one over the game's overlay windows.
    if !HEADLESS.load(Ordering::Relaxed) && !instance::acquire() {
        instance::focus_existing();
        return;
    }
    let (saved_state, state_warning) = state_store::load();
    if let Some(warning) = &state_warning {
        log::line(format!("state: {warning}"));
        // One banner in Settings covers both config and state problems.
        config::note_problem(warning.clone());
    }
    if let Some(plan) = &saved_state.plan {
        tree::plan_with(|p| {
            p.class = plan.class;
            p.ascendancy = plan.ascendancy;
            p.level = plan.level;
            p.quests = plan.quests;
            p.boon = plan.boon;
            p.martyr = plan.martyr;
            p.allocated = plan.allocated.iter().copied().collect();
            // A hand-edited or older state file can carry allocations the restored
            // ascendancy no longer shows; drop them instead of leaving a wedged plan.
            tree::prune_allocations(p);
            p.status = "Restored from the last session".to_string();
        });
    }

    let settings = Settings::load_or_create();
    // Layout: saved placements win; a first run seeds them from the old fixed offsets so
    // upgrading does not move every card.
    crate::app::seed_layout(&saved_state.overlays, settings.overlay_offset);    let route = match route::Route::embedded() {
        Ok(r) => {
            eprintln!("route: {} steps (embedded)", r.len());
            r
        }
        Err(e) => {
            eprintln!("route: FAILED to parse embedded campaign data: {e:#}");
            route::Route::default()
        }
    };

    let hud = Hud::default();
    let (tx, rx) = mpsc::sync_channel(engine::CMD_BACKLOG);
    // Shared with the hotkey thread so Shift+N pastes the preset the UI is showing.
    let preset_index = Arc::new(AtomicUsize::new(0));
    let overlays: platform::OverlayWindows = Arc::new(Mutex::new(Vec::new()));
    // Interactive helper windows live outside `overlays`: the hotkey path must be able
    // to show/hide them, which is a window operation rather than a view state change.
    let helper_windows: platform::HelperWindows = Arc::new(Mutex::new(Vec::new()));
    // The control window's own handle, so a hotkey can hide and show it without closing
    // it, and so play mode can step it out of the way while the game is focused.
    let control_window: Arc<Mutex<Option<WindowHandle>>> = Arc::new(Mutex::new(None));
    let control_shown = Arc::new(AtomicBool::new(true));
    // True while the panic key has hidden everything, so the next press restores.
    let panic_hidden = Arc::new(AtomicBool::new(false));
    let stopwatch = speedrun::Shared::new();
    // The wheel lives in its own window, so the current page has to be shared.
    let page_index = Arc::new(AtomicUsize::new(0));
    if let Some(page) = saved_state
        .page
        .as_deref()
        .and_then(Page::from_key)
        .filter(|page| page.is_enabled())
    {
        page_index.store(page.index(), Ordering::Relaxed);
    }
    let shared_state = Arc::new(Mutex::new(saved_state));
    // Shared with the hotkey thread, not a snapshot: the Macros editor saves without a
    // restart.
    let macros_shared = Arc::new(Mutex::new(settings.macros.clone()));
    let presets_shared = Arc::new(Mutex::new(regex::load_presets()));
    let wheel_shared = Arc::new(Mutex::new(settings.wheel_items.clone()));
    let alt_hide_enabled = Arc::new(AtomicBool::new(settings.alt_hide_overlays));
    let dock_enabled_shared = Arc::new(AtomicBool::new(settings.show_dock));
    hud.dock_enabled.store(settings.show_dock, Ordering::Relaxed);
    hud.online_enabled
        .store(features::ECONOMY && settings.online_enabled, Ordering::Relaxed);
    if let Ok(mut hk) = hud.hotkeys_live.lock() {
        *hk = settings.hotkeys.clone();
    }
    if features::ECONOMY {
        economy::load_cached();
    }

    if HEADLESS.load(Ordering::Relaxed) {
        // Deterministic snapshot: publish step 0 without starting threads.
        engine::publish_preview(&hud, &route);
    } else {
        engine::spawn(route.clone(), settings.clone(), hud.clone(), rx, stopwatch.clone());
        if features::ECONOMY && settings.online_enabled && economy::is_cache_stale(900) {
            let preferred = if settings.league.trim().is_empty() {
                None
            } else {
                Some(settings.league.clone())
            };
            let _ = std::thread::Builder::new()
                .name("economy-startup".into())
                .spawn(move || match economy::refresh_league(preferred.as_deref()) {
                    Ok(snap) => log::line(format!(
                        "economy: refreshed {} items in {} ({})",
                        snap.items.len(),
                        snap.league,
                        snap.source
                    )),
                    Err(e) => log::line(format!("economy: startup refresh skipped ({e:#})")),
                });
        }

        // Hotkeys deliver `Action`s; the engine consumes `Cmd`s. One placeholder-free
        // adapter thread keeps the two decoupled and lets either side change shape.
        let binds = build_binds(&settings);
        let (hx, hrx) = mpsc::sync_channel::<Action>(hotkeys::ACTION_BACKLOG);
        hotkeys::set_alt_watch(hud.alt_hidden.clone(), alt_hide_enabled.clone());
        hotkeys::set_game_focus_flag(hud.game_focused.clone());
        hotkeys::spawn(binds, hx);
        let cmd_tx = tx.clone();
        // The hotkey thread needs its own preset snapshot and the shared selection,
        // because pasting must not wait for the UI thread.
        // Shared, not a snapshot: the Search page's editor saves without a restart.
        let presets_live = presets_shared.clone();
        let shared_index = preset_index.clone();
        let macros_live = macros_shared.clone();
        let hud_flags = hud.clone();
        let shared_timer = stopwatch.clone();
        let helper_handles = helper_windows.clone();
        let control_handles = control_window.clone();
        let control_state = control_shown.clone();
        let panic_state = panic_hidden.clone();
        std::thread::Builder::new()
            .name("hotkey-adapter".into())
            .spawn(move || {
                let helper_windows = helper_handles;
                let control_window = control_handles;
                let control_shown = control_state;
                let panic_hidden = panic_state;
                while let Ok(action) = hrx.recv() {
                    // Slot pasting is clipboard + keystrokes, not state: do it here.
                    if let Action::PasteSlot(slot) = action {
                        let index = shared_index.load(Ordering::Relaxed);
                        let presets = presets_live
                            .lock()
                            .map(|list| list.clone())
                            .unwrap_or_default();
                        if let Some(text) = regex::slot_text(&presets, index, slot) {
                            let copied = crate::platform::copy_to_clipboard(&text);
                            crate::log::line(format!("hotkey: PasteSlot({slot}) copied={copied}"));
                            if copied {
                                crate::platform::send_paste(true);
                            }
                        } else {
                            crate::log::line(format!("hotkey: PasteSlot({slot}) -> empty slot"));
                        }
                        continue;
                    }


                    if let Action::MacroSkippedNotFocused(slot) = action {
                        let (fg, class, title) = crate::platform::foreground_window_info();
                        crate::log::line(format!(
                            "hotkey: SendMacro({slot}) skipped (PoE2 not focused; foreground=0x{fg:X} class={class:?} title={title:?})"
                        ));
                        continue;
                    }

                    if let Action::HookDiag { kind, vk, scan, mods, in_game } = action {
                        let label = match kind {
                            0 => "first keydown (idle)",
                            1 => "first keydown (in-game)",
                            _ => "unmatched chord",
                        };
                        crate::log::line(format!(
                            "hotkeys: {label} vk=0x{vk:02X} scan=0x{scan:02X} mods=(ctrl={},shift={},alt={}) in_game={in_game}",
                            mods.ctrl, mods.shift, mods.alt
                        ));
                        continue;
                    }

                    if !matches!(
                        action,
                        Action::Scroll(_)
                            | Action::SendMacro(_)
                            | Action::PasteSlot(_)
                            | Action::HookDiag { .. }
                    ) {
                        crate::log::line(format!("hotkey: {:?}", action));
                    }

                    match action {
                        Action::Scroll(notches) => {
                            crate::platform::scroll(notches);
                            continue;
                        }
                        Action::LoreCue => {
                            // One gesture, one meaning: put the current zone's story back
                            // on screen. The automatic switch lives on the Campaign page,
                            // so this can never silently turn the companion off.
                            hud_flags.request_lore_show();
                            continue;
                        }
                        Action::ToggleKeyboard => {
                            let next = !hud_flags.keyboard_enabled.load(Ordering::Relaxed);
                            hud_flags.keyboard_enabled.store(next, Ordering::Relaxed);
                            continue;
                        }
                        Action::ToggleWheel => {
                            let next = !hud_flags.wheel_enabled.load(Ordering::Relaxed);
                            hud_flags.wheel_enabled.store(next, Ordering::Relaxed);
                            platform::set_helper_visible(&helper_windows, platform::Helper::Wheel, next);
                            continue;
                        }
                        Action::ToggleWhiteboard => {
                            let next = !hud_flags.whiteboard_enabled.load(Ordering::Relaxed);
                            hud_flags.whiteboard_enabled.store(next, Ordering::Relaxed);
                            platform::set_helper_visible(&helper_windows, platform::Helper::Whiteboard, next);
                            continue;
                        }
                        Action::ToggleControlWindow => {
                            let next = !control_shown.load(Ordering::Relaxed);
                            {
                                let guard = control_window.lock().unwrap_or_else(|e| e.into_inner());
                                if let Some(handle) = guard.as_ref() {
                                    handle.set_visible(next);
                                    if next {
                                        if let Some(hwnd) = platform::hwnd_of(handle) {
                                            platform::show_and_focus(hwnd);
                                        }
                                    }
                                }
                            }
                            control_shown.store(next, Ordering::Relaxed);
                            panic_hidden.store(false, Ordering::Relaxed);
                            continue;
                        }
                        Action::PanicHide => {
                            let restoring = panic_hidden.load(Ordering::Relaxed);
                            let guard = control_window.lock().unwrap_or_else(|e| e.into_inner());
                            let handle = guard.as_ref();
                            if restoring {
                                // Restore what the game needs, not every helper: the
                                // point of the key is to clear the screen quickly.
                                engine::send_cmd(&cmd_tx, engine::Cmd::SetOverlay(true));
                                hud_flags.regex_enabled.store(true, Ordering::Relaxed);
                                if let Some(h) = handle {
                                    h.set_visible(true);
                                }
                                control_shown.store(true, Ordering::Relaxed);
                            } else {
                                engine::send_cmd(&cmd_tx, engine::Cmd::SetOverlay(false));
                                for flag in [
                                    &hud_flags.regex_enabled,
                                    &hud_flags.notes_enabled,
                                    &hud_flags.speedrun_enabled,
                                    &hud_flags.whiteboard_enabled,
                                    &hud_flags.wheel_enabled,
                                    &hud_flags.keyboard_enabled,
                                    &hud_flags.scan_enabled,
                                    &hud_flags.item_enabled,
                                    &hud_flags.class_picker_enabled,
                                    &hud_flags.dock_enabled,
                                ] {
                                    flag.store(false, Ordering::Relaxed);
                                }
                                for kind in [
                                    platform::Helper::Notes,
                                    platform::Helper::Whiteboard,
                                    platform::Helper::Wheel,
                                    platform::Helper::ClassPicker,
                                ] {
                                    platform::set_helper_visible(&helper_windows, kind, false);
                                }
                                platform::set_helper_size(&helper_windows, platform::Helper::Dock, (1.0, 1.0));
                                platform::set_helper_overlay_style(&helper_windows, platform::Helper::Dock, true);
                                if let Some(h) = handle {
                                    h.set_visible(false);
                                }
                                control_shown.store(false, Ordering::Relaxed);
                            }
                            panic_hidden.store(!restoring, Ordering::Relaxed);
                            continue;
                        }
                        _ => {}
                    }

                    if let Action::SendMacro(slot) = action {
                        let command = macros_live.lock().ok().and_then(|list| {
                            list.get(usize::from(slot) - 1).cloned()
                        });
                        if let Some(command) = command {
                            let ok = crate::platform::send_chat(&command);
                            crate::log::line(format!(
                                "hotkey: SendMacro({slot}) -> {command:?} (ok={ok})"
                            ));
                        } else {
                            crate::log::line(format!("hotkey: SendMacro({slot}) -> empty slot"));
                        }
                        continue;
                    }

                    match action {
                        Action::SpeedrunToggle => {
                            let mut now_running = false;
                            let mut elapsed = std::time::Duration::ZERO;
                            shared_timer.update(|t| {
                                t.toggle();
                                now_running = t.is_running();
                                elapsed = t.elapsed();
                            });
                            if now_running {
                                hud_flags.speedrun_enabled.store(true, Ordering::Relaxed);
                            }
                            crate::log::line(format!(
                                "speedrun: {} at {}",
                                if now_running { "running" } else { "paused" },
                                crate::speedrun::format_clock(elapsed),
                            ));
                            continue;
                        }
                        Action::SpeedrunSplit => {
                            let area = hud_flags.current_area_name();
                            let mut recorded = None;
                            shared_timer.update(|t| {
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
                            continue;
                        }
                        Action::SpeedrunFinish => {
                            let area = hud_flags.current_area_name();
                            let mut done = None;
                            let mut is_pb = false;
                            shared_timer.update(|t| {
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
                            continue;
                        }
                        Action::SpeedrunReset => {
                            shared_timer.update(|t| t.reset());
                            crate::log::line("speedrun: reset");
                            continue;
                        }
                        Action::ToggleNotes => {
                            let next = !hud_flags.notes_enabled.load(Ordering::Relaxed);
                            hud_flags.notes_enabled.store(next, Ordering::Relaxed);
                            platform::set_helper_click_through(&helper_windows, platform::Helper::Notes, false);
                            platform::set_helper_visible(&helper_windows, platform::Helper::Notes, next);
                            continue;
                        }
                        Action::ToggleSpeedrun => {
                            let next = !hud_flags.speedrun_enabled.load(Ordering::Relaxed);
                            hud_flags.speedrun_enabled.store(next, Ordering::Relaxed);
                            crate::log::line(format!(
                                "speedrun: overlay {}",
                                if next { "on" } else { "off" }
                            ));
                            continue;
                        }
                        Action::ToggleClassPicker => {
                            let next = !hud_flags.class_picker_enabled.load(Ordering::Relaxed);
                            hud_flags.class_picker_enabled.store(next, Ordering::Relaxed);
                            platform::set_helper_visible(&helper_windows, platform::Helper::ClassPicker, next);
                            continue;
                        }
                        Action::StashSearchItem => {
                            let term = hud_flags
                                .last_item
                                .lock()
                                .ok()
                                .and_then(|g| g.as_ref().map(|item| item.stash_search_term()))
                                .or_else(|| {
                                    if !crate::platform::clear_clipboard() {
                                        return None;
                                    }
                                    crate::platform::send_copy();
                                    std::thread::sleep(std::time::Duration::from_millis(120));
                                    let text = crate::platform::read_clipboard()?;
                                    let item = crate::itemtext::parse(&text)?;
                                    let term = item.stash_search_term();
                                    if let Ok(mut g) = hud_flags.last_item.lock() {
                                        *g = Some(item);
                                    }
                                    hud_flags.item_version.fetch_add(1, Ordering::Relaxed);
                                    Some(term)
                                });
                            if let Some(term) = term {
                                crate::platform::send_stash_search(&term);
                            }
                            continue;
                        }
                        _ => {}
                    }

                    let cmd = match action {
                        Action::CaptureItem => engine::Cmd::CaptureItem,
                        Action::PriceCheck => engine::Cmd::PriceCheck,
                        Action::ScanScreen => engine::Cmd::ScanScreen,
                        Action::HideItem => engine::Cmd::HideItem,
                        Action::ToggleOverlay => engine::Cmd::ToggleOverlay,
                        Action::ToggleRegexOverlay => engine::Cmd::ToggleRegexOverlay,
                        Action::NextStep => engine::Cmd::NextStep,
                        Action::PrevStep => engine::Cmd::PrevStep,
                        Action::PasteSlot(_)
                        | Action::SendMacro(_)
                        | Action::MacroSkippedNotFocused(_)
                        | Action::ToggleNotes
                        | Action::ToggleSpeedrun
                        | Action::SpeedrunToggle
                        | Action::SpeedrunSplit
                        | Action::SpeedrunFinish
                        | Action::SpeedrunReset
                        | Action::ToggleWhiteboard
                        | Action::ToggleWheel
                        | Action::ToggleKeyboard
                        | Action::StashSearchItem
                        | Action::ToggleClassPicker
                        | Action::LoreCue
                        | Action::Scroll(_)
                        | Action::ToggleControlWindow
                        | Action::PanicHide
                        | Action::HookDiag { .. } => unreachable!(),
                    };
                    // A full backlog is not a disconnect: log the drop and keep the
                    // adapter alive, or one busy moment would silently kill hotkeys for
                    // the rest of the session.
                    match cmd_tx.try_send(cmd) {
                        Ok(()) => {}
                        Err(std::sync::mpsc::TrySendError::Full(cmd)) => {
                            crate::log::line(format!(
                                "hotkeys: engine backlog full; dropped {cmd:?}"
                            ));
                        }
                        Err(std::sync::mpsc::TrySendError::Disconnected(_)) => break,
                    }
                }
            })
            .ok();
    }

    let headless = HEADLESS.load(Ordering::Relaxed);
    if !headless {
        log::startup(env!("CARGO_PKG_VERSION"));
        // Keep the game overlays on the game window, not the whole display. Windowed
        // Path of Exile sits somewhere inside a monitor; pin every overlay window to
        // its client rectangle and follow it when the window moves or resizes.
        let tracked = overlays.clone();
        let tracked_helpers = helper_windows.clone();
        let tracked_dock_enabled = dock_enabled_shared.clone();
        let tracked_alt_hide = alt_hide_enabled.clone();
        let tracked_hud = hud.clone();
        let auto_hide_control = control_window.clone();
        let hide_control = settings.hide_control_in_game;
        std::thread::Builder::new()
            .name("overlay-placement".into())
            .spawn(move || {
                log::line("overlay placement: tracking the game window");
                let mut last_rect = None;
                let mut last_active = None;
                let mut last_editing = false;
                let mut last_len = 0;
                let mut last_overlay_mask: u8 = 0;
                let mut last_dock = false;
                let mut last_dock_expanded = tracked_hud.dock_expanded.load(Ordering::Relaxed);
                let mut last_dock_speedrun = tracked_hud.speedrun_enabled();
                let mut dock_outside_ticks: u8 = 0;
                let mut dock_idle_ticks: u8 = 0;
                let mut logged_game_hwnd: isize = 0;
                loop {
                    std::thread::sleep(std::time::Duration::from_millis(100));
                    let current = platform::game_window();
                    if let Some((hwnd, ..)) = current {
                        if hwnd != logged_game_hwnd {
                            let (class, title) = platform::window_info(hwnd);
                            log::line(format!(
                                "overlay placement: matched game hwnd=0x{hwnd:X} class={class:?} title={title:?}"
                            ));
                            logged_game_hwnd = hwnd;
                        }
                    }
                    let game_active = current
                        .is_some_and(|(game, _, _, _, _)| platform::game_is_foreground(game));
                    let dock_focused =
                        platform::helper_is_foreground(&tracked_helpers, platform::Helper::Dock);
                    // Treat clicks on our own non-activating Dock helper as still in-game so
                    // `hide_control_in_game` never pops up the main window and steals focus.
                    let active = game_active || dock_focused;
                    let editing_layout = tracked_hud.layout_edit_mode.load(Ordering::Relaxed);
                    tracked_hud.game_focused.store(active, Ordering::Relaxed);
                    // Self-heal `alt_hidden` against lost Alt keyup events (for example during
                    // Alt+Tab or over elevated windows), which otherwise leave HudComposite blank.
                    let alt_now = active
                        && tracked_alt_hide.load(Ordering::Relaxed)
                        && platform::alt_key_down();
                    if tracked_hud.alt_hidden.load(Ordering::Relaxed) != alt_now {
                        tracked_hud.alt_hidden.store(alt_now, Ordering::Relaxed);
                    }
                    let rect = current.map(|(_, x, y, w, h)| (x, y, w, h));
                    // Overlay points are DPI-scaled; Win32 reports pixels. Convert once
                    // here so views can pin against the game's client rectangle directly.
                    let dpi = platform::primary_dpi_scale().max(0.1);
                    tracked_hud.set_game_rect(rect.map(|(x, y, w, h)| {
                        (
                            x as f32 / dpi,
                            y as f32 / dpi,
                            w as f32 / dpi,
                            h as f32 / dpi,
                        )
                    }));
                    // Play mode: the control window steps out of the way while the game
                    // has focus, and comes back when it does not. Only on the transition,
                    // so a manual toggle is not fought every tick.
                    if hide_control && Some(active) != last_active {
                        let guard = auto_hide_control.lock().unwrap_or_else(|e| e.into_inner());
                        if let Some(handle) = guard.as_ref() {
                            handle.set_visible(!active);
                        }
                    }
                    // Never call set_visible(true) on Dock or HudComposite: ShowWindow steals focus
                    // from PoE2 and triggers an endless hide/show loop. Instead keep both windows
                    // alive as non-activating overlays and shrink Dock to 1x1 click-through when idle.
                    let want_dock = active && tracked_dock_enabled.load(Ordering::Relaxed);
                    if want_dock {
                        dock_idle_ticks = 0;
                    } else {
                        dock_idle_ticks = dock_idle_ticks.saturating_add(1);
                        // Debounce brief focus transitions (~600ms) before collapsing the dock.
                        if dock_idle_ticks >= 6
                            && tracked_hud.dock_expanded.load(Ordering::Relaxed)
                        {
                            tracked_hud.dock_expanded.store(false, Ordering::Relaxed);
                            dock_outside_ticks = 0;
                            log::line("dock: collapsed (game lost focus)");
                        }
                    }
                    let mut dock_expanded = tracked_hud.dock_expanded.load(Ordering::Relaxed);
                    // Only start auto-collapsing AFTER the dock has finished expanding to its
                    // full Win32 bounds, using live GetWindowRect + GetCursorPos in the same
                    // coordinate space.
                    if want_dock && dock_expanded && last_dock_expanded {
                        let cursor_near = platform::helper_window_rect(
                            &tracked_helpers,
                            platform::Helper::Dock,
                        )
                        .zip(platform::cursor_pos())
                        .map_or(true, |((left, top, right, bottom), (cx, cy))| {
                            const PAD: i32 = 48;
                            cx >= left - PAD
                                && cx <= right + PAD
                                && cy >= top - PAD
                                && cy <= bottom + PAD
                        });
                        if cursor_near {
                            dock_outside_ticks = 0;
                        } else {
                            dock_outside_ticks = dock_outside_ticks.saturating_add(1);
                            if dock_outside_ticks >= 15 {
                                tracked_hud.dock_expanded.store(false, Ordering::Relaxed);
                                dock_expanded = false;
                                dock_outside_ticks = 0;
                                log::line("dock: collapsed (cursor left expanded bar)");
                            }
                        }
                    } else {
                        dock_outside_ticks = 0;
                    }
                    tracked_hud.dock_enabled.store(want_dock, Ordering::Relaxed);
                    // Never shrink to 1x1: a degenerate swapchain is a needless crash risk, and
                    // the hidden dock is parked off-screen instead (see below), so the size can
                    // stay at the card's real dimensions.
                    let dock_speedrun = tracked_hud.speedrun_enabled();
                    let dock_size = if dock_expanded {
                        // Two rows normally (tool bar + search chips), plus a compact
                        // timer control strip while the Speedrun Timer is enabled.
                        if dock_speedrun {
                            (376.0, 108.0)
                        } else {
                            (376.0, 76.0)
                        }
                    } else {
                        (84.0, 28.0)
                    };
                    let has_dock = platform::has_helper(&tracked_helpers, platform::Helper::Dock);
                    if has_dock
                        && (want_dock != last_dock
                            || dock_expanded != last_dock_expanded
                            || (dock_expanded && dock_speedrun != last_dock_speedrun)
                            || (want_dock && rect != last_rect))
                    {
                        if let Some((_, x, y, w, _)) = current {
                            // Anchor the dock at top-center of the PoE 2 client window, where
                            // it stays out of Stash/Vendor (left), Inventory (right), and HUD orbs.
                            let scale = platform::helper_scale(&tracked_helpers, platform::Helper::Dock);
                            let dock_w = (dock_size.0 * scale).round() as i32;
                            let dock_h = (dock_size.1 * scale).round() as i32;
                            // While the game is unfocused the dock is parked off every monitor.
                            // An at-rest Rune window keeps its last painted frame, so simply
                            // hiding it would leave the pill sitting over the desktop.
                            let (dock_x, dock_y) = if want_dock {
                                (
                                    x + ((w - dock_w) / 2).max(0),
                                    y + (4.0 * scale).round() as i32,
                                )
                            } else {
                                (PARKED_OFFSCREEN, PARKED_OFFSCREEN)
                            };
                            // Exact pixel bounds: the window is only as large as the card it
                            // draws, so the dock never swallows clicks meant for the game.
                            platform::set_helper_bounds_noactivate(
                                &tracked_helpers,
                                platform::Helper::Dock,
                                dock_x,
                                dock_y,
                                dock_w,
                                dock_h,
                            );
                        } else {
                            platform::set_helper_size(
                                &tracked_helpers,
                                platform::Helper::Dock,
                                dock_size,
                            );
                        }
                        if want_dock != last_dock {
                            platform::set_helper_overlay_style(
                                &tracked_helpers,
                                platform::Helper::Dock,
                                !want_dock,
                            );
                        }
                        if want_dock {
                            platform::raise_helper_topmost(&tracked_helpers, platform::Helper::Dock);
                        }
                        if let Some(diag) = platform::helper_diag(&tracked_helpers, platform::Helper::Dock) {
                            log::line(format!(
                                "dock: want={want_dock} expanded={dock_expanded} game={rect:?} {diag}"
                            ));
                        }
                        last_dock = want_dock;
                        last_dock_expanded = dock_expanded;
                        last_dock_speedrun = dock_speedrun;
                    }
                    // Rune applies the window options after `on_created`, which can drop the
                    // non-activating/no-taskbar styles; re-assert them every tick (cheap no-op
                    // when bits already match).
                    if has_dock {
                        platform::enforce_helper_overlay_style(
                            &tracked_helpers,
                            platform::Helper::Dock,
                            !want_dock,
                        );
                    }
                    let handles = tracked.lock().unwrap();
                    if handles.is_empty() {
                        continue;
                    }
                    // Enforce Win32 overlay styles on every tick using the cached HWND; Rune
                    // applies window options after `on_created` and can drop layered/noactivate bits.
                    for entry in handles.iter() {
                        if let Some(hwnd) = entry.raw() {
                            platform::enforce_overlay_styles(hwnd, !editing_layout);
                        }
                    }
                    let overlay_mask = u8::from(tracked_hud.overlay_enabled())
                        | (u8::from(tracked_hud.regex_overlay_enabled()) << 1)
                        | (u8::from(tracked_hud.item_enabled()) << 2)
                        | (u8::from(tracked_hud.scan_enabled()) << 3)
                        | (u8::from(tracked_hud.keyboard_enabled()) << 4)
                        | (u8::from(tracked_hud.speedrun_enabled()) << 5);
                    if rect == last_rect
                        && Some(active) == last_active
                        && editing_layout == last_editing
                        && handles.len() == last_len
                        && overlay_mask == last_overlay_mask
                    {
                        continue;
                    }
                    for entry in handles.iter() {
                        if rect != last_rect {
                            if let Some((x, y, _, _)) = rect {
                                if let Some(hwnd) = entry.raw() {
                                    platform::position_overlay_noactivate(hwnd, x, y);
                                } else {
                                    entry.handle.set_position((x, y));
                                }
                            }
                        } else if active || editing_layout {
                            if let Some(hwnd) = entry.raw() {
                                platform::raise_hwnd_topmost(hwnd);
                            }
                        }
                    }
                    // Keep the interactive Dock above HudComposite in topmost Z-order now that
                    // Dock lives inside the game client bounds.
                    if want_dock {
                        platform::raise_helper_topmost(&tracked_helpers, platform::Helper::Dock);
                    }
                    if Some(active) != last_active
                        || editing_layout != last_editing
                        || handles.len() != last_len
                        || overlay_mask != last_overlay_mask
                    {
                        let place = rect.map_or_else(
                            || "no game window".to_string(),
                            |(x, y, _, _)| format!("game client {x},{y}"),
                        );
                        let diag = handles
                            .first()
                            .and_then(|e| e.raw())
                            .map(platform::overlay_diag)
                            .unwrap_or_else(|| "no-hwnd".to_string());
                        log::line(format!(
                            "overlay placement: {} ({place}); {} windows; regex={} alt={} edit={} {diag}",
                            if editing_layout {
                                "edit-drag"
                            } else if active {
                                "game-focused"
                            } else {
                                "idle"
                            },
                            handles.len(),
                            tracked_hud.regex_overlay_enabled(),
                            alt_now,
                            editing_layout,
                        ));
                    }
                    last_rect = rect;
                    last_active = Some(active);
                    last_editing = editing_layout;
                    last_len = handles.len();
                    last_overlay_mask = overlay_mask;
                }
            })
            .ok();
    }

    let shared_for_ui = shared_state.clone();
    rune::run_windows(move |displays| {
        let mut main_state = State::new(
            Mode::Controls,
            hud.clone(),
            tx.clone(),
            settings.clone(),
            overlays.clone(),
            preset_index.clone(),
            page_index.clone(),
        );
        main_state.macros_shared = macros_shared.clone();
        main_state.preset_shared = presets_shared.clone();
        main_state.wheel_shared = wheel_shared.clone();
        main_state.speedrun = stopwatch.clone();
        main_state.alt_hide_shared = Some(alt_hide_enabled.clone());
        main_state.dock_enabled_shared = Some(dock_enabled_shared.clone());
        main_state.helper_windows = Some(helper_windows.clone());
        main_state.apply_saved(&shared_for_ui.lock().unwrap_or_else(|e| e.into_inner()).clone());
        main_state.saved = Some(shared_for_ui.clone());
        main_state.mark_state_dirty();
        if !headless {
            crate::filter_page::restore_or_load(&mut main_state);
            if !main_state.filter_status.is_empty() {
                log::line(format!("filter: {}", main_state.filter_status));
            }
        }
        let mut windows = vec![
            WindowSpec::from_app(
                "main",
                rune::App::new(spec("Edgar", (1120.0, 780.0)))
                    // Closing this window is how a person quits: Rune would otherwise
                    // remove just this window and leave ten overlays running with no UI.
                    .on_close(|_state: &mut State, tx: &mut rune::Tx| tx.quit())
                    .on_quit(|state: &mut State, _tx: &mut rune::Tx| state.flush_state()),
            )
                // The app draws its own title bar (identity, current page, live state), so the
                // window has one band of chrome instead of two. Rune keeps the resize edges,
                // Aero Snap and the window menu, and draws the caption buttons over the
                // trailing edge; `app::controls_view` reserves that inset.
                .titlebar(rune::Titlebar::new(crate::ui::TITLEBAR))
                // A normal window: clicking the game must put the game above it. The
                // game overlays are separate topmost windows; this one is reachable
                // through the taskbar and the tray.
                .options(WindowOptions::default())
                .on_created({
                    let hud = hud.clone();
                    // The tray drives the same flags as the hotkeys, so it needs the
                    // engine channel (for the HUD) and the helper registry (for windows).
                    let tray_tx = tx.clone();
                    let tray_helpers = helper_windows.clone();
                    let control_slot = control_window.clone();
                    move |window| {
                        // The tray needs a window handle to ask Rune to close.
                        let main_window = platform::hwnd_of(&window).unwrap_or_default();
                        let installed = tray::install(
                            hud.clone(),
                            main_window,
                            tray_tx.clone(),
                            tray_helpers.clone(),
                        );
                        let branded = platform::set_window_icon(main_window);
                        log::line(format!(
                            "tray: {}; window icon: {}",
                            if installed { "icon installed" } else { "icon NOT installed" },
                            if branded { "set" } else { "NOT set" }
                        ));
                        // The UI draws its own title bar and leaves the OS title empty; the
                        // title is still how a second copy finds this window to focus it.
                        platform::set_window_title(main_window, instance::WINDOW_TITLE);
                        *control_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(window);
                    }
                })
                .state(main_state),
        ];

        if !headless {
            // Interactive helper windows. Hidden until their hotkey; the adapter
            // toggles them via the handle list, because visibility is a window
            // property and the view cannot change it.
            {
                let handles = helper_windows.clone();
                let mut state = State::new(
                    Mode::Notes,
                    hud.clone(),
                    tx.clone(),
                    settings.clone(),
                    overlays.clone(),
                    preset_index.clone(),
                    page_index.clone(),
                );
                state.speedrun = stopwatch.clone();
                state.helper_windows = Some(handles.clone());
                windows.push(
                    WindowSpec::new("notes", spec("Edgar Notes", (520.0, 420.0)))
                        // A note you cannot type into is not a note: activatable, and on
                        // top so it stays reachable while playing.
                        .options(WindowOptions {
                            visible: false,
                            always_on_top: true,
                            ..Default::default()
                        })
                        .state(state)
                        // The note autosaves only after a 600 ms pause, so quitting mid-sentence
                        // would drop the last edit: flush it here, as the hide path already does.
                        // A note that could not be read is left alone, like `poll_notes` does.
                        .on_quit(|state: &mut State, _tx: &mut rune::Tx| {
                            if !state.notes_load_failed && state.notes.text != state.notes_saved {
                                let _ = crate::notes::save(&state.notes.text);
                            }
                        })
                        .on_created(move |window| handles.lock().unwrap().push(platform::HelperWindow::new(platform::Helper::Notes, window))),
                );
            }
            {
                // The whiteboard is transparent and topmost like the HUDs, but it takes
                // the pointer so you can draw on it.
                let handles = helper_windows.clone();
                let state = State::new(
                    Mode::Whiteboard,
                    hud.clone(),
                    tx.clone(),
                    settings.clone(),
                    overlays.clone(),
                    preset_index.clone(),
                page_index.clone(),
                );
                windows.push(
                    WindowSpec::new("whiteboard", spec("Edgar Whiteboard", (900.0, 700.0)))
                        .state(state)
                        .configured_options(
                            WindowOptions {
                                transparent: true,
                                borderless: true,
                                always_on_top: true,
                                click_through: false,
                                visible: false,
                                ..Default::default()
                            }
                            .windows(WindowsWindowOptions::default().no_activate(true).tool_window(true)),
                        )
                        .on_created(move |window| {
                            if let Some((hwnd, before, after)) = platform::make_nonactivating(&window) {
                                eprintln!("whiteboard: hwnd 0x{hwnd:X} exstyle 0x{before:08X} -> 0x{after:08X}");
                            }
                            handles.lock().unwrap().push(platform::HelperWindow::new(platform::Helper::Whiteboard, window));
                        }),
                );
            }
            {
                let handles = helper_windows.clone();
                let mut state = State::new(
                    Mode::Wheel,
                    hud.clone(),
                    tx.clone(),
                    settings.clone(),
                    overlays.clone(),
                    preset_index.clone(),
                    page_index.clone(),
                );
                state.wheel_shared = wheel_shared.clone();
                state.helper_windows = Some(handles.clone());
                windows.push(
                    WindowSpec::new("wheel", spec("Edgar Wheel", wheel::window_size()))
                        .state(state)
                        .configured_options(
                            WindowOptions {
                                transparent: true,
                                borderless: true,
                                always_on_top: true,
                                click_through: false,
                                visible: false,
                                ..Default::default()
                            }
                            .windows(WindowsWindowOptions::default().no_activate(true).tool_window(true)),
                        )
                        .on_created(move |window| {
                            if let Some((hwnd, before, after)) = platform::make_nonactivating(&window) {
                                eprintln!("wheel: hwnd 0x{hwnd:X} exstyle 0x{before:08X} -> 0x{after:08X}");
                            }
                            handles.lock().unwrap().push(platform::HelperWindow::new(platform::Helper::Wheel, window));
                        }),
                );
            }
            if features::CLASS_PICKER {
                let handles = helper_windows.clone();
                let mut state = State::new(
                    Mode::ClassPicker,
                    hud.clone(),
                    tx.clone(),
                    settings.clone(),
                    overlays.clone(),
                    preset_index.clone(),
                    page_index.clone(),
                );
                state.helper_windows = Some(handles.clone());
                windows.push(
                    WindowSpec::new(
                        "class-picker",
                        spec("Edgar Classes", wheel::class_picker_window_size()),
                    )
                    .state(state)
                    .configured_options(
                        WindowOptions {
                            transparent: true,
                            borderless: true,
                            always_on_top: true,
                            click_through: false,
                            visible: false,
                            ..Default::default()
                        }
                        .windows(WindowsWindowOptions::default().no_activate(true).tool_window(true)),
                    )
                    .on_created(move |window| {
                        if let Some((hwnd, before, after)) = platform::make_nonactivating(&window) {
                            eprintln!("class-picker: hwnd 0x{hwnd:X} exstyle 0x{before:08X} -> 0x{after:08X}");
                        }
                        handles.lock().unwrap().push(platform::HelperWindow::new(platform::Helper::ClassPicker, window));
                    }),
                );
            }
            {
                let handles = helper_windows.clone();
                let mut state = State::new(
                    Mode::Dock,
                    hud.clone(),
                    tx.clone(),
                    settings.clone(),
                    overlays.clone(),
                    preset_index.clone(),
                    page_index.clone(),
                );
                state.helper_windows = Some(handles.clone());
                state.preset_shared = presets_shared.clone();
                state.speedrun = stopwatch.clone();
                windows.push(
                    WindowSpec::new("dock", spec("Edgar Dock", (1.0, 1.0)))
                        .state(state)
                        .configured_options(
                            WindowOptions {
                                transparent: true,
                                borderless: true,
                                always_on_top: true,
                                // Windows must deliver clicks here: the placement loop flips
                                // `WS_EX_TRANSPARENT` to decide pass-through per state. Asking
                                // Rune for click-through instead would also mark the window as
                                // ignoring pointer events in Rune's input layer, so the dock
                                // would never hear a click even once it was interactive.
                                click_through: false,
                                visible: true,
                                resizable: false,
                                // Rune's default minimum window is 420x400. The dock is a
                                // small top-center pill/bar, and without removing that floor the
                                // window is a huge invisible rectangle that swallows game clicks.
                                min_size: Some((0.0, 0.0)),
                                ..Default::default()
                            }
                            .windows(WindowsWindowOptions::default().no_activate(true).tool_window(true)),
                        )
                        .on_created(move |window| {
                            if let Some((hwnd, before, after)) = platform::make_nonactivating(&window) {
                                platform::enforce_overlay_styles(hwnd, true);
                                eprintln!("dock: hwnd 0x{hwnd:X} exstyle 0x{before:08X} -> 0x{after:08X}");
                            }
                            handles.lock().unwrap().push(platform::HelperWindow::new(platform::Helper::Dock, window));
                        }),
                );
            }
            if features::TREE {
                // The full-size passive tree in its own window. Closing it
                // hides it (Rune's secondary-window rule); the Tree page's
                // "Open in a window" button shows it again.
                let state = State::new(
                    Mode::TreeWindow,
                    hud.clone(),
                    tx.clone(),
                    settings.clone(),
                    overlays.clone(),
                    preset_index.clone(),
                    page_index.clone(),
                );
                windows.push(
                    WindowSpec::new("tree", spec("Edgar Tree", (1560.0, 940.0)))
                        .state(state)
                        .options(WindowOptions {
                            visible: false,
                            always_on_top: true,
                            ..Default::default()
                        })
                        .on_created(|window| {
                            crate::tree_page::tree_window_handles()
                                .lock()
                                .unwrap()
                                .push(window);
                        }),
                );
            }
            if let Some(display) = displays.first() {
                // Single composite click-through HUD surface: holds Campaign HUD, Regex cheatsheet,
                // Item info, OCR Scan readout, and Keybinding map on one GPU swapchain, moved onto
                // whichever monitor hosts the Path of Exile 2 client window.
                let handles = overlays.clone();
                let mut state = State::new(
                    Mode::HudComposite,
                    hud.clone(),
                    tx.clone(),
                    settings.clone(),
                    overlays.clone(),
                    preset_index.clone(),
                    page_index.clone(),
                );
                state.preset_shared = presets_shared.clone();
                state.speedrun = stopwatch.clone();
                windows.push(
                    WindowSpec::new("hud-composite", spec("Edgar Overlay", (1920.0, 1080.0)))
                        .state(state)
                        .configured_options(
                            WindowOptions::overlay(display)
                                .windows(WindowsWindowOptions::default().no_activate(true).tool_window(true)),
                        )
                        .on_created(move |window| {
                            match platform::make_nonactivating(&window) {
                                Some((hwnd, before, after)) => {
                                    platform::enforce_overlay_styles(hwnd, true);
                                    let msg = format!(
                                        "hud-composite: hwnd 0x{hwnd:X} exstyle 0x{before:08X} -> 0x{after:08X}"
                                    );
                                    eprintln!("{msg}");
                                    log::line(msg);
                                }
                                None => {
                                    eprintln!("hud-composite: no HWND available");
                                    log::line("hud-composite: no HWND available");
                                }
                            }
                            handles.lock().unwrap().push(platform::OverlayWindow::new(window));
                        }),
                );
            }
        }
        windows
    });
    // The debounced saver may have been mid-flight when the window closed.
    if let Ok(state) = shared_state.lock() {
        let _ = state_store::save(&state);
    }
    panic_report::clear_marker();
}

/// Turn the configured hotkey strings into hook bindings.
///
/// A bad entry disables that one hotkey and logs it, rather than killing startup.
fn build_binds(settings: &Settings) -> Vec<Bind> {
    let mut out = Vec::new();
    for (spec_str, action) in [
        (&settings.hotkeys.toggle_overlay, Action::ToggleOverlay),
        (&settings.hotkeys.lore_cue, Action::LoreCue),
        (&settings.hotkeys.toggle_regex_overlay, Action::ToggleRegexOverlay),
        (&settings.hotkeys.next_step, Action::NextStep),
        (&settings.hotkeys.prev_step, Action::PrevStep),
        (&settings.hotkeys.toggle_notes, Action::ToggleNotes),
        (&settings.hotkeys.toggle_speedrun, Action::ToggleSpeedrun),
        (&settings.hotkeys.speedrun_start_stop, Action::SpeedrunToggle),
        (&settings.hotkeys.speedrun_split, Action::SpeedrunSplit),
        (&settings.hotkeys.speedrun_finish, Action::SpeedrunFinish),
        (&settings.hotkeys.speedrun_reset, Action::SpeedrunReset),
        (&settings.hotkeys.toggle_whiteboard, Action::ToggleWhiteboard),
        (&settings.hotkeys.scroll_down, Action::Scroll(-1)),
        (&settings.hotkeys.scroll_up, Action::Scroll(1)),
        (&settings.hotkeys.toggle_wheel, Action::ToggleWheel),
        (&settings.hotkeys.toggle_keyboard, Action::ToggleKeyboard),
        (&settings.hotkeys.capture_item, Action::CaptureItem),
        (&settings.hotkeys.price_check, Action::PriceCheck),
        (&settings.hotkeys.hide_item, Action::HideItem),
        (&settings.hotkeys.stash_search, Action::StashSearchItem),
        (&settings.hotkeys.toggle_class_picker, Action::ToggleClassPicker),
        (&settings.hotkeys.scan_screen, Action::ScanScreen),
        (&settings.hotkeys.toggle_control_window, Action::ToggleControlWindow),
        (&settings.hotkeys.panic_hide, Action::PanicHide),
    ] {
        if action == Action::PriceCheck && !features::ECONOMY {
            continue;
        }
        if action == Action::ToggleClassPicker && !features::CLASS_PICKER {
            continue;
        }
        match hotkeys::parse(spec_str) {
            Some((vk, mods)) => out.push(Bind { vk, mods, action }),
            None => eprintln!("hotkeys: could not parse {spec_str:?}; skipping {action:?}"),
        }
    }
    // Shift+1..8 paste regex slots. Fixed rather than configurable: they mirror the
    // slot numbers, and VK codes for 1..8 are layout-independent.
    for slot in 1u8..=8 {
        let vk = u32::from(b'1') - 1 + u32::from(slot);
        out.push(Bind {
            vk,
            mods: hotkeys::Mods { shift: true, ctrl: false, alt: false },
            action: Action::PasteSlot(slot),
        });
    }
    // Ctrl+Shift+1..9 send chat macros.
    for slot in 1u8..=9 {
        let vk = u32::from(b'1') - 1 + u32::from(slot);
        out.push(Bind {
            vk,
            mods: hotkeys::Mods { shift: true, ctrl: true, alt: false },
            action: Action::SendMacro(slot),
        });
    }
    out
}

/// Builds a `State` for page-level tests: the real struct, a dead channel, defaults.
#[cfg(test)]
pub mod main_test_support {
    use super::*;

    pub fn state() -> State {
        let (tx, rx) = mpsc::sync_channel(engine::CMD_BACKLOG);
        std::mem::forget(rx);
        State::new(
            Mode::Controls,
            Hud::default(),
            tx,
            Settings::default(),
            Arc::new(Mutex::new(Vec::new())),
            Arc::new(AtomicUsize::new(0)),
            Arc::new(AtomicUsize::new(0)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binds_cover_every_configured_action() {
        let binds = build_binds(&Settings::default());
        // 22 always-active configured hotkeys (+ PriceCheck/ToggleClassPicker when enabled)
        // + Shift+1..8 pastes + Ctrl+Shift+1..9 macros.
        let expected_configured = 22
            + usize::from(features::ECONOMY)
            + usize::from(features::CLASS_PICKER);
        assert_eq!(
            binds.len(),
            expected_configured + 8 + 9,
            "binding count changed; update this test"
        );

        for action in [
            Action::ToggleOverlay,
            Action::LoreCue,
            Action::ToggleRegexOverlay,
            Action::NextStep,
            Action::PrevStep,
            Action::ToggleNotes,
            Action::ToggleSpeedrun,
            Action::SpeedrunToggle,
            Action::SpeedrunSplit,
            Action::SpeedrunFinish,
            Action::SpeedrunReset,
            Action::ToggleWhiteboard,
            Action::Scroll(-1),
            Action::Scroll(1),
            Action::ToggleWheel,
            Action::ToggleKeyboard,
            Action::CaptureItem,
            Action::PriceCheck,
            Action::HideItem,
            Action::StashSearchItem,
            Action::ToggleClassPicker,
            Action::ScanScreen,
            Action::ToggleControlWindow,
            Action::PanicHide,
        ] {
            if action == Action::PriceCheck && !features::ECONOMY {
                assert!(
                    binds.iter().all(|b| b.action != action),
                    "PriceCheck must stay unbound while features::ECONOMY is disabled"
                );
                continue;
            }
            if action == Action::ToggleClassPicker && !features::CLASS_PICKER {
                assert!(
                    binds.iter().all(|b| b.action != action),
                    "ToggleClassPicker must stay unbound while features::CLASS_PICKER is disabled"
                );
                continue;
            }
            assert!(
                binds.iter().any(|b| b.action == action),
                "{action:?} has no binding"
            );
        }

        for slot in 1u8..=8 {
            let vk = u32::from(b'1') - 1 + u32::from(slot);
            let bind = binds
                .iter()
                .find(|b| b.action == Action::PasteSlot(slot))
                .unwrap_or_else(|| panic!("no binding for slot {slot}"));
            assert_eq!(bind.vk, vk, "slot {slot} should use VK {vk:#X}");
            assert!(bind.mods.shift && !bind.mods.ctrl && !bind.mods.alt);
        }

        for slot in 1u8..=9 {
            let bind = binds
                .iter()
                .find(|b| b.action == Action::SendMacro(slot))
                .unwrap_or_else(|| panic!("no binding for macro {slot}"));
            assert!(bind.mods.shift && bind.mods.ctrl && !bind.mods.alt);
        }
    }

    #[test]
    fn no_two_actions_share_a_chord() {
        // A duplicate (vk, mods) pair means one hotkey silently shadows another.
        let binds = build_binds(&Settings::default());
        for (i, a) in binds.iter().enumerate() {
            for b in binds.iter().skip(i + 1) {
                assert!(
                    !(a.vk == b.vk && a.mods == b.mods),
                    "{:?} and {:?} share a chord",
                    a.action,
                    b.action
                );
            }
        }
    }

    #[test]
    fn slot_bindings_are_layout_independent() {
        // VK codes for the digit row are the same on every layout, unlike characters:
        // Shift+1 must bind VK 0x31, not '!'.
        let binds = build_binds(&Settings::default());
        let one = binds.iter().find(|b| b.action == Action::PasteSlot(1)).unwrap();
        assert_eq!(one.vk, 0x31);
    }

    #[test]
    fn a_bad_hotkey_string_skips_only_that_binding() {
        let mut settings = Settings::default();
        settings.hotkeys.next_step = "NotAKey".into();
        let binds = build_binds(&settings);
        assert!(binds.iter().all(|b| b.action != Action::NextStep));
        assert!(binds.iter().any(|b| b.action == Action::ToggleOverlay));
    }
}
