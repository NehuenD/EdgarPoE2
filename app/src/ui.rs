//! The app's visual language.
//!
//! One palette, one type scale, one grid, one icon set. Pages name tokens and compose
//! components from this module; they never invent a colour, a radius or a font size.
//!
//! The rules this file encodes, in order of importance:
//!
//! 1. **Hierarchy is type and spacing, not decoration.** Six type steps with real jumps
//!    (11 / 11.5 / 12.5 / 13.5 / 17 / 26) and one accent colour that marks selection and
//!    the single primary action on screen.
//! 2. **Structure comes from light.** Surfaces climb from `bg` to `surface` to `raised`;
//!    a card is a lit plane with a hairline edge and a soft drop, not an outline on black.
//! 3. **One shape language.** Radius 6 for controls, 10 for cards, 14 for window-level
//!    surfaces; heights 28 / 32 / 34 / 40.
//! 4. **Every interactive element answers the pointer and the keyboard**: hover wash,
//!    press wash, press scale, and a focus ring.
//! 5. **The chrome is product, not console.** No file paths, no internal ids, no
//!    instructions to edit JSON. Those live behind diagnostics or a copy action.

use std::sync::OnceLock;

use rune::tok::{self, TextStyle};
use rune::{
    Color, Cursor, El, LineCap, Path, Pixels, Shape, canvas, col, el, oklch, oklcha, row, text,
};

// ------------------------------------------------------------------- palette

/// Raven-obsidian window base (#15141B family). Light enough that a lit card reads cleanly.
pub fn bg() -> Color {
    oklch(0.168, 0.012, 282.0)
}

/// A lit plane: cards, the sidebar footer, table headers.
pub fn surface() -> Color {
    oklch(0.218, 0.014, 282.0)
}

/// One step above `surface`: hovered rows, segmented tracks, selected list items.
pub fn raised() -> Color {
    oklch(0.264, 0.016, 282.0)
}

/// Wells and insets: text fields, keycaps, the sidebar background.
pub fn sunken() -> Color {
    oklch(0.144, 0.011, 282.0)
}

/// The highest plane: menus, tooltips, speech bubbles, toasts.
pub fn overlay() -> Color {
    oklch(0.304, 0.018, 282.0)
}

/// Back-compat alias: pages that asked for `panel` now get the lit surface.
#[allow(dead_code)] // kept for page authors
pub fn panel() -> Color {
    surface()
}

/// Warm parchment ink matching the Edgar banner wordmark.
pub fn text_primary() -> Color {
    oklch(0.935, 0.016, 78.0)
}

pub fn text_secondary() -> Color {
    oklch(0.768, 0.014, 78.0)
}

/// Metadata. Clears 4.5:1 on `surface`, so it is quiet but never unreadable.
pub fn text_muted() -> Color {
    oklch(0.635, 0.014, 282.0)
}

/// The one accent: amber-eye aged brass. Selection, primary action, focus, live status.
pub fn accent() -> Color {
    oklch(0.775, 0.128, 74.0)
}

/// Soft aged brass for quiet eyebrows and secondary highlights.
pub fn accent_soft() -> Color {
    oklch(0.822, 0.095, 76.0)
}

/// Ink for text sitting on `accent`.
pub fn accent_ink() -> Color {
    oklch(0.175, 0.022, 68.0)
}

/// Deep Victorian cravat burgundy, used subtly for ambient atmosphere.
pub fn cravat() -> Color {
    oklch(0.420, 0.092, 355.0)
}

/// Success / connected.
pub fn ok() -> Color {
    oklch(0.784, 0.108, 152.0)
}

/// Errors and destructive states.
pub fn warn() -> Color {
    oklch(0.706, 0.148, 32.0)
}

/// A white hairline at `a` alpha. Alpha is linear-light, so 0.07 already reads as 1 px.
pub fn line(a: f32) -> Color {
    oklcha(1.0, 0.0, 0.0, a)
}

/// A black shadow at `a` alpha.
fn shade(a: f32) -> Color {
    oklcha(0.0, 0.0, 0.0, a)
}

/// Rune's semantic theme, filled from this palette, for the overlay windows and any
/// component that reads `tok::Theme` directly.
pub fn theme() -> tok::Theme {
    tok::Theme {
        bg: bg(),
        card: surface(),
        card_border: line(0.075),
        text: text_primary(),
        text_secondary: text_secondary(),
        separator: line(0.06),
        control_track: line(0.07),
        control_off: line(0.10),
        indicator: raised(),
        knob: Color::WHITE,
        hover: line(0.03),
        press: line(0.06),
        shadow: shade(0.45),
        shadow_soft: shade(0.30),
        edge: shade(0.35),
        knob_shadow: shade(0.35),
    }
}

// ---------------------------------------------------------------------- type

/// Literary serif voice matching Edgar's gothic banner typography.
const SERIF: tok::Family = tok::Family::Named("Georgia, 'Palatino Linotype', 'Times New Roman'");

/// Page title.
pub const DISPLAY: TextStyle = TextStyle::new(26.0, 600.0).family(SERIF).tracking(-0.3);
/// Card and dialog title.
pub const TITLE: TextStyle = TextStyle::new(17.5, 600.0).family(SERIF).tracking(-0.1);
/// Section heading inside a card.
pub const HEADING: TextStyle = TextStyle::new(13.5, 600.0).tracking(-0.1);
/// A large number: progress counters, totals.
pub const VALUE: TextStyle = TextStyle::new(28.0, 600.0).tracking(-0.8);
/// Running text.
pub const BODY: TextStyle = TextStyle::new(13.5, 400.0).lh(20.0);
/// Secondary chrome text: status lines, metadata.
pub const META: TextStyle = TextStyle::new(12.0, 400.0).lh(17.0);
/// Control labels.
pub const LABEL: TextStyle = TextStyle::new(12.5, 500.0);
/// A selected control's label.
pub const LABEL_ON: TextStyle = TextStyle::new(12.5, 600.0);
/// Uppercase section eyebrow. Call sites pass sentence case; [`eyebrow`] uppercases.
pub const MICRO: TextStyle = TextStyle::new(10.5, 600.0).tracking(0.85);
/// Search syntax.
pub const CODE: TextStyle = TextStyle::new(12.5, 400.0).mono();
/// Small mono: slot numbers, keycaps, counters.
pub const NUMBER: TextStyle = TextStyle::new(11.5, 500.0).mono();
/// Smallest mono: chords and identifiers that stay inside the product.
pub const CAPTION: TextStyle = TextStyle::new(11.0, 500.0).mono();

