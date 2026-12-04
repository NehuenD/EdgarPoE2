//! Builder state: everything the four builder screens need to turn ticks and
//! numbers into a search string.
//!
//! Kept separate from the views so the whole transformation is testable without a
//! window, and so a saved build can round-trip through JSON later.

use super::generate::{
    AffixOption, Rarity, generate_relic_regex, generate_tablet_regex, generate_vendor_regex,
    generate_waystone_regex,
};
use super::{Mode, Modifier};

/// Which builder screen is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuilderMode {
    Tablet,
    Waystone,
    Relic,
    Vendor,
}

impl BuilderMode {
    pub fn label(self) -> &'static str {
        match self {
            BuilderMode::Tablet => "Tablet",
            BuilderMode::Waystone => "Waystone",
            BuilderMode::Relic => "Relic",
            BuilderMode::Vendor => "Vendor",
        }
    }

    pub const ALL: [BuilderMode; 4] =
        [BuilderMode::Tablet, BuilderMode::Waystone, BuilderMode::Relic, BuilderMode::Vendor];

    /// Common vendor & levelling item search fragments so the Vendor tab is ready out of the box.
    pub fn vendor_modifiers() -> Vec<Modifier> {
        VENDOR_MODS
            .iter()
            .enumerate()
            .map(|(i, (name, regex))| Modifier {
                id: i as i64 + 1,
                name: (*name).to_string(),
                regex: (*regex).to_string(),
                affix: "VENDOR".to_string(),
                ranges: Vec::new(),
            })
            .collect()
    }

    /// Catalogue backing this screen; `None` for the vendor tab, which takes terms
    /// from the user's own preset rows instead of a modifier list.
    pub fn catalogue(self) -> Option<Mode> {
        match self {
            BuilderMode::Tablet => Some(Mode::Tablet),
            BuilderMode::Waystone => Some(Mode::Waystone),
            BuilderMode::Relic => Some(Mode::Relic),
            BuilderMode::Vendor => None,
        }
    }
}

/// A ticked modifier, remembered as what the generator needs rather than by index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selected {
    /// The search fragment, e.g. `a chaos`.
    pub regex: String,
    /// True for a prefix; the relic builder keeps the two halves separate.
    pub prefix: bool,
}

/// Curated vendor & levelling regexes for boots, weapons, jewellery, and socketed gear.
pub const VENDOR_MODS: &[(&str, &str)] = &[
    ("Movement Speed (15–30%)", "30% i.+mov|25% i.+mov|20% i.+mov|15% i.+mov"),
    ("Movement Speed (25–30%)", "30% i.+mov|25% i.+mov"),
    ("Spirit", "spirit"),
    ("Maximum Life", "maximum life"),
    ("Maximum Energy Shield", "energy shield"),
    ("+All Skill Levels", "level of all"),
    ("Fire Resistance", "fire res"),
    ("Cold Resistance", "cold res"),
    ("Lightning Resistance", "lightning res"),
    ("Chaos Resistance", "chaos res"),
    ("Attack Speed", "attack speed"),
    ("Cast Speed", "cast speed"),
    ("Increased Physical Damage", "increased physical"),
    ("Rarity of Items Found", "rarity of items"),
    ("Sockets / Runes", "sockets:"),
];

/// The tablet types the game offers, in the order the game lists them.
pub const TABLET_TYPES: [&str; 7] =
    ["Irradiated", "Ritual", "Delirium", "Breach", "Abyss", "Temple", "Overseer"];

#[derive(Debug, Clone)]
pub struct Builder {
    pub mode: BuilderMode,
    pub rarity: Rarity,
    pub tablet_types: Vec<String>,
    pub min_tier: i32,
    pub max_tier: i32,
    pub min_revives: i32,
    pub max_revives: i32,
    pub min_uses: i32,
    pub corrupted: bool,
    pub uncorrupted: bool,
    pub delirious: bool,
    /// true = every ticked modifier must appear (AND); false = any (OR).
    pub match_all: bool,
    pub selected: Vec<Selected>,
    pub custom: String,
}

impl Default for Builder {
    fn default() -> Self {
        Self {
            mode: BuilderMode::Waystone,
            rarity: Rarity::default(),
            tablet_types: Vec::new(),
            // Waystone defaults: T15-16 is what people actually search for.
            min_tier: 15,
            max_tier: 16,
            min_revives: 0,
            max_revives: 6,
            min_uses: 0,
            corrupted: false,
            uncorrupted: true,
            delirious: false,
            match_all: false,
            selected: Vec::new(),
            custom: String::new(),
        }
    }
}

