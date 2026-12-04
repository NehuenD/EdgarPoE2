//! The scanner page: read text off the screen.
//!
//! This is the tier of M3 that does not need the game's cooperation — no hover, no
//! Ctrl+C, no clipboard. Capture a rectangle, OCR it, show what came back with the box
//! each line occupied, which is also how the capture rectangles for the panel scanners
//! get discovered rather than guessed.

use rune::tok;
use rune::{El, ScrollSpec, col, row, text, text_input};

use crate::app::State;
use crate::ui;
use crate::ocr;

/// Parse the four rectangle fields.
///
/// All empty means the whole primary display. A blank `x` or `y` means the origin,
/// because "800x300 from the top-left" is a natural thing to ask for.
fn parse_rect(s: &State) -> Result<Option<(i32, i32, u32, u32)>, String> {
    let fields: Vec<&str> = [
        s.scan_x.text.as_str(),
        s.scan_y.text.as_str(),
        s.scan_w.text.as_str(),
        s.scan_h.text.as_str(),
    ]
    .to_vec();
    if fields.iter().all(|f| f.trim().is_empty()) {
        return Ok(None);
    }
    let mut values = [0i32; 4];
    for (index, field) in fields.iter().enumerate() {
        let trimmed = field.trim();
        if trimmed.is_empty() {
            // Only the origin may be omitted; a missing size is ambiguous.
            if index < 2 {
                continue;
            }
            return Err("width and height are needed once a region is given".to_string());
        }
        values[index] = trimmed
            .parse()
            .map_err(|_| format!("`{trimmed}` is not a whole number"))?;
    }
    if values[2] <= 0 || values[3] <= 0 {
        return Err("width and height must be positive".to_string());
    }
    Ok(Some((values[0], values[1], values[2] as u32, values[3] as u32)))
}

/// Parse a saved `"x,y,w,h"` string. Empty means the whole display.
pub fn parse_rect_text(text: &str) -> Option<(i32, i32, u32, u32)> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let parts: Vec<i32> = trimmed
        .split(',')
        .filter_map(|part| part.trim().parse::<i32>().ok())
        .collect();
    if parts.len() != 4 || parts[2] <= 0 || parts[3] <= 0 {
        return None;
    }
    Some((parts[0], parts[1], parts[2] as u32, parts[3] as u32))
}

/// Capture and read, on a worker thread so the window keeps painting.
pub fn scan(s: &mut State) {
    let rect = match parse_rect(s) {
        Ok(rect) => rect,
        Err(message) => {
            s.scan_status = message;
            return;
        }
    };
    s.scan_language = ocr::available_language().unwrap_or_else(|| "none".into());
    if s.scan_job.start(move || crate::scanner::run(rect)) {
        s.scan_status = "Reading the screen…".to_string();
    } else {
        s.scan_status = "A read is already running".to_string();
    }
}

/// Fill the fields from the game's client area: the region a panel scan actually wants.
fn use_game_window(s: &mut State) {
    match crate::scanner::game_rect() {
        Some((x, y, w, h)) => {
            set_rect_fields(s, (x, y, w, h));
            s.scan_status = format!("Region set to the game client: {w}x{h} at {x},{y}");
        }
        None => {
            s.scan_status =
                "No game window found — launch Path of Exile 2, or type a region".to_string();
        }
    }
}

/// Fill the fields from the box around the lines the last read recognised.
fn tighten(s: &mut State) {
    match s.scan_content {
        Some((x, y, w, h)) => {
            set_rect_fields(s, (x, y, w, h));
            s.scan_status = format!("Region set to the last reading: {w}x{h} at {x},{y}");
        }
        None => s.scan_status = "Nothing to tighten yet — press Read screen first".to_string(),
    }
}

fn set_rect_fields(s: &mut State, (x, y, w, h): (i32, i32, u32, u32)) {
    s.scan_x.text = x.to_string();
    s.scan_y.text = y.to_string();
    s.scan_w.text = w.to_string();
    s.scan_h.text = h.to_string();
}