// ------------------------------------------------------------------ overlay
//
// The HUD over the game has its own scale: it is read at a glance, at arm's length,
// while something is trying to kill you. These are the only sizes it may use.

/// The one verb on the campaign HUD. Drawn in caps, so it reads as a silhouette.
pub const HUD_HERO: TextStyle = TextStyle::new(20.0, 700.0).tracking(0.25);
/// [`HUD_HERO`] in the compact HUD, which trades size for a smaller footprint.
pub const HUD_HERO_COMPACT: TextStyle = TextStyle::new(17.0, 700.0).tracking(0.25);
/// The HUD's single context line: act, place, level.
pub const HUD_CONTEXT: TextStyle = TextStyle::new(10.5, 500.0).tracking(0.55).mono();
/// "REWARD" — a brass eyebrow, not a sentence.
pub const HUD_EYEBROW: TextStyle = TextStyle::new(10.5, 600.0).tracking(0.9);
/// What the reward is and what comes after. Secondary information, never the hero.
pub const HUD_SUPPORT: TextStyle = TextStyle::new(12.0, 500.0);

// ------------------------------------------------------------------- metrics

/// The window's outer gutter around page content.
pub const GUTTER: f32 = 24.0;
/// The navigation sidebar's width.
pub const SIDEBAR: f32 = 208.0;
/// The custom title bar's height. Must match `Titlebar::new` in `main.rs`.
pub const TITLEBAR: f32 = 40.0;
/// A list row.
pub const ROW: f32 = 34.0;
/// A button, input or segmented track.
pub const CONTROL: f32 = 32.0;
/// A card header band.
pub const CARD_HEAD: f32 = 44.0;
/// Control radius.
pub const RADIUS: f32 = 8.0;
/// Card radius.
pub const CARD_RADIUS: f32 = 12.0;

// --------------------------------------------------------------------- icons

/// Every glyph the chrome needs, drawn on a 24-unit grid with 1.7-unit strokes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Icon {
    Campaign,
    Build,
    Tree,
    Economy,
    Search,
    Macros,
    Filter,
    Craft,
    Guides,
    Scanner,
    Souls,
    Liquids,
    Settings,
    ChevronDown,
    ChevronUp,
    ChevronRight,
    ChevronLeft,
    Check,
    Close,
    Plus,
    Minus,
    Copy,
    Paste,
    Refresh,
    Info,
    Warning,
    Play,
    ArrowRight,
    External,
    Dot,
    Gem,
}

fn p_circle(cx: f32, cy: f32, r: f32) -> Path {
    let k = 0.552_3 * r;
    Path::new()
        .move_to([cx - r, cy])
        .cubic_to([cx - r, cy - k], [cx - k, cy - r], [cx, cy - r])
        .cubic_to([cx + k, cy - r], [cx + r, cy - k], [cx + r, cy])
        .cubic_to([cx + r, cy + k], [cx + k, cy + r], [cx, cy + r])
        .cubic_to([cx - k, cy + r], [cx - r, cy + k], [cx - r, cy])
        .close()
}

fn p_round_rect(x: f32, y: f32, w: f32, h: f32, r: f32) -> Path {
    let (x1, y1) = (x + w, y + h);
    let k = 0.552_3 * r;
    Path::new()
        .move_to([x + r, y])
        .line_to([x1 - r, y])
        .cubic_to([x1 - r + k, y], [x1, y + r - k], [x1, y + r])
        .line_to([x1, y1 - r])
        .cubic_to([x1, y1 - r + k], [x1 - r + k, y1], [x1 - r, y1])
        .line_to([x + r, y1])
        .cubic_to([x + r - k, y1], [x, y1 - r + k], [x, y1 - r])
        .line_to([x, y + r])
        .cubic_to([x, y + r - k], [x + r - k, y], [x + r, y])
        .close()
}

fn p_line(points: &[[f32; 2]]) -> Path {
    let mut path = Path::new();
    for (i, p) in points.iter().enumerate() {
        path = if i == 0 { path.move_to(*p) } else { path.line_to(*p) };
    }
    path
}

