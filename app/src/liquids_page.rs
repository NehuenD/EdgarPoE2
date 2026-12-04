//! The instilling page: the 13 liquids, and what you can make with the ones you own.

use rune::tok;
use rune::tok::type_;
use rune::{El, ScrollSpec, TextEdit, col, row, text, text_input};

use crate::app::State;
use crate::instilling::{self, EMOTIONS, Emotion, Recipe};
use crate::ui;

fn sync_owned_keys(s: &mut State) {
    s.liquid_owned = EMOTIONS
        .iter()
        .filter(|e| s.liquid_counts.get(e.key).copied().unwrap_or(0) > 0)
        .map(|e| e.key.to_string())
        .collect();
}

/// Reload the custom recipe table from disk and merge with built-in passive tree anoints.
pub fn reload(s: &mut State) {
    if s.liquid_counts.is_empty() && !s.liquid_owned.is_empty() {
        for key in &s.liquid_owned {
            if let Some(found) = instilling::emotion(key) {
                s.liquid_counts.insert(found.key.to_string(), 1);
            }
        }
    }
    match instilling::recipes() {
        Ok(custom) => {
            s.liquid_custom_recipes = custom;
            s.liquid_recipes = instilling::merged_recipes(&s.liquid_custom_recipes);
            s.liquid_status = format!(
                "{} recipes loaded ({} custom + {} built-in)",
                s.liquid_recipes.len(),
                s.liquid_custom_recipes.len(),
                instilling::builtin_recipes().len()
            );
        }
        Err(_) => {
            s.liquid_custom_recipes.clear();
            s.liquid_recipes = instilling::merged_recipes(&[]);
            s.liquid_status = if crate::features::LIQUIDS {
                format!(
                    "{} built-in anoint recipes loaded from the passive tree",
                    s.liquid_recipes.len()
                )
            } else {
                "No custom recipe file loaded".to_string()
            };
        }
    }
}

