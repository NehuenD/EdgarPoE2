//! Crafting: which modifiers a base can roll, and a seeded roll simulator.
//!
//! Data is the bundled RePoE-derived sandbox catalogue (1,760 selectable bases,
//! 2,872 mods); datamined `[DNT]` and `not_for_sale` bases are filtered out at load.
//! Feasibility is decided by three things only: the mod must be an ordinary `item`-domain
//! entry, its ordered spawn-weight table must name a tag the base carries, and its required
//! level must be at or below the item level.
//!
//! **Weights are not probabilities.** The catalogue's own source note says the
//! numerical spawn weights are not asserted as real game odds, so the simulator is
//! labelled as a weight-based model rather than a prediction. The *pool* (which mods are
//! possible) is factual; the *chance* of a specific roll is not claimed.

use std::collections::HashSet;
use std::sync::OnceLock;

use serde::Deserialize;

const CATALOG_JSON: &str = include_str!("../data/crafting/crafting-sandbox-catalog.json");

#[derive(Debug, Deserialize)]
struct RawCatalog {
    #[serde(rename = "Bases")]
    bases: Vec<RawBase>,
    #[serde(rename = "Mods")]
    mods: Vec<RawMod>,
}

#[derive(Debug, Deserialize)]
struct RawBase {
    #[serde(rename = "Id")]
    id: String,
    #[serde(rename = "Name")]
    name: String,
    #[serde(rename = "ItemClass")]
    item_class: String,
    #[serde(rename = "Tags", default)]
    tags: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct RawMod {
    #[serde(rename = "Id")]
    id: String,
    #[serde(rename = "Type", default)]
    kind: String,
    #[serde(rename = "Domain", default)]
    domain: String,
    #[serde(rename = "SourceName", default)]
    source_name: String,
    #[serde(rename = "Tags", default)]
    tags: String,
    #[serde(rename = "RequiredLevel", default)]
    required_level: u32,
    #[serde(rename = "Text", default)]
    text: String,
    #[serde(rename = "Groups", default)]
    groups: Vec<String>,
    #[serde(rename = "SpawnWeights", default)]
    spawn_weights: Vec<RawWeight>,
}

#[derive(Debug, Deserialize)]
struct RawWeight {
    tag: String,
    weight: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Affix {
    Prefix,
    Suffix,
}

#[derive(Debug, Clone)]
pub struct Base {
    pub id: String,
    pub name: String,
    pub item_class: String,
    pub tags: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct AffixDef {
    pub id: String,
    pub affix: Affix,
    pub domain: String,
    pub source_name: String,
    #[allow(dead_code)]
    pub tags: Vec<String>,
    pub required_level: u32,
    pub text: String,
    pub groups: Vec<String>,
    /// `(tag, weight)` pairs straight from the catalogue.
    pub spawn_weights: Vec<(String, u32)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModSource {
    Normal,
    Essence,
    Desecrated,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CraftOmen {
    #[default]
    None,
    Sinistral,
    Dextral,
}

impl CraftOmen {
    pub const ALL: [Self; 3] = [Self::None, Self::Sinistral, Self::Dextral];

    pub fn label(self) -> &'static str {
        match self {
            Self::None => "No omen",
            Self::Sinistral => "Sinistral (P)",
            Self::Dextral => "Dextral (S)",
        }
    }

    pub fn allows(self, affix: Affix) -> bool {
        match self {
            Self::None => true,
            Self::Sinistral => affix == Affix::Prefix,
            Self::Dextral => affix == Affix::Suffix,
        }
    }
}

fn normalize_mod_skeleton(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    for ch in line.chars() {
        if ch.is_ascii_alphabetic() {
            out.push(ch.to_ascii_lowercase());
        } else if ch == ' ' && !out.ends_with(' ') {
            out.push(' ');
        }
    }
    out.trim().to_string()
}

/// Convert a catalogue definition into a [`Rolled`] entry for manual pool insertion.
pub fn rolled_from_def(m: &AffixDef) -> Rolled {
    rolled_from(m, mod_source_of(m))
}

/// Collect already-occupied modifier groups on an item's current rolls.
pub fn occupied_groups(catalog_ref: &Catalog, current: &[Rolled]) -> HashSet<String> {
    taken_groups_for(catalog_ref, current)
}

/// Flatten the catalogue's rich-text markup to what the game shows.
///
/// Modifier text carries `[Key|Display]` pairs (and bare `[Key]`); the game renders the
/// display half. `[LowLife|Low Life]` should read `Low Life`, not `[LowLife|Low Life]`.
pub fn display_mod_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(open) = rest.find('[') {
        out.push_str(&rest[..open]);
        let Some(close_rel) = rest[open..].find(']') else {
            // Unbalanced bracket: keep the remainder verbatim rather than dropping text.
            out.push_str(&rest[open..]);
            return out;
        };
        let close = open + close_rel;
        let inner = &rest[open + 1..close];
        match inner.rsplit_once('|') {
            Some((_, display)) => out.push_str(display),
            None => out.push_str(inner),
        }
        rest = &rest[close + 1..];
    }
    out.push_str(rest);
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rolled {
    pub text: String,
    pub affix: Affix,
    pub id: String,
    pub locked: bool,
    pub source: ModSource,
    pub required_level: u32,
    pub group: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemRarity {
    Magic,
    Rare,
}

impl ItemRarity {
    /// Affix budget: magic allows one of each, rare three of each.
    pub fn max_prefixes(self) -> usize {
        match self {
            ItemRarity::Magic => 1,
            ItemRarity::Rare => 3,
        }
    }

    pub fn max_suffixes(self) -> usize {
        self.max_prefixes()
    }
}

pub struct Catalog {
    bases: Vec<Base>,
    mods: Vec<AffixDef>,
}

/// Whether a base belongs in the sandbox picker.
///
/// The export carries datamined `[DNT]` placeholders and bases tagged
/// `not_for_sale` (quest, skill-generated and demigod items). Neither can be
/// obtained or crafted in game, so offering them would only mislead.
fn is_sandbox_base(base: &RawBase) -> bool {
    !base.name.trim_start().starts_with("[DNT]")
        && !base.tags.iter().any(|tag| tag == "not_for_sale")
}

static CATALOG: OnceLock<Catalog> = OnceLock::new();

/// Parse the embedded catalogue once, on first use.
pub fn catalog() -> &'static Catalog {
    CATALOG.get_or_init(|| {
        let raw: RawCatalog = serde_json::from_str(CATALOG_JSON).unwrap_or(RawCatalog {
            bases: Vec::new(),
            mods: Vec::new(),
        });
        let bases = raw
            .bases
            .into_iter()
            .filter(is_sandbox_base)
            .map(|b| Base { id: b.id, name: b.name, item_class: b.item_class, tags: b.tags })
            .collect();
        let mods = raw
            .mods
            .into_iter()
            .filter_map(|m| {
                let affix = match m.kind.as_str() {
                    "Prefix" => Affix::Prefix,
                    "Suffix" => Affix::Suffix,
                    _ => return None,
                };
                Some(AffixDef {
                    id: m.id,
                    affix,
                    domain: m.domain,
                    source_name: m.source_name,
                    tags: m
                        .tags
                        .split(',')
                        .map(|t| t.trim().to_string())
                        .filter(|t| !t.is_empty())
                        .collect(),
                    required_level: m.required_level,
                    text: m.text,
                    groups: m.groups,
                    spawn_weights: m
                        .spawn_weights
                        .into_iter()
                        .map(|w| (w.tag, w.weight))
                        .collect(),
                })
            })
            .collect();
        Catalog { bases, mods }
    })
}

impl Catalog {
    pub fn base_count(&self) -> usize {
        self.bases.len()
    }

    #[allow(dead_code)] // used by tests and the pool summary
    pub fn mod_count(&self) -> usize {
        self.mods.len()
    }

    /// Distinct item classes, sorted.
    pub fn item_classes(&self) -> Vec<&str> {
        let mut classes: Vec<&str> = self.bases.iter().map(|b| b.item_class.as_str()).collect();
        classes.sort_unstable();
        classes.dedup();
        classes
    }

    /// Bases of one item class, sorted by name.
    pub fn bases_of(&self, item_class: &str) -> Vec<&Base> {
        let mut out: Vec<&Base> =
            self.bases.iter().filter(|b| b.item_class == item_class).collect();
        out.sort_by(|a, b| a.name.cmp(&b.name));
        out
    }

    pub fn base(&self, id: &str) -> Option<&Base> {
        self.bases.iter().find(|b| b.id == id)
    }

    /// Find a base by display name (exact case-insensitive first, then substring fallback).
    pub fn find_base_by_name(&self, name: &str) -> Option<&Base> {
        let needle = name.trim();
        if needle.is_empty() {
            return None;
        }
        self.bases
            .iter()
            .find(|b| b.name.eq_ignore_ascii_case(needle))
            .or_else(|| {
                let lower = needle.to_ascii_lowercase();
                self.bases
                    .iter()
                    .find(|b| b.name.to_ascii_lowercase().contains(&lower))
            })
    }

    /// Eligible modifiers paired with effective weights, sorted by `(affix, descending weight, descending level)`.
    pub fn eligible_pool(&self, base: &Base, item_level: u32) -> Vec<(&AffixDef, u32)> {
        let mut out: Vec<(&AffixDef, u32)> = self
            .mods
            .iter()
            .filter(|m| m.domain.eq_ignore_ascii_case("item"))
            .filter(|m| m.required_level <= item_level)
            .filter_map(|m| weight_of(m, base).map(|w| (m, w)))
            .collect();
        out.sort_by(|a, b| {
            let side_a = matches!(a.0.affix, Affix::Suffix);
            let side_b = matches!(b.0.affix, Affix::Suffix);
            side_a
                .cmp(&side_b)
                .then_with(|| b.1.cmp(&a.1))
                .then_with(|| b.0.required_level.cmp(&a.0.required_level))
                .then_with(|| a.0.id.cmp(&b.0.id))
        });
        out
    }

    /// Map a parsed clipboard item into `(item_class, base_id, ilvl, rarity, rolled_affixes)`.
    pub fn import_from_item(
        &self,
        item: &crate::itemtext::Item,
    ) -> Option<(String, String, u32, ItemRarity, Vec<Rolled>)> {
        let base = self
            .find_base_by_name(&item.base_type)
            .or_else(|| self.find_base_by_name(&item.name))?;
        let ilvl = item.item_level.unwrap_or(80).clamp(1, 100);
        let rarity = match item.rarity {
            crate::itemtext::Rarity::Magic => ItemRarity::Magic,
            _ => ItemRarity::Rare,
        };
        let pool = self.eligible_pool(base, ilvl);
        let skeletons: Vec<(&AffixDef, String)> = pool
            .iter()
            .map(|(def, _)| (*def, normalize_mod_skeleton(&display_mod_text(&def.text))))
            .collect();

        let mut rolls = Vec::new();
        let mut p_count = 0usize;
        let mut s_count = 0usize;
        for (idx, raw_line) in item.explicit_modifiers().into_iter().enumerate() {
            let line_skel = normalize_mod_skeleton(raw_line);
            if let Some((def, _)) = skeletons.iter().find(|(_, s)| !s.is_empty() && *s == line_skel) {
                let side_ok = match def.affix {
                    Affix::Prefix => p_count < rarity.max_prefixes(),
                    Affix::Suffix => s_count < rarity.max_suffixes(),
                };
                if side_ok {
                    match def.affix {
                        Affix::Prefix => p_count += 1,
                        Affix::Suffix => s_count += 1,
                    }
                    rolls.push(Rolled {
                        text: raw_line.to_string(),
                        affix: def.affix,
                        id: def.id.clone(),
                        locked: false,
                        source: mod_source_of(def),
                        required_level: def.required_level,
                        group: def.groups.first().cloned().unwrap_or_default(),
                    });
                    continue;
                }
            }
            let affix = if p_count < rarity.max_prefixes() {
                p_count += 1;
                Affix::Prefix
            } else if s_count < rarity.max_suffixes() {
                s_count += 1;
                Affix::Suffix
            } else {
                continue;
            };
            rolls.push(Rolled {
                text: raw_line.to_string(),
                affix,
                id: format!("imported-{idx}"),
                locked: false,
                source: ModSource::Normal,
                required_level: ilvl.min(84),
                group: String::new(),
            });
        }

        Some((base.item_class.clone(), base.id.clone(), ilvl, rarity, rolls))
    }

    /// Mods this base can roll at `item_level`, with their effective weight.
    ///
    /// A mod qualifies when it is an ordinary `item`-domain modifier, its required level is
    /// at or below the item level, and its ordered spawn-weight table names one of the
    /// base's tags before any entry that excludes it. Desecrated (Well of Souls) modifiers
    /// are a separate pool: [`Self::desecrated_mods`] feeds `apply_desecrate` only.
    pub fn eligible(&self, base: &Base, item_level: u32) -> Vec<AffixDef> {
        let mut out = Vec::new();
        for m in &self.mods {
            if m.required_level > item_level {
                continue;
            }
            // Desecrated modifiers are applied, never rolled: Roll/Chaos/Essence must not
            // produce them (about one ring affix in ten would otherwise be Well of Souls).
            if !m.domain.eq_ignore_ascii_case("item") {
                continue;
            }
            // Spawn-weight tables are ordered and a zero excludes: `weight_of` stops at the
            // first entry naming one of the base's tags, so a narrow exclusion outranks a
            // broader tag listed after it.
            if weight_of(m, base).is_none() {
                continue;
            }
            out.push(m.clone());
        }
        out
    }

    /// Pool counts by affix, for the page's summary line.
    pub fn pool_counts(&self, base: &Base, item_level: u32) -> (usize, usize) {
        let pool = self.eligible(base, item_level);
        let prefixes = pool.iter().filter(|m| m.affix == Affix::Prefix).count();
        (prefixes, pool.len() - prefixes)
    }

    /// Eligible Essence-sourced modifiers for `base` at `item_level`.
    pub fn essence_mods(&self, base: &Base, item_level: u32) -> Vec<&AffixDef> {
        self.mods
            .iter()
            .filter(|m| {
                m.required_level <= item_level
                    && m.source_name.to_ascii_lowercase().contains("essence")
                    && weight_of(m, base).is_some()
            })
            .collect()
    }

    /// Eligible Desecrated-domain modifiers for `base` at `item_level`.
    pub fn desecrated_mods(&self, base: &Base, item_level: u32) -> Vec<&AffixDef> {
        self.mods
            .iter()
            .filter(|m| {
                m.required_level <= item_level
                    && m.domain.eq_ignore_ascii_case("desecrated")
                    && weight_of(m, base).is_some()
            })
            .collect()
    }
}

/// Deterministic LCG: a seeded simulator is reproducible in tests and in the UI.
pub struct Rng(u64);

impl Rng {
    /// Seed the generator. Any seed works: the multiplier is 1 mod 4 and the increment
    /// is odd, which gives a full 2^64 period from every starting state. (Forcing the
    /// state odd here would have made seeds 42 and 43 collide.)
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u32(&mut self) -> u32 {
        // Numerical Recipes LCG constants.
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as u32
    }

    fn below(&mut self, bound: u32) -> u32 {
        if bound == 0 { 0 } else { self.next_u32() % bound }
    }
}

/// A mod's spawn weight against one base, or `None` when the base cannot roll it.
///
/// A spawn-weight table is ordered: the first entry naming a tag the base carries decides,
/// and a weight of zero there is an exclusion. Scanning on past that zero (or for any
/// usable tag) re-admits variants the data reserves for other bases — both local damage
/// variants list their weapon tags, so a one-hand sword would roll the two-handed values
/// and vice versa.
fn weight_of(m: &AffixDef, base: &Base) -> Option<u32> {
    for (tag, weight) in &m.spawn_weights {
        if base.tags.iter().any(|carried| carried == tag) {
            // The first entry the base matches decides: a zero here is an exclusion, not a
            // reason to keep looking for a broader tag.
            return if *weight == 0 { None } else { Some(*weight) };
        }
    }
    None
}

/// Roll `count_prefixes` + `count_suffixes` affixes from the eligible pool.
///
/// Respects the two real constraints: at most the rarity's cap per affix side, and no
/// two affixes from the same modifier group.
pub fn simulate(
    catalog_ref: &Catalog,
    base: &Base,
    item_level: u32,
    rarity: ItemRarity,
    count_prefixes: usize,
    count_suffixes: usize,
    rng: &mut Rng,
) -> Vec<Rolled> {
    let pool = catalog_ref.eligible(base, item_level);
    let wanted_prefixes = count_prefixes.min(rarity.max_prefixes());
    let wanted_suffixes = count_suffixes.min(rarity.max_suffixes());

    let mut taken_groups: HashSet<String> = HashSet::new();
    let mut rolled: Vec<Rolled> = Vec::new();

    for (affix, wanted) in [(Affix::Prefix, wanted_prefixes), (Affix::Suffix, wanted_suffixes)] {
        for _ in 0..wanted {
            let candidates: Vec<(&AffixDef, u32)> = pool
                .iter()
                .filter(|m| m.affix == affix && !m.groups.iter().any(|g| taken_groups.contains(g)))
                .filter_map(|m| weight_of(m, base).map(|w| (m, w)))
                .collect();
            let total: u64 = candidates.iter().map(|(_, w)| u64::from(*w)).sum();
            if total == 0 {
                break;
            }
            let mut pick = u64::from(rng.below(total.min(u32::MAX as u64) as u32));
            let mut chosen: Option<&AffixDef> = None;
            for (candidate, weight) in &candidates {
                let weight = u64::from(*weight);
                if pick < weight {
                    chosen = Some(candidate);
                    break;
                }
                pick -= weight;
            }
            let Some(chosen) = chosen else { break };
            for group in &chosen.groups {
                taken_groups.insert(group.clone());
            }
            rolled.push(Rolled {
                text: display_mod_text(&chosen.text),
                affix,
                id: chosen.id.clone(),
                locked: false,
                source: mod_source_of(chosen),
                required_level: chosen.required_level,
                group: chosen.groups.first().cloned().unwrap_or_default(),
            });
        }
    }
    rolled
}

fn mod_source_of(m: &AffixDef) -> ModSource {
    if m.domain.eq_ignore_ascii_case("desecrated") {
        ModSource::Desecrated
    } else if m.source_name.to_ascii_lowercase().contains("essence") {
        ModSource::Essence
    } else {
        ModSource::Normal
    }
}

fn rolled_from(m: &AffixDef, source: ModSource) -> Rolled {
    Rolled {
        text: display_mod_text(&m.text),
        affix: m.affix,
        id: m.id.clone(),
        locked: false,
        source,
        required_level: m.required_level,
        group: m.groups.first().cloned().unwrap_or_default(),
    }
}

fn taken_groups_for(catalog_ref: &Catalog, current: &[Rolled]) -> HashSet<String> {
    let mut set = HashSet::new();
    for r in current {
        if !r.group.is_empty() {
            set.insert(r.group.clone());
        }
        if let Some(def) = catalog_ref.mods.iter().find(|m| m.id == r.id) {
            for g in &def.groups {
                set.insert(g.clone());
            }
        }
    }
    set
}

fn pick_weighted<'a>(candidates: &[(&'a AffixDef, u32)], rng: &mut Rng) -> Option<&'a AffixDef> {
    let total: u64 = candidates.iter().map(|(_, w)| u64::from(*w)).sum();
    if total == 0 {
        return None;
    }
    let mut pick = u64::from(rng.below(total.min(u32::MAX as u64) as u32));
    for (candidate, weight) in candidates {
        let weight = u64::from(*weight);
        if pick < weight {
            return Some(candidate);
        }
        pick -= weight;
    }
    None
}

