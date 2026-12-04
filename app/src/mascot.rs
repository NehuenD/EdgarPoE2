//! Level 1 interactive animated Edgar mascot inside the control window.

use std::sync::OnceLock;
use std::time::{Duration, Instant};

use rune::{Beat, Color, Cursor, Drag, El, Phase, Pixels, Sequence, Tx, col, el, text};

use crate::app::{Page, State};
use crate::state_store::MascotState;
use crate::ui;

const MASCOT_SIDE: u32 = 256;
const DISPLAY_SIZE: f32 = 108.0;
const DEFAULT_RIGHT: f32 = 18.0;
const DEFAULT_BOTTOM: f32 = 18.0;
/// How much of the window edge the sprite keeps clear when it is dragged to the limit.
const EDGE_MARGIN: f32 = 6.0;
/// The control window's default size, used to keep the sprite inside before the window has
/// reported its own: the first layout corrects it.
const ASSUMED_WINDOW: (f32, f32) = (1120.0, 780.0);
const BLINK_DURATION: Duration = Duration::from_millis(140);
const QUIP_DURATION: Duration = Duration::from_secs(4);

const GENERAL_QUIPS: &[&str] = &[
    "Still sane, Exile?",
    "Drag me wherever I'm least in your way.",
    "Hold Alt whenever you want the overlays gone.",
    "F8 scrolls stash tabs, one notch at a time.",
    "Nevermore... unless an Exalt drops.",
];

/// The furthest the sprite can sit from a window edge and still be wholly inside it, with
/// [`EDGE_MARGIN`] to spare on the far side.
fn limit(window: f32) -> f32 {
    (window - DISPLAY_SIZE - EDGE_MARGIN).max(EDGE_MARGIN)
}

fn page_quips(page: Page) -> &'static [&'static str] {
    match page {
        Page::Campaign => &[
            "Watching Client.txt so you keep the pace.",
            "Town is the slowest zone in Wraeclast.",
            "Click Mark done if you skipped ahead.",
        ],
        Page::Economy => &[
            "Numbers don't lie. Underpricing does.",
            "Live poe.ninja and poe2scout rates, no guesswork.",
            "Click an item row's trade icon to jump straight there.",
        ],
        Page::Build | Page::Tree => {
            if crate::features::TREE {
                &[
                    "Every passive point tells a story. Make sure it's yours.",
                    "Double-click nodes on the atlas to trace your path.",
                    "Import a PoB export to compare gear and gems side by side.",
                ]
            } else {
                &[
                    "Every passive point tells a story. Make sure it's yours.",
                    "Paste a Path of Building export to inspect gear and gems.",
                    "Use F12 over an item in-game to compare against your build.",
                ]
            }
        }
        Page::Craft => &[
            "Caw! Double-check that Vaal orb before you commit.",
            "Locks save heartache. Run 1,000x Chaos before spending real orbs.",
            "Omens shift the odds — never craft blind.",
        ],
        Page::Regex | Page::Filter | Page::Macros => &[
            "Eight presets per shelf, ready to paste in a keystroke.",
            "Always watching the loot filter.",
            "Ctrl+Shift+N whispers cleanly only while PoE2 holds focus.",
        ],
        Page::Scanner | Page::Souls => &[
            "Reading pixels locally — nothing ever leaves your machine.",
            "Well of Souls choices decoded in a blink.",
        ],
        Page::Liquids => &[
            "Reading pixels locally — nothing ever leaves your machine.",
            "Well of Souls choices decoded in a blink.",
            "Tally your distilled emotions before you anoint.",
        ],
        Page::Guides | Page::Settings | Page::Diagnostics => {
            if crate::features::ECONOMY {
                &[
                    "Offline notes, local guides, zero clutter.",
                    "Everything sits in %APPDATA%\\Edgar. Easy to inspect.",
                    "Tip: Cmd/Ctrl + 1..0 jumps straight between pages.",
                ]
            } else {
                &[
                    "Offline notes, local guides, zero clutter.",
                    "Everything sits in %APPDATA%\\Edgar. Easy to inspect.",
                    "Tip: Cmd/Ctrl + 1..9 jumps straight between pages.",
                ]
            }
        }
    }
}