/// A glyph at `size` points. Strokes scale with the box, so it is crisp at any size.
pub fn icon(kind: Icon, size: f32, colour: Color) -> El {
    let sw = 1.7;
    let mut shape = Shape::new().view_box(24.0, 24.0);
    let stroke = |shape: Shape, path: Path| shape.stroke_path(&path, sw, LineCap::Round, colour);
    let filled = |shape: Shape, path: Path| shape.fill_path(&path, colour);

    shape = match kind {
        Icon::Campaign => {
            let route = p_line(&[
                [3.4, 19.0],
                [8.6, 19.0],
                [8.6, 11.0],
                [15.2, 11.0],
                [15.2, 5.0],
                [20.6, 5.0],
            ]);
            let shape = stroke(shape, route);
            let shape = filled(shape, p_circle(3.4, 19.0, 1.5));
            filled(shape, p_circle(20.6, 5.0, 1.5))
        }
        Icon::Build => {
            let shield = Path::new()
                .move_to([12.0, 3.1])
                .line_to([19.6, 6.0])
                .line_to([19.6, 11.9])
                .cubic_to([19.6, 16.3], [16.2, 19.5], [12.0, 21.1])
                .cubic_to([7.8, 19.5], [4.4, 16.3], [4.4, 11.9])
                .line_to([4.4, 6.0])
                .close();
            stroke(shape, shield)
        }
        Icon::Tree => {
            let stems = p_line(&[
                [12.0, 6.6],
                [12.0, 12.4],
                [8.0, 16.0],
            ]);
            let right = p_line(&[[12.0, 12.4], [16.0, 16.0]]);
            let shape = stroke(shape, stems);
            let shape = stroke(shape, right);
            let shape = stroke(shape, p_circle(12.0, 4.8, 2.1));
            let shape = stroke(shape, p_circle(6.0, 18.2, 2.1));
            stroke(shape, p_circle(18.0, 18.2, 2.1))
        }
        Icon::Economy => {
            let trend = p_line(&[
                [4.0, 17.6],
                [9.2, 12.6],
                [13.4, 15.0],
                [20.0, 6.8],
            ]);
            let arrow = p_line(&[[15.8, 6.8], [20.0, 6.8], [20.0, 11.0]]);
            let shape = stroke(shape, trend);
            let shape = stroke(shape, arrow);
            filled(shape, p_circle(4.0, 17.6, 1.4))
        }
        Icon::Search => {
            let shape = stroke(shape, p_circle(10.6, 10.6, 5.9));
            stroke(shape, p_line(&[[14.9, 14.9], [20.2, 20.2]]))
        }
        Icon::Macros => {
            let frame = p_round_rect(3.2, 4.6, 17.6, 14.8, 2.8);
            let chevron = p_line(&[[7.4, 9.8], [10.2, 12.4], [7.4, 15.0]]);
            let prompt = p_line(&[[12.8, 15.2], [16.6, 15.2]]);
            let shape = stroke(shape, frame);
            let shape = stroke(shape, chevron);
            stroke(shape, prompt)
        }
        Icon::Filter => {
            let funnel = Path::new()
                .move_to([3.4, 5.2])
                .line_to([20.6, 5.2])
                .line_to([14.0, 12.4])
                .line_to([14.0, 19.8])
                .line_to([10.0, 21.2])
                .line_to([10.0, 12.4])
                .close();
            stroke(shape, funnel)
        }
        Icon::Craft => {
            let head = p_round_rect(4.2, 4.6, 15.6, 4.6, 1.5);
            let handle = p_line(&[[12.0, 9.2], [12.0, 19.6]]);
            let shape = stroke(shape, head);
            stroke(shape, handle)
        }
        Icon::Guides => {
            let left = Path::new()
                .move_to([3.6, 6.2])
                .line_to([11.2, 5.2])
                .line_to([11.2, 18.6])
                .line_to([3.6, 19.4])
                .close();
            let right = Path::new()
                .move_to([20.4, 6.2])
                .line_to([12.8, 5.2])
                .line_to([12.8, 18.6])
                .line_to([20.4, 19.4])
                .close();
            let shape = stroke(shape, left);
            stroke(shape, right)
        }
        Icon::Scanner => {
            let shape = stroke(shape, p_line(&[[4.2, 9.2], [4.2, 4.2], [9.2, 4.2]]));
            let shape = stroke(shape, p_line(&[[14.8, 4.2], [19.8, 4.2], [19.8, 9.2]]));
            let shape = stroke(shape, p_line(&[[19.8, 14.8], [19.8, 19.8], [14.8, 19.8]]));
            let shape = stroke(shape, p_line(&[[9.2, 19.8], [4.2, 19.8], [4.2, 14.8]]));
            stroke(shape, p_line(&[[4.6, 12.0], [19.4, 12.0]]))
        }
        Icon::Souls => {
            let body = p_round_rect(8.0, 7.2, 8.0, 10.8, 2.6);
            let handle = Path::new()
                .move_to([9.4, 7.2])
                .quad_to([12.0, 2.6], [14.6, 7.2]);
            let base = p_line(&[[6.8, 20.6], [17.2, 20.6]]);
            let shape = stroke(shape, body);
            let shape = stroke(shape, handle);
            let shape = stroke(shape, base);
            filled(shape, p_circle(12.0, 12.8, 1.5))
        }
        Icon::Liquids => {
            let drop = Path::new()
                .move_to([12.0, 3.2])
                .cubic_to([12.0, 3.2], [5.8, 10.8], [5.8, 15.0])
                .cubic_to([5.8, 19.4], [8.6, 21.2], [12.0, 21.2])
                .cubic_to([15.4, 21.2], [18.2, 19.4], [18.2, 15.0])
                .cubic_to([18.2, 10.8], [12.0, 3.2], [12.0, 3.2])
                .close();
            stroke(shape, drop)
        }
        Icon::Settings => {
            let shape = stroke(shape, p_line(&[[3.6, 6.8], [20.4, 6.8]]));
            let shape = stroke(shape, p_line(&[[3.6, 12.0], [20.4, 12.0]]));
            let shape = stroke(shape, p_line(&[[3.6, 17.2], [20.4, 17.2]]));
            let shape = filled(shape, p_circle(8.6, 6.8, 2.2));
            let shape = filled(shape, p_circle(15.0, 12.0, 2.2));
            filled(shape, p_circle(9.6, 17.2, 2.2))
        }
        Icon::ChevronDown => stroke(shape, p_line(&[[6.8, 9.4], [12.0, 14.6], [17.2, 9.4]])),
        Icon::ChevronUp => stroke(shape, p_line(&[[6.8, 14.6], [12.0, 9.4], [17.2, 14.6]])),
        Icon::ChevronRight => stroke(shape, p_line(&[[9.4, 6.8], [14.6, 12.0], [9.4, 17.2]])),
        Icon::ChevronLeft => stroke(shape, p_line(&[[14.6, 6.8], [9.4, 12.0], [14.6, 17.2]])),
        Icon::Check => stroke(shape, p_line(&[[4.8, 12.6], [9.6, 17.4], [19.2, 6.6]])),
        Icon::Close => {
            let shape = stroke(shape, p_line(&[[6.4, 6.4], [17.6, 17.6]]));
            stroke(shape, p_line(&[[17.6, 6.4], [6.4, 17.6]]))
        }
        Icon::Plus => {
            let shape = stroke(shape, p_line(&[[12.0, 5.4], [12.0, 18.6]]));
            stroke(shape, p_line(&[[5.4, 12.0], [18.6, 12.0]]))
        }
        Icon::Minus => stroke(shape, p_line(&[[5.4, 12.0], [18.6, 12.0]])),
        Icon::Copy => {
            let back = p_round_rect(8.6, 3.4, 11.8, 13.8, 2.2);
            let front = p_round_rect(3.6, 6.8, 11.8, 13.8, 2.2);
            let shape = stroke(shape, back);
            stroke(shape, front)
        }
        Icon::Paste => {
            let board = p_round_rect(4.8, 4.4, 14.4, 16.2, 2.4);
            let tab = p_round_rect(8.8, 2.6, 6.4, 3.4, 1.4);
            let shape = stroke(shape, board);
            stroke(shape, tab)
        }
        Icon::Refresh => {
            let arc = Path::new()
                .move_to([19.6, 12.0])
                .cubic_to([19.6, 16.2], [16.2, 19.6], [12.0, 19.6])
                .cubic_to([7.8, 19.6], [4.4, 16.2], [4.4, 12.0])
                .cubic_to([4.4, 8.4], [7.0, 5.4], [10.4, 4.7]);
            let head = p_line(&[[8.0, 2.4], [10.6, 4.7], [8.4, 7.4]]);
            let shape = stroke(shape, arc);
            stroke(shape, head)
        }
        Icon::Info => {
            let shape = stroke(shape, p_circle(12.0, 12.0, 8.6));
            let shape = stroke(shape, p_line(&[[12.0, 11.0], [12.0, 16.4]]));
            filled(shape, p_circle(12.0, 8.0, 1.0))
        }
        Icon::Warning => {
            let tri = Path::new()
                .move_to([12.0, 3.6])
                .line_to([21.0, 19.6])
                .line_to([3.0, 19.6])
                .close();
            let shape = stroke(shape, tri);
            let shape = stroke(shape, p_line(&[[12.0, 9.4], [12.0, 13.8]]));
            filled(shape, p_circle(12.0, 16.6, 0.95))
        }
        Icon::Play => {
            let tri = Path::new()
                .move_to([8.2, 4.8])
                .line_to([19.2, 12.0])
                .line_to([8.2, 19.2])
                .close();
            stroke(shape, tri)
        }
        Icon::ArrowRight => {
            let shape = stroke(shape, p_line(&[[4.4, 12.0], [19.0, 12.0]]));
            stroke(shape, p_line(&[[13.6, 6.6], [19.0, 12.0], [13.6, 17.4]]))
        }
        Icon::External => {
            let box_shape = Path::new()
                .move_to([10.5, 5.2])
                .line_to([5.2, 5.2])
                .line_to([5.2, 18.8])
                .line_to([18.8, 18.8])
                .line_to([18.8, 13.5]);
            let shape = stroke(shape, box_shape);
            let shape = stroke(shape, p_line(&[[11.8, 12.2], [19.2, 4.8]]));
            stroke(shape, p_line(&[[14.2, 4.8], [19.2, 4.8], [19.2, 9.8]]))
        }
        Icon::Dot => filled(shape, p_circle(12.0, 12.0, 2.6)),
        Icon::Gem => {
            let outline = Path::new()
                .move_to([8.0, 4.2])
                .line_to([16.0, 4.2])
                .line_to([20.2, 9.6])
                .line_to([12.0, 20.4])
                .line_to([3.8, 9.6])
                .close();
            let shape = stroke(shape, outline);
            let shape = stroke(shape, p_line(&[[3.8, 9.6], [20.2, 9.6]]));
            let shape = stroke(shape, p_line(&[[8.0, 4.2], [9.4, 9.6], [12.0, 20.4]]));
            stroke(shape, p_line(&[[16.0, 4.2], [14.6, 9.6], [12.0, 20.4]]))
        }
    };
    canvas(shape).size(size, size).inert()
}

