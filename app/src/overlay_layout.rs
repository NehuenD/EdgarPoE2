//! Where each overlay card sits inside its fullscreen surface.
//!
//! The overlays are transparent windows covering a display; the card is the visible
//! part. Before this module every card had a hardcoded pin (for example
//! `oy + 470.0` for the scan readout), so changing the layout meant changing code.
//! A [`Placement`] stores the same information relative to an anchor, which survives
//! a different resolution or a windowed game and can be edited from the controls
//! window.
//!
//! The geometry is deliberately pure: no Rune, no window handles and no file access.
//! That keeps it testable and lets the renderer, the editor and the persisted config
//! share one definition of where a card is.

use serde::{Deserialize, Serialize};

/// Offset used by [`Placement::default`] and for a malformed offset field.
const DEFAULT_OFFSET: f32 = 24.0;

/// A corner (or the centre) of the overlay that a card is placed against.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Anchor {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    Center,
}

/// Where one overlay card sits inside its fullscreen overlay.
///
/// `dx` and `dy` are measured inward from the anchor, so they are non-negative: a
/// card at the left edge has `dx == 0`, never a negative offset. That keeps the
/// editor's number fields unambiguous. For [`Anchor::Center`] the card is centred
/// first and the offsets move it right and down from there, which is the only
/// direction the non-negative invariant allows.
///
/// `scale` and `opacity` are user-facing multipliers; their legal ranges are
/// [`MIN_SCALE`]..[`MAX_SCALE`] and [`MIN_OPACITY`]..[`MAX_OPACITY`]. [`clamped`] is
/// the single entry point that turns a stored or dragged value back into those
/// invariants.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Placement {
    pub anchor: Anchor,
    /// Offset from the anchor inside the overlay, in points.
    pub dx: f32,
    pub dy: f32,
    /// 1.0 is the designed size.
    pub scale: f32,
    /// 1.0 is opaque.
    pub opacity: f32,
}

impl Default for Placement {
    fn default() -> Self {
        Self {
            anchor: Anchor::TopLeft,
            dx: DEFAULT_OFFSET,
            dy: DEFAULT_OFFSET,
            scale: 1.0,
            opacity: 1.0,
        }
    }
}

/// Smallest allowed card scale.
pub const MIN_SCALE: f32 = 0.75;
/// Largest allowed card scale.
pub const MAX_SCALE: f32 = 1.5;
/// Smallest allowed opacity. Below this the card becomes hard to read against the game.
pub const MIN_OPACITY: f32 = 0.35;
/// Largest allowed opacity.
pub const MAX_OPACITY: f32 = 1.0;
/// Card size after scaling.
///
/// A non-positive or non-finite scale falls back to the designed size rather than
/// producing a zero-width rectangle that cannot be grabbed. The user-facing bounds
/// are applied by [`clamped`], not here: this function only has to keep the geometry
/// finite and positive. Invalid base sizes fall back to 1.0 for the same reason.
pub fn card_size(placement: &Placement, base: (f32, f32)) -> (f32, f32) {
    let scale = if placement.scale.is_finite() && placement.scale > 0.0 {
        placement.scale
    } else {
        1.0
    };
    (scaled(base.0, scale), scaled(base.1, scale))
}

fn scaled(base: f32, scale: f32) -> f32 {
    let base = if base.is_finite() && base > 0.0 {
        base
    } else {
        1.0
    };
    let size = base * scale;
    if size.is_finite() && size > 0.0 {
        size
    } else {
        base
    }
}

/// Top-left of the card inside an overlay of `area`, for this anchor and offset.
///
/// Invalid offsets and scales fall back the same way as in [`clamped`], so a
/// malformed stored value cannot produce a NaN rectangle. The result can still be
/// outside `area` when the offset is larger than the room or the card is bigger than
/// the overlay; [`clamped`] is what repairs that.
pub fn point(placement: &Placement, base: (f32, f32), area: (f32, f32)) -> (f32, f32) {
    let (card_w, card_h) = card_size(placement, base);
    let (area_w, area_h) = clean_area(area);
    let dx = clean_offset(placement.dx);
    let dy = clean_offset(placement.dy);

    match placement.anchor {
        Anchor::TopLeft => (dx, dy),
        Anchor::TopRight => (area_w - card_w - dx, dy),
        Anchor::BottomLeft => (dx, area_h - card_h - dy),
        Anchor::BottomRight => (area_w - card_w - dx, area_h - card_h - dy),
        Anchor::Center => ((area_w - card_w) / 2.0 + dx, (area_h - card_h) / 2.0 + dy),
    }
}

