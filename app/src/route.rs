/// The campaign route: zone → ordered steps, across all acts.
///
/// The two JSON files are compiled into the binary (~216 KB). An earlier version
/// read them from `data/` next to the executable, which broke whenever the app was
/// started from a different working directory; embedding removes that whole class
/// of bug and makes the build genuinely single-file.

use std::collections::{HashMap, HashSet};

use anyhow::{Context, Result};
use serde::Deserialize;

const ROUTE_JSON: &str = include_str!("../data/campaign-route-poe2.json");
const ZONES_JSON: &str = include_str!("../data/campaign-zones-poe2.json");

/// Normalise PoE 2 alternate, first-visit, or merged internal zone IDs onto the route's.
///
/// The game reports a first visit with a suffix (`g2_3a` for the blocked Halani Gates,
/// `g3_10_airlock` for the Temple of Chaos airlock) and merges two areas into one id
/// (`g2_12` now carries both Dreadnought stages). The route names the area once, so every
/// comparison — entering a zone, a step's `nextZoneId`, a log audit — canonicalises first.
pub fn canonical_zone_id(zone_id: &str) -> &str {
    if zone_id.eq_ignore_ascii_case("g2_3a") {
        "g2_3"
    } else if zone_id.eq_ignore_ascii_case("g2_12") {
        "g2_12_2"
    } else if zone_id.eq_ignore_ascii_case("g3_10_airlock") {
        "g3_10"
    } else if zone_id.eq_ignore_ascii_case("g4_8a") {
        "g4_8b"
    } else if zone_id.eq_ignore_ascii_case("g4_11_1a") {
        "g4_11_1b"
    } else if zone_id.eq_ignore_ascii_case("p2_2") {
        "p2_1"
    } else {
        zone_id
    }
}

/// One step of the campaign, as shipped in the data file.
/// Some fields are not read yet (reward/quest/layout tips belong in the overlay's
/// detail view).
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Step {
    pub id: String,
    /// `kill_boss`, `navigation`, `waypoint`, `quest_item`, ... (10 kinds).
    #[serde(rename = "type")]
    pub kind: String,
    /// Human zone name, e.g. "The Riverbank".
    pub zone: String,
    pub description: String,
    #[serde(default)]
    pub hint: Option<String>,
    #[serde(default)]
    pub reward: Option<String>,
    #[serde(default)]
    pub quest: Option<String>,
    /// Internal zone id from `Client.txt`, e.g. `g1_1`.
    #[serde(default)]
    pub zone_id: Option<String>,
    /// Zone the step leads into, when the step is "go to X".
    #[serde(default)]
    pub next_zone_id: Option<String>,
    #[serde(default)]
    pub layout_tip: Option<String>,
    #[serde(default)]
    pub optional_note: Option<String>,
}

