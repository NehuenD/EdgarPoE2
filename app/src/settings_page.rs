//! Settings: the hotkey table, overlay placement, and diagnostics.
//!
//! Hotkeys previously required hand-editing `config.json`. They are validated here as
//! you type — an unparseable chord or a duplicate is reported rather than silently
//! ignored — and applying rebinds the live keyboard hook, so no restart is needed.

use rune::tok;
use rune::{Cursor, El, ScrollSpec, col, el, row, text, text_input};

use crate::app::State;
use crate::config::Settings;
use crate::hotkeys::{Mods, parse};
use crate::overlay_layout::Anchor;
use crate::ui;

/// A hotkey field: how to read it, how to write it, and what to call it.
struct Field {
    label: &'static str,
    get: fn(&Settings) -> &String,
    set: fn(&mut Settings, String),
}

const FIELDS: &[Field] = &[
    Field { label: "Campaign HUD", get: |s| &s.hotkeys.toggle_overlay, set: |s, v| s.hotkeys.toggle_overlay = v },
    Field { label: "Lore card", get: |s| &s.hotkeys.lore_cue, set: |s, v| s.hotkeys.lore_cue = v },
    Field { label: "Next step", get: |s| &s.hotkeys.next_step, set: |s, v| s.hotkeys.next_step = v },
    Field { label: "Previous step", get: |s| &s.hotkeys.prev_step, set: |s, v| s.hotkeys.prev_step = v },
    Field { label: "Regex cheatsheet", get: |s| &s.hotkeys.toggle_regex_overlay, set: |s, v| s.hotkeys.toggle_regex_overlay = v },
    Field { label: "Notes", get: |s| &s.hotkeys.toggle_notes, set: |s, v| s.hotkeys.toggle_notes = v },
    Field { label: "Timer visibility", get: |s| &s.hotkeys.toggle_speedrun, set: |s, v| s.hotkeys.toggle_speedrun = v },
    Field { label: "Timer start/stop", get: |s| &s.hotkeys.speedrun_start_stop, set: |s, v| s.hotkeys.speedrun_start_stop = v },
    Field { label: "Timer split", get: |s| &s.hotkeys.speedrun_split, set: |s, v| s.hotkeys.speedrun_split = v },
    Field { label: "Timer finish", get: |s| &s.hotkeys.speedrun_finish, set: |s, v| s.hotkeys.speedrun_finish = v },
    Field { label: "Timer reset", get: |s| &s.hotkeys.speedrun_reset, set: |s, v| s.hotkeys.speedrun_reset = v },
    Field { label: "Scroll down", get: |s| &s.hotkeys.scroll_down, set: |s, v| s.hotkeys.scroll_down = v },
    Field { label: "Scroll up", get: |s| &s.hotkeys.scroll_up, set: |s, v| s.hotkeys.scroll_up = v },
    Field { label: "Selection wheel", get: |s| &s.hotkeys.toggle_wheel, set: |s, v| s.hotkeys.toggle_wheel = v },
    Field { label: "Whiteboard", get: |s| &s.hotkeys.toggle_whiteboard, set: |s, v| s.hotkeys.toggle_whiteboard = v },
    Field { label: "Keybinding map", get: |s| &s.hotkeys.toggle_keyboard, set: |s, v| s.hotkeys.toggle_keyboard = v },
    Field { label: "Read item", get: |s| &s.hotkeys.capture_item, set: |s, v| s.hotkeys.capture_item = v },
    Field { label: "Hide item", get: |s| &s.hotkeys.hide_item, set: |s, v| s.hotkeys.hide_item = v },
    Field { label: "Stash search", get: |s| &s.hotkeys.stash_search, set: |s, v| s.hotkeys.stash_search = v },
    Field { label: "Class picker", get: |s| &s.hotkeys.toggle_class_picker, set: |s, v| s.hotkeys.toggle_class_picker = v },
    Field { label: "Read screen", get: |s| &s.hotkeys.scan_screen, set: |s, v| s.hotkeys.scan_screen = v },
    Field { label: "Control window", get: |s| &s.hotkeys.toggle_control_window, set: |s, v| s.hotkeys.toggle_control_window = v },
    Field { label: "Panic hide", get: |s| &s.hotkeys.panic_hide, set: |s, v| s.hotkeys.panic_hide = v },
    Field { label: "Price check", get: |s| &s.hotkeys.price_check, set: |s, v| s.hotkeys.price_check = v },
];

/// Whether a hotkey field is currently exposed in Settings and validated.
fn field_enabled(index: usize) -> bool {
    match index {
        19 => crate::features::CLASS_PICKER,
        23 => crate::features::ECONOMY,
        _ => true,
    }
}

/// One problem with the current settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub field: usize,
    pub message: String,
}

/// Check every hotkey: does it parse, and is it used twice?
/// The label of a fixed chord (`Shift+1`…`Shift+8`, `Ctrl+Shift+1`…`Ctrl+Shift+9`), if `vk`
/// and `mods` are one of them. These are appended after the configurable binds, so a
/// clash would leave the configured action winning and the slot silently dead.
fn fixed_chord_label(vk: u32, mods: Mods) -> Option<String> {
    for slot in 1..=8u8 {
        if let Some((v, m)) = parse(&format!("Shift+{slot}")) {
            if v == vk && m == mods {
                return Some(format!("paste slot {slot}"));
            }
        }
    }
    for slot in 1..=9u8 {
        if let Some((v, m)) = parse(&format!("Ctrl+Shift+{slot}")) {
            if v == vk && m == mods {
                return Some(format!("chat macro {slot}"));
            }
        }
    }
    None
}
pub fn validate(settings: &Settings) -> Vec<Problem> {
    let mut problems = Vec::new();
    let mut seen: Vec<((u32, Mods), usize)> = Vec::new();

    for (index, field) in FIELDS.iter().enumerate() {
        if !field_enabled(index) {
            continue;
        }
        let value = (field.get)(settings);
        match parse(value) {
            None => problems.push(Problem {
                field: index,
                message: format!("`{value}` is not a key combination"),
            }),
            Some((vk, mods)) => {
                // The slot-paste and macro chords are fixed, not editable, and the hook
                // takes the first matching bind: a configurable chord that collides with
                // one of them silently makes that slot or macro unreachable.
                if let Some(label) = fixed_chord_label(vk, mods) {
                    problems.push(Problem {
                        field: index,
                        message: format!("{label} is reserved"),
                    });
                } else if let Some((_, other)) =
                    seen.iter().find(|((v, m), _)| *v == vk && *m == mods)
                {
                    problems.push(Problem {
                        field: index,
                        message: format!("same as {}", FIELDS[*other].label),
                    });
                } else {
                    seen.push(((vk, mods), index));
                }
            }
        }
    }
    problems
}