/// Move a card by a screen-space delta, as a drag does.
///
/// The card starts from its clamped placement, so a bad persisted value cannot turn
/// a drag into a teleport. The new top-left is clamped into `area` and the nearest
/// anchor is chosen for it, which is what re-homes a card when it is dragged across
/// the overlay instead of leaving an enormous offset. A card that does not fit is
/// pinned to 0 on both axes.
pub fn dragged(
    placement: &Placement,
    by: (f32, f32),
    base: (f32, f32),
    area: (f32, f32),
) -> Placement {
    let current = clamped(placement, base, area);
    let (area_w, area_h) = clean_area(area);
    let (card_w, card_h) = card_size(&current, base);
    let (start_x, start_y) = point(&current, base, area);

    // A non-finite pointer delta means "no movement"; letting it through would
    // poison the clamp and lose the card's position.
    let step_x = finite_or_zero(by.0);
    let step_y = finite_or_zero(by.1);
    let x = clamp_into(start_x as f64 + step_x as f64, card_w, area_w);
    let y = clamp_into(start_y as f64 + step_y as f64, card_h, area_h);

    let (anchor, dx, dy) = nearest_anchor(x, y, (card_w, card_h), (area_w, area_h));
    let moved = Placement {
        anchor,
        dx,
        dy,
        scale: current.scale,
        opacity: current.opacity,
    };
    clamped(&moved, base, area)
}

/// Clamp scale and opacity and keep the card on screen.
///
/// Call this after any edit or load. Fields with NaN, negative or infinite values
/// fall back to the placement default for that field; finite scale and opacity are
/// then bounded. Offsets are bounded by what the card and overlay allow, which is
/// enough to keep every anchor inside the overlay: the card's top-left is a linear
/// function of the offset with a slope of one. A card larger than the overlay has no
/// meaningful anchor, so it is pinned to the top-left at 0,0; that is stable, so
/// clamping twice returns the same placement.
pub fn clamped(placement: &Placement, base: (f32, f32), area: (f32, f32)) -> Placement {
    let scale = clean_scale(placement.scale);
    let opacity = clean_opacity(placement.opacity);
    let mut fixed = Placement {
        anchor: placement.anchor,
        dx: clean_offset(placement.dx),
        dy: clean_offset(placement.dy),
        scale,
        opacity,
    };

    let (area_w, area_h) = clean_area(area);
    let (card_w, card_h) = card_size(&fixed, base);
    if card_w > area_w || card_h > area_h {
        fixed.anchor = Anchor::TopLeft;
        fixed.dx = 0.0;
        fixed.dy = 0.0;
        return fixed;
    }

    let max_dx = non_negative(area_w - card_w);
    let max_dy = non_negative(area_h - card_h);
    // The centre has only half the room in each direction; the four corners have
    // all of it. Bounding the offset directly avoids re-deriving a position and
    // makes a second clamp an exact no-op.
    let (limit_dx, limit_dy) = if fixed.anchor == Anchor::Center {
        (max_dx / 2.0, max_dy / 2.0)
    } else {
        (max_dx, max_dy)
    };
    fixed.dx = non_negative(fixed.dx.min(limit_dx));
    fixed.dy = non_negative(fixed.dy.min(limit_dy));
    fixed
}

/// Reset one overlay to the designed placement.
#[allow(dead_code)] // kept for the overlay editor
pub fn reset() -> Placement {
    Placement::default()
}

/// Human-readable summary for the editor row, e.g. `top-left · 24, 24 · 100% · 100%`.
///
/// Fields are normalised first so a stale or hand-edited config cannot put `NaN` or
/// a negative number in the row.
pub fn summary(placement: &Placement) -> String {
    format!(
        "{} · {}, {} · {} · {}",
        anchor_label(placement.anchor),
        clean_offset(placement.dx),
        clean_offset(placement.dy),
        percent(clean_scale(placement.scale)),
        percent(clean_opacity(placement.opacity)),
    )
}

fn anchor_label(anchor: Anchor) -> &'static str {
    match anchor {
        Anchor::TopLeft => "top-left",
        Anchor::TopRight => "top-right",
        Anchor::BottomLeft => "bottom-left",
        Anchor::BottomRight => "bottom-right",
        Anchor::Center => "center",
    }
}

