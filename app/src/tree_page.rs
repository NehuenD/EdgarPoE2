//! The passive tree — the real one, in two sizes.
//!
//! The same page renders in a [`Profile`]: embedded in the control window's
//! pane, or in the dedicated full-size tree window that the Tree page's
//! "Open in a window" button shows. Both read and mutate **one shared plan**
//! (`tree::plan()`), so allocating in either is instantly visible in both;
//! each surface keeps its own camera.
//!
//! The canvas shows every node and link from the 0.5.5 snapshot. The base
//! shape (all links + all node dots in reference coordinates) is built **once
//! per profile** and cloned per commit, so panning and zooming are property
//! retargets on the camera element, not rebuilds of nine-thousand-odd shape
//! ops. A second, small shape carries the dynamic state (your allocation, the
//! imported build, hover, selection, search). Once zoomed in far enough, each
//! visible node's own sprite art — frame by state, icon from the snapshot's
//! sheets — is layered on top, capped to the visible ones.
//!
//! Click selects a passive (the inspector shows its real stats); double-click
//! allocates or refunds it under the game's rules: connected to your
//! allocation, inside your chosen ascendancy, and within the patch's real
//! point budget (`pointSources`: 99 from levels, 24 from quests, optional
//! boons, 8 ascendancy points).

use std::sync::{Arc, Mutex, OnceLock};

use rune::tok::{self, type_};
use rune::{
    Color, Cursor, Drag, El, MagnifyEvent, Phase, PointerEvent, ScrollSpec, Shape, WheelEvent,
    WindowHandle, canvas, col, el, row, text, text_input,
};

use crate::app::State;
use crate::tree::{Node, NodeKind, Plan, Tree, art, tree};
use crate::ui;

/// Zoom bounds: 1 frames the whole tree, ~40 a single cluster.
const ZOOM_MIN: f32 = 1.0;
const ZOOM_MAX: f32 = 40.0;
/// Wheel points per unit of zoom factor. A notch (about 3 points of dy on a
/// standard mouse) is a comfortable ~1% step; trackpads glide.
const WHEEL_ZOOM: f32 = 0.004;
/// Node sprite art replaces the zoomed-out markers once a small node's art
/// box reaches this many screen points.
const SPRITE_MIN_PX: f32 = 3.0;
/// The markers hand over to the art across this zoom range.
const MARKER_FADE_START: f32 = 3.0;
const MARKER_FADE_END: f32 = 5.0;
/// Hard cap on sprites per frame; the shape budget stays predictable.
const SPRITE_CAP: usize = 320;

// ------------------------------------------------------------------ profiles

/// Which surface the page renders on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Profile {
    /// The page inside the control window's pane.
    Embedded,
    /// The dedicated full-size window.
    Window,
}

impl Profile {
    /// The canvas each profile draws at, in points, fixed so the reference
    /// transform is exact on the first frame and snapshots stay deterministic.
    pub fn canvas(self) -> (f32, f32) {
        match self {
            // Measured against the control window's pane layout (its visible
            // stack is 628×299): the canvas must fit inside it, or the pan
            // clamp — computed against the canvas — stops short of the
            // clipped strips and the tree's top and bottom become unreachable.
            Self::Embedded => (620.0, 298.0),
            // Measured against the 1560×940 window's pane layout.
            Self::Window => (1180.0, 614.0),
        }
    }
    fn inspector_w(self) -> f32 {
        match self {
            Self::Embedded => 300.0,
            Self::Window => 340.0,
        }
    }
    fn is_window(self) -> bool {
        matches!(self, Self::Window)
    }
}

// -------------------------------------------------------- the tree window

static TREE_WINDOW: OnceLock<Arc<Mutex<Vec<WindowHandle>>>> = OnceLock::new();

/// The dedicated tree window's handles: `main.rs` registers the window here,
/// and the "Open in a window" button shows it.
pub fn tree_window_handles() -> &'static Arc<Mutex<Vec<WindowHandle>>> {
    TREE_WINDOW.get_or_init(|| Arc::new(Mutex::new(Vec::new())))
}

/// Show the dedicated tree window. It already exists, hidden — closing it
/// hides it again, so this always works. No-op while `features::TREE` is off.
pub fn show_tree_window() {
    if !crate::features::TREE {
        return;
    }
    for handle in tree_window_handles().lock().unwrap_or_else(|e| e.into_inner()).iter() {
        handle.set_visible(true);
    }
}

// ------------------------------------------------------------------ geometry

/// Reference-space fit of the whole tree into the profile's canvas, per profile.
fn fit(p: Profile) -> (f32, f32, f32) {
    static FITS: [OnceLock<(f32, f32, f32)>; 2] = [OnceLock::new(), OnceLock::new()];
    let slot = match p {
        Profile::Embedded => &FITS[0],
        Profile::Window => &FITS[1],
    };
    *slot.get_or_init(|| tree().fit(p.canvas(), 6.0))
}

/// Tree units -> reference (canvas at zoom 1) points.
fn to_ref(p: Profile, x: f32, y: f32) -> [f32; 2] {
    let (s, cx, cy) = fit(p);
    let (cw, ch) = p.canvas();
    [(x - cx) * s + cw / 2.0, (y - cy) * s + ch / 2.0]
}

/// Reference points -> tree units.
fn to_tree(p: Profile, rx: f32, ry: f32) -> (f32, f32) {
    let (s, cx, cy) = fit(p);
    let (cw, ch) = p.canvas();
    ((rx - cw / 2.0) / s + cx, (ry - ch / 2.0) / s + cy)
}

/// A node's reference point, for scenes and tests.
pub fn ref_of_node(p: Profile, hash: u32) -> [f32; 2] {
    match tree().node(hash) {
        Some(n) => to_ref(p, n.x, n.y),
        None => {
            let (cw, ch) = p.canvas();
            [cw / 2.0, ch / 2.0]
        }
    }
}

/// Keep the tree covering the canvas: content spans `pan .. pan + canvas*k`.
fn clamp_pan(p: Profile, pan: (f32, f32), zoom: f32) -> (f32, f32) {
    let (cw, ch) = p.canvas();
    let (kx, ky) = (cw * (1.0 - zoom), ch * (1.0 - zoom));
    (pan.0.clamp(kx.min(0.0), 0.0), pan.1.clamp(ky.min(0.0), 0.0))
}

/// A node's art box in reference points: the tree-unit `iconSize` scaled down.
fn art_box(p: Profile, kind: NodeKind) -> f32 {
    let s = fit(p).0;
    let tree_units = match kind {
        NodeKind::Small => 68.0,
        NodeKind::Notable => 98.0,
        NodeKind::Keystone => 136.0,
        NodeKind::Socket => 98.0,
        // The ascendancy start draws its own node frame at sprite zoom.
        NodeKind::Start => 68.0,
    };
    (tree_units * s).max(0.0)
}

/// The source-px size of the frame sprite each kind composes against.
fn frame_source(kind: NodeKind, branch: bool) -> f32 {
    match (kind, branch) {
        (NodeKind::Small, false) => 102.0,   // PSSkillFrame
        (NodeKind::Small, true) => 160.0,    // AscendancyFrameNormal
        (NodeKind::Notable, false) => 152.0, // NotableFrame
        (NodeKind::Notable, true) => 206.0,   // AscendancyFrameNotable
        (NodeKind::Keystone, _) => 218.0,    // KeystoneFrame
        (NodeKind::Socket, _) => 152.0,      // jewel frame
        (NodeKind::Start, true) => 90.0,    // AscendancyStartNode
        (NodeKind::Start, false) => 0.0,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FrameState {
    Allocated,
    Can,
    Off,
}

/// The frame sprite name for a node kind and allocation state.
fn frame_name(kind: NodeKind, branch: bool, state: FrameState) -> &'static str {
    match (kind, branch, state) {
        (NodeKind::Small, false, FrameState::Allocated) => "PSSkillFrameActive",
        (NodeKind::Small, false, FrameState::Can) => "PSSkillFrameHighlighted",
        (NodeKind::Small, false, FrameState::Off) => "PSSkillFrame",
        (NodeKind::Small, true, FrameState::Allocated) => "AscendancyFrameNormalAllocated",
        (NodeKind::Small, true, FrameState::Can) => "AscendancyFrameNormalCanAllocate",
        (NodeKind::Small, true, FrameState::Off) => "AscendancyFrameNormalUnallocated",
        (NodeKind::Notable, false, FrameState::Allocated) => "NotableFrameAllocated",
        (NodeKind::Notable, false, FrameState::Can) => "NotableFrameCanAllocate",
        (NodeKind::Notable, false, FrameState::Off) => "NotableFrameUnallocated",
        (NodeKind::Notable, true, FrameState::Allocated) => "AscendancyFrameNotableAllocated",
        (NodeKind::Notable, true, FrameState::Can) => "AscendancyFrameNotableCanAllocate",
        (NodeKind::Notable, true, FrameState::Off) => "AscendancyFrameNotableUnallocated",
        (NodeKind::Keystone, _, FrameState::Allocated) => "KeystoneFrameAllocated",
        (NodeKind::Keystone, _, FrameState::Can) => "KeystoneFrameCanAllocate",
        (NodeKind::Keystone, _, FrameState::Off) => "KeystoneFrameUnallocated",
        (NodeKind::Socket, _, FrameState::Allocated) => "socket:default:Active",
        (NodeKind::Socket, _, FrameState::Can) => "socket:default:CanAllocate",
        (NodeKind::Socket, _, FrameState::Off) => "socket:default:Normal",
        // The ascendancy start is a real node in the game and has its own
        // art; the class start is a large medallion wheel with no small
        // sprite, so it keeps its overview ring and nothing at reading zoom.
        (NodeKind::Start, true, _) => "AscendancyStartNode",
        (NodeKind::Start, false, _) => "",
    }
}

// ------------------------------------------------------- the geometry layers

/// Whether a node belongs on the canvas for the ascendancy currently chosen.
///
/// Every ascendancy's cluster is laid out in the same central region — across
/// all 22 clusters, 7,582 pairs of nodes from different ascendancies sit within
/// 300 tree units of each other, the closest at distance zero. Showing more
/// than one cluster therefore draws several trees on top of one another, so
/// only the selected ascendancy's cluster is on canvas; the main tree always
/// is.
fn node_visible(t: &Tree, n: &Node, ascendancy: Option<usize>) -> bool {
    match n.branch {
        // The main tree is always on canvas.
        None => true,
        // `in_cluster` also covers ascendancies that reuse another cluster, such as
        // Abyssal Lich over the Lich branch.
        Some(_) => ascendancy.is_some_and(|index| t.in_cluster(n, index)),
    }
}

/// Which cached base shape to build.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ShapeKind {
    Links,
    Markers,
}