fn problem_for(problems: &[Problem], index: usize) -> Option<&Problem> {
    problems.iter().find(|p| p.field == index)
}

/// Fold the text fields into a settings object, leaving unedited fields untouched.
pub fn draft(base: &Settings, edits: &[rune::TextEdit]) -> Settings {
    let mut draft = base.clone();
    for (index, field) in FIELDS.iter().enumerate() {
        if let Some(edit) = edits.get(index) {
            (field.set)(&mut draft, edit.text.trim().to_string());
        }
    }
    draft
}

fn hotkey_section_title(index: usize) -> Option<&'static str> {
    match index {
        0 => Some("Campaign & Overlays"),
        6 => Some("Speedrun Timer"),
        11 => Some("Tools & Scroll"),
        16 => Some("Items & Scanner"),
        21 => Some("Window & Trade"),
        _ => None,
    }
}

fn char_to_key_name(ch: char) -> Option<String> {
    if ch.is_ascii_alphabetic() {
        return Some(ch.to_ascii_uppercase().to_string());
    }
    if ch.is_ascii_digit() {
        return Some(ch.to_string());
    }
    let named = match ch {
        ' ' => "Space",
        '`' | '~' => "Backquote",
        ';' | ':' => "Semicolon",
        '\'' | '"' => "Quote",
        ',' | '<' => "Comma",
        '.' | '>' => "Period",
        '/' | '?' => "Slash",
        '-' | '_' => "Minus",
        '=' | '+' => "Equals",
        _ => return None,
    };
    Some(named.to_string())
}

/// Convert a Rune `KeyEvent` into a canonical hotkey string (e.g. `"Shift+F6"`, `"Ctrl+F7"`).
/// Returns `None` for modifier-only presses and unsupported keys.
pub fn key_event_to_chord(ev: &rune::KeyEvent) -> Option<String> {
    if matches!(ev.key, rune::Key::Modifier { .. } | rune::Key::Escape) {
        return None;
    }
    let key_name = match &ev.key {
        rune::Key::Function(n) if (1..=24).contains(n) => format!("F{n}"),
        rune::Key::Command(ch) => char_to_key_name(*ch)?,
        rune::Key::Text(txt) => {
            let mut chars = txt.chars();
            let ch = chars.next()?;
            if chars.next().is_some() {
                return None;
            }
            char_to_key_name(ch)?
        }
        rune::Key::Enter => "Enter".to_string(),
        rune::Key::Tab => "Tab".to_string(),
        rune::Key::Backspace => "Backspace".to_string(),
        rune::Key::Delete => "Delete".to_string(),
        rune::Key::Up => "Up".to_string(),
        rune::Key::Down => "Down".to_string(),
        rune::Key::Left => "Left".to_string(),
        rune::Key::Right => "Right".to_string(),
        rune::Key::Home => "Home".to_string(),
        rune::Key::End => "End".to_string(),
        rune::Key::PageUp => "PageUp".to_string(),
        rune::Key::PageDown => "PageDown".to_string(),
        rune::Key::Insert => "Insert".to_string(),
        _ => return None,
    };

    let ctrl = ev.mods.ctrl || ev.mods.cmd || matches!(ev.key, rune::Key::Command(_));
    let mut parts: Vec<&str> = Vec::new();
    if ctrl {
        parts.push("Ctrl");
    }
    if ev.mods.shift {
        parts.push("Shift");
    }
    if ev.mods.alt {
        parts.push("Alt");
    }
    let chord = if parts.is_empty() {
        key_name
    } else {
        format!("{}+{key_name}", parts.join("+"))
    };
    parse(&chord)?;
    Some(chord)
}

/// Intercept key presses when the user clicked a hotkey keycap to rebind it.
pub fn handle_hotkey_capture(s: &mut State, ev: &rune::KeyEvent) -> bool {
    let Some(idx) = s.hotkey_recording else {
        return false;
    };
    if ev.key == rune::Key::Escape {
        s.hotkey_recording = None;
        crate::hotkeys::set_capturing(false);
        s.settings_status = "Hotkey change cancelled".into();
        return true;
    }
    if matches!(ev.key, rune::Key::Modifier { .. }) {
        return true;
    }
    match key_event_to_chord(ev) {
        Some(chord) => {
            if let Some(edit) = s.settings_edits.get_mut(idx) {
                edit.text = chord.clone();
            }
            s.hotkey_recording = None;
            crate::hotkeys::set_capturing(false);
            let drafted = draft(&s.settings, &s.settings_edits);
            let problems = validate(&drafted);
            if problems.is_empty() {
                apply(s);
            } else if let Some(problem) = problem_for(&problems, idx) {
                s.settings_status = format!("{} — {}", FIELDS[idx].label, problem.message);
            } else {
                s.settings_status = format!(
                    "Set {} to {chord} — fix the highlighted conflict and press Save",
                    FIELDS[idx].label
                );
            }
            true
        }
        None => {
            s.settings_status =
                "Unsupported key — press F1–F24, a letter/number, or arrows/Space/Tab/Enter (Esc cancels)"
                    .into();
            true
        }
    }
}

fn hotkey_capture_button(s: &State, index: usize, has_problem: bool, key_prefix: &str) -> El {
    let recording = s.hotkey_recording == Some(index);
    let current = s
        .settings_edits
        .get(index)
        .map(|e| e.text.trim())
        .unwrap_or("");
    let label_text = if recording {
        "Press a key…".to_string()
    } else if current.is_empty() {
        "Click to bind".to_string()
    } else {
        current.to_string()
    };

    el()
        .key(format!("{key_prefix}-{index}"))
        .role("button")
        .label(format!("Bind {}", FIELDS[index].label))
        .w(136.0)
        .h(30.0)
        .px(10.0)
        .center()
        .radius(ui::RADIUS)
        .fill(if recording {
            ui::accent().alpha(0.14)
        } else {
            ui::sunken()
        })
        .border(
            if recording { 1.5 } else { 1.0 },
            if recording {
                ui::accent()
            } else if has_problem {
                ui::warn()
            } else {
                ui::line(0.12)
            },
        )
        .hover(if recording {
            ui::accent().alpha(0.20)
        } else {
            ui::line(0.06)
        })
        .press(ui::line(0.09))
        .hit()
        .focusable(true)
        .focus_ring(2.0, 1.0, ui::accent().alpha(0.55))
        .cursor(Cursor::Pointer)
        .help(if recording {
            "Press any key or chord now (Esc to cancel)"
        } else {
            "Click, then press any key or chord on your keyboard"
        })
        .on_press(move |s: &mut State| {
            if s.hotkey_recording == Some(index) {
                s.hotkey_recording = None;
                crate::hotkeys::set_capturing(false);
                s.settings_status = "Hotkey change cancelled".into();
            } else {
                s.hotkey_recording = Some(index);
                crate::hotkeys::set_capturing(true);
                s.settings_status =
                    format!("Press a key for {} (Esc to cancel)", FIELDS[index].label);
            }
        })
        .child(
            text(label_text)
                .font(if recording { ui::LABEL_ON } else { ui::NUMBER })
                .color(if recording {
                    ui::accent_soft()
                } else if current.is_empty() {
                    ui::text_muted()
                } else {
                    ui::text_primary()
                })
                .single_line()
                .truncate_fade(),
        )
}

