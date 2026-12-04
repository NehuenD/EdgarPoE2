//! The crafting page: pick a base, set an item level, simulate orbs, essences, omens, desecration, and 1000x Chaos runs.

use rune::tok::{self, type_};
use rune::{El, ScrollSpec, col, row, text, text_input};

use crate::app::State;
use crate::crafting::{
    Affix, CraftOmen, ItemRarity, MAX_CHAOS_SIM, ModSource, Rng, apply_annul, apply_chaos,
    apply_desecrate, apply_essence, apply_exalt, catalog, display_mod_text, simulate,
    simulate_chaos_batch,
};
use crate::ui;

fn selected_base(s: &State) -> Option<&'static crate::crafting::Base> {
    let cat = catalog();
    s.craft_base
        .as_deref()
        .and_then(|id| cat.base(id))
        .or_else(|| cat.bases_of(&s.craft_class).first().copied())
}

fn push_history(s: &mut State) {
    if s.craft_history.len() >= 20 {
        s.craft_history.remove(0);
    }
    s.craft_history.push(s.craft_rolls.clone());
}

fn load_from_clipboard(s: &mut State) {
    let item = crate::platform::read_clipboard()
        .and_then(|txt| crate::itemtext::parse(&txt))
        .or_else(|| s.hud.last_item.lock().ok().and_then(|g| g.clone()));
    let Some(item) = item else {
        s.craft_status = "Copy an item in PoE2 with Ctrl+C (or press F12) first".into();
        return;
    };
    let Some((class, base_id, ilvl, rarity, rolls)) = catalog().import_from_item(&item) else {
        s.craft_status = format!("Could not match base `{}` in crafting catalogue", item.base_type);
        return;
    };
    push_history(s);
    let count = rolls.len();
    s.craft_class = class;
    s.craft_base = Some(base_id);
    s.craft_ilvl = ilvl;
    s.craft_rarity = rarity;
    s.craft_rolls = rolls;
    s.craft_sim_result = None;
    s.craft_status = format!("Loaded {} (iLvl {ilvl}, {count} mods)", item.title());
    s.feedback_gen = s.feedback_gen.wrapping_add(1);
    s.last_action = format!("Imported {}", item.title());
}

