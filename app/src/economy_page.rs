//! Economy & Online Tools page: Price Checker, Live Market, Heatmap/Flipping, and Trade Links.

use std::sync::atomic::Ordering;

use rune::tok::{self, type_};
use rune::{El, ScrollSpec, col, el, row, text, text_input};

use crate::app::State;
use crate::config::TradeLink;
use crate::economy::{self, Category, EconomySnapshot, TradeQueryOptions, ValuedEntry};
use crate::http;
use crate::ui;

const SUBTABS: [&str; 4] = ["Price Check", "Market", "Heatmap & Flip", "Trade Links"];

pub fn active_league(s: &State, snap: &EconomySnapshot) -> String {
    if !s.settings.league.trim().is_empty() {
        s.settings.league.trim().to_string()
    } else if !snap.league.trim().is_empty() {
        snap.league.trim().to_string()
    } else {
        "Standard".to_string()
    }
}

pub fn trigger_refresh(s: &mut State) {
    if s.econ_refresh_job.busy() {
        s.econ_status = "Market refresh already running…".into();
        return;
    }
    let preferred = if s.settings.league.trim().is_empty() {
        None
    } else {
        Some(s.settings.league.trim().to_string())
    };
    s.econ_status = format!(
        "Syncing {} economy from poe.ninja & poe2scout…",
        preferred.as_deref().unwrap_or("active league")
    );
    s.econ_refresh_job
        .start(move || economy::refresh_league(preferred.as_deref()).map_err(|e| format!("{e:#}")));
}

fn trigger_trade_check(s: &mut State, item: crate::itemtext::Item) {
    if s.econ_trade_job.busy() {
        s.econ_trade_status = "PoE2 Trade search already running…".into();
        return;
    }
    let snap = economy::snapshot();
    let league = active_league(s, &snap);
    let sess = if s.settings.poesessid.trim().is_empty() {
        None
    } else {
        Some(s.settings.poesessid.trim().to_string())
    };
    let opts = TradeQueryOptions {
        include_ilvl: s.econ_trade_ilvl,
        ..Default::default()
    };
    let query = economy::build_trade_query_json(&item, &opts);
    let item_key = economy::item_key(&item);
    // A new query invalidates the last one: its prices described the previous answer, not
    // this one, and a stale badge row would outlive the error if the search fails.
    s.econ_trade_result = None;
    s.econ_trade_status = format!("Querying PoE2 Trade ({league})…");
    s.econ_trade_job.start(move || {
        economy::live_trade_price_check(&league, &query, sess.as_deref())
            .map(|mut summary| {
                summary.item_key = item_key;
                summary
            })
            .map_err(|e| format!("{e:#}"))
    });
}

/// Drain background economy & Trade jobs into UI state once per frame.
pub fn poll(s: &mut State) -> bool {
    let mut redraw = false;
    if let Some(res) = s.econ_refresh_job.take() {
        redraw = true;
        match res {
            Ok(snap) => {
                let mut line = format!(
                    "Synced {} items in {} ({})",
                    snap.items.len(),
                    snap.league,
                    snap.source
                );
                if let Some(warning) = snap.warnings.first() {
                    line.push_str(&format!(
                        " — {} categories partial: {warning}",
                        snap.warnings.len()
                    ));
                }
                s.econ_status = line;
                s.feedback_gen = s.feedback_gen.wrapping_add(1);
                s.last_action = format!("Synced {} market prices", snap.items.len());
            }
            Err(err) => {
                s.econ_status = err;
            }
        }
    }
    if let Some(res) = s.econ_trade_job.take() {
        redraw = true;
        match res {
            Ok(summary) => {
                if let Ok(mut guard) = s.hud.last_item_trade.lock() {
                    *guard = Some(summary.clone());
                }
                s.hud.item_version.fetch_add(1, Ordering::Relaxed);
                s.econ_trade_result = Some(summary);
                // The badge row shows the same figures, so the running-status text has no
                // reader left; a later failure writes its own message.
                s.econ_trade_status.clear();
            }
            Err(err) => {
                s.econ_trade_status = err;
            }
        }
    }
    // A Price Check result belongs to the item it was queried for. `Ctrl+E` swaps
    // `hud.last_item` from the engine thread, which cannot reach this state, so the shown
    // card and the prices above it would otherwise describe different items.
    let last_item = s.hud.last_item.lock().ok().and_then(|guard| guard.clone());
    let stale = s
        .econ_trade_result
        .as_ref()
        .is_some_and(|summary| !summary.is_for(last_item.as_ref()));
    if stale {
        s.econ_trade_result = None;
        s.econ_trade_status.clear();
        redraw = true;
    }
    let ver = economy::version();
    if ver != s.econ_version_seen {
        s.econ_version_seen = ver;
        redraw = true;
    }
    redraw
}