/// Inline editor for the 5 Speedrun Timer hotkeys, shared with the Campaign page's Speedrun card.
pub fn speedrun_hotkey_editor(s: &State) -> El {
    const SPEEDRUN_INDICES: std::ops::RangeInclusive<usize> = 6..=10;
    let live_draft = draft(&s.settings, &s.settings_edits);
    let problems = validate(&live_draft);
    let dirty = SPEEDRUN_INDICES.clone().any(|idx| {
        let saved = (FIELDS[idx].get)(&s.settings).trim();
        let current = s
            .settings_edits
            .get(idx)
            .map(|e| e.text.trim())
            .unwrap_or(saved);
        current != saved
    });
    let has_speedrun_problem = problems
        .iter()
        .any(|p| SPEEDRUN_INDICES.contains(&p.field));

    let mut list = col().w_full().gap(6.0);
    for idx in SPEEDRUN_INDICES {
        let field = &FIELDS[idx];
        let problem = problem_for(&problems, idx);
        let mut label_col = col()
            .gap(1.0)
            .grow(1.0)
            .min_w(0.0)
            .child(
                text(field.label)
                    .font(ui::LABEL)
                    .color(ui::text_secondary())
                    .single_line(),
            );
        if let Some(problem) = problem {
            label_col = label_col.child(
                text(problem.message.clone())
                    .font(ui::CAPTION)
                    .color(ui::warn())
                    .truncate_fade()
                    .single_line(),
            );
        }
        list = list.child(
            row()
                .w_full()
                .min_h(34.0)
                .items_center()
                .gap(10.0)
                .px(8.0)
                .py(3.0)
                .radius(6.0)
                .fill(ui::line(0.02))
                .child(label_col)
                .child(hotkey_capture_button(s, idx, problem.is_some(), "speedrun-hk")),
        );
    }

    let mut footer = row()
        .w_full()
        .items_center()
        .gap(8.0)
        .child(
            text("Click a keycap and press any key or combo (Esc cancels)")
                .font(ui::CAPTION)
                .color(ui::text_muted())
                .grow(1.0)
                .min_w(0.0),
        )
        .child(
            ui::button("Defaults", ui::ButtonKind::Ghost)
                .help("Restore default speedrun timer hotkeys")
                .on_press(|s: &mut State| {
                    s.hotkey_recording = None;
                    crate::hotkeys::set_capturing(false);
                    let defaults = crate::config::Hotkeys::default();
                    let vals = [
                        defaults.toggle_speedrun,
                        defaults.speedrun_start_stop,
                        defaults.speedrun_split,
                        defaults.speedrun_finish,
                        defaults.speedrun_reset,
                    ];
                    for (offset, val) in vals.into_iter().enumerate() {
                        if let Some(edit) = s.settings_edits.get_mut(6 + offset) {
                            edit.text = val;
                        }
                    }
                    apply(s);
                }),
        );

    let save_kind = if dirty && !has_speedrun_problem {
        ui::ButtonKind::Primary
    } else {
        ui::ButtonKind::Secondary
    };
    footer = footer.child(
        ui::button_with_icon(ui::Icon::Check, "Save hotkeys", save_kind)
            .on_press(|s: &mut State| apply(s)),
    );

    let mut panel = col().w_full().gap(10.0).child(ui::eyebrow("Timer hotkeys")).child(list);
    if !s.settings_status.is_empty() {
        panel = panel.child(
            text(s.settings_status.clone())
                .font(ui::CAPTION)
                .color(if has_speedrun_problem {
                    ui::warn()
                } else {
                    ui::accent_soft()
                })
                .w_full()
                .min_w(0.0)
                .wrap(),
        );
    }
    panel.child(footer)
}

/// Apply the edited values: validate, save, and rebind the live hook.
pub fn apply(s: &mut State) {
    s.hotkey_recording = None;
    crate::hotkeys::set_capturing(false);
    let mut drafted = draft(&s.settings, &s.settings_edits);
    let custom_log = s.settings_client_log.text.trim().to_string();
    drafted.client_log = if custom_log.is_empty() { None } else { Some(custom_log) };

    // Validate before committing: a rejected save must leave the saved settings alone,
    // because every other save path (toggles, wheel, league, POESESSID) writes that same
    // object out. The edits stay in `settings_edits`, so the user can fix the chord.
    let problems = validate(&drafted);
    if let Some(first) = problems.first() {
        s.settings_status = format!("Not saved: {} — {}", FIELDS[first.field].label, first.message);
        return;
    }

    s.settings = drafted;

    match s.settings.save() {
        Ok(()) => {
            let path = crate::paths::config_path();
            // The kernel hook looks chords up in a table that can be swapped in place,
            // so the new bindings take effect without restarting.
            let binds = crate::build_binds(&s.settings);
            crate::hotkeys::set_bindings(binds);
            sync_live_shared(s);
            // The engine owns its own copy of the settings; without this, a changed
            // scan region or log path only applied after a restart.
            s.command(crate::engine::Cmd::ReloadSettings(Box::new(s.settings.clone())));
            s.settings_status = format!("Saved to {} and rebound", path.display());
            s.feedback_gen = s.feedback_gen.wrapping_add(1);
            s.last_action = "Settings saved".into();
        }
        Err(error) => s.settings_status = format!("Could not save: {error:#}"),
    }
}

fn sync_live_shared(s: &State) {
    if let Some(alt_flag) = &s.alt_hide_shared {
        alt_flag.store(s.settings.alt_hide_overlays, std::sync::atomic::Ordering::Relaxed);
    }
    if let Some(dock_flag) = &s.dock_enabled_shared {
        dock_flag.store(s.settings.show_dock, std::sync::atomic::Ordering::Relaxed);
    }
    if let Ok(mut guard) = s.wheel_shared.lock() {
        *guard = s.settings.wheel_items.clone();
    }
    if let Ok(mut hk) = s.hud.hotkeys_live.lock() {
        *hk = s.settings.hotkeys.clone();
    }
    s.hud.online_enabled.store(s.settings.online_enabled, std::sync::atomic::Ordering::Relaxed);
}

