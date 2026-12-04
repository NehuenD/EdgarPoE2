//! The passive tree model, planner, and allocation rules.
//!
//! Tree-based features are currently gated off pending a clear data license for
//! a passive tree snapshot, so [`tree()`] returns an empty [`Tree`] at runtime.
//!
//! Node positions are tree units (the tree spans roughly ±12,600); the viewer
//! maps them into its canvas and draws nodes and backdrops procedurally with
//! vector geometry.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};

use serde::de::Error as _;
use serde::Deserialize;

/// On-screen art sizes the reference editor draws each node kind at, in
/// "art pixels": the frame sprite for a kind is scaled to this size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeKind {
    Small,
    Notable,
    Keystone,
    Start,
    Socket,
}

impl NodeKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Small => "small passive",
            Self::Notable => "notable",
            Self::Keystone => "keystone",
            Self::Start => "start",
            Self::Socket => "jewel socket",
        }
    }
}

/// One attribute node's pick (+5 Strength / Dexterity / Intelligence), stored
/// as its stat line.
#[derive(Debug, Clone)]
pub struct NodeOption {
    pub stat: String,
}

#[derive(Debug, Clone)]
pub struct Node {
    pub hash: u32,
    pub name: String,
    pub kind: NodeKind,
    pub x: f32,
    pub y: f32,
    pub stats: Vec<String>,
    /// `Some(i)` — the node lives in ascendancy `i`'s cluster.
    pub branch: Option<u16>,
    /// The liquid-emotion anoint recipe, when this passive can be anointed.
    pub recipe: Option<Vec<String>>,
    /// Atlas key (`sheet|x|y|w|h`) of the node's icon art.
    pub icon_key: String,
    /// Source pixel size of that icon in the sheet.
    pub icon_w: f32,
    pub icon_h: f32,
    /// Attribute picks for `Attribute` nodes.
    pub options: Vec<NodeOption>,
    /// Unlock condition (0.5's gated passives), kept as raw JSON for display.
    pub unlock: Option<String>,
    /// A rare node that grants a passive point itself.
    pub grants: Option<u32>,
    /// Class- or ascendancy-specific replacement text, keyed by class id (`Witch`) or
    /// ascendancy id (`Witch3b`). 72 passives mean something different to one class.
    pub variants: HashMap<String, Variant>,
}

/// The text one class or ascendancy sees for a passive, when it differs.
#[derive(Debug, Clone, Default)]
pub struct Variant {
    pub name: String,
    pub stats: Vec<String>,
}
#[derive(Debug, Clone)]
pub struct ClassInfo {
    pub name: String,
    pub start: u32,
    pub str_: f32,
    pub dex: f32,
    pub int: f32,
    /// Indices into `Tree::ascendancies`.
    pub ascendancies: Vec<u16>,
}

#[derive(Debug, Clone)]
pub struct AscendancyInfo {
    pub id: String,
    pub name: String,
    /// Index into `Tree::classes`; asserted by the wiring tests.
    pub class: u16,
    pub start: u32,
}

/// The real point budget for this patch, as the snapshot's `pointSources`
/// states it: levels give 99, campaign quests 24 (+24 for weapon sets),
/// two optional one-point boons, and the ascendancy trials 8.
#[derive(Debug, Clone, Copy, Default)]
pub struct Budget {
    pub levels: u32,
    pub quests: u32,
    pub quests_weapon_set: u32,
    pub boon: u32,
    pub boon_weapon_set: u32,
    pub martyr: u32,
    pub ascendancy: u32,
}

impl Budget {
    /// Points available to the main tree at `level`, with the optional
    /// sources the user has marked as earned.
    pub fn available_main(&self, level: u32, quests: bool, boon: bool, martyr: bool) -> u32 {
        let from_levels = level.saturating_sub(1).min(self.levels);
        from_levels
            + if quests { self.quests } else { 0 }
            + if boon { self.boon } else { 0 }
            + if martyr { self.martyr } else { 0 }
    }
}

#[derive(Debug)]
pub struct Tree {
    pub nodes: Vec<Node>,
    pub by_hash: HashMap<u32, usize>,
    /// `(hash, hash)` in both directions, deduplicated.
    pub edges: Vec<(u32, u32)>,
    pub neighbours: HashMap<u32, Vec<u32>>,
    pub classes: Vec<ClassInfo>,
    pub ascendancies: Vec<AscendancyInfo>,
    pub budget: Budget,
    /// The snapshot's own framing bounds, tree units.
    pub min_x: f32,
    pub min_y: f32,
    pub max_x: f32,
    pub max_y: f32,
    /// Human-readable patch label, e.g. "Patch 0.5.5 · Forbidden Rites".
    pub patch: String,
    /// Node hashes that are starts (class or ascendancy). The engine derives
    /// starts from `classes`/`ascendancies`; this set is asserted by tests.
    #[allow(dead_code)] // asserted by the tree tests
    pub starts: HashSet<u32>,
    /// For an ascendancy with no branch of its own, the branch it reuses.
    /// `Witch3b` (Abyssal Lich) is the Lich cluster under another name.
    branch_alias: Vec<Option<u16>>,
}

static TREE: OnceLock<Tree> = OnceLock::new();

pub fn tree() -> &'static Tree {
    TREE.get_or_init(empty)
}

fn empty() -> Tree {
    Tree {
        nodes: Vec::new(),
        by_hash: HashMap::new(),
        edges: Vec::new(),
        neighbours: HashMap::new(),
        classes: Vec::new(),
        ascendancies: Vec::new(),
        budget: Budget::default(),
        min_x: 0.0,
        min_y: 0.0,
        max_x: 1.0,
        max_y: 1.0,
        patch: String::new(),
        starts: HashSet::new(),
        branch_alias: Vec::new(),
    }
}