fn profile_ix(p: Profile) -> u8 {
    match p {
        Profile::Embedded => 0,
        Profile::Window => 1,
    }
}

/// The base shapes, cached per (profile, kind, ascendancy): the visibility rule
/// makes the geometry depend on the chosen clause, and rebuilding 9,600 ops for
/// every chip press would be gratuitous.
fn shape_for(p: Profile, ascendancy: Option<usize>, kind: ShapeKind) -> &'static Shape {
    use std::collections::HashMap;
    type Cache = Mutex<HashMap<(u8, usize), &'static Shape>>;
    static CACHE: OnceLock<Cache> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let slot = profile_ix(p) * 2 + u8::from(kind == ShapeKind::Markers);
    let key = (slot, ascendancy.unwrap_or(usize::MAX));
    if let Ok(cache) = cache.lock() {
        if let Some(shape) = cache.get(&key) {
            return shape;
        }
    }
    let shape: &'static Shape = match kind {
        ShapeKind::Links => Box::leak(Box::new(build_links(p, ascendancy))),
        ShapeKind::Markers => Box::leak(Box::new(build_markers(p, ascendancy))),
    };
    if let Ok(mut cache) = cache.lock() {
        cache.insert(key, shape);
    }
    shape
}

/// The tree's links, in reference coordinates.
///
/// Drawn through [`Shape::view_box`](rune::Shape::view_box): the element is
/// sized to the *zoomed* extent while the shape's coordinates stay reference
/// space, so link strokes keep a constant on-screen width at every zoom. Plain
/// scaling would fatten them into the thick grey bands that made the zoomed
/// tree look like a different picture than the overview.
fn build_links(p: Profile, ascendancy: Option<usize>) -> Shape {
    let t = tree();
    let mut shape = Shape::new();
    let link = Color { r: 0.72, g: 0.68, b: 0.60, a: 0.34 };
    for (a, b) in &t.edges {
        let (na, nb) = (t.by_hash[a], t.by_hash[b]);
        if !node_visible(t, &t.nodes[na], ascendancy) || !node_visible(t, &t.nodes[nb], ascendancy) {
            continue;
        }
        shape = shape.stroke(
            vec![
                to_ref(p, t.nodes[na].x, t.nodes[na].y),
                to_ref(p, t.nodes[nb].x, t.nodes[nb].y),
            ],
            1.0,
            link,
        );
    }
    shape
}

/// Node markers for the **zoomed-out** view only: small dots that read the
/// tree's shape at a glance. Once the real node art is large enough to see,
/// the markers fade out and the art carries the picture — drawing both is what
/// produced huge polygons sitting on top of tiny icons.
fn build_markers(p: Profile, ascendancy: Option<usize>) -> Shape {
    let t = tree();
    let mut shape = Shape::new();
    let small = ui::text_secondary().alpha(0.72);
    let notable = ui::accent_soft();
    let keystone = ui::accent();
    let socket = ui::text_secondary().alpha(0.85);
    let start = ui::accent().alpha(0.80);
    for n in &t.nodes {
        if !node_visible(t, n, ascendancy) {
            continue;
        }
        let pt = to_ref(p, n.x, n.y);
        match n.kind {
            NodeKind::Small => {
                shape = shape.fill(circle(pt[0], pt[1], 0.85, 8), small);
            }
            NodeKind::Notable => {
                shape = shape.fill(circle(pt[0], pt[1], 1.35, 10), notable);
            }
            NodeKind::Keystone => {
                shape = shape.fill(circle(pt[0], pt[1], 1.9, 12), keystone);
            }
            NodeKind::Socket => {
                shape = shape.fill(diamond(pt[0], pt[1], 1.4), socket);
            }
            NodeKind::Start => {
                shape = shape.stroke(circle(pt[0], pt[1], 3.2, 16), 1.1, start);
            }
        }
    }
    shape
}

fn circle(x: f32, y: f32, radius: f32, facets: usize) -> Vec<[f32; 2]> {
    (0..facets)
        .map(|i| {
            let a = std::f32::consts::TAU * (i as f32) / (facets as f32);
            [x + radius * a.cos(), y + radius * a.sin()]
        })
        .collect()
}

fn diamond(x: f32, y: f32, radius: f32) -> Vec<[f32; 2]> {
    vec![[x, y - radius], [x + radius, y], [x, y + radius], [x - radius, y]]
}

// --------------------------------------------------------------------- page

pub fn page(s: &State, t: &tok::Theme) -> El {
    render(s, t, Profile::Embedded)
}

/// The dedicated tree window's view: the same page at the window profile.
pub fn window_page(s: &State, t: &tok::Theme) -> El {
    render(s, t, Profile::Window)
}

fn render(s: &State, _t: &tok::Theme, p: Profile) -> El {
    let t = tree();
    if t.nodes.is_empty() {
        return ui::pane()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .child(ui::empty_state(
                "Passive tree",
                "Tree data failed to load",
                "The bundled passive tree could not be parsed, so there is nothing to draw.",
            ));
    }

    let plan = crate::tree::plan_snapshot();
    let auto = t.auto_allocated(plan.class, plan.ascendancy);

    col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(16.0)
        .child(ui::page_head(
            "Passive tree",
            "The 0.5.5 atlas of passives. Click to inspect, double-click to plan.",
        ))
        .child(
            ui::pane()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .clip_rounded(14.0)
                .child(head_row(s, t, p, &plan, &auto))
                .child(ui::rule())
                .child(body_row(s, t, p, &plan, &auto))
                .child(ui::rule())
                .child(controls_col(s, t, p, &plan, &auto))
                .child(status_row(s, p, &plan, t)),
        )
}

// ---------------------------------------------------------------------- head

fn head_row(s: &State, t: &Tree, p: Profile, plan: &Plan, auto: &[u32]) -> El {
    let (left_main, left_asc) = t.points_left(plan);
    let (spent_main, _) = t.spent(&plan.allocated, auto);
    let available = left_main + spent_main;
    row()
        .w_full()
        .items_center()
        .gap(10.0)
        .px(16.0)
        .h(ui::CARD_HEAD)
        .child(text("Passive tree").font(ui::HEADING).color(ui::text_primary()))
        .child(ui::badge(
            if t.patch.is_empty() { "snapshot".to_string() } else { t.patch.clone() },
            ui::accent_soft(),
        ))
        .child(
            text(format!(
                "{} passives · {} notables · {} keystones",
                t.nodes.len(),
                t.nodes.iter().filter(|n| n.kind == NodeKind::Notable).count(),
                t.nodes
                    .iter()
                    .filter(|n| n.kind == NodeKind::Keystone)
                    .count(),
            ))
            .font(ui::META)
            .color(ui::text_muted())
            .truncate_fade()
            .grow(1.0)
            .min_w(0.0),
        )
        .child(hover_caption(s, t))
        .child(zoom_button(p, ui::Icon::Minus, 1.0 / 1.5))
        .child(
            text(format!("{:.1}×", s.tree_zoom))
                .font(ui::CAPTION)
                .color(ui::text_muted())
                .w(38.0),
        )
        .child(zoom_button(p, ui::Icon::Plus, 1.5))
        .child(zoom_button(p, ui::Icon::Search, 0.0))
        .child(ui::badge(
            format!(
                "{spent_main}/{available} · {}/{}",
                t.budget.ascendancy.saturating_sub(left_asc),
                t.budget.ascendancy
            ),
            ui::text_muted(),
        ))
}

fn hover_caption(s: &State, t: &Tree) -> El {
    let plan = crate::tree::plan_snapshot();
    let node = s.tree_hover.or(s.tree_selected).and_then(|h| t.node(h));
    let line = match node {
        Some(n) => {
            let (name, stats) = t.view(n, plan.class, plan.ascendancy);
            format!("{} — {}", name, stats.first().map_or("", std::string::String::as_str))
        }
        None => String::new(),
    };
    text(line)
        .font(ui::META)
        .color(ui::text_secondary())
        .truncate_fade()
        .w_full()
}

fn zoom_button(p: Profile, glyph: ui::Icon, factor: f32) -> El {
    el()
        .size(28.0, 26.0)
        .center()
        .radius(6.0)
        .fill(ui::raised())
        .border(1.0, ui::line(0.12))
        .hit()
        .cursor(Cursor::Pointer)
        .hover(ui::line(0.06))
        .press(ui::line(0.09))
        .press_scale(0.94)
        .child(ui::icon(glyph, 14.0, ui::text_primary()))
        .on_press(move |s: &mut State| {
            if factor == 0.0 {
                s.tree_zoom = 1.0;
                s.tree_pan = (0.0, 0.0);
            } else {
                zoom_center(p, s, factor);
            }
        })
}

/// Wheel-points to zoom factor. A wheel-up notch reports a **positive** `dy`
/// (verified against a real mouse through the shipped build), and positive
/// means zoom in — the game's and every map view's direction. The first
/// shipped version had the sign backwards, which is exactly how it felt.
fn wheel_factor(dy: f32) -> f32 {
    1.0 + dy * WHEEL_ZOOM
}