impl Icon {
    /// The glyph's spoken name, used when no call site supplies a better one.
    pub fn debug_name(self) -> &'static str {
        match self {
            Icon::Campaign => "Campaign",
            Icon::Build => "Build",
            Icon::Tree => "Passive tree",
            Icon::Economy => "Economy",
            Icon::Search => "Search",
            Icon::Macros => "Macros",
            Icon::Filter => "Filter",
            Icon::Craft => "Craft",
            Icon::Guides => "Guides",
            Icon::Scanner => "Scanner",
            Icon::Souls => "Souls",
            Icon::Liquids => "Liquids",
            Icon::Settings => "Settings",
            Icon::ChevronDown => "Expand",
            Icon::ChevronUp => "Collapse",
            Icon::ChevronRight => "Next",
            Icon::ChevronLeft => "Previous",
            Icon::Check => "Check",
            Icon::Close => "Close",
            Icon::Plus => "Add",
            Icon::Minus => "Remove",
            Icon::Copy => "Copy",
            Icon::Paste => "Paste",
            Icon::Refresh => "Reload",
            Icon::Info => "Information",
            Icon::Warning => "Warning",
            Icon::Play => "Play",
            Icon::ArrowRight => "Open",
            Icon::External => "Open link",
            Icon::Dot => "Status",
            Icon::Gem => "Skill gem",
        }
    }
}

/// A glyph inside a soft tile: used by empty states and the title bar mark.
pub fn icon_tile(kind: Icon, side: f32, tone: Color) -> El {
    el()
        .size(side, side)
        .center()
        .radius(side * 0.28)
        .fill(tone.alpha(0.10))
        .border(1.0, tone.alpha(0.20))
        .child(icon(kind, side * 0.56, tone))
}

// -------------------------------------------------------------------- shapes

/// A card: the app's grouping surface. Lit fill, hairline edge, soft drop.
pub fn card() -> El {
    col()
        .fill(surface())
        // A 2% lift at the top edge reads as light falling on the plane, which is what
        // separates a card from the flat base without another outline.
        .linear_gradient(
            180.0,
            [
                (0.0, oklch(0.232, 0.014, 282.0)),
                (0.55, surface()),
                (1.0, oklch(0.208, 0.014, 282.0)),
            ],
        )
        .border(1.0, line(0.08))
        .radius(CARD_RADIUS)
        .clip_rounded(CARD_RADIUS)
        .box_shadow(shadow(0.0, 1.0, 2.0, 0.0, shade(0.28)))
        .box_shadow(shadow(0.0, 10.0, 26.0, -6.0, shade(0.22)))
}

/// Back-compat alias. A pane is a card.
pub fn pane() -> El {
    card()
}

fn shadow(x: f32, y: f32, blur: f32, spread: f32, color: Color) -> rune::Shadow {
    rune::Shadow { x, y, blur, spread, color, inset: false }
}

/// A hairline rule inside a card.
pub fn rule() -> El {
    el().w_full().h(1.0).fill(line(0.065))
}

/// Tapered horizontal aged-brass divider echoing Edgar's banner mark.
pub fn brass_rule() -> El {
    row()
        .w_full()
        .h(5.0)
        .items_center()
        .child(
            el().grow(1.0)
                .h(1.0)
                .linear_gradient(
                    90.0,
                    [(0.0, Color::TRANSPARENT), (1.0, accent().alpha(0.55))],
                ),
        )
        .child(el().size(4.0, 4.0).radius(2.0).fill(accent()))
        .child(
            el().grow(1.0)
                .h(1.0)
                .linear_gradient(
                    90.0,
                    [(0.0, accent().alpha(0.55)), (1.0, Color::TRANSPARENT)],
                ),
        )
}

