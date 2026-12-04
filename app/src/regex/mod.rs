//! PoE2 search-regex generation.
//!
//! PoE2's stash/vendor search box understands a small regex dialect:
//! - `"text"` — a quoted term; inside the quotes `|` is OR and a leading `!` negates
//! - several space-separated quoted groups must **all** match (AND)
//! - `[3-9]` character classes and `.` wildcards work inside a term
//!
//! A generated search is therefore a list of quoted groups joined by spaces. These
//! functions are pure string transforms, which is why they are the most heavily
//! unit-tested part of the app.

mod builder;
mod generate;
mod number;

#[cfg(test)]
mod golden;

#[allow(unused_imports)] // `Selected` is used by the builder's own tests
pub use builder::{Builder, BuilderMode, Selected, TABLET_TYPES};
#[allow(unused_imports)] // re-exported for the builder UI
pub use generate::{
    AffixOption, Rarity, generate_relic_regex, generate_tablet_regex, generate_vendor_regex,
    generate_waystone_regex,
};
#[allow(unused_imports)] // re-exported for the builder UI
pub use number::{generate_bounded_value_regex, generate_number_range_regex, generate_number_regex};

use serde::Deserialize;

use crate::config::write_atomic;
use crate::paths;

#[allow(dead_code)] // consumed by the builder UI in the next milestone
const TABLET_JSON: &str = include_str!("../../data/regex/Generated.Tablet.min.json");
#[allow(dead_code)]
const WAYSTONE_JSON: &str = include_str!("../../data/regex/Generated.Waystone.min.json");
#[allow(dead_code)]
const RELIC_JSON: &str = include_str!("../../data/regex/Generated.Relic.json");

/// Which builder a modifier list came from.
#[allow(dead_code)] // all three are reachable once the builder screens land
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Tablet,
    Waystone,
    Relic,
}

#[derive(Debug, Deserialize)]
struct TokenFile {
    tokens: Vec<Token>,
}

#[derive(Debug, Deserialize)]
struct Token {
    #[serde(default)]
    id: i64,
    #[serde(default)]
    regex: String,
    #[serde(default, rename = "rawText")]
    raw_text: String,
    #[serde(default)]
    options: Option<TokenOptions>,
}