fn persist_settings_only(s: &mut State, msg: String) {
    s.hud
        .online_enabled
        .store(s.settings.online_enabled, Ordering::Relaxed);
    match s.settings.save() {
        Ok(()) => {
            s.command(crate::engine::Cmd::ReloadSettings(Box::new(s.settings.clone())));
            s.econ_status = msg.clone();
            s.feedback_gen = s.feedback_gen.wrapping_add(1);
            s.last_action = msg;
        }
        Err(e) => {
            s.econ_status = format!("Could not save: {e:#}");
        }
    }
}

pub fn page(s: &State, _t: &tok::Theme) -> El {
    let snap = economy::snapshot();
    let online = s.settings.online_enabled;
    let league = active_league(s, &snap);

    let mut subtabs = row().gap(6.0).items_center();
    for (idx, label) in SUBTABS.iter().enumerate() {
        subtabs = subtabs.child(
            ui::chip(*label, s.econ_tab == idx).on_press(move |s: &mut State| {
                s.econ_tab = idx;
            }),
        );
    }

    let head_right = row()
        .gap(8.0)
        .items_center()
        .child(
            ui::chip(
                if online { "Online ON" } else { "Online OFF" },
                online,
            )
            .on_press(|s: &mut State| {
                s.settings.online_enabled = !s.settings.online_enabled;
                let next = s.settings.online_enabled;
                persist_settings_only(
                    s,
                    if next {
                        "Online Tools enabled".into()
                    } else {
                        "Online Tools switched to Offline mode".into()
                    },
                );
                if next && economy::is_cache_stale(900) {
                    trigger_refresh(s);
                }
            }),
        )
        .child(
            ui::button_with_icon(
                ui::Icon::Refresh,
                if s.econ_refresh_job.busy() {
                    "Syncing…"
                } else {
                    "Refresh market"
                },
                ui::ButtonKind::Primary,
            )
            .on_press(|s: &mut State| {
                if !s.settings.online_enabled {
                    s.settings.online_enabled = true;
                    persist_settings_only(s, "Online Tools enabled".into());
                }
                trigger_refresh(s);
            }),
        );

    let head = col()
        .w_full()
        .gap(10.0)
        .child(ui::head_with(
            ui::page_head(
                "Economy & Trade",
                &format!(
                    "{league} · {} items cached · updated {}",
                    snap.items.len(),
                    economy::format_age(snap.updated_unix)
                ),
            ),
            head_right,
        ))
        .child(subtabs);

    let body = match s.econ_tab {
        1 => market_tab(s, &snap, &league),
        2 => heatmap_flip_tab(s, &snap),
        3 => trade_links_tab(s),
        _ => price_check_tab(s, &snap, &league),
    };

    let default_status = if !online {
        "Online mode is paused — cached prices still work offline; toggle Online ON above anytime."
            .to_string()
    } else if snap.items.is_empty() {
        "Press Refresh market to sync poe.ninja + poe2scout prices, or Ctrl+E in game to Price Check."
            .to_string()
    } else {
        format!(
            "{} · {} items · {} · shortcut: {}",
            snap.league,
            snap.items.len(),
            snap.source,
            s.settings.hotkeys.price_check
        )
    };
    let status = if !s.econ_status.is_empty() {
        s.econ_status.as_str()
    } else {
        default_status.as_str()
    };

    col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(14.0)
        .child(head)
        .child(body.grow(1.0).min_h(0.0))
        .child(ui::status_bar(status, !s.econ_status.is_empty()))
}