/// Zoom by `factor` keeping the reference point (`rx`, `ry`) under the pointer.
/// Pointer coordinates arrive in the camera's own points — reference space —
/// so the anchor is reconstructed against the current pan.
fn zoom_at(p: Profile, s: &mut State, rx: f32, ry: f32, factor: f32) {
    let k = s.tree_zoom;
    let new_k = (k * factor).clamp(ZOOM_MIN, ZOOM_MAX);
    if (new_k - k).abs() < 1e-4 {
        return;
    }
    let (ax, ay) = (rx * k + s.tree_pan.0, ry * k + s.tree_pan.1);
    s.tree_zoom = new_k;
    s.tree_pan = clamp_pan(p, (ax - new_k * rx, ay - new_k * ry), new_k);
}

/// Zoom by `factor` around the canvas centre, for the buttons.
fn zoom_center(p: Profile, s: &mut State, factor: f32) {
    let (cw, ch) = p.canvas();
    let (rx, ry) = (
        (cw / 2.0 - s.tree_pan.0) / s.tree_zoom,
        (ch / 2.0 - s.tree_pan.1) / s.tree_zoom,
    );
    zoom_at(p, s, rx, ry, factor);
}

/// Pan that puts a tree-space point at the canvas centre, clamped.
pub fn pan_for_tree_point(p: Profile, x: f32, y: f32, zoom: f32) -> (f32, f32) {
    let r = to_ref(p, x, y);
    let (cw, ch) = p.canvas();
    clamp_pan(
        p,
        (cw / 2.0 - zoom * r[0], ch / 2.0 - zoom * r[1]),
        zoom,
    )
}

/// Pan so that `hash` sits at the canvas centre.
fn center_on(p: Profile, s: &mut State, hash: u32) {
    let r = ref_of_node(p, hash);
    let (cw, ch) = p.canvas();
    s.tree_pan = clamp_pan(
        p,
        (cw / 2.0 - s.tree_zoom * r[0], ch / 2.0 - s.tree_zoom * r[1]),
        s.tree_zoom,
    );
}

/// Jump to the Passive Tree page with a named node selected and centered (e.g. from Instilling).
pub fn focus_node_by_name(s: &mut State, name: &str) -> bool {
    let needle = name.trim();
    if needle.is_empty() {
        return false;
    }
    let t = tree();
    let Some(node) = t
        .nodes
        .iter()
        .find(|n| n.name.eq_ignore_ascii_case(needle))
        .or_else(|| {
            let lower = needle.to_ascii_lowercase();
            t.nodes
                .iter()
                .find(|n| !n.name.is_empty() && n.name.to_ascii_lowercase().contains(&lower))
        })
    else {
        return false;
    };
    if let Some(branch) = node.branch {
        let asc_idx = branch as usize;
        let owner_class = t
            .classes
            .iter()
            .position(|c| c.ascendancies.contains(&branch));
        crate::tree::plan_with(|p| {
            if let Some(cls) = owner_class {
                p.class = cls;
            }
            p.ascendancy = Some(asc_idx);
            // The plan's previous cluster is no longer on canvas; keep it consistent
            // with the ascendancy just selected.
            crate::tree::prune_allocations(p);
        });
    }
    s.tree_selected = Some(node.hash);
    s.tree_zoom = 12.0;
    s.tree_pan = pan_for_tree_point(Profile::Embedded, node.x, node.y, s.tree_zoom);
    s.open_page(crate::app::Page::Tree);
    true
}

// ---------------------------------------------------------------------- body

fn body_row(s: &State, t: &Tree, p: Profile, plan: &Plan, auto: &[u32]) -> El {
    row()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .px(10.0)
        .py(10.0)
        .gap(12.0)
        .child(camera_stack(s, t, p, plan, auto))
        // The inspector is taller than the canvas at small window sizes, so it is a
        // bounded panel with its own scroll instead of overflowing into the controls.
        .child(
            ui::card()
                .w(p.inspector_w())
                .min_w(p.inspector_w())
                .min_h(0.0)
                .child(
                    inspector(s, t, p, plan, auto)
                        .w_full()
                        .min_h(0.0)
                        .padding(14.0)
                        .scroll(ScrollSpec { stick_bottom: false })
                        .scroll_edge_fade(18.0),
                ),
        )
}

fn camera_stack(s: &State, t: &Tree, p: Profile, plan: &Plan, auto: &[u32]) -> El {
    let (cw, ch) = p.canvas();
    el()
        .key("camera-stack")
        .grow(1.0)
        .min_w(0.0)
        .clip_rounded(10.0)
        .fill(ui::sunken())
        .border(1.0, ui::line(0.05))
        .center()
        .child(
            // A fixed holder the camera positions inside; the stack itself
            // may be wider or taller on a resized window.
            el()
                .size(cw, ch)
                .child(backdrop_layer(cw, ch))
                .child(scene(s, t, p, plan, auto)),
        )
}

/// Backdrop behind the tree: optional bitmap if present, otherwise clean
/// procedural geometry (subtle dark tint + astrolabe rings and crosshair axes).
fn backdrop_layer(cw: f32, ch: f32) -> El {
    if let Some(px) = art::backdrop() {
        return el().size(cw, ch).absolute(0.0, 0.0).opacity(0.5).pixels(px);
    }
    canvas(procedural_backdrop_shape(cw, ch).view_box(cw, ch))
        .key("tree-backdrop")
        .size(cw, ch)
        .absolute(0.0, 0.0)
        .inert()
}

fn procedural_backdrop_shape(cw: f32, ch: f32) -> Shape {
    let cx = cw / 2.0;
    let cy = ch / 2.0;
    let span = cw.min(ch);
    let mut shape = Shape::new().fill(
        circle(cx, cy, span * 0.46, 48),
        ui::bg().alpha(0.55),
    );
    let ring_col = ui::line(0.045);
    for factor in [0.16, 0.30, 0.45] {
        shape = shape.stroke(circle(cx, cy, span * factor, 48), 1.0, ring_col);
    }
    let axis_col = ui::line(0.03);
    shape = shape
        .stroke(vec![[cx - span * 0.48, cy], [cx + span * 0.48, cy]], 1.0, axis_col)
        .stroke(vec![[cx, cy - span * 0.48], [cx, cy + span * 0.48]], 1.0, axis_col);
    shape
}

/// The interactive viewport. It does not scale: two children do the camera
/// work, each in the way that keeps its own art honest —
///
/// - `geo` is sized to the zoomed extent and paints the link and overlay
///   shapes through `view_box`, so geometry stretches but stroke widths stay
///   one point on screen;
/// - `sprites` is scaled, so the node art grows with the zoom like art should.
///
/// Everything the pointer needs is on the viewport, in its own points, from
/// which [`pointer_ref`] recovers reference space.
fn scene(s: &State, t: &Tree, p: Profile, plan: &Plan, auto: &[u32]) -> El {
    let (cw, ch) = p.canvas();
    let k = s.tree_zoom;
    let sprites_on = sprites_visible(p, k);

    let mut vp = el()
        .key("viewport")
        .size(cw, ch)
        .absolute(0.0, 0.0)
        .cursor(Cursor::Grab)
        .child(
            el()
                .key("geo")
                .size(cw * k, ch * k)
                .absolute(s.tree_pan.0, s.tree_pan.1)
                .child(
                    canvas(shape_for(p, plan.ascendancy, ShapeKind::Links).clone().view_box(cw, ch))
                        .key("tree-links")
                        .size(cw * k, ch * k)
                        .absolute(0.0, 0.0),
                )
                .child(
                    canvas(shape_for(p, plan.ascendancy, ShapeKind::Markers).clone().view_box(cw, ch))
                        .key("tree-nodes")
                        .size(cw * k, ch * k)
                        .absolute(0.0, 0.0)
                        // Markers are a zoomed-out stand-in; they hand over to
                        // the real art rather than growing into polygons on
                        // top of it.
                        .opacity(marker_alpha(k)),
                )
                .child(
                    canvas(overlay_shape(p, s, t, plan, auto).view_box(cw, ch))
                        .key("tree-overlay")
                        .size(cw * k, ch * k)
                        .absolute(0.0, 0.0),
                ),
        );

    if sprites_on {
        let mut layer = el()
            .key("sprites")
            .size(cw, ch)
            .absolute(s.tree_pan.0, s.tree_pan.1)
            .scale(k)
            .origin(0.0, 0.0);
        for sprite in node_sprites(p, s, t, plan, auto, k) {
            layer = layer.child(sprite);
        }
        vp = vp.child(layer);
    }

    vp.on_wheel(move |s: &mut State, e: WheelEvent, tx: &mut rune::Tx| {
        // A trackpad pinch reaches Windows as Ctrl + wheel, which the
        // runtime routes to on_magnify; the plain wheel zooms here.
        let (rx, ry) = pointer_ref(s, e.x, e.y);
        zoom_at(p, s, rx, ry, wheel_factor(e.dy));
        tx.instant();
        true
    })
    .on_magnify(move |s: &mut State, e: MagnifyEvent, tx: &mut rune::Tx| {
        let (rx, ry) = pointer_ref(s, e.x, e.y);
        zoom_at(p, s, rx, ry, 1.0 + e.delta);
        tx.instant();
        true
    })
    .on_drag(move |s: &mut State, d: &mut Drag, tx: &mut rune::Tx| {
        match d.phase {
            // Drag deltas are cumulative since the press: remember where
            // the pan started and set it absolutely from there. Adding
            // each Move's running total again would compound and fly away.
            Phase::Down => s.tree_drag_pan = s.tree_pan,
            Phase::Move => {
                s.tree_pan = clamp_pan(
                    p,
                    (s.tree_drag_pan.0 + d.dx, s.tree_drag_pan.1 + d.dy),
                    s.tree_zoom,
                );
                tx.instant();
            }
            Phase::Up => {}
        }
    })
    .on_pointer_move_local(move |s: &mut State, pe: PointerEvent, _tx: &mut rune::Tx| {
        s.tree_pointer = (pe.x, pe.y);
        let (rx, ry) = pointer_ref(s, pe.x, pe.y);
        let (x, y) = to_tree(p, rx, ry);
        let t = tree();
        let asc = crate::tree::plan_snapshot().ascendancy;
        let near = tree().nearest_if(x, y, 900.0 / s.tree_zoom, |n| node_visible(t, n, asc));
        if near != s.tree_hover {
            s.tree_hover = near;
        }
    })
    .on_press(move |s: &mut State| {
        // on_press carries no coordinates; the move handler keeps the
        // last position fresh, which a click always follows.
        let (px, py) = s.tree_pointer;
        let (rx, ry) = pointer_ref(s, px, py);
        let (x, y) = to_tree(p, rx, ry);
        let t = tree();
        let asc = crate::tree::plan_snapshot().ascendancy;
        s.tree_selected = tree().nearest_if(x, y, 900.0 / s.tree_zoom, |n| node_visible(t, n, asc));
    })
    .on_double_press(|s: &mut State| toggle_allocation(s))
}

