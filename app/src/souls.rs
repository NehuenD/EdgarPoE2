//! Well of Souls: the desecrated modifiers the panel offers.
//!
//! The panel presents a few named modifiers and nothing about what they do. This reads
//! them off the screen with OCR and looks them up in the bundled catalogue — 2,011
//! modifiers with their text, stat ranges and required level — so the choice can be made
//! on the numbers rather than on a name.
//!
//! Matching is token-overlap against the modifier's name, type and text. It is
//! deliberately fuzzy: OCR drops punctuation, splits words and misreads the odd glyph,
//! so an exact match would fail on anything real.

use std::sync::OnceLock;

use serde::Deserialize;

use crate::crafting::display_mod_text;

const SOULS_JSON: &str = include_str!("../data/souls/well-of-souls-repoe.json");

#[derive(Debug, Clone)]
pub struct SoulsMod {
    #[allow(dead_code)] // kept for de-duplication and future tier grouping
    pub id: String,
    /// `Amanamu's`, `of Celebration` — the name the panel shows.
    pub name: String,
    pub kind: String,
    pub generation: String,
    pub level: u32,
    /// Display text, markup already flattened.
    pub text: String,
    /// `(stat id, min, max)`.
    pub stats: Vec<(String, f32, f32)>,
    pub groups: Vec<String>,
    pub implicit_tags: Vec<String>,
}

impl SoulsMod {
    /// `+40 to 60` style range for the first stat, when it has one.
    pub fn range(&self) -> Option<String> {
        let (_, min, max) = self.stats.first()?;
        if (min - max).abs() < f32::EPSILON {
            Some(format!("{min}"))
        } else {
            Some(format!("{min}–{max}"))
        }
    }
}

#[derive(Debug, Deserialize)]
struct RawFile {
    #[serde(rename = "Mods", default)]
    mods: Vec<RawMod>,
}

#[derive(Debug, Deserialize)]
struct RawMod {
    #[serde(rename = "Id", default)]
    id: String,
    #[serde(rename = "Name", default)]
    name: String,
    #[serde(rename = "Type", default)]
    kind: String,
    #[serde(rename = "GenerationType", default)]
    generation: String,
    #[serde(rename = "RequiredLevel", default)]
    level: u32,
    #[serde(rename = "Text", default)]
    text: String,
    #[serde(rename = "Stats", default)]
    stats: Vec<RawStat>,
    #[serde(rename = "Groups", default)]
    groups: Vec<String>,
    #[serde(rename = "ImplicitTags", default)]
    implicit_tags: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct RawStat {
    #[serde(rename = "Id", default)]
    id: String,
    #[serde(rename = "Min", default)]
    min: f32,
    #[serde(rename = "Max", default)]
    max: f32,
}

static MODS: OnceLock<Vec<SoulsMod>> = OnceLock::new();

pub fn mods() -> &'static [SoulsMod] {
    MODS.get_or_init(|| match serde_json::from_str::<RawFile>(SOULS_JSON) {
        Ok(raw) => raw
            .mods
            .into_iter()
            .filter(|m| !m.name.is_empty() && !m.text.is_empty())
            .filter(|m| m.generation != "unique" && m.generation != "corrupted")
            .map(|m| SoulsMod {
                id: m.id,
                name: m.name,
                kind: m.kind,
                generation: m.generation,
                level: m.level,
                text: display_mod_text(&m.text),
                stats: m.stats.into_iter().map(|s| (s.id, s.min, s.max)).collect(),
                groups: m.groups,
                implicit_tags: m.implicit_tags,
            })
            .collect(),
        Err(error) => {
            // Loud: an empty catalogue looks exactly like a panel with no matches.
            eprintln!("souls: the bundled catalogue failed to parse: {error}");
            Vec::new()
        }
    })
}

/// A modifier plus how well it matched.
#[derive(Debug, Clone, PartialEq)]
pub struct Match {
    pub index: usize,
    pub score: f32,
}

/// Split text into comparable words: lowercased, punctuation dropped.
fn tokens(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| word.len() > 1)
        .map(str::to_string)
        .collect()
}