fn fill_missing(
    catalog_ref: &Catalog,
    base: &Base,
    item_level: u32,
    rarity: ItemRarity,
    mut current: Vec<Rolled>,
    omen: CraftOmen,
    rng: &mut Rng,
) -> Vec<Rolled> {
    let pool = catalog_ref.eligible(base, item_level);
    let mut taken = taken_groups_for(catalog_ref, &current);
    for affix in [Affix::Prefix, Affix::Suffix] {
        if !omen.allows(affix) {
            continue;
        }
        let max_side = match affix {
            Affix::Prefix => rarity.max_prefixes(),
            Affix::Suffix => rarity.max_suffixes(),
        };
        let have = current.iter().filter(|r| r.affix == affix).count();
        for _ in have..max_side {
            let candidates: Vec<(&AffixDef, u32)> = pool
                .iter()
                .filter(|m| m.affix == affix && !m.groups.iter().any(|g| taken.contains(g)))
                .filter_map(|m| weight_of(m, base).map(|w| (m, w)))
                .collect();
            let Some(chosen) = pick_weighted(&candidates, rng) else { break };
            for g in &chosen.groups {
                taken.insert(g.clone());
            }
            current.push(rolled_from(chosen, mod_source_of(chosen)));
        }
    }
    current
}

/// Apply a Chaos Orb: preserves locked affixes (and opposite side when Sinistral/Dextral),
/// then refills open slots up to `rarity` caps.
pub fn apply_chaos(
    catalog_ref: &Catalog,
    base: &Base,
    item_level: u32,
    rarity: ItemRarity,
    current: &[Rolled],
    omen: CraftOmen,
    rng: &mut Rng,
) -> Vec<Rolled> {
    let kept: Vec<Rolled> = current
        .iter()
        .filter(|r| r.locked || !omen.allows(r.affix))
        .cloned()
        .collect();
    fill_missing(catalog_ref, base, item_level, rarity, kept, omen, rng)
}