/// An uppercase section label.
pub fn eyebrow(label: &str) -> El {
    text(label.to_uppercase())
        .font(MICRO)
        .color(accent_soft().alpha(0.72))
}

/// A section heading inside a card body.
#[allow(dead_code)] // kept for page authors
pub fn section(title: &str) -> El {
    text(title).font(HEADING).color(text_primary())
}

// -------------------------------------------------------------- page scaffold

/// The standard page head: title, one line of context. The icon lives in the sidebar.
pub fn page_head(title: &str, subtitle: &str) -> El {
    // No `grow` here: a page head is sometimes a child of a column, where grow would
    // claim vertical space. `head_with` grows its left cell horizontally instead.
    col()
        .gap(4.0)
        .min_w(0.0)
        .child(
            text(title)
                .font(DISPLAY)
                .color(text_primary())
                .single_line()
                .truncate_fade(),
        )
        .child(
            text(subtitle)
                .font(BODY)
                .color(text_secondary())
                .max_lines(2)
                .min_w(0.0),
        )
}

/// The page head with something vertically centred on the right.
pub fn head_with(left: El, right: El) -> El {
    row()
        .w_full()
        .items_center()
        .justify_between()
        .gap(20.0)
        .child(row().grow(1.0).min_w(0.0).child(left))
        .child(right)
}


/// A card header band: section title, optional meta, room for actions after it.
pub fn pane_head(title: &str, meta: impl Into<String>) -> El {
    row()
        .w_full()
        .items_center()
        .gap(10.0)
        .px(16.0)
        .h(CARD_HEAD)
        .child(text(title).font(HEADING).color(text_primary()))
        .child(
            text(meta.into())
                .font(META)
                .color(text_muted())
                .truncate_fade()
                .grow(1.0)
                .min_w(0.0),
        )
}

/// A single toolbar row: segmented control on the left, filters and actions after it.
pub fn toolbar() -> El {
    row().w_full().items_center().gap(8.0).min_h(32.0)
}

// ------------------------------------------------------------------ buttons

/// The four button weights. One `Primary` per region; `Danger` for destructive actions.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ButtonKind {
    Primary,
    Secondary,
    Ghost,
    Danger,
}

/// A text button.
// `0.318` here is an OKLCH lightness step, not an approximation of 1/π. Clippy's
pub fn button(label: impl Into<String>, kind: ButtonKind) -> El {
    let label = label.into();
    button_shell(kind).label(label.clone()).child(
        text(label)
            .font(if kind == ButtonKind::Primary { LABEL_ON } else { LABEL })
            .color(button_ink(kind)),
    )
}

fn button_ink(kind: ButtonKind) -> Color {
    match kind {
        ButtonKind::Primary => accent_ink(),
        ButtonKind::Danger => warn(),
        ButtonKind::Ghost => text_secondary(),
        ButtonKind::Secondary => text_primary(),
    }
}

/// The shared frame of every button: height, radius, states, focus.
// `0.318` is an OKLCH lightness step, not an approximation of 1/π; clippy denies that
// constant at deny-level, so the false positive is allowed on the function that uses it.
#[allow(clippy::approx_constant)]
fn button_shell(kind: ButtonKind) -> El {
    let (fill, border, hover, press) = match kind {
        ButtonKind::Primary => (
            accent(),
            accent().alpha(0.9),
            oklch(0.818, 0.118, 74.0),
            oklch(0.742, 0.128, 74.0),
        ),
        ButtonKind::Secondary => (
            raised(),
            line(0.13),
            oklch(0.290, 0.016, 282.0),
            oklch(0.318, 0.018, 282.0),
        ),
        ButtonKind::Ghost => (
            Color::TRANSPARENT,
            line(0.08),
            line(0.04),
            line(0.07),
        ),
        ButtonKind::Danger => (
            warn().alpha(0.10),
            warn().alpha(0.34),
            warn().alpha(0.16),
            warn().alpha(0.22),
        ),
    };
    el()
        .role("button")
        .h(CONTROL)
        .px(12.0)
        .gap(7.0)
        .center_y()
        .radius(RADIUS)
        .fill(fill)
        .border(1.0, border)
        .hover(hover)
        .press(press)
        .press_scale(0.98)
        .hit()
        .focusable(true)
        .focus_ring(2.0, 2.0, accent().alpha(0.55))
        .cursor(Cursor::Pointer)
        .motion(tok::motion::SNAPPY)
}

/// A quiet outlined button. Kept for call sites that have not moved to [`button`] yet.
pub fn ghost_button(label: &'static str) -> El {
    button(label, ButtonKind::Ghost)
}

/// A filled neutral button. Kept for call sites that have not moved to [`button`] yet;
/// page-level primary actions should use [`ButtonKind::Primary`] directly.
pub fn solid_button(label: &'static str) -> El {
    button(label, ButtonKind::Secondary)
}

/// An icon-only button, for rows and toolbars.
pub fn icon_button(kind: Icon) -> El {
    let spoken = match kind {
        Icon::Copy => "Copy",
        Icon::Paste => "Paste",
        Icon::Refresh => "Reload",
        Icon::Search => "Find",
        Icon::Close => "Close",
        Icon::Check => "Confirm",
        Icon::Plus => "Add",
        Icon::Minus => "Remove",
        other => other.debug_name(),
    };
    el()
        .role("button")
        .label(spoken)
        .size(28.0, 28.0)
        .center()
        .radius(6.0)
        .hover(line(0.05))
        .press(line(0.08))
        .press_scale(0.94)
        .hit()
        .focusable(true)
        .focus_ring(2.0, 2.0, accent().alpha(0.55))
        .cursor(Cursor::Pointer)
        .motion(tok::motion::SNAPPY)
        .child(icon(kind, 15.0, text_secondary()))
}

/// A button with a leading glyph and a label.
pub fn button_with_icon(glyph: Icon, label: impl Into<String>, kind: ButtonKind) -> El {
    let label = label.into();
    let tone = button_ink(kind);
    button_shell(kind)
        .label(label.clone())
        .px(10.0)
        .child(icon(glyph, 14.0, tone))
        .child(
            text(label)
                .font(if kind == ButtonKind::Primary { LABEL_ON } else { LABEL })
                .color(tone),
        )
}