pub fn page(s: &State, _t: &tok::Theme) -> El {
    let cat = catalog();
    if cat.base_count() == 0 {
        return ui::pane()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .child(ui::empty_state(
                "Crafting",
                "Catalogue failed to load",
                "The bundled crafting data could not be parsed, so there is no pool to roll.",
            ));
    }

    let class = s.craft_class.clone();
    let bases = cat.bases_of(&class);

    let needle = s.craft_search.text.trim().to_ascii_lowercase();
    let filtered: Vec<&crate::crafting::Base> = bases
        .iter()
        .copied()
        .filter(|b| needle.is_empty() || b.name.to_ascii_lowercase().contains(&needle))
        .collect();

    let mut classes = row()
        .w_full()
        .gap(6.0)
        .scroll_x()
        .scroll_edge_fade(24.0);
    for name in cat.item_classes() {
        let active = name == class;
        let owned = name.to_string();
        classes = classes.child(
            ui::chip(name.to_string(), active).on_press(move |s: &mut State| {
                s.craft_class = owned.clone();
                s.craft_base = None;
                s.craft_rolls.clear();
                s.craft_history.clear();
                s.craft_sim_result = None;
                s.craft_essence_idx = 0;
                s.craft_status.clear();
            }),
        );
    }

    let mut base_list = col().w_full().gap(2.0);
    for base in filtered.iter().take(200) {
        let selected = s.craft_base.as_deref() == Some(base.id.as_str());
        let id = base.id.clone();
        let name = base.name.clone();
        let mut line = ui::list_row(format!("base-{}", base.id))
            .min_h(34.0)
            .child(
                text(name)
                    .font(ui::BODY)
                    .color(if selected {
                        ui::text_primary()
                    } else {
                        ui::text_secondary()
                    })
                    .truncate_fade()
                    .grow(1.0)
                    .min_w(0.0),
            )
            .on_press(move |s: &mut State| {
                s.craft_base = Some(id.clone());
                s.craft_rolls.clear();
                s.craft_history.clear();
                s.craft_sim_result = None;
                s.craft_essence_idx = 0;
                s.craft_status.clear();
            });
        if selected {
            line = line.fill(ui::raised());
        }
        base_list = base_list.child(line);
    }
    if filtered.is_empty() {
        base_list = base_list.child(
            col()
                .w_full()
                .center()
                .gap(6.0)
                .padding(24.0)
                .child(
                    text("No base matches")
                        .font(ui::TITLE)
                        .color(ui::text_primary()),
                )
                .child(
                    text("Clear the search field to list every base in this class.")
                        .font(ui::BODY)
                        .color(ui::text_secondary()),
                ),
        );
    }

    let selector = ui::pane()
        .w(320.0)
        .min_w(320.0)
        .h_full()
        .min_h(0.0)
        .child(ui::pane_head(
            "Base",
            format!("{} of {}", filtered.len().min(200), bases.len()),
        ))
        .child(ui::rule())
        .child(
            col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .gap(8.0)
                .padding(10.0)
                .child(
                    row()
                        .w_full()
                        .items_center()
                        .gap(8.0)
                        .px(2.0)
                        .child(ui::icon(ui::Icon::Search, 14.0, ui::text_muted()))
                        .child(
                            ui::field("craft-search")
                                .grow(1.0)
                                .min_w(0.0)
                                .h(30.0)
                                .child(
                                    text_input(&s.craft_search, type_::LABEL)
                                        .color(ui::text_primary())
                                        .single_line()
                                        .w_full()
                                        .min_w(0.0)
                                        .placeholder("Find a base", ui::text_muted())
                                        .on_edit(|s: &mut State| &mut s.craft_search),
                                ),
                        ),
                )
                .child(
                    base_list
                        .scroll(ScrollSpec { stick_bottom: false })
                        .scroll_edge_fade(14.0)
                        .grow(1.0)
                        .min_h(0.0),
                ),
        );

    let right = match selected_base(s) {
        None => ui::pane().grow(1.0).min_h(0.0).child(ui::empty_state(
            "Crafting",
            "Pick a base to begin",
            "Choose an item class and base on the left to inspect its affix pool.",
        )),
        Some(base) => {
            let (prefixes, suffixes) = cat.pool_counts(base, s.craft_ilvl);
            let all_essences = cat.essence_mods(base, s.craft_ilvl);
            let ess_needle = s.craft_essence_search.text.trim().to_ascii_lowercase();
            let essences: Vec<_> = all_essences
                .into_iter()
                .filter(|e| {
                    ess_needle.is_empty()
                        || display_mod_text(&e.text)
                            .to_ascii_lowercase()
                            .contains(&ess_needle)
                        || e.source_name.to_ascii_lowercase().contains(&ess_needle)
                })
                .collect();
            let ess_idx = if essences.is_empty() {
                0
            } else {
                s.craft_essence_idx % essences.len()
            };
            let ess_label = essences
                .get(ess_idx)
                .map(|e| format!("{}/{} · {}", ess_idx + 1, essences.len(), display_mod_text(&e.text)))
                .unwrap_or_else(|| "No matching essence".to_string());

            let mut ilvl_chips = row().items_center().gap(4.0);
            for &lvl in &[65u32, 75, 80, 82, 84] {
                ilvl_chips = ilvl_chips.child(
                    ui::chip(lvl.to_string(), s.craft_ilvl == lvl)
                        .on_press(move |s: &mut State| s.craft_ilvl = lvl),
                );
            }

            let item_header = row()
                .w_full()
                .items_center()
                .gap(6.0)
                .flex_wrap()
                .px(14.0)
                .pb(10.0)
                .child(
                    ui::button_with_icon(ui::Icon::Refresh, "Roll", ui::ButtonKind::Primary)
                        .on_press(|s: &mut State| {
                            let Some(base) = selected_base(s) else { return };
                            push_history(s);
                            s.craft_base = Some(base.id.clone());
                            s.craft_seed = s.craft_seed.wrapping_add(1);
                            let (pref, suff) = match s.craft_rarity {
                                ItemRarity::Magic => (1, 1),
                                ItemRarity::Rare => (3, 3),
                            };
                            let mut rng = Rng::new(s.craft_seed);
                            s.craft_rolls = simulate(
                                catalog(),
                                base,
                                s.craft_ilvl,
                                s.craft_rarity,
                                pref,
                                suff,
                                &mut rng,
                            );
                            s.craft_status = format!("Fresh roll (seed {})", s.craft_seed);
                        }),
                )
                .child(ui::button("Chaos", ui::ButtonKind::Secondary).on_press(|s: &mut State| {
                    let Some(base) = selected_base(s) else { return };
                    push_history(s);
                    s.craft_seed = s.craft_seed.wrapping_add(1);
                    let mut rng = Rng::new(s.craft_seed);
                    s.craft_rolls = apply_chaos(
                        catalog(),
                        base,
                        s.craft_ilvl,
                        s.craft_rarity,
                        &s.craft_rolls,
                        s.craft_omen,
                        &mut rng,
                    );
                    s.craft_status = format!("Applied Chaos ({})", s.craft_omen.label());
                }))
                .child(ui::button("Exalt", ui::ButtonKind::Secondary).on_press(|s: &mut State| {
                    let Some(base) = selected_base(s) else { return };
                    s.craft_seed = s.craft_seed.wrapping_add(1);
                    let mut rng = Rng::new(s.craft_seed);
                    if let Some(added) = apply_exalt(
                        catalog(),
                        base,
                        s.craft_ilvl,
                        s.craft_rarity,
                        &s.craft_rolls,
                        s.craft_omen,
                        &mut rng,
                    ) {
                        push_history(s);
                        s.craft_status = format!("Exalted: {}", added.text);
                        s.craft_rolls.push(added);
                    } else {
                        s.craft_status = "No open slot or eligible mod for Exalt".into();
                    }
                }))
                .child(ui::button("Annul", ui::ButtonKind::Secondary).on_press(|s: &mut State| {
                    push_history(s);
                    s.craft_seed = s.craft_seed.wrapping_add(1);
                    let mut rng = Rng::new(s.craft_seed);
                    let before = s.craft_rolls.len();
                    s.craft_rolls = apply_annul(&s.craft_rolls, s.craft_omen, &mut rng);
                    s.craft_status = if s.craft_rolls.len() < before {
                        "Annulled one unlocked modifier".into()
                    } else {
                        "Nothing unlocked to annul".into()
                    };
                }))
                .child(ui::button("Desecrate", ui::ButtonKind::Secondary).on_press(|s: &mut State| {
                    let Some(base) = selected_base(s) else { return };
                    s.craft_seed = s.craft_seed.wrapping_add(1);
                    let mut rng = Rng::new(s.craft_seed);
                    if let Some(added) = apply_desecrate(
                        catalog(),
                        base,
                        s.craft_ilvl,
                        s.craft_rarity,
                        &s.craft_rolls,
                        s.craft_omen,
                        &mut rng,
                    ) {
                        push_history(s);
                        s.craft_status = format!("Desecrated: {}", added.text);
                        s.craft_rolls.push(added);
                    } else {
                        s.craft_status = "No open slot or desecrated mod for this base".into();
                    }
                }))
                .child(ui::button("Undo", ui::ButtonKind::Ghost).on_press(|s: &mut State| {
                    if let Some(prev) = s.craft_history.pop() {
                        s.craft_rolls = prev;
                        s.craft_status = "Undid last crafting step".into();
                    }
                }));

            let mut item = ui::pane()
                .w_full()
                .child(ui::pane_head(base.name.as_str(), base.item_class.as_str()))
                .child(ui::rule())
                .child(
                    row()
                        .w_full()
                        .items_center()
                        .gap(10.0)
                        .flex_wrap()
                        .px(14.0)
                        .py(10.0)
                        .child(
                            ui::stepper(
                                "iLvl",
                                s.craft_ilvl.to_string(),
                                |s: &mut State| {
                                    s.craft_ilvl = s.craft_ilvl.saturating_sub(1).max(1)
                                },
                                |s: &mut State| s.craft_ilvl = (s.craft_ilvl + 1).min(100),
                            )
                            .w(188.0),
                        )
                        .child(ilvl_chips)
                        .child(ui::segmented(
                            &[
                                ("Magic", s.craft_rarity == ItemRarity::Magic),
                                ("Rare", s.craft_rarity == ItemRarity::Rare),
                            ],
                            |s: &mut State, index: usize| {
                                s.craft_rarity = if index == 0 {
                                    ItemRarity::Magic
                                } else {
                                    ItemRarity::Rare
                                };
                                s.craft_rolls.clear();
                            },
                        ))
                        .child(ui::segmented(
                            &CraftOmen::ALL.map(|o| (o.label(), s.craft_omen == o))[..],
                            |s: &mut State, index: usize| s.craft_omen = CraftOmen::ALL[index],
                        )),
                );
            if crate::features::CRAFTING_ESSENCES {
                item = item.child(item_header).child(
                    row()
                        .w_full()
                        .items_center()
                        .gap(6.0)
                        .px(14.0)
                        .pb(10.0)
                        .child(
                            ui::field("craft-essence-search")
                                .w(130.0)
                                .h(28.0)
                                .child(
                                    text_input(&s.craft_essence_search, type_::LABEL)
                                        .color(ui::text_primary())
                                        .single_line()
                                        .w_full()
                                        .min_w(0.0)
                                        .placeholder("Filter essences", ui::text_muted())
                                        .on_edit(|s: &mut State| &mut s.craft_essence_search),
                                ),
                        )
                        .child(
                            ui::icon_button(ui::Icon::ChevronLeft).on_press(|s: &mut State| {
                                s.craft_essence_idx = s.craft_essence_idx.saturating_sub(1);
                            }),
                        )
                        .child(
                            ui::button("Essence", ui::ButtonKind::Secondary).on_press(|s: &mut State| {
                                let Some(base) = selected_base(s) else { return };
                                let needle = s.craft_essence_search.text.trim().to_ascii_lowercase();
                                let ess: Vec<_> = catalog()
                                    .essence_mods(base, s.craft_ilvl)
                                    .into_iter()
                                    .filter(|e| {
                                        needle.is_empty()
                                            || display_mod_text(&e.text)
                                                .to_ascii_lowercase()
                                                .contains(&needle)
                                            || e.source_name.to_ascii_lowercase().contains(&needle)
                                    })
                                    .collect();
                                let Some(picked) = ess.get(s.craft_essence_idx % ess.len().max(1)) else {
                                    s.craft_status = "No essence mod for this base/iLvl".into();
                                    return;
                                };
                                push_history(s);
                                s.craft_rarity = ItemRarity::Rare;
                                s.craft_seed = s.craft_seed.wrapping_add(1);
                                let mut rng = Rng::new(s.craft_seed);
                                s.craft_rolls = apply_essence(
                                    catalog(),
                                    base,
                                    s.craft_ilvl,
                                    &s.craft_rolls,
                                    &picked.id,
                                    &mut rng,
                                );
                                s.craft_status = format!("Applied Essence: {}", display_mod_text(&picked.text));
                            }),
                        )
                        .child(
                            ui::icon_button(ui::Icon::ChevronRight).on_press(|s: &mut State| {
                                s.craft_essence_idx = s.craft_essence_idx.wrapping_add(1);
                            }),
                        )
                        .child(
                            text(ess_label)
                                .font(ui::META)
                                .color(ui::text_secondary())
                                .truncate_fade()
                                .grow(1.0)
                                .min_w(0.0),
                        )
                        .child(
                            text(format!("{prefixes}P · {suffixes}S"))
                                .font(ui::NUMBER)
                                .color(ui::text_muted()),
                        ),
                );
            } else {
                item = item.child(
                    item_header
                        .child(rune::el().grow(1.0))
                        .child(
                            text(format!("{prefixes}P · {suffixes}S"))
                                .font(ui::NUMBER)
                                .color(ui::text_muted()),
                        ),
                );
            }

            let mut rolls = col().w_full();
            for (i, roll) in s.craft_rolls.iter().enumerate() {
                let (label, colour) = match roll.affix {
                    Affix::Prefix => ("Prefix", ui::accent()),
                    Affix::Suffix => ("Suffix", ui::ok()),
                };
                let src_badge = match roll.source {
                    ModSource::Essence => Some(ui::badge("Essence", ui::accent_soft())),
                    ModSource::Desecrated => Some(ui::badge("Desecrated", ui::warn())),
                    ModSource::Normal => None,
                };
                let mut r_row = row()
                    .key(format!("roll-{i}"))
                    .w_full()
                    .min_h(40.0)
                    .items_center()
                    .gap(8.0)
                    .px(14.0)
                    .py(6.0)
                    .child(ui::badge(label, colour));
                if let Some(sb) = src_badge {
                    r_row = r_row.child(sb);
                }
                r_row = r_row
                    .child(ui::badge(format!("iLvl {}", roll.required_level), ui::text_muted()))
                    .child(
                        text(roll.text.clone())
                            .font(ui::BODY)
                            .color(ui::text_primary())
                            .truncate_fade()
                            .grow(1.0)
                            .min_w(0.0),
                    )
                    .child(
                        ui::chip(if roll.locked { "Locked" } else { "Lock" }, roll.locked)
                            .on_press(move |s: &mut State| {
                                if let Some(entry) = s.craft_rolls.get_mut(i) {
                                    entry.locked = !entry.locked;
                                }
                            }),
                    )
                    .child(ui::icon_button(ui::Icon::Close).on_press(move |s: &mut State| {
                        if i < s.craft_rolls.len() {
                            push_history(s);
                            s.craft_rolls.remove(i);
                        }
                    }));
                rolls = rolls.child(r_row);
                if i + 1 < s.craft_rolls.len() {
                    rolls = rolls.child(ui::rule());
                }
            }

            let roll_count = s.craft_rolls.len();
            let roll_body = if s.craft_show_pool {
                let pool = cat.eligible_pool(base, s.craft_ilvl);
                let taken = crate::crafting::occupied_groups(cat, &s.craft_rolls);
                let p_count = s.craft_rolls.iter().filter(|r| r.affix == Affix::Prefix).count();
                let s_count = s.craft_rolls.iter().filter(|r| r.affix == Affix::Suffix).count();
                let mut pool_list = col().w_full();
                for (n, (def, weight)) in pool.iter().take(120).enumerate() {
                    let (side_lbl, side_col) = match def.affix {
                        Affix::Prefix => ("Prefix", ui::accent()),
                        Affix::Suffix => ("Suffix", ui::ok()),
                    };
                    let blocked_group = def.groups.iter().any(|g| taken.contains(g));
                    let side_full = match def.affix {
                        Affix::Prefix => p_count >= s.craft_rarity.max_prefixes(),
                        Affix::Suffix => s_count >= s.craft_rarity.max_suffixes(),
                    };
                    let mod_id = def.id.clone();
                    let label = display_mod_text(&def.text);
                    pool_list = pool_list.child(
                        row()
                            .key(format!("pool-{n}"))
                            .w_full()
                            .min_h(36.0)
                            .items_center()
                            .gap(8.0)
                            .px(14.0)
                            .py(5.0)
                            .child(ui::badge(side_lbl, side_col))
                            .child(ui::badge(format!("w {weight}"), ui::text_muted()))
                            .child(ui::badge(format!("iLvl {}", def.required_level), ui::text_muted()))
                            .child(
                                text(label.clone())
                                    .font(ui::META)
                                    .color(if blocked_group { ui::text_muted() } else { ui::text_primary() })
                                    .truncate_fade()
                                    .grow(1.0)
                                    .min_w(0.0),
                            )
                            .child(
                                ui::button(
                                    if blocked_group { "Group" } else if side_full { "Full" } else { "+ Add" },
                                    ui::ButtonKind::Ghost,
                                )
                                .on_press(move |s: &mut State| {
                                    let Some(def) = catalog().eligible_pool(
                                        selected_base(s).expect("base exists while viewing pool"),
                                        s.craft_ilvl,
                                    ).into_iter().find(|(m, _)| m.id == mod_id).map(|(m, _)| m.clone()) else {
                                        return;
                                    };
                                    let p_now = s.craft_rolls.iter().filter(|r| r.affix == Affix::Prefix).count();
                                    let s_now = s.craft_rolls.iter().filter(|r| r.affix == Affix::Suffix).count();
                                    let side_ok = match def.affix {
                                        Affix::Prefix => p_now < s.craft_rarity.max_prefixes(),
                                        Affix::Suffix => s_now < s.craft_rarity.max_suffixes(),
                                    };
                                    let taken_now = crate::crafting::occupied_groups(catalog(), &s.craft_rolls);
                                    if !side_ok || def.groups.iter().any(|g| taken_now.contains(g)) {
                                        s.craft_status = "Slot full or modifier group already on item".into();
                                        return;
                                    }
                                    push_history(s);
                                    let rolled = crate::crafting::rolled_from_def(&def);
                                    s.craft_status = format!("Added: {}", rolled.text);
                                    s.craft_rolls.push(rolled);
                                }),
                            ),
                    );
                    if n + 1 < pool.len().min(120) {
                        pool_list = pool_list.child(ui::rule());
                    }
                }
                pool_list
            } else if roll_count == 0 {
                ui::empty_state(
                    "Rolls",
                    "Ready at the bench",
                    if crate::features::CRAFTING_ESSENCES {
                        "Use Roll, Chaos, Exalt, Annul, Desecrate, or an Essence from the bar above."
                    } else {
                        "Use Roll, Chaos, Exalt, Annul, or Desecrate from the bar above."
                    },
                )
            } else {
                rolls
            };

            let mut sim_bar = row()
                .w_full()
                .items_center()
                .gap(8.0)
                .px(14.0)
                .py(8.0)
                .child(
                    ui::field("craft-sim-target")
                        .w(210.0)
                        .h(30.0)
                        .child(
                            text_input(&s.craft_sim_target, type_::LABEL)
                                .color(ui::text_primary())
                                .single_line()
                                .w_full()
                                .min_w(0.0)
                                .placeholder("Target mod (e.g. Life)", ui::text_muted())
                                .on_edit(|s: &mut State| &mut s.craft_sim_target),
                        ),
                )
                .child(
                    ui::button(format!("Sim {MAX_CHAOS_SIM}x"), ui::ButtonKind::Secondary)
                        .on_press(|s: &mut State| {
                            let Some(base) = selected_base(s) else { return };
                            let locked: Vec<_> =
                                s.craft_rolls.iter().filter(|r| r.locked).cloned().collect();
                            s.craft_seed = s.craft_seed.wrapping_add(1);
                            let mut rng = Rng::new(s.craft_seed);
                            let res = simulate_chaos_batch(
                                catalog(),
                                base,
                                s.craft_ilvl,
                                s.craft_rarity,
                                &s.craft_sim_target.text,
                                &locked,
                                s.craft_omen,
                                MAX_CHAOS_SIM,
                                &mut rng,
                            );
                            s.craft_status = format!(
                                "Simulated {} Chaos: {} hits ({:.1}%)",
                                res.attempts,
                                res.hits,
                                res.hit_rate * 100.0
                            );
                            s.craft_sim_result = Some(res);
                        }),
                );
            if let Some(res) = &s.craft_sim_result {
                let avg = res
                    .avg_attempts
                    .map(|a| format!("~{a:.1} avg"))
                    .unwrap_or_else(|| "no hits".into());
                sim_bar = sim_bar.child(
                    text(format!("{}/{} hits ({:.1}% · {avg})", res.hits, res.attempts, res.hit_rate * 100.0))
                        .font(ui::META)
                        .color(if res.hits > 0 { ui::ok() } else { ui::text_muted() })
                        .truncate_fade()
                        .grow(1.0)
                        .min_w(0.0),
                );
                if res.sample_hit.is_some() {
                    sim_bar = sim_bar.child(ui::button("Apply hit", ui::ButtonKind::Ghost).on_press(
                        |s: &mut State| {
                            if let Some(hit) = s.craft_sim_result.as_ref().and_then(|r| r.sample_hit.clone()) {
                                push_history(s);
                                s.craft_rolls = hit;
                            }
                        },
                    ));
                }
            }

            let rolls_pane = ui::pane()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .child(
                    ui::pane_head(
                        if s.craft_show_pool { "Eligible pool" } else { "Rolls" },
                        format!("{roll_count} affixes · simulation {}", s.craft_seed),
                    )
                    .child(
                        ui::chip(
                            if s.craft_show_pool { "Back to rolls" } else { "Browse pool" },
                            s.craft_show_pool,
                        )
                        .on_press(|s: &mut State| s.craft_show_pool = !s.craft_show_pool),
                    ),
                )
                .child(ui::rule())
                .child(
                    roll_body
                        .scroll(ScrollSpec { stick_bottom: false })
                        .scroll_edge_fade(14.0)
                        .grow(1.0)
                        .min_h(0.0),
                )
                .child(ui::rule())
                .child(sim_bar);

            col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .gap(14.0)
                .child(item)
                .child(rolls_pane)
        }
    };

    let head = ui::head_with(
        ui::page_head(
            "Craft",
            if crate::features::CRAFTING_ESSENCES {
                "Weighted crafting bench — Essences, Omens, Desecration, locks, and 1,000× Chaos trials."
            } else {
                "Weighted crafting bench — Omens, Desecration, locks, and 1,000× Chaos trials."
            },
        ),
        ui::button_with_icon(ui::Icon::Paste, "Load clipboard", ui::ButtonKind::Secondary)
            .help("Import the item currently copied from PoE2 (Ctrl+C or last F12 item)")
            .on_press(|s: &mut State| load_from_clipboard(s)),
    );

    col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(14.0)
        .child(head)
        .child(classes)
        .child(
            row()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .gap(16.0)
                .child(selector)
                .child(right),
        )
        .child(ui::status_bar(
            if s.craft_status.is_empty() {
                "Spawn weights are model estimates, not verified GGG drop odds."
            } else {
                &s.craft_status
            },
            !s.craft_status.is_empty(),
        ))
}
