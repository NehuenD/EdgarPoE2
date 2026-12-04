//! The build screen: paste a Path of Building export code, see the build.
//!
//! Display only — no stat calculation. This reads the *export format*, which carries
//! the class, the allocated passives, the gems and the equipped items.

use std::collections::{BTreeSet, HashSet};

use rune::tok::{self, type_};
use rune::{El, ScrollSpec, col, el, row, text, text_input};

use crate::app::State;
use crate::build::{self, Build};
use crate::ui;

pub fn import(s: &mut State) {
    let code = s.build_code.text.clone();
    if code.trim().is_empty() {
        s.build_status = "Paste a Path of Building export code first".into();
        return;
    }
    match build::import(&code) {
        Ok(parsed) => {
            // The summary pane already shows the build; the status line is the event.
            s.mark_state_dirty();
            s.build_status = if crate::features::TREE {
                format!(
                    "Imported — {} passives highlighted on the Tree page",
                    parsed.nodes.len()
                )
            } else {
                format!(
                    "Imported — {} passives loaded from build",
                    parsed.nodes.len()
                )
            };
            s.build_allocated = parsed.nodes.iter().copied().collect();
            if crate::features::TREE {
                // Select the build's class and ascendancy, so the tree shows the
                // cluster the build actually allocates in — and only that one.
                let (class, ascendancy) = crate::tree::select_from_build(
                    parsed.class.as_deref(),
                    parsed.ascendancy.as_deref(),
                );
                if let Some(class) = class {
                    // A build may carry no ascendancy (or one this tree does not
                    // know). The centre is never left empty: fall back to the
                    // class's first, which the chips can then change.
                    let ascendancy =
                        ascendancy.or_else(|| crate::tree::first_ascendancy(class));
                    crate::tree::plan_with(|plan| {
                        plan.class = class;
                        plan.ascendancy = ascendancy;
                        // The plan may hold passives of the class/ascendancy it showed
                        // a moment ago; they are off canvas for this build's cluster.
                        crate::tree::prune_allocations(plan);
                    });
                }
            }
            if let Ok(mut guard) = s.hud.build_items.lock() {
                *guard = parsed.items.clone();
            }
            s.hud.item_version.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            s.build = Some(parsed);
        }
        Err(error) => {
            s.build_status = format!("Could not read that code: {error:#}");
            s.build = None;
            s.build_allocated.clear();
            if let Ok(mut guard) = s.hud.build_items.lock() {
                guard.clear();
            }
        }
    }
}

// ------------------------------------------------------------------- plan diff

/// How an imported build's passives compare with the user's current plan.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Diff {
    /// Planned points the build allocates too (the intersection).
    pub matching: usize,
    /// Planned points the build does not allocate.
    pub missing: usize,
    /// Build points the plan does not allocate.
    pub extra: usize,
    /// `missing`, sorted ascending and capped at [`DIFF_LIST_LIMIT`] for display.
    pub missing_nodes: Vec<u32>,
    /// `extra`, sorted ascending and capped at [`DIFF_LIST_LIMIT`] for display.
    pub extra_nodes: Vec<u32>,
}

/// The longest node list a strip renders. [`Diff::matching`], [`Diff::missing`] and
/// [`Diff::extra`] always count the full sets; only the two vectors are capped.
pub const DIFF_LIST_LIMIT: usize = 40;

/// Compare a build's passive node ids with the plan's allocation.
///
/// Set semantics, not list semantics: a build that names a node twice counts it once.
/// `matching + missing` is the plan and `matching + extra` is the build. Node ids are
/// sorted, so the same inputs always render the same strip.
pub fn diff_against_plan(build: &Build, plan_allocated: &HashSet<u32>) -> Diff {
    let build_nodes: BTreeSet<u32> = build.nodes.iter().copied().collect();
    let mut diff = Diff::default();

    // `build_nodes` is ordered, so `extra_nodes` comes out sorted.
    for &node in &build_nodes {
        if plan_allocated.contains(&node) {
            diff.matching += 1;
        } else {
            diff.extra_nodes.push(node);
        }
    }
    diff.extra = diff.extra_nodes.len();

    let mut missing: Vec<u32> = plan_allocated
        .iter()
        .copied()
        .filter(|node| !build_nodes.contains(node))
        .collect();
    missing.sort_unstable();
    diff.missing = missing.len();
    diff.missing_nodes = missing;

    diff.missing_nodes.truncate(DIFF_LIST_LIMIT);
    diff.extra_nodes.truncate(DIFF_LIST_LIMIT);
    diff
}