/// A viewport-local point back in reference space: undo the pan, then the zoom.
fn pointer_ref(s: &State, x: f32, y: f32) -> (f32, f32) {
    (
        (x - s.tree_pan.0) / s.tree_zoom,
        (y - s.tree_pan.1) / s.tree_zoom,
    )
}

/// Whether node art is large enough to be worth drawing instead of markers.
fn sprites_visible(p: Profile, zoom: f32) -> bool {
    zoom * art_box(p, NodeKind::Small) >= SPRITE_MIN_PX
}

/// Markers fade out across the zoom range just before the art takes over, so
/// the handover is a crossfade rather than a pop.
fn marker_alpha(zoom: f32) -> f32 {
    ((MARKER_FADE_END - zoom) / (MARKER_FADE_END - MARKER_FADE_START)).clamp(0.0, 1.0)
}

// ------------------------------------------------------------------ overlay

fn overlay_shape(
    p: Profile,
    s: &State,
    t: &Tree,
    plan: &Plan,
    auto: &[u32],
) -> Shape {
    let mut shape = Shape::new();
    let your_alloc = ui::accent();
    let imported = ui::ok();
    let highlight = Color::WHITE;

    // The shape is painted through `view_box`, so stroke widths are already
    // on-screen widths: no division by zoom.
    // Your allocated path: edges first, then node marks. Both are limited to the
    // chosen ascendancy's cluster, like every other layer, so a stale allocation of
    // another cluster never paints rings across the cluster on canvas.
    let both = |h: &u32| {
        (plan.allocated.contains(h) || auto.contains(h))
            && t.node(*h).is_some_and(|n| node_visible(t, n, plan.ascendancy))
    };
    for (a, b) in &t.edges {
        if both(a) && both(b) {
            let (na, nb) = (t.by_hash[a], t.by_hash[b]);
            shape = shape.stroke(
                vec![
                    to_ref(p, t.nodes[na].x, t.nodes[na].y),
                    to_ref(p, t.nodes[nb].x, t.nodes[nb].y),
                ],
                2.0,
                your_alloc.alpha(0.95),
            );
        }
    }

    for &hash in &plan.allocated {
        let Some(n) = t.node(hash) else { continue };
        if !node_visible(t, n, plan.ascendancy) {
            continue;
        }
        let pt = to_ref(p, n.x, n.y);
        let r = (art_box(p, n.kind) / 2.0).max(1.0) * 1.2;
        shape = shape.stroke(circle(pt[0], pt[1], r, 14), 1.6, your_alloc);
    }

    // An imported PoB build, when one is on screen.
    for &hash in &s.build_allocated {
        if plan.allocated.contains(&hash) {
            continue;
        }
        let Some(n) = t.node(hash) else { continue };
        if !node_visible(t, n, plan.ascendancy) {
            continue;
        }
        let pt = to_ref(p, n.x, n.y);
        let r = (art_box(p, n.kind) / 2.0).max(1.0) * 1.45;
        shape = shape.stroke(circle(pt[0], pt[1], r, 14), 1.5, imported);
    }

    // Search matches, then hover, then the selection, on top.
    for hash in search_matches(s, t) {
        let Some(n) = t.node(hash) else { continue };
        let pt = to_ref(p, n.x, n.y);
        let r = (art_box(p, n.kind) / 2.0).max(1.2) * 1.7;
        shape = shape.stroke(circle(pt[0], pt[1], r, 14), 1.3, your_alloc.alpha(0.7));
    }
    if let Some(n) = s
        .tree_hover
        .and_then(|h| t.node(h))
        .filter(|n| node_visible(t, n, plan.ascendancy))
    {
        let pt = to_ref(p, n.x, n.y);
        let r = (art_box(p, n.kind) / 2.0).max(1.4) * 1.4;
        shape = shape.stroke(circle(pt[0], pt[1], r, 14), 1.5, highlight.alpha(0.85));
    }
    if let Some(n) = s
        .tree_selected
        .and_then(|h| t.node(h))
        .filter(|n| node_visible(t, n, plan.ascendancy))
    {
        let pt = to_ref(p, n.x, n.y);
        let r = (art_box(p, n.kind) / 2.0).max(1.6) * 1.7;
        shape = shape.stroke(circle(pt[0], pt[1], r, 14), 2.0, highlight);
    }
    shape
}

fn search_matches(s: &State, t: &Tree) -> Vec<u32> {
    if s.tree_search.text.trim().is_empty() {
        return Vec::new();
    }
    let asc = crate::tree::plan_snapshot().ascendancy;
    t.search(&s.tree_search.text, 60)
        .into_iter()
        .filter(|&hash| t.node(hash).is_some_and(|n| node_visible(t, n, asc)))
        .take(40)
        .collect()
}

// ---------------------------------------------------------------- the sprites

/// Whether the sprite layer draws this node at all.
///
/// Starts and sockets are **frame-only** nodes — the snapshot carries
/// `icon: null` for them (33 nodes), because their frame *is* the art. The
/// first version of this filter demanded an icon and silently dropped every
/// ascendancy start, leaving the cluster entry bare.
fn sprite_eligible(n: &Node) -> bool {
    // Class starts keep their overview ring only: the game draws a large
    // medallion wheel there, with no small node frame to show.
    if n.kind == NodeKind::Start && n.branch.is_none() {
        return false;
    }
    // Sockets without an icon are frame-only art too: the snapshot carries
    // `icon: null` for five of the seventeen, and their frame is what the game draws.
    !n.icon_key.is_empty() || matches!(n.kind, NodeKind::Start | NodeKind::Socket)
}

/// Sprite elements for the visible nodes, once zoomed in: frame by state,
/// icon on top. Capped, culled to the canvas, inert to the pointer.
fn node_sprites(p: Profile, s: &State, t: &Tree, plan: &Plan, auto: &[u32], zoom: f32) -> Vec<El> {
    let k = zoom;
    if k * art_box(p, NodeKind::Small) < SPRITE_MIN_PX {
        return Vec::new();
    }
    let (left_main, left_asc) = t.points_left(plan);
    let (cw, ch) = p.canvas();
    // The reference-space rectangle currently on screen.
    let vis = (
        -s.tree_pan.0 / k,
        -s.tree_pan.1 / k,
        (cw - s.tree_pan.0) / k,
        (ch - s.tree_pan.1) / k,
    );
    let margin = art_box(p, NodeKind::Keystone);
    let mut out = Vec::new();
    let mut count = 0usize;
    for n in &t.nodes {
        if count >= SPRITE_CAP {
            break;
        }
        if !sprite_eligible(n) || !node_visible(t, n, plan.ascendancy) {
            continue;
        }
        if art_box(p, n.kind) * k < SPRITE_MIN_PX {
            continue;
        }
        let pt = to_ref(p, n.x, n.y);
        if pt[0] < vis.0 - margin
            || pt[0] > vis.2 + margin
            || pt[1] < vis.1 - margin
            || pt[1] > vis.3 + margin
        {
            continue;
        }
        let branch = n.branch.is_some();
        let state = if plan.allocated.contains(&n.hash) || auto.contains(&n.hash) {
            FrameState::Allocated
        } else if t
            .can_allocate(&plan.allocated, plan.class, plan.ascendancy, n.hash, left_main, left_asc)
            .is_ok()
        {
            FrameState::Can
        } else {
            FrameState::Off
        };

        // Procedural geometric node fallback when no sprite frame is bundled.
        let box_ref = art_box(p, n.kind);
        if let Some(frame) = art::frame(frame_name(n.kind, branch, state)) {
            out.push(
                el()
                    .key(format!("nf-{}", n.hash))
                    .size(box_ref, box_ref)
                    .absolute(pt[0] - box_ref / 2.0, pt[1] - box_ref / 2.0)
                    .opacity(if state == FrameState::Off { 0.9 } else { 1.0 })
                    .pixels(frame),
            );
            let ratio = box_ref / frame_source(n.kind, branch);
            let (iw, ih) = (n.icon_w * ratio, n.icon_h * ratio);
            if !matches!(n.kind, NodeKind::Socket | NodeKind::Start) {
                if let Some(icon) = art::icon(&n.icon_key) {
                    out.push(
                        el()
                            .key(format!("ni-{}", n.hash))
                            .size(iw, ih)
                            .absolute(pt[0] - iw / 2.0, pt[1] - ih / 2.0)
                            .opacity(if state == FrameState::Off { 0.6 } else { 1.0 })
                            .pixels(icon),
                    );
                }
            }
        }
        count += 1;
    }
    if out.is_empty() && count > 0 {
        let shape = procedural_nodes_shape(p, s, t, plan, auto, k);
        out.push(
            canvas(shape)
                .key("tree-procedural-nodes")
                .size(cw, ch)
                .absolute(0.0, 0.0)
                .inert(),
        );
    }
    out
}