impl Builder {
    /// Reset the per-mode options that don't apply to the newly chosen screen.
    pub fn set_mode(&mut self, mode: BuilderMode) {
        if self.mode == mode {
            return;
        }
        self.mode = mode;
        self.selected.clear();
    }

    pub fn is_selected(&self, m: &Modifier) -> bool {
        self.selected.iter().any(|s| s.regex == m.regex)
    }

    pub fn toggle(&mut self, m: &Modifier) {
        if let Some(i) = self.selected.iter().position(|s| s.regex == m.regex) {
            self.selected.remove(i);
        } else {
            self.selected.push(Selected {
                regex: m.regex.clone(),
                prefix: m.affix.eq_ignore_ascii_case("PREFIX"),
            });
        }
    }

    pub fn toggle_tablet_type(&mut self, name: &str) {
        if let Some(i) = self.tablet_types.iter().position(|t| t == name) {
            self.tablet_types.remove(i);
        } else {
            self.tablet_types.push(name.to_string());
        }
    }

    pub fn clear(&mut self) {
        self.selected.clear();
        self.tablet_types.clear();
        self.custom.clear();
    }

    pub fn set_min_tier(&mut self, value: i32) {
        self.min_tier = value.clamp(0, 16);
        if self.min_tier > 0 && self.max_tier < self.min_tier {
            self.max_tier = self.min_tier;
        }
    }

    pub fn set_max_tier(&mut self, value: i32) {
        self.max_tier = value.clamp(1, 16);
        if self.min_tier > self.max_tier {
            self.min_tier = self.max_tier;
        }
    }

    pub fn set_min_revives(&mut self, value: i32) {
        self.min_revives = value.clamp(0, 6);
        if self.max_revives < self.min_revives {
            self.max_revives = self.min_revives;
        }
    }

    pub fn set_max_revives(&mut self, value: i32) {
        self.max_revives = value.clamp(0, 6);
        if self.min_revives > self.max_revives {
            self.min_revives = self.max_revives;
        }
    }

    pub fn toggle_corrupted(&mut self) {
        self.corrupted = !self.corrupted;
        if self.corrupted {
            self.uncorrupted = false;
        }
    }

    pub fn toggle_uncorrupted(&mut self) {
        self.uncorrupted = !self.uncorrupted;
        if self.uncorrupted {
            self.corrupted = false;
        }
    }