/// Replace the shared plan's allocation with the imported build's points.
///
/// This is the simple, honest option: the button's label states the consequence
/// ("replaces your plan") and the first click acts. A hidden two-click confirmation
/// would need a `State` field this file may not add, or a process-wide static shared by
/// every window and every headless test scene — and a stale armed flag is worse than a
/// label that tells the truth. The plan's own status line records what ran.
fn apply_to_plan(s: &mut State) {
    let Some(build) = s.build.as_ref() else { return };
    let title = build.title();
    let nodes = s.build_allocated.clone();
    if nodes.is_empty() {
        s.build_status = "That build allocates no passives — nothing to apply".into();
        return;
    }
    let count = nodes.len();
    let replaced = crate::tree::plan_snapshot().allocated.len();
    crate::tree::plan_with(|plan| {
        plan.allocated = nodes;
        plan.status = format!("Applied the imported build ({title}) — {count} passives");
    });
    s.build_status = format!("Applied — your plan now has {count} passives (replaced {replaced})");
    s.mark_state_dirty();
}

/// The compact strip under the import summary: the comparison sentence, the node ids
/// behind the counts, and the one destructive action on the page.
fn diff_strip(diff: &Diff, plan_total: usize) -> El {
    let message = if plan_total == 0 {
        format!(
            "Your plan has no points yet · this build allocates {} passives",
            diff.matching + diff.extra
        )
    } else {
        format!(
            "{} of your {} planned points are in this build · {} missing · {} not in your plan",
            diff.matching, plan_total, diff.missing, diff.extra
        )
    };

    let mut facts = col()
        .gap(3.0)
        .grow(1.0)
        .min_w(0.0)
        .child(
            text(message)
                .font(ui::META)
                .color(ui::text_secondary())
                .truncate_fade()
                .single_line(),
        );
    if let Some(line) = node_line("Missing from the build", &diff.missing_nodes, diff.missing) {
        facts = facts.child(
            text(line)
                .font(ui::CAPTION)
                .color(ui::warn())
                .truncate_fade()
                .single_line(),
        );
    }
    if let Some(line) = node_line("Only in the build", &diff.extra_nodes, diff.extra) {
        facts = facts.child(
            text(line)
                .font(ui::CAPTION)
                .color(ui::text_muted())
                .truncate_fade()
                .single_line(),
        );
    }

    ui::pane().w_full().child(
        row()
            .w_full()
            .items_center()
            .gap(16.0)
            .px(16.0)
            .py(10.0)
            .child(facts)
            .child(
                ui::button("Apply (replaces your plan)", ui::ButtonKind::Ghost)
                    .on_press(|s: &mut State| apply_to_plan(s)),
            ),
    )
}

/// `"label: Name 1, Name 2 · +N more"`, resolving node hashes to passive names when known.
fn node_line(label: &str, shown: &[u32], total: usize) -> Option<String> {
    if shown.is_empty() {
        return None;
    }
    let t = crate::tree::tree();
    let names = shown
        .iter()
        .take(12)
        .map(|id| {
            t.node(*id)
                .map(|n| n.name.clone())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| format!("#{id}"))
        })
        .collect::<Vec<_>>()
        .join(", ");
    let more = total.saturating_sub(shown.len().min(12));
    Some(if more == 0 {
        format!("{label}: {names}")
    } else {
        format!("{label}: {names} · +{more} more")
    })
}


pub fn install_ggg_build(s: &mut State) {
    let raw = build::strip_quotes(&s.ggg_build_path.text);
    if raw.is_empty() {
        s.ggg_build_status = "Paste a path to a .build, .json, or .zip file first".into();
        return;
    }
    let path = std::path::Path::new(raw);
    match build::install_ggg_build(path) {
        Ok(dest) => {
            s.ggg_build_status = format!("Installed to {}", dest.display());
        }
        Err(error) => {
            s.ggg_build_status = format!("Could not install: {error:#}");
        }
    }
}

