//! Zone lore for the campaign companion.
//!
//! The campaign HUD answers *what to do next*. This table answers the question a new
//! player asks underneath it: *where am I, what is happening, and why does it matter*.
//! It is deliberately small and hand-written — one sentence per zone, one paragraph per
//! act — because the value is in editing, not in volume. The full story is an HTML file
//! elsewhere; this is the part that fits in a glance mid-fight.
//!
//! Lookup is `(act, zone name)` rather than zone id: `Client.txt` zone ids repeat across
//! acts (`g4_town` is Kingsmarch in both Act 4 and the Act 7 interlude) and a few ids are
//! even reused for two different names in the shipped zone table.

use std::collections::HashMap;

use anyhow::{Context, Result};
use serde::Deserialize;

const LORE_JSON: &str = include_str!("../data/campaign-lore-poe2.json");

/// The text the timed companion card draws. Already resolved and display-ready.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    /// Eyebrow heading, e.g. `ACT 1 · OGHAM COUNTY`.
    pub title: String,
    /// The zone's display name, repeated on the card so it reads on its own.
    pub zone: String,
    /// Where you are: one sentence of place.
    pub place: String,
    /// What is happening in the story at this act.
    pub now: String,
    /// The thread you are pulling: the story objective.
    pub thread: String,
}

#[derive(Debug, Deserialize)]
struct LoreFile {
    acts: Vec<ActEntry>,
    zones: Vec<ZoneEntry>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ActEntry {
    act_number: u32,
    chapter: String,
    now: String,
    thread: String,
}

#[derive(Debug, Clone, Deserialize)]
struct ZoneEntry {
    act: u32,
    name: String,
    place: String,
    #[serde(default)]
    now: Option<String>,
    #[serde(default)]
    thread: Option<String>,
}

#[derive(Debug, Clone)]
struct ZoneText {
    place: String,
    now: Option<String>,
    thread: Option<String>,
}

/// The parsed lore tables, compiled into the binary.
#[derive(Debug, Clone, Default)]
pub struct Lore {
    acts: HashMap<u32, ActEntry>,
    /// `(act, lowercased trimmed zone name)` → the zone's place and optional beat overrides.
    zones: HashMap<(u32, String), ZoneText>,
}

impl Lore {
    /// Parse the lore table compiled into the binary.
    pub fn embedded() -> Result<Self> {
        Self::from_json(LORE_JSON)
    }

    fn from_json(json: &str) -> Result<Self> {
        // Match the route loader and tolerate a byte-order mark from hand edits.
        let json = json.strip_prefix('\u{feff}').unwrap_or(json);
        let file: LoreFile = serde_json::from_str(json).context("parse campaign lore")?;
        let mut acts = HashMap::with_capacity(file.acts.len());
        for act in file.acts {
            acts.insert(act.act_number, act);
        }
        let mut zones = HashMap::with_capacity(file.zones.len());
        for zone in file.zones {
            zones.insert(
                (zone.act, key(&zone.name)),
                ZoneText {
                    place: zone.place,
                    now: zone.now,
                    thread: zone.thread,
                },
            );
        }
        Ok(Self { acts, zones })
    }

    /// The parsed table once. Parsing is a few kilobytes of JSON, but a frame must not
    /// pay for it.
    pub fn shared() -> &'static Lore {
        static LORE: std::sync::OnceLock<Lore> = std::sync::OnceLock::new();
        LORE.get_or_init(|| Lore::embedded().unwrap_or_default())
    }

    /// Resolve one zone to a card. `None` means the table has no entry, which the caller
    /// must treat as "stay quiet" rather than inventing text.
    pub fn card(&self, zone: &str, act: u32) -> Option<Card> {
        let zone = zone.trim();
        if zone.is_empty() {
            return None;
        }
        let zone_text = self.zones.get(&(act, key(zone)))?;
        let act = self.acts.get(&act)?;
        let number = act.act_number;
        Some(Card {
            title: format!("ACT {number} · {}", act.chapter.to_uppercase()),
            zone: zone.to_string(),
            place: zone_text.place.clone(),
            now: zone_text.now.as_deref().unwrap_or(&act.now).to_string(),
            thread: zone_text.thread.as_deref().unwrap_or(&act.thread).to_string(),
        })
    }

    /// Whether the act has narrative text, independent of a zone entry.
    #[allow(dead_code)] // asserted by the lore tests
    pub fn knows_act(&self, act: u32) -> bool {
        self.acts.contains_key(&act)
    }
}