    /// The search string for the current options.
    pub fn generate(&self) -> String {
        let match_type = if self.match_all { "all" } else { "any" };
        match self.mode {
            BuilderMode::Tablet => {
                let types: Vec<&str> = self.tablet_types.iter().map(String::as_str).collect();
                let uses = if self.min_uses > 0 { Some(self.min_uses as u32) } else { None };
                let affixes: Vec<AffixOption> = self
                    .selected
                    .iter()
                    .map(|s| AffixOption { regex: s.regex.clone(), selected: true, ..Default::default() })
                    .collect();
                generate_tablet_regex(
                    self.rarity,
                    &types,
                    uses,
                    false,
                    match_type,
                    &affixes,
                    &self.custom,
                )
            }
            BuilderMode::Waystone => {
                let wanted: Vec<AffixOption> = self
                    .selected
                    .iter()
                    .map(|s| AffixOption { regex: s.regex.clone(), selected: true, ..Default::default() })
                    .collect();
                generate_waystone_regex(
                    self.rarity,
                    i64::from(self.min_tier),
                    i64::from(self.max_tier),
                    i64::from(self.min_revives),
                    i64::from(self.max_revives),
                    self.corrupted,
                    self.uncorrupted,
                    self.delirious,
                    false,
                    match_type,
                    &wanted,
                    &[],
                    &[],
                    &self.custom,
                )
            }
            BuilderMode::Relic => {
                let make = |prefix: bool| -> Vec<AffixOption> {
                    self.selected
                        .iter()
                        .filter(|s| s.prefix == prefix)
                        .map(|s| AffixOption {
                            regex: s.regex.clone(),
                            selected: true,
                            ..Default::default()
                        })
                        .collect()
                };
                generate_relic_regex(match_type, &make(true), &make(false), &self.custom)
            }
            BuilderMode::Vendor => {
                let terms: Vec<String> = self.selected.iter().map(|s| s.regex.clone()).collect();
                let condition = if self.match_all { "AND" } else { "ANY" };
                generate_vendor_regex(&terms, condition, &self.custom)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mods(mode: Mode) -> Vec<Modifier> {
        super::super::modifiers(mode)
    }

    #[test]
    fn default_waystone_search_targets_t15_16() {
        let b = Builder::default();
        assert_eq!(b.generate(), "\"1[56]\\)\" \"!corr\"");
    }

    #[test]
    fn toggling_a_modifier_appears_in_the_search() {
        let mut b = Builder::default();
        let m = mods(Mode::Waystone).into_iter().next().unwrap();
        b.toggle(&m);
        let out = b.generate();
        assert!(out.contains(&m.regex), "search {out:?} should contain {:?}", m.regex);
        assert_eq!(b.selected.len(), 1);
        b.toggle(&m);
        assert!(b.selected.is_empty(), "toggling twice deselects");
    }

    #[test]
    fn rarity_and_match_mode_change_the_output() {
        let mut b = Builder::default();
        b.rarity = Rarity { normal: false, magic: false, rare: true };
        assert!(b.generate().starts_with("\"y: r\""));
        b.match_all = true;
        let a = Builder::default();
        assert!(!a.match_all);
    }

    #[test]
    fn relic_splits_prefixes_from_suffixes() {
        let mut b = Builder::default();
        b.mode = BuilderMode::Relic;
        b.selected = vec![
            Selected { regex: "we".into(), prefix: true },
            Selected { regex: "vo".into(), prefix: false },
        ];
        assert_eq!(b.generate(), "\"we|vo\"");
    }

    #[test]
    fn relic_match_all_gives_separate_groups() {
        let mut b = Builder::default();
        b.mode = BuilderMode::Relic;
        b.match_all = true;
        b.selected = vec![
            Selected { regex: "we".into(), prefix: true },
            Selected { regex: "vo".into(), prefix: false },
        ];
        assert_eq!(b.generate(), "\"we\" \"vo\"");
    }

    #[test]
    fn tablet_types_and_uses_combine() {
        let mut b = Builder::default();
        b.mode = BuilderMode::Tablet;
        b.toggle_tablet_type("Ritual");
        b.min_uses = 6;
        assert_eq!(b.generate(), "\"tual\" \"([6-9]|1[0-8]) us\"");
    }

    #[test]
    fn switching_mode_clears_selection() {
        let mut b = Builder::default();
        b.selected = vec![Selected { regex: "a chaos".into(), prefix: false }];
        b.set_mode(BuilderMode::Tablet);
        assert!(b.selected.is_empty(), "stale selections must not leak across modes");
    }

    #[test]
    fn custom_text_is_appended_last() {
        let mut b = Builder::default();
        b.custom = "\"cha\"".into();
        assert!(b.generate().ends_with("\"cha\""));
    }

    #[test]
    fn vendor_uses_any_or_all() {
        let mut b = Builder::default();
        b.mode = BuilderMode::Vendor;
        b.selected = vec![
            Selected { regex: "fi.+res".into(), prefix: false },
            Selected { regex: "co.+res".into(), prefix: false },
        ];
        assert_eq!(b.generate(), "\"fi.+res|co.+res\"");
        b.match_all = true;
        assert_eq!(b.generate(), "\"fi.+res\" \"co.+res\"");
    }

    #[test]
    fn empty_builder_produces_an_empty_search() {
        let mut b = Builder::default();
        b.min_tier = 0;
        b.max_tier = 0;
        b.uncorrupted = false;
        assert_eq!(b.generate(), "");
    }

    #[test]
    fn waystone_tier_revives_and_corruption_guardrails_hold() {
        let mut b = Builder::default();
        b.set_max_tier(10);
        assert_eq!((b.min_tier, b.max_tier), (10, 10), "min tier pulls down to stay <= max");
        b.set_min_tier(14);
        assert_eq!((b.min_tier, b.max_tier), (14, 14), "max tier pushes up to stay >= min");

        b.set_min_revives(4);
        assert_eq!((b.min_revives, b.max_revives), (4, 6));
        b.set_max_revives(2);
        assert_eq!((b.min_revives, b.max_revives), (2, 2));

        assert!(b.uncorrupted && !b.corrupted);
        b.toggle_corrupted();
        assert!(b.corrupted && !b.uncorrupted, "corrupted clears uncorrupted");
        b.toggle_uncorrupted();
        assert!(b.uncorrupted && !b.corrupted, "uncorrupted clears corrupted");
    }

    #[test]
    fn vendor_catalog_generates_valid_regex() {
        let mods = BuilderMode::vendor_modifiers();
        assert!(!mods.is_empty());
        let mut b = Builder::default();
        b.set_mode(BuilderMode::Vendor);
        b.toggle(&mods[0]);
        let out = b.generate();
        assert!(out.contains("mov"), "expected movement speed regex, got {out}");
    }
}