/// How much of `line`'s vocabulary appears in `haystack` (0.0 – 1.0).
///
/// Exact matches are tried first because they are the common case and cost nothing; a
/// word only falls back to the near-match scan when it is long enough for one misread
/// glyph to be plausible.
fn containment(line: &[String], haystack: &[String]) -> f32 {
    if line.is_empty() || haystack.is_empty() {
        return 0.0;
    }
    let hits = line
        .iter()
        .filter(|word| {
            haystack.iter().any(|other| other == *word)
                || (word.chars().count() >= 5
                    && haystack.iter().any(|other| near_word(word, other)))
        })
        .count();
    hits as f32 / line.len() as f32
}

/// True when two words are the same but for a misread glyph or two.
///
/// OCR loses characters on stylised game text: `Damage` reads as `Darnage`, `increased`
/// as `increesed`. Comparing exactly throws the whole line away for that, which is why
/// this exists. The budget scales with length — two edits on a short word is a different
/// word, so only long words get that much rope.
fn near_word(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let (short, long) = if a.len() <= b.len() { (&a, &b) } else { (&b, &a) };
    if short.len() < 5 || long.len() - short.len() > 2 {
        return false;
    }
    // A six-letter word can take two misread glyphs (`Damage` -> `Darnage`); a five-letter
    // one gets a single character of slack before it stops being the same word.
    let budget = if short.len() >= 6 { 2 } else { 1 };
    edit_distance_at_most(short, long, budget)
}

/// Two-row Levenshtein with a budget, so a mismatch can bail out early.
fn edit_distance_at_most(a: &[char], b: &[char], limit: usize) -> bool {
    let mut previous: Vec<usize> = (0..=b.len()).collect();
    let mut current = vec![0usize; b.len() + 1];
    for i in 1..=a.len() {
        current[0] = i;
        let mut row_min = current[0];
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            current[j] = (previous[j] + 1)
                .min(current[j - 1] + 1)
                .min(previous[j - 1] + cost);
            row_min = row_min.min(current[j]);
        }
        if row_min > limit {
            return false;
        }
        std::mem::swap(&mut previous, &mut current);
    }
    previous[b.len()] <= limit
}

/// Match recognised lines against the catalogue.
///
/// Precision matters more than recall: a wrong answer about what an offer does is worse
/// than no answer. A line must therefore clear three bars before it counts — enough words
/// to carry meaning, a digit (every modifier has a number in it), and a high share of its
/// vocabulary in one entry. Loosening any of these made everyday screen text match.
pub fn match_lines(lines: &[&str], threshold: f32, limit: usize) -> Vec<Match> {
    let catalogue = mods();
    let vocabulary: Vec<Vec<String>> = catalogue
        .iter()
        .map(|m| {
            let mut words = tokens(&m.name);
            words.extend(tokens(&m.kind));
            words.extend(tokens(&m.text));
            words.sort_unstable();
            words.dedup();
            words
        })
        .collect();

    let mut best: Vec<Match> = Vec::new();
    for line in lines {
        let words = tokens(line);
        // Short lines and lines without a number are not modifier text.
        if words.len() < 4 || !line.chars().any(|c| c.is_ascii_digit()) {
            continue;
        }
        for (index, haystack) in vocabulary.iter().enumerate() {
            let score = containment(&words, haystack);
            // Three words of overlap is the least that means anything: one or two common
            // words ("increased", "damage") appear in hundreds of entries, and near-matching
            // made that easier to hit by accident.
            if score >= threshold && score * words.len() as f32 >= 3.0 {
                best.push(Match { index, score });
            }
        }
    }

    // Keep each modifier once, at its best score, then rank.
    //
    // Collapsing has to happen before the ranking: one modifier can match two lines (the
    // tiers of a family share their wording) at different scores, and sorting by score
    // first separates those two entries, so only de-duplicating neighbours left both in
    // the list and halved the offers shown.
    best.sort_by(|a, b| {
        a.index
            .cmp(&b.index)
            .then_with(|| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal))
    });
    best.dedup_by_key(|m| m.index);
    best.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.index.cmp(&b.index))
    });
    best.truncate(limit);
    best
}

/// Desecration currency tier (Gnawed / Preserved / Ancient).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DesecrateTier {
    #[default]
    All,
    Gnawed,
    Preserved,
    Ancient,
}