/// Immediately save non-hotkey setting changes (toggles, wheel slots, log path) without risking dirty hotkey drafts.
fn persist_settings_immediate(s: &mut State, ok_msg: String) {
    sync_live_shared(s);
    match s.settings.save() {
        Ok(()) => {
            s.command(crate::engine::Cmd::ReloadSettings(Box::new(s.settings.clone())));
            s.settings_status = ok_msg.clone();
            s.feedback_gen = s.feedback_gen.wrapping_add(1);
            s.last_action = ok_msg;
        }
        Err(error) => s.settings_status = format!("Could not save: {error:#}"),
    }
}

pub fn page(s: &State, _t: &tok::Theme) -> El {
    let banner = crate::config::problem().map(|message| {
        row()
            .w_full()
            .items_center()
            .gap(10.0)
            .padding(12.0)
            .radius(ui::CARD_RADIUS)
            .fill(ui::warn().alpha(0.10))
            .border(1.0, ui::warn().alpha(0.35))
            .child(
                text(message)
                    .font(ui::META)
                    .color(ui::warn())
                    .wrap()
                    .grow(1.0)
                    .min_w(0.0),
            )
            .child(ui::button("Dismiss", ui::ButtonKind::Ghost).on_press(|s: &mut State| {
                crate::config::clear_problem();
                s.settings_status = "Problem dismissed".into();
            }))
    });
    // Validate the live draft as the user types, rather than stale saved settings.
    let live_draft = draft(&s.settings, &s.settings_edits);
    let problems = validate(&live_draft);

    let mut head_actions = row().items_center().gap(8.0);
    head_actions = head_actions.child(ui::segmented(
        &[
            ("Hotkeys", s.settings_tab == 0),
            ("Overlays & Wheel", s.settings_tab == 1),
            ("System", s.settings_tab == 2),
        ],
        |s: &mut State, idx: usize| {
            s.settings_tab = idx;
            if idx != 0 && s.hotkey_recording.is_some() {
                s.hotkey_recording = None;
                crate::hotkeys::set_capturing(false);
            }
        },
    ));
    if s.settings_tab == 0 {
        head_actions = if s.confirm_settings {
            head_actions
                .child(
                    ui::button("Keep mine", ui::ButtonKind::Ghost)
                        .on_press(|s: &mut State| s.confirm_settings = false),
                )
                .child(ui::button("Reset everything", ui::ButtonKind::Danger).on_press(
                    |s: &mut State| {
                        s.confirm_settings = false;
                        s.hotkey_recording = None;
                        crate::hotkeys::set_capturing(false);
                        s.settings = Settings::default();
                        s.settings_edits = edits_from(&s.settings);
                        s.settings_client_log.text.clear();
                        s.settings_status = "Defaults loaded — press Save to write them".into();
                    },
                ))
        } else {
            head_actions.child(
                ui::button("Reset", ui::ButtonKind::Ghost)
                    .help("Restore every hotkey to its default")
                    .on_press(|s: &mut State| s.confirm_settings = true),
            )
        };
        head_actions = head_actions.child(
            ui::button_with_icon(ui::Icon::Check, "Save", ui::ButtonKind::Primary)
                .on_press(|s: &mut State| apply(s)),
        );
    }

    let head = ui::head_with(
        ui::page_head(
            "Settings",
            "Hotkeys take effect immediately. Conflicts and typos are caught before saving.",
        ),
        head_actions,
    );

    let visible_indices: Vec<usize> = (0..FIELDS.len())
        .filter(|&index| field_enabled(index))
        .collect();
    let mut rows = col().w_full();
    for (pos, &index) in visible_indices.iter().enumerate() {
        let field = &FIELDS[index];
        if let Some(section_title) = hotkey_section_title(index) {
            if index > 0 {
                rows = rows.child(ui::rule());
            }
            rows = rows.child(
                el().w_full()
                    .px(16.0)
                    .pt(if index == 0 { 10.0 } else { 14.0 })
                    .pb(4.0)
                    .child(ui::eyebrow(section_title)),
            );
        }
        let problem = problem_for(&problems, index);
        let mut label_col = col()
            .gap(2.0)
            .grow(1.0)
            .min_w(0.0)
            .child(
                text(field.label)
                    .font(ui::LABEL)
                    .color(ui::text_secondary())
                    .single_line(),
            );
        if let Some(problem) = problem {
            label_col = label_col.child(
                text(problem.message.clone())
                    .font(ui::META)
                    .color(ui::warn())
                    .truncate_fade()
                    .single_line(),
            );
        }
        let line = row()
            .w_full()
            .min_h(46.0)
            .items_center()
            .gap(12.0)
            .px(16.0)
            .py(6.0)
            .child(label_col)
            .child(hotkey_capture_button(s, index, problem.is_some(), "hotkey"));
        rows = rows.child(line);
        if pos + 1 < visible_indices.len() {
            rows = rows.child(ui::rule());
        }
    }

    let visible_count = visible_indices.len();
    let hotkey_meta = if problems.is_empty() {
        format!("{visible_count} bindings")
    } else {
        format!("{visible_count} bindings · {} to fix", problems.len())
    };

    let hotkeys_pane = ui::card()
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0)
        .child(ui::pane_head("Hotkeys", hotkey_meta))
        .child(ui::rule())
        .child(
            rows.scroll(ScrollSpec { stick_bottom: false })
                .scroll_edge_fade(16.0)
                .grow(1.0)
                .min_h(0.0),
        );

    // Diagnostics: the things that are otherwise only in a log line, with a copy action
    // instead of a middle-truncated path you cannot read.
    let client_log = crate::clientlog::candidate_paths()
        .into_iter()
        .find(|path| path.exists());
    let config_path = crate::paths::config_path();
    let log_path = crate::log::path();
    let guide_count = s.guide_keys.len();
    let tree_nodes = crate::tree::tree().nodes.len();

    let files = col()
        .w_full()
        .gap(2.0)
        .child(path_row(
            "Client.txt",
            client_log
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "Not found".into()),
            if client_log.is_some() {
                ui::text_secondary()
            } else {
                ui::warn()
            },
        ))
        .child(path_row("Config", config_path.display().to_string(), ui::text_secondary()))
        .child(path_row("Log", log_path.display().to_string(), ui::text_secondary()));

    let facts = row()
        .w_full()
        .gap(24.0)
        .px(16.0)
        .py(14.0)
        .child(ui::stat(guide_count.to_string(), "guides"))
        .children(crate::features::TREE.then(|| ui::stat(tree_nodes.to_string(), "passives")))
        .child(ui::stat(
            crate::crafting::catalog().base_count().to_string(),
            "bases",
        ));

    let checks = col()
        .w_full()
        .gap(6.0)
        .padding(16.0)
        .child(
            ui::button("Check the tray icon", ui::ButtonKind::Ghost)
                .self_start()
                .on_press(|s: &mut State| s.settings_status = crate::tray::check()),
        )
        .child(
            ui::button("Try OCR on this screen", ui::ButtonKind::Ghost)
                .self_start()
                .on_press(|s: &mut State| s.settings_status = probe_ocr()),
        )
        .child(
            ui::button("Reload from disk", ui::ButtonKind::Ghost)
                .self_start()
                .on_press(|s: &mut State| {
                    // This never fails: it reports a bad file and falls back to defaults.
                    let loaded = crate::config::Settings::load_or_create();
                    s.hotkey_recording = None;
                    crate::hotkeys::set_capturing(false);
                    s.settings = loaded.clone();
                    s.settings_edits = crate::settings_page::edits_from(&loaded);
                    s.settings_status = "Reloaded config.json".into();
                }),
        );

    let diagnostics_pane = ui::card()
        .w_full()
        .min_h(0.0)
        .child(ui::pane_head("Files", "local only"))
        .child(ui::rule())
        .child(col().w_full().padding(8.0).child(files))
        .child(ui::rule())
        .child(facts)
        .child(ui::rule())
        .child(checks);

    let online_active = crate::features::ECONOMY && s.settings.online_enabled;
    let about = ui::card()
        .w_full()
        .child(ui::pane_head(
            "About",
            if online_active {
                "online active"
            } else {
                "offline by design"
            },
        ))
        .child(ui::rule())
        .child(
            col()
                .w_full()
                .gap(8.0)
                .padding(16.0)
                .child(ui::kv(
                    "Version",
                    env!("CARGO_PKG_VERSION").to_string(),
                    ui::text_secondary(),
                ))
                .child(ui::kv(
                    "Build",
                    crate::buildinfo::label(),
                    ui::text_secondary(),
                ))
                .child(ui::kv(
                    "License",
                    "MIT License (MIT)",
                    ui::text_secondary(),
                ))
                .child(ui::kv(
                    "Network",
                    if online_active {
                        "Enabled (poe.ninja / poe2scout / trade2)"
                    } else {
                        "No sockets opened"
                    },
                    if online_active {
                        ui::accent()
                    } else {
                        ui::ok()
                    },
                ))
                .child(
                    text(if online_active {
                        "Fetches public economy snapshots and on-demand Trade2 queries only; no account login or telemetry."
                    } else {
                        "Nothing leaves this PC: no account, no telemetry, no update check."
                    })
                    .font(ui::META)
                    .color(ui::text_muted())
                    .wrap(),
                )
                .child(
                    text("Source code: MIT. Edgar name, mascot, icons, and third-party game assets are not covered (see ASSETS.md and THIRD_PARTY_LICENSES).")
                        .font(ui::CAPTION)
                        .color(ui::text_muted())
                        .wrap(),
                )
                .child(
                    text("This product isn't affiliated with or endorsed by Grinding Gear Games in any way.")
                        .font(ui::CAPTION)
                        .color(ui::text_muted())
                        .wrap(),
                )
                .child(
                    col()
                        .w_full()
                        .h(160.0)
                        .min_h(0.0)
                        .fill(ui::sunken())
                        .border(1.0, ui::line(0.08))
                        .radius(8.0)
                        .padding(10.0)
                        .child(
                            text(include_str!("../../LICENSE"))
                                .font(ui::CAPTION)
                                .color(ui::text_muted())
                                .wrap(),
                        )
                        .scroll(ScrollSpec { stick_bottom: false })
                        .scroll_edge_fade(8.0),
                )
                .child(ui::rule())
                .child(
                    row()
                        .w_full()
                        .items_center()
                        .gap(10.0)
                        .child(
                            ui::ghost_button("Quit the app")
                                .on_press_tx(|_s: &mut State, tx: &mut rune::Tx| tx.quit()),
                        )
                        .child(
                            text("Closing this window quits; overlays go with it.")
                                .font(ui::CAPTION)
                                .color(ui::text_muted())
                                .grow(1.0)
                                .min_w(0.0)
                                .wrap(),
                        ),
                ),
        );

    let online_tools_card = ui::card()
        .w_full()
        .child(ui::pane_head("Online Tools", "market & Trade2"))
        .child(ui::rule())
        .child(
            col()
                .w_full()
                .gap(10.0)
                .padding(14.0)
                .child(
                    ui::toggle(
                        "Enable Online Economy & Price Check",
                        s.settings.online_enabled,
                    )
                    .on_press(|s: &mut State| {
                        s.settings.online_enabled = !s.settings.online_enabled;
                        let on = s.settings.online_enabled;
                        persist_settings_immediate(
                            s,
                            if on {
                                "Online Tools enabled".into()
                            } else {
                                "Online Tools disabled".into()
                            },
                        );
                        if on && crate::economy::is_cache_stale(900) {
                            crate::economy_page::trigger_refresh(s);
                        }
                    }),
                )
                .child(
                    row()
                        .w_full()
                        .items_center()
                        .gap(8.0)
                        .child(
                            ui::field("settings-league")
                                .grow(1.0)
                                .min_w(0.0)
                                .h(32.0)
                                .child(
                                    text_input(&s.settings_league, ui::CAPTION)
                                        .color(ui::text_primary())
                                        .single_line()
                                        .w_full()
                                        .min_w(0.0)
                                        .placeholder("League override (blank = auto-detect)", ui::text_muted())
                                        .on_edit(|s: &mut State| &mut s.settings_league),
                                ),
                        )
                        .child(ui::button("Save league", ui::ButtonKind::Secondary).on_press(
                            |s: &mut State| {
                                s.settings.league = s.settings_league.text.trim().to_string();
                                persist_settings_immediate(s, "Updated Online league".into());
                                if s.settings.online_enabled {
                                    crate::economy_page::trigger_refresh(s);
                                }
                            },
                        )),
                )
                .child(
                    row()
                        .w_full()
                        .items_center()
                        .gap(8.0)
                        .child(
                            ui::field("settings-poesessid")
                                .grow(1.0)
                                .min_w(0.0)
                                .h(32.0)
                                .child(
                                    text_input(&s.settings_poesessid, ui::CAPTION)
                                        .color(ui::text_primary())
                                        .single_line()
                                        .w_full()
                                        .min_w(0.0)
                                        .placeholder("Optional POESESSID (only if Trade API returns 403)", ui::text_muted())
                                        .on_edit(|s: &mut State| &mut s.settings_poesessid),
                                ),
                        )
                        .child(ui::button("Save", ui::ButtonKind::Secondary).on_press(
                            |s: &mut State| {
                                s.settings.poesessid = s.settings_poesessid.text.trim().to_string();
                                persist_settings_immediate(s, "Saved POESESSID".into());
                            },
                        ))
                        .child(ui::button("Clear", ui::ButtonKind::Ghost).on_press(|s: &mut State| {
                            s.settings_poesessid.text.clear();
                            s.settings.poesessid.clear();
                            persist_settings_immediate(s, "Cleared POESESSID".into());
                        })),
                )
                .child(
                    text("POESESSID is a sensitive account session cookie stored in plaintext in config.json and sent only to pathofexile.com/trade2. Never share your config.json if set.")
                        .font(ui::CAPTION)
                        .color(ui::text_muted())
                        .wrap(),
                ),
        );

    let fixed_chords = ui::card()
        .w(340.0)
        .min_w(340.0)
        .self_start()
        .child(ui::pane_head("Reserved chords", "always active"))
        .child(ui::rule())
        .child(
            col()
                .w_full()
                .gap(4.0)
                .padding(14.0)
                .child(ui::key_row("Paste regex slot 1–8", "Shift+1..8"))
                .child(ui::key_row("Send chat macro 1–9", "Ctrl+Shift+1..9"))
                .child(ui::key_row("Switch app pages", "Ctrl+1..9 / Ctrl+,"))
                .child(ui::rule())
                .child(
                    text(if crate::features::CLASS_PICKER {
                        "Supported modifiers: Ctrl, Shift, Alt (e.g. Ctrl+F2 or Shift+K). Hotkeys update immediately on Save."
                    } else {
                        "Supported modifiers: Ctrl, Shift, Alt (e.g. Ctrl+F2 or Shift+L). Hotkeys update immediately on Save."
                    })
                        .font(ui::CAPTION)
                        .color(ui::text_muted())
                        .wrap(),
                ),
        );

    let client_log_override = ui::card()
        .w_full()
        .child(ui::pane_head("Game log override", "Client.txt"))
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
                        .gap(8.0)
                        .child(
                            ui::field("settings-client-log")
                                .grow(1.0)
                                .min_w(0.0)
                                .h(32.0)
                                .child(
                                    text_input(&s.settings_client_log, ui::CAPTION)
                                        .color(ui::text_primary())
                                        .single_line()
                                        .w_full()
                                        .min_w(0.0)
                                        .placeholder("Blank = auto-detect Client.txt", ui::text_muted())
                                        .on_edit(|s: &mut State| &mut s.settings_client_log),
                                ),
                        )
                        .child(ui::button("Use path", ui::ButtonKind::Secondary).on_press(|s: &mut State| {
                            let v = s.settings_client_log.text.trim().to_string();
                            s.settings.client_log = if v.is_empty() { None } else { Some(v) };
                            persist_settings_immediate(s, "Updated Client.txt path".into());
                        }))
                        .child(ui::button("Auto", ui::ButtonKind::Ghost).on_press(|s: &mut State| {
                            s.settings_client_log.text.clear();
                            s.settings.client_log = None;
                            persist_settings_immediate(s, "Reset Client.txt to auto-detect".into());
                        })),
                )
                .child(
                    text("Useful if Path of Exile 2 is installed on another drive or uses a non-standard folder.")
                        .font(ui::CAPTION)
                        .color(ui::text_muted())
                        .wrap(),
                ),
        );

    // The config/state problem sits under the page title, where the eye already is.
    let head = match banner {
        Some(banner) => col().w_full().gap(12.0).child(head).child(banner),
        None => head,
    };

    let tab_body = match s.settings_tab {
        1 => row()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .gap(16.0)
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .min_h(0.0)
                    .gap(16.0)
                    .child(overlay_behaviour_card(s))
                    .child(layout_card(s))
                    .scroll(ScrollSpec { stick_bottom: false })
                    .scroll_edge_fade(12.0),
            )
            .child(
                col()
                    .w(400.0)
                    .min_w(400.0)
                    .min_h(0.0)
                    .gap(16.0)
                    .child(wheel_card(s))
                    .scroll(ScrollSpec { stick_bottom: false })
                    .scroll_edge_fade(12.0),
            ),
        2 => {
            let mut system_left = col()
                .grow(1.0)
                .min_w(0.0)
                .min_h(0.0)
                .gap(16.0);
            if crate::features::ECONOMY {
                system_left = system_left.child(online_tools_card);
            }
            system_left = system_left
                .child(client_log_override)
                .child(diagnostics_pane)
                .scroll(ScrollSpec { stick_bottom: false })
                .scroll_edge_fade(12.0);
            row()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .gap(16.0)
                .child(system_left)
                .child(
                    col()
                        .w(360.0)
                        .min_w(360.0)
                        .min_h(0.0)
                        .gap(16.0)
                        .child(about)
                        .scroll(ScrollSpec { stick_bottom: false })
                        .scroll_edge_fade(12.0),
                )
        }
        _ => row()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .gap(16.0)
            .child(hotkeys_pane.h_full())
            .child(fixed_chords),
    };

    let status = if s.settings_status.is_empty() {
        "Changes are validated live as you type; toggles and wheel edits save immediately."
    } else {
        s.settings_status.as_str()
    };

    col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(16.0)
        .child(head)
        .child(tab_body)
        .child(ui::status_bar(status, !s.settings_status.is_empty()))
}