/// Apply an Exalted Orb: adds one eligible normal modifier respecting `rarity` caps and `omen`.
pub fn apply_exalt(
    catalog_ref: &Catalog,
    base: &Base,
    item_level: u32,
    rarity: ItemRarity,
    current: &[Rolled],
    omen: CraftOmen,
    rng: &mut Rng,
) -> Option<Rolled> {
    let pool = catalog_ref.eligible(base, item_level);
    let taken = taken_groups_for(catalog_ref, current);
    let p_count = current.iter().filter(|r| r.affix == Affix::Prefix).count();
    let s_count = current.iter().filter(|r| r.affix == Affix::Suffix).count();
    let candidates: Vec<(&AffixDef, u32)> = pool
        .iter()
        .filter(|m| {
            m.domain == "item"
                && !m.source_name.to_ascii_lowercase().contains("essence")
                && omen.allows(m.affix)
                && match m.affix {
                    Affix::Prefix => p_count < rarity.max_prefixes(),
                    Affix::Suffix => s_count < rarity.max_suffixes(),
                }
                && !m.groups.iter().any(|g| taken.contains(g))
        })
        .filter_map(|m| weight_of(m, base).map(|w| (m, w)))
        .collect();
    let chosen = pick_weighted(&candidates, rng)?;
    Some(rolled_from(chosen, ModSource::Normal))
}

