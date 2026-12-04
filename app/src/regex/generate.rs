//! Assembling PoE2 search strings from builder options.
//!
//! Every generated search is a space-separated list of quoted groups. The quirks (a full
//! tier range producing no filter at all, `"y: m"` rarity syntax, the `le:` revive prefix)
//! are deliberate and match what the game already accepts.

// Helpers here are exercised through the builder UI and the golden fixture.
#![allow(dead_code)]

use super::number::{generate_bounded_value_regex, generate_number_regex};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Rarity {
    pub normal: bool,
    pub magic: bool,
    pub rare: bool,
}

/// A modifier the user can tick, optionally narrowed to a value.
#[derive(Debug, Clone, Default)]
pub struct AffixOption {
    /// The search fragment, e.g. `a chaos`.
    pub regex: String,
    /// Lower bound the user typed, e.g. `15`. Empty means "any".
    pub value: String,
    /// Upper bound of the modifier's own range, used to build the value prefix.
    pub range_hi: Option<i64>,
    pub selected: bool,
}

impl AffixOption {
    fn fragment(&self, round10: bool) -> String {
        if !self.value.trim().is_empty() {
            if let Some(hi) = self.range_hi {
                let prefix = generate_bounded_value_regex(&self.value, &hi.to_string(), round10);
                if !prefix.is_empty() {
                    return format!("{prefix}.*{}", self.regex);
                }
            }
        }
        self.regex.clone()
    }
}

/// Rarity filter, e.g. `"y: m"` or `"y: (m|r)"`. Empty when it would not narrow.
pub fn generate_rarity_regex(r: Rarity) -> String {
    let Rarity { normal, magic, rare } = r;
    if (normal && magic && rare) || (!normal && !magic && !rare) {
        return String::new();
    }
    let mut parts = Vec::new();
    if normal {
        parts.push("n");
    }
    if magic {
        parts.push("m");
    }
    if rare {
        parts.push("r");
    }
    if parts.len() != 1 {
        return format!("\"y: ({})\"", parts.join("|"));
    }
    format!("\"y: {}\"", parts[0])
}

/// Tablet builder: rarity, tablet type, remaining uses, affixes, free text.
pub fn generate_tablet_regex(
    rarity: Rarity,
    tablet_types: &[&str],
    uses_remaining: Option<u32>,
    round10: bool,
    match_type: &str,
    affixes: &[AffixOption],
    custom_text: &str,
) -> String {
    let mut out: Vec<String> = Vec::new();
    push_if_set(&mut out, generate_rarity_regex(rarity));
    push_if_set(&mut out, tablet_type_regex(tablet_types));
    if let Some(n) = uses_remaining {
        push_if_set(&mut out, uses_remaining_regex(n));
    }
    let terms: Vec<String> = affixes
        .iter()
        .filter(|a| a.selected)
        .map(|a| a.fragment(round10))
        .filter(|s| !s.trim().is_empty())
        .collect();
    add_combined_terms(&mut out, &terms, match_type);
    push_if_set(&mut out, custom_text.to_string());
    out.join(" ").trim().to_string()
}

