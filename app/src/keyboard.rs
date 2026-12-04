//! The keyboard overlay: a click-through map of what this app binds.
//!
//! Deliberately *not* a guess at the game's own keybinds. It shows the chords that
//! actually exist in `config.json`: function keys get their action written underneath,
//! and the digit row shows the two modifiers that give it a meaning (Shift = regex slot,
//! Ctrl+Shift = chat macro). A chord that shares a key with a modifier (Shift+F8,
//! Ctrl+F12) has no cap of its own, so every configured chord is also listed in
//! [`entries`] and a test keeps that list in step with the default settings.

use rune::tok::{self, type_};
use rune::{Color, El, col, el, row, text};

use crate::app::State;
use crate::config::Settings;
use crate::hotkeys::{Mods, parse};

/// Where a configured chord lands on the diagram.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    /// Function key 1..=24.
    Function(u8),
    /// Digit 1..=9 with modifiers.
    Digit(u8, Mods),
    /// Bound, but not drawable here (e.g. a letter).
    Elsewhere,
}

/// Classify a hotkey string for the diagram.
pub fn slot_for(spec: &str) -> Option<(u32, Mods)> {
    parse(spec)
}

pub fn slot_of(vk: u32, mods: Mods) -> Slot {
    // 0x70..=0x87 are VK_F1..VK_F24.
    if (0x70..=0x87).contains(&vk) && mods == Mods::default() {
        return Slot::Function((vk - 0x70 + 1) as u8);
    }
    // 0x31..=0x39 are the digit row 1..9.
    if (0x31..=0x39).contains(&vk) {
        return Slot::Digit((vk - 0x30) as u8, mods);
    }
    Slot::Elsewhere
}

/// `(label, configured chord)` pairs, in the order the diagram reads them.
///
/// The order mirrors `build_binds` in `main.rs`, because the hook takes the first bind
/// that matches: when two actions share a key, the first row here is the one that fires.
pub fn entries(settings: &Settings) -> Vec<(&'static str, String)> {
    let h = &settings.hotkeys;
    let mut out = vec![
        // Labels are deliberately short: a cap is 46 points wide.
        ("HUD", h.toggle_overlay.clone()),
        ("Lore", h.lore_cue.clone()),
        ("Regex", h.toggle_regex_overlay.clone()),
        ("Next", h.next_step.clone()),
        ("Back", h.prev_step.clone()),
        ("Notes", h.toggle_notes.clone()),
        ("Timer", h.toggle_speedrun.clone()),
        ("Run", h.speedrun_start_stop.clone()),
        ("Split", h.speedrun_split.clone()),
        ("Finish", h.speedrun_finish.clone()),
        ("Reset", h.speedrun_reset.clone()),
        ("Board", h.toggle_whiteboard.clone()),
        // `scroll_down` is Action::Scroll(-1) and negative scrolls down.
        ("Down", h.scroll_down.clone()),
        ("Up", h.scroll_up.clone()),
        ("Wheel", h.toggle_wheel.clone()),
        ("Keys", h.toggle_keyboard.clone()),
        ("Item", h.capture_item.clone()),
    ];
    if crate::features::ECONOMY {
        out.push(("Price", h.price_check.clone()));
    }
    out.extend([
        ("Hide", h.hide_item.clone()),
        ("Stash", h.stash_search.clone()),
    ]);
    if crate::features::CLASS_PICKER {
        out.push(("Class", h.toggle_class_picker.clone()));
    }
    out.extend([
        ("Scan", h.scan_screen.clone()),
        ("Window", h.toggle_control_window.clone()),
        ("Panic", h.panic_hide.clone()),
    ]);
    out
}