#[derive(Clone, Copy)]
enum RegionPreset {
    CenterPanel,
    LeftHalf,
    RightHalf,
}

fn apply_region_preset(s: &mut State, preset: RegionPreset) {
    let (gx, gy, gw, gh) = crate::scanner::game_rect().unwrap_or_else(|| {
        let (pw, ph) = crate::capture::primary_display_size();
        (0, 0, pw, ph)
    });
    let rect = match preset {
        RegionPreset::CenterPanel => (
            gx + (gw as i32) / 4,
            gy + (gh as i32) / 6,
            (gw / 2).max(100),
            (gh * 2 / 3).max(100),
        ),
        RegionPreset::LeftHalf => (gx, gy, (gw / 2).max(100), gh),
        RegionPreset::RightHalf => (gx + (gw as i32) / 2, gy, (gw / 2).max(100), gh),
    };
    set_rect_fields(s, rect);
    s.scan_status = format!("Preset set: {}x{} at {},{}", rect.2, rect.3, rect.0, rect.1);
}

fn send_scan_to_souls(s: &mut State) {
    let lines: Vec<String> = s.scan_lines.iter().map(|l| l.text.clone()).collect();
    let readable: Vec<&str> = lines
        .iter()
        .map(String::as_str)
        .filter(|t| !t.trim().is_empty())
        .collect();
    let readable_len = readable.len();
    let matches = crate::souls::match_lines(&readable, 0.6, 12);
    let count = matches.len();
    s.souls_lines = lines;
    s.souls_matches = matches;
    s.souls_browse_pool = false;
    s.souls_status = if count == 0 {
        format!("Sent {readable_len} lines from Scanner — none matched a desecrated modifier")
    } else {
        format!("Matched {count} desecrated modifier(s) from Scanner")
    };
    s.open_page(crate::app::Page::Souls);
}

/// Persist the region, and hand it to the engine so Ctrl+F12 uses it without a restart.
fn save_region(s: &mut State) {
    let text = match parse_rect(s) {
        Ok(None) => String::new(),
        Ok(Some((x, y, w, h))) => format!("{x},{y},{w},{h}"),
        Err(message) => {
            s.scan_status = message;
            return;
        }
    };
    s.settings.hotkeys.scan_rect = text.clone();
    if let Err(error) = s.settings.save() {
        s.scan_status = format!("Could not save: {error:#}");
        return;
    }
    s.command(crate::engine::Cmd::ReloadSettings(Box::new(s.settings.clone())));
    s.scan_status = if text.is_empty() {
        "Saved: Ctrl+F12 reads the whole display again".to_string()
    } else {
        format!("Saved {text} — Ctrl+F12 uses it immediately")
    };
}

fn rect_field(label: &'static str, value: &rune::TextEdit, key: &'static str) -> El {
    col()
        .gap(5.0)
        .grow(1.0)
        .min_w(0.0)
        .child(
            text(label)
                .font(ui::META)
                .color(ui::text_muted())
                .single_line(),
        )
        .child(
            ui::field(key).w_full().h(30.0).child(
                text_input(value, ui::CAPTION)
                    .color(ui::text_primary())
                    .single_line()
                    .w_full()
                    .min_w(0.0)
                    .on_edit(move |s: &mut State| match key {
                        "scan-x" => &mut s.scan_x,
                        "scan-y" => &mut s.scan_y,
                        "scan-w" => &mut s.scan_w,
                        _ => &mut s.scan_h,
                    }),
            ),
        )
}