/// Vector fallback for zoomed-in nodes when sprite sheets are absent: crisp
/// circles and diamonds per [`NodeKind`] and allocation state.
fn procedural_nodes_shape(
    p: Profile,
    s: &State,
    t: &Tree,
    plan: &Plan,
    auto: &[u32],
    zoom: f32,
) -> Shape {
    let k = zoom;
    let mut shape = Shape::new();
    if k * art_box(p, NodeKind::Small) < SPRITE_MIN_PX {
        return shape;
    }
    let (left_main, left_asc) = t.points_left(plan);
    let (cw, ch) = p.canvas();
    let vis = (
        -s.tree_pan.0 / k,
        -s.tree_pan.1 / k,
        (cw - s.tree_pan.0) / k,
        (ch - s.tree_pan.1) / k,
    );
    let margin = art_box(p, NodeKind::Keystone);
    let mut count = 0usize;
    for n in &t.nodes {
        if count >= SPRITE_CAP {
            break;
        }
        if !sprite_eligible(n) || !node_visible(t, n, plan.ascendancy) {
            continue;
        }
        if art_box(p, n.kind) * k < SPRITE_MIN_PX {
            continue;
        }
        let pt = to_ref(p, n.x, n.y);
        if pt[0] < vis.0 - margin
            || pt[0] > vis.2 + margin
            || pt[1] < vis.1 - margin
            || pt[1] > vis.3 + margin
        {
            continue;
        }
        let state = if plan.allocated.contains(&n.hash) || auto.contains(&n.hash) {
            FrameState::Allocated
        } else if t
            .can_allocate(&plan.allocated, plan.class, plan.ascendancy, n.hash, left_main, left_asc)
            .is_ok()
        {
            FrameState::Can
        } else {
            FrameState::Off
        };
        let (fill_col, rim_col, core_col) = match state {
            FrameState::Allocated => (ui::bg(), ui::accent(), Some(ui::accent().alpha(0.88))),
            FrameState::Can => (ui::raised(), ui::accent_soft().alpha(0.85), Some(ui::accent_soft().alpha(0.35))),
            FrameState::Off => (ui::sunken(), ui::text_muted().alpha(0.55), None),
        };
        let box_ref = art_box(p, n.kind);
        let sw = (box_ref * 0.08).max(0.12);
        match n.kind {
            NodeKind::Small => {
                let r = box_ref * 0.30;
                shape = shape.fill(circle(pt[0], pt[1], r, 16), fill_col);
                shape = shape.stroke(circle(pt[0], pt[1], r, 16), sw, rim_col);
                if let Some(core) = core_col {
                    shape = shape.fill(circle(pt[0], pt[1], r * 0.48, 12), core);
                }
            }
            NodeKind::Notable => {
                let r = box_ref * 0.36;
                shape = shape.fill(circle(pt[0], pt[1], r, 20), fill_col);
                shape = shape.stroke(circle(pt[0], pt[1], r, 20), sw * 1.1, rim_col);
                shape = shape.stroke(circle(pt[0], pt[1], r * 0.68, 16), sw * 0.65, rim_col.alpha(0.65));
                if let Some(core) = core_col {
                    shape = shape.fill(diamond(pt[0], pt[1], r * 0.38), core);
                }
            }
            NodeKind::Keystone => {
                let r = box_ref * 0.40;
                shape = shape.fill(circle(pt[0], pt[1], r, 24), fill_col);
                shape = shape.stroke(circle(pt[0], pt[1], r, 24), sw * 1.15, rim_col);
                shape = shape.stroke(diamond(pt[0], pt[1], r * 0.72), sw * 0.75, rim_col.alpha(0.8));
                if let Some(core) = core_col {
                    shape = shape.fill(diamond(pt[0], pt[1], r * 0.40), core);
                }
            }
            NodeKind::Socket => {
                let r = box_ref * 0.35;
                shape = shape.fill(diamond(pt[0], pt[1], r), fill_col);
                shape = shape.stroke(diamond(pt[0], pt[1], r), sw, rim_col);
                if let Some(core) = core_col {
                    shape = shape.fill(circle(pt[0], pt[1], r * 0.42, 12), core);
                }
            }
            NodeKind::Start => {
                let r = box_ref * 0.38;
                shape = shape.fill(circle(pt[0], pt[1], r, 20), fill_col);
                shape = shape.stroke(circle(pt[0], pt[1], r, 20), sw * 1.1, rim_col);
                shape = shape.stroke(circle(pt[0], pt[1], r * 0.64, 16), sw * 0.75, rim_col);
            }
        }
        count += 1;
    }
    shape
}

// ---------------------------------------------------------------- inspector

fn inspector(s: &State, t: &Tree, p: Profile, plan: &Plan, auto: &[u32]) -> El {
    // Named `body` so the `col()` constructor stays callable inside.
    let mut body = col()
        .key("inspector")
        .w(p.inspector_w())
        .min_h(0.0)
        .gap(8.0)
        .py(2.0);
    match s.tree_selected.and_then(|h| t.node(h)) {
        Some(n) => {
            let branch_name = n
                .branch
                .and_then(|b| t.ascendancies.get(b as usize))
                .map(|a| a.name.clone());
            // What this class (or ascendancy) actually gets, not the base text.
            let (node_name, node_stats) = t.view(n, plan.class, plan.ascendancy);
            body = body
                .child(
                    text(node_name.to_string())
                        .font(ui::TITLE)
                        .color(ui::text_primary())
                        .wrap(),
                )
                .child(
                    text(format!(
                        "{}{}",
                        n.kind.label(),
                        branch_name.map_or_else(String::new, |b| format!(" · {b}")),
                    ))
                    .font(ui::MICRO)
                    .color(ui::accent_soft()),
                )
                .child(ui::rule());
            for stat in node_stats {
                body = body.child(
                    text(stat.clone())
                        .font(ui::BODY)
                        .color(ui::text_secondary())
                        .wrap(),
                );
            }
            if !n.options.is_empty() {
                body = body
                    .child(text("Picks one of:").font(ui::MICRO).color(ui::text_muted()))
                    .child(
                        text(
                            n.options
                                .iter()
                                .map(|o| o.stat.as_str())
                                .collect::<Vec<_>>()
                                .join("\n"),
                        )
                        .font(ui::BODY)
                        .color(ui::text_secondary())
                        .wrap(),
                    );
            }
            if let Some(recipe) = &n.recipe {
                body = body.child(
                    text(format!("Anoint: {}", prettify_recipe(recipe)))
                        .font(ui::CAPTION)
                        .color(ui::text_muted())
                        .wrap(),
                );
            }
            if let Some(unlock) = &n.unlock {
                body =
                    body.child(text(unlock.clone()).font(ui::CAPTION).color(ui::text_muted()).wrap());
            }
            if let Some(points) = n.grants {
                body = body.child(
                    text(format!("Grants +{points} passive point"))
                        .font(ui::CAPTION)
                        .color(ui::ok()),
                );
            }
            body = body.child(inspector_actions(s, t, p, plan, auto, n.hash));
        }
        None => {
            if let Some(c) = t.classes.get(plan.class) {
                let mut head = row().gap(10.0).items_center();
                if let Some(px) = art::portrait(&format!("class:{}", c.name)) {
                    head = head.child(el().size(48.0, 48.0).radius(24.0).pixels(px));
                }
                head = head.child(
                    col().gap(2.0).child(
                        text(c.name.clone()).font(ui::TITLE).color(ui::text_primary()),
                    ),
                );
                body = body
                    .child(head)
                    .child(
                        text(format!(
                            "Start attributes: {} str · {} dex · {} int",
                            c.str_ as u32, c.dex as u32, c.int as u32
                        ))
                        .font(ui::CAPTION)
                        .color(ui::text_muted()),
                    );
                if let Some(a) = plan.ascendancy.and_then(|i| t.ascendancies.get(i)) {
                    let mut arow = row().gap(10.0).items_center();
                    if let Some(px) = art::portrait(&format!("asc:{}", a.id)) {
                        arow = arow.child(el().size(32.0, 32.0).radius(16.0).pixels(px));
                    }
                    arow = arow
                        .child(text(a.name.clone()).font(ui::HEADING).color(ui::accent_soft()));
                    body = body.child(arow);
                }
            }
            body = body.child(ui::rule()).child(budget_table(t));
            body = body.child(legend());
        }
    }
    body
}

#[allow(clippy::too_many_arguments)]
fn inspector_actions(
    _s: &State,
    t: &Tree,
    p: Profile,
    plan: &Plan,
    auto: &[u32],
    hash: u32,
) -> El {
    let allocated = plan.allocated.contains(&hash);
    let (left_main, left_asc) = t.points_left(plan);
    let (label, colour) = if allocated {
        ("Refund this passive", ui::warn())
    } else {
        ("Allocate this passive", ui::accent())
    };
    let reason = if allocated {
        if t.can_refund(&plan.allocated, auto, hash) {
            None
        } else {
            Some("it would detach other allocated passives".to_string())
        }
    } else {
        t.can_allocate(&plan.allocated, plan.class, plan.ascendancy, hash, left_main, left_asc)
            .err()
            .map(|e| e.message().to_string())
    };
    let mut column = col().gap(6.0);
    if let Some(r) = &reason {
        column = column.child(text(format!("Unavailable: {r}")).font(ui::CAPTION).color(ui::warn()));
    }
    column = column
        .child(
            action_button(label, colour).on_press(move |s: &mut State| toggle_allocation(s)),
        )
        .child(
            action_button("Centre on this passive", ui::text_secondary())
                .on_press(move |s: &mut State| center_on(p, s, hash)),
        );
    column
}