/// Apply an Orb of Annulment: removes one random unlocked modifier matching `omen`.
pub fn apply_annul(current: &[Rolled], omen: CraftOmen, rng: &mut Rng) -> Vec<Rolled> {
    let removable: Vec<usize> = current
        .iter()
        .enumerate()
        .filter(|(_, r)| !r.locked && omen.allows(r.affix))
        .map(|(i, _)| i)
        .collect();
    if removable.is_empty() {
        return current.to_vec();
    }
    let drop_idx = removable[rng.below(removable.len() as u32) as usize];
    current
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != drop_idx)
        .map(|(_, r)| r.clone())
        .collect()
}

/// Apply a specific Essence mod (preserving locked mods) and fill remaining Rare slots.
pub fn apply_essence(
    catalog_ref: &Catalog,
    base: &Base,
    item_level: u32,
    current: &[Rolled],
    essence_id: &str,
    rng: &mut Rng,
) -> Vec<Rolled> {
    let mut next: Vec<Rolled> = current.iter().filter(|r| r.locked).cloned().collect();
    if let Some(ess) = catalog_ref.mods.iter().find(|m| m.id == essence_id) {
        let taken = taken_groups_for(catalog_ref, &next);
        let side_count = next.iter().filter(|r| r.affix == ess.affix).count();
        let cap = match ess.affix {
            Affix::Prefix => ItemRarity::Rare.max_prefixes(),
            Affix::Suffix => ItemRarity::Rare.max_suffixes(),
        };
        if side_count < cap && !ess.groups.iter().any(|g| taken.contains(g)) {
            next.push(rolled_from(ess, ModSource::Essence));
        }
    }
    fill_missing(catalog_ref, base, item_level, ItemRarity::Rare, next, CraftOmen::None, rng)
}