#[derive(Debug, Deserialize)]
struct TokenOptions {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    prefix: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct RelicRow {
    #[serde(default)]
    name: String,
    #[serde(default)]
    regex: String,
    #[serde(default)]
    affix: String,
    #[serde(default)]
    ranges: Vec<Vec<i64>>,
}

/// One selectable modifier, as shown in a builder.
#[derive(Debug, Clone, PartialEq)]
pub struct Modifier {
    pub id: i64,
    /// Human label, e.g. "Profane - Monsters deal (5-20)% of Damage as Extra Chaos".
    pub name: String,
    /// The fragment the search needs, e.g. "a chaos".
    pub regex: String,
    /// "PREFIX" / "SUFFIX" / "".
    pub affix: String,
    /// Allowed value ranges; `[lo, hi]` pairs.
    pub ranges: Vec<(i64, i64)>,
}

/// The builder catalogue for one mode: prefixes first, then suffixes, then by name.
#[allow(dead_code)]
pub fn modifiers(mode: Mode) -> Vec<Modifier> {
    match mode {
        Mode::Tablet | Mode::Waystone => {
            let json = if mode == Mode::Tablet { TABLET_JSON } else { WAYSTONE_JSON };
            let json = json.strip_prefix('\u{feff}').unwrap_or(json);
            let Ok(file) = serde_json::from_str::<TokenFile>(json) else {
                return Vec::new();
            };
            let mut out: Vec<Modifier> = file
                .tokens
                .into_iter()
                .map(|t| {
                    let options = t.options.as_ref();
                    let raw = t.raw_text.trim();
                    let name = match options.and_then(|o| o.name.as_deref()).filter(|s| !s.is_empty()) {
                        Some(n) => format!("{n} - {raw}"),
                        None => raw.to_string(),
                    };
                    let affix = match options.and_then(|o| o.prefix) {
                        Some(true) => "PREFIX".to_string(),
                        Some(false) => "SUFFIX".to_string(),
                        None => String::new(),
                    };
                    Modifier { id: t.id, name, regex: t.regex, affix, ranges: Vec::new() }
                })
                .collect();
            sort_modifiers(&mut out);
            out
        }
        Mode::Relic => {
            let json = RELIC_JSON.strip_prefix('\u{feff}').unwrap_or(RELIC_JSON);
            let Ok(rows) = serde_json::from_str::<Vec<RelicRow>>(json) else {
                return Vec::new();
            };
            let mut out: Vec<Modifier> = rows
                .into_iter()
                .map(|r| Modifier {
                    id: 0,
                    name: r.name,
                    regex: r.regex,
                    affix: r.affix,
                    ranges: r
                        .ranges
                        .into_iter()
                        .filter_map(|p| match p.as_slice() {
                            [lo, hi] => Some((*lo, *hi)),
                            [one] => Some((*one, *one)),
                            _ => None,
                        })
                        .collect(),
                })
                .collect();
            sort_modifiers(&mut out);
            out
        }
    }
}

/// Stable order: prefixes first, then suffixes, then by name.
fn sort_modifiers(list: &mut [Modifier]) {
    list.sort_by(|a, b| a.affix.cmp(&b.affix).then_with(|| a.name.cmp(&b.name)));
}

// ------------------------------------------------------------------- presets

/// One named preset row: a label plus up to eight saved searches.
#[derive(Debug, Clone, Default, Deserialize, serde::Serialize)]
#[serde(default)]
pub struct Preset {
    #[serde(rename = "Name")]
    pub name: String,
    #[serde(rename = "Category")]
    pub category: String,
    #[serde(rename = "Regex1")]
    pub regex1: String,
    #[serde(rename = "Regex2")]
    pub regex2: String,
    #[serde(rename = "Regex3")]
    pub regex3: String,
    #[serde(rename = "Regex4")]
    pub regex4: String,
    #[serde(rename = "Regex5")]
    pub regex5: String,
    #[serde(rename = "Regex6")]
    pub regex6: String,
    #[serde(rename = "Regex7")]
    pub regex7: String,
    #[serde(rename = "Regex8")]
    pub regex8: String,
    #[serde(rename = "IsEnabled")]
    pub is_enabled: bool,
}

impl Preset {
    /// Slots 1..=8 by index, so hotkey N and slot N agree.
    pub fn slot(&self, index: usize) -> &str {
        match index {
            1 => &self.regex1,
            2 => &self.regex2,
            3 => &self.regex3,
            4 => &self.regex4,
            5 => &self.regex5,
            6 => &self.regex6,
            7 => &self.regex7,
            8 => &self.regex8,
            _ => "",
        }
    }

    #[allow(dead_code)] // used by preset editing
    pub fn set_slot(&mut self, index: usize, value: String) {
        match index {
            1 => self.regex1 = value,
            2 => self.regex2 = value,
            3 => self.regex3 = value,
            4 => self.regex4 = value,
            5 => self.regex5 = value,
            6 => self.regex6 = value,
            7 => self.regex7 = value,
            8 => self.regex8 = value,
            _ => {}
        }
    }