/// A file location: name, the path (selectable, full text on hover), and a copy action.
fn path_row(label: &'static str, value: String, colour: rune::Color) -> El {
    let to_copy = value.clone();
    row()
        .w_full()
        .min_h(30.0)
        .items_center()
        .gap(10.0)
        .px(8.0)
        .child(
            text(label)
                .font(ui::META)
                .color(ui::text_muted())
                .w(64.0)
                .shrink(),
        )
        .child(
            text(value.clone())
                .font(ui::CAPTION)
                .color(colour)
                .truncate_middle()
                .selectable(true)
                .help(value)
                .grow(1.0)
                .min_w(0.0),
        )
        .child(
            ui::icon_button(ui::Icon::Copy)
                .help("Copy this path")
                .on_press(move |s: &mut State| {
                    if crate::platform::copy_to_clipboard(&to_copy) {
                        s.feedback_gen = s.feedback_gen.wrapping_add(1);
                        s.last_action = "Path copied".into();
                    } else {
                        s.last_action = "Clipboard is busy — try again".into();
                    }
                }),
        )
}

/// Capture a strip of the screen and report what OCR made of it.
///
/// This is the M3 gate made usable before the fixtures exist: it proves the pipeline on
/// the machine it will run on, and gives a way to find where a panel actually is.
fn probe_ocr() -> String {
    let Some(language) = crate::ocr::available_language() else {
        return "No OCR language installed: Windows Settings → Language → add a language with OCR"
            .to_string();
    };
    match crate::capture::capture(Some((0, 0, 800, 300))).map_err(|e| format!("{e:#}")) {
        Ok(frame) => match crate::ocr::recognize_frame(&frame) {
            Ok(reading) => {
                let sample: Vec<&str> = reading
                    .lines
                    .iter()
                    .take(3)
                    .map(|line| line.text.as_str())
                    .collect();
                if sample.is_empty() {
                    format!("OCR ({language}) read nothing from that region")
                } else {
                    format!("OCR ({language}): {}", sample.join(" | "))
                }
            }
            Err(error) => format!("OCR failed: {error:#}"),
        },
        Err(error) => format!("Capture failed: {error}"),
    }
}