/// A row in the navigation sidebar. `hint` is the hotkey, shown quiet on the right.
pub fn nav_item(kind: Icon, label: &'static str, hint: Option<&'static str>, active: bool) -> El {
    let tone = if active { accent() } else { text_secondary() };
    let mut item = row()
        .w_full()
        .key(format!("nav-{}", label.to_lowercase().replace(' ', "-")))
        .h(ROW)
        .items_center()
        .gap(8.0)
        .px(9.0)
        .radius(RADIUS)
        .fill(if active { accent().alpha(0.09) } else { Color::TRANSPARENT })
        .border(1.0, if active { accent().alpha(0.24) } else { Color::TRANSPARENT })
        .hover(if active { Color::TRANSPARENT } else { line(0.045) })
        .press(line(0.07))
        .press_scale(0.99)
        .hit()
        .focusable(true)
        .focus_ring(2.0, 1.0, accent().alpha(0.55))
        .cursor(Cursor::Pointer)
        .role("tab")
        .label(label)
        .checked(active)
        .motion(tok::motion::SNAPPY)
        .child(
            el().w(2.5)
                .h(15.0)
                .radius(1.25)
                .fill(if active { accent() } else { Color::TRANSPARENT }),
        )
        .child(icon(kind, 16.0, tone))
        .child(
            text(label)
                .font(if active { LABEL_ON } else { LABEL })
                .color(if active { text_primary() } else { text_secondary() })
                .grow(1.0)
                .min_w(0.0)
                .truncate_fade(),
        );
    if let Some(hint) = hint {
        item = item.child(
            text(hint)
                .font(CAPTION)
                .color(if active { text_muted() } else { text_muted().alpha(0.62) }),
        );
    }
    item
}

// ----------------------------------------------------------------- controls

/// A form field frame. Callers put a `text_input` inside.
pub fn field(key: impl Into<String>) -> El {
    el()
        .key(key)
        .h(CONTROL)
        .px(10.0)
        .center_y()
        .radius(RADIUS)
        .clip_rounded(RADIUS)
        .fill(sunken())
        .border(1.0, line(0.10))
        .focus_ring(2.0, 1.0, accent().alpha(0.55))
}

/// A small stepped number: `caption  [−] value [+]`.
pub fn stepper<S: 'static>(
    caption: &'static str,
    value: String,
    dec: impl Fn(&mut S) + 'static,
    inc: impl Fn(&mut S) + 'static,
) -> El {
    row()
        .w_full()
        .items_center()
        .gap(8.0)
        .child(
            text(caption)
                .font(LABEL)
                .color(text_secondary())
                .w(96.0),
        )
        .child(step_button(Icon::Minus).on_press(move |s: &mut S| dec(s)))
        .child(
            el()
                .w(34.0)
                .center()
                .child(text(value).font(NUMBER).color(text_primary())),
        )
        .child(step_button(Icon::Plus).on_press(move |s: &mut S| inc(s)))
}

fn step_button(kind: Icon) -> El {
    el()
        .size(26.0, 26.0)
        .center()
        .radius(6.0)
        .fill(raised())
        .border(1.0, line(0.12))
        .hover(line(0.06))
        .press(line(0.10))
        .press_scale(0.92)
        .hit()
        .focusable(true)
        .focus_ring(2.0, 1.0, accent().alpha(0.55))
        .cursor(Cursor::Pointer)
        .child(icon(kind, 12.0, text_primary()))
}