impl Step {
    /// True when this step flags a good farming/leveling zone (`XP+`).
    pub fn is_xp_zone(&self) -> bool {
        let has_xp = |opt: Option<&str>| {
            opt.is_some_and(|s| {
                let l = s.to_ascii_lowercase();
                l.contains("exp") || l.contains("xp") || l.contains("leveling") || l.contains("farm")
            })
        };
        has_xp(self.reward.as_deref())
            || has_xp(self.optional_note.as_deref())
            || has_xp(self.hint.as_deref())
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Act {
    act_number: u32,
    act_name: String,
    steps: Vec<Step>,
}

#[derive(Debug, Deserialize)]
struct RouteFile {
    acts: Vec<Act>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ZonesFile {
    zones_by_act: Vec<ActZones>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ActZones {
    zones: Vec<Zone>,
}

#[derive(Debug, Deserialize)]
struct Zone {
    id: String,
    name: String,
}

/// A step with its act resolved, in campaign order.
#[derive(Debug, Clone)]
pub struct FlatStep {
    pub act_number: u32,
    pub act_name: String,
    pub step: Step,
}

/// The whole campaign, flattened into one ordered list.
#[derive(Debug, Clone, Default)]
pub struct Route {
    pub steps: Vec<FlatStep>,
    /// Zone id (`g1_1`) → display name ("The Riverbank").
    pub zone_names: HashMap<String, String>,
}

impl Route {
    /// Parse the route and zone tables compiled into the binary.
    pub fn embedded() -> Result<Self> {
        Self::from_json(ROUTE_JSON, ZONES_JSON)
    }

    fn from_json(route_json: &str, zones_json: &str) -> Result<Self> {
        // The route file carries a UTF-8 BOM, which serde_json rejects.
        let route_json = route_json.strip_prefix('\u{feff}').unwrap_or(route_json);
        let zones_json = zones_json.strip_prefix('\u{feff}').unwrap_or(zones_json);
        let route: RouteFile = serde_json::from_str(route_json).context("parse campaign route")?;
        let zones: ZonesFile = serde_json::from_str(zones_json).context("parse campaign zones")?;

        let mut zone_names = HashMap::new();
        for act in &zones.zones_by_act {
            for z in &act.zones {
                zone_names.insert(z.id.to_ascii_lowercase(), z.name.clone());
            }
        }

        let mut steps = Vec::new();
        for act in route.acts {
            for step in act.steps {
                steps.push(FlatStep {
                    act_number: act.act_number,
                    act_name: act.act_name.clone(),
                    step,
                });
            }
        }
        Ok(Self { steps, zone_names })
    }

    pub fn len(&self) -> usize {
        self.steps.len()
    }

    /// The route parsed once, for views that need to look ahead. Parsing the embedded
    /// tables costs a few milliseconds, so it must not happen inside a frame.
    pub fn shared() -> &'static Route {
        static ROUTE: std::sync::OnceLock<Route> = std::sync::OnceLock::new();
        ROUTE.get_or_init(|| Route::embedded().unwrap_or_default())
    }

    #[allow(dead_code)] // clippy wants it alongside `len`
    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }

    /// Display name for a `Client.txt` zone id, falling back to the raw id.
    pub fn zone_name<'a>(&'a self, zone_id: &'a str) -> &'a str {
        self.zone_names
            .get(&zone_id.to_ascii_lowercase())
            .map(String::as_str)
            .unwrap_or(zone_id)
    }

    /// Index of the last step whose zone is `zone_id`, whatever its completion state.
    pub fn last_step_in_zone(&self, zone_id: &str) -> Option<usize> {
        self.steps.iter().rposition(|f| {
            f.step
                .zone_id
                .as_deref()
                .is_some_and(|id| id.eq_ignore_ascii_case(zone_id))
        })
    }

    /// Does the route know this area at all?
    pub fn knows_zone(&self, zone_id: &str) -> bool {
        self.steps.iter().any(|f| {
            f.step
                .zone_id
                .as_deref()
                .is_some_and(|id| id.eq_ignore_ascii_case(zone_id))
        })
    }

    /// The step in `zone_id` closest to `around`, whether it is ticked or not.
    ///
    /// The pair to [`Route::open_in_zone_near`] for questions that must not depend on
    /// completion state — which act a repeated id belongs to stays fixed for the whole run.
    /// Open-ness only chooses which occurrence's name to draw.
    pub fn nearest_step_in_zone(&self, zone_id: &str, around: usize) -> Option<usize> {
        self.steps
            .iter()
            .enumerate()
            .filter(|(_, f)| {
                f.step
                    .zone_id
                    .as_deref()
                    .is_some_and(|id| id.eq_ignore_ascii_case(zone_id))
            })
            .min_by_key(|(index, _)| index.abs_diff(around))
            .map(|(index, _)| index)
    }

    /// The open step in `zone_id` closest to `around`.
    ///
    /// Used for *detection* ("is this an act 1 zone?", "which act is this visit?"), where
    /// distance is the point because a zone id can repeat across acts — `g4_town` is
    /// Kingsmarch in act 4 and again at the act 7 interlude. It is deliberately not used
    /// to follow a zone change any more: a nearest search happily returns a step behind
    /// the cursor, which is how the HUD re-opened a quest that was already done. Following
    /// uses [`Route::first_open_in_zone_from`] instead.
    pub fn open_in_zone_near(
        &self,
        zone_id: &str,
        done: &HashSet<String>,
        around: usize,
    ) -> Option<usize> {
        self.steps
            .iter()
            .enumerate()
            .filter(|(_, f)| {
                f.step
                    .zone_id
                    .as_deref()
                    .is_some_and(|id| id.eq_ignore_ascii_case(zone_id))
                    && !done.contains(&f.step.id)
            })
            .min_by_key(|(index, _)| index.abs_diff(around))
            .map(|(index, _)| index)
    }

    pub fn first_open_in_zone(&self, zone_id: &str, done: &HashSet<String>) -> Option<usize> {
        // Case-insensitive on purpose: the game writes `G1_1` while the route data says
        // `g1_1`. An exact comparison compiles, passes fixtures that happen to be
        // lowercase, and then never matches a real Client.txt.
        self.steps.iter().position(|f| {
            f.step
                .zone_id
                .as_deref()
                .is_some_and(|id| id.eq_ignore_ascii_case(zone_id))
                && !done.contains(&f.step.id)
        })
    }

    /// First open step in `zone_id` at or after `from`.
    ///
    /// Zone entry follows this instead of a nearest-step search: a step behind the cursor
    /// is work the plan already answered (or a place the player has moved past), and
    /// jumping back to it is what made the HUD re-open a finished quest.
    pub fn first_open_in_zone_from(
        &self,
        zone_id: &str,
        done: &HashSet<String>,
        from: usize,
    ) -> Option<usize> {
        self.steps
            .iter()
            .enumerate()
            .skip(from)
            .find(|(_, f)| {
                f.step
                    .zone_id
                    .as_deref()
                    .is_some_and(|id| id.eq_ignore_ascii_case(zone_id))
                    && !done.contains(&f.step.id)
            })
            .map(|(index, _)| index)
    }

    /// Next step after `from` that isn't completed.
    pub fn next_open(&self, from: usize, done: &HashSet<String>) -> Option<usize> {
        (from + 1..self.steps.len()).find(|i| !done.contains(&self.steps[*i].step.id))
    }

    /// Previous step before `from` that isn't completed.
    #[allow(dead_code)] // asserted by the route tests
    pub fn prev_open(&self, from: usize, done: &HashSet<String>) -> Option<usize> {
        (0..from).rev().find(|i| !done.contains(&self.steps[*i].step.id))
    }

    /// Estimated minimum recommended character level for `step_index` (1..=65).
    pub fn min_level(&self, step_index: usize) -> u32 {
        let Some(flat) = self.steps.get(step_index) else {
            return 1;
        };
        // Explicit "Level NN" in reward/hint wins when present.
        for src in [flat.step.reward.as_deref(), flat.step.hint.as_deref()] {
            if let Some(text) = src {
                let lower = text.to_ascii_lowercase();
                if let Some(pos) = lower.find("level ") {
                    let digits: String = text[pos + 6..]
                        .chars()
                        .skip_while(|c| !c.is_ascii_digit())
                        .take_while(|c| c.is_ascii_digit())
                        .collect();
                    if let Ok(lvl) = digits.parse::<u32>() {
                        if (1..=100).contains(&lvl) {
                            return lvl;
                        }
                    }
                }
            }
        }
        let (lo, hi) = match flat.act_number {
            1 => (1u32, 16u32),
            2 => (17, 32),
            3 => (33, 45),
            4 => (46, 55),
            5 => (56, 59),
            6 => (60, 62),
            _ => (63, 65),
        };
        let mut act_start = step_index;
        while act_start > 0 && self.steps[act_start - 1].act_number == flat.act_number {
            act_start -= 1;
        }
        let mut act_end = step_index;
        while act_end + 1 < self.steps.len() && self.steps[act_end + 1].act_number == flat.act_number {
            act_end += 1;
        }
        let span = (act_end - act_start).max(1) as f32;
        let t = (step_index - act_start) as f32 / span;
        lo + ((hi - lo) as f32 * t).round() as u32
    }

    /// Distinct campaign acts in order: `(act_number, act_name, first_step_index)`.
    pub fn act_starts(&self) -> Vec<(u32, String, usize)> {
        let mut out = Vec::new();
        for (idx, flat) in self.steps.iter().enumerate() {
            if out.last().is_none_or(|(num, _, _)| *num != flat.act_number) {
                out.push((flat.act_number, flat.act_name.clone(), idx));
            }
        }
        out
    }

    /// Inclusive start and exclusive end step indices `(start, end)` for the "mission"
    /// containing `step_index`: the run of consecutive steps set in the same act and zone.
    ///
    /// This is what the HUD counts down ("2 of 4"). It is deliberately narrower than the
    /// act: a player mid-fight needs to know how much is left *here*, not that step 86 of
    /// 374 is next. A zone visited twice (Clearfell on the way out, then on the way back)
    /// is two missions, because the second visit is its own list of errands.
    pub fn mission_bounds(&self, step_index: usize) -> (usize, usize) {
        let Some(flat) = self.steps.get(step_index) else {
            return (0, 0);
        };
        let same_mission = |other: &FlatStep| {
            other.act_number == flat.act_number
                && match (other.step.zone_id.as_deref(), flat.step.zone_id.as_deref()) {
                    (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
                    // Both zone ids are optional in the shipped data; fall back to the
                    // display name so a step without an id still groups sensibly.
                    _ => other.step.zone.eq_ignore_ascii_case(&flat.step.zone),
                }
        };
        let mut start = step_index;
        while start > 0 && same_mission(&self.steps[start - 1]) {
            start -= 1;
        }
        let mut end = step_index + 1;
        while end < self.steps.len() && same_mission(&self.steps[end]) {
            end += 1;
        }
        (start, end)
    }

    /// Inclusive start and exclusive end step indices `(start, end)` for the act
    /// containing `step_index`.
    pub fn act_bounds(&self, step_index: usize) -> (usize, usize) {
        if self.steps.is_empty() {
            return (0, 0);
        }
        let idx = step_index.min(self.steps.len() - 1);
        let act = self.steps[idx].act_number;
        let mut start = idx;
        while start > 0 && self.steps[start - 1].act_number == act {
            start -= 1;
        }
        let mut end = idx + 1;
        while end < self.steps.len() && self.steps[end].act_number == act {
            end += 1;
        }
        (start, end)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load() -> Route {
        Route::embedded().expect("embedded campaign data parses")
    }

    #[test]
    fn parses_the_shipped_route() {
        let r = load();
        assert_eq!(r.steps.len(), 353, "route step count");
        assert_eq!(r.steps[0].act_number, 1);
        assert!(r.steps[0].step.zone_id.is_some(), "first step has a zone id");
    }

    #[test]
    fn bom_is_stripped() {
        // The shipped file starts with a BOM; parsing proves we strip it.
        assert!(ROUTE_JSON.starts_with('\u{feff}'), "fixture still has a BOM");
        assert!(load().len() > 0);
    }

    #[test]
    fn zone_ids_resolve_to_names() {
        let r = load();
        assert_eq!(r.zone_name("g1_1"), "The Riverbank");
        assert_eq!(r.zone_name("g1_town"), "Clearfell Encampment");
        // Unknown ids fall through rather than panicking.
        assert_eq!(r.zone_name("nope"), "nope");
    }

    /// The game capitalises area ids (`G1_1`); the route data does not (`g1_1`).
    /// This difference silently disabled the tracker until it was caught by running
    /// against a real Client.txt.
    #[test]
    fn the_furthest_campaign_area_in_a_log_is_found() {
        // The shape of a real session: campaign areas, then endgame areas the route does
        // not know. Recovery must land on the last campaign step, not on the endgame.
        let route = load();
        let areas = ["G1_1", "G1_5", "G2_3", "MapWillow", "IncursionTemple"];
        let furthest = areas
            .iter()
            .filter(|zone| route.knows_zone(zone))
            .filter_map(|zone| route.last_step_in_zone(zone))
            .max();
        assert!(furthest.is_some(), "the campaign areas should be recognised");
        assert!(
            !route.knows_zone("MapWillow") && !route.knows_zone("IncursionTemple"),
            "endgame areas must not be treated as campaign steps"
        );
        let step = furthest.unwrap();
        assert!(step > 0, "recovery should not stop at the first step");
    }

    #[test]
    fn zone_matching_ignores_case() {
        let route = load();
        let done = std::collections::HashSet::new();
        let lower = route.first_open_in_zone("g1_1", &done);
        let upper = route.first_open_in_zone("G1_1", &done);
        assert!(lower.is_some(), "the route should know g1_1");
        assert_eq!(lower, upper, "G1_1 must resolve to the same step as g1_1");
    }

    /// When a real Client.txt is present, the route should recognise the campaign
    /// areas it mentions. Skipped when the game is not installed.
    #[test]
    fn real_client_log_areas_match_the_route() {
        let Some(path) = crate::clientlog::candidate_paths()
            .into_iter()
            .find(|path| path.exists())
        else {
            eprintln!("no Client.txt available; skipping");
            return;
        };
        let Ok(text) = std::fs::read_to_string(&path) else {
            eprintln!("Client.txt unreadable; skipping");
            return;
        };
        let route = load();
        let known: std::collections::HashSet<&str> = route
            .steps
            .iter()
            .filter_map(|f| f.step.zone_id.as_deref())
            .collect();
        let mut seen = 0usize;
        let mut matched = 0usize;
        for line in text.lines() {
            let Some(rest) = line.split_once("area \"").map(|(_, r)| r) else {
                continue;
            };
            let Some((area, _)) = rest.split_once('"') else { continue };
            seen += 1;
            if known.iter().any(|id| id.eq_ignore_ascii_case(area)) {
                matched += 1;
            }
        }
        eprintln!("real Client.txt: {matched} of {seen} zone events are campaign areas");
        assert!(seen > 0, "the log should contain zone events");
        assert!(
            matched > 0,
            "no area in the real log matched the route — the ids or their case are wrong"
        );
    }

    #[test]
    fn zone_lookup_prefers_the_first_outstanding_step() {
        let r = load();
        let done = HashSet::new();
        let first = r.first_open_in_zone("g1_1", &done).expect("g1_1 has steps");
        assert_eq!(r.steps[first].step.zone_id.as_deref(), Some("g1_1"));

        // Completing it moves us to the next step in the same zone.
        let mut done = HashSet::new();
        done.insert(r.steps[first].step.id.clone());
        let second = r.first_open_in_zone("g1_1", &done).unwrap();
        assert!(second > first);
    }

    #[test]
    fn a_zone_id_that_spans_two_acts_resolves_to_the_nearby_act() {
        // `g4_town` is Kingsmarch in act 4 and again at the act 7 interlude. Matching the
        // first occurrence sent an act 7 visit back to act 4 (and the engine then treated
        // it as a new character and cleared progress).
        let r = load();
        let done = HashSet::new();
        let occurrences: Vec<usize> = r
            .steps
            .iter()
            .enumerate()
            .filter(|(_, s)| {
                s.step
                    .zone_id
                    .as_deref()
                    .is_some_and(|id| id.eq_ignore_ascii_case("g4_town"))
            })
            .map(|(index, _)| index)
            .collect();
        assert!(occurrences.len() > 2, "the fixture must repeat the zone id");
        let (first, last) = (occurrences[0], *occurrences.last().unwrap());
        assert_ne!(
            r.steps[first].act_number, r.steps[last].act_number,
            "the fixture must span two acts"
        );
        assert_eq!(r.open_in_zone_near("g4_town", &done, last), Some(last));
        assert_eq!(r.open_in_zone_near("g4_town", &done, first), Some(first));

        // Ticking the visit must not move the act: the nearest step is the nearest step
        // whether it is done or not.
        let mut all_done = HashSet::new();
        for index in &occurrences {
            all_done.insert(r.steps[*index].step.id.clone());
        }
        assert_eq!(r.nearest_step_in_zone("g4_town", last), Some(last));
        assert_eq!(r.nearest_step_in_zone("g4_town", first), Some(first));
        assert_eq!(
            r.open_in_zone_near("g4_town", &all_done, first),
            None,
            "every occurrence is ticked, so an open-only search has nothing left"
        );
    }

    #[test]
    fn next_and_prev_skip_completed_steps() {
        let r = load();
        let mut done = HashSet::new();
        done.insert(r.steps[1].step.id.clone());
        assert_eq!(r.next_open(0, &done), Some(2));
        assert_eq!(r.prev_open(2, &done), Some(0));
    }

    #[test]
    fn xp_zones_and_min_levels_are_computed() {
        let r = load();
        assert!(r.steps.iter().any(|s| s.step.is_xp_zone()), "route contains XP+ zones");
        let first_lvl = r.min_level(0);
        let last_lvl = r.min_level(r.steps.len() - 1);
        assert!(first_lvl >= 1 && first_lvl <= 5);
        assert!(last_lvl >= 60 && last_lvl <= 65);
    }

    #[test]
    fn act_starts_list_ordered_acts() {
        let r = load();
        let acts = r.act_starts();
        assert!(acts.len() >= 3, "expected multiple campaign acts, got {}", acts.len());
        assert_eq!(acts[0].0, 1);
        assert_eq!(acts[0].2, 0);
        for w in acts.windows(2) {
            assert!(w[0].2 < w[1].2, "step indices must strictly increase");
        }
    }

    #[test]
    fn zone_name_ignores_case() {
        let r = load();
        assert_eq!(r.zone_name("G1_1"), "The Riverbank");
        assert_eq!(r.zone_name("G1_TOWN"), "Clearfell Encampment");
    }

    #[test]
    fn mission_bounds_cover_one_run_of_steps_in_a_zone() {
        let r = load();
        // The Riverbank: kill the Miller, then leave for town.
        assert_eq!(r.mission_bounds(0), (0, 2));
        assert_eq!(r.mission_bounds(1), (0, 2));
        // Clearfell Encampment: talk to Renly, then enter Clearfell.
        assert_eq!(r.mission_bounds(2), (2, 4));

        // A later visit to the same town is its own mission, not a continuation. Find it
        // by zone and position rather than by a hard-coded index: the route data moves.
        let first_town_visit = (2, 4);
        let later_town = (first_town_visit.1..r.len())
            .find(|&index| {
                r.steps[index]
                    .step
                    .zone_id
                    .as_deref()
                    .is_some_and(|zone| zone.eq_ignore_ascii_case("g1_town"))
                    && r.mission_bounds(index).0 > first_town_visit.1
            })
            .expect("a second visit to Clearfell Encampment exists");
        let (later_start, later_end) = r.mission_bounds(later_town);
        assert!(later_start >= first_town_visit.1, "the later visit comes after the first");
        assert!(later_end > later_start && later_end <= r.len());

        // The last mission of act 1 ends on the act boundary, never crosses it.
        let (_, act1_end) = r.act_bounds(0);
        assert_eq!(r.mission_bounds(act1_end - 1).1, act1_end);
    }

    /// Every step must name a zone the shipped table knows (by id *and* by display name),
    /// and every "go to X" must lead to an area the route later visits. This is the check
    /// that would have caught "Enter The Red Vale" being filed under The Grim Tangle: the
    /// Red Vale is only reachable from The Grelwood, so that step could never be ticked by
    /// walking its own transition and came back as "previous quest" on the HUD.
    #[test]
    fn every_step_names_a_known_zone_and_leads_somewhere_later() {
        let r = load();
        let zones: ZonesFile = serde_json::from_str(
            ZONES_JSON.strip_prefix('\u{feff}').unwrap_or(ZONES_JSON),
        )
        .expect("the zone table parses");
        let mut names: HashMap<String, Vec<String>> = HashMap::new();
        for act in zones.zones_by_act {
            for zone in act.zones {
                names
                    .entry(zone.id.to_ascii_lowercase())
                    .or_default()
                    .push(zone.name);
            }
        }

        for (index, flat) in r.steps.iter().enumerate() {
            let zone_id = flat.step.zone_id.as_deref().expect("every step has a zone id");
            let known = names.get(&zone_id.to_ascii_lowercase()).unwrap_or_else(|| {
                panic!("step {} ({}) names unknown zone {zone_id}", index, flat.step.id)
            });
            assert!(
                known.iter().any(|name| name.eq_ignore_ascii_case(&flat.step.zone)),
                "step {} ({}) says zone {:?}, but {zone_id} is only {known:?}",
                index,
                flat.step.id,
                flat.step.zone
            );

            let Some(next) = flat.step.next_zone_id.as_deref() else {
                continue;
            };
            let next = canonical_zone_id(next);
            assert!(
                r.knows_zone(next),
                "step {} ({}) leads to unknown zone {next}",
                index,
                flat.step.id
            );
            // A step that returns to its own zone (a portal or waypoint loop) needs no
            // later step to prove the destination exists.
            if !next.eq_ignore_ascii_case(zone_id) {
                assert!(
                    r.steps[index + 1..].iter().any(|later| later
                        .step
                        .zone_id
                        .as_deref()
                        .is_some_and(|id| id.eq_ignore_ascii_case(next))),
                    "step {} ({}) leads to {next}, which never appears later in the route",
                    index,
                    flat.step.id
                );
            }
        }
    }

    #[test]
    fn first_open_in_zone_from_never_looks_backwards() {
        let r = load();
        let done = HashSet::new();
        let first_grim = r.first_open_in_zone("g1_6", &done).expect("the route knows g1_6");
        assert_eq!(
            r.first_open_in_zone_from("g1_6", &done, first_grim),
            Some(first_grim),
            "starting on the zone's first step returns that step"
        );

        // Past the first visit, the next open step is the later visit, never the first.
        let after_first_visit = r.mission_bounds(first_grim).1;
        let later = r
            .first_open_in_zone_from("g1_6", &done, after_first_visit)
            .expect("the Grim Tangle is visited again");
        assert!(later >= after_first_visit);

        // Past the end of the route there is nothing ahead to follow.
        assert_eq!(r.first_open_in_zone_from("g1_6", &done, r.len()), None);
    }

    #[test]
    fn missions_never_cross_an_act_boundary() {
        let r = load();
        for index in 0..r.len() {
            let (start, end) = r.mission_bounds(index);
            assert!(start <= index && index < end, "step {index} must be inside its mission");
            let (act_start, act_end) = r.act_bounds(index);
            assert!(
                start >= act_start && end <= act_end,
                "mission {start}..{end} for step {index} escapes act {act_start}..{act_end}"
            );
        }
    }

    #[test]
    fn mission_bounds_of_an_empty_route_are_zero() {
        assert_eq!(Route::default().mission_bounds(0), (0, 0));
    }

    #[test]
    fn act_bounds_cover_full_acts() {
        assert_eq!(Route::default().act_bounds(0), (0, 0));
        let r = load();
        let acts = r.act_starts();
        let act2_start = acts[1].2;
        assert_eq!(r.act_bounds(0), (0, act2_start));
        assert_eq!(r.act_bounds(act2_start - 1), (0, act2_start));
        let act3_start = acts[2].2;
        assert_eq!(r.act_bounds(act2_start), (act2_start, act3_start));
        let last_act_start = acts.last().unwrap().2;
        assert_eq!(r.act_bounds(r.len() - 1), (last_act_start, r.len()));
    }
}
