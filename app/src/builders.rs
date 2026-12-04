//! The builder screens: tablet, waystone, relic, vendor.
//!
//! Layout is two panes — the knobs for this mode on the left, the tickable modifier
//! catalogue on the right — with the generated search pinned below them, so you always
//! see what you are about to paste.

use rune::tok::type_;
use rune::{El, ScrollSpec, col, row, text, text_input};

use crate::app::State;
use crate::regex::{BuilderMode, Modifier, TABLET_TYPES};
use crate::ui;

pub fn builders_body(s: &State) -> El {
    let b = &s.builder;

    let modes = ui::segmented(
        &BuilderMode::ALL.map(|m| (m.label(), b.mode == m))[..],
        |s: &mut State, index: usize| s.builder.set_mode(BuilderMode::ALL[index]),
    );

    col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(14.0)
        .child(
            row()
                .w_full()
                .items_center()
                .gap(10.0)
                .child(modes)
                .child(rune::el().grow(1.0))
                .child(
                    text(match b.mode {
                        BuilderMode::Tablet => "Tablets",
                        BuilderMode::Waystone => "Waystones",
                        BuilderMode::Relic => "Relics",
                        BuilderMode::Vendor => "Vendor & levelling search",
                    })
                    .font(ui::META)
                    .color(ui::text_muted()),
                ),
        )
        .child(
            row()
                .key("builder-content")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .gap(16.0)
                .child(options_pane(s))
                .child(catalogue_pane(s)),
        )
        .child(output_bar(s))
        .child(status(s))
}

fn status(s: &State) -> El {
    if s.builder_status.is_empty() {
        return rune::el().h(0.0);
    }
    row()
        .w_full()
        .items_center()
        .gap(8.0)
        .child(ui::icon(ui::Icon::Warning, 13.0, ui::warn()))
        .child(
            text(s.builder_status.clone())
                .font(ui::META)
                .color(ui::warn())
                .truncate_fade()
                .grow(1.0)
                .min_w(0.0),
        )
}

/// A labelled block: the label sits above its controls, not beside them, so a long
/// control row never gets squeezed to make room for a caption.
fn group(label: &'static str, controls: El) -> El {
    col()
        .w_full()
        .items_start()
        .gap(7.0)
        .child(
            text(label)
                .font(ui::META)
                .color(ui::text_muted())
                .single_line(),
        )
        .child(controls)
}