    /// True when the slot holds something worth pasting.
    ///
    /// Hand-edited files can still leave empty slots or `"Regex number N"`
    /// placeholders; those are not searches.
    pub fn slot_is_usable(&self, index: usize) -> bool {
        let text = self.slot(index).trim();
        !text.is_empty() && !text.starts_with("Regex number")
    }
}

/// Translate the common vendor-search shorthand into a short human summary.
///
/// The regex itself stays the authority; this is a reading aid for the parts the
/// presets share. Unknown or deliberately custom searches fall back to a neutral
/// label instead of inventing meaning.
pub fn looks_for(regex: &str) -> String {
    fn add(out: &mut Vec<&'static str>, label: &'static str) {
        if !out.contains(&label) {
            out.push(label);
        }
    }

    let text = regex.to_ascii_lowercase();
    let mut out: Vec<&'static str> = Vec::new();

    if text.contains("uiv") {
        add(&mut out, "excludes uniques");
    }
    if text.contains("item class") {
        add(&mut out, "item class filters");
    }
    if text.contains("mov") {
        add(&mut out, "movement speed");
    }

    let fire = text.contains("fi.+res") || text.contains("fi.*res");
    let cold = text.contains("co.+res") || text.contains("co.*res");
    let lightning = text.contains("li.+res") || text.contains("li.*res");
    let chaos = text.contains("ch.+res") || text.contains("ch.*res");
    if fire && cold && lightning && chaos {
        add(&mut out, "elemental & chaos resistance");
    } else {
        if fire {
            add(&mut out, "fire resistance");
        }
        if cold {
            add(&mut out, "cold resistance");
        }
        if lightning {
            add(&mut out, "lightning resistance");
        }
        if chaos {
            add(&mut out, "chaos resistance");
        }
    }

    if text.contains("ph.*da") || text.contains("d phys") {
        add(&mut out, "physical damage");
    }
    if text.contains("ell.*ge") {
        add(&mut out, "spell damage");
    }
    if text.contains("\\d [cfl].+da") {
        add(&mut out, "added elemental damage");
    }
    if text.contains("adds") {
        add(&mut out, "added damage");
    }
    if text.contains("to level") || text.contains("ills") {
        add(&mut out, "skill levels");
    }
    if text.contains("minion") {
        add(&mut out, "minion skills");
    }
    if text.contains("spell skills") || text.contains("st spe") || text.contains("sp.*ls") {
        add(&mut out, "spell skills");
    }
    if text.contains("rarity of") || text.contains("d rari") || text.contains("rari") {
        add(&mut out, "item rarity");
    }
    if text.contains("spiri") {
        add(&mut out, "Spirit");
    }
    if text.contains("tual") {
        add(&mut out, "Ritual");
    }
    if text.contains("int|dex") {
        add(&mut out, "intelligence/dexterity");
    }
    if text.contains("to.attack") || text.contains("attacks") {
        add(&mut out, "attack modifiers");
    }
    // `y:` is the generator's rarity shorthand (`n`/`m`/`r` for normal/magic/rare), not
    // a vendor exchange rate: labelling it "vendor exchange rate" also hid these presets
    // from the Rarity chip, which searches for the word "rarity".
    if text.contains("y: n") || text.contains("y: m") || text.contains("y: r") {
        add(&mut out, "item rarity");
    }
    if text.contains("[4-6]") {
        add(&mut out, "tier 4–6");
    }
    if text.contains("2[6-9]") {
        add(&mut out, "tier 26–40");
    }
    if text.contains("cross") {
        add(&mut out, "crossbows");
    }

    if out.is_empty() {
        "custom search (no common tags)".to_string()
    } else {
        out.join(" · ")
    }
}

/// One filter for the Regex page, keyed to what a search looks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegexFilter {
    All,
    Movement,
    Resistances,
    Damage,
    Skills,
    Rarity,
    Spirit,
    Ritual,
    Exclusions,
}

impl RegexFilter {
    pub const ALL: [Self; 9] = [
        Self::All,
        Self::Movement,
        Self::Resistances,
        Self::Damage,
        Self::Skills,
        Self::Rarity,
        Self::Spirit,
        Self::Ritual,
        Self::Exclusions,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Movement => "Movement",
            Self::Resistances => "Resistances",
            Self::Damage => "Damage",
            Self::Skills => "Skills",
            Self::Rarity => "Rarity",
            Self::Spirit => "Spirit",
            Self::Ritual => "Ritual",
            Self::Exclusions => "Exclusions",
        }
    }

    fn matches(self, regex: &str) -> bool {
        if self == Self::All {
            return true;
        }
        let text = looks_for(regex).to_ascii_lowercase();
        match self {
            Self::All => true,
            Self::Movement => text.contains("movement speed"),
            Self::Resistances => text.contains("resistance"),
            Self::Damage => text.contains("damage"),
            Self::Skills => text.contains("skill"),
            Self::Rarity => text.contains("rarity"),
            Self::Spirit => text.contains("spirit"),
            Self::Ritual => text.contains("ritual"),
            Self::Exclusions => text.contains("excludes") || text.contains("item class"),
        }
    }
}

/// Every usable slot matching a filter, in preset/slot order.
pub fn filter_slots(presets: &[Preset], filter: RegexFilter) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for (preset_index, preset) in presets.iter().enumerate() {
        for slot in 1..=8 {
            if preset.slot_is_usable(slot) && filter.matches(preset.slot(slot)) {
                out.push((preset_index, slot));
            }
        }
    }
    out
}

fn presets_path() -> std::path::PathBuf {
    paths::app_dir().join("regex-presets.json")
}