/// One text field per hotkey, seeded from the settings.
pub fn edits_from(settings: &Settings) -> Vec<rune::TextEdit> {
    FIELDS
        .iter()
        .map(|field| rune::TextEdit::new((field.get)(settings).clone()))
        .collect()
}

fn overlay_behaviour_card(s: &State) -> El {
    ui::card()
        .w_full()
        .child(ui::pane_head("Overlay behaviour", "saves automatically"))
        .child(ui::rule())
        .child(
            col()
                .w_full()
                .gap(8.0)
                .padding(14.0)
                .child(
                    ui::toggle("Hide overlays while holding Alt", s.settings.alt_hide_overlays)
                        .on_press(|s: &mut State| {
                            s.settings.alt_hide_overlays = !s.settings.alt_hide_overlays;
                            let state = if s.settings.alt_hide_overlays { "on" } else { "off" };
                            persist_settings_immediate(s, format!("Alt-hide overlays {state}"));
                        }),
                )
                .child(
                    ui::toggle("Show top-center overlay dock", s.settings.show_dock).on_press(
                        |s: &mut State| {
                            s.settings.show_dock = !s.settings.show_dock;
                            let state = if s.settings.show_dock { "shown" } else { "hidden" };
                            persist_settings_immediate(s, format!("Top-center dock {state}"));
                        },
                    ),
                )
                .child(
                    ui::toggle(
                        "Hide control window while PoE2 has focus",
                        s.settings.hide_control_in_game,
                    )
                    .on_press(|s: &mut State| {
                        s.settings.hide_control_in_game = !s.settings.hide_control_in_game;
                        let state = if s.settings.hide_control_in_game {
                            "enabled (restart to apply)"
                        } else {
                            "disabled (restart to apply)"
                        };
                        persist_settings_immediate(s, format!("Auto-hide control window {state}"));
                    }),
                ),
        )
}