/// Desecrate: add one eligible `desecrated` modifier respecting `rarity` caps and `omen`.
pub fn apply_desecrate(
    catalog_ref: &Catalog,
    base: &Base,
    item_level: u32,
    rarity: ItemRarity,
    current: &[Rolled],
    omen: CraftOmen,
    rng: &mut Rng,
) -> Option<Rolled> {
    let taken = taken_groups_for(catalog_ref, current);
    let p_count = current.iter().filter(|r| r.affix == Affix::Prefix).count();
    let s_count = current.iter().filter(|r| r.affix == Affix::Suffix).count();
    let candidates: Vec<(&AffixDef, u32)> = catalog_ref
        .desecrated_mods(base, item_level)
        .into_iter()
        .filter(|m| {
            omen.allows(m.affix)
                && match m.affix {
                    Affix::Prefix => p_count < rarity.max_prefixes(),
                    Affix::Suffix => s_count < rarity.max_suffixes(),
                }
                && !m.groups.iter().any(|g| taken.contains(g))
        })
        .filter_map(|m| weight_of(m, base).map(|w| (m, w)))
        .collect();
    let chosen = pick_weighted(&candidates, rng)?;
    Some(rolled_from(chosen, ModSource::Desecrated))
}

pub const MAX_CHAOS_SIM: u32 = 1000;