/// Load presets: the user's own copy if present, else the shipped defaults.
///
/// On first run the defaults are written out so the user can edit them and see
/// where they live.
pub fn load_presets() -> Vec<Preset> {
    let path = presets_path();
    match std::fs::read_to_string(&path) {
        Ok(text) => {
            let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
            match serde_json::from_str::<Vec<Preset>>(text) {
                Ok(list) => list,
                Err(error) => {
                    // A hand-edited file that no longer parses is the user's file. Report
                    // it and run on the shipped defaults; overwriting it would delete
                    // their presets without a word.
                    crate::log::line(format!(
                        "regex: {} could not be parsed ({error}); using the shipped presets \
                         and leaving the file untouched",
                        path.display()
                    ));
                    default_presets()
                }
            }
        }
        Err(_) => {
            // First run: write the defaults out so they can be edited and found.
            let defaults = default_presets();
            if let Ok(text) = serde_json::to_string_pretty(&defaults) {
                let _ = write_atomic(&path, &text);
            }
            defaults
        }
    }
}

fn default_presets() -> Vec<Preset> {
    let json = include_str!("../../data/regex/regex-presets.json");
    let json = json.strip_prefix('\u{feff}').unwrap_or(json);
    serde_json::from_str(json).unwrap_or_default()
}

#[allow(dead_code)]
/// The search text a `Shift+N` hotkey should paste: slot `slot` of preset `index`.
///
/// Returns `None` for an out-of-range preset, a placeholder slot, or an empty one, so
/// a stray hotkey never pastes placeholder text into the game.
pub fn slot_text(presets: &[Preset], index: usize, slot: u8) -> Option<String> {
    let preset = presets.get(index)?;
    let slot = slot as usize;
    if !(1..=8).contains(&slot) || !preset.slot_is_usable(slot) {
        return None;
    }
    let text = preset.slot(slot).trim();
    if text.is_empty() { None } else { Some(text.to_string()) }
}

#[allow(dead_code)]
/// A preset with no slots, for the Search page's New button.
pub fn blank_preset(name: &str) -> Preset {
    Preset {
        name: name.to_string(),
        category: "Saved".to_string(),
        regex1: String::new(),
        regex2: String::new(),
        regex3: String::new(),
        regex4: String::new(),
        regex5: String::new(),
        regex6: String::new(),
        regex7: String::new(),
        regex8: String::new(),
        is_enabled: true,
    }
}

/// One slot's text (1..=8); an out-of-range slot is empty.
pub fn slot_text_of(preset: &Preset, slot: usize) -> &str {
    match slot {
        1 => &preset.regex1,
        2 => &preset.regex2,
        3 => &preset.regex3,
        4 => &preset.regex4,
        5 => &preset.regex5,
        6 => &preset.regex6,
        7 => &preset.regex7,
        8 => &preset.regex8,
        _ => "",
    }
}

/// Replace one slot (1..=8). Out-of-range slots are ignored rather than panicking.
pub fn set_slot_text(preset: &mut Preset, slot: usize, text: String) {
    match slot {
        1 => preset.regex1 = text,
        2 => preset.regex2 = text,
        3 => preset.regex3 = text,
        4 => preset.regex4 = text,
        5 => preset.regex5 = text,
        6 => preset.regex6 = text,
        7 => preset.regex7 = text,
        8 => preset.regex8 = text,
        _ => {}
    }
}