fn wheel_card(s: &State) -> El {
    let mut rows = col().w_full().gap(6.0);
    for (idx, slot) in s.settings.wheel_items.iter().enumerate() {
        let label = crate::wheel::action_label(&slot.action);
        rows = rows.child(
            row()
                .key(format!("wheel-slot-{idx}"))
                .w_full()
                .items_center()
                .gap(8.0)
                .child(
                    text(format!("Slot {}", idx + 1))
                        .font(ui::META)
                        .color(ui::text_muted())
                        .w(54.0),
                )
                .child(
                    ui::button(label, ui::ButtonKind::Secondary)
                        .grow(1.0)
                        .on_press(move |s: &mut State| {
                            if let Some(entry) = s.settings.wheel_items.get_mut(idx) {
                                let (next_act, next_lbl) = crate::wheel::next_action(&entry.action);
                                entry.action = next_act.to_string();
                                entry.label = next_lbl.to_string();
                                persist_settings_immediate(
                                    s,
                                    format!("Wheel slot {} → {next_lbl}", idx + 1),
                                );
                            }
                        }),
                ),
        );
    }
    ui::card()
        .w_full()
        .child(ui::pane_head("Selection wheel", "click slot to cycle · auto-saves"))
        .child(ui::rule())
        .child(col().w_full().gap(8.0).padding(14.0).child(rows))
}

