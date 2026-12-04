//! Instilling: liquid emotions and the recipes they make.
//!
//! Two halves, and only one of them is data we have:
//!
//! * **Emotions** — 13 liquids, tiers 0-12. These are game facts and travel with the app.
//! * **Recipes** — which three emotions produce which instilled modifier. Nothing on
//!   disk here contains them, so the calculator reads them from a JSON file you supply.
//!
//! That split is deliberate: the arithmetic is real and tested, and the one input that
//! cannot be bundled is asked for explicitly rather than approximated.

use std::collections::{BTreeMap, HashSet};
use std::sync::OnceLock;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::paths;

/// One liquid emotion, in tier order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Emotion {
    pub tier: u8,
    pub key: &'static str,
    /// What the game calls the item on the ground.
    pub item: &'static str,
}

/// The 13 liquids, lowest tier first. `(tier, key, item name)`.
pub const EMOTIONS: [Emotion; 13] = [
    Emotion { tier: 0, key: "Ire", item: "Diluted Liquid Ire" },
    Emotion { tier: 1, key: "Guilt", item: "Diluted Liquid Guilt" },
    Emotion { tier: 2, key: "Greed", item: "Diluted Liquid Greed" },
    Emotion { tier: 3, key: "Paranoia", item: "Liquid Paranoia" },
    Emotion { tier: 4, key: "Envy", item: "Liquid Envy" },
    Emotion { tier: 5, key: "Disgust", item: "Liquid Disgust" },
    Emotion { tier: 6, key: "Despair", item: "Liquid Despair" },
    Emotion { tier: 7, key: "Fear", item: "Concentrated Liquid Fear" },
    Emotion { tier: 8, key: "Suffering", item: "Concentrated Liquid Suffering" },
    Emotion { tier: 9, key: "Isolation", item: "Concentrated Liquid Isolation" },
    Emotion { tier: 10, key: "Melancholy", item: "Potent Liquid Melancholy" },
    Emotion { tier: 11, key: "Ferocity", item: "Potent Liquid Ferocity" },
    Emotion { tier: 12, key: "Contempt", item: "Potent Liquid Contempt" },
];

pub fn emotion(key: &str) -> Option<&'static Emotion> {
    EMOTIONS
        .iter()
        .find(|emotion| emotion.key.eq_ignore_ascii_case(key.trim()))
}

/// The short emotion name for a passive-tree recipe key.
///
/// The tree writes each ingredient as the item name without spaces (`LiquidParanoia`,
/// `DilutedLiquidGreed`, `PotentLiquidMelancholy`). Stripping prefixes in order gets this
/// wrong — `Diluted` comes before `Liquid` in the compact name — so the lookup goes
/// through the one table that knows all thirteen liquids, and there is no second copy to
/// drift.
pub fn liquid_key(recipe_key: &str) -> Option<&'static str> {
    let wanted = recipe_key.trim();
    EMOTIONS
        .iter()
        .find(|emotion| {
            let compact: String = emotion
                .item
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect();
            compact.eq_ignore_ascii_case(wanted)
        })
        .map(|emotion| emotion.key)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recipe {
    #[serde(rename = "Name", default)]
    pub name: String,
    #[serde(rename = "DescriptionLines", default)]
    pub lines: Vec<String>,
    #[serde(rename = "EmotionKeys", default)]
    pub emotions: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct RawRecipes {
    #[serde(rename = "Recipes", default)]
    recipes: Vec<Recipe>,
}

/// Where a recipe file is looked for.
pub fn recipes_path() -> std::path::PathBuf {
    paths::app_dir().join("instilling-recipes.json")
}

/// A recipe is only usable when it has a name and three distinct known emotions.
#[allow(dead_code)] // kept for the liquids page
pub fn validate(recipe: &Recipe) -> Result<(), String> {
    let name = recipe.name.trim();
    if name.is_empty() {
        return Err("The recipe needs a name".to_string());
    }
    if name.chars().count() > 80 {
        return Err("The name is longer than 80 characters".to_string());
    }
    if recipe.emotions.len() != 3 {
        return Err("A recipe needs exactly three emotions".to_string());
    }
    let mut seen: Vec<&str> = Vec::new();
    for key in &recipe.emotions {
        let Some(found) = emotion(key) else {
            return Err(format!("`{key}` is not one of the 13 liquids"));
        };
        if seen.contains(&found.key) {
            return Err(format!("{} is used twice", found.key));
        }
        seen.push(found.key);
    }
    Ok(())
}

/// Write the whole recipe table back in the documented format.
pub fn save_recipes(recipes: &[Recipe]) -> Result<()> {
    save_recipes_to(&recipes_path(), recipes)
}

/// Save to an explicit path, so the round trip is testable without the app directory.
pub fn save_recipes_to(path: &std::path::Path, recipes: &[Recipe]) -> Result<()> {
    let file = RawRecipes { recipes: recipes.to_vec() };
    let text = serde_json::to_string_pretty(&file).context("serialise the recipe table")?;
    crate::config::write_atomic(path, &text)
}

/// Load the recipe table, or explain precisely why it is unavailable.
pub fn recipes() -> Result<Vec<Recipe>> {
    recipes_from(&recipes_path())
}

/// Load a recipe table from an explicit path. Separate from [`recipes`] so the documented
/// format can be tested without writing into the application's own directory.
pub fn recipes_from(path: &std::path::Path) -> Result<Vec<Recipe>> {
    if !path.is_file() {
        bail!(
            "no recipe table at {} — export the Liquid Emotions page once as a JSON object \
             with a Recipes array of Name and EmotionKeys",
            path.display()
        );
    }
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("read {}", path.display()))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let raw: RawRecipes =
        serde_json::from_str(text).with_context(|| format!("parse {}", path.display()))?;
    if raw.recipes.is_empty() {
        bail!("{} contains no recipes", path.display());
    }
    Ok(raw.recipes)
}