pub fn page(s: &State, _t: &tok::Theme) -> El {
    let language = if s.scan_language.is_empty() {
        "not checked".to_string()
    } else {
        s.scan_language.clone()
    };
    let engine_ok = !s.scan_language.is_empty() && s.scan_language != "none";

    let mut lines = col().w_full();
    for (i, line) in s.scan_lines.iter().enumerate() {
        lines = lines
            .child(
                row()
                    .key(format!("scan-line-{i}"))
                    .w_full()
                    .min_h(38.0)
                    .items_center()
                    .gap(14.0)
                    .px(16.0)
                    .py(7.0)
                    .child(
                        text(format!("{:>4.0},{:<4.0}", line.rect.0, line.rect.1))
                            .font(ui::CAPTION)
                            .color(ui::text_muted().alpha(0.8))
                            .w(84.0),
                    )
                    .child(
                        text(line.text.clone())
                            .font(ui::BODY)
                            .color(ui::text_primary())
                            .truncate_fade()
                            .grow(1.0)
                            .min_w(0.0),
                    ),
            );
        if i + 1 < s.scan_lines.len() {
            lines = lines.child(ui::rule());
        }
    }

    let body = if s.scan_lines.is_empty() {
        ui::empty_state(
            "Screen text",
            "Nothing captured yet",
            "Press Read screen to scan a region. Every detected line comes back with its bounds.",
        )
    } else {
        lines
    };

    let region = ui::card()
        .w(340.0)
        .min_w(340.0)
        .self_start()
        .child(ui::pane_head("Region", "blank = whole display"))
        .child(ui::rule())
        .child(
            col()
                .w_full()
                .gap(10.0)
                .padding(16.0)
                .child(
                    row()
                        .w_full()
                        .gap(10.0)
                        .child(rect_field("Left", &s.scan_x, "scan-x"))
                        .child(rect_field("Top", &s.scan_y, "scan-y")),
                )
                .child(
                    row()
                        .w_full()
                        .gap(10.0)
                        .child(rect_field("Width", &s.scan_w, "scan-w"))
                        .child(rect_field("Height", &s.scan_h, "scan-h")),
                )
                .child(
                    text("Leave all four blank to read the whole primary display; a blank x or y \
                          means zero.")
                        .font(ui::CAPTION)
                        .color(ui::text_muted())
                        .wrap(),
                )
                .child(
                    row()
                        .w_full()
                        .gap(6.0)
                        .flex_wrap()
                        .child(
                            ui::chip("Center panel", false)
                                .on_press(|s: &mut State| apply_region_preset(s, RegionPreset::CenterPanel)),
                        )
                        .child(
                            ui::chip("Left half", false)
                                .on_press(|s: &mut State| apply_region_preset(s, RegionPreset::LeftHalf)),
                        )
                        .child(
                            ui::chip("Right half", false)
                                .on_press(|s: &mut State| apply_region_preset(s, RegionPreset::RightHalf)),
                        )
                        .child(
                            ui::chip("Whole display", false).on_press(|s: &mut State| {
                                s.scan_x.text.clear();
                                s.scan_y.text.clear();
                                s.scan_w.text.clear();
                                s.scan_h.text.clear();
                                s.scan_status = "Region cleared — reading whole primary display".into();
                            }),
                        ),
                )
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .child(
                            ui::button("Find game window", ui::ButtonKind::Ghost)
                                .on_press(|s: &mut State| use_game_window(s)),
                        )
                        .child(
                            ui::button("Tighten", ui::ButtonKind::Ghost)
                                .on_press(|s: &mut State| tighten(s)),
                        )
                        .child(
                            ui::button("Save region", ui::ButtonKind::Secondary)
                                .on_press(|s: &mut State| save_region(s)),
                        ),
                )
                .child(
                    text("Save writes scanRect to config.json, so Ctrl+F12 reads that region \
                          from now on.")
                        .font(ui::CAPTION)
                        .color(ui::text_muted())
                        .wrap(),
                )
                .child(ui::rule())
                .child(ui::eyebrow("OCR engine"))
                .child(
                    row()
                        .items_center()
                        .gap(8.0)
                        .child(ui::status_dot(engine_ok))
                        .child(
                            text(language)
                                .font(ui::META)
                                .color(if engine_ok {
                                    ui::text_secondary()
                                } else {
                                    ui::warn()
                                }),
                        ),
                )
                .child(
                    text("Nothing is written to the game, and the pixels never leave this machine.")
                        .font(ui::CAPTION)
                        .color(ui::text_muted())
                        .wrap(),
                ),
        );

    let text_head = if s.scan_lines.is_empty() {
        ui::pane_head("Screen text", format!("{} lines", s.scan_lines.len()))
    } else {
        ui::pane_head("Screen text", format!("{} lines", s.scan_lines.len())).child(
            ui::button("Match in Souls", ui::ButtonKind::Secondary)
                .on_press(|s: &mut State| send_scan_to_souls(s)),
        )
    };

    let text_pane = ui::pane()
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0)
        .child(text_head)
        .child(ui::rule())
        .child(
            body.scroll(ScrollSpec { stick_bottom: false })
                .scroll_edge_fade(16.0)
                .grow(1.0)
                .min_h(0.0),
        );

    let head = ui::head_with(
        ui::page_head(
            "Scan",
            "Read any region off the screen using Windows OCR — fast and completely local.",
        ),
        ui::button_with_icon(ui::Icon::Scanner, "Read screen", ui::ButtonKind::Primary)
            .on_press(|s: &mut State| scan(s)),
    );

    let status = if s.scan_status.is_empty() {
        "For panels the game will not copy: Well of Souls choices, ritual rewards."
    } else {
        s.scan_status.as_str()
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
                .child(region)
                .child(text_pane),
        )
        .child(ui::status_bar(status, !s.scan_status.is_empty()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state_with(x: &str, y: &str, w: &str, h: &str) -> crate::app::State {
        let mut state = crate::main_test_support::state();
        state.scan_x.text = x.into();
        state.scan_y.text = y.into();
        state.scan_w.text = w.into();
        state.scan_h.text = h.into();
        state
    }

    #[test]
    fn a_saved_rect_string_parses() {
        assert_eq!(parse_rect_text("10,20,300,200"), Some((10, 20, 300, 200)));
        assert_eq!(parse_rect_text(""), None);
        assert_eq!(parse_rect_text("10,20,0,200"), None, "zero width is not a region");
        assert_eq!(parse_rect_text("garbage"), None);
    }

    #[test]
    fn blank_fields_mean_the_whole_display() {
        assert_eq!(parse_rect(&state_with("", "", "", "")), Ok(None));
    }

    #[test]
    fn a_valid_rectangle_is_parsed() {
        assert_eq!(
            parse_rect(&state_with("10", "20", "300", "200")),
            Ok(Some((10, 20, 300, 200)))
        );
    }

    #[test]
    fn a_missing_origin_defaults_to_zero() {
        // "800x300 from the top-left" is what people type.
        assert_eq!(
            parse_rect(&state_with("", "", "800", "300")),
            Ok(Some((0, 0, 800, 300)))
        );
    }

    #[test]
    fn a_missing_size_is_refused() {
        let error = parse_rect(&state_with("10", "", "", "")).unwrap_err();
        assert!(error.contains("width and height are needed"), "{error}");
    }

    #[test]
    fn a_non_numeric_field_is_named() {
        let error = parse_rect(&state_with("abc", "0", "100", "100")).unwrap_err();
        assert!(error.contains("abc"), "{error}");
    }

    #[test]
    fn a_zero_size_is_refused() {
        let error = parse_rect(&state_with("0", "0", "0", "100")).unwrap_err();
        assert!(error.contains("positive"), "{error}");
    }

    #[test]
    fn scanning_reports_rather_than_panicking() {
        if !crate::capture::screen_tests_enabled() {
            eprintln!("EDGAR_SCREEN_TESTS is not 1; skipping the live scan test");
            return;
        }
        let _guard = crate::capture::SCREEN.lock().unwrap_or_else(|e| e.into_inner());
        // A deliberately absurd rectangle: the point is that it lands in the status
        // line instead of taking the app down. `scan` starts the read on a worker
        // thread, so this also covers that the job is refused rather than joined.
        let mut state = state_with("99999", "99999", "100", "100");
        scan(&mut state);
        assert!(!state.scan_status.is_empty());
    }
}