#[derive(Debug, Clone)]
pub struct ChaosSimResult {
    pub attempts: u32,
    pub hits: u32,
    pub hit_rate: f32,
    pub avg_attempts: Option<f32>,
    pub sample_hit: Option<Vec<Rolled>>,
}

/// Simulate up to [`MAX_CHAOS_SIM`] Chaos Orb rolls looking for `target_query` in rolled text.
#[allow(clippy::too_many_arguments)]
pub fn simulate_chaos_batch(
    catalog_ref: &Catalog,
    base: &Base,
    item_level: u32,
    rarity: ItemRarity,
    target_query: &str,
    locked: &[Rolled],
    omen: CraftOmen,
    attempts: u32,
    rng: &mut Rng,
) -> ChaosSimResult {
    let attempts = attempts.clamp(1, MAX_CHAOS_SIM);
    let needle = target_query.trim().to_ascii_lowercase();
    let mut hits = 0u32;
    let mut sample_hit = None;
    for _ in 0..attempts {
        let rolled = apply_chaos(catalog_ref, base, item_level, rarity, locked, omen, rng);
        let matched = !needle.is_empty()
            && rolled
                .iter()
                .any(|r| r.text.to_ascii_lowercase().contains(&needle));
        if matched {
            hits += 1;
            if sample_hit.is_none() {
                sample_hit = Some(rolled);
            }
        }
    }
    let hit_rate = hits as f32 / attempts as f32;
    let avg_attempts = (hits > 0).then(|| attempts as f32 / hits as f32);
    ChaosSimResult { attempts, hits, hit_rate, avg_attempts, sample_hit }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn catalog_ref() -> &'static Catalog {
        catalog()
    }

    fn a_ring() -> &'static Base {
        catalog_ref()
            .bases_of("Ring")
            .into_iter()
            .next()
            .expect("catalogue has rings")
    }

    #[test]
    fn markup_is_flattened_for_display() {
        assert_eq!(display_mod_text("[LowLife|Low Life]"), "Low Life");
        assert_eq!(display_mod_text("+(5-8) to [Strength|Strength]"), "+(5-8) to Strength");
        assert_eq!(display_mod_text("[Attack]"), "Attack");
        assert_eq!(display_mod_text("no markup here"), "no markup here");
        // Unbalanced input must not lose the tail.
        assert_eq!(display_mod_text("a [b|c"), "a [b|c");
    }

    #[test]
    fn rolled_text_has_no_markup() {
        let c = catalog_ref();
        let base = a_ring();
        for seed in 0..10 {
            let rolled = simulate(c, base, 90, ItemRarity::Rare, 3, 3, &mut Rng::new(seed));
            for roll in rolled {
                assert!(
                    !roll.text.contains('[') && !roll.text.contains(']'),
                    "markup leaked into {:?}",
                    roll.text
                );
            }
        }
    }

    #[test]
    fn catalogue_loads() {
        let c = catalog_ref();
        assert!(c.base_count() > 1000, "bases: {}", c.base_count());
        assert!(c.mod_count() > 2000, "mods: {}", c.mod_count());
        assert!(c.item_classes().contains(&"Ring"));
    }

    #[test]
    fn catalogue_hides_unreleased_and_not_for_sale_bases() {
        let c = catalog_ref();
        assert!(
            c.bases.iter().all(|b| !b.name.trim_start().starts_with("[DNT]")
                && !b.tags.iter().any(|t| t == "not_for_sale")),
            "the sandbox must not offer [DNT] or not_for_sale bases"
        );
    }

    #[test]
    fn item_level_gates_the_pool() {
        let c = catalog_ref();
        let base = a_ring();
        let (low_p, low_s) = c.pool_counts(base, 1);
        let (high_p, high_s) = c.pool_counts(base, 100);
        assert!(
            high_p + high_s > low_p + low_s,
            "a higher item level must not shrink the pool ({low_p}+{low_s} vs {high_p}+{high_s})"
        );
    }

    #[test]
    fn eligible_mods_respect_the_level_requirement() {
        let c = catalog_ref();
        let base = a_ring();
        for m in c.eligible(base, 20) {
            assert!(m.required_level <= 20, "{} requires {}", m.id, m.required_level);
        }
    }

    #[test]
    fn every_eligible_mod_matches_a_base_tag() {
        let c = catalog_ref();
        let base = a_ring();
        for m in c.eligible(base, 100) {
            assert!(weight_of(&m, base).is_some(), "{} has no effective weight", m.id);
        }
    }

    #[test]
    fn weight_of_follows_the_ordered_spawn_weight_table() {
        let base = Base {
            id: "test-one-hand-sword".into(),
            name: "Golden Blade".into(),
            item_class: "One Hand Sword".into(),
            tags: vec!["default".into(), "one_hand_weapon".into(), "sword".into()],
        };
        let mod_with = |weights: &[(&str, u32)]| AffixDef {
            id: "LocalAddedFireDamageTwoHand1".into(),
            affix: Affix::Prefix,
            domain: "item".into(),
            source_name: String::new(),
            tags: Vec::new(),
            required_level: 1,
            text: String::new(),
            groups: Vec::new(),
            spawn_weights: weights
                .iter()
                .map(|(tag, weight)| ((*tag).to_string(), *weight))
                .collect(),
        };

        // The exclusion is listed first, so the later `sword: 1` cannot re-admit the mod.
        let excluded = mod_with(&[("one_hand_weapon", 0), ("sword", 1), ("default", 0)]);
        assert_eq!(weight_of(&excluded, &base), None, "a listed exclusion must stop the lookup");
        // An inclusion listed first still wins over a later zero.
        assert_eq!(weight_of(&mod_with(&[("sword", 2), ("default", 0)]), &base), Some(2));
        // A table naming none of the base's tags is not eligible.
        assert_eq!(weight_of(&mod_with(&[("bow", 1), ("default", 0)]), &base), None);
        // `default: 0` alone (every essence-sourced entry) excludes every base.
        assert_eq!(weight_of(&mod_with(&[("default", 0)]), &base), None);
    }

    #[test]
    fn the_roll_pool_excludes_desecrated_modifiers() {
        let c = catalog_ref();
        let base = a_ring();
        for m in c.eligible(base, 100) {
            assert_eq!(m.domain, "item", "{} is a Well of Souls modifier, not a roll", m.id);
        }
        for (m, _) in c.eligible_pool(base, 100) {
            assert_eq!(m.domain, "item", "{} leaked into the weighted pool", m.id);
        }
        // The desecrated set keeps its own path; only the shared Roll/Chaos/Essence pool
        // is narrowed.
        assert!(!c.desecrated_mods(base, 100).is_empty(), "a ring has Well of Souls modifiers");
        for seed in 0..10 {
            let rolled = simulate(c, base, 80, ItemRarity::Rare, 3, 3, &mut Rng::new(seed));
            assert!(
                rolled.iter().all(|r| r.source != ModSource::Desecrated),
                "seed {seed} rolled a desecrated modifier: {rolled:?}"
            );
        }
    }

    #[test]
    fn rolls_respect_the_rarity_caps() {
        let c = catalog_ref();
        let base = a_ring();
        let mut rng = Rng::new(7);
        let rolled = simulate(c, base, 80, ItemRarity::Magic, 3, 3, &mut rng);
        let prefixes = rolled.iter().filter(|r| r.affix == Affix::Prefix).count();
        let suffixes = rolled.iter().filter(|r| r.affix == Affix::Suffix).count();
        assert!(prefixes <= 1 && suffixes <= 1, "magic caps at one of each: {rolled:?}");
    }

    #[test]
    fn rolls_never_repeat_a_modifier_group() {
        let c = catalog_ref();
        let base = a_ring();
        for seed in 0..25 {
            let mut rng = Rng::new(seed);
            let rolled = simulate(c, base, 100, ItemRarity::Rare, 3, 3, &mut rng);
            let mut seen: HashSet<String> = HashSet::new();
            for roll in &rolled {
                let def = c.mods.iter().find(|m| m.id == roll.id).expect("rolled mod exists");
                for group in &def.groups {
                    assert!(
                        seen.insert(group.clone()),
                        "group {group} rolled twice with seed {seed}: {rolled:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_seed_reproduces_the_same_roll() {
        let c = catalog_ref();
        let base = a_ring();
        let first = simulate(c, base, 80, ItemRarity::Rare, 3, 3, &mut Rng::new(42));
        let second = simulate(c, base, 80, ItemRarity::Rare, 3, 3, &mut Rng::new(42));
        assert_eq!(first, second);
        let different = simulate(c, base, 80, ItemRarity::Rare, 3, 3, &mut Rng::new(43));
        assert_ne!(first, different, "a different seed should give a different roll");
    }

    #[test]
    fn rare_can_reach_six_affixes() {
        let c = catalog_ref();
        let base = a_ring();
        let mut best = 0;
        for seed in 0..40 {
            let rolled = simulate(c, base, 100, ItemRarity::Rare, 3, 3, &mut Rng::new(seed));
            best = best.max(rolled.len());
        }
        assert_eq!(best, 6, "a rare on a rich base should reach 3+3");
    }

    #[test]
    fn an_empty_pool_rolls_nothing() {
        // An item level of zero cannot satisfy any required level above zero.
        let c = catalog_ref();
        let base = a_ring();
        let rolled = simulate(c, base, 0, ItemRarity::Rare, 3, 3, &mut Rng::new(1));
        assert!(rolled.is_empty(), "got {rolled:?}");
    }

    #[test]
    fn exalt_annul_desecrate_and_chaos_sim_work() {
        let c = catalog_ref();
        let base = a_ring();
        let mut rng = Rng::new(11);

        // Exalt + Sinistral forces prefix; Dextral forces suffix.
        let p = apply_exalt(c, base, 82, ItemRarity::Rare, &[], CraftOmen::Sinistral, &mut rng)
            .expect("prefix exalt");
        assert_eq!(p.affix, Affix::Prefix);
        let s = apply_exalt(c, base, 82, ItemRarity::Rare, &[p.clone()], CraftOmen::Dextral, &mut rng)
            .expect("suffix exalt");
        assert_eq!(s.affix, Affix::Suffix);

        // Annul preserves locked mods.
        let mut locked_p = p.clone();
        locked_p.locked = true;
        let after_annul = apply_annul(&[locked_p.clone(), s.clone()], CraftOmen::None, &mut rng);
        assert_eq!(after_annul.len(), 1);
        assert_eq!(after_annul[0].id, locked_p.id);

        // Desecrate adds a desecrated modifier when available.
        let des = apply_desecrate(c, base, 82, ItemRarity::Rare, &[], CraftOmen::None, &mut rng);
        if let Some(d) = des {
            assert_eq!(d.source, ModSource::Desecrated);
        }

        // Chaos simulation caps at MAX_CHAOS_SIM and finds common stats like Life.
        let sim = simulate_chaos_batch(
            c,
            base,
            82,
            ItemRarity::Rare,
            "Life",
            &[],
            CraftOmen::None,
            5000,
            &mut Rng::new(7),
        );
        assert_eq!(sim.attempts, MAX_CHAOS_SIM);
        assert!(sim.hits > 0 && sim.sample_hit.is_some());
    }

    /// CRAFT-1: every essence-sourced modifier in the bundled catalogue carries only a
    /// `default: 0` spawn weight, and nothing in the repo maps an essence to the item
    /// classes that can use it (that export, `poe2db-essence-modifiers.json`, is not
    /// bundled). [`Catalog::essence_mods`] therefore returns nothing for every base, so the
    /// Essence action cannot apply a modifier.
    ///
    /// Ignored rather than deleted: the expectation stays in the suite for when the mapping
    /// lands. Dropping the weight gate instead would offer all 188 essences on every base,
    /// which is worse than offering none.
    #[test]
    #[ignore = "CRAFT-1: the bundle has no essence-to-base mapping, so no essence is eligible on any base"]
    fn every_base_has_the_essences_it_can_use() {
        let c = catalog_ref();
        let base = a_ring();
        assert!(!c.essence_mods(base, 82).is_empty(), "rings have essence mods");
    }

    #[test]
    fn import_from_item_maps_base_ilvl_and_mods() {
        let raw = "Item Class: Rings\nRarity: Rare\nDoom Band\nSapphire Ring\n--------\nItem Level: 82\n--------\n+25% to Cold Resistance (implicit)\n--------\n+65 to maximum Life\n+30% to Fire Resistance\n";
        let item = crate::itemtext::parse(raw).expect("clipboard item parses");
        let c = catalog_ref();
        let (class, base_id, ilvl, rarity, rolls) =
            c.import_from_item(&item).expect("sapphire ring maps to catalogue base");
        assert_eq!(class, "Ring");
        assert!(!base_id.is_empty());
        assert_eq!(ilvl, 82);
        assert_eq!(rarity, ItemRarity::Rare);
        assert_eq!(rolls.len(), 2);
        let base = c.base(&base_id).unwrap();
        assert!(!c.eligible_pool(base, ilvl).is_empty());
    }
}

