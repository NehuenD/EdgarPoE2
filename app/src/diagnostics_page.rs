//! The Diagnostics page: which files this install uses, which data version it carries,
//! what the environment offers, and the end of the log.
//!
//! This is the page to open when something "did nothing": it makes the silent failure
//! modes (no OCR language, no tray, a config that fell back to defaults, a stale data
//! file) visible in one place, with a copyable report.

use rune::tok;
use rune::{El, ScrollSpec, col, el, row, text};

use crate::app::State;
use crate::diagnostics;
use crate::ui;

pub fn page(s: &State, _t: &tok::Theme) -> El {
    let snapshot = diagnostics::snapshot();
    let report = snapshot.report();
    let copy_report = report.clone();

    let head = ui::head_with(
        ui::page_head(
            "Diagnostics",
            "Local files, data versions, environment, and recent log entries.",
        ),
        row()
            .items_center()
            .gap(8.0)
            .child(
                ui::button_with_icon(ui::Icon::Refresh, "Refresh", ui::ButtonKind::Ghost)
                    .on_press(|s: &mut State| {
                        diagnostics::refresh();
                        s.diag_status = "Reading refreshed".into();
                    }),
            )
            .child(
                ui::button_with_icon(ui::Icon::Info, "Check tray icon", ui::ButtonKind::Ghost)
                    .on_press(|s: &mut State| {
                        s.diag_status = "Checking the tray icon…".into();
                        s.diag_job.start(|| crate::tray::check());
                    }),
            )
            .child(
                ui::button_with_icon(ui::Icon::Copy, "Copy report", ui::ButtonKind::Primary)
                    .on_press(move |s: &mut State| {
                        if crate::platform::copy_to_clipboard(&copy_report) {
                            s.diag_status = "Report copied to the clipboard".into();
                        } else {
                            s.diag_status = "Clipboard is busy — try again".into();
                        }
                    }),
            ),
    );

    let mut status = ui::card()
        .w_full()
        .child(ui::pane_head("Status", format!("v{}", snapshot.version)))
        .child(ui::rule())
        .child(
            col()
                .w_full()
                .gap(8.0)
                .padding(14.0)
                .child(fact_row("Build", crate::buildinfo::label(), true))
                .child(fact_row(
                    "OCR engine",
                    snapshot.ocr.clone().unwrap_or_else(|| "no engine".into()),
                    snapshot.ocr.is_some(),
                ))
                .child(fact_row("Window", "one instance at a time".into(), true))
                .child(fact_row("Display", snapshot.display.clone(), true)),
        );

    for problem in &snapshot.problems {
        status = status.child(
            row()
                .w_full()
                .items_start()
                .gap(8.0)
                .px(14.0)
                .pb(10.0)
                .child(el().size(6.0, 6.0).radius(3.0).fill(ui::warn()))
                .child(
                    text(problem.clone())
                        .font(ui::META)
                        .color(ui::warn())
                        .wrap()
                        .grow(1.0)
                        .min_w(0.0),
                ),
        );
    }
    if let Some(crash) = &snapshot.last_crash {
        let first = crash.lines().next().unwrap_or("a panic was recorded");
        status = status.child(
            row()
                .w_full()
                .items_start()
                .gap(8.0)
                .px(14.0)
                .pb(10.0)
                .child(el().size(6.0, 6.0).radius(3.0).fill(ui::warn()))
                .child(
                    text(format!("Last run crashed: {first}"))
                        .font(ui::META)
                        .color(ui::warn())
                        .wrap()
                        .grow(1.0)
                        .min_w(0.0),
                ),
        );
    }

    let paths = ui::card()
        .w_full()
        .child(ui::pane_head("Files", "local only"))
        .child(ui::rule())
        .child(
            col()
                .w_full()
                .gap(6.0)
                .padding(14.0)
                .child(path_row("Config", &snapshot.config))
                .child(path_row("State", &snapshot.state))
                .child(path_row("Log", &snapshot.log))
                .child(path_row("Guides", &snapshot.guides_dir)),
        );

    let facts = &snapshot.facts;
    let data = ui::card()
        .w_full()
        .child(ui::pane_head("Data", "compiled in"))
        .child(ui::rule())
        .child(
            row()
                .w_full()
                .items_center()
                .gap(8.0)
                .padding(14.0)
                .child(ui::stat(facts.route_steps.to_string(), "route steps"))
                .child(ui::stat(facts.route_acts.to_string(), "acts"))
                .children(crate::features::TREE.then(|| ui::stat(facts.tree_nodes.to_string(), "passives")))
                .children(crate::features::TREE.then(|| ui::stat(facts.ascendancies.to_string(), "ascendancies"))),
        )
        .child(
            row()
                .w_full()
                .items_center()
                .gap(8.0)
                .padding(14.0)
                .child(ui::stat(facts.souls_mods.to_string(), "soul mods"))
                .child(ui::stat(facts.presets.to_string(), "presets"))
                .child(ui::stat(facts.guides.to_string(), "guides"))
                .children(crate::features::TREE.then(|| ui::stat(facts.tree_classes.to_string(), "classes"))),
        );

    let mut log_lines = col().w_full().gap(1.0);
    if snapshot.log_tail.is_empty() {
        log_lines = log_lines.child(
            text("No log lines yet")
                .font(ui::META)
                .color(ui::text_muted())
                .padding(14.0),
        );
    }
    for line in &snapshot.log_tail {
        log_lines = log_lines.child(
            text(line.clone())
                .font(ui::CODE)
                .color(ui::text_secondary())
                .truncate_middle()
                .single_line(),
        );
    }
    let log = ui::card()
        .w_full()
        .child(ui::pane_head("Log", "newest last"))
        .child(ui::rule())
        .child(
            col()
                .w_full()
                .padding(10.0)
                .child(
                    log_lines
                        .scroll(ScrollSpec { stick_bottom: false })
                        .scroll_edge_fade(10.0)
                        .h(260.0),
                ),
        );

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
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .min_h(0.0)
                        .gap(16.0)
                        .child(status)
                        .child(paths)
                        .scroll(ScrollSpec { stick_bottom: false }),
                )
                .child(
                    col()
                        .w(460.0)
                        .min_w(460.0)
                        .min_h(0.0)
                        .gap(16.0)
                        .child(data)
                        .child(log)
                        .scroll(ScrollSpec { stick_bottom: false }),
                ),
        )
        .child(ui::status_bar(
            if s.diag_status.is_empty() {
                "Everything here is read from this machine; nothing is sent anywhere."
            } else {
                &s.diag_status
            },
            !s.diag_status.is_empty(),
        ))
}

fn fact_row(label: &str, value: String, ok: bool) -> El {
    row()
        .w_full()
        .items_center()
        .gap(8.0)
        .child(ui::status_dot(ok))
        .child(text(label).font(ui::LABEL).color(ui::text_secondary()).w(110.0))
        .child(
            text(value)
                .font(ui::META)
                .color(ui::text_primary())
                .truncate_middle()
                .grow(1.0)
                .min_w(0.0),
        )
}

fn path_row(label: &str, path: &std::path::Path) -> El {
    row()
        .w_full()
        .items_center()
        .gap(10.0)
        .child(
            text(label)
                .font(ui::CAPTION)
                .color(ui::text_muted())
                .w(64.0),
        )
        .child(
            text(path.display().to_string())
                .font(ui::CODE)
                .color(ui::text_secondary())
                .truncate_middle()
                .grow(1.0)
                .min_w(0.0),
        )
}