// ------------------------------------------------------------------ raw shape

#[allow(dead_code)]
#[derive(Debug, Deserialize)]
struct RawPassive {
    nodes: Vec<RawNode>,
    edges: Vec<RawEdge>,
    #[serde(default)]
    starts: Vec<u32>,
    bounds: RawBounds,
    classes: Vec<RawClass>,
    #[serde(default)]
    ascendancies: Vec<RawAscendancy>,
    #[serde(rename = "pointSources", default)]
    point_sources: Vec<RawPointSource>,
}

#[allow(dead_code)]
#[derive(Debug, Deserialize)]
struct RawNode {
    hash: u32,
    name: String,
    #[serde(rename = "type")]
    kind: String,
    x: f32,
    y: f32,
    #[serde(default)]
    stats: Vec<String>,
    #[serde(default)]
    branch: Option<String>,
    #[serde(default)]
    recipe: Option<Vec<String>>,
    #[serde(default)]
    icon: Option<RawRect>,
    #[serde(default)]
    options: Vec<Vec<String>>,
    #[serde(default)]
    unlock: Option<serde_json::Value>,
    #[serde(default)]
    grants: Option<u32>,
    #[serde(default)]
    variants: HashMap<String, RawVariant>,
}

#[allow(dead_code)]
#[derive(Debug, Default, Deserialize)]
struct RawVariant {
    #[serde(default)]
    name: String,
    #[serde(default)]
    stats: Vec<String>,
}

#[allow(dead_code)]
#[derive(Debug, Deserialize)]
struct RawRect {
    sheet: String,
    x: u32,
    y: u32,
    w: u32,
    h: u32,
}

#[allow(dead_code)]
#[derive(Debug, Deserialize)]
struct RawEdge {
    from: u32,
    to: u32,
}

#[allow(dead_code)]
#[derive(Debug, Deserialize)]
struct RawBounds {
    #[serde(rename = "minX")]
    min_x: f32,
    #[serde(rename = "minY")]
    min_y: f32,
    #[serde(rename = "maxX")]
    max_x: f32,
    #[serde(rename = "maxY")]
    max_y: f32,
}

#[allow(dead_code)]
#[derive(Debug, Deserialize)]
struct RawClass {
    name: String,
    start: u32,
    #[serde(default)]
    ascendancies: Vec<String>,
    #[serde(default)]
    attributes: RawAttributes,
}

#[allow(dead_code)]
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct RawAttributes {
    /// The JSON key is `str`, which is a keyword here; without the rename serde looks
    /// for a literal `str_` field and leaves every class's strength at zero.
    #[serde(rename = "str")]
    str_: f32,
    dex: f32,
    int: f32,
}

#[allow(dead_code)]
#[derive(Debug, Deserialize)]
struct RawAscendancy {
    id: String,
    name: String,
    class: String,
    start: u32,
}

#[allow(dead_code)]
#[derive(Debug, Deserialize)]
struct RawPointSource {
    #[serde(default)]
    id: String,
    #[serde(default)]
    points: HashMap<String, u32>,
    /// Marks the optional boons; the UI hardcodes which toggles exist.
    #[serde(default)]
    #[allow(dead_code)] // the UI hardcodes which optional boons exist
    optional: bool,
}

#[allow(dead_code)]
#[derive(Debug, Deserialize)]
struct RawProvenance {
    #[serde(default)]
    #[serde(rename = "gamePatch")]
    game_patch: Option<String>,
    #[serde(default)]
    league: Option<String>,
}

