//! The selection wheel and Class/Ascendancy radial picker.
//!
//! Each entry on the selection wheel is user-configurable via `config.json` / Settings
//! while keeping a fixed circular layout for muscle memory.

use std::sync::atomic::Ordering;

use rune::tok::{self, type_};
use rune::{El, col, el, row, text};

use crate::app::{Page, State};
use crate::config::WheelSlot;
use crate::ui;

const SIZE: f32 = 420.0;
const CENTER: f32 = SIZE / 2.0;
const RADIUS: f32 = 148.0;
const PILL_W: f32 = 104.0;
const PILL_H: f32 = 32.0;

const CLASS_PICKER_SIZE: f32 = 500.0;
const CLASS_CENTER: f32 = CLASS_PICKER_SIZE / 2.0;
const CLASS_RADIUS: f32 = 186.0;

/// Every action assignable to a Selection Wheel slot: `(action_key, display_label)`.
pub const AVAILABLE_ACTIONS: &[(&str, &str)] = &[
    ("page:campaign", "Campaign"),
    ("page:economy", "Economy"),
    ("page:search", "Search"),
    ("page:build", "Build"),
    ("page:tree", "Tree"),
    ("page:filter", "Filter"),
    ("page:craft", "Craft"),
    ("page:souls", "Souls"),
    ("page:liquids", "Liquids"),
    ("page:guides", "Guides"),
    ("page:macros", "Macros"),
    ("toggle:hud", "HUD"),
    ("toggle:regex", "Cheatsheet"),
    ("toggle:notes", "Notes"),
    ("toggle:timer", "Timer"),
    ("toggle:whiteboard", "Board"),
    ("toggle:keyboard", "Keys"),
    ("toggle:class_picker", "Classes"),
];

fn is_action_enabled(action: &str) -> bool {
    !(action == "page:economy" && !crate::features::ECONOMY)
        && !(action == "page:tree" && !crate::features::TREE)
        && !(action == "page:liquids" && !crate::features::LIQUIDS)
        && !(action == "toggle:class_picker" && !crate::features::CLASS_PICKER)
}

pub fn action_label(action: &str) -> &'static str {
    if !is_action_enabled(action) {
        return "Campaign";
    }
    AVAILABLE_ACTIONS
        .iter()
        .find(|(key, _)| *key == action)
        .map(|(_, label)| *label)
        .unwrap_or("Campaign")
}

pub fn next_action(current: &str) -> (&'static str, &'static str) {
    let enabled: Vec<(&'static str, &'static str)> = AVAILABLE_ACTIONS
        .iter()
        .copied()
        .filter(|(key, _)| is_action_enabled(key))
        .collect();
    let pos = enabled
        .iter()
        .position(|(key, _)| *key == current)
        .unwrap_or(0);
    enabled[(pos + 1) % enabled.len()]
}

fn close_wheel(s: &mut State) {
    s.hud.wheel_enabled.store(false, Ordering::Relaxed);
    if let Some(helpers) = &s.helper_windows {
        crate::platform::set_helper_visible(helpers, crate::platform::Helper::Wheel, false);
    }
}

fn close_class_picker(s: &mut State) {
    s.hud.class_picker_enabled.store(false, Ordering::Relaxed);
    if let Some(helpers) = &s.helper_windows {
        crate::platform::set_helper_visible(helpers, crate::platform::Helper::ClassPicker, false);
    }
}

fn dispatch_action(s: &mut State, action: &str) {
    match action {
        "page:campaign" => s.open_page(Page::Campaign),
        "page:economy" => s.open_page(Page::Economy),
        "page:search" => s.open_page(Page::Regex),
        "page:build" => s.open_page(Page::Build),
        "page:tree" => s.open_page(Page::Tree),
        "page:filter" => s.open_page(Page::Filter),
        "page:craft" => s.open_page(Page::Craft),
        "page:souls" => s.open_page(Page::Souls),
        "page:liquids" => s.open_page(Page::Liquids),
        "page:guides" => s.open_page(Page::Guides),
        "page:macros" => s.open_page(Page::Macros),
        "toggle:hud" => s.toggle_campaign_hud(),
        "toggle:regex" => s.toggle_regex_overlay(),
        "toggle:notes" => s.toggle_notes(),
        "toggle:timer" => s.toggle_timer(),
        "toggle:whiteboard" => s.toggle_whiteboard(),
        "toggle:keyboard" => s.toggle_keyboard(),
        "toggle:class_picker" => s.toggle_class_picker(),
        _ => {}
    }
    close_wheel(s);
}

fn pill(label: &str, t: &tok::Theme) -> El {
    el()
        .size(PILL_W, PILL_H)
        .center()
        .radius(tok::radius::MD)
        .fill(t.bg.alpha(0.92))
        .border(1.0, t.card_border)
        .hover(ui::accent().alpha(0.18))
        .press(ui::accent().alpha(0.28))
        .hit()
        .cursor(rune::Cursor::Pointer)
        .child(
            text(label.to_string())
                .font(type_::LABEL)
                .color(t.text)
                .truncate_fade(),
        )
}