pub fn save_presets(list: &[Preset]) -> anyhow::Result<()> {
    let text = serde_json::to_string_pretty(list)?;
    write_atomic(&presets_path(), &text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_blank_preset_starts_empty_and_slots_are_writable() {
        let mut preset = blank_preset("Mine");
        assert_eq!(preset.name, "Mine");
        assert!(preset.is_enabled, "a new preset is usable straight away");
        assert!((1..=8).all(|slot| !preset.slot_is_usable(slot)));
        set_slot_text(&mut preset, 3, "rarity".into());
        assert_eq!(preset.regex3, "rarity");
        assert!(preset.slot_is_usable(3));
        set_slot_text(&mut preset, 9, "ignored".into());
        assert_eq!(preset.regex8, "", "an out-of-range slot changes nothing");
    }

    #[test]
    fn tablet_and_waystone_catalogues_load() {
        let tablet = modifiers(Mode::Tablet);
        let waystone = modifiers(Mode::Waystone);
        assert!(tablet.len() > 20, "tablet tokens: {}", tablet.len());
        assert!(waystone.len() > 20, "waystone tokens: {}", waystone.len());
        assert!(tablet.iter().all(|m| !m.name.is_empty() && !m.regex.is_empty()));
    }

    #[test]
    fn catalogue_is_sorted_prefixes_first() {
        let list = modifiers(Mode::Waystone);
        let first_suffix = list.iter().position(|m| m.affix == "SUFFIX");
        if let Some(i) = first_suffix {
            assert!(
                list[i..].iter().all(|m| m.affix != "PREFIX"),
                "PREFIX entries must not appear after suffixes"
            );
        }
    }

    #[test]
    fn relics_load_with_ranges() {
        let relics = modifiers(Mode::Relic);
        assert_eq!(relics.len(), 36);
        assert!(relics.iter().any(|r| !r.ranges.is_empty()));
    }

    #[test]
    fn shipped_presets_load_with_metadata() {
        let presets = default_presets();
        assert_eq!(presets.len(), 6);
        for p in &presets {
            assert!(!p.name.is_empty(), "every preset needs a name");
            assert!(!p.category.is_empty(), "{} has no category", p.name);
            assert!(!p.regex1.trim().is_empty(), "{} has no first slot", p.name);
            assert!(
                (1..=8).any(|i| p.slot_is_usable(i)),
                "{} has no usable slot at all",
                p.name
            );
            for i in 1..=8 {
                assert!(
                    p.slot(i).len() <= 250,
                    "{} slot {i} exceeds 250-char search limit ({} chars)",
                    p.name,
                    p.slot(i).len()
                );
            }
        }
    }

    #[test]
    fn shipped_data_contains_empty_slots_but_no_junk() {
        // The shipped file has partially filled presets, so the UI must tolerate
        // empty slots rather than assuming 8/8. Placeholder text and leftover
        // developer rows are not shipped.
        let presets = default_presets();
        let empties = presets
            .iter()
            .flat_map(|p| (1..=8).map(move |i| (p, i)))
            .filter(|(p, i)| p.slot(*i).trim().is_empty())
            .count();
        assert!(empties > 0, "expected some empty slots in the shipped data");
        for p in &presets {
            for i in 1..=8 {
                assert!(
                    p.slot_is_usable(i) || p.slot(i).trim().is_empty(),
                    "{} slot {i} is a placeholder: {:?}",
                    p.name,
                    p.slot(i)
                );
            }
        }
    }

    #[test]
    fn placeholder_slots_are_not_usable() {
        let mut p = Preset::default();
        p.set_slot(6, "Regex number 6".into());
        p.set_slot(1, r#""fi.+res""#.into());
        assert!(!p.slot_is_usable(6));
        assert!(!p.slot_is_usable(7), "empty slot");
        assert!(p.slot_is_usable(1));
        assert!(!p.slot_is_usable(9), "out-of-range slot");
    }

    #[test]
    fn slot_text_guards_placeholders_and_ranges() {
        let presets = default_presets();
        // Preset 0 ("Waystones — Mapping") has an empty slot 7 in the shipped data.
        let waystones = presets
            .iter()
            .position(|p| p.name == "Waystones — Mapping")
            .unwrap();
        assert!(slot_text(&presets, waystones, 1).is_some());
        assert_eq!(slot_text(&presets, waystones, 7), None, "empty slot");
        assert_eq!(slot_text(&presets, waystones, 9), None, "out of range");
        assert_eq!(slot_text(&presets, 999, 1), None, "no such preset");
    }

    #[test]
    fn slot_text_never_returns_a_placeholder() {
        let mut presets = vec![Preset::default()];
        presets[0].set_slot(6, "Regex number 6".into());
        presets[0].set_slot(1, r#""fi.+res""#.into());
        assert_eq!(slot_text(&presets, 0, 6), None);
        assert_eq!(slot_text(&presets, 0, 7), None);
        assert_eq!(slot_text(&presets, 0, 1).as_deref(), Some(r#""fi.+res""#));
    }

    #[test]
    fn slot_set_and_get_round_trip() {
        let mut p = Preset::default();
        for i in 1..=8 {
            p.set_slot(i, format!("r{i}"));
        }
        for i in 1..=8 {
            assert_eq!(p.slot(i), format!("r{i}"));
        }
    }

    #[test]
    fn explains_common_vendor_search_shorthand() {
        let campaign = looks_for(
            r#""30% i.+mov|fi.+res|co.+res|li.+res|ch.+res|ph.*da|ell.*ge$|\d [cfl].+da""#,
        );
        assert!(campaign.contains("movement speed"), "{campaign}");
        assert!(campaign.contains("elemental & chaos resistance"), "{campaign}");
        assert!(campaign.contains("physical damage"), "{campaign}");
        assert!(campaign.contains("spell damage"), "{campaign}");
        assert!(campaign.contains("added elemental damage"), "{campaign}");

        let general = looks_for(r#""mov|adds|to level|rarity of|d phys""#);
        assert!(general.contains("movement speed"), "{general}");
        assert!(general.contains("added damage"), "{general}");
        assert!(general.contains("skill levels"), "{general}");
        assert!(general.contains("item rarity"), "{general}");
        assert!(general.contains("physical damage"), "{general}");

        assert_eq!(looks_for("custom search query"), "custom search (no common tags)");
    }

    #[test]
    fn regex_filters_select_matching_slots() {
        let presets = default_presets();
        let rarity = filter_slots(&presets, RegexFilter::Rarity);
        assert!(
            rarity
                .iter()
                .any(|(preset, slot)| presets[*preset].name == "Waystones — Mapping" && *slot == 3),
            "waystones slot 3 has a rarity filter"
        );
        let ritual = filter_slots(&presets, RegexFilter::Ritual);
        assert!(
            ritual
                .iter()
                .any(|(preset, slot)| presets[*preset].name == "Tablets — Endgame Atlas" && *slot == 1),
            "tablets slot 1 includes Ritual"
        );
        let all = filter_slots(&presets, RegexFilter::All);
        assert!(all.len() > ritual.len());
    }

    #[test]
    fn shipped_presets_match_repo_generators() {
        let affixes = |frags: &[&str]| -> Vec<AffixOption> {
            frags
                .iter()
                .map(|r| AffixOption {
                    regex: (*r).to_string(),
                    selected: true,
                    ..Default::default()
                })
                .collect()
        };
        let presets = default_presets();
        assert_eq!(
            presets[0].regex1,
            generate_waystone_regex(Rarity::default(), 15, 16, 0, 6, false, true, false, false, "any", &[], &[], &[], "")
        );
        assert_eq!(
            presets[0].regex2,
            generate_waystone_regex(
                Rarity::default(),
                15,
                16,
                0,
                6,
                false,
                true,
                false,
                false,
                "any",
                &[],
                &affixes(&["hains$", "h el", "less r", "s of ig", "f chi", "s of sh"]),
                &[],
                ""
            )
        );
        assert_eq!(
            presets[0].regex3,
            generate_waystone_regex(
                Rarity { normal: false, magic: false, rare: true },
                15,
                16,
                0,
                6,
                false,
                false,
                true,
                false,
                "any",
                &[],
                &[],
                &[],
                ""
            )
        );
        assert_eq!(
            presets[0].regex4,
            generate_waystone_regex(Rarity::default(), 14, 16, 1, 6, false, true, false, false, "any", &[], &[], &[], "")
        );
        assert_eq!(
            presets[0].regex5,
            generate_waystone_regex(Rarity::default(), 15, 16, 0, 6, true, false, false, false, "any", &[], &[], &[], "")
        );
        assert_eq!(
            presets[0].regex6,
            generate_waystone_regex(
                Rarity { normal: true, magic: false, rare: false },
                15,
                16,
                0,
                6,
                false,
                true,
                false,
                false,
                "any",
                &[],
                &[],
                &[],
                ""
            )
        );

        assert_eq!(
            presets[1].regex1,
            generate_waystone_regex(Rarity::default(), 10, 14, 0, 6, false, true, false, false, "any", &[], &[], &[], "")
        );
        assert_eq!(
            presets[1].regex2,
            generate_waystone_regex(Rarity::default(), 1, 9, 0, 6, false, true, false, false, "any", &[], &[], &[], "")
        );
        assert_eq!(
            presets[1].regex3,
            generate_waystone_regex(
                Rarity::default(),
                0,
                0,
                0,
                6,
                false,
                true,
                false,
                false,
                "any",
                &[],
                &affixes(&["s of ig", "f chi", "s of sh"]),
                &[],
                ""
            )
        );
        assert_eq!(
            presets[1].regex4,
            generate_waystone_regex(
                Rarity::default(),
                0,
                0,
                0,
                6,
                false,
                false,
                false,
                false,
                "any",
                &[],
                &affixes(&["hains$", "h el", "ble$"]),
                &[],
                ""
            )
        );
        assert_eq!(
            presets[1].regex5,
            generate_waystone_regex(
                Rarity::default(),
                0,
                0,
                0,
                6,
                false,
                false,
                false,
                false,
                "any",
                &[],
                &affixes(&["trates", "ance$", "a chaos$"]),
                &[],
                ""
            )
        );

        assert_eq!(
            presets[2].regex1,
            generate_tablet_regex(Rarity::default(), &["Breach", "Ritual"], Some(5), false, "any", &[], "")
        );
        assert_eq!(
            presets[2].regex2,
            generate_tablet_regex(Rarity::default(), &["Irradiated"], None, false, "any", &affixes(&["ms f", "ze i"]), "")
        );
        assert_eq!(
            presets[2].regex3,
            generate_tablet_regex(Rarity::default(), &["Delirium"], None, false, "any", &affixes(&["um mo", "slo", "nco"]), "")
        );
        assert_eq!(
            presets[2].regex4,
            generate_tablet_regex(Rarity::default(), &["Abyss"], None, false, "any", &affixes(&["l abyss$", "wne"]), "")
        );
        assert_eq!(
            presets[2].regex5,
            generate_tablet_regex(Rarity::default(), &[], None, false, "any", &affixes(&["rity$", "f rare m", "d ma"]), "")
        );
        assert_eq!(
            presets[2].regex6,
            generate_tablet_regex(Rarity::default(), &[], None, false, "any", &affixes(&["s g", "rity of items d", "tity of i"]), "")
        );

        assert_eq!(
            presets[3].regex1,
            generate_tablet_regex(Rarity::default(), &["Ritual"], None, false, "any", &affixes(&["allo", "l fa", "^rer"]), "")
        );
        assert_eq!(
            presets[3].regex2,
            generate_tablet_regex(Rarity::default(), &["Ritual"], None, false, "any", &affixes(&["eap", "rri", "are$"]), "")
        );
        assert_eq!(
            presets[3].regex3,
            generate_tablet_regex(Rarity { normal: false, magic: false, rare: true }, &["Ritual", "Breach"], None, false, "any", &[], "")
        );
        assert_eq!(
            presets[3].regex4,
            generate_tablet_regex(Rarity::default(), &[], None, false, "any", &affixes(&["ok", "tions", "rke", "re e"]), "")
        );
        assert_eq!(
            presets[3].regex5,
            generate_tablet_regex(Rarity::default(), &[], Some(8), false, "any", &[], "")
        );

        assert_eq!(
            presets[4].regex1,
            generate_relic_regex("any", &affixes(&["m honour$"]), &affixes(&["o ho", "o m"]), "")
        );
        assert_eq!(
            presets[4].regex2,
            generate_relic_regex("any", &affixes(&["es d", "^monsters d", "ored"]), &[], "")
        );
        assert_eq!(
            presets[4].regex3,
            generate_relic_regex("any", &[], &affixes(&["vo", "sl", "ts"]), "")
        );
        assert_eq!(
            presets[4].regex4,
            generate_relic_regex("all", &affixes(&["m honour$"]), &affixes(&["o ho"]), "")
        );

        assert_eq!(
            presets[5].regex1,
            generate_relic_regex("any", &affixes(&["ed mo"]), &affixes(&["od"]), "")
        );
        assert_eq!(
            presets[5].regex2,
            generate_relic_regex("any", &[], &affixes(&["ms", "m i"]), "")
        );
        assert_eq!(
            presets[5].regex3,
            generate_relic_regex("any", &affixes(&["ial$"]), &affixes(&["pr", "ete", "^f", "p d"]), "")
        );
        assert_eq!(
            presets[5].regex4,
            generate_relic_regex("any", &affixes(&["eac"]), &affixes(&["cs d", "f k"]), "")
        );
    }
}
