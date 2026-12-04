//! The Well of Souls page: read the panel, look up what its offers actually do.

use rune::tok;
use rune::tok::type_;
use rune::{El, ScrollSpec, col, el, row, text, text_input};

use crate::app::State;
use crate::souls::{self, DesecrateTier, OmenFilter, mods};
use crate::ui;

/// A finished read, already matched against the catalogue.
pub struct SoulsOutcome {
    pub status: String,
    pub lines: Vec<String>,
    pub matches: Vec<souls::Match>,
}

/// Capture, read, and match — on a worker thread, because the read costs up to a second
/// and a frozen window looks like a dead button.
pub fn read(s: &mut State) {
    let rect = crate::scanner_page::parse_rect_text(&s.settings.hotkeys.scan_rect);
    if s.souls_job.start(move || interpret(crate::scanner::run(rect))) {
        s.souls_status = "Reading the screen…".to_string();
    } else {
        s.souls_status = "A read is already running".to_string();
    }
}

/// Collect a finished read, one frame after it lands.
pub fn poll(s: &mut State) -> bool {
    let Some(outcome) = s.souls_job.take() else {
        return false;
    };
    s.souls_lines = outcome.lines;
    s.souls_matches = outcome.matches;
    s.souls_status = outcome.status;
    true
}

fn interpret(outcome: crate::scanner::ScanOutcome) -> SoulsOutcome {
    let lines: Vec<String> = outcome.lines.iter().map(|l| l.text.clone()).collect();
    let readable: Vec<&str> = lines
        .iter()
        .map(String::as_str)
        .filter(|text| !text.trim().is_empty())
        .collect();
    let matches = souls::match_lines(&readable, 0.6, 12);
    let status = if matches.is_empty() {
        format!(
            "Read {} lines from the {} — none matched a desecrated modifier. Is the panel open?",
            readable.len(),
            outcome.source.label()
        )
    } else {
        format!(
            "Read {} lines from the {} — {} modifiers matched",
            readable.len(),
            outcome.source.label(),
            matches.len()
        )
    };
    SoulsOutcome { status, lines, matches }
}

fn mod_card(
    definition: &souls::SoulsMod,
    score: Option<f32>,
    extra: Option<El>,
) -> El {
    let side_colour = if definition.generation.eq_ignore_ascii_case("prefix") {
        ui::accent()
    } else {
        ui::ok()
    };
    let mut meta = row()
        .w_full()
        .items_center()
        .gap(8.0)
        .child(
            text(definition.name.clone())
                .font(ui::HEADING)
                .color(ui::text_primary()),
        )
        .child(ui::badge(
            if definition.generation.is_empty() {
                "Mod"
            } else {
                definition.generation.as_str()
            },
            side_colour,
        ))
        .child(ui::badge(
            format!("iLvl {}", definition.level),
            ui::text_muted(),
        ));
    if let Some(range) = definition.range() {
        meta = meta.child(ui::badge(range, ui::accent_soft()));
    }
    meta = meta.child(el().grow(1.0));
    if let Some(score) = score {
        meta = meta.child(
            text(format!("{:.0}% match", score * 100.0))
                .font(ui::META)
                .color(ui::text_muted()),
        );
    }
    if let Some(extra) = extra {
        meta = meta.child(extra);
    }

    let mut card = col()
        .w_full()
        .gap(6.0)
        .px(16.0)
        .py(12.0)
        .child(meta)
        .child(
            text(definition.text.clone())
                .font(ui::BODY)
                .color(ui::text_secondary())
                .wrap(),
        );
    if !definition.implicit_tags.is_empty() {
        card = card.child(
            text(definition.implicit_tags.join(" · "))
                .font(ui::CAPTION)
                .color(ui::text_muted())
                .truncate_fade()
                .w_full()
                .min_w(0.0),
        );
    }
    card
}