#[allow(dead_code)]
fn parse(json: &str, provenance_json: &str) -> Result<Tree, serde_json::Error> {
    let json = json.strip_prefix('\u{feff}').unwrap_or(json);
    let raw: RawPassive = serde_json::from_str(json)?;
    let prov: RawProvenance = serde_json::from_str(provenance_json).unwrap_or(RawProvenance {
        game_patch: None,
        league: None,
    });

    let asc_index: HashMap<&str, u16> = raw
        .ascendancies
        .iter()
        .enumerate()
        .map(|(i, a)| (a.id.as_str(), i as u16))
        .collect();
    let class_index: HashMap<&str, u16> = raw
        .classes
        .iter()
        .enumerate()
        .map(|(i, c)| (c.name.as_str(), i as u16))
        .collect();

    let mut nodes = Vec::with_capacity(raw.nodes.len());
    let mut by_hash = HashMap::with_capacity(raw.nodes.len());
    for n in &raw.nodes {
        let kind = match n.kind.as_str() {
            "small" => NodeKind::Small,
            "notable" => NodeKind::Notable,
            "keystone" => NodeKind::Keystone,
            "start" => NodeKind::Start,
            "socket" => NodeKind::Socket,
            other => {
                return Err(serde_json::Error::custom(format!("unknown node type {other:?}")));
            }
        };
        let icon_key = n.icon.as_ref().map_or_else(String::new, |r| {
            format!("{}|{}|{}|{}|{}", r.sheet, r.x, r.y, r.w, r.h)
        });
        by_hash.insert(n.hash, nodes.len());
        nodes.push(Node {
            hash: n.hash,
            name: n.name.clone(),
            kind,
            x: n.x,
            y: n.y,
            stats: n.stats.clone(),
            branch: n.branch.as_deref().and_then(|b| asc_index.get(b).copied()),
            recipe: n.recipe.clone(),
            icon_w: n.icon.as_ref().map_or(0.0, |r| r.w as f32),
            icon_h: n.icon.as_ref().map_or(0.0, |r| r.h as f32),
            icon_key,
            options: n
                .options
                .iter()
                .map(|o| NodeOption { stat: o.first().cloned().unwrap_or_default() })
                .collect(),
            unlock: n.unlock.as_ref().map(|u| {
                u.get("ascendancy")
                    .and_then(|a| a.as_str())
                    .map(|a| format!("unlocked by the {a} ascendancy"))
                    .unwrap_or_else(|| "unlock condition".to_string())
            }),
            grants: n.grants,
            variants: n
                .variants
                .iter()
                .map(|(key, v)| {
                    (key.clone(), Variant { name: v.name.clone(), stats: v.stats.clone() })
                })
                .collect(),
        });
    }

    // Edges: keep every direction for the adjacency engine, deduplicated for
    // the viewer's base shape (which draws each link once).
    let mut edges = Vec::with_capacity(raw.edges.len() * 2);
    let mut neighbours: HashMap<u32, Vec<u32>> = HashMap::with_capacity(raw.nodes.len());
    let mut seen = HashSet::new();
    for e in &raw.edges {
        let (a, b) = (e.from, e.to);
        if by_hash.contains_key(&a) && by_hash.contains_key(&b) && seen.insert((a.min(b), a.max(b)))
        {
            edges.push((a, b));
            neighbours.entry(a).or_default().push(b);
            neighbours.entry(b).or_default().push(a);
        }
    }
    for list in neighbours.values_mut() {
        list.sort_unstable();
        list.dedup();
    }

    let classes = raw
        .classes
        .iter()
        .map(|c| ClassInfo {
            name: c.name.clone(),
            start: c.start,
            str_: c.attributes.str_,
            dex: c.attributes.dex,
            int: c.attributes.int,
            ascendancies: c
                .ascendancies
                .iter()
                .filter_map(|id| asc_index.get(id.as_str()).copied())
                .collect(),
        })
        .collect();
    let ascendancies: Vec<AscendancyInfo> = raw
        .ascendancies
        .iter()
        .map(|a| AscendancyInfo {
            id: a.id.clone(),
            name: a.name.clone(),
            class: class_index.get(a.class.as_str()).copied().unwrap_or(0),
            start: a.start,
        })
        .collect();

    let budget = budget_from(&raw.point_sources);
    let patch = match (prov.game_patch, prov.league) {
        (Some(p), Some(l)) => format!("{p} · {l}"),
        (Some(p), None) => p,
        _ => String::new(),
    };
    let starts: HashSet<u32> = raw.starts.iter().copied().collect();

    // An ascendancy with no nodes of its own reuses the branch its variant nodes live
    // on. Resolved once here because `in_cluster` runs per node and per edge.
    let branch_alias: Vec<Option<u16>> = ascendancies
        .iter()
        .enumerate()
        .map(|(index, asc)| {
            if nodes.iter().any(|n| n.branch == Some(index as u16)) {
                return None;
            }
            nodes
                .iter()
                .find(|n| n.variants.contains_key(&asc.id))
                .and_then(|n| n.branch)
        })
        .collect();

    Ok(Tree {
        nodes,
        by_hash,
        edges,
        neighbours,
        classes,
        ascendancies,
        budget,
        min_x: raw.bounds.min_x,
        min_y: raw.bounds.min_y,
        max_x: raw.bounds.max_x,
        max_y: raw.bounds.max_y,
        patch,
        starts,
        branch_alias,
    })
}

#[allow(dead_code)]
fn budget_from(sources: &[RawPointSource]) -> Budget {
    let points = |id: &str, key: &str| {
        sources
            .iter()
            .find(|s| s.id == id)
            .and_then(|s| s.points.get(key).copied())
            .unwrap_or(0)
    };
    Budget {
        levels: points("levels", "main"),
        quests: points("quests", "main"),
        quests_weapon_set: points("quests", "weaponSet"),
        boon: points("olroth", "main"),
        boon_weapon_set: points("olroth", "weaponSet"),
        martyr: points("martyr", "main"),
        ascendancy: points("trials", "ascendancy"),
    }
}

// ------------------------------------------------------------- view transform

impl Tree {
    /// Scale from tree units into a viewport that frames the whole tree,
    /// with `pad` points of margin.
    pub fn fit(&self, viewport: (f32, f32), pad: f32) -> (f32, f32, f32) {
        let w = (self.max_x - self.min_x).max(1.0);
        let h = (self.max_y - self.min_y).max(1.0);
        let scale = ((viewport.0 - pad * 2.0) / w).min((viewport.1 - pad * 2.0) / h);
        let cx = (self.min_x + self.max_x) / 2.0;
        let cy = (self.min_y + self.max_y) / 2.0;
        (scale, cx, cy)
    }

    pub fn node(&self, hash: u32) -> Option<&Node> {
        self.by_hash.get(&hash).map(|&i| &self.nodes[i])
    }

    /// The node nearest to a tree-space point, within `max_dist` tree units.
    /// The viewer passes its visibility rule through [`Tree::nearest_if`];
    /// this plain form is asserted by tests.
    #[allow(dead_code)] // asserted by the tree tests
    pub fn nearest(&self, x: f32, y: f32, max_dist: f32) -> Option<u32> {
        self.nearest_if(x, y, max_dist, |_| true)
    }

    /// [`Tree::nearest`] over the nodes `keep` accepts. The viewer passes the
    /// visibility rule, so a hidden ascendancy cluster can never be hovered or
    /// clicked through the cluster drawn on top of it.
    pub fn nearest_if(
        &self,
        x: f32,
        y: f32,
        max_dist: f32,
        keep: impl Fn(&Node) -> bool,
    ) -> Option<u32> {
        let mut best: Option<(f32, u32)> = None;
        for n in &self.nodes {
            if n.kind == NodeKind::Start || !keep(n) {
                continue;
            }
            let d = (n.x - x).hypot(n.y - y);
            if d <= max_dist && best.is_none_or(|(bd, _)| d < bd) {
                best = Some((d, n.hash));
            }
        }
        best.map(|(_, hash)| hash)
    }