/// A small labelled button, in the app's control style.
fn action_button(label: impl Into<String>, colour: Color) -> El {
    let label = label.into();
    el()
        .h(28.0)
        .px(10.0)
        .center_y()
        .radius(7.0)
        .fill(ui::raised())
        .border(1.0, ui::line(0.09))
        .hit()
        .cursor(Cursor::Pointer)
        .hover(ui::line(0.05))
        .press(ui::line(0.08))
        .press_scale(0.97)
        .child(text(label).font(ui::LABEL).color(colour))
}

/// The real point budget, as the snapshot states it.
fn budget_table(t: &Tree) -> El {
    let b = &t.budget;
    let rows = [
        ("Character levels 2–100", b.levels),
        ("Campaign quest rewards", b.quests),
        ("Olroth's Boon (optional)", b.boon),
        ("Martyr of the First Edict (optional)", b.martyr),
    ];
    let mut column = col().gap(5.0).child(ui::eyebrow("Point budget"));
    for (label, points) in rows {
        column = column.child(
            row()
                .w_full()
                .items_center()
                .justify_between()
                .child(text(label).font(ui::BODY).color(ui::text_secondary()))
                .child(text(format!("+{points}")).font(ui::NUMBER).color(ui::text_secondary())),
        );
    }
    column = column.child(
        row()
            .w_full()
            .items_center()
            .justify_between()
            .help(format!(
                "Weapon-set passives add {} more points that this planner does not model.",
                b.quests_weapon_set + b.boon_weapon_set
            ))
            .child(text("Ascendancy trials").font(ui::BODY).color(ui::text_secondary()))
            .child(
                text(format!("+{}", b.ascendancy))
                    .font(ui::NUMBER)
                    .color(ui::text_secondary()),
            ),
    );
    column
}

fn legend() -> El {
    let item = |tone: rune::Color, label: &'static str| {
        row()
            .w_full()
            .items_center()
            .gap(8.0)
            .child(el().size(6.0, 6.0).radius(3.0).fill(tone))
            .child(
                text(label)
                    .font(ui::META)
                    .color(ui::text_muted())
                    .truncate_fade()
                    .grow(1.0)
                    .min_w(0.0),
            )
    };
    col()
        .w_full()
        .gap(6.0)
        .pt(2.0)
        .child(ui::eyebrow("Legend"))
        .child(item(ui::accent(), "Allocated by your plan"))
        .child(item(ui::ok(), "From an imported build"))
        .child(item(ui::text_secondary(), "Hovered"))
        .child(item(rune::Color::WHITE, "Selected"))
}