fn price_check_tab(s: &State, _snap: &EconomySnapshot, league: &str) -> El {
    let last_item = s.hud.last_item.lock().ok().and_then(|g| g.clone());
    let price_match = last_item.as_ref().and_then(economy::lookup_item);
    let hk_pc = s.settings.hotkeys.price_check.clone();

    let mut left_body = col().w_full().gap(10.0).padding(16.0);
    if let Some(item) = last_item.clone() {
        left_body = left_body
            .child(
                text(item.title())
                    .font(type_::SECTION)
                    .color(ui::text_primary())
                    .truncate_fade(),
            )
            .child(
                text(item.facts())
                    .font(type_::MONO_CAPTION)
                    .color(ui::accent_soft())
                    .wrap(),
            );

        if let Some(pm) = price_match.clone() {
            let mut price_row = row()
                .w_full()
                .gap(8.0)
                .flex_wrap()
                .items_center()
                .child(ui::badge(economy::format_ex(pm.item.exalted_value), ui::accent()));
            if pm.item.divine_value >= 0.05 {
                price_row = price_row
                    .child(ui::badge(economy::format_div(pm.item.divine_value), ui::ok()));
            }
            if pm.item.change_pct.abs() >= 0.1 {
                price_row = price_row.child(ui::badge(
                    format!("{:+.1}%", pm.item.change_pct),
                    if pm.item.change_pct >= 0.0 {
                        ui::ok()
                    } else {
                        ui::warn()
                    },
                ));
            }
            if pm.stack > 1 {
                price_row = price_row.child(ui::badge(
                    format!("x{} = {}", pm.stack, economy::format_ex(pm.total_exalted)),
                    ui::accent_soft(),
                ));
            }
            left_body = left_body.child(price_row);
        } else {
            left_body = left_body.child(
                text("Rare / custom-rolled item: use Live Trade listings or Open on PoE2 Trade below.")
                    .font(ui::META)
                    .color(ui::text_muted())
                    .wrap(),
            );
        }

        let item_for_trade = item.clone();
        let item_for_browser = item.clone();
        let item_for_upgrade = item.clone();
        let item_for_stash = item.clone();
        let league_browser = league.to_string();
        let league_upgrade = league.to_string();
        let include_ilvl = s.econ_trade_ilvl;

        let mut action_row = row()
            .w_full()
            .gap(8.0)
            .flex_wrap()
            .items_center()
            .child(
                ui::button(
                    if s.econ_trade_job.busy() {
                        "Checking Trade…"
                    } else {
                        "Fetch live Trade listings"
                    },
                    ui::ButtonKind::Primary,
                )
                .on_press(move |s: &mut State| trigger_trade_check(s, item_for_trade.clone())),
            )
            .child(
                ui::button_with_icon(
                    ui::Icon::External,
                    "Open on PoE2 Trade",
                    ui::ButtonKind::Secondary,
                )
                .on_press(move |s: &mut State| {
                    let query = economy::build_trade_query_json(
                        &item_for_browser,
                        &TradeQueryOptions {
                            include_ilvl: s.econ_trade_ilvl,
                            ..Default::default()
                        },
                    );
                    let url = economy::trade_search_url(&league_browser, &query);
                    http::open_url(&url);
                    s.econ_trade_status = format!("Opened PoE2 Trade search in browser ({league_browser})");
                }),
            )
            .child(
                ui::button_with_icon(
                    ui::Icon::External,
                    "Quick Upgrade",
                    ui::ButtonKind::Ghost,
                )
                .on_press(move |s: &mut State| {
                    let eq = s.hud.build_items.lock().ok().and_then(|items| {
                        crate::build::matching_equipped(&items, &item_for_upgrade).cloned()
                    });
                    let query =
                        economy::build_quick_upgrade_query(&item_for_upgrade, eq.as_ref());
                    let url = economy::trade_search_url(&league_upgrade, &query);
                    http::open_url(&url);
                    s.econ_trade_status = "Opened Quick Upgrade query in browser".into();
                }),
            )
            .child(ui::chip("Match iLvl", include_ilvl).on_press(|s: &mut State| {
                s.econ_trade_ilvl = !s.econ_trade_ilvl;
            }));

        if let Some(pm) = price_match {
            let name = item_for_stash.title();
            action_row = action_row.child(ui::button("+ Add to tally", ui::ButtonKind::Ghost).on_press(
                move |s: &mut State| {
                    s.econ_stash_entries.push(ValuedEntry {
                        name: name.clone(),
                        stack: pm.stack,
                        unit_ex: pm.item.exalted_value,
                        total_ex: pm.total_exalted,
                        total_div: pm.total_divine,
                    });
                    s.econ_status = format!("Added {} ({}) to Session Tally", name, economy::format_ex(pm.total_exalted));
                },
            ));
        }

        left_body = left_body
            .child(action_row)
            .child(ui::rule());

        // The status line is rendered whatever else exists: a failed re-query (403/429) has
        // to show its reason even while the last successful summary is still on screen.
        if !s.econ_trade_status.is_empty() {
            left_body = left_body.child(
                text(s.econ_trade_status.clone())
                    .font(ui::META)
                    .color(ui::text_secondary())
                    .wrap(),
            );
        }

        if let Some(summary) = &s.econ_trade_result {
            let url_open = summary.search_url.clone();
            left_body = left_body.child(
                row()
                    .w_full()
                    .items_center()
                    .gap(8.0)
                    .child(ui::badge(format!("min {}", summary.min_label), ui::accent()))
                    .child(ui::badge(format!("median {}", summary.median_label), ui::ok()))
                    .child(
                        text(format!("{} total results", summary.total))
                            .font(ui::META)
                            .color(ui::text_secondary())
                            .grow(1.0),
                    )
                    .child(
                        ui::ghost_button("Open results").on_press(move |_: &mut State| {
                            http::open_url(&url_open);
                        }),
                    ),
            );
            let mut list = col().w_full().gap(4.0);
            for (idx, listing) in summary.listings.iter().take(10).enumerate() {
                list = list.child(
                    row()
                        .key(format!("listing-{idx}"))
                        .w_full()
                        .items_center()
                        .gap(10.0)
                        .px(10.0)
                        .py(6.0)
                        .radius(6.0)
                        .fill(ui::line(0.03))
                        .child(
                            text(format!("{} {}", listing.price_amount, listing.price_currency))
                                .font(ui::LABEL)
                                .color(ui::accent())
                                .w(110.0),
                        )
                        .child(
                            text(format!(
                                "@{}{}",
                                listing.account,
                                listing
                                    .ilvl
                                    .map(|l| format!(" · iLvl {l}"))
                                    .unwrap_or_default()
                            ))
                            .font(ui::META)
                            .color(ui::text_primary())
                            .truncate_fade()
                            .grow(1.0)
                            .min_w(0.0),
                        )
                        .child(
                            text(listing.indexed.chars().take(10).collect::<String>())
                                .font(type_::MONO_CAPTION)
                                .color(ui::text_muted()),
                        ),
                );
            }
            left_body = left_body.child(list.scroll(ScrollSpec { stick_bottom: false }).max_h(210.0));
        }
    } else {
        left_body = left_body.child(ui::empty_state(
            "Price Check",
            &format!("Hover an item and press {hk_pc}"),
            "Edgar copies the item, checks live poe.ninja / poe2scout rates, and queries Trade2 listings on demand.",
        ));
    }

    let left = ui::card()
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0)
        .child(
            ui::pane_head("Inspected item", format!("{hk_pc} in game"))
                .child(ui::button("Read clipboard", ui::ButtonKind::Ghost).on_press(
                    |s: &mut State| {
                        if let Some(raw) = crate::platform::read_clipboard() {
                            if let Some(parsed) = crate::itemtext::parse(&raw) {
                                s.hud.item_title.set(parsed.title());
                                s.hud.item_facts.set(parsed.facts());
                                if let Ok(mut g) = s.hud.last_item.lock() {
                                    *g = Some(parsed);
                                }
                                s.hud.item_version.fetch_add(1, Ordering::Relaxed);
                                s.econ_trade_result = None;
                                s.econ_trade_status.clear();
                                s.econ_status = "Loaded item from clipboard".into();
                            } else {
                                s.econ_status = "Clipboard does not look like a PoE2 item dump".into();
                            }
                        } else {
                            s.econ_status = "Clipboard is empty".into();
                        }
                    },
                )),
        )
        .child(ui::rule())
        .child(left_body.scroll(ScrollSpec { stick_bottom: false }).grow(1.0).min_h(0.0));

    let total_ex: f64 = s.econ_stash_entries.iter().map(|e| e.total_ex).sum();
    let total_div: f64 = s.econ_stash_entries.iter().map(|e| e.total_div).sum();
    let mut tally_rows = col().w_full().gap(4.0).padding(12.0);
    if s.econ_stash_entries.is_empty() {
        tally_rows = tally_rows.child(
            text("Use \"+ Add to tally\" after inspecting currency, fragments, liquids, or uniques to track session drops or stash value.")
                .font(ui::META)
                .color(ui::text_muted())
                .wrap(),
        );
    } else {
        for (i, entry) in s.econ_stash_entries.iter().enumerate() {
            tally_rows = tally_rows.child(
                row()
                    .key(format!("tally-{i}"))
                    .w_full()
                    .items_center()
                    .gap(8.0)
                    .px(8.0)
                    .py(5.0)
                    .radius(6.0)
                    .fill(ui::line(0.03))
                    .child(
                        text(format!("{} x{}", entry.name, entry.stack))
                            .font(ui::META)
                            .color(ui::text_primary())
                            .truncate_fade()
                            .grow(1.0)
                            .min_w(0.0),
                    )
                    .child(
                        text(economy::format_ex(entry.total_ex))
                            .font(type_::MONO_CAPTION)
                            .color(ui::accent()),
                    )
                    .child(ui::icon_button(ui::Icon::Close).on_press(move |s: &mut State| {
                        if i < s.econ_stash_entries.len() {
                            s.econ_stash_entries.remove(i);
                        }
                    })),
            );
        }
    }

    let right = ui::card()
        .w(340.0)
        .min_w(340.0)
        .min_h(0.0)
        .child(
            ui::pane_head(
                "Session / Stash tally",
                format!("{} · {}", economy::format_ex(total_ex), economy::format_div(total_div)),
            )
            .child(ui::ghost_button("Clear").on_press(|s: &mut State| {
                s.econ_stash_entries.clear();
            })),
        )
        .child(ui::rule())
        .child(
            tally_rows
                .scroll(ScrollSpec { stick_bottom: false })
                .grow(1.0)
                .min_h(0.0),
        );

    row()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(16.0)
        .child(left)
        .child(right)
}