fn options_pane(s: &State) -> El {
    let b = &s.builder;
    let mut body = col().w_full().gap(16.0).padding(16.0);

    body = body.child(group(
        "Rarity",
        row()
            .gap(6.0)
            .flex_wrap()
            .child(
                ui::chip("Normal", b.rarity.normal)
                    .on_press(|s: &mut State| s.builder.rarity.normal = !s.builder.rarity.normal),
            )
            .child(
                ui::chip("Magic", b.rarity.magic)
                    .on_press(|s: &mut State| s.builder.rarity.magic = !s.builder.rarity.magic),
            )
            .child(
                ui::chip("Rare", b.rarity.rare)
                    .on_press(|s: &mut State| s.builder.rarity.rare = !s.builder.rarity.rare),
            ),
    ));

    match b.mode {
        BuilderMode::Tablet => {
            body = body
                .child(ui::stepper(
                    "Min uses",
                    b.min_uses.to_string(),
                    |s: &mut State| s.builder.min_uses = (s.builder.min_uses - 1).max(0),
                    |s: &mut State| s.builder.min_uses = (s.builder.min_uses + 1).min(18),
                ))
                .child(group(
                    "Tablet type",
                    {
                        let mut types = row().gap(6.0).flex_wrap();
                        for name in TABLET_TYPES {
                            let active = b.tablet_types.iter().any(|x| x == name);
                            types = types.child(ui::chip(name, active).on_press(move |s: &mut State| {
                                s.builder.toggle_tablet_type(name)
                            }));
                        }
                        types
                    },
                ));
        }
        BuilderMode::Waystone => {
            body = body
                .child(group(
                    "Tier",
                    col()
                        .w_full()
                        .gap(8.0)
                        .child(ui::stepper(
                            "Minimum",
                            b.min_tier.to_string(),
                            |s: &mut State| {
                                let v = s.builder.min_tier - 1;
                                s.builder.set_min_tier(v);
                            },
                            |s: &mut State| {
                                let v = s.builder.min_tier + 1;
                                s.builder.set_min_tier(v);
                            },
                        ))
                        .child(ui::stepper(
                            "Maximum",
                            b.max_tier.to_string(),
                            |s: &mut State| {
                                let v = s.builder.max_tier - 1;
                                s.builder.set_max_tier(v);
                            },
                            |s: &mut State| {
                                let v = s.builder.max_tier + 1;
                                s.builder.set_max_tier(v);
                            },
                        )),
                ))
                .child(group(
                    "Revives",
                    col()
                        .w_full()
                        .gap(8.0)
                        .child(ui::stepper(
                            "Minimum",
                            b.min_revives.to_string(),
                            |s: &mut State| {
                                let v = s.builder.min_revives - 1;
                                s.builder.set_min_revives(v);
                            },
                            |s: &mut State| {
                                let v = s.builder.min_revives + 1;
                                s.builder.set_min_revives(v);
                            },
                        ))
                        .child(ui::stepper(
                            "Maximum",
                            b.max_revives.to_string(),
                            |s: &mut State| {
                                let v = s.builder.max_revives - 1;
                                s.builder.set_max_revives(v);
                            },
                            |s: &mut State| {
                                let v = s.builder.max_revives + 1;
                                s.builder.set_max_revives(v);
                            },
                        )),
                ))
                .child(group(
                    "Flags",
                    row()
                        .gap(6.0)
                        .flex_wrap()
                        .child(
                            ui::chip("Corrupted", b.corrupted)
                                .on_press(|s: &mut State| s.builder.toggle_corrupted()),
                        )
                        .child(
                            ui::chip("Not corrupted", b.uncorrupted)
                                .on_press(|s: &mut State| s.builder.toggle_uncorrupted()),
                        )
                        .child(
                            ui::chip("Delirious", b.delirious)
                                .on_press(|s: &mut State| s.builder.delirious = !s.builder.delirious),
                        ),
                ));
        }
        BuilderMode::Relic | BuilderMode::Vendor => {}
    }

    body = body
        .child(group(
            "Match",
            ui::segmented(
                &[("Any", !b.match_all), ("All", b.match_all)],
                |s: &mut State, index: usize| s.builder.match_all = index == 1,
            ),
        ))
        .child(group(
            "Also match",
            ui::field("custom-field")
                .w_full()
                .child(
                    text_input(&s.builder_custom, type_::LABEL)
                        .color(ui::text_primary())
                        .single_line()
                        .w_full()
                        .min_w(0.0)
                        .placeholder("Extra terms, e.g. spirit", ui::text_muted())
                        .on_edit(|s: &mut State| &mut s.builder_custom),
                ),
        ))
        .child(
            ui::button("Clear all ticks", ui::ButtonKind::Ghost)
                .self_start()
                .on_press(|s: &mut State| {
                    s.builder.clear();
                    s.builder_custom.text.clear();
                    s.builder_status.clear();
                }),
        );

    ui::card()
        .w(318.0)
        .min_w(318.0)
        .min_h(0.0)
        .child(ui::pane_head("Options", b.mode.label()))
        .child(ui::rule())
        .child(
            body.scroll(ScrollSpec { stick_bottom: false })
                .scroll_edge_fade(12.0)
                .grow(1.0)
                .min_h(0.0),
        )
}