fn percent(value: f32) -> String {
    format!("{:.0}%", value * 100.0)
}

/// A non-finite or negative offset is replaced with the designed 24-point inset.
///
/// `-0.0` is collapsed to `0.0` so equality and summaries stay stable.
fn clean_offset(value: f32) -> f32 {
    if !value.is_finite() || value < 0.0 {
        DEFAULT_OFFSET
    } else if value == 0.0 {
        0.0
    } else {
        value
    }
}

/// Invalid scales fall back to 1.0; finite non-negative ones are bounded.
fn clean_scale(value: f32) -> f32 {
    if !value.is_finite() || value < 0.0 {
        1.0
    } else {
        value.clamp(MIN_SCALE, MAX_SCALE)
    }
}

/// Invalid opacities fall back to 1.0; finite non-negative ones are bounded.
fn clean_opacity(value: f32) -> f32 {
    if !value.is_finite() || value < 0.0 {
        1.0
    } else {
        value.clamp(MIN_OPACITY, MAX_OPACITY)
    }
}

/// A NaN, infinite or negative overlay extent is treated as empty.
fn clean_area(area: (f32, f32)) -> (f32, f32) {
    (extent(area.0), extent(area.1))
}

fn extent(value: f32) -> f32 {
    if value.is_finite() && value > 0.0 {
        value
    } else {
        0.0
    }
}

fn finite_or_zero(value: f32) -> f32 {
    if value.is_finite() { value } else { 0.0 }
}

fn non_negative(value: f32) -> f32 {
    if value.is_finite() && value > 0.0 {
        value
    } else {
        0.0
    }
}

/// Clamp a dragged coordinate into `0..=extent - size`, in f64 so a large but finite
/// f32 delta cannot overflow before the clamp sees it.
fn clamp_into(value: f64, size: f32, extent: f32) -> f32 {
    if size as f64 > extent as f64 {
        return 0.0;
    }
    let max = extent as f64 - size as f64;
    let value = if value.is_nan() { 0.0 } else { value };
    value.clamp(0.0, max) as f32
}

/// Choose the anchor whose zero-offset slot is nearest to the dropped card.
///
/// Ties keep the earlier anchor in the list, so top-left wins a tie. The centre is
/// only considered when its derived offsets are non-negative; a card dropped above
/// or left of the centre therefore re-homes to a corner instead of needing a
/// negative offset.
fn nearest_anchor(x: f32, y: f32, card: (f32, f32), area: (f32, f32)) -> (Anchor, f32, f32) {
    let mut best = (Anchor::TopLeft, non_negative(x), non_negative(y));
    let mut best_distance = distance_to_home(best.1, best.2, Anchor::TopLeft, card, area);

    for anchor in [
        Anchor::TopRight,
        Anchor::BottomLeft,
        Anchor::BottomRight,
        Anchor::Center,
    ] {
        let (dx, dy) = offset_for(anchor, x, y, card, area);
        if dx < 0.0 || dy < 0.0 {
            continue;
        }
        let distance = distance_to_home(x, y, anchor, card, area);
        if distance < best_distance {
            best_distance = distance;
            best = (anchor, non_negative(dx), non_negative(dy));
        }
    }

    best
}

/// Distance from a card's top-left to an anchor's zero-offset slot.
fn distance_to_home(x: f32, y: f32, anchor: Anchor, card: (f32, f32), area: (f32, f32)) -> f64 {
    let (home_x, home_y) = anchor_home(anchor, card, area);
    let dx = x as f64 - home_x as f64;
    let dy = y as f64 - home_y as f64;
    dx * dx + dy * dy
}

/// Top-left of the card when the anchor's offsets are zero.
fn anchor_home(anchor: Anchor, card: (f32, f32), area: (f32, f32)) -> (f32, f32) {
    let max_x = area.0 - card.0;
    let max_y = area.1 - card.1;
    match anchor {
        Anchor::TopLeft => (0.0, 0.0),
        Anchor::TopRight => (max_x, 0.0),
        Anchor::BottomLeft => (0.0, max_y),
        Anchor::BottomRight => (max_x, max_y),
        Anchor::Center => (max_x / 2.0, max_y / 2.0),
    }
}