/// A recipe is only usable when it has a name and three known emotions (repeats allowed
/// for real PoE2 anointments).
pub fn validate_anoint(recipe: &Recipe) -> Result<(), String> {
    let name = recipe.name.trim();
    if name.is_empty() {
        return Err("The recipe needs a name".to_string());
    }
    if name.chars().count() > 80 {
        return Err("The name is longer than 80 characters".to_string());
    }
    if recipe.emotions.len() != 3 {
        return Err("A recipe needs exactly three emotions".to_string());
    }
    for key in &recipe.emotions {
        if emotion(key).is_none() {
            return Err(format!("`{key}` is not one of the 13 liquids"));
        }
    }
    Ok(())
}

/// All notable anoint recipes extracted from the bundled passive tree snapshot.
///
/// Built once from [`crate::tree::tree`] using [`liquid_key`], so the Liquids page is
/// useful out of the box without scraping poe2db.
pub fn builtin_recipes() -> &'static [Recipe] {
    if !crate::features::LIQUIDS {
        return &[];
    }
    static BUILTIN: OnceLock<Vec<Recipe>> = OnceLock::new();
    BUILTIN.get_or_init(|| {
        let mut out = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        for node in &crate::tree::tree().nodes {
            let Some(raw_keys) = node.recipe.as_ref() else {
                continue;
            };
            if raw_keys.is_empty() || node.name.trim().is_empty() {
                continue;
            }
            let emotions: Vec<String> = raw_keys
                .iter()
                .filter_map(|k| liquid_key(k).map(str::to_string))
                .collect();
            if emotions.len() != raw_keys.len() {
                continue;
            }
            let dedup = format!("{}|{}", node.name.to_ascii_lowercase(), emotions.join(","));
            if !seen.insert(dedup) {
                continue;
            }
            out.push(Recipe {
                name: node.name.clone(),
                lines: node.stats.clone(),
                emotions,
            });
        }
        out
    })
}

/// Custom user recipes combined with the built-in passive tree anoint table.
///
/// Custom recipes come first so user additions stay easy to find and edit.
pub fn merged_recipes(custom: &[Recipe]) -> Vec<Recipe> {
    let mut out = Vec::with_capacity(custom.len() + builtin_recipes().len());
    out.extend(custom.iter().cloned());
    out.extend(builtin_recipes().iter().cloned());
    out
}

/// True when `query` appears in the recipe's name, effect lines, or emotions.
pub fn matches_query(recipe: &Recipe, query: &str) -> bool {
    let needle = query.trim().to_ascii_lowercase();
    if needle.is_empty() {
        return true;
    }
    recipe.name.to_ascii_lowercase().contains(&needle)
        || recipe
            .lines
            .iter()
            .any(|line| line.to_ascii_lowercase().contains(&needle))
        || recipe
            .emotions
            .iter()
            .any(|key| key.to_ascii_lowercase().contains(&needle))
}