pub fn page(s: &State, _t: &tok::Theme) -> El {
    let owned_kinds = EMOTIONS
        .iter()
        .filter(|e| s.liquid_counts.get(e.key).copied().unwrap_or(0) > 0)
        .count();
    let owned_total: u32 = s.liquid_counts.values().copied().sum();

    // The tier ladder: adjust quantity of each liquid you own.
    let mut ladder = col().w_full().gap(1.0);
    for (index, emotion) in EMOTIONS.iter().enumerate() {
        let count = s.liquid_counts.get(emotion.key).copied().unwrap_or(0);
        let owned = count > 0;
        let key_dec = emotion.key.to_string();
        let key_inc = emotion.key.to_string();
        let unit_ex = if crate::features::ECONOMY
            && s.hud.online_enabled.load(std::sync::atomic::Ordering::Relaxed)
        {
            crate::economy::lookup_name(emotion.item).map(|m| m.exalted_value)
        } else {
            None
        };
        let mut line = row()
            .key(format!("liquid-{index}"))
            .w_full()
            .min_h(36.0)
            .items_center()
            .gap(8.0)
            .px(10.0)
            .py(4.0)
            .radius(6.0)
            .child(
                text(format!("T{:<2}", emotion.tier))
                    .font(ui::NUMBER)
                    .color(ui::text_muted())
                    .w(28.0),
            )
            .child(
                text(emotion.item)
                    .font(ui::BODY)
                    .color(if owned {
                        ui::text_primary()
                    } else {
                        ui::text_secondary()
                    })
                    .truncate_fade()
                    .grow(1.0)
                    .min_w(0.0),
            );
        if let Some(ex) = unit_ex {
            line = line.child(
                text(crate::economy::format_ex(ex))
                    .font(type_::MONO_CAPTION)
                    .color(ui::text_muted()),
            );
        }
        let mut line = line
            .child(
                ui::icon_button(ui::Icon::Minus).on_press(move |s: &mut State| {
                    let entry = s.liquid_counts.entry(key_dec.clone()).or_insert(0);
                    *entry = entry.saturating_sub(1);
                    if *entry == 0 {
                        s.liquid_counts.remove(&key_dec);
                    }
                    sync_owned_keys(s);
                    s.mark_state_dirty();
                }),
            )
            .child(
                text(count.to_string())
                    .font(ui::NUMBER)
                    .color(if owned { ui::accent() } else { ui::text_muted() })
                    .w(22.0),
            )
            .child(
                ui::icon_button(ui::Icon::Plus).on_press(move |s: &mut State| {
                    let entry = s.liquid_counts.entry(key_inc.clone()).or_insert(0);
                    *entry = (*entry + 1).min(999);
                    sync_owned_keys(s);
                    s.mark_state_dirty();
                }),
            );
        if owned {
            line = line.fill(ui::accent().alpha(0.08));
        }
        ladder = ladder.child(line);
        if index + 1 < EMOTIONS.len() {
            ladder = ladder.child(ui::rule());
        }
    }

    let mut owned_head = ui::pane_head(
        "Owned",
        format!("{owned_kinds} of {} kinds · {owned_total} total", EMOTIONS.len()),
    );
    if owned_total > 0 {
        owned_head = owned_head.child(
            ui::button("Reset", ui::ButtonKind::Ghost).on_press(|s: &mut State| {
                s.liquid_counts.clear();
                s.liquid_owned.clear();
                s.liquid_status = "Cleared owned liquid counts".into();
                s.mark_state_dirty();
            }),
        );
    }

    let left = ui::pane()
        .w(390.0)
        .min_w(390.0)
        .h_full()
        .min_h(0.0)
        .child(owned_head)
        .child(ui::rule())
        .child(
            ladder
                .scroll(ScrollSpec { stick_bottom: false })
                .scroll_edge_fade(14.0)
                .grow(1.0)
                .min_h(0.0)
                .padding(6.0),
        );

    let custom_count = s.liquid_custom_recipes.len();
    let query = s.liquid_search.text.clone();
    let filtered_with_tag: Vec<(Option<usize>, Recipe)> = s
        .liquid_recipes
        .iter()
        .enumerate()
        .filter(|(_, recipe)| instilling::matches_query(recipe, &query))
        .map(|(i, recipe)| {
            let custom_idx = if i < custom_count { Some(i) } else { None };
            (custom_idx, recipe.clone())
        })
        .collect();

    let only_recipes: Vec<Recipe> = filtered_with_tag.iter().map(|(_, r)| r.clone()).collect();
    let plan = instilling::plan_with_counts(&only_recipes, &s.liquid_counts);
    let ready_count = plan.iter().filter(|c| c.ready()).count();
    let visible: Vec<&instilling::Craftable> = plan
        .iter()
        .filter(|c| !s.liquid_craftable_only || c.ready())
        .collect();
    let custom_cards: Vec<(instilling::Craftable, usize)> = filtered_with_tag
        .iter()
        .filter_map(|(index, recipe)| {
            let index = (*index)?;
            instilling::plan_with_counts(std::slice::from_ref(recipe), &s.liquid_counts)
                .pop()
                .map(|card| (card, index))
        })
        .collect();
    let custom_indices = custom_card_indices(&visible, custom_cards);

    let search_bar = row()
        .w_full()
        .items_center()
        .gap(8.0)
        .px(12.0)
        .py(8.0)
        .child(ui::icon(ui::Icon::Search, 14.0, ui::text_muted()))
        .child(
            ui::field("liquid-search")
                .grow(1.0)
                .min_w(0.0)
                .h(30.0)
                .child(
                    text_input(&s.liquid_search, type_::LABEL)
                        .color(ui::text_primary())
                        .single_line()
                        .w_full()
                        .min_w(0.0)
                        .placeholder("Filter by notable, effect, or liquid", ui::text_muted())
                        .on_edit(|s: &mut State| &mut s.liquid_search),
                ),
        )
        .child(
            ui::chip("Craftable only", s.liquid_craftable_only).on_press(|s: &mut State| {
                s.liquid_craftable_only = !s.liquid_craftable_only;
            }),
        );

    let mut list = col().w_full();
    if visible.is_empty() {
        list = list.child(ui::empty_state(
            "Recipes",
            "No matching recipes",
            "Try clearing the filter or adding more liquids on the left.",
        ));
    } else {
        for (index, craftable) in visible.iter().take(200).enumerate() {
            let custom_idx = custom_indices.get(index).copied().flatten();
            let effect_line = craftable.lines.join(" · ");
            let mut pills = row().gap(4.0).items_center();
            let mut cost_ex = 0.0;
            let mut all_priced = crate::features::ECONOMY
                && s.hud.online_enabled.load(std::sync::atomic::Ordering::Relaxed)
                && !craftable.emotions.is_empty();
            for key in &craftable.emotions {
                let is_missing = craftable.missing.iter().any(|m| m.eq_ignore_ascii_case(key));
                pills = pills.child(ui::badge(
                    key.as_str(),
                    if is_missing { ui::text_muted() } else { ui::accent() },
                ));
                if all_priced {
                    if let Some(m) = instilling::emotion(key)
                        .and_then(|e| crate::economy::lookup_name(e.item))
                    {
                        cost_ex += m.exalted_value;
                    } else {
                        all_priced = false;
                    }
                }
            }
            if all_priced && cost_ex > 0.0 {
                pills = pills.child(ui::badge(
                    crate::economy::format_ex(cost_ex),
                    ui::accent_soft(),
                ));
            }
            let mut title_row = row()
                .w_full()
                .items_center()
                .gap(8.0)
                .child(
                    text(craftable.name.clone())
                        .font(if craftable.ready() { ui::LABEL_ON } else { ui::LABEL })
                        .color(if craftable.ready() {
                            ui::text_primary()
                        } else {
                            ui::text_secondary()
                        })
                        .truncate_fade()
                        .grow(1.0)
                        .min_w(0.0),
                )
                .child(pills);
            if let Some(cidx) = custom_idx {
                title_row = title_row.child(
                    ui::icon_button(ui::Icon::Close).on_press(move |s: &mut State| {
                        delete_recipe(s, cidx);
                    }),
                );
            } else if crate::features::TREE {
                let notable_name = craftable.name.clone();
                title_row = title_row.child(
                    ui::button("Tree", ui::ButtonKind::Ghost)
                        .help("Locate this notable on the Passive Tree")
                        .on_press(move |s: &mut State| {
                            if !crate::tree_page::focus_node_by_name(s, &notable_name) {
                                s.liquid_status = format!("Could not find `{notable_name}` on the tree");
                            }
                        }),
                );
            }
            title_row = title_row.child(if craftable.ready() {
                ui::badge("ready", ui::ok())
            } else {
                ui::badge(format!("-{}", craftable.missing.len()), ui::text_muted())
            });

            let mut card = col()
                .key(format!("recipe-{index}"))
                .w_full()
                .gap(4.0)
                .px(14.0)
                .py(8.0)
                .hover(ui::line(0.03))
                .child(title_row);
            if !effect_line.is_empty() {
                card = card.child(
                    text(effect_line)
                        .font(ui::META)
                        .color(ui::text_muted())
                        .truncate_fade()
                        .w_full()
                        .min_w(0.0),
                );
            }
            list = list.child(card);
            if index + 1 < visible.len().min(200) {
                list = list.child(ui::rule());
            }
        }
    }

    let right = ui::pane()
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0)
        .child(ui::pane_head(
            "Recipes",
            format!("{ready_count} ready · {} matching", visible.len()),
        ))
        .child(ui::rule())
        .child(search_bar)
        .child(ui::rule())
        .child(
            list.scroll(ScrollSpec { stick_bottom: false })
                .scroll_edge_fade(16.0)
                .grow(1.0)
                .min_h(0.0),
        );

    let head = ui::head_with(
        ui::page_head(
            "Liquids",
            "Tally your distilled emotions and see which notable anoints are ready to craft.",
        ),
        row()
            .items_center()
            .gap(8.0)
            .child(
                ui::button_with_icon(ui::Icon::Plus, "Add recipe", ui::ButtonKind::Ghost)
                    .on_press(|s: &mut State| {
                        if s.liquid_draft.is_none() {
                            s.liquid_draft = Some(Draft::new());
                            s.liquid_status = "Writing a recipe — pick three liquids".into();
                        }
                    }),
            )
            .child(
                ui::button_with_icon(ui::Icon::Refresh, "Reload", ui::ButtonKind::Secondary)
                    .on_press(|s: &mut State| reload(s)),
            ),
    );

    let status = if s.liquid_status.is_empty() {
        format!("{owned_kinds} of {} liquids marked as owned", EMOTIONS.len())
    } else {
        s.liquid_status.clone()
    };

    col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(16.0)
        .child(head)
        .child(
            row()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .gap(16.0)
                .child(left)
                .child({
                    let mut column = col().grow(1.0).min_w(0.0).min_h(0.0).gap(12.0);
                    if s.liquid_draft.is_some() {
                        column = column.child(draft_card(s));
                    }
                    column.child(right)
                }),
        )
        .child(ui::status_bar(&status, !s.liquid_status.is_empty()))
}