const IDLE_BREATHE: &[Beat] = &[
    Beat::new(0.0).scale(1.0).translate(0.0, 0.0).rotate(0.0),
    Beat::new(1.7).scale(1.028).translate(0.0, -2.5).rotate(0.022),
    Beat::new(3.4).scale(1.0).translate(0.0, 0.0).rotate(-0.014),
    Beat::new(5.1).scale(1.022).translate(0.0, -1.8).rotate(0.012),
    Beat::new(6.8).scale(1.0).translate(0.0, 0.0).rotate(0.0),
];

const HOP_BEATS: &[Beat] = &[
    Beat::new(0.0).scale(1.0).translate(0.0, 0.0).rotate(0.0),
    Beat::new(0.07).scale(0.94).translate(0.0, 3.0).rotate(-0.03),
    Beat::new(0.22).scale(1.07).translate(0.0, -14.0).rotate(0.06),
    Beat::new(0.36).scale(0.97).translate(0.0, 1.5).rotate(-0.02),
    Beat::new(0.46).scale(1.0).translate(0.0, 0.0).rotate(0.0),
];

fn mascot_pixels(bytes: &'static [u8]) -> Pixels {
    let pixels = Pixels::new();
    pixels.set(MASCOT_SIDE, MASCOT_SIDE, bytes.to_vec());
    pixels
}

fn open_pixels() -> &'static Pixels {
    static P: OnceLock<Pixels> = OnceLock::new();
    P.get_or_init(|| mascot_pixels(include_bytes!("../assets/mascot.rgba")))
}

fn blink_pixels() -> &'static Pixels {
    static P: OnceLock<Pixels> = OnceLock::new();
    P.get_or_init(|| mascot_pixels(include_bytes!("../assets/mascot_blink.rgba")))
}

pub struct Mascot {
    pub visible: bool,
    pub right: f32,
    pub bottom: f32,
    pub hovered: bool,
    pub dragging: bool,
    drag_start: Option<(f32, f32)>,
    drag_moved: bool,
    blinking: bool,
    next_blink_at: Instant,
    blink_until: Option<Instant>,
    rng: u64,
    hop_seq: u64,
    quip_index: usize,
    active_quip: &'static str,
    quip_until: Option<Instant>,
}

impl Mascot {
    pub fn new() -> Self {
        let now = Instant::now();
        Self {
            visible: true,
            right: DEFAULT_RIGHT,
            bottom: DEFAULT_BOTTOM,
            hovered: false,
            dragging: false,
            drag_start: None,
            drag_moved: false,
            blinking: false,
            next_blink_at: now + Duration::from_millis(3500),
            blink_until: None,
            rng: 0xED6A_52C0_9E37_79B9,
            hop_seq: 0,
            quip_index: 0,
            active_quip: GENERAL_QUIPS[0],
            quip_until: None,
        }
    }

    pub fn apply_saved(&mut self, saved: Option<&MascotState>) {
        if let Some(st) = saved {
            self.visible = st.visible;
            self.right = st.right;
            self.bottom = st.bottom;
            // Not clamped here: the control window's size is not known yet. `poll` clamps
            // against the live window before the first frame that draws the sprite.
        }
    }

    /// Keep the sprite wholly inside a `width` x `height` window, with a margin to spare.
    ///
    /// The clamp used to be two fixed numbers (1400/900), so a drag toward the screen edge
    /// could park the sprite past the window's edge — and that off-window position was then
    /// saved and restored. Returns whether it moved.
    pub fn clamp_to(&mut self, width: f32, height: f32) -> bool {
        let right = self.right.clamp(EDGE_MARGIN, limit(width));
        let bottom = self.bottom.clamp(EDGE_MARGIN, limit(height));
        let moved = (right, bottom) != (self.right, self.bottom);
        self.right = right;
        self.bottom = bottom;
        moved
    }