/// A recipe judged against the emotions on hand.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Craftable {
    pub name: String,
    pub lines: Vec<String>,
    /// Required emotions in recipe order (canonicalised where known).
    pub emotions: Vec<String>,
    /// Emotions still needed, in tier order (preserving multiplicity).
    pub missing: Vec<&'static str>,
    /// Ingredient names the liquid table does not know (a typo, or an item name instead
    /// of a key). They cannot be satisfied, so the recipe is not ready.
    pub unknown: Vec<String>,
}

impl Craftable {
    pub fn ready(&self) -> bool {
        self.missing.is_empty() && self.unknown.is_empty()
    }
}

/// Which recipes can be made from `have`, and what each one still needs.
///
/// `have` holds emotion keys the player owns; the count is ignored because the caller
/// only reports presence.
#[allow(dead_code)] // kept for the liquids page
pub fn plan(recipes: &[Recipe], have: &HashSet<String>) -> Vec<Craftable> {
    let mut out: Vec<Craftable> = recipes
        .iter()
        .map(|recipe| {
            let mut missing: Vec<&'static str> = Vec::new();
            let mut unknown: Vec<String> = Vec::new();
            let mut emotions: Vec<String> = Vec::with_capacity(recipe.emotions.len());
            for key in &recipe.emotions {
                match emotion(key) {
                    Some(found) => {
                        emotions.push(found.key.to_string());
                        if !have.iter().any(|held| held.eq_ignore_ascii_case(found.key))
                            && !missing.contains(&found.key)
                        {
                            missing.push(found.key);
                        }
                    }
                    // Dropping an unrecognised ingredient made a recipe look craftable
                    // with nothing owned. Keep it, named, and let it block readiness.
                    None => {
                        let name = key.trim().to_string();
                        emotions.push(name.clone());
                        if !name.is_empty() && !unknown.iter().any(|u| u.eq_ignore_ascii_case(&name)) {
                            unknown.push(name);
                        }
                    }
                }
            }
            missing.sort_by_key(|key| emotion(key).map(|e| e.tier).unwrap_or(u8::MAX));
            Craftable {
                name: recipe.name.clone(),
                lines: recipe.lines.clone(),
                emotions,
                missing,
                unknown,
            }
        })
        .collect();
    // Ready first, then closest to ready, then alphabetical: the useful ones surface.
    out.sort_by(|a, b| {
        a.missing
            .len()
            .cmp(&b.missing.len())
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    out
}

/// Quantity-aware recipe planner: accounts for repeated emotions in a single recipe.
pub fn plan_with_counts(recipes: &[Recipe], owned: &BTreeMap<String, u32>) -> Vec<Craftable> {
    let mut out: Vec<Craftable> = recipes
        .iter()
        .map(|recipe| {
            let mut pool: BTreeMap<&'static str, u32> = BTreeMap::new();
            for (k, &count) in owned {
                if count > 0 {
                    if let Some(found) = emotion(k) {
                        *pool.entry(found.key).or_insert(0) += count;
                    }
                }
            }
            let mut missing: Vec<&'static str> = Vec::new();
            let mut unknown: Vec<String> = Vec::new();
            let mut emotions: Vec<String> = Vec::with_capacity(recipe.emotions.len());
            for key in &recipe.emotions {
                match emotion(key) {
                    Some(found) => {
                        emotions.push(found.key.to_string());
                        let avail = pool.entry(found.key).or_insert(0);
                        if *avail > 0 {
                            *avail -= 1;
                        } else {
                            missing.push(found.key);
                        }
                    }
                    None => {
                        let name = key.trim().to_string();
                        emotions.push(name.clone());
                        if !name.is_empty() && !unknown.iter().any(|u| u.eq_ignore_ascii_case(&name)) {
                            unknown.push(name);
                        }
                    }
                }
            }
            missing.sort_by_key(|key| emotion(key).map(|e| e.tier).unwrap_or(u8::MAX));
            Craftable {
                name: recipe.name.clone(),
                lines: recipe.lines.clone(),
                emotions,
                missing,
                unknown,
            }
        })
        .collect();
    out.sort_by(|a, b| {
        a.ready()
            .cmp(&b.ready())
            .reverse()
            .then_with(|| a.missing.len().cmp(&b.missing.len()))
            .then_with(|| a.unknown.len().cmp(&b.unknown.len()))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn owned(keys: &[&str]) -> HashSet<String> {
        keys.iter().map(|k| k.to_string()).collect()
    }

    fn sample() -> Vec<Recipe> {
        vec![
            Recipe {
                name: "Adds Fire Damage".into(),
                lines: vec!["Adds 10 to 20 Fire Damage".into()],
                emotions: vec!["Ire".into(), "Guilt".into()],
            },
            Recipe {
                name: "Increased Life".into(),
                lines: vec!["+40 to maximum Life".into()],
                emotions: vec!["Contempt".into(), "Paranoia".into()],
            },
        ]
    }

    #[test]
    fn tree_recipe_keys_resolve_to_the_short_emotion_names() {
        // The tree spells ingredients as compact item names; stripping "Liquid" first
        // left "LiquidGreed" for the diluted tiers, which is not a liquid at all.
        assert_eq!(liquid_key("LiquidParanoia"), Some("Paranoia"));
        assert_eq!(liquid_key("DilutedLiquidIre"), Some("Ire"));
        assert_eq!(liquid_key("DilutedLiquidGreed"), Some("Greed"));
        assert_eq!(liquid_key("ConcentratedLiquidIsolation"), Some("Isolation"));
        assert_eq!(liquid_key("PotentLiquidMelancholy"), Some("Melancholy"));
        assert_eq!(liquid_key("LiquidNonsense"), None);
    }

    #[test]
    fn a_saved_recipe_table_round_trips() {
        let path = std::env::temp_dir().join(format!("poe2-recipes-{}.json", std::process::id()));
        let recipes = vec![Recipe {
            name: "Adds Fire Damage".into(),
            lines: vec!["Adds 10 to 20 Fire Damage".into()],
            emotions: vec!["Ire".into(), "Guilt".into(), "Greed".into()],
        }];
        save_recipes_to(&path, &recipes).expect("save");
        let loaded = recipes_from(&path).expect("load");
        assert_eq!(loaded, recipes);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn a_recipe_is_validated_before_it_is_saved() {
        let base = Recipe {
            name: "Adds Fire Damage".into(),
            lines: Vec::new(),
            emotions: vec!["Ire".into(), "Guilt".into(), "Greed".into()],
        };
        assert!(validate(&base).is_ok());
        let no_name = Recipe { name: "  ".into(), ..base.clone() };
        assert!(validate(&no_name).is_err());
        let two = Recipe { emotions: vec!["Ire".into(), "Guilt".into()], ..base.clone() };
        assert!(validate(&two).is_err(), "exactly three emotions");
        let unknown = Recipe { emotions: vec!["Ire".into(), "Nope".into(), "Greed".into()], ..base.clone() };
        assert!(validate(&unknown).is_err());
        let twice = Recipe { emotions: vec!["Ire".into(), "Ire".into(), "Greed".into()], ..base };
        assert!(validate(&twice).is_err(), "the same liquid twice is refused");
    }

    #[test]
    fn every_emotion_has_a_distinct_tier_and_key() {
        assert_eq!(EMOTIONS.len(), 13);
        for (index, emotion) in EMOTIONS.iter().enumerate() {
            assert_eq!(emotion.tier as usize, index, "tiers must be in order");
            assert!(!emotion.item.is_empty());
            assert!(EMOTIONS.iter().skip(index + 1).all(|other| other.key != emotion.key));
        }
    }

    #[test]
    fn emotion_lookup_ignores_case_and_space() {
        assert_eq!(emotion(" ire ").map(|e| e.tier), Some(0));
        assert_eq!(emotion("CONTEMPT").map(|e| e.tier), Some(12));
        assert!(emotion("Anger").is_none());
    }

    #[test]
    fn a_ready_recipe_reports_nothing_missing() {
        let plan = plan(&sample(), &owned(&["Ire", "Guilt"]));
        let ready = plan.iter().find(|c| c.name == "Adds Fire Damage").unwrap();
        assert!(ready.ready(), "expected ready: {:?}", ready.missing);
        assert_eq!(plan[0].name, "Adds Fire Damage", "ready recipes come first");
    }

    #[test]
    fn missing_emotions_are_listed_in_tier_order() {
        let plan = plan(&sample(), &owned(&[]));
        let life = plan.iter().find(|c| c.name == "Increased Life").unwrap();
        assert_eq!(life.missing, vec!["Paranoia", "Contempt"]);
        assert!(!life.ready());
    }

    #[test]
    fn partial_ownership_narrows_the_gap() {
        let plan = plan(&sample(), &owned(&["Paranoia"]));
        let life = plan.iter().find(|c| c.name == "Increased Life").unwrap();
        assert_eq!(life.missing, vec!["Contempt"]);
    }

    #[test]
    fn a_missing_recipe_file_says_what_to_provide() {
        // The message is the feature: it must name the path and the shape.
        let error = recipes().unwrap_err().to_string();
        assert!(error.contains("instilling-recipes.json") || error.contains("no recipe table"));
    }

    #[test]
    fn the_documented_file_format_loads_and_drives_the_calculator() {
        // The format advertised in the UI must actually work: Name + EmotionKeys in a
        // Recipes array is what a user will paste in.
        let path = std::env::temp_dir().join(format!("edgar-recipes-{}.json", std::process::id()));
        std::fs::write(
            &path,
            r#"{"Recipes":[
                {"Name":"Adds Fire Damage","DescriptionLines":["Adds 10 to 20 Fire Damage"],
                 "EmotionKeys":["Ire","Guilt"]},
                {"Name":"Increased Life","DescriptionLines":["+40 to maximum Life"],
                 "EmotionKeys":["Paranoia","Contempt"]}
            ]}"#,
        )
        .unwrap();

        let loaded = recipes_from(&path).expect("the documented format parses");
        assert_eq!(loaded.len(), 2);
        let plan = plan(&loaded, &owned(&["Ire", "Guilt"]));
        assert!(plan[0].ready());
        assert_eq!(plan[0].name, "Adds Fire Damage");
        assert_eq!(plan[1].missing, vec!["Paranoia", "Contempt"]);

        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn an_unknown_emotion_key_blocks_the_recipe_instead_of_vanishing() {
        // Dropping "NotAnEmotion" left an empty requirement list, so the recipe showed as
        // craftable with nothing owned.
        let recipes = vec![Recipe {
            name: "Odd".into(),
            lines: vec![],
            emotions: vec!["Ire".into(), "NotAnEmotion".into()],
        }];
        let plan = plan(&recipes, &owned(&["Ire"]));
        assert!(!plan[0].ready(), "an unrecognised key cannot be satisfied");
        assert_eq!(plan[0].unknown, vec!["NotAnEmotion".to_string()]);
    }

    #[test]
    fn builtin_recipes_load_from_passive_tree() {
        if !crate::features::LIQUIDS {
            return;
        }
        let builtins = builtin_recipes();
        assert!(builtins.len() > 800, "expected 800+ anoint recipes, got {}", builtins.len());
        assert!(builtins.iter().all(|r| !r.name.is_empty() && r.emotions.len() == 3));
    }

    #[test]
    fn quantity_planner_handles_repeated_emotions() {
        let recipes = vec![Recipe {
            name: "Double Ire".into(),
            lines: vec!["+10% Attack Speed".into()],
            emotions: vec!["Ire".into(), "Ire".into(), "Guilt".into()],
        }];
        let mut counts = BTreeMap::new();
        counts.insert("Ire".into(), 1);
        counts.insert("Guilt".into(), 1);
        let p1 = plan_with_counts(&recipes, &counts);
        assert!(!p1[0].ready());
        assert_eq!(p1[0].missing, vec!["Ire"]);

        counts.insert("Ire".into(), 2);
        let p2 = plan_with_counts(&recipes, &counts);
        assert!(p2[0].ready());
        assert!(p2[0].missing.is_empty());
    }

    #[test]
    fn query_matches_name_effects_and_emotions() {
        let r = Recipe {
            name: "Deadly Swarm".into(),
            lines: vec!["Minions deal 25% increased Damage".into()],
            emotions: vec!["Paranoia".into(), "Envy".into(), "Fear".into()],
        };
        assert!(matches_query(&r, "swarm"));
        assert!(matches_query(&r, "minion"));
        assert!(matches_query(&r, "envy"));
        assert!(!matches_query(&r, "armour"));
    }
}