fn market_tab(s: &State, snap: &EconomySnapshot, league: &str) -> El {
    let mut league_bar = row().w_full().gap(6.0).flex_wrap().items_center();
    let leagues = if snap.leagues.is_empty() {
        vec![league.to_string()]
    } else {
        snap.leagues.iter().take(6).cloned().collect()
    };
    for lg in leagues {
        let active = lg.eq_ignore_ascii_case(league);
        let lg_click = lg.clone();
        league_bar = league_bar.child(ui::chip(lg, active).on_press(move |s: &mut State| {
            s.settings.league = lg_click.clone();
            persist_settings_only(s, format!("Switched league to {}", lg_click));
            trigger_refresh(s);
        }));
    }
    if snap.divine_in_exalted > 0.0 {
        league_bar = league_bar
            .child(el().grow(1.0))
            .child(ui::badge(format!("1 Div = {:.1} ex", snap.divine_in_exalted), ui::accent()));
    }
    if snap.chaos_in_exalted > 0.0 {
        league_bar = league_bar
            .child(ui::badge(format!("1 Chaos = {:.1} ex", snap.chaos_in_exalted), ui::ok()));
    }

    let mut cats = row().w_full().gap(4.0).flex_wrap();
    cats = cats.child(ui::chip("All", s.econ_category.is_none()).on_press(|s: &mut State| {
        s.econ_category = None;
    }));
    for &cat in Category::ALL {
        cats = cats.child(
            ui::chip(cat.label(), s.econ_category == Some(cat)).on_press(move |s: &mut State| {
                s.econ_category = Some(cat);
            }),
        );
    }

    let mut sorts = row().gap(4.0).items_center();
    for (idx, label) in ["Value", "Volume", "7d %", "Name"].iter().enumerate() {
        sorts = sorts.child(ui::chip(*label, s.econ_sort == idx).on_press(move |s: &mut State| {
            s.econ_sort = idx;
        }));
    }

    let filter_bar = row()
        .w_full()
        .gap(10.0)
        .items_center()
        .child(
            ui::field("econ-search")
                .grow(1.0)
                .min_w(0.0)
                .h(32.0)
                .child(
                    text_input(&s.econ_search, ui::CAPTION)
                        .color(ui::text_primary())
                        .single_line()
                        .placeholder("Filter market items (e.g. Divine, Ire, Ingenuity)…", ui::text_muted())
                        .on_edit(|s: &mut State| &mut s.econ_search),
                ),
        )
        .child(sorts);

    let query = s.econ_search.text.trim().to_ascii_lowercase();
    let mut rows: Vec<&economy::MarketItem> = snap
        .items
        .iter()
        .filter(|i| s.econ_category.is_none_or(|c| c == i.category))
        .filter(|i| query.is_empty() || i.name.to_ascii_lowercase().contains(&query))
        .collect();

    rows.sort_by(|a, b| match s.econ_sort {
        1 => b
            .volume_primary
            .partial_cmp(&a.volume_primary)
            .unwrap_or(std::cmp::Ordering::Equal),
        2 => b
            .change_pct
            .abs()
            .partial_cmp(&a.change_pct.abs())
            .unwrap_or(std::cmp::Ordering::Equal),
        3 => a.name.cmp(&b.name),
        _ => b
            .exalted_value
            .partial_cmp(&a.exalted_value)
            .unwrap_or(std::cmp::Ordering::Equal),
    });

    let mut list = col().w_full().gap(2.0);
    if rows.is_empty() {
        list = list.child(ui::empty_state(
            "Market",
            "The ledger is bare",
            "Refresh market above to pull live poe.ninja and poe2scout rates.",
        ));
    } else {
        for (idx, item) in rows.iter().take(150).enumerate() {
            let item_name = item.name.clone();
            let league_row = league.to_string();
            let is_unique = item.category == Category::Uniques;
            list = list.child(
                row()
                    .key(format!("mkt-{idx}"))
                    .w_full()
                    .min_h(34.0)
                    .px(12.0)
                    .py(4.0)
                    .gap(10.0)
                    .items_center()
                    .hover(ui::line(0.03))
                    .child(
                        text(item.name.clone())
                            .font(ui::BODY)
                            .color(ui::text_primary())
                            .truncate_fade()
                            .grow(1.0)
                            .min_w(0.0),
                    )
                    .child(ui::badge(item.category.label(), ui::text_muted()))
                    .child(
                        text(economy::format_ex(item.exalted_value))
                            .font(type_::MONO_CAPTION)
                            .color(ui::accent())
                            .w(82.0),
                    )
                    .child(
                        text(if item.divine_value >= 0.05 {
                            economy::format_div(item.divine_value)
                        } else {
                            "—".to_string()
                        })
                        .font(type_::MONO_CAPTION)
                        .color(ui::text_secondary())
                        .w(74.0),
                    )
                    .child(
                        text(format!("{:+.1}%", item.change_pct))
                            .font(type_::MONO_CAPTION)
                            .color(if item.change_pct >= 0.0 {
                                ui::ok()
                            } else {
                                ui::warn()
                            })
                            .w(56.0),
                    )
                    .child(
                        ui::icon_button(ui::Icon::External)
                            .help("Search on PoE2 Trade")
                            .on_press(move |_: &mut State| {
                                let url = economy::trade_name_url(&league_row, &item_name, is_unique);
                                http::open_url(&url);
                            }),
                    ),
            );
            if idx + 1 < rows.len().min(150) {
                list = list.child(ui::rule());
            }
        }
    }

    ui::pane()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(col().w_full().gap(10.0).padding(14.0).child(league_bar).child(cats).child(filter_bar))
        .child(ui::rule())
        .child(
            list.scroll(ScrollSpec { stick_bottom: false })
                .scroll_edge_fade(14.0)
                .grow(1.0)
                .min_h(0.0),
        )
}