    pub fn to_saved(&self) -> MascotState {
        MascotState {
            visible: self.visible,
            right: self.right,
            bottom: self.bottom,
        }
    }

    pub fn reset_position(&mut self) {
        self.visible = true;
        self.right = DEFAULT_RIGHT;
        self.bottom = DEFAULT_BOTTOM;
        self.hovered = false;
        self.dragging = false;
        self.drag_start = None;
    }

    pub fn poke(&mut self, page: Page) {
        self.hop_seq = self.hop_seq.wrapping_add(1).max(1);
        let pool = page_quips(page);
        let step = self.quip_index;
        self.quip_index = self.quip_index.wrapping_add(1);
        // Interleave page-specific guidance with signature Edgar quips
        self.active_quip = if step % 3 == 2 {
            GENERAL_QUIPS[(step / 3) % GENERAL_QUIPS.len()]
        } else {
            pool[(step - step / 3) % pool.len()]
        };
        self.quip_until = Some(Instant::now() + QUIP_DURATION);
    }

    fn next_rand(&mut self) -> u64 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng = x;
        x
    }

    pub fn poll(&mut self) -> bool {
        if !self.visible {
            return false;
        }
        let now = Instant::now();
        let mut changed = false;

        if let Some(until) = self.blink_until {
            if now >= until {
                self.blinking = false;
                self.blink_until = None;
                let r = self.next_rand();
                // ~18% chance of a quick double-blink
                let delay_ms = if (r % 100) < 18 {
                    210
                } else {
                    3200 + (r % 3001)
                };
                self.next_blink_at = now + Duration::from_millis(delay_ms);
                changed = true;
            }
        } else if now >= self.next_blink_at {
            self.blinking = true;
            self.blink_until = Some(now + BLINK_DURATION);
            changed = true;
        }

        if let Some(until) = self.quip_until {
            if now >= until {
                self.quip_until = None;
                changed = true;
            }
        }

        changed
    }
}