impl DesecrateTier {
    pub const ALL: [Self; 4] = [Self::All, Self::Gnawed, Self::Preserved, Self::Ancient];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Gnawed => "Gnawed",
            Self::Preserved => "Preserved",
            Self::Ancient => "Ancient",
        }
    }

    /// Desecration tiers are level bands, not overlapping gates: each tier owns the range
    /// the catalogue splits at (1–55 / 56–78 / 79+), so picking one never repeats another's
    /// modifiers and every modifier falls in exactly one.
    pub fn matches_level(self, level: u32) -> bool {
        match self {
            Self::All => true,
            Self::Gnawed => level <= 55,
            Self::Preserved => (56..=78).contains(&level),
            Self::Ancient => level >= 79,
        }
    }
}

/// Abyssal Omen filter for Well of Souls pools.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OmenFilter {
    #[default]
    All,
    Amanamu,
    Kurgal,
    Ulaman,
    Lightless,
}

impl OmenFilter {
    pub const ALL: [Self; 5] = [
        Self::All,
        Self::Amanamu,
        Self::Kurgal,
        Self::Ulaman,
        Self::Lightless,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Amanamu => "Amanamu",
            Self::Kurgal => "Kurgal",
            Self::Ulaman => "Ulaman",
            Self::Lightless => "Lightless",
        }
    }

    pub fn matches(self, m: &SoulsMod) -> bool {
        let name = m.name.to_ascii_lowercase();
        let has_tag = |tag: &str| m.implicit_tags.iter().any(|t| t.eq_ignore_ascii_case(tag));
        match self {
            Self::All => true,
            Self::Amanamu => name.contains("amanamu") || has_tag("amanamu_mod"),
            Self::Kurgal => name.contains("kurgal") || has_tag("kurgal_mod"),
            Self::Ulaman => name.contains("ulaman") || has_tag("ulaman_mod"),
            Self::Lightless => name.contains("lightless"),
        }
    }
}

/// Curated common `ImplicitTags` surfaced as quick filter chips.
pub fn top_tags() -> &'static [&'static str] {
    &[
        "damage",
        "elemental",
        "attack",
        "caster",
        "defences",
        "life",
        "mana",
        "energy_shield",
        "armour",
        "evasion",
        "physical",
        "fire",
        "cold",
        "lightning",
        "critical",
        "speed",
        "resistance",
        "ailment",
        "gem",
    ]
}

/// Filter a slice of catalogue indices by currency tier, omen, tag, affix side, and text query.
pub fn filter_indices(
    base: &[usize],
    tier: DesecrateTier,
    omen: OmenFilter,
    tag: Option<&str>,
    affix: Option<&str>,
    query: &str,
) -> Vec<usize> {
    let catalogue = mods();
    let needle = query.trim().to_ascii_lowercase();
    base.iter()
        .copied()
        .filter(|&idx| {
            let Some(m) = catalogue.get(idx) else { return false };
            if !tier.matches_level(m.level) || !omen.matches(m) {
                return false;
            }
            if let Some(t) = tag {
                if !m.implicit_tags.iter().any(|it| it.eq_ignore_ascii_case(t)) {
                    return false;
                }
            }
            if let Some(side) = affix {
                if !m.generation.eq_ignore_ascii_case(side) {
                    return false;
                }
            }
            if !needle.is_empty() {
                let hit = m.name.to_ascii_lowercase().contains(&needle)
                    || m.text.to_ascii_lowercase().contains(&needle)
                    || m.kind.to_ascii_lowercase().contains(&needle);
                if !hit {
                    return false;
                }
            }
            true
        })
        .collect()
}

/// One modifier family grouped across its tiers (highest tier first).
#[derive(Debug, Clone)]
pub struct ModFamily {
    pub key: String,
    pub top_index: usize,
    pub tiers: Vec<usize>,
}