fn heatmap_flip_tab(_s: &State, snap: &EconomySnapshot) -> El {
    let (gainers, losers) = economy::top_movers(snap, 10);
    let flips = economy::flip_opportunities(snap, 18);

    let mut heat = col().w_full().gap(10.0).padding(14.0);
    if gainers.is_empty() && losers.is_empty() {
        heat = heat.child(ui::empty_state(
            "Heatmap",
            "No omens in the market yet",
            "Refresh market to chart 7-day price movers across currencies, fragments, liquids, and essences.",
        ));
    } else {
        heat = heat.child(ui::eyebrow("Top Gainers"));
        for (i, item) in gainers.iter().enumerate() {
            heat = heat.child(
                row()
                    .key(format!("gain-{i}"))
                    .w_full()
                    .items_center()
                    .gap(8.0)
                    .px(10.0)
                    .py(6.0)
                    .radius(6.0)
                    .fill(ui::ok().alpha(0.08))
                    .child(
                        text(item.name.clone())
                            .font(ui::LABEL)
                            .color(ui::text_primary())
                            .truncate_fade()
                            .grow(1.0)
                            .min_w(0.0),
                    )
                    .child(
                        text(economy::format_ex(item.exalted_value))
                            .font(type_::MONO_CAPTION)
                            .color(ui::text_secondary()),
                    )
                    .child(ui::badge(format!("{:+.1}%", item.change_pct), ui::ok())),
            );
        }
        heat = heat.child(ui::rule()).child(ui::eyebrow("Top Losers"));
        for (i, item) in losers.iter().enumerate() {
            heat = heat.child(
                row()
                    .key(format!("loss-{i}"))
                    .w_full()
                    .items_center()
                    .gap(8.0)
                    .px(10.0)
                    .py(6.0)
                    .radius(6.0)
                    .fill(ui::warn().alpha(0.08))
                    .child(
                        text(item.name.clone())
                            .font(ui::LABEL)
                            .color(ui::text_primary())
                            .truncate_fade()
                            .grow(1.0)
                            .min_w(0.0),
                    )
                    .child(
                        text(economy::format_ex(item.exalted_value))
                            .font(type_::MONO_CAPTION)
                            .color(ui::text_secondary()),
                    )
                    .child(ui::badge(format!("{:+.1}%", item.change_pct), ui::warn())),
            );
        }
    }

    let mut flip_list = col().w_full().gap(4.0).padding(12.0);
    if flips.is_empty() {
        flip_list = flip_list.child(
            text("Sync market data to rank high-volume Currency Exchange pairs.")
                .font(ui::META)
                .color(ui::text_muted())
                .wrap(),
        );
    } else {
        for (i, f) in flips.iter().enumerate() {
            flip_list = flip_list.child(
                row()
                    .key(format!("flip-{i}"))
                    .w_full()
                    .items_center()
                    .gap(10.0)
                    .px(10.0)
                    .py(6.0)
                    .radius(6.0)
                    .fill(ui::line(0.03))
                    .child(
                        col()
                            .grow(1.0)
                            .min_w(0.0)
                            .gap(2.0)
                            .child(
                                text(f.name.clone())
                                    .font(ui::LABEL)
                                    .color(ui::text_primary())
                                    .truncate_fade(),
                            )
                            .child(
                                text(f.pair_note.clone())
                                    .font(ui::CAPTION)
                                    .color(ui::text_muted())
                                    .truncate_fade(),
                            ),
                    )
                    .child(
                        text(economy::format_ex(f.exalted_value))
                            .font(type_::MONO_CAPTION)
                            .color(ui::accent()),
                    )
                    .child(ui::badge(
                        format!("{:+.1}%", f.change_pct),
                        if f.change_pct >= 0.0 { ui::ok() } else { ui::warn() },
                    )),
            );
        }
    }

    row()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(16.0)
        .child(
            ui::card()
                .grow(1.0)
                .min_w(0.0)
                .min_h(0.0)
                .child(ui::pane_head("Market Heatmap", "7d movers"))
                .child(ui::rule())
                .child(heat.scroll(ScrollSpec { stick_bottom: false }).grow(1.0).min_h(0.0)),
        )
        .child(
            ui::card()
                .w(430.0)
                .min_w(430.0)
                .min_h(0.0)
                .child(ui::pane_head("Currency Flipping", "liquid pairs"))
                .child(ui::rule())
                .child(flip_list.scroll(ScrollSpec { stick_bottom: false }).grow(1.0).min_h(0.0)),
        )
}