/// A recipe being written: a name and three emotion picks.
pub struct Draft {
    pub name: TextEdit,
    pub picks: [Option<usize>; 3],
}

impl Draft {
    pub fn new() -> Self {
        Self { name: TextEdit::new(""), picks: [None, None, None] }
    }
}

fn draft_card(s: &State) -> El {
    let Some(draft) = &s.liquid_draft else {
        return row();
    };
    let mut slots = col().w_full().gap(6.0);
    for slot in 0..3 {
        let mut chips = row().w_full().gap(4.0).flex_wrap();
        for (index, emotion) in EMOTIONS.iter().enumerate() {
            let active = draft.picks[slot] == Some(index);
            chips = chips.child(ui::chip(emotion.key, active).on_press(move |s: &mut State| {
                if let Some(draft) = s.liquid_draft.as_mut() {
                    draft.picks[slot] = Some(index);
                }
            }));
        }
        slots = slots.child(
            row()
                .w_full()
                .items_center()
                .gap(8.0)
                .child(
                    text(format!("{}", slot + 1))
                        .font(ui::NUMBER)
                        .color(ui::text_muted())
                        .w(14.0),
                )
                .child(chips.grow(1.0).min_w(0.0)),
        );
    }

    ui::card()
        .w_full()
        .child(ui::pane_head("New recipe", "three distinct liquids"))
        .child(ui::rule())
        .child(
            col()
                .w_full()
                .gap(8.0)
                .padding(14.0)
                .child(
                    ui::field("recipe-name").w_full().child(
                        text_input(&draft.name, type_::LABEL)
                            .color(ui::text_primary())
                            .single_line()
                            .w_full()
                            .min_w(0.0)
                            .placeholder("Recipe name", ui::text_muted())
                            .on_edit(|s: &mut State| {
                                &mut s
                                    .liquid_draft
                                    .as_mut()
                                    .expect("the draft is open while it is rendered")
                                    .name
                            }),
                    ),
                )
                .child(slots)
                .child(
                    row()
                        .w_full()
                        .items_center()
                        .gap(8.0)
                        .child(
                            ui::button("Add recipe", ui::ButtonKind::Primary)
                                .on_press(|s: &mut State| save_draft(s)),
                        )
                        .child(ui::button("Cancel", ui::ButtonKind::Ghost).on_press(
                            |s: &mut State| {
                                s.liquid_draft = None;
                                s.liquid_status = "Recipe cancelled".into();
                            },
                        )),
                ),
        )
}