/// Group modifier indices by `(generation, primary group or type)` sorted with highest-level tier first.
pub fn group_families(indices: &[usize]) -> Vec<ModFamily> {
    let catalogue = mods();
    let mut map: std::collections::BTreeMap<String, Vec<usize>> = std::collections::BTreeMap::new();
    for &idx in indices {
        let Some(m) = catalogue.get(idx) else { continue };
        let group = m
            .groups
            .first()
            .filter(|g| !g.is_empty())
            .cloned()
            .unwrap_or_else(|| m.kind.clone());
        let key = format!("{}:{}:{}", m.generation, group, m.name);
        map.entry(key).or_default().push(idx);
    }
    let mut out: Vec<ModFamily> = map
        .into_iter()
        .map(|(key, mut tiers)| {
            tiers.sort_by(|&a, &b| {
                catalogue[b]
                    .level
                    .cmp(&catalogue[a].level)
                    .then_with(|| a.cmp(&b))
            });
            let top_index = tiers[0];
            ModFamily { key, top_index, tiers }
        })
        .collect();
    out.sort_by(|a, b| {
        catalogue[b.top_index]
            .level
            .cmp(&catalogue[a.top_index].level)
            .then_with(|| catalogue[a.top_index].name.cmp(&catalogue[b.top_index].name))
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_catalogue_loads() {
        let all = mods();
        assert!(all.len() > 1500, "modifiers: {}", all.len());
        assert!(all.iter().any(|m| m.name == "Amanamu's"), "expected the Amanamu family");
        assert!(all.iter().all(|m| !m.text.contains('[')), "markup should be flattened");
    }

    #[test]
    fn a_modifiers_own_text_matches_itself() {
        let all = mods();
        let target = all
            .iter()
            .find(|m| m.name == "Amanamu's" && m.text.contains("Fully Broken Armour"))
            .expect("the sample modifier exists");
        let found = match_lines(&[target.text.as_str()], 0.8, 5);
        assert!(!found.is_empty(), "no match for {:?}", target.text);
        assert_eq!(all[found[0].index].id, target.id, "top match should be the same modifier");
    }

    #[test]
    fn ocr_noise_still_matches() {
        // A realistic reading: punctuation lost, a word split, a glyph misread.
        let lines = ["41-59% increased Damage against Enemies with Fully Broken Annour"];
        let found = match_lines(&lines, 0.6, 5);
        assert!(!found.is_empty(), "should tolerate OCR noise");
        assert!(found[0].score >= 0.6);
    }

    #[test]
    fn one_misread_glyph_per_word_is_tolerated() {
        // "Darnage" is one glyph away from "Damage", so an exact-only comparison scores
        // 9/10 = 0.9 and the bar below is 0.95: only the near-match can clear it.
        let all = mods();
        let target = all
            .iter()
            .find(|m| m.text.contains("Fully Broken Armour"))
            .expect("the sample modifier exists");
        let noisy = "41-59% increased Darnage against Enemies with Fully Broken Armour";
        assert!(!noisy.contains("Damage"));
        let found = match_lines(&[noisy], 0.95, 5);
        assert!(!found.is_empty(), "one glyph on a long word should still match");
        assert_eq!(all[found[0].index].id, target.id);
    }

    #[test]
    fn the_near_match_budget_scales_with_word_length() {
        assert!(near_word("darnage", "damage"), "a real misread is two glyphs");
        assert!(near_word("armour", "annour"), "and so is this one");
        assert!(near_word("damage", "damages"), "a dropped letter is one edit");
        assert!(near_word("resistances", "rcsistanccs"), "long words get two edits");
        assert!(!near_word("resistances", "rxsisxxnces"), "three edits is too far");
        assert!(!near_word("fire", "fore"), "short words are never near-matched");
        assert!(!near_word("damage", "taking"), "three edits is not a misreading");
    }

    #[test]
    fn unrelated_panel_text_does_not_match() {
        // Taken from a real full-screen read of a map panel.
        let lines = [
            "MAP OBJECTIVES",
            "Complete all Breach Hives",
            "Travel to The Withered Willow",
            "MAP CONTENT",
        ];
        let found = match_lines(&lines, 0.75, 5);
        assert!(found.is_empty(), "unrelated text produced {found:?}");
    }

    #[test]
    fn short_lines_are_ignored() {
        // One word is not evidence of anything.
        assert!(match_lines(&["Amanamu's"], 0.5, 5).is_empty());
    }

    #[test]
    fn everyday_screen_text_does_not_match() {
        // Captured from a full-screen read of a desktop: no numbers, no modifier wording.
        let lines = [
            "New Session",
            "Reverse engineering an overlay",
            "Application Edit",
            "FPS 114",
            "I GPU | CPU",
        ];
        let found = match_lines(&lines, 0.75, 5);
        assert!(found.is_empty(), "desktop text produced {found:?}");
    }

    #[test]
    fn a_line_without_a_number_is_not_modifier_text() {
        let lines = ["increased Damage against Enemies with Fully Broken Armour"];
        assert!(match_lines(&lines, 0.6, 5).is_empty(), "no numbers, no match");
    }

    #[test]
    fn results_are_ranked_and_deduplicated() {
        let all = mods();
        let target = &all[0];
        let found = match_lines(&[target.text.as_str()], 0.5, 10);
        let mut seen = std::collections::HashSet::new();
        for m in &found {
            assert!(seen.insert(m.index), "duplicate modifier in results");
        }
        for pair in found.windows(2) {
            assert!(pair[0].score >= pair[1].score, "results should be ranked");
        }
    }

    #[test]
    fn a_modifier_that_matches_two_lines_is_listed_once() {
        // The panel shows several tiers of one family and their wording is shared, so the
        // same modifier scores 1.0 against one line and 0.8 against the other. Ranking
        // before de-duplicating left a second copy of it in the twelve-item list.
        let lines = [
            "(41-59)% increased Damage against Enemies with Fully Broken Armour",
            "(86-99)% increased Damage against Enemies with Fully Broken Armour",
        ];
        let found = match_lines(&lines, 0.6, 12);
        assert!(found.len() >= 3, "the family should still match: {found:?}");
        let mut seen = std::collections::HashSet::new();
        for m in &found {
            assert!(seen.insert(m.index), "modifier {} listed twice: {found:?}", m.index);
        }
        for pair in found.windows(2) {
            assert!(pair[0].score >= pair[1].score, "results should be ranked: {found:?}");
        }
    }

    #[test]
    fn desecration_tiers_do_not_overlap() {
        for level in [0u32, 1, 54, 55, 56, 77, 78, 79, 82, 100] {
            let mut matching: Vec<&str> = Vec::new();
            for tier in DesecrateTier::ALL {
                if tier != DesecrateTier::All && tier.matches_level(level) {
                    matching.push(tier.label());
                }
            }
            assert_eq!(matching.len(), 1, "level {level} must fall in exactly one tier");
        }
        assert!(DesecrateTier::All.matches_level(1) && DesecrateTier::All.matches_level(100));
    }

    #[test]
    fn a_stat_range_is_readable() {
        let all = mods();
        let with_range = all.iter().find(|m| m.stats.len() == 1).expect("a single-stat mod");
        let range = with_range.range().expect("a range");
        assert!(range.contains('–') || range.parse::<f32>().is_ok(), "unexpected range {range}");
    }

    #[test]
    fn omen_tier_tag_and_family_filters_work() {
        let all: Vec<usize> = (0..mods().len()).collect();
        let amanamu = filter_indices(&all, DesecrateTier::All, OmenFilter::Amanamu, None, None, "");
        assert!(!amanamu.is_empty());
        assert!(amanamu.iter().all(|&i| OmenFilter::Amanamu.matches(&mods()[i])));
        assert!(amanamu.iter().all(|&i| !mods()[i].name.contains("Kurgal")));

        let gnawed = filter_indices(&amanamu, DesecrateTier::Gnawed, OmenFilter::Amanamu, Some("damage"), None, "");
        assert!(gnawed.iter().all(|&i| mods()[i].level <= 55));
        assert!(gnawed.iter().all(|&i| mods()[i].implicit_tags.iter().any(|t| t == "damage")));

        let families = group_families(&all);
        assert!(!families.is_empty());
        for fam in families.iter().take(20) {
            assert_eq!(fam.top_index, fam.tiers[0]);
            for w in fam.tiers.windows(2) {
                assert!(mods()[w[0]].level >= mods()[w[1]].level);
            }
        }
    }
}