/// Function-key label, or `None` when nothing is bound there.
fn function_labels(settings: &Settings) -> [Option<&'static str>; 12] {
    let mut labels: [Option<&'static str>; 12] = [None; 12];
    for (label, spec) in entries(settings) {
        let Some((vk, mods)) = slot_for(&spec) else { continue };
        if let Slot::Function(n) = slot_of(vk, mods) {
            // First match wins, exactly like the hook's own bind lookup.
            if (1..=12).contains(&n) && labels[(n - 1) as usize].is_none() {
                labels[(n - 1) as usize] = Some(label);
            }
        }
    }
    labels
}

fn cap(label: String, bound: bool, t: &tok::Theme) -> El {
    el()
        .size(46.0, 34.0)
        .center()
        .radius(tok::radius::SM)
        .fill(if bound { crate::ui::accent().alpha(0.22) } else { t.card })
        .border(1.0, if bound { crate::ui::accent() } else { t.card_border })
        .child(
            text(label)
                .font(type_::MONO_CAPTION)
                .color(if bound { t.text } else { t.text_secondary }),
        )
}

/// The click-through keyboard map card, shared by the standalone scene and the composite HUD.
pub fn card(s: &State, t: &tok::Theme) -> El {
    let (ox, oy) = s.settings.overlay_offset;
    let labels = function_labels(&s.settings);

    // Function row: a cap per key, with its action underneath when bound.
    let mut function_row = row().w_full().gap(4.0);
    for (i, label) in labels.iter().enumerate() {
        let bound = label.is_some();
        let mut cell = col().gap(2.0).items_center().child(cap(format!("F{}", i + 1), bound, t));
        if let Some(label) = label {
            cell = cell.child(
                text(*label)
                    .font(type_::MONO_CAPTION)
                    .color(crate::ui::accent())
                    .w(52.0)
                    .truncate_fade(),
            );
        }
        function_row = function_row.child(cell);
    }

    // Digit row: the two fixed modifier meanings.
    let mut digits = row().w_full().gap(4.0);
    for digit in 1..=9u8 {
        digits = digits.child(cap(format!("{digit}"), true, t));
    }

    col()
        .key("keyboard-hud")
        .gap(8.0)
        .padding(12.0)
        .radius(tok::radius::LG)
        .fill(t.bg.alpha(0.65))
        .border(1.0, t.card_border)
        .shadow(6.0, 24.0, Color::BLACK.alpha(0.5))
        .pin(Some(ox), Some(oy + 210.0), None, None)
        .child(
            text("Edgar keys")
                .font(type_::MONO_CAPTION)
                .color(crate::ui::accent_soft()),
        )
        .child(function_row)
        .child(digits)
        .child(
            text("Shift+1..9 paste a regex slot · Ctrl+Shift+1..9 send a chat macro")
                .font(type_::MONO_CAPTION)
                .color(t.text_secondary),
        )
}

pub fn view(s: &State, _cx: &mut rune::Cx<State>) -> El {
    let root = col().w_full().h_full();
    if !s.visible {
        return root;
    }
    let t = crate::ui::theme();
    root.child(card(s, &t))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn function_keys_are_recognised() {
        assert_eq!(slot_of(0x71, Mods::default()), Slot::Function(2));
        assert_eq!(slot_of(0x7B, Mods::default()), Slot::Function(12));
    }

    #[test]
    fn digits_carry_their_modifiers() {
        let shift = Mods { shift: true, ctrl: false, alt: false };
        let ctrl_shift = Mods { shift: true, ctrl: true, alt: false };
        assert_eq!(slot_of(0x31, shift), Slot::Digit(1, shift));
        assert_eq!(slot_of(0x39, ctrl_shift), Slot::Digit(9, ctrl_shift));
    }

    #[test]
    fn shifted_function_keys_are_not_the_function_row() {
        // Shift+F3 is the "previous step" binding; it must not masquerade as F3.
        let shift = Mods { shift: true, ctrl: false, alt: false };
        assert_eq!(slot_of(0x72, shift), Slot::Elsewhere);
    }

    #[test]
    fn default_settings_label_the_expected_keys() {
        let labels = function_labels(&Settings::default());
        for (i, label) in labels.iter().enumerate() {
            assert!(
                label.is_some(),
                "F{} has a default binding and must not look unbound",
                i + 1
            );
        }
        assert_eq!(labels[0], Some("Window")); // F1
        assert_eq!(labels[1], Some("HUD")); // F2
        assert_eq!(labels[2], Some("Next")); // F3
        assert_eq!(labels[4], Some("Notes")); // F5
        assert_eq!(labels[7], Some("Down")); // F8 scrolls down (Action::Scroll(-1))
        assert_eq!(labels[8], Some("Wheel")); // F9
        assert_eq!(labels[9], Some("Board")); // F10
        assert_eq!(labels[10], Some("Keys")); // F11
        assert_eq!(labels[11], Some("Item")); // F12
    }

    #[test]
    fn every_configured_chord_is_on_the_map() {
        // The table drifted from config.json once. Assert it covers every chord field,
        // so a new or renamed hotkey cannot be silently left off the diagram.
        let h = crate::config::Hotkeys::default();
        let mut configured = vec![
            h.toggle_overlay,
            h.lore_cue,
            h.toggle_regex_overlay,
            h.next_step,
            h.prev_step,
            h.toggle_notes,
            h.toggle_speedrun,
            h.speedrun_start_stop,
            h.speedrun_split,
            h.speedrun_finish,
            h.speedrun_reset,
            h.toggle_whiteboard,
            h.scroll_down,
            h.scroll_up,
            h.toggle_wheel,
            h.toggle_keyboard,
            h.capture_item,
            h.hide_item,
            h.stash_search,
            h.scan_screen,
            h.toggle_control_window,
            h.panic_hide,
        ];
        if crate::features::CLASS_PICKER {
            configured.push(h.toggle_class_picker);
        }
        if crate::features::ECONOMY {
            configured.push(h.price_check);
        }
        let shown: Vec<String> = entries(&Settings::default())
            .into_iter()
            .map(|(_, spec)| spec)
            .collect();
        for spec in configured {
            assert!(
                shown.contains(&spec),
                "{spec:?} is configured but missing from the key map"
            );
        }
    }

    #[test]
    fn rebinding_moves_the_label() {
        let mut settings = Settings::default();
        settings.hotkeys.toggle_overlay = "F12".into();
        let labels = function_labels(&settings);
        assert_eq!(labels[11], Some("HUD"));
        assert_eq!(labels[1], None, "F2 is now free");
    }

    #[test]
    fn labels_fit_a_cap() {
        // 46pt caps; anything longer clips mid-word on the overlay.
        for (label, _) in entries(&Settings::default()) {
            assert!(label.chars().count() <= 8, "{label:?} will clip");
        }
    }

    #[test]
    fn letter_bindings_are_reported_elsewhere() {
        // Not drawable on this diagram, but must not be silently dropped as a function key.
        assert_eq!(slot_of(0x51, Mods::default()), Slot::Elsewhere);
    }
}