fn save_draft(s: &mut State) {
    let Some(draft) = &s.liquid_draft else {
        return;
    };
    let emotions: Vec<String> = draft
        .picks
        .iter()
        .flatten()
        .map(|index| EMOTIONS[*index].key.to_string())
        .collect();
    let recipe = Recipe {
        name: draft.name.text.trim().to_string(),
        lines: Vec::new(),
        emotions,
    };
    if let Err(message) = instilling::validate_anoint(&recipe) {
        s.liquid_status = message;
        return;
    }
    let mut custom = s.liquid_custom_recipes.clone();
    custom.push(recipe);
    match instilling::save_recipes(&custom) {
        Ok(()) => {
            s.liquid_custom_recipes = custom;
            s.liquid_recipes = instilling::merged_recipes(&s.liquid_custom_recipes);
            s.liquid_draft = None;
            s.liquid_status = format!("Saved custom recipe ({} total)", s.liquid_recipes.len());
        }
        Err(error) => s.liquid_status = format!("Could not save: {error:#}"),
    }
}

fn delete_recipe(s: &mut State, index: usize) {
    if index >= s.liquid_custom_recipes.len() {
        return;
    }
    let removed = s.liquid_custom_recipes.remove(index);
    match instilling::save_recipes(&s.liquid_custom_recipes) {
        Ok(()) => {
            s.liquid_recipes = instilling::merged_recipes(&s.liquid_custom_recipes);
            s.liquid_status = format!("Removed {}", removed.name);
        }
        Err(error) => {
            s.liquid_custom_recipes.insert(index, removed);
            s.liquid_status = format!("Could not save: {error:#}");
        }
    }
}

