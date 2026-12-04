//! Reading item text the game hands us on Ctrl+C.
//!
//! This is the first tier of M3's text extraction: no pixels, no OCR, no version
//! drift. Hovering an item and pressing Ctrl+C gives an exact, structured dump, so
//! anything hoverable should be read this way and nothing else.
//!
//! The format is line-oriented with `--------` separators:
//!
//! ```text
//! Item Class: Rings
//! Rarity: Rare
//! Doom Circle
//! Sapphire Ring
//! --------
//! Requirements:
//! Level: 65
//! --------
//! Item Level: 80
//! --------
//! +25% to Cold Resistance
//! --------
//! +15 to Dexterity
//! +40 to maximum Life
//! --------
//! Corrupted
//! ```
//!
//! Parsing is deliberately tolerant: unknown lines are kept as modifiers rather than
//! dropped, so a game patch that adds a line degrades the display instead of
//! breaking the parser.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Rarity {
    Normal,
    Magic,
    Rare,
    Unique,
    Currency,
    Gem,
    Divination,
    #[default]
    Unknown,
}

impl Rarity {
    fn parse(text: &str) -> Rarity {
        match text.trim().to_ascii_lowercase().as_str() {
            "normal" => Rarity::Normal,
            "magic" => Rarity::Magic,
            "rare" => Rarity::Rare,
            "unique" => Rarity::Unique,
            "currency" => Rarity::Currency,
            "gem" => Rarity::Gem,
            "divination card" => Rarity::Divination,
            _ => Rarity::Unknown,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Rarity::Normal => "Normal",
            Rarity::Magic => "Magic",
            Rarity::Rare => "Rare",
            Rarity::Unique => "Unique",
            Rarity::Currency => "Currency",
            Rarity::Gem => "Gem",
            Rarity::Divination => "Divination Card",
            Rarity::Unknown => "Unknown",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Item {
    /// `Item Class: Rings` → `Rings`.
    pub item_class: Option<String>,
    pub rarity: Rarity,
    /// The display name line, e.g. `Doom Circle` for a rare.
    pub name: String,
    /// The base type line, e.g. `Sapphire Ring`.
    pub base_type: String,
    pub item_level: Option<u32>,
    pub quality: Option<i32>,
    pub stack_size: Option<u32>,
    pub sockets: Option<String>,
    /// Flavour flags such as `Corrupted`, `Mirrored`, `Unidentified`.
    pub flags: Vec<String>,
    /// Requirement lines (`Level: 65`) verbatim.
    pub requirements: Vec<String>,
    /// Implicit modifier section when an item carries both implicits and explicits.
    pub implicits: Vec<String>,
    /// Everything else that looked like a stat or property line.
    pub modifiers: Vec<String>,
}

impl Item {
    /// A one-line title for a HUD.
    pub fn title(&self) -> String {
        if self.name.is_empty() {
            self.base_type.clone()
        } else if self.name.eq_ignore_ascii_case(&self.base_type) {
            self.name.clone()
        } else {
            format!("{} — {}", self.name, self.base_type)
        }
    }

    /// Short facts worth surfacing without a full panel.
    pub fn facts(&self) -> String {
        let mut parts: Vec<String> = vec![self.rarity.label().to_string()];
        if let Some(class) = &self.item_class {
            parts.push(class.clone());
        }
        if let Some(level) = self.item_level {
            parts.push(format!("iLvl {level}"));
        }
        if let Some(quality) = self.quality {
            if quality != 0 {
                parts.push(format!("q{quality:+}%"));
            }
        }
        if let Some(sockets) = &self.sockets {
            parts.push(sockets.clone());
        }
        for flag in &self.flags {
            parts.push(flag.clone());
        }
        parts.join(" · ")
    }

    /// Best search string for finding this item (or its base) in a PoE2 stash tab.
    pub fn stash_search_term(&self) -> String {
        let prefer_name = matches!(
            self.rarity,
            Rarity::Unique | Rarity::Currency | Rarity::Gem | Rarity::Divination
        );
        if prefer_name && !self.name.trim().is_empty() {
            return self.name.trim().to_string();
        }
        if !self.base_type.trim().is_empty() {
            return self.base_type.trim().to_string();
        }
        self.name.trim().to_string()
    }

    /// Explicit modifiers (skipping lines already captured in `implicits`).
    pub fn explicit_modifiers(&self) -> Vec<&str> {
        let mut remaining_implicits = self.implicits.clone();
        let mut out = Vec::new();
        for line in &self.modifiers {
            if let Some(pos) = remaining_implicits.iter().position(|imp| imp == line) {
                remaining_implicits.remove(pos);
            } else {
                out.push(line.as_str());
            }
        }
        out
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct StatDelta {
    pub label: String,
    pub candidate: f32,
    pub equipped: f32,
    pub diff: f32,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ItemComparison {
    pub equipped_title: String,
    pub ilvl_diff: Option<i32>,
    pub deltas: Vec<StatDelta>,
    pub candidate_only: Vec<String>,
    pub equipped_only: Vec<String>,
}

/// Normalize numbers out of a modifier line into `(template, first_numeric_value)`.
fn mod_signature(line: &str) -> (String, Option<f32>) {
    let mut template = String::with_capacity(line.len());
    let mut first_num: Option<f32> = None;
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let signed_digit = (c == '-' || c == '+')
            && chars.get(i + 1).is_some_and(|n| n.is_ascii_digit());
        if c.is_ascii_digit() || signed_digit {
            let start = i;
            i += 1;
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                i += 1;
            }
            let num_str: String = chars[start..i].iter().collect();
            if first_num.is_none() {
                first_num = num_str.parse::<f32>().ok();
            }
            if num_str.starts_with('+') {
                template.push_str("+#");
            } else if num_str.starts_with('-') {
                template.push_str("-#");
            } else {
                template.push('#');
            }
        } else {
            template.push(c.to_ascii_lowercase());
            i += 1;
        }
    }
    (template.trim().to_string(), first_num)
}

/// Compare `candidate` against `equipped` offline using shared mod-line templates.
pub fn compare_items(candidate: &Item, equipped: &Item) -> ItemComparison {
    let ilvl_diff = match (candidate.item_level, equipped.item_level) {
        (Some(c), Some(e)) => Some(c as i32 - e as i32),
        _ => None,
    };

    let cand_sigs: Vec<(&str, String, Option<f32>)> = candidate
        .modifiers
        .iter()
        .filter(|m| !m.trim().is_empty())
        .map(|m| {
            let (sig, val) = mod_signature(m);
            (m.as_str(), sig, val)
        })
        .collect();
    let mut eq_sigs: Vec<(bool, &str, String, Option<f32>)> = equipped
        .modifiers
        .iter()
        .filter(|m| !m.trim().is_empty())
        .map(|m| {
            let (sig, val) = mod_signature(m);
            (false, m.as_str(), sig, val)
        })
        .collect();

    let mut deltas = Vec::new();
    let mut candidate_only = Vec::new();

    for (raw, sig, c_val) in cand_sigs {
        if let Some(matched) = eq_sigs
            .iter_mut()
            .find(|(used, _, esig, _)| !*used && *esig == sig)
        {
            matched.0 = true;
            if let (Some(cv), Some(ev)) = (c_val, matched.3) {
                let diff = cv - ev;
                if diff.abs() > 0.001 {
                    deltas.push(StatDelta {
                        label: raw.to_string(),
                        candidate: cv,
                        equipped: ev,
                        diff,
                    });
                }
            }
        } else {
            candidate_only.push(raw.to_string());
        }
    }

    let equipped_only = eq_sigs
        .into_iter()
        .filter(|(used, ..)| !*used)
        .map(|(_, raw, ..)| raw.to_string())
        .collect();

    ItemComparison {
        equipped_title: equipped.title(),
        ilvl_diff,
        deltas,
        candidate_only,
        equipped_only,
    }
}

/// Does this text look like an item dump? Used to reject arbitrary clipboard content.
pub fn looks_like_item(text: &str) -> bool {
    let mut has_rarity = false;
    let mut has_separator = false;
    for line in text.lines().take(40) {
        let trimmed = line.trim();
        if trimmed.starts_with("Rarity:") {
            has_rarity = true;
        }
        if trimmed.starts_with("--------") {
            has_separator = true;
        }
    }
    has_rarity && has_separator
}

pub fn parse(text: &str) -> Option<Item> {
    if !looks_like_item(text) {
        return None;
    }

    let mut item = Item { rarity: Rarity::Unknown, ..Default::default() };
    // Sections between separators; the header section holds class/rarity/name.
    let mut section: Vec<String> = Vec::new();
    let mut sections: Vec<Vec<String>> = Vec::new();

    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("--------") {
            sections.push(std::mem::take(&mut section));
            continue;
        }
        if trimmed.is_empty() {
            continue;
        }
        section.push(trimmed.to_string());
    }
    sections.push(section);

    let mut header_done = false;
    let mut stat_sections: Vec<Vec<String>> = Vec::new();
    for (index, lines) in sections.iter().enumerate() {
        if index == 0 || !header_done {
            for line in lines {
                if let Some(rest) = line.strip_prefix("Item Class:") {
                    item.item_class = Some(rest.trim().to_string());
                } else if let Some(rest) = line.strip_prefix("Rarity:") {
                    item.rarity = Rarity::parse(rest);
                } else if !header_done {
                    // Two name lines follow: display name, then base type.
                    if item.name.is_empty() {
                        item.name = line.clone();
                    } else if item.base_type.is_empty() {
                        item.base_type = line.clone();
                    }
                }
            }
            if lines.iter().any(|l| l.starts_with("Rarity:")) {
                header_done = true;
                continue;
            }
        }

        let before = item.modifiers.len();
        classify_section(&mut item, lines);
        if item.modifiers.len() > before {
            stat_sections.push(item.modifiers[before..].to_vec());
        }
    }
    if stat_sections.len() >= 2 {
        item.implicits = stat_sections[0].clone();
    }

    // A normal item has no separate name line; keep the title sensible.
    if item.base_type.is_empty() {
        item.base_type = item.name.clone();
    }
    if item.name.is_empty() && item.base_type.is_empty() {
        return None;
    }
    Some(item)
}

fn classify_section(item: &mut Item, lines: &[String]) {
    let mut rest: Vec<String> = Vec::new();
    let mut in_requirements = false;

    for line in lines {
        if line.starts_with("Requirements:") {
            in_requirements = true;
            continue;
        }
        if let Some(value) = line.strip_prefix("Item Level:") {
            item.item_level = value.trim().parse().ok();
            in_requirements = false;
            continue;
        }
        if let Some(value) = line.strip_prefix("Quality:") {
            // e.g. `+20% (augmented)` — take the leading signed integer.
            let head = value.trim().split_whitespace().next().unwrap_or("");
            item.quality = head.trim_end_matches('%').parse().ok();
            in_requirements = false;
            continue;
        }
        if let Some(value) = line.strip_prefix("Stack Size:") {
            item.stack_size = value.trim().split('/').next().and_then(|n| n.trim().parse().ok());
            in_requirements = false;
            continue;
        }
        if let Some(value) = line.strip_prefix("Sockets:") {
            item.sockets = Some(value.trim().to_string());
            in_requirements = false;
            continue;
        }
        // Standalone flags.
        if matches!(line.as_str(), "Corrupted" | "Mirrored" | "Unidentified" | "Split" | "Fractured") {
            item.flags.push(line.clone());
            in_requirements = false;
            continue;
        }
        if in_requirements {
            item.requirements.push(line.clone());
            continue;
        }
        rest.push(line.clone());
    }

    for line in rest {
        item.modifiers.push(line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RARE_RING: &str = "\
Item Class: Rings
Rarity: Rare
Doom Circle
Sapphire Ring
--------
Requirements:
Level: 65
--------
Item Level: 80
--------
+25% to Cold Resistance
--------
+15 to Dexterity
+40 to maximum Life
--------
Corrupted
";

    #[test]
    fn parses_a_rare_ring() {
        let item = parse(RARE_RING).expect("should parse");
        assert_eq!(item.rarity, Rarity::Rare);
        assert_eq!(item.item_class.as_deref(), Some("Rings"));
        assert_eq!(item.name, "Doom Circle");
        assert_eq!(item.base_type, "Sapphire Ring");
        assert_eq!(item.item_level, Some(80));
        assert_eq!(item.flags, vec!["Corrupted".to_string()]);
    }

    #[test]
    fn gathers_all_modifier_lines_across_sections() {
        let item = parse(RARE_RING).unwrap();
        assert!(item.modifiers.contains(&"+15 to Dexterity".to_string()));
        assert!(item.modifiers.contains(&"+40 to maximum Life".to_string()));
        assert!(item.modifiers.contains(&"+25% to Cold Resistance".to_string()));
    }

    #[test]
    fn requirements_are_kept_separate_from_modifiers() {
        let item = parse(RARE_RING).unwrap();
        assert_eq!(item.requirements, vec!["Level: 65".to_string()]);
        assert!(!item.modifiers.iter().any(|m| m.starts_with("Level:")));
    }

    #[test]
    fn title_prefers_name_then_base() {
        assert_eq!(parse(RARE_RING).unwrap().title(), "Doom Circle — Sapphire Ring");
    }

    #[test]
    fn a_normal_item_with_one_name_line_still_titles() {
        let text = "Item Class: Body Armours\nRarity: Normal\nExpert Scale Robe\n--------\nArmour: 120\n";
        let item = parse(text).unwrap();
        assert_eq!(item.rarity, Rarity::Normal);
        assert_eq!(item.title(), "Expert Scale Robe");
        assert_eq!(item.base_type, "Expert Scale Robe");
    }

    #[test]
    fn names_equal_to_base_are_not_repeated() {
        let text = "Item Class: Currency\nRarity: Currency\nChaos Orb\nChaos Orb\n--------\nStack Size: 12/20\n";
        let item = parse(text).unwrap();
        assert_eq!(item.title(), "Chaos Orb");
        assert_eq!(item.stack_size, Some(12));
    }

    #[test]
    fn quality_and_sockets_are_parsed() {
        let text = "Item Class: Body Armours\nRarity: Rare\nHavoc Shroud\nExpert Keth Raiment\n--------\nQuality: +20% (augmented)\n--------\nSockets: S S S\n--------\n+30 to maximum Life\n";
        let item = parse(text).unwrap();
        assert_eq!(item.quality, Some(20));
        assert_eq!(item.sockets.as_deref(), Some("S S S"));
        assert_eq!(item.rarity, Rarity::Rare);
    }

    #[test]
    fn facts_line_lists_the_useful_bits() {
        let item = parse(RARE_RING).unwrap();
        let facts = item.facts();
        assert!(facts.contains("Rare"));
        assert!(facts.contains("Rings"));
        assert!(facts.contains("iLvl 80"));
        assert!(facts.contains("Corrupted"));
    }

    #[test]
    fn rejects_text_that_is_not_an_item() {
        assert!(parse("hello world").is_none());
        assert!(parse("").is_none());
        assert!(parse("https://www.pathofexile.com/trade2/search/poe2/Standard").is_none());
        // A rarity line alone is not enough; items always have a separator.
        assert!(parse("Rarity: Rare\nDoom Circle\n").is_none());
    }

    #[test]
    fn tolerates_unknown_lines_without_losing_them() {
        // A future patch adding a line must degrade to "shown as a modifier".
        let text = "Item Class: Rings\nRarity: Rare\nDoom Circle\nSapphire Ring\n--------\nSome New Field: 7\n--------\n+10 to Strength\n";
        let item = parse(text).unwrap();
        assert!(item.modifiers.iter().any(|m| m.contains("Some New Field")));
        assert!(item.modifiers.iter().any(|m| m == "+10 to Strength"));
    }

    /// The real data path: whatever the game puts on the clipboard must survive the
    /// round trip and parse. This is the part of M3 that needs no OCR at all.
    #[test]
    fn clipboard_round_trip_parses() {
        if !crate::platform::copy_to_clipboard(RARE_RING) {
            eprintln!("clipboard busy, skipping");
            return;
        }
        let text = crate::platform::read_clipboard().expect("clipboard readable");
        let item = parse(&text).expect("clipboard item parses");
        assert_eq!(item.base_type, "Sapphire Ring");
        assert_eq!(item.item_level, Some(80));
        assert_eq!(item.rarity, Rarity::Rare);
    }

    #[test]
    fn windows_line_endings_work() {
        let crlf = RARE_RING.replace('\n', "\r\n");
        let item = parse(&crlf).expect("CRLF should parse");
        assert_eq!(item.item_level, Some(80));
        assert_eq!(item.base_type, "Sapphire Ring");
    }

    #[test]
    fn unique_rarity_and_flags() {
        let text = "Item Class: Rings\nRarity: Unique\nAndvarius\nGold Ring\n--------\nItem Level: 75\n--------\n+10 to Dexterity\n--------\nMirrored\n";
        let item = parse(text).unwrap();
        assert_eq!(item.rarity, Rarity::Unique);
        assert_eq!(item.flags, vec!["Mirrored".to_string()]);
        assert_eq!(item.title(), "Andvarius — Gold Ring");
        assert_eq!(item.stash_search_term(), "Andvarius");
    }

    #[test]
    fn stash_search_prefers_base_for_rare_and_name_for_unique() {
        let rare = parse(RARE_RING).unwrap();
        assert_eq!(rare.stash_search_term(), "Sapphire Ring");
        assert_eq!(rare.implicits, vec!["+25% to Cold Resistance".to_string()]);
        assert_eq!(rare.explicit_modifiers(), vec!["+15 to Dexterity", "+40 to maximum Life"]);
    }

    #[test]
    fn compares_two_items_by_mod_template_and_ilvl() {
        let cand = parse(
            "Item Class: Rings\nRarity: Rare\nStorm Coil\nSapphire Ring\n--------\nItem Level: 82\n--------\n+30% to Cold Resistance\n--------\n+65 to maximum Life\n+20 to Strength\n",
        )
        .unwrap();
        let eq = parse(RARE_RING).unwrap();
        let cmp = compare_items(&cand, &eq);
        assert_eq!(cmp.ilvl_diff, Some(2));
        assert!(cmp.deltas.iter().any(|d| (d.diff - 5.0).abs() < 0.01));
        assert!(cmp.deltas.iter().any(|d| (d.diff - 25.0).abs() < 0.01));
        assert_eq!(cmp.candidate_only, vec!["+20 to Strength".to_string()]);
        assert_eq!(cmp.equipped_only, vec!["+15 to Dexterity".to_string()]);
    }
}