    /// Case-insensitive search over names, stat lines and attribute picks.
    pub fn search(&self, query: &str, limit: usize) -> Vec<u32> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        for n in &self.nodes {
            if n.kind == NodeKind::Start {
                continue;
            }
            let hay = n.name.to_lowercase();
            let hit = hay.contains(&q)
                || n.stats.iter().any(|s| s.to_lowercase().contains(&q))
                || n.options.iter().any(|o| o.stat.to_lowercase().contains(&q));
            if hit {
                out.push(n.hash);
                if out.len() >= limit {
                    break;
                }
            }
        }
        out
    }
}

/// Map a build's class/ascendancy names onto this tree's indices, for an
/// import to select them. Names come from the game, so class matching is exact
/// on the name and the ascendancy is looked up inside that class.
pub fn select_from_build(class: Option<&str>, ascendancy: Option<&str>) -> (Option<usize>, Option<usize>) {
    let t = tree();
    let Some(class_name) = class else {
        return (None, None);
    };
    let Some(class_ix) = t.classes.iter().position(|c| c.name == class_name) else {
        return (None, None);
    };
    let asc_ix = ascendancy.and_then(|name| {
        t.ascendancies
            .iter()
            .position(|a| a.name == name && a.class as usize == class_ix)
    });
    (Some(class_ix), asc_ix)
}

// -------------------------------------------------------- allocation mechanics

/// Why an allocation was refused — the UI shows the reason rather than nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AllocError {
    StartNode,
    WrongAscendancy,
    NotConnected,
    NoPoints,
    AscNoPoints,
}

impl AllocError {
    pub fn message(self) -> &'static str {
        match self {
            Self::StartNode => "start nodes are allocated automatically",
            Self::WrongAscendancy => "this passive belongs to another ascendancy",
            Self::NotConnected => "connect it to your allocated passives first",
            Self::NoPoints => "no passive points left",
            Self::AscNoPoints => "no ascendancy points left",
        }
    }
}

impl Tree {
    /// Nodes allocated by the class/ascendancy choice itself — free, and the
    /// roots every other allocation must connect to.
    pub fn auto_allocated(&self, class: usize, ascendancy: Option<usize>) -> Vec<u32> {
        let mut auto = Vec::with_capacity(2);
        if let Some(c) = self.classes.get(class) {
            auto.push(c.start);
        }
        if let Some(a) = ascendancy.and_then(|i| self.ascendancies.get(i)) {
            auto.push(a.start);
        }
        auto
    }

    fn is_allocated_root_or_same_branch(
        &self,
        neighbour: u32,
        allocated: &HashSet<u32>,
        auto: &[u32],
        branch: Option<u16>,
    ) -> bool {
        if auto.contains(&neighbour) {
            return true;
        }
        if !allocated.contains(&neighbour) {
            return false;
        }
        match (self.node(neighbour), branch) {
            (Some(nb), Some(b)) => nb.branch == Some(b),
            (Some(nb), None) => nb.branch.is_none(),
            (None, _) => false,
        }
    }

    /// The real rule: a passive can be taken when it is adjacent to an
    /// allocated passive of the same region (main tree or one ascendancy
    /// cluster, rooted at that region's start), and a point is available.
    /// The name and stat lines to show for `node` from one class/ascendancy viewpoint.
    ///
    /// Most passives mean the same thing to everyone, but 72 carry a `variants` override:
    /// the same node is "Life Regeneration" for a Druid and "Spell Critical Damage" for
    /// the other classes. Showing the base text states an effect the player will not get.
    pub fn view<'a>(
        &'a self,
        node: &'a Node,
        class: usize,
        ascendancy: Option<usize>,
    ) -> (&'a str, &'a [String]) {
        let key = match node.branch {
            None => self.classes.get(class).map(|c| c.name.as_str()),
            Some(_) => ascendancy
                .and_then(|index| self.ascendancies.get(index))
                .map(|a| a.id.as_str()),
        };
        match key.and_then(|k| node.variants.get(k)) {
            Some(variant) => (variant.name.as_str(), variant.stats.as_slice()),
            None => (node.name.as_str(), node.stats.as_slice()),
        }
    }

    /// Does `node` belong to the cluster shown for ascendancy `index`?
    ///
    /// Usually that is a branch comparison, but Abyssal Lich is not its own branch: it
    /// reuses the Lich cluster, with 13 of those nodes carrying a `variants.Witch3b`
    /// override. Comparing only the branch drew an empty cluster for it and refused every
    /// allocation inside it.
    pub fn in_cluster(&self, node: &Node, index: usize) -> bool {
        let Some(branch) = node.branch else {
            return false;
        };
        branch as usize == index
            || self.branch_alias.get(index).copied().flatten() == Some(branch)
    }
    pub fn can_allocate(
        &self,
        allocated: &HashSet<u32>,
        class: usize,
        ascendancy: Option<usize>,
        hash: u32,
        available_main: u32,
        available_asc: u32,
    ) -> Result<(), AllocError> {
        let auto = self.auto_allocated(class, ascendancy);
        let Some(node) = self.node(hash) else {
            return Err(AllocError::NotConnected);
        };
        if node.kind == NodeKind::Start {
            return Err(AllocError::StartNode);
        }
        // A cluster node is allocatable when it belongs to the selected ascendancy's
        // cluster — for Abyssal Lich that is the Lich branch plus its variant nodes.
        if node.branch.is_some() && !ascendancy.is_some_and(|a| self.in_cluster(node, a)) {
            return Err(AllocError::WrongAscendancy);
        }
        let connected = self
            .neighbours
            .get(&hash)
            .map_or(false, |ns| {
                ns.iter().any(|&nb| {
                    self.is_allocated_root_or_same_branch(nb, allocated, &auto, node.branch)
                })
            });
        if !connected {
            return Err(AllocError::NotConnected);
        }
        if node.branch.is_some() {
            if available_asc == 0 {
                return Err(AllocError::AscNoPoints);
            }
        } else if available_main == 0 {
            return Err(AllocError::NoPoints);
        }
        Ok(())
    }

    /// Points spent in each pool. Starts are free; everything else costs one.
    pub fn spent(&self, allocated: &HashSet<u32>, auto: &[u32]) -> (u32, u32) {
        let mut main = 0u32;
        let mut asc = 0u32;
        for &hash in allocated {
            if auto.contains(&hash) {
                continue;
            }
            match self.node(hash).map(|n| n.branch) {
                Some(Some(_)) => asc += 1,
                _ => main += 1,
            }
        }
        (main, asc)
    }

    /// A passive can be refunded only if everything else stays connected to
    /// the starts — the game never lets an allocation float unattached.
    pub fn can_refund(&self, allocated: &HashSet<u32>, auto: &[u32], hash: u32) -> bool {
        if auto.contains(&hash) || !allocated.contains(&hash) {
            return false;
        }
        let mut queue: Vec<u32> = auto.to_vec();
        let mut seen: HashSet<u32> = queue.iter().copied().collect();
        let mut reached = 0usize;
        let target: usize = allocated.iter().filter(|&&h| h != hash).count();
        while let Some(cur) = queue.pop() {
            if let Some(ns) = self.neighbours.get(&cur) {
                for &nb in ns {
                    if nb == hash || seen.contains(&nb) {
                        continue;
                    }
                    if allocated.contains(&nb) || auto.contains(&nb) {
                        seen.insert(nb);
                        reached += 1;
                        queue.push(nb);
                    }
                }
            }
        }
        reached >= target
    }
}