pub fn page(s: &State, _t: &tok::Theme) -> El {
    let catalogue = mods();
    let head = ui::head_with(
        ui::page_head(
            "Souls",
            "Decipher the Well of Souls panel or browse desecrated modifiers by currency, omen, and tags.",
        ),
        row()
            .items_center()
            .gap(8.0)
            .child(ui::segmented(
                &[
                    ("OCR Matches", !s.souls_browse_pool),
                    ("Browse Pool", s.souls_browse_pool),
                ],
                |s: &mut State, idx: usize| s.souls_browse_pool = idx == 1,
            ))
            .child(
                ui::button_with_icon(ui::Icon::Scanner, "Read screen", ui::ButtonKind::Primary)
                    .on_press(|s: &mut State| read(s)),
            ),
    );

    let tier_bar = ui::segmented(
        &DesecrateTier::ALL.map(|t| (t.label(), s.souls_tier == t))[..],
        |s: &mut State, idx: usize| s.souls_tier = DesecrateTier::ALL[idx],
    );
    let omen_bar = ui::segmented(
        &OmenFilter::ALL.map(|o| (o.label(), s.souls_omen == o))[..],
        |s: &mut State, idx: usize| s.souls_omen = OmenFilter::ALL[idx],
    );

    let mut tag_chips = row().w_full().gap(5.0).scroll_x().scroll_edge_fade(20.0);
    tag_chips = tag_chips.child(
        ui::chip("All tags", s.souls_tag.is_none()).on_press(|s: &mut State| {
            s.souls_tag = None;
        }),
    );
    for &tag in souls::top_tags() {
        let active = s.souls_tag.as_deref() == Some(tag);
        tag_chips = tag_chips.child(ui::chip(tag, active).on_press(move |s: &mut State| {
            if s.souls_tag.as_deref() == Some(tag) {
                s.souls_tag = None;
            } else {
                s.souls_tag = Some(tag.to_string());
            }
        }));
    }

    let filters = col()
        .w_full()
        .gap(8.0)
        .px(14.0)
        .py(10.0)
        .child(
            row()
                .w_full()
                .items_center()
                .gap(8.0)
                .flex_wrap()
                .child(tier_bar)
                .child(omen_bar)
                .child(
                    ui::toggle("Compact families", s.souls_compact)
                        .on_press(|s: &mut State| s.souls_compact = !s.souls_compact),
                ),
        )
        .child(
            row()
                .w_full()
                .items_center()
                .gap(8.0)
                .child(ui::icon(ui::Icon::Search, 14.0, ui::text_muted()))
                .child(
                    ui::field("souls-search")
                        .w(240.0)
                        .h(30.0)
                        .child(
                            text_input(&s.souls_search, type_::LABEL)
                                .color(ui::text_primary())
                                .single_line()
                                .w_full()
                                .min_w(0.0)
                                .placeholder("Search mod or name", ui::text_muted())
                                .on_edit(|s: &mut State| &mut s.souls_search),
                        ),
                )
                .child(tag_chips.grow(1.0).min_w(0.0)),
        );

    let base_indices: Vec<usize> = if s.souls_browse_pool {
        (0..catalogue.len()).collect()
    } else {
        s.souls_matches.iter().map(|m| m.index).collect()
    };
    let filtered = souls::filter_indices(
        &base_indices,
        s.souls_tier,
        s.souls_omen,
        s.souls_tag.as_deref(),
        None,
        &s.souls_search.text,
    );

    let (body, shown_count) = if !s.souls_browse_pool && s.souls_matches.is_empty() {
        (
            ui::empty_state(
                "Offers",
                "Nothing read yet",
                "Open the Well of Souls panel, press Read screen, or switch to Browse Pool to inspect all desecrated modifiers by currency, omen, and tags.",
            ),
            0usize,
        )
    } else if filtered.is_empty() {
        (
            ui::empty_state(
                "Offers",
                "No modifiers match these filters",
                "Relax the currency tier, Omen, tag chip, or search query.",
            ),
            0usize,
        )
    } else if s.souls_compact {
        let families = souls::group_families(&filtered);
        let total_fams = families.len();
        let mut list = col().w_full();
        for (n, fam) in families.iter().take(120).enumerate() {
            let Some(top) = catalogue.get(fam.top_index) else { continue };
            let expanded = s.souls_expanded.contains(&fam.key);
            let extra = if fam.tiers.len() > 1 {
                let key = fam.key.clone();
                let label = if expanded {
                    format!("−{} tiers", fam.tiers.len() - 1)
                } else {
                    format!("+{} tiers", fam.tiers.len() - 1)
                };
                Some(ui::button(label, ui::ButtonKind::Ghost).on_press(move |s: &mut State| {
                    if !s.souls_expanded.remove(&key) {
                        s.souls_expanded.insert(key.clone());
                    }
                }))
            } else {
                None
            };
            let score = s
                .souls_matches
                .iter()
                .find(|m| m.index == fam.top_index)
                .map(|m| m.score);
            list = list.child(mod_card(top, score, extra));
            if expanded {
                for &tier_idx in fam.tiers.iter().skip(1) {
                    if let Some(sub) = catalogue.get(tier_idx) {
                        list = list.child(
                            row()
                                .w_full()
                                .px(28.0)
                                .py(4.0)
                                .gap(10.0)
                                .items_center()
                                .child(ui::badge(format!("iLvl {}", sub.level), ui::text_muted()))
                                .child(
                                    text(sub.text.clone())
                                        .font(ui::META)
                                        .color(ui::text_secondary())
                                        .wrap()
                                        .grow(1.0)
                                        .min_w(0.0),
                                ),
                        );
                    }
                }
            }
            if n + 1 < total_fams.min(120) {
                list = list.child(ui::rule());
            }
        }
        (list, total_fams)
    } else {
        let mut list = col().w_full();
        for (n, &idx) in filtered.iter().take(150).enumerate() {
            let Some(definition) = catalogue.get(idx) else { continue };
            let score = s
                .souls_matches
                .iter()
                .find(|m| m.index == idx)
                .map(|m| m.score);
            list = list.child(mod_card(definition, score, None));
            if n + 1 < filtered.len().min(150) {
                list = list.child(ui::rule());
            }
        }
        (list, filtered.len())
    };

    let status = if s.souls_status.is_empty() {
        "The panel is only read; nothing is sent to the game.".to_string()
    } else {
        s.souls_status.clone()
    };

    col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(16.0)
        .child(head)
        .child(
            ui::card()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .child(ui::pane_head(
                    if s.souls_browse_pool { "Desecrated Pool" } else { "Offers" },
                    format!("{shown_count} shown · {} in the catalogue", catalogue.len()),
                ))
                .child(ui::rule())
                .child(filters)
                .child(ui::rule())
                .child(
                    body.scroll(ScrollSpec { stick_bottom: false })
                        .scroll_edge_fade(16.0)
                        .grow(1.0)
                        .min_h(0.0),
                ),
        )
        .child(ui::status_bar(&status, !s.souls_status.is_empty()))
}