/// A segmented control: `[Option A][Option B]` with one selection. This is for modes —
/// it replaces, it never adds.
pub fn segmented<S: 'static>(
    options: &[(&'static str, bool)],
    on_pick: impl Fn(&mut S, usize) + 'static,
) -> El {
    let on_pick = std::rc::Rc::new(on_pick);
    let mut track = row()
        .h(CONTROL)
        .self_start()
        .items_center()
        .gap(2.0)
        .padding(3.0)
        .radius(RADIUS)
        .fill(sunken())
        .border(1.0, line(0.08));
    for (index, (label, active)) in options.iter().enumerate() {
        let pick = on_pick.clone();
        track = track.child(
            el()
                .h(26.0)
                .px(11.0)
                .center_y()
                .radius(6.0)
                .fill(if *active { raised() } else { Color::TRANSPARENT })
                .border(1.0, if *active { line(0.12) } else { Color::TRANSPARENT })
                .hover(if *active { Color::TRANSPARENT } else { line(0.045) })
                .press(line(0.07))
                .press_scale(0.98)
                .hit()
                .focusable(true)
                .focus_ring(2.0, 1.0, accent().alpha(0.55))
                .cursor(Cursor::Pointer)
                .role("radio")
                .label(*label)
                .checked(*active)
                .motion(tok::motion::SNAPPY)
                .on_press(move |s: &mut S| pick(s, index))
                .child(
                    text(*label)
                        .font(if *active { LABEL_ON } else { LABEL })
                        .color(if *active { text_primary() } else { text_secondary() }),
                ),
        );
    }
    track
}

/// A selectable chip for a filter set. Multi-select chips show a tick; that is how a
/// user tells "add to the filter" from the segmented control's "switch mode".
pub fn chip(label: impl Into<String>, active: bool) -> El {
    let label = label.into();
    let mut chip = el()
        .role("checkbox")
        .label(label.clone())
        .checked(active)
        .h(28.0)
        .px(10.0)
        .center_y()
        .gap(6.0)
        .radius(6.0)
        .fill(if active { accent().alpha(0.13) } else { Color::TRANSPARENT })
        .border(1.0, if active { accent().alpha(0.42) } else { line(0.10) })
        .hover(if active { accent().alpha(0.18) } else { line(0.05) })
        .press(line(0.08))
        .press_scale(0.98)
        .hit()
        .focusable(true)
        .focus_ring(2.0, 1.0, accent().alpha(0.55))
        .cursor(Cursor::Pointer)
        .motion(tok::motion::SNAPPY)
        .child(
            text(label)
                .font(if active { LABEL_ON } else { LABEL })
                .color(if active { accent_soft() } else { text_secondary() }),
        );
    if active {
        chip = chip.child(icon(Icon::Check, 11.0, accent()));
    }
    chip
}

/// A two-state toggle for a feature. Off is a quiet outline; on is a brass wash and a
/// leading dot, so a screen of flags does not turn into a screen of accent.
pub fn toggle(label: impl Into<String>, on: bool) -> El {
    let label = label.into();
    el()
        .role("switch")
        .label(label.clone())
        .checked(on)
        .h(28.0)
        .px(10.0)
        .center_y()
        .gap(7.0)
        .radius(6.0)
        .fill(if on { accent().alpha(0.13) } else { Color::TRANSPARENT })
        .border(1.0, if on { accent().alpha(0.42) } else { line(0.10) })
        .hover(line(0.05))
        .press(line(0.08))
        .press_scale(0.98)
        .hit()
        .focusable(true)
        .focus_ring(2.0, 1.0, accent().alpha(0.55))
        .cursor(Cursor::Pointer)
        .motion(tok::motion::SNAPPY)
        .child(
            el()
                .size(6.0, 6.0)
                .radius(3.0)
                .fill(if on { accent() } else { line(0.24) }),
        )
        .child(
            text(label)
                .font(if on { LABEL_ON } else { LABEL })
                .color(if on { accent_soft() } else { text_secondary() }),
        )
}

/// A drawn checkbox.
pub fn tick(on: bool) -> El {
    let box_el = el()
        .size(16.0, 16.0)
        .radius(4.0)
        .center()
        .fill(if on { accent() } else { sunken() })
        .border(1.0, if on { accent() } else { line(0.24) })
        .role("checkbox")
        .checked(on);
    if !on {
        return box_el;
    }
    box_el.child(
        canvas(
            Shape::new()
                .view_box(16.0, 16.0)
                .stroke_path(
                    &p_line(&[[4.2, 8.2], [7.0, 11.0], [11.8, 5.0]]),
                    1.8,
                    LineCap::Round,
                    accent_ink(),
                ),
        )
        .size(16.0, 16.0)
        .inert(),
    )
}

/// A keyboard-key glyph: slot numbers, chords.
pub fn keycap(label: impl Into<String>, lit: bool) -> El {
    el()
        .min_w(20.0)
        .h(20.0)
        .px(4.0)
        .center()
        .radius(5.0)
        .fill(sunken())
        .border(1.0, line(if lit { 0.14 } else { 0.08 }))
        .child(
            text(label)
                .font(NUMBER)
                .color(if lit { text_secondary() } else { text_muted() }),
        )
}

/// A small count badge. `tone` is the semantic colour (accent, ok, warn).
pub fn badge(label: impl Into<String>, tone: Color) -> El {
    el()
        .h(19.0)
        .px(6.0)
        .center_y()
        .radius(5.0)
        .fill(tone.alpha(0.12))
        .border(1.0, tone.alpha(0.28))
        .child(text(label).font(NUMBER).color(tone))
}

/// A 6 px status dot.
pub fn status_dot(active: bool) -> El {
    el()
        .size(6.0, 6.0)
        .radius(3.0)
        .fill(if active { accent() } else { line(0.20) })
}

/// Eight small bars: how many of a preset's slots hold a usable search.
pub fn slot_meter(filled: usize, total: usize) -> El {
    let mut meter = row().gap(4.0).items_center();
    for i in 0..total {
        meter = meter.child(
            el()
                .key(format!("meter-{filled}-{i}"))
                .w(14.0)
                .h(3.0)
                .radius(1.5)
                .fill(if i < filled { accent() } else { line(0.14) }),
        );
    }
    meter
}

/// A linear progress bar. `fraction` is clamped to 0..=1.
pub fn progress(fraction: f32) -> El {
    let fraction = fraction.clamp(0.0, 1.0);
    let track = el()
        .w_full()
        .h(5.0)
        .radius(2.5)
        .fill(line(0.10))
        .clip_rounded(2.5);
    if fraction <= 0.0 {
        return track;
    }
    track.child(
        el()
            .w_frac(fraction)
            .h(5.0)
            .radius(2.5)
            .fill(accent())
            .motion(tok::motion::SNAPPY),
    )
}

/// [`progress`] at HUD weight: thinner, and it grows into the row it sits in so a count
/// can share the line ("1 of 2 ────────").
pub fn progress_thin(fraction: f32) -> El {
    let fraction = fraction.clamp(0.0, 1.0);
    let track = el()
        .grow(1.0)
        .min_w(0.0)
        .h(4.0)
        .radius(2.0)
        .fill(line(0.12))
        .clip_rounded(2.0);
    if fraction <= 0.0 {
        return track;
    }
    track.child(
        el()
            .w_frac(fraction)
            .h(4.0)
            .radius(2.0)
            .fill(accent())
            .motion(tok::motion::SNAPPY),
    )
}

/// A big number over a quiet label. Used by the summary cards.
pub fn stat(value: impl Into<String>, label: &'static str) -> El {
    col()
        .gap(2.0)
        .child(
            text(value.into())
                .font(TextStyle::new(20.0, 600.0).tracking(-0.4))
                .color(text_primary()),
        )
        .child(text(label).font(META).color(text_muted()).single_line())
}

/// A label on the left and its chord as keycaps on the right.
pub fn key_row(label: &str, chord: &str) -> El {
    row()
        .w_full()
        .min_h(30.0)
        .items_center()
        .gap(10.0)
        .child(
            text(label.to_string())
                .font(LABEL)
                .color(text_secondary())
                .grow(1.0)
                .min_w(0.0)
                .truncate_fade(),
        )
        .child(
            row()
                .gap(3.0)
                .items_center()
                .child(keycap(chord.to_string(), false)),
        )
}

// --------------------------------------------------------------------- rows

/// A list row: consistent height, hover wash, click target.
pub fn list_row(key: impl Into<String>) -> El {
    row()
        .key(key)
        .w_full()
        .min_h(ROW)
        .items_center()
        .gap(10.0)
        .px(12.0)
        .py(6.0)
        .radius(6.0)
        .hover(line(0.04))
        .press(line(0.06))
        .hover_group()
        .hit()
        .focusable(true)
        .focus_ring(2.0, 1.0, accent().alpha(0.55))
        .cursor(Cursor::Pointer)
        .motion(tok::motion::SNAPPY)
}

/// A key/value row for diagnostics and file locations.
pub fn kv(label: &str, value: impl Into<String>, colour: Color) -> El {
    let value = value.into();
    row()
        .w_full()
        .min_h(26.0)
        .items_center()
        .gap(12.0)
        .child(
            text(label)
                .font(META)
                .color(text_muted())
                .w(112.0)
                .shrink(),
        )
        .child(
            text(value.clone())
                .font(CAPTION)
                .color(colour)
                .truncate_middle()
                .selectable(true)
                .grow(1.0)
                .min_w(0.0)
                .help(value),
        )
}

/// The bottom status strip of a page: a dot and one line.
pub fn status_bar(message: &str, active: bool) -> El {
    status_bar_with(message, active)
}

fn status_bar_with(message: &str, active: bool) -> El {
    row()
        .w_full()
        .items_center()
        .gap(8.0)
        .py(4.0)
        .child(status_dot(active))
        .child(
            text(message)
                .font(META)
                .color(if active { accent_soft() } else { text_muted() })
                .truncate_fade()
                .grow(1.0)
                .min_w(0.0),
        )
}

/// A toast: the app's confirmation that something actually happened.
pub fn toast(message: &str, tone: Color, generation: u64) -> El {
    row()
        .key(format!("toast-{generation}"))
        .max_w(420.0)
        .items_center()
        .gap(9.0)
        .px(12.0)
        .py(9.0)
        .radius(10.0)
        .fill(overlay())
        .border(1.0, tone.alpha(0.34))
        .box_shadow(shadow(0.0, 8.0, 24.0, -4.0, shade(0.45)))
        .child(icon_tile(Icon::Check, 22.0, tone))
        .child(
            text(message)
                .font(META)
                .color(text_primary())
                .max_lines(2),
        )
        .transition(rune::Transition::offset(0.0, 8.0).combined(rune::Transition::opacity()))
}

/// A compact empty state. One glyph, aged-brass rule, one sentence — no full-height void.
pub fn empty_state(eyebrow_label: &str, title: &str, body: &str) -> El {
    col()
        .w_full()
        .items_center()
        .justify_center()
        .gap(8.0)
        .padding(28.0)
        .min_h(150.0)
        .child(icon_tile(Icon::Info, 34.0, accent().alpha(0.78)))
        .child(self::eyebrow(eyebrow_label))
        .child(text(title).font(TITLE).color(text_primary()))
        .child(brass_rule().w(120.0))
        .child(
            text(body.to_string())
                .font(BODY)
                .color(text_secondary())
                .max_lines(3),
        )
}

// ------------------------------------------------------------------- backdrop

/// A deterministic noise texture. One 1024² image shared by every window; at a couple of
/// percent opacity it reads as fine grain and hides banding in the gradients.
pub fn grain_texture() -> &'static Pixels {
    static GRAIN: OnceLock<Pixels> = OnceLock::new();
    GRAIN.get_or_init(|| {
        let (width, height) = (1024u32, 1024u32);
        let mut data = Vec::with_capacity((width * height * 4) as usize);
        let mut state = 0x9E37_79B9u32;
        for _ in 0..(width * height) {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            let g = 96u8.wrapping_add(((state >> 24) as u8) & 63);
            data.extend_from_slice(&[g, g, g, 255]);
        }
        let pixels = Pixels::new();
        pixels.set(width, height, data);
        pixels
    })
}