pub fn page(s: &State, _t: &tok::Theme) -> El {
    let head = ui::page_head(
            "Build",
            "Inspect a Path of Building code — class, passives, gems, and gear at a glance.",
        );

    let ggg_folder = build::ggg_builds_folder();
    let installed_names = ggg_folder
        .as_deref()
        .map(build::list_ggg_builds)
        .unwrap_or_default();
    let installed_count = installed_names.len();
    let mut ggg_card = ui::pane()
        .w_full()
        .child(ui::pane_head(
            "In-game Build Planner (.build)",
            if installed_count > 0 {
                format!("{installed_count} installed in PoE2 Builds folder")
            } else {
                "install into Documents\\My Games\\Path of Exile 2\\Builds".to_string()
            },
        ))
        .child(ui::rule())
        .child(
            row()
                .w_full()
                .items_center()
                .gap(10.0)
                .px(16.0)
                .py(10.0)
                .child(
                    ui::field("ggg-build-path")
                        .grow(1.0)
                        .min_w(0.0)
                        .h(32.0)
                        .child(
                            text_input(&s.ggg_build_path, type_::MONO_CAPTION)
                                .color(ui::text_primary())
                                .single_line()
                                .w_full()
                                .min_w(0.0)
                                .placeholder("Path to .build / .json / .zip file", ui::text_muted())
                                .on_edit(|s: &mut State| &mut s.ggg_build_path),
                        ),
                )
                .child(
                    ui::button("Install to PoE2", ui::ButtonKind::Secondary)
                        .on_press(|s: &mut State| install_ggg_build(s)),
                ),
        );
    if !installed_names.is_empty() {
        let mut chips = row().w_full().gap(6.0).flex_wrap().px(16.0).pb(10.0);
        for name in installed_names.iter().take(8) {
            chips = chips.child(ui::badge(name.clone(), ui::text_secondary()));
        }
        ggg_card = ggg_card.child(chips);
    }

    let mut code_row = row()
        .w_full()
        .items_center()
        .gap(10.0)
        .px(16.0)
        .py(12.0)
        .child(
            ui::field("build-code")
                .grow(1.0)
                .min_w(0.0)
                .h(32.0)
                .clip_rounded(7.0)
                // A PoB code is thousands of characters on one line; the field clips
                // it to its own width instead of laying out a 5,000-point child.
                .child(
                    el()
                        .w_full()
                        .min_w(0.0)
                        .h(20.0)
                        .clip_rounded(6.0)
                        .child(
                            text_input(&s.build_code, type_::MONO_CAPTION)
                                .color(ui::text_primary())
                                .single_line()
                                .w_full()
                                .min_w(0.0)
                                .clip_rounded(6.0)
                                .on_edit(|s: &mut State| &mut s.build_code),
                        ),
                ),
        )
        .child(
            ui::button_with_icon(ui::Icon::Paste, "Paste & Import", ui::ButtonKind::Secondary)
                .on_press(|s: &mut State| {
                    if let Some(clip) = crate::platform::read_clipboard() {
                        s.build_code.text = clip;
                        import(s);
                    } else {
                        s.build_status = "Clipboard has no text".into();
                    }
                }),
        )
        .child(
            ui::button_with_icon(ui::Icon::ArrowRight, "Import", ui::ButtonKind::Primary)
                .on_press(|s: &mut State| import(s)),
        );
    if s.build.is_some() {
        code_row = code_row.child(ui::button("Clear", ui::ButtonKind::Ghost).on_press(|s: &mut State| {
            s.build = None;
            s.build_allocated.clear();
            s.build_code.text.clear();
            if let Ok(mut guard) = s.hud.build_items.lock() {
                guard.clear();
            }
            s.hud.item_version.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            s.mark_state_dirty();
            s.build_status = "Cleared imported build".into();
        }));
    }

    let code = ui::pane()
        .w_full()
        .child(ui::pane_head("Export code", "base64 · zlib · xml"))
        .child(ui::rule())
        .child(code_row);

    let body = match s.build.as_ref() {
        None => ui::pane()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .child(ui::empty_state(
                "Build",
                "No build on the desk",
                "Paste a Path of Building export code to inspect its class, passives, gems, and gear.",
            )),
        Some(parsed) => {
            let plan = crate::tree::plan_snapshot();
            let diff = diff_against_plan(parsed, &plan.allocated);

            // The import summary: the header the export carries, plus a glance at the
            // gear. The panes below still hold every skill group and every item.
            let mut facts = row()
                .w_full()
                .items_center()
                .flex_wrap()
                .gap(28.0)
                .px(20.0)
                .py(12.0);
            for (label, value) in parsed.identity() {
                facts = facts.child(ui::stat(value, label));
            }
            facts = facts.child(el().grow(1.0));

            let headline = parsed.headline_items(3);
            let mut summary = ui::pane()
                .w_full()
                .child(ui::pane_head(
                    parsed.title().as_str(),
                    if crate::features::TREE {
                        format!(
                            "level {} · {} passive points highlighted",
                            parsed.level.unwrap_or(0),
                            parsed.nodes.len()
                        )
                    } else {
                        format!(
                            "level {} · {} passive points",
                            parsed.level.unwrap_or(0),
                            parsed.nodes.len()
                        )
                    },
                ))
                .child(ui::rule())
                .child(facts);
            if !headline.is_empty() {
                summary = summary.child(ui::rule()).child(
                    row()
                        .w_full()
                        .items_center()
                        .gap(8.0)
                        .px(16.0)
                        .h(30.0)
                        .child(ui::eyebrow("Gear at a glance"))
                        .child(text("uniques first").font(ui::META).color(ui::text_muted())),
                );
                for (i, item) in headline.iter().enumerate() {
                    let tone = if item.rarity == crate::itemtext::Rarity::Unique {
                        ui::accent()
                    } else {
                        ui::text_muted()
                    };
                    summary = summary.child(
                        row()
                            .w_full()
                            .min_h(30.0)
                            .items_center()
                            .gap(10.0)
                            .px(16.0)
                            .py(3.0)
                            .child(ui::badge(item.rarity.label(), tone))
                            .child(
                                text(item.title())
                                    .font(ui::BODY)
                                    .color(ui::text_primary())
                                    .grow(1.0)
                                    .min_w(0.0)
                                    .truncate_fade()
                                    .single_line(),
                            )
                            .child(
                                text(item.facts())
                                    .font(ui::META)
                                    .color(ui::text_muted())
                                    .w(220.0)
                                    .shrink()
                                    .truncate_fade()
                                    .single_line(),
                            ),
                    );
                    if i + 1 < headline.len() {
                        summary = summary.child(ui::rule());
                    }
                }
            }

            let mut skills = col().w_full();
            for (i, (label, gems)) in parsed.skills.iter().enumerate() {
                skills = skills.child(
                    col()
                        .w_full()
                        .min_h(46.0)
                        .justify_center()
                        .gap(2.0)
                        .px(16.0)
                        .py(7.0)
                        .child(
                            text(label.clone())
                                .font(ui::META)
                                .color(ui::text_muted())
                                .single_line(),
                        )
                        .child(
                            text(gems.join(", "))
                                .font(ui::BODY)
                                .color(ui::text_primary())
                                .wrap()
                                .max_lines(2),
                        ),
                );
                if i + 1 < parsed.skills.len() {
                    skills = skills.child(ui::rule());
                }
            }
            let skills_pane = ui::pane()
                .grow(1.0)
                .min_w(0.0)
                .min_h(0.0)
                .child(ui::pane_head(
                    "Skills",
                    format!("{} groups", parsed.skills.len()),
                ))
                .child(ui::rule())
                .child(
                    skills
                        .scroll(ScrollSpec { stick_bottom: false })
                        .scroll_edge_fade(14.0)
                        .grow(1.0)
                        .min_h(0.0),
                );

            let mut items = col().w_full();
            for (i, item) in parsed.items.iter().enumerate() {
                items = items.child(
                    col()
                        .w_full()
                        .min_h(46.0)
                        .justify_center()
                        .gap(2.0)
                        .px(16.0)
                        .py(7.0)
                        .child(
                            text(item.title())
                                .font(ui::BODY)
                                .color(ui::text_primary())
                                .truncate_fade()
                                .single_line(),
                        )
                        .child(
                            text(item.facts())
                                .font(ui::META)
                                .color(ui::text_muted())
                                .truncate_fade()
                                .single_line(),
                        ),
                );
                if i + 1 < parsed.items.len() {
                    items = items.child(ui::rule());
                }
            }
            let items_pane = ui::pane()
                .grow(1.0)
                .min_w(0.0)
                .min_h(0.0)
                .child(ui::pane_head("Items", format!("{} equipped", parsed.items.len())))
                .child(ui::rule())
                .child(
                    items
                        .scroll(ScrollSpec { stick_bottom: false })
                        .scroll_edge_fade(14.0)
                        .grow(1.0)
                        .min_h(0.0),
                );

            let hovered_compare = s
                .hud
                .last_item
                .lock()
                .ok()
                .and_then(|g| g.clone())
                .and_then(|cand| {
                    parsed
                        .matching_equipped(&cand)
                        .map(|eq| (cand.title(), crate::itemtext::compare_items(&cand, eq)))
                });

            let mut build_col = col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .gap(16.0)
                .child(summary)
                .children(crate::features::TREE.then(|| diff_strip(&diff, plan.allocated.len())));
            if let Some((cand_title, cmp)) = hovered_compare {
                let mut cmp_row = row().w_full().items_center().gap(10.0).flex_wrap().px(16.0).py(10.0);
                cmp_row = cmp_row.child(
                    text(format!("{cand_title} vs {}", cmp.equipped_title))
                        .font(ui::LABEL_ON)
                        .color(ui::text_primary()),
                );
                if let Some(d) = cmp.ilvl_diff {
                    cmp_row = cmp_row.child(ui::badge(
                        format!("iLvl {d:+}"),
                        if d >= 0 { ui::ok() } else { ui::warn() },
                    ));
                }
                for delta in cmp.deltas.iter().take(4) {
                    cmp_row = cmp_row.child(ui::badge(
                        format!("{:+.0} {}", delta.diff, delta.label),
                        if delta.diff > 0.0 { ui::ok() } else { ui::warn() },
                    ));
                }
                build_col = build_col.child(
                    ui::pane()
                        .w_full()
                        .child(ui::pane_head(
                            "Last hovered item comparison",
                            format!("+{} new · -{} lost", cmp.candidate_only.len(), cmp.equipped_only.len()),
                        ))
                        .child(ui::rule())
                        .child(cmp_row),
                );
            }
            build_col.child(
                row()
                    .w_full()
                    .grow(1.0)
                    .min_h(0.0)
                    .gap(16.0)
                    .child(skills_pane)
                    .child(items_pane),
            )
        }
    };

    let status = if !s.ggg_build_status.is_empty() && s.build_status.is_empty() {
        s.ggg_build_status.as_str()
    } else if s.build_status.is_empty() {
        "Codes are read locally. No stat calculation and nothing sent anywhere."
    } else {
        s.build_status.as_str()
    };

    col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(16.0)
        .child(head)
        .child(code)
        .child(ggg_card)
        .child(body)
        .child(ui::status_bar(status, !s.build_status.is_empty() || !s.ggg_build_status.is_empty()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_with_nodes(nodes: &[u32]) -> Build {
        Build { nodes: nodes.to_vec(), ..Build::default() }
    }

    fn plan_of(nodes: &[u32]) -> HashSet<u32> {
        nodes.iter().copied().collect()
    }

    #[test]
    fn importing_a_real_code_fills_the_build() {
        // Driven through the same path the button uses.
        let mut state = crate::main_test_support::state();
        state.build_code.text = include_str!("../tests/fixtures/pob-code.txt").trim().to_string();
        import(&mut state);
        assert!(state.build.is_some(), "status: {}", state.build_status);
        assert_eq!(state.build_allocated.len(), 7, "seven passives highlighted");
        let build = state.build.unwrap();
        assert_eq!(build.class.as_deref(), Some("Ranger"));
    }

    #[test]
    fn a_bad_code_reports_and_clears() {
        let mut state = crate::main_test_support::state();
        state.build_code.text = "definitely not a code".into();
        import(&mut state);
        assert!(state.build.is_none());
        assert!(state.build_status.contains("Could not read"));
        assert!(state.build_allocated.is_empty());
    }

    #[test]
    fn a_build_with_no_passives_only_reports_when_applied() {
        // Does not touch the shared plan, so it cannot race other page tests.
        let mut state = crate::main_test_support::state();
        state.build = Some(Build::default());
        state.build_allocated.clear();
        apply_to_plan(&mut state);
        assert!(state.build_status.contains("no passives"), "{}", state.build_status);
    }

    #[test]
    fn diff_against_an_empty_plan_is_all_extra() {
        let build = build_with_nodes(&[5, 3, 1]);
        let diff = diff_against_plan(&build, &HashSet::new());
        assert_eq!((diff.matching, diff.missing, diff.extra), (0, 0, 3));
        assert!(diff.missing_nodes.is_empty());
        assert_eq!(diff.extra_nodes, vec![1, 3, 5], "sorted ascending");
        assert_eq!(diff.extra, diff.extra_nodes.len());
    }

    #[test]
    fn diff_against_the_same_plan_matches_every_point() {
        let build = build_with_nodes(&[3, 1, 2]);
        let diff = diff_against_plan(&build, &plan_of(&[1, 2, 3]));
        assert_eq!((diff.matching, diff.missing, diff.extra), (3, 0, 0));
        assert!(diff.missing_nodes.is_empty());
        assert!(diff.extra_nodes.is_empty());
    }

    #[test]
    fn diff_against_a_partial_plan_reports_both_sides() {
        let build = build_with_nodes(&[1, 2, 3, 4]);
        let diff = diff_against_plan(&build, &plan_of(&[2, 4, 6, 8]));
        assert_eq!((diff.matching, diff.missing, diff.extra), (2, 2, 2));
        assert_eq!(diff.missing_nodes, vec![6, 8], "planned points absent from the build");
        assert_eq!(diff.extra_nodes, vec![1, 3], "build points absent from the plan");
    }

    #[test]
    fn diff_lists_are_capped_at_forty_but_the_counts_are_complete() {
        let planned: Vec<u32> = (1..=45).collect();

        let build = build_with_nodes(&planned);
        let diff = diff_against_plan(&build, &HashSet::new());
        assert_eq!(diff.extra, 45);
        assert_eq!(diff.extra_nodes.len(), DIFF_LIST_LIMIT);
        assert_eq!(diff.extra_nodes.first(), Some(&1));
        assert_eq!(diff.extra_nodes.last(), Some(&40));

        let empty = build_with_nodes(&[]);
        let diff = diff_against_plan(&empty, &plan_of(&planned));
        assert_eq!(diff.missing, 45);
        assert_eq!(diff.missing_nodes.len(), DIFF_LIST_LIMIT);
        assert_eq!(diff.missing_nodes.first(), Some(&1));
        assert_eq!(diff.missing_nodes.last(), Some(&40));
    }

    #[test]
    fn diff_counts_a_repeated_build_node_once() {
        let build = build_with_nodes(&[7, 7, 9]);
        let diff = diff_against_plan(&build, &HashSet::new());
        assert_eq!(diff.extra, 2);
        assert_eq!(diff.extra_nodes, vec![7, 9]);
    }

    #[test]
    fn a_real_code_diffs_against_the_plan_it_created() {
        let build = build::import(include_str!("../tests/fixtures/pob-code.txt").trim())
            .expect("fixture code imports");
        let diff = diff_against_plan(&build, &plan_of(&build.nodes));
        assert_eq!(diff.matching, 7);
        assert_eq!(diff.missing + diff.extra, 0);
    }

    #[test]
    fn node_line_resolves_passive_names_and_falls_back_for_unknowns() {
        if !crate::features::TREE {
            return;
        }
        let t = crate::tree::tree();
        let real = t.nodes.iter().find(|n| !n.name.is_empty()).unwrap();
        let out = node_line("Missing", &[real.hash, 999_999_999], 2).unwrap();
        assert!(out.contains(&real.name), "expected passive name in {out:?}");
        assert!(out.contains("#999999999"), "expected fallback id in {out:?}");
    }
}