/// The offsets that put the card's top-left at `x`,`y` for this anchor.
fn offset_for(anchor: Anchor, x: f32, y: f32, card: (f32, f32), area: (f32, f32)) -> (f32, f32) {
    let (home_x, home_y) = anchor_home(anchor, card, area);
    match anchor {
        Anchor::TopLeft => (x, y),
        Anchor::TopRight => (home_x - x, y),
        Anchor::BottomLeft => (x, home_y - y),
        Anchor::BottomRight => (home_x - x, home_y - y),
        Anchor::Center => (x - home_x, y - home_y),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: (f32, f32) = (300.0, 120.0);
    const AREA: (f32, f32) = (1920.0, 1080.0);

    /// Geometry tolerance: a hundredth of a point is far below one pixel.
    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() <= 0.01
    }

    fn placement(anchor: Anchor, dx: f32, dy: f32, scale: f32, opacity: f32) -> Placement {
        Placement {
            anchor,
            dx,
            dy,
            scale,
            opacity,
        }
    }

    #[test]
    fn anchors_put_the_card_in_the_expected_corner() {
        let pinned = |anchor| placement(anchor, 24.0, 24.0, 1.0, 1.0);
        let expected = [
            (Anchor::TopLeft, (24.0, 24.0)),
            (Anchor::TopRight, (1920.0 - 300.0 - 24.0, 24.0)),
            (Anchor::BottomLeft, (24.0, 1080.0 - 120.0 - 24.0)),
            (
                Anchor::BottomRight,
                (1920.0 - 300.0 - 24.0, 1080.0 - 120.0 - 24.0),
            ),
            (Anchor::Center, (834.0, 504.0)),
        ];

        for (anchor, (expected_x, expected_y)) in expected {
            let (x, y) = point(&pinned(anchor), BASE, AREA);
            assert!(
                close(x, expected_x) && close(y, expected_y),
                "{anchor:?}: got ({x}, {y}), expected ({expected_x}, {expected_y})"
            );
        }
    }

    #[test]
    fn centre_with_zero_offsets_is_exactly_centred() {
        let centred = placement(Anchor::Center, 0.0, 0.0, 1.0, 1.0);
        let (x, y) = point(&centred, BASE, AREA);
        assert!(
            close(x, (1920.0 - 300.0) / 2.0),
            "centre x should be 810, got {x}"
        );
        assert!(
            close(y, (1080.0 - 120.0) / 2.0),
            "centre y should be 480, got {y}"
        );
    }

    #[test]
    fn scaling_changes_the_card_and_the_point_follows_it() {
        let scaled = placement(Anchor::TopRight, 24.0, 24.0, 1.25, 1.0);
        let (width, height) = card_size(&scaled, BASE);
        assert!(
            close(width, 375.0) && close(height, 150.0),
            "scale 1.25 should grow 300x120 to 375x150, got {width}x{height}"
        );

        let (x, y) = point(&scaled, BASE, AREA);
        assert!(
            close(x, 1920.0 - 375.0 - 24.0),
            "top-right x must use the scaled width, got {x}"
        );
        assert!(close(y, 24.0), "top-right y is the inward offset, got {y}");

        let designed = placement(Anchor::TopRight, 24.0, 24.0, 1.0, 1.0);
        let (designed_x, _) = point(&designed, BASE, AREA);
        assert!(
            x < designed_x,
            "the larger card must start to the left of the designed one ({x} vs {designed_x})"
        );
    }

    #[test]
    fn dragging_to_a_corner_rehomes_the_card_and_keeps_it_inside() {
        let start = Placement::default();
        let dropped = dragged(&start, (10_000.0, 10_000.0), BASE, AREA);
        assert_eq!(
            dropped.anchor,
            Anchor::BottomRight,
            "dragging past the bottom-right should switch the anchor"
        );
        let (x, y) = point(&dropped, BASE, AREA);
        assert!(
            close(x, 1920.0 - 300.0) && close(y, 1080.0 - 120.0),
            "bottom-right card should be flush after overshooting, got ({x}, {y})"
        );
        assert!(
            x >= 0.0 && y >= 0.0 && x + 300.0 <= 1920.0 && y + 120.0 <= 1080.0,
            "dragged card escaped the overlay: ({x}, {y})"
        );

        let back = dragged(&dropped, (-10_000.0, -10_000.0), BASE, AREA);
        assert_eq!(
            back.anchor,
            Anchor::TopLeft,
            "dragging back past the top-left should switch the anchor again"
        );
        let (x, y) = point(&back, BASE, AREA);
        assert!(
            close(x, 0.0) && close(y, 0.0),
            "top-left card should be flush after overshooting, got ({x}, {y})"
        );
    }

    #[test]
    fn dragging_near_the_middle_rehomes_to_the_centre() {
        let dropped = dragged(&Placement::default(), (800.0, 500.0), BASE, AREA);
        assert_eq!(
            dropped.anchor,
            Anchor::Center,
            "a card dropped just right of and below the centre slot is nearest the centre"
        );
        let (x, y) = point(&dropped, BASE, AREA);
        assert!(
            close(x, 824.0) && close(y, 524.0),
            "the centre anchor must not move the dropped card: got ({x}, {y})"
        );
    }

    #[test]
    fn clamping_repairs_bad_numbers_and_keeps_the_card_on_screen() {
        let bad = Placement {
            anchor: Anchor::BottomRight,
            dx: f32::INFINITY,
            dy: f32::NAN,
            scale: -1.0,
            opacity: 99.0,
        };
        let fixed = clamped(&bad, BASE, AREA);
        assert_eq!(
            fixed.anchor,
            Anchor::BottomRight,
            "anchor survives sanitising"
        );
        assert!(
            close(fixed.dx, 24.0),
            "infinite dx should fall back to 24, got {}",
            fixed.dx
        );
        assert!(
            close(fixed.dy, 24.0),
            "NaN dy should fall back to 24, got {}",
            fixed.dy
        );
        assert!(
            close(fixed.scale, 1.0),
            "negative scale should fall back to 1.0, got {}",
            fixed.scale
        );
        assert!(
            close(fixed.opacity, 1.0),
            "opacity above 1.0 should clamp, got {}",
            fixed.opacity
        );
        let (x, y) = point(&fixed, BASE, AREA);
        assert!(
            x >= 0.0 && y >= 0.0 && x + 300.0 <= 1920.0 && y + 120.0 <= 1080.0,
            "fixed bottom-right card is outside the overlay: ({x}, {y})"
        );

        let high = Placement {
            anchor: Anchor::TopLeft,
            dx: -1.0,
            dy: f32::NEG_INFINITY,
            scale: 99.0,
            opacity: -1.0,
        };
        let fixed = clamped(&high, BASE, AREA);
        assert!(
            close(fixed.dx, 24.0) && close(fixed.dy, 24.0),
            "negative and infinite offsets should fall back to 24: ({}, {})",
            fixed.dx,
            fixed.dy
        );
        assert!(
            close(fixed.scale, MAX_SCALE),
            "scale should clamp to {MAX_SCALE}, got {}",
            fixed.scale
        );
        assert!(
            close(fixed.opacity, 1.0),
            "negative opacity should fall back to 1.0, got {}",
            fixed.opacity
        );

        let nan = placement(Anchor::Center, 0.0, 0.0, f32::NAN, f32::NAN);
        let fixed = clamped(&nan, BASE, AREA);
        assert!(
            close(fixed.scale, 1.0) && close(fixed.opacity, 1.0),
            "NaN scale and opacity should fall back to 1.0: {} / {}",
            fixed.scale,
            fixed.opacity
        );

        let huge = placement(Anchor::TopLeft, 10_000.0, 10_000.0, 1.0, 0.5);
        let fixed = clamped(&huge, BASE, AREA);
        assert!(
            close(fixed.dx, 1920.0 - 300.0) && close(fixed.dy, 1080.0 - 120.0),
            "offsets should clamp to the largest legal inset: ({}, {})",
            fixed.dx,
            fixed.dy
        );

        let zero = placement(Anchor::TopLeft, 0.0, 0.0, 0.0, 0.0);
        let fixed = clamped(&zero, BASE, AREA);
        assert!(
            close(fixed.scale, MIN_SCALE) && close(fixed.opacity, MIN_OPACITY),
            "zero scale/opacity should clamp to the minimums: {} / {}",
            fixed.scale,
            fixed.opacity
        );
    }

    #[test]
    fn oversized_cards_pin_at_the_origin_and_clamping_is_idempotent() {
        let base = (400.0, 300.0);
        let area = (200.0, 100.0);
        let oversized = placement(Anchor::BottomRight, 10.0, 10.0, 1.0, 0.5);

        let once = clamped(&oversized, base, area);
        assert_eq!(
            once.anchor,
            Anchor::TopLeft,
            "an oversized card has no meaningful corner, so it should pin top-left"
        );
        assert!(
            close(once.dx, 0.0) && close(once.dy, 0.0),
            "oversized card offsets should be 0: ({}, {})",
            once.dx,
            once.dy
        );
        let (x, y) = point(&once, base, area);
        assert!(
            close(x, 0.0) && close(y, 0.0),
            "oversized card should sit at 0,0, got ({x}, {y})"
        );

        let twice = clamped(&once, base, area);
        assert_eq!(
            once, twice,
            "clamped must be idempotent for an oversized card"
        );

        let normal = placement(Anchor::BottomRight, 5000.0, 5000.0, 1.25, 0.5);
        let once = clamped(&normal, BASE, AREA);
        let twice = clamped(&once, BASE, AREA);
        assert_eq!(once, twice, "clamped must be idempotent for a normal card");
    }

    #[test]
    fn placement_round_trips_as_camel_case() {
        let anchors = [
            (Anchor::TopLeft, "\"topLeft\""),
            (Anchor::TopRight, "\"topRight\""),
            (Anchor::BottomLeft, "\"bottomLeft\""),
            (Anchor::BottomRight, "\"bottomRight\""),
            (Anchor::Center, "\"center\""),
        ];
        for (anchor, expected) in anchors {
            let json = serde_json::to_string(&anchor).expect("serialise anchor");
            assert_eq!(json, expected, "{anchor:?} should serialise as {expected}");
        }

        let placement = placement(Anchor::BottomRight, 12.5, 8.0, 1.25, 0.5);
        let json = serde_json::to_string(&placement).expect("serialise placement");
        assert!(
            json.contains("\"anchor\":\"bottomRight\""),
            "anchor should be a camelCase string: {json}"
        );
        assert!(json.contains("\"dx\":12.5"), "dx field missing: {json}");
        assert!(json.contains("\"dy\":8.0"), "dy field missing: {json}");
        assert!(
            json.contains("\"scale\":1.25"),
            "scale field missing: {json}"
        );
        assert!(
            json.contains("\"opacity\":0.5"),
            "opacity field missing: {json}"
        );

        let back: Placement = serde_json::from_str(&json).expect("parse placement");
        assert_eq!(back, placement, "round trip must preserve every field");
    }

    #[test]
    fn missing_fields_take_the_designed_defaults() {
        let partial: Placement =
            serde_json::from_str(r#"{"anchor":"center"}"#).expect("parse partial placement");
        assert_eq!(partial.anchor, Anchor::Center, "explicit anchor is kept");
        assert!(
            close(partial.dx, 24.0) && close(partial.dy, 24.0),
            "missing offsets should default to 24: ({}, {})",
            partial.dx,
            partial.dy
        );
        assert!(
            close(partial.scale, 1.0) && close(partial.opacity, 1.0),
            "missing scale/opacity should default to 1.0: {} / {}",
            partial.scale,
            partial.opacity
        );
    }

    #[test]
    fn summary_reads_like_the_editor_row() {
        assert_eq!(
            summary(&Placement::default()),
            "top-left · 24, 24 · 100% · 100%",
            "the default row should read exactly as designed"
        );
        let custom = placement(Anchor::BottomRight, 12.5, 8.0, 0.8, 0.5);
        assert_eq!(
            summary(&custom),
            "bottom-right · 12.5, 8 · 80% · 50%",
            "custom row should use the hyphenated anchor and rounded percentages"
        );
        assert_eq!(
            reset(),
            Placement::default(),
            "reset should restore the designed placement"
        );
    }

    #[test]
    fn degenerate_inputs_stay_finite() {
        let zero_scale = placement(Anchor::TopLeft, 24.0, 24.0, 0.0, 1.0);
        let (width, height) = card_size(&zero_scale, BASE);
        assert!(
            width > 0.0 && height > 0.0 && width.is_finite() && height.is_finite(),
            "zero scale must not collapse the card: ({width}, {height})"
        );

        let (x, y) = point(&Placement::default(), BASE, (f32::NAN, 0.0));
        assert!(
            x.is_finite() && y.is_finite(),
            "a NaN area must not leak into the position: ({x}, {y})"
        );
    }
}
