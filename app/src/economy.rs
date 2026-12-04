//! Live market economy cache, Price Checker, Heatmap/Flipping, and PoE2 Trade queries.
//!
//! Fetches public economy snapshots from `poe.ninja` and `api.poe2scout.com`, caches them to
//! `economy-cache.json` for instant offline reuse across sessions, and builds/runs PoE2 Trade2
//! queries on explicit user demand.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::http;
use crate::itemtext::{Item, Rarity};
use crate::paths;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum Category {
    #[default]
    Currency,
    Delirium,
    Runes,
    SoulCores,
    Essences,
    Fragment,
    Ritual,
    Expedition,
    Breach,
    UncutGems,
    Uniques,
}

impl Category {
    pub const ALL: &'static [Category] = &[
        Category::Currency,
        Category::Delirium,
        Category::Runes,
        Category::SoulCores,
        Category::Essences,
        Category::Fragment,
        Category::Ritual,
        Category::Expedition,
        Category::Breach,
        Category::UncutGems,
        Category::Uniques,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Category::Currency => "Currency",
            Category::Delirium => "Liquids",
            Category::Runes => "Runes",
            Category::SoulCores => "Soul Cores",
            Category::Essences => "Essences",
            Category::Fragment => "Fragments",
            Category::Ritual => "Ritual",
            Category::Expedition => "Expedition",
            Category::Breach => "Breach",
            Category::UncutGems => "Uncut Gems",
            Category::Uniques => "Uniques",
        }
    }

    pub fn poe_ninja_type(self) -> Option<&'static str> {
        match self {
            Category::Currency => Some("Currency"),
            Category::Delirium => Some("Delirium"),
            Category::Runes => Some("Runes"),
            Category::SoulCores => Some("SoulCores"),
            Category::Essences => Some("Essences"),
            Category::Fragment => Some("Fragment"),
            Category::Ritual => Some("Ritual"),
            Category::Expedition => Some("Expedition"),
            Category::Breach => Some("Breach"),
            Category::UncutGems => Some("UncutGems"),
            Category::Uniques => None,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MarketItem {
    pub name: String,
    pub id: String,
    pub category: Category,
    pub exalted_value: f64,
    pub divine_value: f64,
    pub chaos_value: f64,
    pub volume_primary: f64,
    pub change_pct: f64,
    pub max_volume_currency: String,
    pub max_volume_rate: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct EconomySnapshot {
    pub league: String,
    pub leagues: Vec<String>,
    pub updated_unix: u64,
    pub source: String,
    pub divine_in_exalted: f64,
    pub chaos_in_exalted: f64,
    pub items: Vec<MarketItem>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct PriceMatch {
    pub item: MarketItem,
    pub stack: u32,
    pub total_exalted: f64,
    pub total_divine: f64,
}

#[derive(Debug, Clone)]
pub struct FlipOpportunity {
    pub name: String,
    #[allow(dead_code)] // part of the market snapshot; not every field is shown yet
    pub category: Category,
    pub exalted_value: f64,
    #[allow(dead_code)] // part of the market snapshot; not every field is shown yet
    pub divine_value: f64,
    #[allow(dead_code)] // part of the market snapshot; not every field is shown yet
    pub volume_primary: f64,
    pub change_pct: f64,
    pub pair_note: String,
    pub score: f64,
}

#[derive(Debug, Clone, Default)]
pub struct TradeListing {
    pub price_amount: f64,
    pub price_currency: String,
    pub account: String,
    pub indexed: String,
    pub ilvl: Option<u32>,
    #[allow(dead_code)] // part of the market snapshot; not every field is shown yet
    pub corrupted: bool,
}

#[derive(Debug, Clone, Default)]
pub struct TradeListingSummary {
    pub league: String,
    pub total: usize,
    pub search_url: String,
    pub listings: Vec<TradeListing>,
    pub min_label: String,
    pub median_label: String,
    /// [`item_key`] of the item this summary was queried for, so a view showing a different
    /// item can tell the result no longer belongs to it. Filled in by the caller that owns
    /// the item, because the Trade response carries no item identity.
    pub item_key: String,
}

impl TradeListingSummary {
    /// True when this summary was produced by querying `item`.
    pub fn is_for(&self, item: Option<&Item>) -> bool {
        item.is_some_and(|item| self.item_key == item_key(item))
    }
}

/// A stable identity for an inspected item.
///
/// The Price Check result outlives the item it was queried for: the engine replaces
/// `hud.last_item` from its own thread and cannot clear UI state, so the summary carries
/// this key and the page drops it once the key stops matching.
pub fn item_key(item: &Item) -> String {
    format!(
        "{}|{}|{:?}|{:?}|{}",
        item.name,
        item.base_type,
        item.item_level,
        item.rarity,
        item.modifiers.join("\u{1e}")
    )
}

#[derive(Debug, Clone)]
pub struct TradeQueryOptions {
    pub include_ilvl: bool,
    pub min_ilvl: Option<u32>,
    pub online_only: bool,
    pub max_price_ex: Option<u32>,
}

impl Default for TradeQueryOptions {
    fn default() -> Self {
        Self {
            include_ilvl: true,
            min_ilvl: None,
            online_only: true,
            max_price_ex: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ValuedEntry {
    pub name: String,
    pub stack: u32,
    #[allow(dead_code)] // part of the market snapshot; not every field is shown yet
    pub unit_ex: f64,
    pub total_ex: f64,
    pub total_div: f64,
}

static LIVE: OnceLock<Mutex<EconomySnapshot>> = OnceLock::new();
static VERSION: AtomicU64 = AtomicU64::new(0);

fn live_store() -> &'static Mutex<EconomySnapshot> {
    LIVE.get_or_init(|| Mutex::new(EconomySnapshot::default()))
}

pub fn cache_path() -> PathBuf {
    paths::app_dir().join("economy-cache.json")
}

pub fn version() -> u64 {
    VERSION.load(Ordering::Relaxed)
}

pub fn snapshot() -> EconomySnapshot {
    live_store()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

pub fn set_snapshot(snap: EconomySnapshot) {
    if let Ok(json) = serde_json::to_string_pretty(&snap) {
        let _ = crate::config::write_atomic(&cache_path(), &json);
    }
    *live_store().lock().unwrap_or_else(|e| e.into_inner()) = snap;
    VERSION.fetch_add(1, Ordering::Relaxed);
}

pub fn load_cached() -> EconomySnapshot {
    let path = cache_path();
    let loaded = std::fs::read_to_string(&path)
        .ok()
        .and_then(|raw| serde_json::from_str::<EconomySnapshot>(&raw).ok())
        .unwrap_or_default();
    let has_data = !loaded.items.is_empty() || loaded.updated_unix > 0;
    *live_store().lock().unwrap_or_else(|e| e.into_inner()) = loaded.clone();
    if has_data {
        VERSION.fetch_add(1, Ordering::Relaxed);
    }
    loaded
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn is_cache_stale(max_age_secs: u64) -> bool {
    let snap = snapshot();
    if snap.items.is_empty() || snap.updated_unix == 0 {
        return true;
    }
    now_unix().saturating_sub(snap.updated_unix) >= max_age_secs
}

fn extract_league_names(raw: &Value) -> Vec<String> {
    let mut out = Vec::new();
    let push_name = |out: &mut Vec<String>, s: &str| {
        let trimmed = s.trim();
        if !trimmed.is_empty() && !out.iter().any(|existing| existing.eq_ignore_ascii_case(trimmed)) {
            out.push(trimmed.to_string());
        }
    };
    let arr = raw
        .as_array()
        .or_else(|| raw.get("leagues").and_then(|v| v.as_array()))
        .or_else(|| raw.get("result").and_then(|v| v.as_array()));
    if let Some(items) = arr {
        for entry in items {
            if let Some(s) = entry.as_str() {
                push_name(&mut out, s);
            } else if let Some(obj) = entry.as_object() {
                if let Some(id) = obj.get("id").and_then(|v| v.as_str()) {
                    push_name(&mut out, id);
                } else if let Some(name) = obj.get("name").and_then(|v| v.as_str()) {
                    push_name(&mut out, name);
                } else if let Some(val) = obj.get("value").and_then(|v| v.as_str()) {
                    push_name(&mut out, val);
                }
            }
        }
    }
    out
}

pub fn fetch_leagues() -> Vec<String> {
    for url in [
        "https://poe.ninja/poe2/api/economy/leagues",
        "https://api.poe2scout.com/api/leagues",
    ] {
        if let Ok(resp) = http::get(url, &[("Accept", "application/json")]) {
            if resp.status == 200 {
                if let Ok(val) = serde_json::from_str::<Value>(&resp.body) {
                    let leagues = extract_league_names(&val);
                    if !leagues.is_empty() {
                        return leagues;
                    }
                }
            }
        }
    }
    vec!["Standard".to_string()]
}

fn pick_default_league(leagues: &[String], preferred: Option<&str>) -> String {
    if let Some(pref) = preferred.map(str::trim).filter(|s| !s.is_empty()) {
        return pref.to_string();
    }
    if let Some(softcore) = leagues.iter().find(|l| {
        let low = l.to_ascii_lowercase();
        !low.contains("ssf") && !low.contains("hardcore") && !low.contains("hc ") && low != "standard"
    }) {
        return softcore.clone();
    }
    leagues
        .iter()
        .find(|l| !l.to_ascii_lowercase().contains("ssf"))
        .or_else(|| leagues.first())
        .cloned()
        .unwrap_or_else(|| "Standard".to_string())
}

fn rate_for(rates: &HashMap<String, f64>, names: &[&str]) -> Option<f64> {
    for key in names {
        if let Some((_, val)) = rates
            .iter()
            .find(|(k, v)| **v > 0.0 && k.eq_ignore_ascii_case(key))
        {
            return Some(*val);
        }
    }
    None
}

/// Parse one `poe.ninja/poe2/api/economy/exchange/current/overview` response.
///
/// Returns `(items, detected_divine_in_exalted, detected_chaos_in_exalted)` expressed against
/// the overview's `core.primary` and `core.rates` table.
pub fn parse_poe_ninja_overview(
    category: Category,
    json_str: &str,
) -> Result<(Vec<MarketItem>, Option<f64>, Option<f64>)> {
    let root: Value = serde_json::from_str(json_str).context("parse poe.ninja overview JSON")?;
    let core = root.get("core");

    let mut id_to_name: HashMap<String, String> = HashMap::new();
    let mut rates: HashMap<String, f64> = HashMap::new();
    let primary_id = core
        .and_then(|c| c.get("primary"))
        .and_then(|v| v.as_str())
        .unwrap_or("exalted")
        .to_string();

    if let Some(c) = core {
        if let Some(rates_obj) = c.get("rates").and_then(|v| v.as_object()) {
            for (k, v) in rates_obj {
                if let Some(num) = v.as_f64() {
                    rates.insert(k.clone(), num);
                }
            }
        }
        if let Some(items_val) = c.get("items") {
            if let Some(map) = items_val.as_object() {
                for (id, meta) in map {
                    let name = meta
                        .get("name")
                        .and_then(|v| v.as_str())
                        .or_else(|| meta.get("detailsId").and_then(|v| v.as_str()))
                        .unwrap_or(id);
                    id_to_name.insert(id.clone(), name.to_string());
                }
            } else if let Some(arr) = items_val.as_array() {
                for meta in arr {
                    if let Some(id) = meta.get("id").and_then(|v| v.as_str()) {
                        let name = meta
                            .get("name")
                            .and_then(|v| v.as_str())
                            .unwrap_or(id);
                        id_to_name.insert(id.to_string(), name.to_string());
                    }
                }
            }
        }
    }

    // `rates` maps currency_id -> units of that currency per 1 `core.primary`.
    // Therefore if `core.primary` is `"divine"` and `rates["exalted"] == 60.0`, 1 primary = 60 ex.
    // Conversely if `core.primary` is `"exalted"`, 1 primary = 1 ex.
    let exalted_per_primary = if primary_id.to_ascii_lowercase().contains("exalted") {
        1.0
    } else if let Some(r) = rate_for(&rates, &["exalted", "Exalted Orb"]) {
        r
    } else {
        1.0
    };

    let mut out = Vec::new();
    let mut div_in_ex: Option<f64> = None;
    let mut chaos_in_ex: Option<f64> = None;

    if let Some(lines) = root.get("lines").and_then(|v| v.as_array()) {
        for line in lines {
            let Some(id) = line.get("id").and_then(|v| v.as_str()) else {
                continue;
            };
            let primary_val = line
                .get("primaryValue")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0);
            if primary_val <= 0.0 {
                continue;
            }
            let name = id_to_name
                .get(id)
                .cloned()
                .unwrap_or_else(|| humanize_id(id));
            let exalted_value = primary_val * exalted_per_primary;
            let volume_primary = line
                .get("volumePrimaryValue")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0);
            let change_pct = line
                .get("sparkline")
                .and_then(|s| s.get("totalChange"))
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0);
            let max_volume_currency = line
                .get("maxVolumeCurrency")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let max_volume_rate = line
                .get("maxVolumeRate")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0);

            if name.eq_ignore_ascii_case("Divine Orb") || id.eq_ignore_ascii_case("divine") {
                div_in_ex = Some(exalted_value);
            } else if name.eq_ignore_ascii_case("Chaos Orb") || id.eq_ignore_ascii_case("chaos") {
                chaos_in_ex = Some(exalted_value);
            }

            out.push(MarketItem {
                name,
                id: id.to_string(),
                category,
                exalted_value,
                divine_value: 0.0,
                chaos_value: 0.0,
                volume_primary: volume_primary * exalted_per_primary,
                change_pct,
                max_volume_currency,
                max_volume_rate,
            });
        }
    }

    // If Exalted / Divine / Chaos exist only in `core.rates`, record those too.
    if div_in_ex.is_none() {
        if let Some(div_per_primary) = rate_for(&rates, &["divine", "Divine Orb"]) {
            if div_per_primary > 0.0 {
                div_in_ex = Some(exalted_per_primary / div_per_primary);
            }
        }
    }
    if chaos_in_ex.is_none() {
        if let Some(chaos_per_primary) = rate_for(&rates, &["chaos", "Chaos Orb"]) {
            if chaos_per_primary > 0.0 {
                chaos_in_ex = Some(exalted_per_primary / chaos_per_primary);
            }
        }
    }

    Ok((out, div_in_ex, chaos_in_ex))
}

fn humanize_id(id: &str) -> String {
    id.split(['-', '_'])
        .filter(|s| !s.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Tolerant parser for `api.poe2scout.com` unique-item JSON payloads.
pub fn parse_poe2scout_uniques(json_str: &str) -> Vec<MarketItem> {
    let Ok(val) = serde_json::from_str::<Value>(json_str) else {
        return Vec::new();
    };
    let arr = val
        .as_array()
        .or_else(|| val.get("items").and_then(|v| v.as_array()))
        .or_else(|| val.get("data").and_then(|v| v.as_array()));
    let Some(rows) = arr else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in rows {
        let Some(name) = entry
            .get("name")
            .and_then(|v| v.as_str())
            .or_else(|| entry.get("text").and_then(|v| v.as_str()))
        else {
            continue;
        };
        let price = entry
            .get("currentPrice")
            .and_then(|v| v.as_f64())
            .or_else(|| entry.get("exaltedValue").and_then(|v| v.as_f64()))
            .or_else(|| entry.get("primaryValue").and_then(|v| v.as_f64()))
            .unwrap_or(0.0);
        if price <= 0.0 {
            continue;
        }
        let id = entry
            .get("itemId")
            .and_then(|v| v.as_str())
            .or_else(|| entry.get("id").and_then(|v| v.as_str()))
            .unwrap_or(name)
            .to_string();
        let volume = entry
            .get("volume")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        let change_pct = entry
            .get("change")
            .and_then(|v| v.as_f64())
            .or_else(|| entry.get("priceChange").and_then(|v| v.as_f64()))
            .unwrap_or(0.0);
        let base_type = entry
            .get("type")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        out.push(MarketItem {
            name: name.to_string(),
            id,
            category: Category::Uniques,
            exalted_value: price,
            divine_value: 0.0,
            chaos_value: 0.0,
            volume_primary: volume,
            change_pct,
            max_volume_currency: base_type,
            max_volume_rate: 0.0,
        });
    }
    out
}

fn normalize_ratios(items: &mut [MarketItem], divine_in_exalted: f64, chaos_in_exalted: f64) {
    let div_rate = if divine_in_exalted > 0.0 {
        divine_in_exalted
    } else {
        1.0
    };
    let chaos_rate = if chaos_in_exalted > 0.0 {
        chaos_in_exalted
    } else {
        1.0
    };
    for item in items {
        item.divine_value = if divine_in_exalted > 0.0 {
            item.exalted_value / div_rate
        } else {
            0.0
        };
        item.chaos_value = if chaos_in_exalted > 0.0 {
            item.exalted_value / chaos_rate
        } else {
            0.0
        };
    }
}

/// A refresh is only fit to publish when most of its requests succeeded.
fn refresh_is_degraded(requests: usize, failed: usize) -> bool {
    requests > 0 && failed.saturating_mul(2) > requests
}

pub fn refresh_league(preferred_league: Option<&str>) -> Result<EconomySnapshot> {
    let leagues = fetch_leagues();
    let league = pick_default_league(&leagues, preferred_league);
    let encoded_league = http::url_encode(&league);

    let mut all_items: Vec<MarketItem> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    let mut div_in_ex: f64 = 0.0;
    let mut chaos_in_ex: f64 = 0.0;
    let mut had_ninja = false;
    let mut had_scout = false;
    let mut requests = 0usize;
    let mut failed = 0usize;

    for &cat in Category::ALL {
        let Some(kind) = cat.poe_ninja_type() else {
            continue;
        };
        requests += 1;
        let url = format!(
            "https://poe.ninja/poe2/api/economy/exchange/current/overview?league={encoded_league}&type={kind}"
        );
        match http::get(&url, &[("Accept", "application/json")]) {
            Ok(resp) if resp.status == 200 => match parse_poe_ninja_overview(cat, &resp.body) {
                Ok((items, maybe_div, maybe_chaos)) => {
                    if let Some(d) = maybe_div.filter(|v| *v > 0.0) {
                        div_in_ex = d;
                    }
                    if let Some(c) = maybe_chaos.filter(|v| *v > 0.0) {
                        chaos_in_ex = c;
                    }
                    if !items.is_empty() {
                        had_ninja = true;
                        all_items.extend(items);
                    }
                }
                Err(e) => {
                    failed += 1;
                    warnings.push(format!("{}: {e:#}", cat.label()));
                }
            },
            Ok(resp) => {
                failed += 1;
                warnings.push(format!("{} HTTP {}", cat.label(), resp.status));
            }
            Err(e) => {
                failed += 1;
                warnings.push(format!("{}: {e}", cat.label()));
            }
        }
    }

    // Best-effort Uniques from poe2scout across main gear categories.
    for unique_cat in ["armour", "weapon", "accessory", "jewel", "flask"] {
        requests += 1;
        let url = format!(
            "https://api.poe2scout.com/api/items/unique/{unique_cat}?league={encoded_league}&page=1&perPage=100"
        );
        match http::get(&url, &[("Accept", "application/json")]) {
            Ok(resp) if resp.status == 200 => {
                let parsed = parse_poe2scout_uniques(&resp.body);
                if !parsed.is_empty() {
                    had_scout = true;
                    all_items.extend(parsed);
                }
            }
            // A failed batch counts toward the quality gate but is not worth a warning:
            // uniques are a bonus next to the exchange categories.
            _ => failed += 1,
        }
    }

    // A refresh where most requests failed is a network outage, not a market: publishing it
    // would replace live prices with holes, and `set_snapshot` re-stamps `updated_unix`, so
    // the 15-minute staleness guard would not retry either. Keep the previous market.
    if refresh_is_degraded(requests, failed) {
        let detail = warnings.iter().take(3).cloned().collect::<Vec<_>>().join("; ");
        let hint = if detail.is_empty() {
            String::new()
        } else {
            format!(" ({detail})")
        };
        return Err(anyhow!(
            "Market refresh failed: {} of {} requests failed{} — keeping the previous prices",
            failed,
            requests,
            hint
        ));
    }

    if all_items.is_empty() {
        return Err(anyhow!(
            "Could not fetch live market prices ({})",
            if warnings.is_empty() {
                "network unavailable".to_string()
            } else {
                warnings.into_iter().take(2).collect::<Vec<_>>().join("; ")
            }
        ));
    }

    // Partial failure still leaves a usable market, but it must not be silent: the missing
    // categories look exactly like items nobody trades.
    if !warnings.is_empty() {
        crate::log::line(format!(
            "economy: {failed} of {requests} requests failed — {}",
            warnings.join("; ")
        ));
    }

    // Deduplicate by (category, lowercase name), keeping the higher-volume entry.
    let mut deduped: HashMap<(Category, String), MarketItem> = HashMap::new();
    for item in all_items {
        let key = (item.category, item.name.to_ascii_lowercase());
        match deduped.get_mut(&key) {
            Some(existing) => {
                if item.volume_primary > existing.volume_primary {
                    *existing = item;
                }
            }
            None => {
                deduped.insert(key, item);
            }
        }
    }
    let mut items: Vec<MarketItem> = deduped.into_values().collect();
    normalize_ratios(&mut items, div_in_ex, chaos_in_ex);
    items.sort_by(|a, b| {
        b.exalted_value
            .partial_cmp(&a.exalted_value)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.name.cmp(&b.name))
    });

    let source = match (had_ninja, had_scout) {
        (true, true) => "poe.ninja + poe2scout",
        (true, false) => "poe.ninja",
        (false, true) => "poe2scout",
        (false, false) => "none",
    }
    .to_string();

    let snap = EconomySnapshot {
        league,
        leagues,
        updated_unix: now_unix(),
        source,
        divine_in_exalted: div_in_ex,
        chaos_in_exalted: chaos_in_ex,
        items,
        warnings,
    };
    set_snapshot(snap.clone());
    Ok(snap)
}

fn normalize_name(name: &str) -> String {
    name.trim()
        .strip_prefix("Superior ")
        .unwrap_or(name.trim())
        .to_ascii_lowercase()
}

fn liquid_alias(lower: &str) -> Option<String> {
    if let Some(rest) = lower.strip_prefix("liquid ") {
        Some(format!("distilled {rest}"))
    } else {
        lower
            .strip_prefix("distilled ")
            .map(|rest| format!("liquid {rest}"))
    }
}

/// Look up an item price in the current live economy snapshot, handling `"Liquid X"` / `"Distilled X"`.
pub fn lookup_name(name: &str) -> Option<MarketItem> {
    let key = normalize_name(name);
    if key.is_empty() {
        return None;
    }
    let alt = liquid_alias(&key);
    let guard = live_store().lock().unwrap_or_else(|e| e.into_inner());
    guard
        .items
        .iter()
        .find(|item| {
            let item_low = normalize_name(&item.name);
            item_low == key || alt.as_deref().is_some_and(|a| item_low == a)
        })
        .cloned()
}

/// Look up a clipboard-captured `Item` against the live economy snapshot.
pub fn lookup_item(item: &Item) -> Option<PriceMatch> {
    let market = if !item.name.trim().is_empty() {
        lookup_name(&item.name).or_else(|| {
            if !item.base_type.trim().is_empty() {
                lookup_name(&item.base_type)
            } else {
                None
            }
        })
    } else if !item.base_type.trim().is_empty() {
        lookup_name(&item.base_type)
    } else {
        None
    }?;
    let stack = item.stack_size.unwrap_or(1).max(1);
    let mult = f64::from(stack);
    Some(PriceMatch {
        total_exalted: market.exalted_value * mult,
        total_divine: market.divine_value * mult,
        item: market,
        stack,
    })
}

pub fn format_ex(v: f64) -> String {
    if v >= 1000.0 {
        format!("{v:.0} ex")
    } else if v >= 10.0 {
        format!("{v:.1} ex")
    } else if v >= 0.1 {
        format!("{v:.2} ex")
    } else {
        format!("{v:.3} ex")
    }
}

pub fn format_div(v: f64) -> String {
    if v >= 100.0 {
        format!("{v:.0} div")
    } else if v >= 10.0 {
        format!("{v:.1} div")
    } else {
        format!("{v:.2} div")
    }
}

pub fn format_age(updated_unix: u64) -> String {
    if updated_unix == 0 {
        return "not synced yet".to_string();
    }
    let secs = now_unix().saturating_sub(updated_unix);
    if secs < 60 {
        format!("{secs}s ago")
    } else if secs < 3600 {
        format!("{}m ago", secs / 60)
    } else {
        format!("{}h ago", secs / 3600)
    }
}

/// Highest gainers and losers (`change_pct`) among liquid market items (`>= 0.5 ex`).
pub fn top_movers(snap: &EconomySnapshot, limit: usize) -> (Vec<MarketItem>, Vec<MarketItem>) {
    let mut gainers: Vec<MarketItem> = snap
        .items
        .iter()
        .filter(|i| i.exalted_value >= 0.5 && i.change_pct > 0.1)
        .cloned()
        .collect();
    gainers.sort_by(|a, b| {
        b.change_pct
            .partial_cmp(&a.change_pct)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    gainers.truncate(limit);

    let mut losers: Vec<MarketItem> = snap
        .items
        .iter()
        .filter(|i| i.exalted_value >= 0.5 && i.change_pct < -0.1)
        .cloned()
        .collect();
    losers.sort_by(|a, b| {
        a.change_pct
            .partial_cmp(&b.change_pct)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    losers.truncate(limit);

    (gainers, losers)
}

/// High-liquidity exchange candidates with non-trivial volume and short-term spread/momentum.
pub fn flip_opportunities(snap: &EconomySnapshot, limit: usize) -> Vec<FlipOpportunity> {
    let mut out: Vec<FlipOpportunity> = snap
        .items
        .iter()
        .filter(|i| i.category != Category::Uniques && i.volume_primary >= 50.0 && i.exalted_value >= 0.25)
        .map(|i| {
            let momentum = i.change_pct.abs().min(50.0);
            let liquidity = (i.volume_primary.max(1.0)).log10();
            let score = liquidity * (1.0 + momentum / 10.0);
            let pair_note = if !i.max_volume_currency.is_empty() && i.max_volume_rate > 0.0 {
                format!("top pair: {} ({:.2})", i.max_volume_currency, i.max_volume_rate)
            } else {
                format!("vol {:.0} ex", i.volume_primary)
            };
            FlipOpportunity {
                name: i.name.clone(),
                category: i.category,
                exalted_value: i.exalted_value,
                divine_value: i.divine_value,
                volume_primary: i.volume_primary,
                change_pct: i.change_pct,
                pair_note,
                score,
            }
        })
        .collect();
    out.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    out.truncate(limit);
    out
}

pub fn build_trade_query_json(item: &Item, opts: &TradeQueryOptions) -> Value {
    let mut query = json!({
        "status": {
            "option": if opts.online_only { "online" } else { "any" }
        },
        "stats": [{ "type": "and", "filters": [] }]
    });

    if item.rarity == Rarity::Unique && !item.name.trim().is_empty() {
        query["name"] = json!(item.name.trim());
    }
    if !item.base_type.trim().is_empty() {
        query["type"] = json!(item.base_type.trim());
    } else if !item.name.trim().is_empty() && item.rarity != Rarity::Unique {
        query["type"] = json!(item.name.trim());
    }

    let mut filters = serde_json::Map::new();
    let min_ilvl = opts.min_ilvl.or(if opts.include_ilvl { item.item_level } else { None });
    if let Some(ilvl) = min_ilvl {
        filters.insert(
            "misc_filters".into(),
            json!({ "filters": { "ilvl": { "min": ilvl } } }),
        );
    }
    if let Some(max_ex) = opts.max_price_ex {
        filters.insert(
            "trade_filters".into(),
            json!({
                "filters": {
                    "price": { "option": "exalted", "max": max_ex }
                }
            }),
        );
    }
    if !filters.is_empty() {
        query["filters"] = Value::Object(filters);
    }

    json!({
        "query": query,
        "sort": { "price": "asc" }
    })
}

/// Build an upgrade search targeting higher-ilvl bases or matching uniques of the inspected item.
pub fn build_quick_upgrade_query(item: &Item, equipped: Option<&Item>) -> Value {
    let floor_ilvl = item
        .item_level
        .into_iter()
        .chain(equipped.and_then(|e| e.item_level))
        .max();
    let opts = TradeQueryOptions {
        include_ilvl: true,
        min_ilvl: floor_ilvl,
        online_only: true,
        max_price_ex: None,
    };
    build_trade_query_json(item, &opts)
}

pub fn trade_search_url(league: &str, query: &Value) -> String {
    let clean_league = if league.trim().is_empty() {
        "Standard"
    } else {
        league.trim()
    };
    format!(
        "https://www.pathofexile.com/trade2/search/poe2/{}?q={}",
        http::url_encode(clean_league),
        http::url_encode(&query.to_string())
    )
}

pub fn trade_name_url(league: &str, name: &str, is_unique: bool) -> String {
    let query = if is_unique {
        json!({
            "query": { "status": { "option": "online" }, "name": name.trim() },
            "sort": { "price": "asc" }
        })
    } else {
        json!({
            "query": { "status": { "option": "online" }, "type": name.trim() },
            "sort": { "price": "asc" }
        })
    };
    trade_search_url(league, &query)
}

pub fn live_trade_price_check(
    league: &str,
    query: &Value,
    poesessid: Option<&str>,
) -> Result<TradeListingSummary> {
    let clean_league = if league.trim().is_empty() {
        "Standard"
    } else {
        league.trim()
    };
    let encoded_league = http::url_encode(clean_league);
    let search_api = format!("https://www.pathofexile.com/api/trade2/search/poe2/{encoded_league}");

    let mut headers = Vec::new();
    let cookie_val;
    if let Some(sess) = poesessid.map(str::trim).filter(|s| !s.is_empty()) {
        cookie_val = format!("POESESSID={sess}");
        headers.push(("Cookie", cookie_val.as_str()));
    }

    let search_resp = http::post_json(&search_api, &query.to_string(), &headers)
        .context("PoE2 Trade search request failed")?;
    if search_resp.status == 403 {
        return Err(anyhow!(
            "PoE2 Trade returned HTTP 403 (Cloudflare/session protection). Set POESESSID in Settings → System or use Open on PoE2 Trade."
        ));
    }
    if search_resp.status == 429 {
        return Err(anyhow!(
            "PoE2 Trade rate-limited (HTTP 429). Wait a moment or use Open on PoE2 Trade."
        ));
    }
    if search_resp.status != 200 {
        return Err(anyhow!(
            "PoE2 Trade search HTTP {} — try Open on PoE2 Trade",
            search_resp.status
        ));
    }

    let parsed: Value = serde_json::from_str(&search_resp.body).context("invalid Trade2 JSON")?;
    let query_id = parsed
        .get("id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let total = parsed
        .get("total")
        .and_then(|v| v.as_u64())
        .unwrap_or(0) as usize;
    let ids: Vec<String> = parsed
        .get("result")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .take(10)
                .collect()
        })
        .unwrap_or_default();

    let search_url = if query_id.is_empty() {
        trade_search_url(clean_league, query)
    } else {
        format!("https://www.pathofexile.com/trade2/search/poe2/{encoded_league}/{query_id}")
    };

    if ids.is_empty() {
        return Ok(TradeListingSummary {
            league: clean_league.to_string(),
            total,
            search_url,
            listings: Vec::new(),
            min_label: "no listings".to_string(),
            median_label: "—".to_string(),
            item_key: String::new(),
        });
    }

    let fetch_url = format!(
        "https://www.pathofexile.com/api/trade2/fetch/{}?query={}",
        ids.join(","),
        http::url_encode(&query_id)
    );
    let fetch_resp = http::get(&fetch_url, &headers).context("PoE2 Trade fetch failed")?;
    if fetch_resp.status != 200 {
        return Err(anyhow!(
            "PoE2 Trade fetch HTTP {} (opened search url available)",
            fetch_resp.status
        ));
    }
    let fetch_json: Value = serde_json::from_str(&fetch_resp.body).context("invalid fetch JSON")?;
    let mut listings = Vec::new();
    if let Some(results) = fetch_json.get("result").and_then(|v| v.as_array()) {
        for entry in results {
            let listing = entry.get("listing");
            let price = listing.and_then(|l| l.get("price"));
            let price_amount = price
                .and_then(|p| p.get("amount"))
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0);
            let price_currency = price
                .and_then(|p| p.get("currency"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let account = listing
                .and_then(|l| l.get("account"))
                .and_then(|a| a.get("name"))
                .and_then(|v| v.as_str())
                .unwrap_or("unknown")
                .to_string();
            let indexed = listing
                .and_then(|l| l.get("indexed"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let ilvl = entry
                .get("item")
                .and_then(|i| i.get("ilvl"))
                .and_then(|v| v.as_u64())
                .map(|v| v as u32);
            let corrupted = entry
                .get("item")
                .and_then(|i| i.get("corrupted"))
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            if price_amount > 0.0 {
                listings.push(TradeListing {
                    price_amount,
                    price_currency,
                    account,
                    indexed,
                    ilvl,
                    corrupted,
                });
            }
        }
    }

    let min_label = listings
        .first()
        .map(|l| format!("{} {}", trim_num(l.price_amount), l.price_currency))
        .unwrap_or_else(|| "no priced results".to_string());
    let median_label = if listings.is_empty() {
        "—".to_string()
    } else {
        let mid = &listings[listings.len() / 2];
        format!("{} {}", trim_num(mid.price_amount), mid.price_currency)
    };

    Ok(TradeListingSummary {
        league: clean_league.to_string(),
        total,
        search_url,
        listings,
        min_label,
        median_label,
        item_key: String::new(),
    })
}

fn trim_num(v: f64) -> String {
    if (v - v.round()).abs() < 0.01 {
        format!("{v:.0}")
    } else {
        format!("{v:.1}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_majority_failed_refresh_is_not_published() {
        // 10 poe.ninja categories + 5 poe2scout batches.
        assert!(!refresh_is_degraded(15, 0));
        assert!(!refresh_is_degraded(15, 7), "seven of fifteen is not most of them");
        assert!(refresh_is_degraded(15, 8), "eight of fifteen is");
        assert!(refresh_is_degraded(15, 15));
        assert!(!refresh_is_degraded(0, 0), "no request is not a failure");
    }

    #[test]
    fn a_price_check_result_knows_the_item_it_describes() {
        let ring = Item {
            rarity: Rarity::Rare,
            name: "Doom Circle".into(),
            base_type: "Sapphire Ring".into(),
            item_level: Some(80),
            modifiers: vec!["+40 to maximum Life".into()],
            ..Default::default()
        };
        let other = Item { base_type: "Ruby Ring".into(), ..ring.clone() };
        let summary = TradeListingSummary {
            league: "Standard".into(),
            total: 12,
            item_key: item_key(&ring),
            ..Default::default()
        };
        assert!(summary.is_for(Some(&ring)), "the queried item keeps its result");
        assert!(!summary.is_for(Some(&other)), "a different item must not keep the prices");
        assert!(!summary.is_for(None), "no inspected item means no result on screen");
    }

    #[test]
    fn parses_poe_ninja_map_and_array_core_items() {
        let map_json = r#"{
            "core": {
                "primary": "divine",
                "rates": { "exalted": 120.0, "chaos": 15.0 },
                "items": {
                    "divine": { "name": "Divine Orb" },
                    "distilled-greed": { "name": "Distilled Greed" }
                }
            },
            "lines": [
                {
                    "id": "divine",
                    "primaryValue": 1.0,
                    "volumePrimaryValue": 500.0,
                    "maxVolumeCurrency": "exalted",
                    "maxVolumeRate": 120.0,
                    "sparkline": { "totalChange": 4.2 }
                },
                {
                    "id": "distilled-greed",
                    "primaryValue": 0.1,
                    "volumePrimaryValue": 12.0,
                    "maxVolumeCurrency": "exalted",
                    "maxVolumeRate": 12.0,
                    "sparkline": { "totalChange": -3.1 }
                }
            ]
        }"#;

        let (items, div_ex, chaos_ex) =
            parse_poe_ninja_overview(Category::Delirium, map_json).unwrap();
        assert_eq!(items.len(), 2);
        assert!((div_ex.unwrap() - 120.0).abs() < 0.01);
        assert!((chaos_ex.unwrap() - 8.0).abs() < 0.01);
        assert!((items[1].exalted_value - 12.0).abs() < 0.01);

        let arr_json = r#"{
            "core": {
                "primary": "exalted",
                "rates": { "divine": 0.01 },
                "items": [
                    { "id": "exalted", "name": "Exalted Orb" }
                ]
            },
            "lines": [
                { "id": "exalted", "primaryValue": 1.0, "volumePrimaryValue": 999.0 }
            ]
        }"#;
        let (arr_items, div2, _) = parse_poe_ninja_overview(Category::Currency, arr_json).unwrap();
        assert_eq!(arr_items[0].name, "Exalted Orb");
        assert!((arr_items[0].exalted_value - 1.0).abs() < 0.01);
        assert!((div2.unwrap() - 100.0).abs() < 0.01);
    }

    #[test]
    fn liquid_and_stack_lookup_work() {
        let mut snap = EconomySnapshot {
            league: "Standard".into(),
            divine_in_exalted: 100.0,
            chaos_in_exalted: 10.0,
            items: vec![MarketItem {
                name: "Distilled Greed".into(),
                id: "distilled-greed".into(),
                category: Category::Delirium,
                exalted_value: 4.5,
                divine_value: 0.045,
                chaos_value: 0.45,
                volume_primary: 120.0,
                change_pct: 6.0,
                ..Default::default()
            }],
            ..Default::default()
        };
        normalize_ratios(&mut snap.items, 100.0, 10.0);
        *live_store().lock().unwrap() = snap;

        let by_liquid = lookup_name("Liquid Greed").expect("liquid alias matches distilled");
        assert!((by_liquid.exalted_value - 4.5).abs() < 0.01);

        let item = Item {
            rarity: Rarity::Currency,
            name: "Liquid Greed".into(),
            base_type: "Liquid Greed".into(),
            stack_size: Some(4),
            ..Default::default()
        };
        let m = lookup_item(&item).unwrap();
        assert_eq!(m.stack, 4);
        assert!((m.total_exalted - 18.0).abs() < 0.01);
    }

    #[test]
    fn builds_trade_query_and_movers() {
        let item = Item {
            rarity: Rarity::Unique,
            name: "Goldrim".into(),
            base_type: "Felt Cap".into(),
            item_level: Some(68),
            ..Default::default()
        };
        let q = build_trade_query_json(&item, &TradeQueryOptions::default());
        assert_eq!(q["query"]["name"], "Goldrim");
        assert_eq!(q["query"]["type"], "Felt Cap");
        assert_eq!(q["query"]["filters"]["misc_filters"]["filters"]["ilvl"]["min"], 68);
        let url = trade_search_url("Rise of the Abyssal", &q);
        assert!(url.contains("Rise%20of%20the%20Abyssal?q="));

        let snap = EconomySnapshot {
            items: vec![
                MarketItem {
                    name: "Up".into(),
                    exalted_value: 2.0,
                    change_pct: 12.0,
                    volume_primary: 200.0,
                    ..Default::default()
                },
                MarketItem {
                    name: "Down".into(),
                    exalted_value: 2.0,
                    change_pct: -8.0,
                    volume_primary: 200.0,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let (g, l) = top_movers(&snap, 5);
        assert_eq!(g[0].name, "Up");
        assert_eq!(l[0].name, "Down");
        let flips = flip_opportunities(&snap, 5);
        assert_eq!(flips[0].name, "Up");
    }
}