pub fn view(s: &State) -> Option<El> {
    if !s.mascot.visible {
        return None;
    }

    let pix = if s.mascot.blinking {
        blink_pixels()
    } else {
        open_pixels()
    };

    let mut sprite = el()
        .size(DISPLAY_SIZE, DISPLAY_SIZE)
        .pixels(pix)
        .inert();

    if !s.mascot.dragging {
        sprite = sprite
            .origin(0.5, 1.0)
            .sequence(Sequence::new(IDLE_BREATHE).repeating());
    }

    let mut hop_wrap = col().items_center().justify_center().child(sprite);
    if s.mascot.hop_seq > 0 {
        hop_wrap = hop_wrap
            .key(format!("edgar-mascot-hop-{}", s.mascot.hop_seq))
            .origin(0.5, 1.0)
            .sequence(Sequence::new(HOP_BEATS).release());
    }

    let scale = if s.mascot.dragging {
        1.08
    } else if s.mascot.hovered {
        1.05
    } else {
        1.0
    };

    let mut target = el()
        .key("edgar-mascot-target")
        .size(DISPLAY_SIZE, DISPLAY_SIZE)
        .origin(0.5, 1.0)
        .scale(scale)
        .hit()
        .cursor(if s.mascot.dragging {
            Cursor::Grabbing
        } else {
            Cursor::Grab
        });

    if s.mascot.hovered || s.mascot.dragging {
        target = target.child(
            el()
                .absolute(-8.0, -4.0)
                .size(DISPLAY_SIZE + 16.0, DISPLAY_SIZE + 12.0)
                .radial_gradient(
                    [0.5, 0.5],
                    64.0,
                    [(0.0, ui::accent().alpha(0.22)), (1.0, Color::TRANSPARENT)],
                )
                .inert(),
        );
    }

    target = target
        .child(hop_wrap)
        .on_hover_change(|st: &mut State, inside: bool, _tx: &mut Tx| {
            st.mascot.hovered = inside;
        })
        .on_drag(|st: &mut State, d: &mut Drag, tx: &mut Tx| match d.phase {
            Phase::Down => {
                st.mascot.drag_start = Some((st.mascot.right, st.mascot.bottom));
                st.mascot.dragging = true;
                st.mascot.drag_moved = false;
            }
            Phase::Move => {
                if let Some((sr, sb)) = st.mascot.drag_start {
                    if d.dx.hypot(d.dy) >= 5.0 {
                        st.mascot.drag_moved = true;
                    }
                    st.mascot.right = sr - d.dx;
                    st.mascot.bottom = sb - d.dy;
                    // The control window's own size, so the sprite cannot be dragged out
                    // of it (and then saved there). Before the first layout the default
                    // window stands in.
                    let (w, h) = st.window_size.unwrap_or(ASSUMED_WINDOW);
                    st.mascot.clamp_to(w, h);
                    tx.instant();
                }
            }
            Phase::Up => {
                st.mascot.dragging = false;
                st.mascot.drag_start = None;
                if st.mascot.drag_moved {
                    st.mark_state_dirty();
                } else {
                    let page = st.page();
                    st.mascot.poke(page);
                }
            }
        });

    let mut stack = col().items_end().gap(6.0);
    if s.mascot.quip_until.is_some() {
        stack = stack.child(
            col()
                .key(format!("edgar-mascot-quip-{}", s.mascot.hop_seq))
                .max_w(232.0)
                .gap(2.0)
                .px(11.0)
                .py(7.0)
                .radius(ui::RADIUS)
                .fill(ui::overlay().alpha(0.96))
                .border(1.0, ui::accent().alpha(0.42))
                .shadow(4.0, 14.0, Color::BLACK.alpha(0.45))
                .child(ui::eyebrow("Edgar"))
                .child(
                    text(s.mascot.active_quip)
                        .font(ui::META)
                        .color(ui::text_primary())
                        // The bubble is content-sized up to its max width; without wrap the
                        // text keeps its intrinsic width and spills out of the box.
                        .wrap()
                        .max_lines(4),
                ),
        );
    }
    stack = stack.child(target);

    // Draw inside the window even before `poll` has healed a stored position: a position
    // saved in a bigger window would otherwise show off-window for a frame.
    let (right, bottom) = match s.window_size {
        Some((w, h)) => (
            s.mascot.right.clamp(EDGE_MARGIN, limit(w)),
            s.mascot.bottom.clamp(EDGE_MARGIN, limit(h)),
        ),
        None => (s.mascot.right, s.mascot.bottom),
    };

    Some(
        el()
            .pin(None, None, Some(right), Some(bottom))
            .child(stack),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sprite_cannot_be_parked_outside_the_window() {
        let mut mascot = Mascot::new();

        // A drag toward the screen edge used to clamp at 1400/900, past the window's edge.
        mascot.right = 5000.0;
        mascot.bottom = 5000.0;
        assert!(mascot.clamp_to(1120.0, 780.0), "an off-window position is corrected");
        assert_eq!(mascot.right, 1120.0 - DISPLAY_SIZE - EDGE_MARGIN);
        assert_eq!(mascot.bottom, 780.0 - DISPLAY_SIZE - EDGE_MARGIN);

        mascot.right = -40.0;
        mascot.bottom = 0.0;
        assert!(mascot.clamp_to(1120.0, 780.0));
        assert_eq!((mascot.right, mascot.bottom), (EDGE_MARGIN, EDGE_MARGIN));

        assert!(!mascot.clamp_to(1120.0, 780.0), "a sprite already inside does not move");
    }

    #[test]
    fn a_position_saved_in_a_bigger_window_is_brought_inside() {
        let mut mascot = Mascot::new();
        mascot.apply_saved(Some(&MascotState {
            visible: true,
            right: 1400.0,
            bottom: 900.0,
        }));
        // The control window's size is unknown at restore, so `poll` clamps the stored
        // position against the live window before the sprite is drawn for real.
        assert!(mascot.clamp_to(1120.0, 780.0), "the live window brings it inside");
        assert!(mascot.right < 1400.0 && mascot.bottom < 900.0);
    }
}