pub fn view(s: &State, _cx: &mut rune::Cx<State>) -> El {
    let root = col().w_full().h_full();
    if !s.visible {
        return root;
    }
    let t = crate::ui::theme();
    let slots: Vec<WheelSlot> = s
        .wheel_shared
        .lock()
        .map(|g| g.clone())
        .unwrap_or_else(|_| crate::config::default_wheel_items());
    let count = slots.len().clamp(1, 12);

    // A centred disc so the ring reads as one object; centre badge closes the wheel.
    let mut wheel = col()
        .key("wheel")
        .size(SIZE, SIZE)
        .radius(SIZE / 2.0)
        .fill(t.bg.alpha(0.58))
        .border(1.0, t.card_border)
        .pin(Some(0.0), Some(0.0), None, None)
        .child(
            el()
                .key("wheel-close-center")
                .size(86.0, 32.0)
                .center()
                .radius(tok::radius::MD)
                .fill(t.bg.alpha(0.9))
                .border(1.0, t.card_border)
                .hover(ui::line(0.08))
                .hit()
                .cursor(rune::Cursor::Pointer)
                .help("Close Selection Wheel (Esc)")
                .on_press(|s: &mut State| close_wheel(s))
                .pin(Some(CENTER - 43.0), Some(CENTER - 16.0), None, None)
                .child(
                    text("Close · Esc")
                        .font(type_::MONO_CAPTION)
                        .color(crate::ui::accent()),
                ),
        );

    for (i, slot) in slots.iter().take(count).enumerate() {
        let angle = std::f32::consts::TAU * (i as f32) / (count as f32)
            - std::f32::consts::FRAC_PI_2;
        let cx = CENTER + RADIUS * angle.cos() - PILL_W / 2.0;
        let cy = CENTER + RADIUS * angle.sin() - PILL_H / 2.0;
        let action = slot.action.clone();
        let label = if is_action_enabled(&action) {
            slot.label.as_str()
        } else {
            action_label(&action)
        };
        wheel = wheel.child(
            pill(label, &t)
                .pin(Some(cx), Some(cy), None, None)
                .on_press(move |s: &mut State| dispatch_action(s, &action)),
        );
    }

    root.focusable(true)
        .on_key(|s: &mut State, ev: &rune::KeyEvent, _tx: &mut rune::Tx| {
            if ev.key == rune::Key::Escape {
                close_wheel(s);
                true
            } else {
                false
            }
        })
        .child(wheel)
}

/// The wheel window is transparent with a floating disc, so it needs a little
/// breathing room around the ring.
pub fn window_size() -> (f32, f32) {
    (SIZE + 24.0, SIZE + 24.0)
}