fn prettify_recipe(recipe: &[String]) -> String {
    recipe
        .iter()
        .map(|key| {
            // The tree names ingredients by their item (`DilutedLiquidGreed`); the
            // Liquids page owns the one table that maps those to emotions, so ask it
            // instead of stripping prefixes here (the prefixes are not in tree order).
            if let Some(short) = crate::instilling::liquid_key(key) {
                return short.to_string();
            }
            let mut base = key.as_str();
            for prefix in ["Potent", "Concentrated", "Diluted", "Liquid"] {
                base = base.trim_start_matches(prefix);
            }
            let mut chars = base.chars();
            chars
                .next()
                .map_or_else(String::new, |f| f.to_uppercase().collect::<String>() + chars.as_str())
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

// ----------------------------------------------------------------- controls

fn controls_col(s: &State, t: &Tree, p: Profile, plan: &Plan, auto: &[u32]) -> El {
    let mut classes = row().w_full().items_center().gap(5.0).flex_wrap();
    for (i, class) in t.classes.iter().enumerate() {
        let class_name = class.name.clone();
        classes = classes.child(
            ui::chip(class.name.clone(), plan.class == i).on_press(move |s: &mut State| {
                crate::tree::plan_with(|plan| {
                    if plan.class != i {
                        plan.class = i;
                        // One cluster is always on canvas: default to the
                        // class's first ascendancy rather than an empty centre.
                        plan.ascendancy = crate::tree::first_ascendancy(i);
                        plan.allocated.clear();
                        plan.status =
                            format!("Switched to {class_name} — allocation reset");
                    }
                });
                s.tree_selected = None;
            }),
        );
    }
    let mut ascs = row().w_full().items_center().gap(5.0).flex_wrap();
    if let Some(class) = t.classes.get(plan.class) {
        for &ai in &class.ascendancies {
            let Some(a) = t.ascendancies.get(ai as usize) else { continue };
            ascs = ascs.child(
                ui::chip(a.name.clone(), plan.ascendancy == Some(ai as usize))
                    .on_press(move |_s: &mut State| choose_ascendancy(ai as usize)),
            );
        }
    }

    let (left_main, _) = t.points_left(plan);
    let (spent_main, spent_asc) = t.spent(&plan.allocated, auto);
    let available = left_main + spent_main;

    let mut plan_row = row()
        .w_full()
        .items_center()
        .gap(10.0)
        .flex_wrap()
        .child(level_stepper(plan))
        .child(
            ui::toggle(format!("Quests +{}", t.budget.quests), plan.quests).on_press(|_s: &mut State| {
                crate::tree::plan_with(|plan| plan.quests = !plan.quests);
            }),
        )
        .child(
            ui::toggle("Boon +1", plan.boon).on_press(|_s: &mut State| {
                crate::tree::plan_with(|plan| plan.boon = !plan.boon);
            }),
        )
        .child(
            ui::toggle("Martyr +1", plan.martyr).on_press(|_s: &mut State| {
                crate::tree::plan_with(|plan| plan.martyr = !plan.martyr);
            }),
        )
        .child(el().grow(1.0))
        .child(
            text(if spent_main > available {
                format!("{spent_main} spent — over budget ({available})")
            } else {
                format!("{spent_main}/{available} spent")
            })
            .font(ui::NUMBER)
            .color(if spent_main > available { ui::warn() } else { ui::ok() }),
        )
        .child(
            text(format!("{}/{} ascendancy", spent_asc, t.budget.ascendancy))
                .font(ui::NUMBER)
                .color(ui::text_secondary()),
        )
        .child(
            action_button("Reset plan", ui::warn()).on_press(|s: &mut State| {
                crate::tree::plan_with(|plan| {
                    plan.allocated.clear();
                    plan.status = "Plan cleared".into();
                });
                s.tree_selected = None;
            }),
        );
    if !p.is_window() {
        plan_row = plan_row.child(
            action_button("Open in a window", ui::accent())
                .on_press(|_s: &mut State| show_tree_window()),
        );
    }

    col()
        .w_full()
        .gap(7.0)
        .px(16.0)
        .py(10.0)
        .child(classes)
        .child(ascs)
        .child(ascendancy_hint(t, plan))
        .child(plan_row)
        .child(search_row(s, t, p))
}

/// Every ascendancy's cluster occupies the same central region, so only the
/// chosen one is drawn. Say that rather than leaving an empty patch.
fn ascendancy_hint(t: &Tree, plan: &Plan) -> El {
    let has_choices = t
        .classes
        .get(plan.class)
        .is_some_and(|c| !c.ascendancies.is_empty());
    let line = match (has_choices, plan.ascendancy) {
        (true, None) => "No ascendancy chosen — its passives stay hidden, because every \
                         ascendancy is laid out in the same place.",
        (true, Some(ix)) => {
            let name = t.ascendancies.get(ix).map_or("", |a| a.name.as_str());
            return text(format!("Showing the {name} cluster only"))
                .font(ui::CAPTION)
                .color(ui::accent_soft());
        }
        (false, _) => return el().size(0.0, 0.0),
    };
    text(line)
        .font(ui::CAPTION)
        .color(ui::text_muted())
        .wrap()
}

/// A compact Level 1..100 stepper (the shared one is full-width).
fn level_stepper(plan: &Plan) -> El {
    let value = plan.level;
    row()
        .items_center()
        .gap(6.0)
        .child(text("Level").font(ui::LABEL).color(ui::text_secondary()))
        .child(
            el()
                .size(22.0, 22.0)
                .center()
                .radius(5.0)
                .fill(ui::raised())
                .border(1.0, ui::line(0.09))
                .hit()
                .cursor(Cursor::Pointer)
                .hover(ui::line(0.05))
                .press(ui::line(0.08))
                .press_scale(0.94)
                .child(
                    text("−")
                        .font(rune::tok::TextStyle::new(12.0, 500.0))
                        .color(ui::text_primary()),
                )
                .on_press(|_s: &mut State| {
                    crate::tree::plan_with(|plan| plan.level = plan.level.saturating_sub(1).max(1));
                }),
        )
        .child(text(format!("{value}")).font(ui::NUMBER).color(ui::text_primary()).w(28.0))
        .child(
            el()
                .size(22.0, 22.0)
                .center()
                .radius(5.0)
                .fill(ui::raised())
                .border(1.0, ui::line(0.09))
                .hit()
                .cursor(Cursor::Pointer)
                .hover(ui::line(0.05))
                .press(ui::line(0.08))
                .press_scale(0.94)
                .child(
                    text("+")
                        .font(rune::tok::TextStyle::new(12.0, 500.0))
                        .color(ui::text_primary()),
                )
                .on_press(|_s: &mut State| {
                    crate::tree::plan_with(|plan| plan.level = (plan.level + 1).min(100));
                }),
        )
}

fn search_row(s: &State, t: &Tree, p: Profile) -> El {
    let matches = search_matches(s, t);
    let mut chips = row().items_center().gap(5.0).flex_wrap().min_w(0.0);
    for &hash in matches.iter().take(5) {
        let Some(n) = t.node(hash) else { continue };
        let label = {
            let plan = crate::tree::plan_snapshot();
            t.view(n, plan.class, plan.ascendancy).0.to_string()
        };
        chips = chips.child(
            ui::chip(label, s.tree_selected == Some(hash)).on_press(move |s: &mut State| {
                s.tree_selected = Some(hash);
                center_on(p, s, hash);
            }),
        );
    }
    row()
        .w_full()
        .items_center()
        .gap(10.0)
        .child(text("Find").font(ui::LABEL).color(ui::text_secondary()))
        .child(
            ui::field("tree-search")
                .w(220.0)
                .child(
                    text_input(&s.tree_search, type_::LABEL)
                        .color(ui::text_primary())
                        .single_line()
                        .w_full()
                        .min_w(0.0)
                        .placeholder("Search passives", ui::text_muted())
                        .on_edit(|s: &mut State| &mut s.tree_search),
                ),
        )
        .child(
            text(format!("{} matches", matches.len()))
                .font(ui::CAPTION)
                .color(ui::text_muted()),
        )
        .child(chips)
}

fn status_row(s: &State, p: Profile, plan: &Plan, t: &Tree) -> El {
    // The window's own hint differs: its ✕ hides it, and it reopens from the
    // Tree page.
    let default_hint = if p.is_window() {
        "Close with the window's close button — it reopens from the Tree page."
    } else {
        "Drag to pan, wheel to zoom, double-click a passive to allocate it."
    };
    let node = s.tree_hover.or(s.tree_selected).and_then(|h| t.node(h));
    let pointer = node.map(|n| {
        let (name, stats) = t.view(n, plan.class, plan.ascendancy);
        format!("{} — {}", name, stats.first().map_or("", std::string::String::as_str))
    });
    let (message, tone) = if !plan.status.is_empty() {
        (plan.status.clone(), ui::accent_soft())
    } else if let Some(pointer) = pointer {
        (pointer, ui::text_secondary())
    } else {
        (default_hint.to_string(), ui::text_muted())
    };
    row()
        .w_full()
        .items_center()
        .gap(8.0)
        .px(16.0)
        .py(8.0)
        .child(ui::status_dot(!plan.status.is_empty()))
        .child(
            text(message)
                .font(ui::META)
                .color(tone)
                .truncate_fade()
                .grow(1.0)
                .min_w(0.0),
        )
}

fn choose_ascendancy(asc: usize) {
    let t = tree();
    crate::tree::plan_with(|plan| {
        if plan.ascendancy == Some(asc) {
            // One cluster is always on canvas: clicking the chip that is
            // already active does nothing, rather than emptying the centre.
            return;
        }
        plan.ascendancy = Some(asc);
        // Switching ascendancies removes the old cluster's allocations; the new
        // cluster's start is allocated for free, like the game does. Main-tree passives
        // have no branch, so they must survive the switch — dropping them here silently
        // emptied the whole plan. `in_cluster` also keeps an aliased cluster's nodes
        // (Abyssal Lich reuses the Lich cluster).
        crate::tree::prune_allocations(plan);
        plan.status = format!(
            "Ascendancy: {} — its start is allocated free",
            t.ascendancies
                .get(asc)
                .map(|a| a.name.clone())
                .unwrap_or_default()
        );
    });
}

/// Allocate or refund the selected passive, following the real rules, and
/// record what happened in the shared plan.
fn toggle_allocation(s: &mut State) {
    let Some(hash) = s.tree_selected else { return };
    let t = tree();
    crate::tree::plan_with(|plan| {
        let auto = t.auto_allocated(plan.class, plan.ascendancy);
        let name = || t.node(hash).map(|n| n.name.clone()).unwrap_or_default();
        if plan.allocated.contains(&hash) {
            if t.can_refund(&plan.allocated, &auto, hash) {
                plan.allocated.remove(&hash);
                plan.status = format!("Refunded {}", name());
            } else {
                plan.status = "Refund refused: it would detach other allocated passives".into();
            }
            return;
        }
        let (left_main, left_asc) = t.points_left(plan);
        match t.can_allocate(&plan.allocated, plan.class, plan.ascendancy, hash, left_main, left_asc)
        {
            Ok(()) => {
                plan.allocated.insert(hash);
                plan.status = format!("Allocated {}", name());
            }
            Err(e) => plan.status = format!("Unavailable: {}", e.message()),
        }
    });
}

// --------------------------------------------------------------------- tests

#[cfg(test)]
mod tests {
    use super::*;

    fn shape_ops(shape: &Shape) -> (usize, usize) {
        let debug = format!("{shape:?}");
        (
            debug.matches("Fill {").count(),
            debug.matches("Stroke {").count(),
        )
    }

    #[test]
    fn the_geometry_covers_every_link_and_node_once_at_both_profiles() {
        let t = tree();
        for p in [Profile::Embedded, Profile::Window] {
            let (fills, strokes) = shape_ops(shape_for(p, None, ShapeKind::Links));
            assert_eq!(fills, 0, "links carry no fills at {p:?}");
            let (mf, ms) = shape_ops(shape_for(p, None, ShapeKind::Markers));
            assert_eq!(mf + ms, t.nodes.iter().filter(|n| n.branch.is_none()).count(),
                "one marker per main-tree node at {p:?}");
            assert!(fills + strokes + mf + ms < 12_000);
        }
    }

    #[test]
    fn only_the_chosen_ascendancy_cluster_is_drawn() {
        if !crate::features::TREE {
            return;
        }
        let t = tree();
        let p = Profile::Embedded;
        // Nothing chosen: the main tree alone, no ascendancy nodes at all.
        let (mf, ms) = shape_ops(shape_for(p, None, ShapeKind::Markers));
        let main = t.nodes.iter().filter(|n| n.branch.is_none()).count();
        assert_eq!(mf + ms, main, "main tree only (starts are rings, not fills)");

        // Infernalist chosen: exactly that cluster is added.
        let witch1 = t.ascendancies.iter().position(|a| a.name == "Infernalist").unwrap();
        let (mf, ms) = shape_ops(shape_for(p, Some(witch1), ShapeKind::Markers));
        let cluster = t.nodes.iter().filter(|n| n.branch == Some(witch1 as u16)).count();
        assert_eq!(mf + ms, main + cluster, "exactly one cluster on canvas");

        // And the visibility rule agrees node by node.
        let visible = |n: &Node| node_visible(t, n, Some(witch1));
        assert!(t.nodes.iter().filter(|n| visible(n)).all(|n| n.branch.is_none()
            || n.branch == Some(witch1 as u16)));
        let hidden = t.nodes.iter().filter(|n| !visible(n)).count();
        assert_eq!(hidden, 431 - cluster, "every other ascendancy node is hidden");
    }

    #[test]
    fn the_shape_cache_answers_per_ascendancy() {
        let p = Profile::Embedded;
        let a = shape_for(p, None, ShapeKind::Markers);
        let b = shape_for(p, Some(1), ShapeKind::Markers);
        assert!(!std::ptr::eq(a, b), "each selection has its own geometry");
        // Repeated asks are the cached shape, not a rebuild.
        assert!(std::ptr::eq(a, shape_for(p, None, ShapeKind::Markers)));
    }

    #[test]
    fn the_default_plan_fills_the_centre_with_its_cluster() {
        if !crate::features::TREE {
            return;
        }
        let t = tree();
        let plan = crate::tree::plan_snapshot();
        let asc = plan.ascendancy.expect("an ascendancy is always selected");
        let cluster = t.nodes.iter().filter(|n| n.branch == Some(asc as u16)).count();
        assert!(cluster > 0, "the selected cluster has nodes");
        let (mf, ms) = shape_ops(shape_for(Profile::Embedded, Some(asc), ShapeKind::Markers));
        let main = t.nodes.iter().filter(|n| n.branch.is_none()).count();
        assert_eq!(mf + ms, main + cluster, "the default view draws the cluster");
    }

    #[test]
    fn a_hidden_cluster_cannot_be_hovered_through_the_one_on_top() {
        if !crate::features::TREE {
            return;
        }
        let t = tree();
        // A node of an unchosen ascendancy, and the same point with the
        // ascendancy chosen: hidden means unreachable, chosen means hit.
        let witch1 = t.ascendancies.iter().position(|a| a.name == "Infernalist").unwrap();
        let other = t
            .nodes
            .iter()
            .find(|n| n.branch.is_some_and(|b| b as usize != witch1))
            .unwrap();
        let nearest = |a: Option<usize>| {
            t.nearest_if(other.x, other.y, 300.0, |n| node_visible(t, n, a))
        };
        let own = other.branch.map(|b| b as usize);
        assert_ne!(nearest(own), None, "own cluster hits");
        assert_ne!(nearest(Some(witch1)), Some(other.hash), "not through a hidden cluster");
        assert!(nearest(None) != Some(other.hash));
    }

    #[test]
    fn markers_hand_over_to_the_art_instead_of_ballooning() {
        if !crate::features::TREE {
            return;
        }
        // The regression this guards: markers were drawn at every zoom, so at
        // the zoom where the node art is legible they had grown into large
        // polygons sitting on top of it (the screenshots at ~12×).
        let p = Profile::Embedded;
        assert_eq!(marker_alpha(1.0), 1.0, "markers own the overview");
        assert_eq!(marker_alpha(MARKER_FADE_END), 0.0, "gone once art carries it");
        assert!(!sprites_visible(p, 1.0), "no art at the overview zoom");
        // Every zoom where a marker would read as a blob (>= 8 screen px)
        // has already dropped it, and the art is there instead.
        let small_box = art_box(p, NodeKind::Small);
        for zoom in [8.0_f32, 10.0, 12.0, 20.0, ZOOM_MAX] {
            assert_eq!(marker_alpha(zoom), 0.0, "markers still drawn at {zoom}x");
            assert!(sprites_visible(p, zoom), "art must be on at {zoom}x");
        }
        let blob_zoom = 8.0 / small_box;
        assert!(MARKER_FADE_END < blob_zoom, "handover finishes before markers read as shapes");
        // And the crossfade is a real overlap, not a pop.
        assert!(marker_alpha(SPRITE_MIN_PX / small_box) > 0.0);
    }

    #[test]
    fn the_whole_tree_fits_the_canvas_at_zoom_one_at_both_profiles() {
        for p in [Profile::Embedded, Profile::Window] {
            let (cw, ch) = p.canvas();
            for n in tree().nodes.iter() {
                let pt = to_ref(p, n.x, n.y);
                assert!(
                    pt[0] >= -1.0 && pt[0] <= cw + 1.0 && pt[1] >= -1.0 && pt[1] <= ch + 1.0,
                    "{} lands at {:?}, outside the {:?} canvas",
                    n.name,
                    pt,
                    p
                );
            }
        }
    }

    #[test]
    fn pan_clamping_keeps_the_tree_on_screen() {
        for p in [Profile::Embedded, Profile::Window] {
            let (cw, _ch) = p.canvas();
            // Zoomed in, the pan is bounded so the tree still covers the canvas.
            let pt = clamp_pan(p, (-90_000.0, 90_000.0), 4.0);
            assert_eq!(pt.0, cw * (1.0 - 4.0));
            assert_eq!(pt.1, 0.0);
            // At zoom 1 the only valid pan is the origin.
            assert_eq!(clamp_pan(p, (50.0, -50.0), 1.0), (0.0, 0.0));
        }
    }

    #[test]
    fn a_pointer_hits_the_node_under_it() {
        if !crate::features::TREE {
            return;
        }
        let p = Profile::Embedded;
        let t = tree();
        let zealot = t.nodes.iter().find(|n| n.name == "Zealot's Oath").unwrap();
        let r = to_ref(p, zealot.x, zealot.y);
        let (x, y) = to_tree(p, r[0], r[1]);
        assert_eq!(t.nearest(x, y, 900.0 / 8.0), Some(zealot.hash));
    }

    #[test]
    fn zooming_anchors_the_point_under_the_pointer() {
        let p = Profile::Window;
        let mut state_pan = (37.0, -19.0);
        let k = 2.0f32;
        let (rx, ry) = (140.0, 90.0);
        let (ax, ay) = (rx * k + state_pan.0, ry * k + state_pan.1);
        let new_k = 4.0;
        state_pan = ((ax - new_k * rx).clamp(p.canvas().0 * (1.0 - new_k), 0.0), (ay - new_k * ry).clamp(p.canvas().1 * (1.0 - new_k), 0.0));
        assert!((rx * new_k + state_pan.0 - ax).abs() < 0.01);
        assert!((ry * new_k + state_pan.1 - ay).abs() < 0.01);
    }

    #[test]
    fn wheel_up_zooms_in() {
        // A wheel-up notch reports a positive dy on Windows; positive must
        // mean zoom in. The first shipped version had this backwards, which
        // is exactly how it felt to use.
        assert!(wheel_factor(30.0) > 1.0, "wheel up zooms in");
        assert!(wheel_factor(-30.0) < 1.0, "wheel down zooms out");
        assert!((wheel_factor(0.0) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn a_drag_moves_the_tree_exactly_with_the_pointer() {
        // The drag handler's rule: remember the pan at Down, then set it
        // absolutely from the cumulative delta. Adding per event instead
        // compounded the running total and flew away.
        let p = Profile::Embedded;
        // A valid zoom-4 pan: the tree covers the canvas, so pan stays in
        // `canvas*(1-zoom) .. 0`.
        let pan_at_press = (-100.0, -50.0);
        // Cumulative deltas across a drag: 5, then 12, then 30 total.
        for (dx, dy) in [(5.0, 3.0), (12.0, 9.0), (30.0, 20.0)] {
            let pan = clamp_pan(p, (pan_at_press.0 + dx, pan_at_press.1 + dy), 4.0);
            assert_eq!(pan, (pan_at_press.0 + dx, pan_at_press.1 + dy));
        }
        // The total pan equals press-pan plus the pointer's whole travel,
        // not the sum of every intermediate total.
        let final_pan = clamp_pan(p, (pan_at_press.0 + 30.0, pan_at_press.1 + 20.0), 4.0);
        assert_eq!(final_pan, (-70.0, -30.0));
    }

    #[test]
    fn the_overlay_draws_only_user_state() {
        // The regression this guards: the overlay once ringed the class and
        // ascendancy starts unconditionally, at a fixed reference radius. At
        // cluster zoom — where the marker layer has faded — those were the
        // only marks on the starts: two large gold circles floating over the
        // cluster's entry, reading as stray art. With nothing allocated,
        // hovered, selected, searched or imported, nothing may draw.
        let t = tree();
        let plan = crate::tree::Plan::default();
        let auto = t.auto_allocated(plan.class, plan.ascendancy);
        let state = crate::main_test_support::state();
        let overlay = overlay_shape(Profile::Embedded, &state, t, &plan, &auto);
        assert!(overlay.is_empty(), "an idle plan draws no overlay: {overlay:?}");
    }

    #[test]
    fn allocations_of_a_hidden_cluster_do_not_draw() {
        if !crate::features::TREE {
            return;
        }
        // A previous ascendancy leaves its passives in the plan; the cluster is off
        // canvas, so the allocated rings must be too (they were the only layer without
        // the visibility filter, which painted another cluster's path over this one).
        let t = tree();
        let witch = t.classes.iter().position(|c| c.name == "Witch").unwrap();
        let infernalist = t.ascendancies.iter().position(|a| a.name == "Infernalist").unwrap();
        let blood_mage = t.ascendancies.iter().position(|a| a.name == "Blood Mage").unwrap();
        let hidden = t
            .nodes
            .iter()
            .find(|n| n.branch == Some(infernalist as u16) && !t.in_cluster(n, blood_mage))
            .expect("an Infernalist passive outside the Blood Mage cluster");
        let plan = crate::tree::Plan {
            class: witch,
            ascendancy: Some(blood_mage),
            allocated: [hidden.hash].into_iter().collect(),
            ..crate::tree::Plan::default()
        };
        let auto = t.auto_allocated(plan.class, plan.ascendancy);
        let state = crate::main_test_support::state();
        let overlay = overlay_shape(Profile::Embedded, &state, t, &plan, &auto);
        assert!(
            overlay.is_empty(),
            "a hidden cluster's allocation draws no rings: {overlay:?}"
        );
    }

    #[test]
    fn the_ascendancy_start_is_eligible_for_sprites() {
        if !crate::features::TREE {
            return;
        }
        // The regression this guards: starts carry `icon: null` (their frame
        // is the art), and the old filter demanded an icon — so every
        // ascendancy start was silently dropped from the sprite layer.
        let t = tree();
        let start = t
            .node(t.ascendancies.iter().find(|a| a.name == "Infernalist").unwrap().start)
            .unwrap();
        assert_eq!(start.kind, NodeKind::Start);
        assert!(start.branch.is_some(), "an ascendancy start belongs to its cluster");
        assert!(start.icon_key.is_empty(), "the snapshot carries no icon for starts");
        assert!(sprite_eligible(start), "a frame-only start still draws");

        // Class starts stay ring-only, and ordinary nodes are unchanged.
        let class_start = t
            .node(t.classes.iter().find(|c| c.name == "Witch").unwrap().start)
            .unwrap();
        assert!(!sprite_eligible(class_start), "the class start draws no sprite");
        let small = t
            .nodes
            .iter()
            .find(|n| n.kind == NodeKind::Small && !n.icon_key.is_empty())
            .unwrap();
        assert!(sprite_eligible(small));
    }

    #[test]
    fn procedural_nodes_fallback_renders_when_atlas_is_absent() {
        if !crate::features::TREE {
            return;
        }
        assert!(art::frame("AscendancyStartNode").is_none());
        assert_eq!(frame_name(NodeKind::Start, true, FrameState::Off), "AscendancyStartNode");
        assert_eq!(frame_name(NodeKind::Start, true, FrameState::Allocated), "AscendancyStartNode");
        // The class start keeps its overview ring and no extra detail at reading zoom.
        assert_eq!(frame_name(NodeKind::Start, false, FrameState::Off), "");

        let t = tree();
        let plan = crate::tree::plan_snapshot();
        let auto = t.auto_allocated(plan.class, plan.ascendancy);
        let mut state = crate::main_test_support::state();
        let p = Profile::Embedded;
        let zoom = 12.0;
        assert!(sprites_visible(p, zoom), "zoom reaches sprite/procedural threshold");
        state.tree_pan = pan_for_tree_point(p, 0.0, 0.0, zoom);
        let shape = procedural_nodes_shape(p, &state, t, &plan, &auto, zoom);
        assert!(!shape.is_empty(), "zoomed procedural fallback draws node geometry");
        assert!(
            !node_sprites(p, &state, t, &plan, &auto, zoom).is_empty(),
            "node_sprites emits the procedural canvas layer when atlas is absent"
        );
        let backdrop = procedural_backdrop_shape(p.canvas().0, p.canvas().1);
        assert!(!backdrop.is_empty(), "procedural backdrop draws geometry");
    }

    #[test]
    fn frame_names_exist_for_every_kind_and_state() {
        for kind in [NodeKind::Small, NodeKind::Notable, NodeKind::Keystone, NodeKind::Socket] {
            for branch in [false, true] {
                for state in [FrameState::Allocated, FrameState::Can, FrameState::Off] {
                    let name = frame_name(kind, branch, state);
                    assert!(!name.is_empty(), "missing frame name for kind/state");
                }
            }
        }
    }

    #[test]
    fn focus_node_by_name_selects_notable_and_opens_tree() {
        if !crate::features::TREE {
            return;
        }
        let mut state = crate::main_test_support::state();
        assert!(focus_node_by_name(&mut state, "Zealot's Oath"));
        assert!(state.tree_selected.is_some());
        if crate::features::TREE {
            assert_eq!(state.page(), crate::app::Page::Tree);
        } else {
            assert_eq!(state.page(), crate::app::Page::Campaign);
        }
        assert!(!focus_node_by_name(&mut state, "DefinitelyNotAPassiveName12345"));
    }
}
