//! The loot filter editor page.
//!
//! Parses a filter into sections, rules, and visual/audio presentation, lets you
//! preview in-game drop labels, test copied items, and toggle rules safely into
//! a managed `Edgar.filter` copy without mutating the source file.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use rune::tok::{self, type_};
use rune::{Color, Cursor, El, ScrollSpec, col, el, row, text, text_input};

use crate::app::State;
use crate::filter::{self, Block, FilterFile, ItemMatch, Kind};
use crate::ui;

fn kind_colour(kind: Kind) -> Color {
    match kind {
        Kind::Show => ui::accent_soft(),
        Kind::Hide => ui::warn(),
        Kind::Minimal | Kind::Continue => ui::text_muted(),
    }
}

fn srgb_to_linear(c: u8) -> f32 {
    let v = f32::from(c) / 255.0;
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn rgba_color([r, g, b, a]: [u8; 4]) -> Color {
    Color {
        r: srgb_to_linear(r),
        g: srgb_to_linear(g),
        b: srgb_to_linear(b),
        a: f32::from(a) / 255.0,
    }
}

fn path_key(path: &Path) -> String {
    path.to_string_lossy().to_string()
}

fn sync_saved_disabled(s: &mut State) {
    let (Some(path), Some(parsed)) = (s.filter_path.as_ref(), s.filter.as_ref()) else {
        return;
    };
    let key = path_key(path);
    let disabled = parsed.disabled_keys();
    if disabled.is_empty() {
        s.filter_saved_disabled.remove(&key);
    } else {
        s.filter_saved_disabled.insert(key, disabled);
    }
    s.mark_state_dirty();
}

fn toggle_block(s: &mut State, index: usize) {
    if let Some(parsed) = s.filter.as_mut() {
        if let Some(block) = parsed.blocks.get_mut(index) {
            block.disabled = !block.disabled;
        }
    }
    s.filter_selected = Some(index);
    sync_saved_disabled(s);
}

fn toggle_section_blocks(s: &mut State, section_name: &str, disable: bool) {
    let mut changed = 0usize;
    if let Some(parsed) = s.filter.as_mut() {
        for block in &mut parsed.blocks {
            if block.section == section_name && block.disabled != disable {
                block.disabled = disable;
                changed += 1;
            }
        }
    }
    if changed > 0 {
        sync_saved_disabled(s);
        s.filter_status = format!(
            "{} {} rule{} in \"{section_name}\"",
            if disable { "Disabled" } else { "Enabled" },
            changed,
            if changed == 1 { "" } else { "s" }
        );
    }
}

fn dirty_count(s: &State, parsed: &FilterFile) -> usize {
    let current = parsed.disabled_keys();
    let cur_set: HashSet<&str> = current.iter().map(String::as_str).collect();
    let app_set: HashSet<&str> = s.filter_applied_keys.iter().map(String::as_str).collect();
    cur_set.symmetric_difference(&app_set).count()
}

/// Collect background `/reloaditemfilter` completion messages.
pub fn poll(s: &mut State) -> bool {
    let Some(msg) = s.filter_reload_job.take() else {
        return false;
    };
    s.filter_status = msg;
    true
}

/// Load a filter into the app state, restoring any persisted toggles for that file.
pub fn open(s: &mut State, path: PathBuf) {
    match filter::load(&path) {
        Ok(mut parsed) => {
            let key = path_key(&path);
            if let Some(saved_keys) = s.filter_saved_disabled.get(&key) {
                parsed.restore_disabled(saved_keys);
            }
            let disabled = parsed.disabled_count();
            let total = parsed.blocks.len();
            let applied = parsed.disabled_keys();
            let file_name = path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            s.filter_status = if disabled > 0 {
                format!("Loaded {file_name} ({total} rules, {disabled} disabled)")
            } else {
                format!("Loaded {file_name} ({total} rules)")
            };
            s.filter_selected = (!parsed.blocks.is_empty()).then_some(0);
            s.filter_section = None;
            s.filter_test_match = None;
            s.filter_applied_keys = applied;
            s.filter = Some(parsed);
            s.filter_path = Some(path);
            s.mark_state_dirty();
        }
        Err(e) => {
            s.filter_status = format!("Could not read the filter: {e:#}");
        }
    }
}

/// Write the managed copy next to the game's filters and optionally reload in-game.
pub fn apply(s: &mut State, reload: bool) {
    let Some(parsed) = s.filter.as_ref() else {
        s.filter_status = "Load a filter first".into();
        return;
    };
    let Some(folder) = filter::game_folder() else {
        s.filter_status =
            "The game folder was not found — install the filter manually from the managed copy"
                .into();
        return;
    };
    let target = folder.join(filter::MANAGED_NAME);
    let rendered = parsed.render();
    let enabled = parsed.enabled_count();
    let total = parsed.blocks.len();
    let applied_keys = parsed.disabled_keys();
    match crate::config::write_atomic(&target, &rendered) {
        Ok(()) => {
            let base_status = format!(
                "Wrote {} ({} of {} active) — select \"{}\" in PoE2 Options → Game → Item Filter",
                target.display(),
                enabled,
                total,
                filter::MANAGED_NAME,
            );
            s.filter_applied_keys = applied_keys;
            sync_saved_disabled(s);
            s.feedback_gen = s.feedback_gen.wrapping_add(1);
            s.last_action = format!("Applied {}", filter::MANAGED_NAME);
            if reload {
                s.filter_status = format!("{base_status} — reloading in PoE2…");
                let ok_status = format!(
                    "Applied {} ({enabled} of {total} active) and sent /reloaditemfilter",
                    filter::MANAGED_NAME
                );
                let miss_status = format!(
                    "{base_status} — focus Path of Exile 2 and type /reloaditemfilter"
                );
                if !s.filter_reload_job.start(move || {
                    if crate::platform::focus_game_window()
                        && crate::platform::send_chat("/reloaditemfilter")
                    {
                        ok_status
                    } else {
                        miss_status
                    }
                }) {
                    s.filter_status = base_status;
                }
            } else {
                s.filter_status = base_status;
            }
        }
        Err(e) => s.filter_status = format!("Could not write the managed filter: {e:#}"),
    }
}

/// Pick the newest `.filter` in the game folder and load it.
pub fn load_newest(s: &mut State) {
    match filter::game_folder() {
        Some(folder) => {
            let list = filter::list_in_folder(&folder);
            match list.into_iter().next() {
                Some(path) => open(s, path),
                None => {
                    s.filter_status = format!("No .filter files in {}", folder.display());
                }
            }
        }
        None => {
            s.filter_status = "The Path of Exile 2 folder was not found".into();
        }
    }
}

/// On startup, reopen the last selected filter if it still exists, else load the newest.
pub fn restore_or_load(s: &mut State) {
    if let Some(saved) = s.filter_path.clone().filter(|p| p.is_file()) {
        open(s, saved);
    } else {
        load_newest(s);
    }
}

fn test_copied_item(s: &mut State) {
    let Some(parsed) = s.filter.as_ref() else {
        s.filter_status = "Load a filter first".into();
        return;
    };
    let item = crate::platform::read_clipboard()
        .and_then(|txt| crate::itemtext::parse(&txt))
        .or_else(|| s.hud.last_item.lock().ok().and_then(|g| g.clone()));
    let Some(item) = item else {
        s.filter_status = "Copy an item in PoE2 with Ctrl+C first".into();
        return;
    };
    let result = parsed.match_item(&item);
    let focus_idx = result
        .matched_index
        .or_else(|| result.skipped_disabled.first().copied());
    if let Some(idx) = focus_idx {
        s.filter_selected = Some(idx);
    }
    s.filter_status = match result.matched_index {
        Some(idx) => {
            let kind = parsed.blocks[idx].kind.label();
            format!("{} → {kind} by Rule #{}", result.item_title, idx + 1)
        }
        None => format!("{} → no active rule matched", result.item_title),
    };
    s.filter_test_match = Some(result);
}

fn loot_label_mini(block: &Block) -> El {
    let fg = rgba_color(block.style.effective_text_color(block.kind));
    let bg = rgba_color(block.style.effective_bg_color(block.kind));
    let border = rgba_color(block.style.effective_border_color(block.kind));
    let sample = block.preview_sample();

    let mut pill = row()
        .items_center()
        .max_w(230.0)
        .min_w(0.0)
        .px(9.0)
        .py(3.5)
        .radius(4.0)
        .fill(bg)
        .border(1.0, border)
        .child(
            text(sample)
                .font(ui::CAPTION)
                .color(fg)
                .single_line()
                .truncate_fade(),
        );
    if block.disabled {
        pill = pill.opacity(0.42);
    }
    pill
}

fn presentation_markers(block: &Block) -> El {
    let mut markers = row().items_center().gap(6.0).shrink();
    if let Some(effect) = &block.style.play_effect {
        let tone = rgba_color(filter::named_poe_color(&effect.color));
        markers = markers.child(
            el().w(3.0)
                .h(14.0)
                .radius(1.5)
                .fill(tone)
                .help(format!("Beam: {}", effect.color)),
        );
    }
    if let Some(icon_spec) = &block.style.minimap_icon {
        let tone = rgba_color(filter::named_poe_color(&icon_spec.color));
        markers = markers.child(
            el().size(7.0, 7.0)
                .radius(3.5)
                .fill(tone)
                .help(format!("Map: {} {}", icon_spec.color, icon_spec.shape)),
        );
    }
    if let Some(sound) = &block.style.alert_sound {
        markers = markers.child(
            text("♪")
                .font(ui::CAPTION)
                .color(ui::accent_soft())
                .help(sound.label.clone()),
        );
    }
    markers
}

fn loot_preview_stage(block: &Block) -> El {
    let fg = rgba_color(block.style.effective_text_color(block.kind));
    let bg = rgba_color(block.style.effective_bg_color(block.kind));
    let border = rgba_color(block.style.effective_border_color(block.kind));
    let raw_size = block.style.effective_font_size();
    let preview_px = 12.0 + ((raw_size.saturating_sub(18)) as f32 / 27.0) * 7.5;
    let label_style = tok::TextStyle::new(preview_px, 600.0);

    let mut stage = col()
        .w_full()
        .min_w(0.0)
        .items_center()
        .justify_center()
        .gap(12.0)
        .px(16.0)
        .py(20.0)
        .radius(8.0)
        .fill(ui::sunken())
        .border(1.0, ui::line(0.10));

    if let Some(effect) = &block.style.play_effect {
        let tone = rgba_color(filter::named_poe_color(&effect.color));
        stage = stage.child(
            el().w(3.0)
                .h(18.0)
                .radius(1.5)
                .fill(tone.alpha(if block.disabled { 0.3 } else { 0.9 })),
        );
    }

    let mut nameplate = el()
        .max_w(320.0)
        .min_w(0.0)
        .px(14.0)
        .py(6.0)
        .radius(4.0)
        .fill(bg)
        .border(1.5, border)
        .child(
            text(block.preview_sample())
                .font(label_style)
                .color(fg)
                .single_line()
                .truncate_fade(),
        );
    if block.disabled {
        nameplate = nameplate.opacity(0.45);
    }
    stage = stage.child(nameplate);

    let mut chips = row().items_center().gap(6.0).flex_wrap().justify_center();
    chips = chips.child(ui::badge(format!("Size {raw_size}"), ui::text_secondary()));
    if let Some(icon_spec) = &block.style.minimap_icon {
        let tone = rgba_color(filter::named_poe_color(&icon_spec.color));
        chips = chips.child(ui::badge(
            format!("{} {}", icon_spec.color, icon_spec.shape),
            tone,
        ));
    }
    if let Some(effect) = &block.style.play_effect {
        let tone = rgba_color(filter::named_poe_color(&effect.color));
        chips = chips.child(ui::badge(
            if effect.temp {
                format!("{} temp beam", effect.color)
            } else {
                format!("{} beam", effect.color)
            },
            tone,
        ));
    }
    if let Some(sound) = &block.style.alert_sound {
        let txt = match sound.volume {
            Some(v) => format!("♪ {} ({v})", sound.label),
            None => format!("♪ {}", sound.label),
        };
        chips = chips.child(ui::badge(txt, ui::accent_soft()));
    } else if block.style.disable_drop_sound {
        chips = chips.child(ui::badge("Sound muted", ui::text_muted()));
    }
    stage.child(chips)
}

fn item_match_banner(m: &ItemMatch, parsed: &FilterFile) -> El {
    let (outcome_label, outcome_tone) = match m.matched_index {
        Some(idx) => {
            let kind = parsed.blocks[idx].kind;
            (
                format!("{} by Rule #{}", kind.label(), idx + 1),
                kind_colour(kind),
            )
        }
        None => ("No active rule matched".to_string(), ui::text_muted()),
    };

    let mut card = col()
        .w_full()
        .min_w(0.0)
        .gap(6.0)
        .px(16.0)
        .py(12.0)
        .fill(ui::raised())
        .child(
            row()
                .w_full()
                .items_center()
                .gap(8.0)
                .child(ui::eyebrow("Item test"))
                .child(ui::badge(outcome_label, outcome_tone))
                .child(el().grow(1.0))
                .child(
                    ui::icon_button(ui::Icon::Close)
                        .on_press(|s: &mut State| s.filter_test_match = None),
                ),
        )
        .child(
            text(m.item_title.clone())
                .font(ui::LABEL_ON)
                .color(ui::text_primary())
                .w_full()
                .min_w(0.0)
                .single_line()
                .truncate_fade(),
        )
        .child(
            text(m.item_facts.clone())
                .font(ui::CAPTION)
                .color(ui::text_secondary())
                .w_full()
                .min_w(0.0)
                .single_line()
                .truncate_fade(),
        );

    if !m.skipped_disabled.is_empty() {
        let first = m.skipped_disabled[0];
        card = card.child(
            row()
                .w_full()
                .items_center()
                .gap(6.0)
                .child(
                    text(format!(
                        "Skipped {} disabled earlier rule(s) (first: #{})",
                        m.skipped_disabled.len(),
                        first + 1
                    ))
                    .font(ui::CAPTION)
                    .color(ui::warn())
                    .grow(1.0)
                    .min_w(0.0),
                )
                .child(
                    ui::button(format!("Jump #{}", first + 1), ui::ButtonKind::Ghost)
                        .on_press(move |s: &mut State| s.filter_selected = Some(first)),
                ),
        );
    }

    if !m.assumed_conditions.is_empty() {
        card = card.child(
            text(format!(
                "Assumed true: {}",
                m.assumed_conditions.join(" · ")
            ))
            .font(ui::CAPTION)
            .color(ui::text_muted())
            .w_full()
            .min_w(0.0)
            .max_lines(2),
        );
    }

    card
}

fn inspector_pane(s: &State, parsed: &FilterFile) -> El {
    let mut pane = ui::pane().w(384.0).shrink().h_full().min_h(0.0);

    if let Some(m) = s.filter_test_match.as_ref() {
        pane = pane.child(item_match_banner(m, parsed)).child(ui::rule());
    }

    let selected = s
        .filter_selected
        .filter(|&i| i < parsed.blocks.len())
        .or_else(|| (!parsed.blocks.is_empty()).then_some(0));

    let Some(idx) = selected else {
        return pane.child(ui::empty_state(
            "Inspector",
            "No rules in filter",
            "Select a .filter file from the source bar above.",
        ));
    };

    let block = &parsed.blocks[idx];
    let disabled = block.disabled;
    let conditions = block.condition_pairs();
    let raw_preview = block
        .lines
        .iter()
        .map(|l| {
            let trimmed = l.trim_end_matches(&['\r', '\n'][..]);
            if disabled && !trimmed.trim().is_empty() {
                format!("#{trimmed}")
            } else {
                trimmed.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    let raw_for_copy = raw_preview.clone();

    let header = row()
        .w_full()
        .items_center()
        .gap(8.0)
        .px(16.0)
        .h(ui::CARD_HEAD)
        .child(
            text(format!("Rule #{}", idx + 1))
                .font(ui::HEADING)
                .color(ui::text_primary()),
        )
        .child(ui::badge(block.kind.label(), kind_colour(block.kind)))
        .child(el().grow(1.0))
        .child(
            ui::toggle(if disabled { "Disabled" } else { "Active" }, !disabled)
                .on_press(move |s: &mut State| toggle_block(s, idx)),
        );

    let mut body = col()
        .w_full()
        .min_w(0.0)
        .gap(16.0)
        .px(16.0)
        .pt(14.0)
        .pb(52.0);

    body = body
        .child(loot_preview_stage(block))
        .child(
            col()
                .w_full()
                .min_w(0.0)
                .gap(4.0)
                .child(
                    text(block.display_title())
                        .font(ui::HEADING)
                        .color(ui::text_primary())
                        .w_full()
                        .min_w(0.0)
                        .wrap(),
                )
                .child(
                    text(block.section.clone())
                        .font(ui::META)
                        .color(ui::text_muted())
                        .w_full()
                        .min_w(0.0)
                        .single_line()
                        .truncate_fade(),
                ),
        );

    if !conditions.is_empty() {
        let mut cond_list = col().w_full().min_w(0.0).gap(6.0);
        for (key, val) in &conditions {
            let mut card = col()
                .w_full()
                .min_w(0.0)
                .gap(2.0)
                .px(10.0)
                .py(7.0)
                .radius(6.0)
                .fill(ui::sunken())
                .border(1.0, ui::line(0.06))
                .child(
                    text(key.clone())
                        .font(ui::CAPTION)
                        .color(ui::text_muted()),
                );
            if !val.is_empty() {
                card = card.child(
                    text(val.clone())
                        .font(ui::CODE)
                        .color(ui::text_secondary())
                        .w_full()
                        .min_w(0.0)
                        .wrap(),
                );
            }
            cond_list = cond_list.child(card);
        }
        body = body.child(
            col()
                .w_full()
                .min_w(0.0)
                .gap(6.0)
                .child(ui::eyebrow("Conditions"))
                .child(cond_list),
        );
    }

    let raw_toggle = row()
        .w_full()
        .items_center()
        .gap(6.0)
        .child(
            row()
                .grow(1.0)
                .min_w(0.0)
                .h(28.0)
                .items_center()
                .gap(6.0)
                .px(6.0)
                .radius(6.0)
                .hover(ui::line(0.04))
                .hit()
                .cursor(Cursor::Pointer)
                .on_press(|s: &mut State| s.filter_show_raw = !s.filter_show_raw)
                .child(ui::icon(
                    if s.filter_show_raw {
                        ui::Icon::ChevronDown
                    } else {
                        ui::Icon::ChevronRight
                    },
                    13.0,
                    ui::text_muted(),
                ))
                .child(ui::eyebrow(if disabled {
                    "Raw syntax (commented out)"
                } else {
                    "Raw syntax"
                })),
        )
        .child(
            ui::button_with_icon(ui::Icon::Copy, "Copy", ui::ButtonKind::Ghost).on_press(
                move |s: &mut State| {
                    if crate::platform::copy_to_clipboard(&raw_for_copy) {
                        s.feedback_gen = s.feedback_gen.wrapping_add(1);
                        s.last_action = format!("Copied Rule #{}", idx + 1);
                    }
                },
            ),
        );

    let mut raw_section = col().w_full().min_w(0.0).gap(6.0).child(raw_toggle);
    if s.filter_show_raw {
        raw_section = raw_section.child(
            el().w_full()
                .min_w(0.0)
                .padding(10.0)
                .radius(6.0)
                .fill(ui::sunken())
                .border(1.0, ui::line(0.07))
                .child(
                    text(raw_preview)
                        .font(ui::CODE)
                        .color(if disabled {
                            ui::text_muted()
                        } else {
                            ui::text_secondary()
                        })
                        .w_full()
                        .min_w(0.0)
                        .wrap(),
                ),
        );
    }
    body = body.child(raw_section);

    pane.child(header)
        .child(ui::rule())
        .child(
            body.scroll(ScrollSpec { stick_bottom: false })
                .scroll_edge_fade(16.0)
                .grow(1.0)
                .min_h(0.0),
        )
}

pub fn page(s: &State, _t: &tok::Theme) -> El {
    let dirty = s
        .filter
        .as_ref()
        .map(|parsed| dirty_count(s, parsed))
        .unwrap_or(0);
    let apply_label = if dirty > 0 {
        format!("Apply ({dirty})")
    } else {
        "Apply".to_string()
    };

    let mut head_actions = row()
        .items_center()
        .gap(8.0)
        .child(
            ui::button_with_icon(ui::Icon::Paste, "Test item", ui::ButtonKind::Ghost)
                .help("Match the PoE2 item currently on your clipboard against this filter")
                .on_press(|s: &mut State| test_copied_item(s)),
        );
    if dirty > 0 {
        head_actions = head_actions.child(
            ui::button("Revert", ui::ButtonKind::Ghost).on_press(|s: &mut State| {
                let applied = s.filter_applied_keys.clone();
                if let Some(parsed) = s.filter.as_mut() {
                    parsed.restore_disabled(&applied);
                }
                sync_saved_disabled(s);
                s.filter_status = "Reverted unapplied toggles".into();
            }),
        );
    }
    head_actions = head_actions
        .child(
            ui::button("Apply + reload", ui::ButtonKind::Secondary)
                .on_press(|s: &mut State| apply(s, true)),
        )
        .child(
            ui::button_with_icon(ui::Icon::Check, apply_label, ui::ButtonKind::Primary)
                .on_press(|s: &mut State| apply(s, false)),
        );

    let head = ui::head_with(
        ui::page_head(
            "Filter",
            "Preview drop labels and toggle rules into a managed Edgar.filter.",
        ),
        head_actions,
    );

    let status = |s: &State| {
        if s.filter_status.is_empty() {
            "Rules toggle in the managed copy; the source file is never modified.".to_string()
        } else {
            s.filter_status.clone()
        }
    };

    let Some(parsed) = s.filter.as_ref() else {
        return col()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .gap(16.0)
            .child(head)
            .child(
                ui::pane()
                    .w_full()
                    .grow(1.0)
                    .min_h(0.0)
                    .child(ui::pane_head("Rules", "no filter loaded"))
                    .child(ui::rule())
                    .child(ui::empty_state(
                        "Loot filter",
                        "No filter loaded",
                        "Open a .filter file to preview drop labels and toggle rules. The original is never modified.",
                    ))
                    .child(ui::rule())
                    .child(
                        row()
                            .w_full()
                            .px(16.0)
                            .py(12.0)
                            .child(
                                ui::ghost_button("Find filters in the game folder")
                                    .on_press(|s: &mut State| load_newest(s)),
                            ),
                    ),
            )
            .child(ui::status_bar(
                &status(s),
                !s.filter_status.is_empty(),
            ));
    };

    let needle = s.filter_search.text.trim().to_ascii_lowercase();
    let matches: Vec<usize> = parsed
        .blocks
        .iter()
        .enumerate()
        .filter(|(_, b)| {
            if let Some(kind) = s.filter_kind {
                if b.kind != kind {
                    return false;
                }
            }
            if let Some(sec) = s.filter_section.as_deref() {
                if b.section != sec {
                    return false;
                }
            }
            if s.filter_disabled_only && !b.disabled {
                return false;
            }
            if s.filter_alerts_only && !b.style.has_alert() {
                return false;
            }
            if s.filter_rejects_only
                && !(b.kind == Kind::Hide && b.reject_label().is_some())
            {
                return false;
            }
            b.matches_query(&needle)
        })
        .map(|(i, _)| i)
        .collect();

    const MAX_ROWS: usize = 4000;
    let shown: Vec<usize> = matches.iter().take(MAX_ROWS).copied().collect();
    let shown_label = if shown.len() == matches.len() {
        format!("{} shown", shown.len())
    } else {
        format!("{} of {} shown", shown.len(), matches.len())
    };

    let available_filters = filter::list_in_game_folder();
    let mut source_chips = row()
        .grow(1.0)
        .min_w(0.0)
        .gap(6.0)
        .scroll_x()
        .scroll_edge_fade(20.0);
    for path in &available_filters {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "filter".into());
        let active = s.filter_path.as_ref() == Some(path);
        let p = path.clone();
        source_chips = source_chips
            .child(ui::chip(name, active).on_press(move |s: &mut State| open(s, p.clone())));
    }

    let mut source_bar = row()
        .w_full()
        .items_center()
        .gap(10.0)
        .px(16.0)
        .py(9.0)
        .child(text("Source").font(ui::META).color(ui::text_muted()))
        .child(source_chips);
    if dirty > 0 {
        source_bar = source_bar.child(ui::badge(format!("{dirty} unapplied"), ui::accent()));
    }
    if parsed.disabled_count() > 0 {
        source_bar = source_bar.child(
            ui::button("Enable all", ui::ButtonKind::Ghost).on_press(|s: &mut State| {
                if let Some(parsed) = s.filter.as_mut() {
                    for b in &mut parsed.blocks {
                        b.disabled = false;
                    }
                    sync_saved_disabled(s);
                    s.filter_status = "Re-enabled every rule in the managed filter".into();
                }
            }),
        );
    }
    source_bar = source_bar.child(
        ui::icon_button(ui::Icon::Refresh)
            .help("Reload newest filter in the PoE2 folder")
            .on_press(|s: &mut State| load_newest(s)),
    );

    let kind_bar = ui::segmented(
        &[
            ("All", s.filter_kind.is_none()),
            ("Show", s.filter_kind == Some(Kind::Show)),
            ("Hide", s.filter_kind == Some(Kind::Hide)),
        ],
        |s: &mut State, idx: usize| {
            s.filter_kind = match idx {
                1 => Some(Kind::Show),
                2 => Some(Kind::Hide),
                _ => None,
            };
        },
    );

    let mut search_box = ui::field("filter-search")
        .grow(1.0)
        .min_w(0.0)
        .child(
            row()
                .w_full()
                .items_center()
                .gap(6.0)
                .child(ui::icon(ui::Icon::Search, 14.0, ui::text_muted()))
                .child(
                    text_input(&s.filter_search, type_::LABEL)
                        .color(ui::text_primary())
                        .single_line()
                        .placeholder("Search items, conditions, sounds…", ui::text_muted())
                        .grow(1.0)
                        .min_w(0.0)
                        .on_edit(|s: &mut State| &mut s.filter_search),
                ),
        );
    if !s.filter_search.text.is_empty() {
        search_box = search_box.child(
            ui::icon_button(ui::Icon::Close)
                .on_press(|s: &mut State| s.filter_search.text.clear()),
        );
    }

    let search_bar = row()
        .w_full()
        .items_center()
        .gap(8.0)
        .px(16.0)
        .py(9.0)
        .flex_wrap()
        .child(search_box)
        .child(kind_bar)
        .child(
            ui::chip("Alerts", s.filter_alerts_only)
                .help("Rules with alert sound, beam, or minimap icon")
                .on_press(|s: &mut State| s.filter_alerts_only = !s.filter_alerts_only),
        )
        .child(
            ui::chip("Rejects", s.filter_rejects_only)
                .on_press(|s: &mut State| s.filter_rejects_only = !s.filter_rejects_only),
        )
        .child(
            ui::chip("Disabled", s.filter_disabled_only)
                .on_press(|s: &mut State| s.filter_disabled_only = !s.filter_disabled_only),
        );

    let controls_pane = ui::pane()
        .w_full()
        .child(source_bar)
        .child(ui::rule())
        .child(search_bar);

    let sections = parsed.sections();
    let mut section_chips = row()
        .w_full()
        .min_w(0.0)
        .gap(6.0)
        .px(16.0)
        .py(8.0)
        .scroll_x()
        .scroll_edge_fade(20.0)
        .child(
            ui::chip(format!("All ({})", parsed.blocks.len()), s.filter_section.is_none())
                .on_press(|s: &mut State| s.filter_section = None),
        );
    for sec in &sections {
        let active = s.filter_section.as_deref() == Some(sec.name.as_str());
        let short_name: String = if sec.name.chars().count() > 24 {
            let prefix: String = sec.name.chars().take(23).collect();
            format!("{}…", prefix.trim_end())
        } else {
            sec.name.clone()
        };
        let label = if sec.disabled > 0 {
            format!("{short_name} ({}/{})", sec.total - sec.disabled, sec.total)
        } else {
            format!("{short_name} ({})", sec.total)
        };
        let sec_name = sec.name.clone();
        section_chips = section_chips.child(
            ui::chip(label, active)
                .help(sec.name.clone())
                .on_press(move |s: &mut State| {
                    if s.filter_section.as_deref() == Some(sec_name.as_str()) {
                        s.filter_section = None;
                    } else {
                        s.filter_section = Some(sec_name.clone());
                    }
                }),
        );
    }

    let mut rules_head = ui::pane_head(
        "Rules",
        format!(
            "{shown_label} · {} active · {} disabled",
            parsed.enabled_count(),
            parsed.disabled_count()
        ),
    );
    if let Some(active_sec) = s.filter_section.clone() {
        let sec_stats = sections.iter().find(|sec| sec.name == active_sec);
        let any_enabled = sec_stats.is_some_and(|sec| sec.disabled < sec.total);
        let btn_label = if any_enabled {
            "Disable section"
        } else {
            "Enable section"
        };
        rules_head = rules_head.child(
            el().pr(12.0).child(
                ui::button(btn_label, ui::ButtonKind::Ghost).on_press(move |s: &mut State| {
                    toggle_section_blocks(s, &active_sec, any_enabled)
                }),
            ),
        );
    }

    let mut list = col().w_full().gap(4.0).px(10.0).py(8.0);
    let mut last_section: Option<&str> = None;
    for index in &shown {
        let block = &parsed.blocks[*index];
        if s.filter_section.is_none() && last_section != Some(block.section.as_str()) {
            last_section = Some(block.section.as_str());
            list = list.child(
                row()
                    .w_full()
                    .items_center()
                    .gap(10.0)
                    .px(8.0)
                    .pt(10.0)
                    .pb(4.0)
                    .child(ui::eyebrow(&block.section))
                    .child(el().grow(1.0).h(1.0).fill(ui::line(0.06))),
            );
        }

        let disabled = block.disabled;
        let idx = *index;
        let selected = s.filter_selected == Some(idx);

        let mut row_body = row()
            .grow(1.0)
            .min_w(0.0)
            .min_h(36.0)
            .items_center()
            .gap(10.0)
            .px(8.0)
            .radius(6.0)
            .hover(if selected {
                Color::TRANSPARENT
            } else {
                ui::line(0.04)
            })
            .hit()
            .cursor(Cursor::Pointer)
            .on_press(move |s: &mut State| {
                s.filter_selected = Some(idx);
            })
            .child(
                text(block.kind.label())
                    .font(ui::CAPTION)
                    .color(kind_colour(block.kind))
                    .w(40.0)
                    .shrink(),
            )
            .child(loot_label_mini(block));

        if let Some(hint) = block.row_hint() {
            row_body = row_body.child(
                text(hint)
                    .font(ui::CAPTION)
                    .color(ui::text_muted())
                    .grow(1.0)
                    .min_w(0.0)
                    .single_line()
                    .truncate_fade(),
            );
        } else {
            row_body = row_body.child(el().grow(1.0));
        }

        row_body = row_body.child(presentation_markers(block)).child(
            text(format!("#{}", index + 1))
                .font(ui::NUMBER)
                .color(ui::text_muted())
                .shrink(),
        );

        let item_row = row()
            .key(format!("filter-{index}"))
            .w_full()
            .min_h(44.0)
            .items_center()
            .gap(6.0)
            .px(8.0)
            .py(3.0)
            .radius(6.0)
            .fill(if selected {
                ui::raised()
            } else {
                Color::TRANSPARENT
            })
            .border(
                1.0,
                if selected {
                    ui::accent().alpha(0.32)
                } else {
                    Color::TRANSPARENT
                },
            )
            .child(
                el().size(28.0, 28.0)
                    .center()
                    .radius(6.0)
                    .hover(ui::line(0.06))
                    .hit()
                    .cursor(Cursor::Pointer)
                    .child(ui::tick(!disabled))
                    .on_press(move |s: &mut State| toggle_block(s, idx)),
            )
            .child(row_body);

        list = list.child(item_row);
    }

    if shown.is_empty() {
        list = list.child(ui::empty_state(
            "Loot filter",
            "No rule matches",
            "Clear the search or reset filters to list rules again.",
        ));
    }

    let rules_pane = ui::pane()
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .min_h(0.0)
        .child(rules_head)
        .child(ui::rule())
        .child(section_chips)
        .child(ui::rule())
        .child(
            list.scroll(ScrollSpec { stick_bottom: false })
                .scroll_edge_fade(16.0)
                .grow(1.0)
                .min_h(0.0),
        );

    let workspace = row()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(16.0)
        .child(rules_pane)
        .child(inspector_pane(s, parsed));

    col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(16.0)
        .child(head)
        .child(controls_pane)
        .child(workspace)
        .child(ui::status_bar(
            &status(s),
            !s.filter_status.is_empty(),
        ))
}