// ------------------------------------------------------------- shared plan

/// The user's plan: class, ascendancy, allocation and the earned-point
/// sources. Shared by every surface that shows the tree — the control
/// window's page and the dedicated tree window — so a change made in either
/// is immediately visible in both.
#[derive(Debug, Clone)]
pub struct Plan {
    pub class: usize,
    pub ascendancy: Option<usize>,
    pub allocated: HashSet<u32>,
    /// The plan's point budget inputs: character level and earned sources.
    pub level: u32,
    pub quests: bool,
    pub boon: bool,
    pub martyr: bool,
    /// Last plan action, shown in each surface's status strip.
    pub status: String,
    /// Bumped on every mutation, so the other windows' `poll` can refresh.
    pub version: u64,
}

impl Default for Plan {
    fn default() -> Self {
        // The planner's sensible resting state: a finished character.
        Self {
            class: 0,
            ascendancy: None,
            allocated: HashSet::new(),
            level: 100,
            quests: true,
            boon: false,
            martyr: false,
            status: String::new(),
            version: 0,
        }
    }
}

static PLAN: OnceLock<Arc<Mutex<Plan>>> = OnceLock::new();

/// The class's first ascendancy, in this tree's index space.
///
/// The planner keeps **one** ascendancy selected at all times: every
/// cluster is laid out in the same central region, so "none selected" would
/// draw an empty void where the tree's content is densest.
pub fn first_ascendancy(class: usize) -> Option<usize> {
    tree()
        .classes
        .get(class)
        .and_then(|c| c.ascendancies.first().map(|&a| a as usize))
}

/// The process-wide plan. One app process owns one plan; every window's
/// `State` reads and mutates it through this handle.
pub fn plan() -> &'static Arc<Mutex<Plan>> {
    PLAN.get_or_init(|| {
        let mut plan = Plan::default();
        // One cluster is always on canvas; the resting state shows the
        // default class's first ascendancy rather than an empty centre.
        plan.ascendancy = first_ascendancy(plan.class);
        Arc::new(Mutex::new(plan))
    })
}