/// Live placement editor for the overlay cards.
///
/// Edits apply to the running overlays immediately; the value is written with the rest of
/// the saved state a moment later.
fn layout_card(s: &State) -> El {
    let key = s.layout_card;
    let placement = crate::app::layout_placement(key);
    let editing = s.hud.layout_edit_mode.load(std::sync::atomic::Ordering::Relaxed);

    let mut tabs = row().w_full().gap(4.0).flex_wrap();
    for (card_key, label) in [
        ("hud", "Campaign HUD"),
        ("regex", "Regex"),
        ("item", "Item"),
        ("timer", "Timer"),
        ("scan", "Scanner"),
    ] {
        tabs = tabs.child(ui::chip(label, key == card_key).on_press(move |s: &mut State| {
            s.layout_card = card_key;
        }));
    }

    let mut anchors = row().w_full().gap(4.0).flex_wrap();
    for (anchor, label) in [
        (Anchor::TopLeft, "Top left"),
        (Anchor::TopRight, "Top right"),
        (Anchor::BottomLeft, "Bottom left"),
        (Anchor::BottomRight, "Bottom right"),
        (Anchor::Center, "Centre"),
    ] {
        anchors = anchors.child(ui::chip(label, placement.anchor == anchor).on_press(
            move |s: &mut State| crate::app::layout_edit(s, key, |p| p.anchor = anchor),
        ));
    }

    let percent = |value: f32| format!("{}%", (value * 100.0).round() as i32);

    ui::card()
        .w_full()
        .child(ui::pane_head("Overlay layout", "applies live"))
        .child(ui::rule())
        .child(
            col()
                .w_full()
                .gap(10.0)
                .padding(14.0)
                .child(
                    row()
                        .w_full()
                        .items_center()
                        .gap(8.0)
                        .child(
                            ui::button(
                                if editing { "Finish dragging overlays" } else { "Unlock & drag overlays" },
                                if editing { ui::ButtonKind::Primary } else { ui::ButtonKind::Secondary },
                            )
                            .on_press(move |s: &mut State| s.set_layout_edit_mode(!editing)),
                        )
                        .child(
                            text("Drag overlay cards directly on screen instead of stepping pixels.")
                                .font(ui::CAPTION)
                                .color(ui::text_muted())
                                .grow(1.0)
                                .min_w(0.0)
                                .wrap(),
                        ),
                )
                .child(ui::rule())
                .child(tabs)
                .child(anchors)
                .child(ui::stepper(
                    "Offset x",
                    format!("{:.0}", placement.dx),
                    move |s: &mut State| crate::app::layout_edit(s, key, |p| p.dx -= 8.0),
                    move |s: &mut State| crate::app::layout_edit(s, key, |p| p.dx += 8.0),
                ))
                .child(ui::stepper(
                    "Offset y",
                    format!("{:.0}", placement.dy),
                    move |s: &mut State| crate::app::layout_edit(s, key, |p| p.dy -= 8.0),
                    move |s: &mut State| crate::app::layout_edit(s, key, |p| p.dy += 8.0),
                ))
                .child(ui::stepper(
                    "Scale",
                    percent(placement.scale),
                    move |s: &mut State| crate::app::layout_edit(s, key, |p| {
                        p.scale = (p.scale - 0.05).max(crate::overlay_layout::MIN_SCALE)
                    }),
                    move |s: &mut State| crate::app::layout_edit(s, key, |p| {
                        p.scale = (p.scale + 0.05).min(crate::overlay_layout::MAX_SCALE)
                    }),
                ))
                .child(ui::stepper(
                    "Opacity",
                    percent(placement.opacity),
                    move |s: &mut State| crate::app::layout_edit(s, key, |p| {
                        p.opacity = (p.opacity - 0.05).max(crate::overlay_layout::MIN_OPACITY)
                    }),
                    move |s: &mut State| crate::app::layout_edit(s, key, |p| {
                        p.opacity = (p.opacity + 0.05).min(crate::overlay_layout::MAX_OPACITY)
                    }),
                ))
                .child(
                    row()
                        .w_full()
                        .items_center()
                        .gap(8.0)
                        .child(
                            ui::ghost_button("Reset this card")
                                .on_press(move |s: &mut State| {
                                    let offset = s.settings.overlay_offset;
                                    crate::app::layout_edit(s, key, |p| {
                                        *p = crate::app::default_placement(key, offset);
                                    });
                                }),
                        )
                        .child(el().grow(1.0))
                        .child(
                            text(crate::overlay_layout::summary(&placement))
                                .font(ui::CAPTION)
                                .color(ui::text_muted()),
                        ),
                )
                .child(
                    text("Placement inside the game overlays. Saved with your state; a card on a \
                          second monitor is placed with the primary display's numbers.")
                        .font(ui::CAPTION)
                        .color(ui::text_muted())
                        .wrap(),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_valid() {
        assert!(validate(&Settings::default()).is_empty(), "{:?}", validate(&Settings::default()));
    }

    #[test]
    fn a_typo_is_reported_against_its_field() {
        let mut settings = Settings::default();
        settings.hotkeys.toggle_notes = "Fnotakey".into();
        let problems = validate(&settings);
        assert_eq!(problems.len(), 1);
        assert_eq!(problems[0].field, 5, "the Notes field");
        assert!(problems[0].message.contains("not a key combination"));
    }

    #[test]
    fn a_duplicate_names_the_field_it_collides_with() {
        let mut settings = Settings::default();
        settings.hotkeys.toggle_notes = settings.hotkeys.toggle_overlay.clone();
        let problems = validate(&settings);
        assert_eq!(problems.len(), 1);
        assert_eq!(problems[0].field, 5);
        assert!(problems[0].message.contains("Campaign HUD"), "{}", problems[0].message);
    }

    #[test]
    fn fields_cover_every_hotkey_name() {
        let count = FIELDS.len();
        assert_eq!(count, 24, "the settings table must list every hotkey");
        // Every label is distinct, or the UI would show two identical rows.
        for (i, a) in FIELDS.iter().enumerate() {
            for b in FIELDS.iter().skip(i + 1) {
                assert_ne!(a.label, b.label);
            }
        }
    }

    #[test]
    fn hidden_hotkey_fields_do_not_block_validation() {
        let mut settings = Settings::default();
        settings.hotkeys.price_check = "NotAKey".into();
        let problems = validate(&settings);
        if crate::features::ECONOMY {
            assert_eq!(problems.len(), 1);
            assert_eq!(problems[0].field, 23);
        } else {
            assert!(
                problems.is_empty(),
                "hidden Price check field must not block Settings save: {problems:?}"
            );
        }
    }

    #[test]
    fn edits_are_seeded_from_the_settings() {
        let mut settings = Settings::default();
        settings.hotkeys.capture_item = "F8".into();
        let edits = edits_from(&settings);
        assert_eq!(edits.len(), FIELDS.len());
        let read_item_idx = FIELDS
            .iter()
            .position(|f| f.label == "Read item")
            .expect("Read item field");
        assert_eq!(edits[read_item_idx].text, "F8", "the Read item field");
    }

    #[test]
    fn unsaved_draft_edits_are_validated_live() {
        let settings = Settings::default();
        let mut edits = edits_from(&settings);
        // Saved settings stay valid while unsaved draft contains a typo.
        assert!(validate(&settings).is_empty());
        edits[0].text = "BadKeyChord".into();
        let drafted = draft(&settings, &edits);
        let problems = validate(&drafted);
        assert_eq!(problems.len(), 1);
        assert_eq!(problems[0].field, 0);
    }

    #[test]
    fn key_events_convert_to_canonical_chords() {
        use rune::{Key, KeyEvent, Mods};
        assert_eq!(key_event_to_chord(&KeyEvent::from(Key::Function(7))).as_deref(), Some("F7"));
        assert_eq!(
            key_event_to_chord(&KeyEvent {
                key: Key::Function(6),
                mods: Mods { shift: true, ..Default::default() },
            })
            .as_deref(),
            Some("Shift+F6")
        );
        assert_eq!(
            key_event_to_chord(&KeyEvent {
                key: Key::Command('k'),
                mods: Mods { ctrl: true, cmd: true, ..Default::default() },
            })
            .as_deref(),
            Some("Ctrl+K")
        );
        assert_eq!(
            key_event_to_chord(&KeyEvent {
                key: Key::Text(" ".into()),
                mods: Mods::default(),
            })
            .as_deref(),
            Some("Space")
        );
        assert_eq!(key_event_to_chord(&KeyEvent::from(Key::Escape)), None);
        assert_eq!(
            key_event_to_chord(&KeyEvent::from(Key::Modifier {
                modifier: rune::Modifier::ShiftLeft,
                pressed: true,
            })),
            None
        );
    }
}