/// Pair every shown card with the custom recipe it came from.
///
/// `plan_with_counts` sorts its output, so a card cannot say which recipe produced it.
/// Re-planning the custom recipes alone recovers their source index, and claiming the
/// matches in display order keeps a built-in that happens to share a name from offering a
/// delete button that would remove the user's own recipe.
fn custom_card_indices(
    plan: &[&instilling::Craftable],
    mut custom: Vec<(instilling::Craftable, usize)>,
) -> Vec<Option<usize>> {
    let mut indices = Vec::with_capacity(plan.len());
    for card in plan {
        let position = custom.iter().position(|(candidate, _)| candidate == *card);
        indices.push(position.map(|position| custom.remove(position).1));
    }
    indices
}

/// Tier of an emotion, for the ladder display.
#[allow(dead_code)]
fn tier_of(emotion: &Emotion) -> u8 {
    emotion.tier
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    fn owned(keys: &[&str]) -> BTreeMap<String, u32> {
        keys.iter().map(|key| ((*key).to_string(), 1)).collect()
    }

    /// The production pairing, over the merged list the page builds: custom recipes first,
    /// then the built-in table.
    fn delete_buttons(
        filtered: &[(Option<usize>, Recipe)],
        counts: &BTreeMap<String, u32>,
    ) -> Vec<Option<usize>> {
        let recipes: Vec<Recipe> = filtered.iter().map(|(_, recipe)| recipe.clone()).collect();
        let plan = instilling::plan_with_counts(&recipes, counts);
        let visible: Vec<&instilling::Craftable> = plan.iter().collect();
        let custom: Vec<(instilling::Craftable, usize)> = filtered
            .iter()
            .filter_map(|(index, recipe)| {
                let index = (*index)?;
                instilling::plan_with_counts(std::slice::from_ref(recipe), counts)
                    .pop()
                    .map(|card| (card, index))
            })
            .collect();
        custom_card_indices(&visible, custom)
    }

    #[test]
    fn a_built_in_recipe_cannot_take_a_custom_recipes_delete_button() {
        // A user recipe named after a notable, with that notable's own three liquids: the
        // value match put the delete button on both cards, and clicking the built-in one
        // deleted the user's recipe from disk.
        let custom = Recipe {
            name: "Fast Acting Toxins".into(),
            lines: vec!["+15% increased Skill Speed".into()],
            emotions: vec!["Paranoia".into(), "Greed".into(), "Isolation".into()],
        };
        let builtin = custom.clone();
        let counts = owned(&["Paranoia", "Greed", "Isolation"]);
        let filtered = vec![(Some(0), custom), (None, builtin)];
        assert_eq!(delete_buttons(&filtered, &counts), vec![Some(0), None]);
    }

    #[test]
    fn a_custom_recipe_with_non_canonical_keys_keeps_its_delete_button() {
        // `emotion()` accepts "ire" but the plan stores the canonical "Ire", so comparing
        // the two emotion lists never matched and the card showed the Tree button instead.
        let custom = Recipe {
            name: "Fast Acting Toxins".into(),
            lines: vec!["+15% increased Skill Speed".into()],
            emotions: vec!["ire".into(), "greed".into(), "isolation".into()],
        };
        let counts = owned(&["Ire", "Greed", "Isolation"]);
        let filtered = vec![(Some(0), custom)];
        assert_eq!(delete_buttons(&filtered, &counts), vec![Some(0)]);
    }
}