/// Waystone builder: rarity, tier, revives, wanted/unwanted mods, flags, quantifiers.
#[allow(clippy::too_many_arguments)]
pub fn generate_waystone_regex(
    rarity: Rarity,
    min_tier: i64,
    max_tier: i64,
    min_revives: i64,
    max_revives: i64,
    corrupted: bool,
    uncorrupted: bool,
    delirious: bool,
    round10: bool,
    match_type: &str,
    wanted: &[AffixOption],
    unwanted: &[AffixOption],
    quantifiers: &[(String, String)],
    custom_text: &str,
) -> String {
    let mut out: Vec<String> = Vec::new();
    push_if_set(&mut out, generate_rarity_regex(rarity));
    push_if_set(&mut out, tier_regex(min_tier, max_tier));
    push_if_set(&mut out, revive_regex(min_revives, max_revives));

    let terms: Vec<String> = wanted
        .iter()
        .filter(|a| a.selected)
        .map(|a| a.fragment(round10))
        .filter(|s| !s.trim().is_empty())
        .collect();
    add_combined_terms(&mut out, &terms, match_type);

    let blocked: Vec<String> = unwanted
        .iter()
        .filter(|a| a.selected)
        .map(|a| a.fragment(round10).trim().trim_matches('"').to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if !blocked.is_empty() {
        out.push(format!("\"!{}\"", blocked.join("|")));
    }

    if delirious {
        out.push("\"delir\"".to_string());
    }
    if corrupted && !uncorrupted {
        out.push("\"corr\"".to_string());
    }
    if !corrupted && uncorrupted {
        out.push("\"!corr\"".to_string());
    }
    for (label, number) in quantifiers {
        let fragment = generate_number_regex(number, round10);
        if !fragment.trim().is_empty() {
            out.push(format!("\"{label}{fragment}%\""));
        }
    }
    push_if_set(&mut out, custom_text.to_string());
    out.join(" ").trim().to_string()
}

/// Relic (Trial of the Sekhemas) builder: prefixes + suffixes, no value narrowing.
pub fn generate_relic_regex(
    match_type: &str,
    prefixes: &[AffixOption],
    suffixes: &[AffixOption],
    custom_text: &str,
) -> String {
    let terms: Vec<String> = prefixes
        .iter()
        .chain(suffixes)
        .filter(|a| a.selected)
        .map(|a| a.fragment(false))
        .filter(|s| !s.trim().is_empty())
        .collect();
    let mut out: Vec<String> = Vec::new();
    add_combined_terms(&mut out, &terms, match_type);
    push_if_set(&mut out, custom_text.to_string());
    out.join(" ").trim().to_string()
}

/// Vendor builder: `${condition}` is "AND" (all groups) or anything else (one OR group).
pub fn generate_vendor_regex(selected_terms: &[String], condition: &str, custom_text: &str) -> String {
    let terms: Vec<String> = selected_terms.iter().cloned().collect();
    let match_type = if condition.eq_ignore_ascii_case("AND") { "all" } else { "any" };
    let mut out: Vec<String> = Vec::new();
    add_combined_terms(&mut out, &terms, match_type);
    push_if_set(&mut out, custom_text.to_string());
    out.join(" ").trim().to_string()
}

// ------------------------------------------------------------------- internals

fn push_if_set(out: &mut Vec<String>, value: String) {
    let trimmed = value.trim();
    if !trimmed.is_empty() {
        out.push(trimmed.to_string());
    }
}

fn add_combined_terms(out: &mut Vec<String>, terms: &[String], match_type: &str) {
    // Trim, drop empties, dedupe case-insensitively (first wins), then join.
    let mut cleaned: Vec<String> = Vec::new();
    for term in terms {
        let t = term.trim().trim_matches('"').trim().to_string();
        if t.is_empty() {
            continue;
        }
        if !cleaned.iter().any(|e| e.eq_ignore_ascii_case(&t)) {
            cleaned.push(t);
        }
    }
    if cleaned.is_empty() {
        return;
    }
    if match_type.eq_ignore_ascii_case("all") {
        for term in cleaned {
            out.push(format!("\"{term}\""));
        }
    } else {
        out.push(format!("\"{}\"", cleaned.join("|")));
    }
}

fn tablet_type_regex(types: &[&str]) -> String {
    const MAP: [(&str, &str); 7] = [
        ("irradiated", "rra"),
        ("ritual", "tual"),
        ("delirium", "liri"),
        ("breach", "eac"),
        ("abyss", "byss"),
        ("temple", "empl"),
        ("overseer", "eer"),
    ];
    let mut picked: Vec<&str> = Vec::new();
    for t in types {
        let lower = t.to_ascii_lowercase();
        if let Some((_, frag)) = MAP.iter().find(|(name, _)| *name == lower) {
            picked.push(frag);
        }
    }
    // None selected, or every type selected, means "no filter".
    if picked.is_empty() || picked.len() == MAP.len() {
        return String::new();
    }
    if picked.len() != 1 {
        return format!("\"({})\"", picked.join("|"));
    }
    format!("\"{}\"", picked[0])
}

fn uses_remaining_regex(n: u32) -> String {
    if !(1..=18).contains(&n) {
        return String::new();
    }
    let body = if n < 10 {
        let tail = if n == 9 { "9".to_string() } else { format!("[{n}-9]") };
        format!("({tail}|1[0-8])")
    } else {
        format!("(1[{}-8])", n % 10)
    };
    format!("\"{body} us\"")
}

fn tier_regex(min: i64, max: i64) -> String {
    // Full range or incomplete input means no filter. Note `max == 0` is rejected
    // by the `max < 1` check below.
    if max == 0 && min == 0 {
        return String::new();
    }
    if max != 0 && min > max {
        return String::new();
    }
    if min < 1 || max < 1 {
        return String::new();
    }
    if min <= 1 && max == 16 {
        return String::new();
    }

    // Single-digit tiers (1..9) and two-digit tiers (10..16) need different shapes
    // because the rendered text is "Tier 7" / "Tier 12". A tier above 9 contributes
    // nothing to the single-digit half, which is why a 15-16 filter produces only the
    // two-digit form.
    let low_count = ((max + 1).min(10) - min).max(0);
    let low: Vec<i64> = if low_count > 0 { (min..min + low_count).collect() } else { Vec::new() };
    let high_start = min.max(10);
    let high_count = (max + 1 - high_start).max(0);
    let high: Vec<i64> =
        if high_count > 0 { (high_start..high_start + high_count).collect() } else { Vec::new() };

    let low_text = match low.len() {
        0 => String::new(),
        1 => low[0].to_string(),
        2 => format!("[{}]", low.iter().map(|v| v.to_string()).collect::<String>()),
        _ => format!("[{}-{}]", low[0], low[low.len() - 1]),
    };
    let high_text = match high.len() {
        0 => String::new(),
        1 => high[0].to_string(),
        _ => format!(
            "1[{}]",
            high.iter().map(|v| v.to_string().pop().unwrap_or('0')).collect::<String>()
        ),
    };

    let low_part = if low_text.is_empty() { String::new() } else { format!("r {low_text}\\)") };
    let high_part = if high_text.is_empty() { String::new() } else { format!("{high_text}\\)") };
    let joined: Vec<&str> = [low_part.as_str(), high_part.as_str()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect();
    if joined.is_empty() {
        return String::new();
    }
    format!("\"{}\"", joined.join("|"))
}

fn revive_regex(min: i64, max: i64) -> String {
    if min > max || min < 0 || max < 0 {
        return String::new();
    }
    if min <= 0 && max == 6 {
        return String::new();
    }
    let values: Vec<i64> = (min..=max).collect();
    let text = match values.len() {
        0 => String::new(),
        1 => values[0].to_string(),
        2 => format!("[{}]", values.iter().map(|v| v.to_string()).collect::<String>()),
        _ => format!("[{}-{}]", values[0], values[values.len() - 1]),
    };
    if text.is_empty() {
        return String::new();
    }
    format!("\"le: {text}\"")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn any() -> Rarity {
        Rarity::default()
    }

    #[test]
    fn rarity_single_and_multiple() {
        assert_eq!(generate_rarity_regex(Rarity { normal: false, magic: true, rare: false }), "\"y: m\"");
        assert_eq!(
            generate_rarity_regex(Rarity { normal: false, magic: true, rare: true }),
            "\"y: (m|r)\""
        );
        assert_eq!(generate_rarity_regex(any()), "", "no rarity selected");
        assert_eq!(
            generate_rarity_regex(Rarity { normal: true, magic: true, rare: true }),
            "",
            "all three is not a filter"
        );
    }

    #[test]
    fn tablet_type_grouping() {
        let none: Vec<&str> = Vec::new();
        assert_eq!(tablet_type_regex(&none), "");
        assert_eq!(tablet_type_regex(&["Ritual"]), "\"tual\"");
        assert_eq!(tablet_type_regex(&["Ritual", "Breach"]), "\"(tual|eac)\"");
        let all = ["Irradiated", "Ritual", "Delirium", "Breach", "Abyss", "Temple", "Overseer"];
        assert_eq!(tablet_type_regex(&all), "", "every type selected means no filter");
    }

    #[test]
    fn uses_remaining_ranges() {
        assert_eq!(uses_remaining_regex(0), "");
        assert_eq!(uses_remaining_regex(19), "");
        assert_eq!(uses_remaining_regex(5), "\"([5-9]|1[0-8]) us\"");
        assert_eq!(uses_remaining_regex(9), "\"(9|1[0-8]) us\"");
        assert_eq!(uses_remaining_regex(12), "\"(1[2-8]) us\"");
    }

    #[test]
    fn tier_ranges() {
        assert_eq!(tier_regex(0, 0), "");
        assert_eq!(tier_regex(1, 16), "", "full range is not a filter");
        assert_eq!(tier_regex(10, 5), "", "inverted range");
        assert_eq!(tier_regex(15, 16), "\"1[56]\\)\"");
        assert_eq!(tier_regex(1, 1), "\"r 1\\)\"");
        assert_eq!(tier_regex(1, 3), "\"r [1-3]\\)\"");
    }

    #[test]
    fn revive_ranges() {
        assert_eq!(revive_regex(0, 6), "", "full range is not a filter");
        assert_eq!(revive_regex(2, 2), "\"le: 2\"");
        assert_eq!(revive_regex(1, 2), "\"le: [12]\"");
        assert_eq!(revive_regex(3, 6), "\"le: [3-6]\"");
        assert_eq!(revive_regex(5, 2), "");
    }

    #[test]
    fn vendor_any_vs_all() {
        let terms = vec![r#""fi.+res""#.to_string(), r#""co.+res""#.to_string()];
        assert_eq!(generate_vendor_regex(&terms, "ANY", ""), "\"fi.+res|co.+res\"");
        assert_eq!(generate_vendor_regex(&terms, "AND", ""), "\"fi.+res\" \"co.+res\"");
    }

    #[test]
    fn vendor_dedupes_and_drops_blanks() {
        let terms = vec!["mov".to_string(), "MOV".to_string(), "  ".to_string()];
        assert_eq!(generate_vendor_regex(&terms, "ANY", ""), "\"mov\"");
    }

    #[test]
    fn vendor_appends_custom_text() {
        assert_eq!(
            generate_vendor_regex(&[r#""fi.+res""#.to_string()], "ANY", "\"cha\""),
            "\"fi.+res\" \"cha\""
        );
    }

    #[test]
    fn tablet_combines_sections_in_order() {
        let out = generate_tablet_regex(
            Rarity { normal: false, magic: false, rare: true },
            &["Ritual"],
            Some(6),
            false,
            "any",
            &[AffixOption {
                regex: "a chaos".into(),
                selected: true,
                ..Default::default()
            }],
            "",
        );
        assert_eq!(out, "\"y: r\" \"tual\" \"([6-9]|1[0-8]) us\" \"a chaos\"");
    }

    #[test]
    fn unselected_affixes_are_ignored() {
        let out = generate_tablet_regex(
            any(),
            &[],
            None,
            false,
            "any",
            &[AffixOption { regex: "a chaos".into(), selected: false, ..Default::default() }],
            "",
        );
        assert_eq!(out, "");
    }

    #[test]
    fn waystone_unwanted_mods_become_one_negated_group() {
        let out = generate_waystone_regex(
            any(),
            15,
            16,
            0,
            6,
            false,
            false,
            false,
            false,
            "any",
            &[],
            &[
                AffixOption { regex: "a chaos".into(), selected: true, ..Default::default() },
                AffixOption { regex: "s of it".into(), selected: true, ..Default::default() },
            ],
            &[],
            "",
        );
        assert_eq!(out, "\"1[56]\\)\" \"!a chaos|s of it\"");
    }

    #[test]
    fn waystone_corruption_flags_are_mutually_exclusive() {
        let base = |corrupted, uncorrupted| {
            generate_waystone_regex(
                any(), 0, 0, 0, 6, corrupted, uncorrupted, false, false, "any", &[], &[], &[], "",
            )
        };
        assert_eq!(base(true, false), "\"corr\"");
        assert_eq!(base(false, true), "\"!corr\"");
        assert_eq!(base(false, false), "");
        assert_eq!(base(true, true), "", "both selected cancels out");
    }

    #[test]
    fn waystone_quantifiers_wrap_label_and_percent() {
        let out = generate_waystone_regex(
            any(),
            0,
            0,
            0,
            6,
            false,
            false,
            true,
            false,
            "any",
            &[],
            &[],
            &[("".to_string(), "80".to_string())],
            "",
        );
        assert_eq!(out, "\"delir\" \"([8-9].|\\d..)%\"");
    }

    #[test]
    fn relic_splits_prefixes_then_suffixes_into_one_group() {
        let out = generate_relic_regex(
            "any",
            &[AffixOption { regex: "we".into(), selected: true, ..Default::default() }],
            &[AffixOption { regex: "vo".into(), selected: true, ..Default::default() }],
            "",
        );
        assert_eq!(out, "\"we|vo\"");
    }
}