fn trade_links_tab(s: &State) -> El {
    let mut rows = col().w_full().gap(4.0);
    for (idx, link) in s.settings.trade_links.iter().enumerate() {
        let url_open = link.url.clone();
        rows = rows.child(
            row()
                .key(format!("tlink-{idx}"))
                .w_full()
                .items_center()
                .gap(10.0)
                .px(12.0)
                .py(8.0)
                .radius(6.0)
                .fill(ui::line(0.03))
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(2.0)
                        .child(text(link.label.clone()).font(ui::LABEL).color(ui::text_primary()))
                        .child(
                            text(link.url.clone())
                                .font(type_::MONO_CAPTION)
                                .color(ui::text_muted())
                                .truncate_middle(),
                        ),
                )
                .child(
                    ui::button_with_icon(ui::Icon::External, "Open", ui::ButtonKind::Secondary)
                        .on_press(move |_: &mut State| {
                            http::open_url(&url_open);
                        }),
                )
                .child(ui::icon_button(ui::Icon::Close).on_press(move |s: &mut State| {
                    if idx < s.settings.trade_links.len() {
                        s.settings.trade_links.remove(idx);
                        persist_settings_only(s, "Removed Trade link".into());
                    }
                })),
        );
    }

    let add_bar = row()
        .w_full()
        .gap(8.0)
        .items_center()
        .child(
            ui::field("tlink-label")
                .w(200.0)
                .h(32.0)
                .child(
                    text_input(&s.econ_link_label, ui::CAPTION)
                        .color(ui::text_primary())
                        .single_line()
                        .placeholder("Label (e.g. ES Body Armours)", ui::text_muted())
                        .on_edit(|s: &mut State| &mut s.econ_link_label),
                ),
        )
        .child(
            ui::field("tlink-url")
                .grow(1.0)
                .min_w(0.0)
                .h(32.0)
                .child(
                    text_input(&s.econ_link_url, ui::CAPTION)
                        .color(ui::text_primary())
                        .single_line()
                        .placeholder("https://www.pathofexile.com/trade2/...", ui::text_muted())
                        .on_edit(|s: &mut State| &mut s.econ_link_url),
                ),
        )
        .child(
            ui::button_with_icon(ui::Icon::Plus, "Save link", ui::ButtonKind::Primary).on_press(
                |s: &mut State| {
                    let label = s.econ_link_label.text.trim().to_string();
                    let url = s.econ_link_url.text.trim().to_string();
                    if label.is_empty() || !(url.starts_with("https://") || url.starts_with("http://")) {
                        s.econ_status = "Enter a label and valid http(s):// URL".into();
                        return;
                    }
                    s.settings.trade_links.push(TradeLink { label: label.clone(), url });
                    s.econ_link_label.text.clear();
                    s.econ_link_url.text.clear();
                    persist_settings_only(s, format!("Saved bookmark \"{label}\""));
                },
            ),
        );

    ui::card()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(ui::pane_head("Saved Trade Links", format!("{} bookmarks", s.settings.trade_links.len())))
        .child(ui::rule())
        .child(col().w_full().gap(10.0).padding(14.0).child(add_bar))
        .child(ui::rule())
        .child(
            rows.padding(14.0)
                .scroll(ScrollSpec { stick_bottom: false })
                .grow(1.0)
                .min_h(0.0),
        )
}