/// A consistent snapshot for rendering.
pub fn plan_snapshot() -> Plan {
    plan().lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Mutate the plan. The version bump lets the other tree surfaces re-render.
pub fn plan_with<R>(f: impl FnOnce(&mut Plan) -> R) -> R {
    let mut plan = plan().lock().unwrap_or_else(|e| e.into_inner());
    let out = f(&mut plan);
    plan.version = plan.version.wrapping_add(1);
    out
}

/// Drop allocations that the plan's class and ascendancy no longer show.
///
/// A class or ascendancy change swaps which cluster is on canvas. Allocations of the
/// previous cluster stay charged to the ascendancy pool and are unreachable from the
/// new start, so no refund is possible: reconcile the plan when the choice changes.
///
/// Call it from inside [`plan_with`], whose version bump refreshes the other surfaces.
pub fn prune_allocations(plan: &mut Plan) {
    let t = tree();
    let ascendancy = plan.ascendancy;
    plan.allocated.retain(|&hash| {
        t.node(hash).is_none_or(|node| {
            node.branch
                .is_none_or(|_| ascendancy.is_some_and(|index| t.in_cluster(node, index)))
        })
    });
}

/// The plan's current version, for a cheap `poll` check.
pub fn plan_version() -> u64 {
    plan().lock().unwrap_or_else(|e| e.into_inner()).version
}

impl Tree {
    /// The points still available to each pool: (main, ascendancy).
    pub fn points_left(&self, plan: &Plan) -> (u32, u32) {
        let auto = self.auto_allocated(plan.class, plan.ascendancy);
        let available =
            self.budget
                .available_main(plan.level, plan.quests, plan.boon, plan.martyr);
        let (spent_main, spent_asc) = self.spent(&plan.allocated, &auto);
        (
            available.saturating_sub(spent_main),
            self.budget.ascendancy.saturating_sub(spent_asc),
        )
    }
}

// ------------------------------------------------------------------- the art

/// Optional sprite-atlas lookup hooks.
///
/// The tree no longer bundles extracted game textures (`atlas.rgba` /
/// `backdrop.rgba`), so every lookup returns `None` and callers fall back to
/// procedural canvas geometry without crashing.
pub mod art {
    /// Optional node icon texture by `icon_key`.
    pub fn icon(_node_icon_key: &str) -> Option<&'static rune::Pixels> {
        None
    }

    /// Optional frame sprite texture by frame name.
    pub fn frame(_name: &str) -> Option<&'static rune::Pixels> {
        None
    }

    /// Optional class or ascendancy portrait by atlas key.
    pub fn portrait(_key: &str) -> Option<&'static rune::Pixels> {
        None
    }

    /// Optional tree backdrop bitmap.
    pub fn backdrop() -> Option<&'static rune::Pixels> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_tree_loads_safely_without_snapshot() {
        let t = tree();
        if !crate::features::TREE {
            assert!(t.nodes.is_empty());
            assert!(t.classes.is_empty());
            assert!(t.ascendancies.is_empty());
            assert!(t.edges.is_empty());
            assert!(t.starts.is_empty());
            assert_eq!(select_from_build(Some("Witch"), Some("Infernalist")), (None, None));
        }
    }

    #[test]
    fn the_real_tree_loads_with_its_parts() {
        if !crate::features::TREE {
            return;
        }
        let t = tree();
        assert_eq!(t.nodes.len(), 4546, "nodes");
        assert_eq!(t.classes.len(), 8, "classes");
        assert_eq!(t.ascendancies.len(), 23, "ascendancies");
        assert_eq!(t.edges.len(), 5147, "deduplicated edges");
        assert_eq!(t.starts.len(), 28, "starts");
        assert!(t.min_x < -12_000.0 && t.max_x > 12_000.0, "bounds x");
    }

    #[test]
    fn kinds_come_from_the_data_not_a_guess() {
        if !crate::features::TREE {
            return;
        }
        let t = tree();
        let count = |k: NodeKind| t.nodes.iter().filter(|n| n.kind == k).count();
        assert_eq!(count(NodeKind::Small), 3274);
        assert_eq!(count(NodeKind::Notable), 1194);
        assert_eq!(count(NodeKind::Keystone), 33);
        assert_eq!(count(NodeKind::Socket), 17);
        assert_eq!(count(NodeKind::Start), 28);
    }

    #[test]
    fn notables_and_keystones_carry_their_real_text() {
        if !crate::features::TREE {
            return;
        }
        let t = tree();
        let mut with_stats = 0usize;
        for n in &t.nodes {
            match n.kind {
                NodeKind::Keystone => {
                    assert!(!n.stats.is_empty(), "{} carries no stats", n.name);
                }
                NodeKind::Notable => {
                    if n.stats.is_empty() {
                        // A handful of ascendancy notables are choices: their
                        // power lives in the options, not in `stats`.
                        assert!(
                            !n.options.is_empty(),
                            "{} has neither stats nor options",
                            n.name
                        );
                    } else {
                        with_stats += 1;
                    }
                }
                _ => {}
            }
        }
        assert!(with_stats > 1_100, "notables with stats: {with_stats}");
        let zealot = t
            .nodes
            .iter()
            .find(|n| n.name == "Zealot's Oath")
            .expect("Zealot's Oath exists in 0.5.5");
        assert!(zealot.stats[0].contains("Energy Shield"));
    }

    #[test]
    fn the_point_budget_is_the_real_one() {
        if !crate::features::TREE {
            return;
        }
        let b = tree().budget;
        assert_eq!(b.levels, 99, "levels 2..100");
        assert_eq!(b.quests, 24);
        assert_eq!(b.quests_weapon_set, 24);
        assert_eq!(b.ascendancy, 8, "ascendancy trials");
        assert_eq!(b.boon, 1);
        assert_eq!(b.martyr, 1);
        // Level 100 with quests only: 99 + 24 = 123.
        assert_eq!(b.available_main(100, true, false, false), 123);
        assert_eq!(b.available_main(1, false, false, false), 0);
    }

    #[test]
    fn classes_and_ascendancies_wire_to_their_starts() {
        if !crate::features::TREE {
            return;
        }
        let t = tree();
        let witch = t.classes.iter().find(|c| c.name == "Witch").expect("Witch");
        assert_eq!(witch.start, 54447);
        assert!(witch.ascendancies.len() >= 3, "Witch has 4 ascendancies in 0.5.5");
        let infernalist = t
            .ascendancies
            .iter()
            .find(|a| a.name == "Infernalist")
            .expect("Infernalist");
        assert_eq!(infernalist.start, 32699);
        assert_eq!(t.classes[infernalist.class as usize].name, "Witch");
    }

    #[test]
    fn allocation_follows_connection_and_pools() {
        if !crate::features::TREE {
            return;
        }
        let t = tree();
        let allocated: HashSet<u32> = HashSet::new();
        let class = t.classes.iter().position(|c| c.name == "Witch").unwrap();

        // A neighbour of the class start is allocatable; a distant node is not.
        let start = t.classes[class].start;
        let neighbour = t.neighbours[&start]
            .iter()
            .copied()
            .find(|&h| t.node(h).is_some_and(|n| n.kind != NodeKind::Start))
            .expect("the start has allocatable neighbours");
        assert!(t
            .can_allocate(&allocated, class, None, neighbour, 123, 8)
            .is_ok());
        let far = t.nodes.iter().find(|n| n.kind == NodeKind::Keystone).unwrap();
        assert_eq!(
            t.can_allocate(&allocated, class, None, far.hash, 123, 8),
            Err(AllocError::NotConnected)
        );

        // Allocation is refused when the main pool is empty.
        assert_eq!(
            t.can_allocate(&allocated, class, None, neighbour, 0, 8),
            Err(AllocError::NoPoints)
        );

        // Ascendancy clusters need their own ascendancy chosen, and reach
        // from that ascendancy's start.
        let asc_idx = t
            .ascendancies
            .iter()
            .position(|a| a.name == "Infernalist")
            .expect("Infernalist");
        let asc_start = t.ascendancies[asc_idx].start;
        let branch_node = t.neighbours[&asc_start]
            .iter()
            .copied()
            .find(|&h| t.node(h).is_some_and(|n| n.branch == Some(asc_idx as u16)))
            .expect("the Infernalist start has cluster neighbours");
        assert_eq!(
            t.can_allocate(&allocated, class, None, branch_node, 123, 8),
            Err(AllocError::WrongAscendancy)
        );
        let auto_asc = t.auto_allocated(class, Some(asc_idx));
        let mut with_asc: HashSet<u32> = HashSet::new();
        assert!(t.can_allocate(&with_asc, class, Some(asc_idx), branch_node, 123, 8).is_ok());
        with_asc.insert(branch_node);
        let (main, asc_spent) = t.spent(&with_asc, &auto_asc);
        assert_eq!(main, 0);
        assert_eq!(asc_spent, 1);
    }

    #[test]
    fn refunds_keep_everything_connected() {
        if !crate::features::TREE {
            return;
        }
        let t = tree();
        let class = t.classes.iter().position(|c| c.name == "Witch").unwrap();
        let auto = t.auto_allocated(class, None);
        let start = t.classes[class].start;
        // A genuine path start -> first -> second, where `second` is only
        // adjacent to `first` within the allocation.
        let first = t.neighbours[&start]
            .iter()
            .copied()
            .find(|&h| t.node(h).is_some_and(|n| n.kind != NodeKind::Start))
            .expect("the start has allocatable neighbours");
        let second = t.neighbours[&first]
            .iter()
            .copied()
            .find(|&h| {
                h != start
                    && !auto.contains(&h)
                    && t.node(h).is_some_and(|n| n.kind != NodeKind::Start && n.branch.is_none())
            })
            .expect("the first node has a further main-tree neighbour");
        let mut allocated: HashSet<u32> = [first, second].into_iter().collect();
        // The end of the path can be refunded; the middle cannot — it would
        // orphan the end. After refunding the end, the middle can go.
        assert!(t.can_refund(&allocated, &auto, second));
        assert!(!t.can_refund(&allocated, &auto, first), "removing the middle orphans the end");
        allocated.remove(&second);
        assert!(t.can_refund(&allocated, &auto, first));
        // Starts are never refundable.
        assert!(!t.can_refund(&allocated, &auto, start));
    }

    #[test]
    fn nearest_and_search_find_real_nodes() {
        if !crate::features::TREE {
            return;
        }
        let t = tree();
        let zealot = t.nodes.iter().find(|n| n.name == "Zealot's Oath").unwrap();
        assert_eq!(t.nearest(zealot.x, zealot.y, 300.0), Some(zealot.hash));
        let hits = t.search("zealot", 40);
        assert!(hits.contains(&zealot.hash));
        let hits = t.search("tailwind", 40);
        assert!(hits.iter().any(|&h| t.node(h).unwrap().name == "Gathering Winds"));
        assert!(t.search("   ", 40).is_empty());
    }

    #[test]
    fn tree_keeps_icon_metadata_without_bundled_atlas() {
        if !crate::features::TREE {
            return;
        }
        let t = tree();
        let with_icon = t.nodes.iter().filter(|n| !n.icon_key.is_empty()).count();
        assert!(with_icon > 4_500, "nodes with icon metadata: {with_icon}");
        let sample = t.nodes.iter().find(|n| n.name == "Gathering Winds").unwrap();
        assert!(art::icon(&sample.icon_key).is_none());
        assert!(art::frame("NotableFrameAllocated").is_none());
        assert!(art::portrait("class:Witch").is_none());
        assert!(art::backdrop().is_none());
    }

    #[test]
    fn anoints_and_attribute_options_survive_the_parse() {
        if !crate::features::TREE {
            return;
        }
        let t = tree();
        let anointed = t.nodes.iter().filter(|n| n.recipe.is_some()).count();
        assert!(anointed > 800, "anointable nodes: {anointed}");
        let attributes = t
            .nodes
            .iter()
            .find(|n| n.name == "Attribute")
            .expect("attribute nodes exist");
        assert_eq!(attributes.options.len(), 3);
        assert!(attributes.options[0].stat.contains("Strength"));
    }

    #[test]
    fn class_specific_passives_show_their_own_text() {
        if !crate::features::TREE {
            return;
        }
        // 1143 is "Spell Critical Damage" for everyone but "Life Regeneration" for a
        // Druid. Rendering the base text states an effect the Druid does not get.
        let t = tree();
        let node = t.node(1143).expect("the spell-critical passive");
        let witch = t.classes.iter().position(|c| c.name == "Witch").expect("Witch");
        let druid = t.classes.iter().position(|c| c.name == "Druid").expect("Druid");
        assert_eq!(t.view(node, witch, None).0, "Spell Critical Damage");
        let (name, stats) = t.view(node, druid, None);
        assert_eq!(name, "Life Regeneration");
        assert!(stats.iter().any(|s| s.contains("Regenerate")), "{stats:?}");
    }

    #[test]
    fn abyssal_lich_reuses_the_lich_cluster() {
        if !crate::features::TREE {
            return;
        }
        // Abyssal Lich has no branch of its own: it is the Lich cluster with 13 nodes
        // carrying a `variants.Witch3b` override. Matching the branch alone drew an empty
        // cluster and refused every allocation.
        let t = tree();
        let lich = t.ascendancies.iter().position(|a| a.id == "Witch3").expect("Witch3");
        let abyssal = t
            .ascendancies
            .iter()
            .position(|a| a.id == "Witch3b")
            .expect("Witch3b");
        let cluster: Vec<&Node> = t
            .nodes
            .iter()
            .filter(|n| n.branch == Some(lich as u16) && n.kind != NodeKind::Start)
            .collect();
        assert!(cluster.len() > 10, "lich cluster: {}", cluster.len());
        assert!(
            cluster.iter().all(|n| t.in_cluster(n, abyssal)),
            "every Lich cluster node belongs to Abyssal Lich too"
        );
        assert!(
            cluster.iter().any(|n| t.view(n, 0, Some(abyssal)).0 != n.name),
            "Abyssal Lich should change at least one node's text"
        );
        let main = t
            .nodes
            .iter()
            .find(|n| n.branch.is_none() && n.kind != NodeKind::Start)
            .expect("main-tree node");
        assert!(!t.in_cluster(main, lich), "main-tree nodes are not in a cluster");
    }
    #[test]
    fn class_start_attributes_come_from_the_data() {
        if !crate::features::TREE {
            return;
        }
        // The snapshot keys strength as `str`, so a naive `str_` field silently parsed as
        // zero for every class and the page showed "0 str · 7 dex · 15 int".
        let t = tree();
        let witch = t.classes.iter().find(|c| c.name == "Witch").expect("Witch");
        assert_eq!((witch.str_, witch.dex, witch.int), (7.0, 7.0, 15.0));
        let warrior = t.classes.iter().find(|c| c.name == "Warrior").expect("Warrior");
        assert_eq!(warrior.str_, 15.0, "Warrior starts at 15 strength");
        assert!(t.classes.iter().all(|c| c.str_ > 0.0), "every class has strength");
    }

    #[test]
    fn the_shared_plan_starts_sane_and_bumps_its_version() {
        if !crate::features::TREE {
            return;
        }
        // The resting budget, checked against a fresh plan — not the global,
        // which other tests in this binary may have advanced.
        let t = tree();
        let probe = Plan::default();
        assert_eq!(probe.level, 100);
        assert!(probe.quests);
        assert!(probe.allocated.is_empty());
        let (main, _) = t.points_left(&probe);
        assert_eq!(main, 123, "level 100 with quests: 99 + 24");

        let before = plan_version();
        plan_with(|p| p.level = 92);
        assert_eq!(plan_snapshot().level, 92);
        assert_eq!(plan_version(), before.wrapping_add(1));
        // Put the shared plan back where it started for anything after us.
        plan_with(|p| p.level = 100);
    }

    #[test]
    fn switching_ascendancy_prunes_only_the_other_cluster() {
        if !crate::features::TREE {
            return;
        }
        // The plan keeps its allocation across a class/ascendancy change, but a
        // previous cluster's passives are hidden and unreachable from the new start:
        // they must leave the plan instead of wedging it (spent, unrefundable).
        let t = tree();
        let witch = t.classes.iter().position(|c| c.name == "Witch").unwrap();
        let infernalist = t.ascendancies.iter().position(|a| a.name == "Infernalist").unwrap();
        let lich = t.ascendancies.iter().position(|a| a.id == "Witch3").unwrap();
        let abyssal = t.ascendancies.iter().position(|a| a.id == "Witch3b").unwrap();
        let infernal_node = t
            .nodes
            .iter()
            .find(|n| n.branch == Some(infernalist as u16) && n.kind != NodeKind::Start)
            .expect("an Infernalist passive");
        let lich_node = t
            .nodes
            .iter()
            .find(|n| n.branch == Some(lich as u16) && n.kind != NodeKind::Start)
            .expect("a Lich passive");
        let main_node = t
            .nodes
            .iter()
            .find(|n| n.branch.is_none() && n.kind != NodeKind::Start)
            .expect("a main-tree passive");

        let mut plan = Plan {
            class: witch,
            ascendancy: Some(lich),
            allocated: [infernal_node.hash, lich_node.hash, main_node.hash]
                .into_iter()
                .collect(),
            ..Plan::default()
        };
        prune_allocations(&mut plan);
        assert!(!plan.allocated.contains(&infernal_node.hash), "the old cluster is pruned");
        assert!(plan.allocated.contains(&lich_node.hash));
        assert!(plan.allocated.contains(&main_node.hash), "main-tree passives never leave");

        // Abyssal Lich reuses the Lich cluster, so those same passives stay.
        plan.ascendancy = Some(abyssal);
        plan.allocated.insert(infernal_node.hash);
        prune_allocations(&mut plan);
        assert!(plan.allocated.contains(&lich_node.hash), "an aliased cluster keeps its passives");
        assert!(!plan.allocated.contains(&infernal_node.hash));
    }

    #[test]
    fn an_ascendancy_is_always_selected() {
        if !crate::features::TREE {
            return;
        }
        // Every class has a first ascendancy to default to.
        let t = tree();
        for c in 0..t.classes.len() {
            assert!(first_ascendancy(c).is_some(), "class {c} has no ascendancy");
        }
        // And the shared plan starts with one selected, so the filter that
        // hides every other cluster never leaves the centre an empty void.
        let plan = plan_snapshot();
        assert_eq!(plan.ascendancy, first_ascendancy(plan.class));
        assert!(plan.ascendancy.is_some());
    }
}