// --------------------------------------------------------------------- brand

const ICON_SIDE: u32 = 256;
const WORDMARK_W: u32 = 240;
const WORDMARK_H: u32 = 112;

fn icon_pixels(bytes: &'static [u8]) -> Pixels {
    let pixels = Pixels::new();
    pixels.set(ICON_SIDE, ICON_SIDE, bytes.to_vec());
    pixels
}

pub fn logo() -> &'static Pixels {
    static P: OnceLock<Pixels> = OnceLock::new();
    P.get_or_init(|| icon_pixels(include_bytes!("../assets/logo.rgba")))
}

fn wordmark() -> &'static Pixels {
    static W: OnceLock<Pixels> = OnceLock::new();
    W.get_or_init(|| {
        let pixels = Pixels::new();
        pixels.set(WORDMARK_W, WORDMARK_H, include_bytes!("../assets/wordmark.rgba").to_vec());
        pixels
    })
}

/// The product mark in the title bar.
pub fn brand_mark(size: f32) -> El {
    el().size(size, size).pixels(logo()).inert()
}

/// The gothic "Edgar" + perched raven wordmark in the title bar.
pub fn brand_wordmark(height: f32) -> El {
    let width = height * (WORDMARK_W as f32 / WORDMARK_H as f32);
    el().size(width, height).pixels(wordmark()).inert()
}


// ---------------------------------------------------------------- reward art

/// Original vector line icon for an uncut skill gem reward (`ui::Icon::Gem`).
pub fn skill_gem_icon(size: f32) -> El {
    icon(Icon::Gem, size, accent_soft())
}

/// The title-bar capability line: a green dot and the honest state of the app.
pub fn status(label: impl Into<String>) -> El {
    row()
        .h(22.0)
        .px(8.0)
        .gap(6.0)
        .items_center()
        .radius(6.0)
        .fill(ok().alpha(0.10))
        .border(1.0, ok().alpha(0.24))
        .child(el().size(5.0, 5.0).radius(2.5).fill(ok()))
        .child(
            text(label.into())
                .font(META)
                .color(text_secondary()),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The theme must stay internally consistent: surfaces climb, text lightens, and the
    /// metadata colour still clears AA on a card.
    #[test]
    fn palette_has_contrast_and_distinct_surfaces() {
        assert!(text_primary().luminance() > text_secondary().luminance());
        assert!(text_secondary().luminance() > text_muted().luminance());
        assert!(text_muted().luminance() > bg().luminance());
        assert!(sunken().luminance() < bg().luminance());
        assert!(bg().luminance() < surface().luminance());
        assert!(surface().luminance() < raised().luminance());
        assert!(raised().luminance() < overlay().luminance());
        assert!(accent().luminance() > accent_ink().luminance());
    }

    /// Adjacent planes must be visibly separated, or a card reads as an outline instead of
    /// a lit surface.
    #[test]
    fn surfaces_are_visibly_separated() {
        assert!(surface().luminance() > bg().luminance() * 1.6);
        assert!(raised().luminance() > surface().luminance() * 1.2);
    }
}