fn catalogue_pane(s: &State) -> El {
    let vendor_mods = if s.builder.mode == BuilderMode::Vendor {
        Some(BuilderMode::vendor_modifiers())
    } else {
        None
    };
    let catalogue: &[Modifier] = if let Some(v) = vendor_mods.as_ref() {
        v.as_slice()
    } else {
        match s.builder.mode.catalogue() {
            Some(crate::regex::Mode::Tablet) => &s.tablet_mods,
            Some(crate::regex::Mode::Waystone) => &s.waystone_mods,
            Some(crate::regex::Mode::Relic) => &s.relic_mods,
            None => &[],
        }
    };

    let needle = s.builder_search.text.trim().to_ascii_lowercase();
    let matches: Vec<&Modifier> = catalogue
        .iter()
        .filter(|m| {
            needle.is_empty()
                || m.name.to_ascii_lowercase().contains(&needle)
                || m.regex.to_ascii_lowercase().contains(&needle)
        })
        .collect();

    let mut list = col().w_full().gap(1.0);
    for m in matches.iter().take(400) {
        let ticked = s.builder.is_selected(m);
        let owned: Modifier = Modifier::clone(m);
        let name = m.name.clone();
        let regex = m.regex.clone();

        let mut body = col().grow(1.0).min_w(0.0).child(
            text(name.clone())
                .font(if ticked { ui::LABEL_ON } else { ui::LABEL })
                .color(if ticked {
                    ui::text_primary()
                } else {
                    ui::text_secondary()
                })
                .wrap_anywhere()
                .max_lines(2)
                .min_w(0.0),
        );
        if !regex.is_empty() {
            body = body.help(regex.clone());
        }

        list = list.child(
            row()
                .w_full()
                .min_h(44.0)
                .min_w(0.0)
                .items_center()
                .gap(10.0)
                .px(16.0)
                .py(6.0)
                .hover(ui::line(0.035))
                .press(ui::line(0.06))
                .hit()
                .focusable(true)
                .focus_ring(2.0, 1.0, ui::accent().alpha(0.55))
                .cursor(rune::Cursor::Pointer)
                .role("checkbox")
                .label(owned.name.clone())
                .checked(ticked)
                .motion(rune::tok::motion::SNAPPY)
                .on_press(move |st: &mut State| st.builder.toggle(&owned))
                .child(ui::tick(ticked))
                .child(body)
                .child(if ticked {
                    ui::icon(ui::Icon::Check, 13.0, ui::accent())
                } else {
                    rune::el().w(13.0)
                }),
        );
    }
    if matches.is_empty() {
        list = list.child(ui::empty_state(
            "Filter",
            "No modifier matches",
            "Clear the filter to see the whole catalogue again.",
        ));
    }

    ui::card()
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0)
        .child(ui::pane_head(
            "Modifiers",
            format!("{} of {} · {} ticked", matches.len(), catalogue.len(), s.builder.selected.len()),
        ))
        .child(ui::rule())
        .child(
            row()
                .w_full()
                .items_center()
                .gap(10.0)
                .px(16.0)
                .py(10.0)
                .child(ui::icon(ui::Icon::Search, 14.0, ui::text_muted()))
                .child(
                    ui::field("mod-search")
                        .grow(1.0)
                        .min_w(0.0)
                        .h(30.0)
                        .child(
                            text_input(&s.builder_search, type_::LABEL)
                                .color(ui::text_primary())
                                .single_line()
                                .w_full()
                                .min_w(0.0)
                                .placeholder("Filter modifiers", ui::text_muted())
                                .on_edit(|s: &mut State| &mut s.builder_search),
                        ),
                ),
        )
        .child(ui::rule())
        .child(
            list.scroll(ScrollSpec { stick_bottom: false })
                .scroll_edge_fade(16.0)
                .grow(1.0)
                .min_h(0.0),
        )
}