/// Radial Class & Ascendancy picker (`Shift+K`): outer ring selects class, centre picks ascendancy.
pub fn class_picker_view(s: &State, _cx: &mut rune::Cx<State>) -> El {
    let root = col().w_full().h_full();
    if !s.visible {
        return root;
    }
    let t = crate::ui::theme();
    let tree = crate::tree::tree();
    let plan = crate::tree::plan_snapshot();
    let active_class = s
        .class_picker_class
        .unwrap_or(plan.class)
        .min(tree.classes.len().saturating_sub(1));

    let mut ring = col()
        .key("class-picker")
        .size(CLASS_PICKER_SIZE, CLASS_PICKER_SIZE)
        .radius(CLASS_PICKER_SIZE / 2.0)
        .fill(t.bg.alpha(0.65))
        .border(1.0, t.card_border)
        .pin(Some(0.0), Some(0.0), None, None);

    let count = tree.classes.len().max(1);
    for (i, cls) in tree.classes.iter().enumerate() {
        let angle = std::f32::consts::TAU * (i as f32) / (count as f32)
            - std::f32::consts::FRAC_PI_2;
        let px = CLASS_CENTER + CLASS_RADIUS * angle.cos() - PILL_W / 2.0;
        let py = CLASS_CENTER + CLASS_RADIUS * angle.sin() - PILL_H / 2.0;
        let is_selected = i == active_class;
        ring = ring.child(
            el()
                .key(format!("cls-{i}"))
                .size(PILL_W, PILL_H)
                .center()
                .radius(tok::radius::MD)
                .fill(if is_selected {
                    ui::accent().alpha(0.24)
                } else {
                    t.bg.alpha(0.92)
                })
                .border(
                    1.0,
                    if is_selected { ui::accent() } else { t.card_border },
                )
                .hover(ui::accent().alpha(0.16))
                .hit()
                .cursor(rune::Cursor::Pointer)
                .on_press(move |s: &mut State| {
                    s.class_picker_class = Some(i);
                    let first_asc = crate::tree::first_ascendancy(i);
                    crate::tree::plan_with(|p| {
                        p.class = i;
                        p.ascendancy = first_asc;
                        crate::tree::prune_allocations(p);
                    });
                })
                .child(
                    text(cls.name.clone())
                        .font(type_::LABEL)
                        .color(if is_selected { ui::accent() } else { t.text }),
                )
                .pin(Some(px), Some(py), None, None),
        );
    }

    if let Some(cls) = tree.classes.get(active_class) {
        let mut center_box = col()
            .w(210.0)
            .gap(6.0)
            .padding(10.0)
            .items_center()
            .radius(tok::radius::LG)
            .fill(t.bg.alpha(0.92))
            .border(1.0, t.card_border)
            .child(
                row()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .child(
                        text(cls.name.clone())
                            .font(type_::MONO_CAPTION)
                            .color(ui::accent()),
                    )
                    .child(
                        el()
                            .px(6.0)
                            .py(2.0)
                            .radius(tok::radius::SM)
                            .hover(ui::line(0.08))
                            .hit()
                            .cursor(rune::Cursor::Pointer)
                            .on_press(|s: &mut State| close_class_picker(s))
                            .child(
                                text("Esc")
                                    .font(type_::MONO_CAPTION)
                                    .color(t.text_secondary),
                            ),
                    ),
            );
        let mut asc_list = row().w_full().gap(5.0).flex_wrap().justify_center();
        for &asc_idx in &cls.ascendancies {
            let Some(asc) = tree.ascendancies.get(asc_idx as usize) else {
                continue;
            };
            let is_asc = plan.ascendancy == Some(asc_idx as usize);
            let idx = asc_idx as usize;
            asc_list = asc_list.child(
                el()
                    .key(format!("asc-{idx}"))
                    .h(26.0)
                    .px(9.0)
                    .center()
                    .radius(tok::radius::SM)
                    .fill(if is_asc { ui::accent().alpha(0.22) } else { t.card })
                    .border(1.0, if is_asc { ui::accent() } else { t.card_border })
                    .hover(ui::accent().alpha(0.16))
                    .hit()
                    .cursor(rune::Cursor::Pointer)
                    .on_press(move |s: &mut State| {
                        crate::tree::plan_with(|p| {
                            p.class = active_class;
                            p.ascendancy = Some(idx);
                            // A different cluster is on canvas now; its predecessor's
                            // allocations must not stay charged to the pool.
                            crate::tree::prune_allocations(p);
                        });
                        if crate::features::TREE {
                            s.open_page(Page::Tree);
                        }
                        close_class_picker(s);
                    })
                    .child(
                        text(asc.name.clone())
                            .font(type_::MONO_CAPTION)
                            .color(if is_asc { ui::accent_soft() } else { t.text }),
                    ),
            );
        }
        center_box = center_box.child(asc_list);
        ring = ring.child(center_box.pin(Some(CLASS_CENTER - 105.0), Some(CLASS_CENTER - 68.0), None, None));
    }

    root.focusable(true)
        .on_key(|s: &mut State, ev: &rune::KeyEvent, _tx: &mut rune::Tx| {
            if ev.key == rune::Key::Escape {
                close_class_picker(s);
                true
            } else {
                false
            }
        })
        .child(ring)
}

pub fn class_picker_window_size() -> (f32, f32) {
    (CLASS_PICKER_SIZE + 24.0, CLASS_PICKER_SIZE + 24.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_item_fits_inside_the_wheel() {
        let items = crate::config::default_wheel_items();
        for (i, _) in items.iter().enumerate() {
            let angle = std::f32::consts::TAU * (i as f32) / (items.len() as f32)
                - std::f32::consts::FRAC_PI_2;
            let cx = CENTER + RADIUS * angle.cos() - PILL_W / 2.0;
            let cy = CENTER + RADIUS * angle.sin() - PILL_H / 2.0;
            assert!(cx >= 0.0 && cy >= 0.0, "item {i} at ({cx}, {cy}) is off the disc");
            assert!(cx + PILL_W <= SIZE, "item {i} overflows right");
            assert!(cy + PILL_H <= SIZE, "item {i} overflows bottom");
        }
    }

    #[test]
    fn labels_are_unique_and_short() {
        let items = crate::config::default_wheel_items();
        // Duplicates make the wheel ambiguous; long labels clip in a 104pt pill.
        for (i, slot) in items.iter().enumerate() {
            assert!(slot.label.chars().count() <= 12, "{:?} will clip", slot.label);
            assert!(
                items.iter().skip(i + 1).all(|other| other.label != slot.label),
                "duplicate label {:?}",
                slot.label
            );
            assert_eq!(action_label(&slot.action), slot.label);
        }
    }

    #[test]
    fn class_picker_covers_all_tree_classes() {
        if !crate::features::CLASS_PICKER {
            return;
        }
        let tree = crate::tree::tree();
        assert_eq!(tree.classes.len(), 8);
        assert!(tree.classes.iter().all(|c| !c.ascendancies.is_empty()));
    }
}