fn key(name: &str) -> String {
    name.trim().to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::route::Route;

    fn lore() -> Lore {
        Lore::embedded().expect("embedded lore parses")
    }

    /// Every campaign zone must have a place line. A gap would make the companion go
    /// silent for exactly the zone a new player needed it.
    #[test]
    fn every_campaign_zone_has_a_place_line() {
        let lore = lore();
        let route = Route::embedded().expect("route parses");
        let mut missing = Vec::new();
        for step in &route.steps {
            if lore.card(&step.step.zone, step.act_number).is_none() {
                missing.push(format!("act {} · {}", step.act_number, step.step.zone));
            }
        }
        missing.sort();
        missing.dedup();
        assert!(
            missing.is_empty(),
            "{} zone/act pairs have no lore entry: {missing:?}",
            missing.len()
        );
    }

    #[test]
    fn every_act_has_a_chapter_and_a_thread() {
        let lore = lore();
        let route = Route::embedded().expect("route parses");
        for act in 1..=7 {
            assert!(lore.knows_act(act), "act {act} has no narrative");
            let step = route
                .steps
                .iter()
                .find(|s| s.act_number == act)
                .unwrap_or_else(|| panic!("route has no act {act}"));
            let card = lore
                .card(&step.step.zone, act)
                .unwrap_or_else(|| panic!("act {act} zone has no card"));
            assert!(!card.now.trim().is_empty(), "act {act} needs a now line");
            assert!(!card.thread.trim().is_empty(), "act {act} needs a thread line");
            assert!(card.title.starts_with(&format!("ACT {act} ")));
        }
    }

    /// The card is meant to be read in a glance. These ceilings keep future edits honest.
    #[test]
    fn entries_stay_short_enough_for_a_glance() {
        let lore = lore();
        for act in 1..=7 {
            let act_entry = &lore.acts[&act];
            assert!(act_entry.now.chars().count() <= 170, "act {act} now is too long");
            assert!(
                act_entry.thread.chars().count() <= 120,
                "act {act} thread is too long"
            );
        }
        for ((act, name), zone_text) in &lore.zones {
            assert!(
                zone_text.place.chars().count() <= 120,
                "act {act} {name} place line is too long: {}",
                zone_text.place
            );
            if let Some(now) = zone_text.now.as_deref() {
                assert!(now.chars().count() <= 170, "act {act} {name} now is too long: {now}");
            }
            if let Some(thread) = zone_text.thread.as_deref() {
                assert!(
                    thread.chars().count() <= 120,
                    "act {act} {name} thread is too long: {thread}"
                );
            }
        }
    }

    #[test]
    fn route_zones_progress_story_without_repeating_same_now_line() {
        let lore = lore();
        let route = Route::embedded().expect("route parses");
        let mut prev: Option<(u32, String, String)> = None;
        for step in &route.steps {
            let act = step.act_number;
            let zone = step.step.zone.trim();
            let card = lore.card(zone, act).expect("route zone has lore");
            if let Some((prev_act, prev_zone, prev_now)) = &prev {
                if *prev_act == act && !prev_zone.eq_ignore_ascii_case(zone) {
                    assert_ne!(
                        card.now, *prev_now,
                        "act {act}: adjacent zones '{prev_zone}' and '{zone}' repeated the same now text"
                    );
                }
            }
            prev = Some((act, zone.to_string(), card.now));
        }
    }

    #[test]
    fn a_zone_resolves_case_insensitively_and_carries_its_act() {
        let lore = lore();
        let card = lore
            .card("  the riverbank ", 1)
            .expect("the riverbank resolves");
        assert_eq!(card.zone, "the riverbank");
        assert_eq!(card.title, "ACT 1 · OGHAM COUNTY");
        assert!(card.place.contains("shore"));
        assert!(card.now.contains("Geonor"));
        assert!(card.thread.contains("Ogham Manor"));
    }

    /// One name can belong to more than one act; the act is part of the key so Act 7's
    /// Kingsmarch is not forced to share Act 4's line.
    #[test]
    fn the_same_name_resolves_per_act() {
        let lore = lore();
        let act4 = lore.card("Kingsmarch", 4).expect("act 4 Kingsmarch");
        let act7 = lore.card("Kingsmarch", 7).expect("act 7 Kingsmarch");
        assert_ne!(act4.place, act7.place, "the two Kingsmarch visits differ");
    }

    #[test]
    fn unknown_zone_or_act_is_quiet() {
        let lore = lore();
        assert!(lore.card("No Such Place", 1).is_none());
        assert!(lore.card("The Riverbank", 99).is_none());
        assert!(lore.card("", 1).is_none());
        assert!(!lore.knows_act(99));
    }
}