/// The generated search and its actions, as one sticky bar.
fn output_bar(s: &State) -> El {
    let mut b = s.builder.clone();
    b.custom = s.builder_custom.text.clone();
    let search = b.generate();
    let len = search.chars().count();
    let empty = search.is_empty();
    let copy_value = search.clone();
    let paste_value = search.clone();

    let mut bar = row()
        .w_full()
        .items_center()
        .gap(10.0)
        .px(14.0)
        .py(10.0)
        .child(
            col()
                .gap(4.0)
                .grow(1.0)
                .min_w(0.0)
                .child(
                    row()
                        .w_full()
                        .items_center()
                        .gap(8.0)
                        .child(ui::eyebrow("Search"))
                        .child(ui::badge(
                            if len > 250 {
                                format!("{len}/250 too long")
                            } else {
                                format!("{len}/250")
                            },
                            if len > 250 { ui::warn() } else { ui::text_muted() },
                        )),
                )
                .child(
                    text(if empty {
                        "Tick a modifier to build a search".to_string()
                    } else {
                        search.clone()
                    })
                    .font(if empty { ui::META } else { ui::CODE })
                    .color(if empty {
                        ui::text_muted()
                    } else {
                        ui::text_primary()
                    })
                    .selectable(!empty)
                    .truncate_fade()
                    .single_line(),
                ),
        );
    if !empty {
        bar = bar
            .child(
                ui::button(
                    if s.builder_save_slot_open { "Cancel slot" } else { "Save to slot" },
                    ui::ButtonKind::Ghost,
                )
                .on_press(|s: &mut State| {
                    s.builder_save_slot_open = !s.builder_save_slot_open;
                }),
            )
            .child(
                ui::button_with_icon(ui::Icon::Copy, "Copy", ui::ButtonKind::Ghost).on_press(
                    move |s: &mut State| {
                        if crate::platform::copy_to_clipboard(&copy_value) {
                            s.feedback_gen = s.feedback_gen.wrapping_add(1);
                            s.last_action = format!(
                                "Copied a {}-character search",
                                copy_value.chars().count()
                            );
                            s.builder_status.clear();
                        } else {
                            s.builder_status = "Clipboard is busy — try again".into();
                        }
                    },
                ),
            )
            .child(
                ui::button_with_icon(ui::Icon::Paste, "Paste to game", ui::ButtonKind::Primary)
                    .on_press(move |s: &mut State| {
                        if crate::platform::copy_to_clipboard(&paste_value) {
                            // Clicking this button gave Edgar focus, so the pasted keystroke
                            // would land here; bring the game forward first, and claim
                            // success only when it really has focus.
                            if crate::platform::focus_game_window() {
                                crate::platform::send_paste(true);
                                s.feedback_gen = s.feedback_gen.wrapping_add(1);
                                s.last_action = "Pasted into the game's search box".into();
                                s.builder_status.clear();
                            } else {
                                s.builder_status =
                                    "Copied — focus Path of Exile 2 and press Ctrl+V".into();
                            }
                        } else {
                            s.builder_status = "Clipboard is busy — try again".into();
                        }
                    }),
            );
    }

    let mut card = ui::card().w_full().child(bar);
    if !empty && s.builder_save_slot_open {
        let preset_name = s
            .presets
            .get(s.selected_preset())
            .map(|p| p.name.clone())
            .unwrap_or_else(|| "Preset".to_string());
        let mut picker = row()
            .w_full()
            .items_center()
            .gap(6.0)
            .px(14.0)
            .pb(10.0)
            .child(
                text(format!("Save into {preset_name}:"))
                    .font(ui::META)
                    .color(ui::text_secondary()),
            );
        for slot in 1..=8usize {
            let value = search.clone();
            picker = picker.child(
                ui::button(format!("⇧{slot}"), ui::ButtonKind::Secondary).on_press(
                    move |s: &mut State| {
                        crate::app::save_builder_to_slot(s, slot, value.clone());
                    },
                ),
            );
        }
        card = card.child(ui::rule()).child(picker);
    }
    card
}
