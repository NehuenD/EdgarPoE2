//! PoE2 loot filter parsing, and deriving a managed copy.
//!
//! The format is line-oriented: a block header at column 0 (`Show`, `Hide`,
//! `Minimal`, `Continue`), indented properties, and free-form comments everywhere.
//!
//! **The user's file is never modified.** We parse it into an ordered stream of raw
//! lines and blocks, then render a *derived* copy in which the blocks you disabled
//! are commented out. Re-rendering from the pristine source makes every toggle
//! idempotent and reversible — there is no state to get stuck in and no way to
//! corrupt a filter (a current NeverSink build is ~5,300 lines with 443 blocks and
//! section comments throughout, so preserving exact order matters).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

/// Files we write, and the marker that identifies our own filter.
pub const MANAGED_NAME: &str = "Edgar.filter";
pub const MANAGED_MARKER: &str = "# Edgar managed filter";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Show,
    Hide,
    Minimal,
    Continue,
}

impl Kind {
    fn from_line(line: &str) -> Option<Self> {
        // A header sits at column 0 and starts with the keyword as a whole word.
        if line.starts_with(char::is_whitespace) {
            return None;
        }
        let word = line.trim_end().split(char::is_whitespace).next().unwrap_or("");
        match word {
            "Show" => Some(Kind::Show),
            "Hide" => Some(Kind::Hide),
            "Minimal" => Some(Kind::Minimal),
            "Continue" => Some(Kind::Continue),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Kind::Show => "Show",
            Kind::Hide => "Hide",
            Kind::Minimal => "Minimal",
            Kind::Continue => "Continue",
        }
    }
}

/// Visual and audio presentation directives parsed from a rule block.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BlockStyle {
    pub text_color: Option<[u8; 4]>,
    pub background_color: Option<[u8; 4]>,
    pub border_color: Option<[u8; 4]>,
    pub font_size: Option<u32>,
    pub minimap_icon: Option<MinimapIcon>,
    pub play_effect: Option<PlayEffect>,
    pub alert_sound: Option<AlertSound>,
    pub disable_drop_sound: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MinimapIcon {
    pub size: u8,
    pub color: String,
    pub shape: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayEffect {
    pub color: String,
    pub temp: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlertSound {
    pub label: String,
    pub volume: Option<u32>,
}

impl BlockStyle {
    pub fn has_alert(&self) -> bool {
        self.alert_sound.is_some() || self.play_effect.is_some() || self.minimap_icon.is_some()
    }

    pub fn effective_text_color(&self, kind: Kind) -> [u8; 4] {
        self.text_color.unwrap_or(match kind {
            Kind::Hide => [150, 150, 156, 220],
            _ => [208, 204, 196, 255],
        })
    }

    pub fn effective_bg_color(&self, kind: Kind) -> [u8; 4] {
        self.background_color.unwrap_or(match kind {
            Kind::Hide => [12, 12, 16, 195],
            _ => [10, 10, 14, 225],
        })
    }

    pub fn effective_border_color(&self, kind: Kind) -> [u8; 4] {
        if let Some(border) = self.border_color {
            return border;
        }
        let [r, g, b, _] = self.effective_text_color(kind);
        match kind {
            Kind::Hide => [r, g, b, 75],
            _ => [r, g, b, 130],
        }
    }

    pub fn effective_font_size(&self) -> u32 {
        self.font_size.unwrap_or(32).clamp(18, 45)
    }
}

/// Map PoE2's named icon/beam colors (`Red`, `Cyan`, `Yellow`, ...) to RGBA.
pub fn named_poe_color(name: &str) -> [u8; 4] {
    match name.trim().to_ascii_lowercase().as_str() {
        "red" => [228, 56, 56, 255],
        "green" => [68, 206, 98, 255],
        "blue" => [72, 148, 245, 255],
        "brown" => [186, 122, 66, 255],
        "white" => [244, 242, 238, 255],
        "yellow" => [242, 206, 62, 255],
        "cyan" => [66, 214, 224, 255],
        "grey" | "gray" => [164, 168, 176, 255],
        "orange" => [244, 142, 48, 255],
        "pink" => [238, 118, 196, 255],
        "purple" => [174, 104, 242, 255],
        _ => [216, 184, 112, 255],
    }
}

#[derive(Debug, Clone)]
pub struct Block {
    pub kind: Kind,
    /// Everything after the keyword on the header line (usually a comment).
    pub inline: String,
    /// Major section header this block sits under (e.g. `"Currency"`, `"General"`).
    pub section: String,
    /// The block's raw lines, each keeping its original terminator.
    pub lines: Vec<String>,
    /// A `Continue` property: the block styles a matching item and the scan goes on.
    ///
    /// Real filters write it indented inside the block (not as a column-0 header), so
    /// it is a property of this rule rather than a rule of its own.
    pub continue_rule: bool,
    /// Visual/audio presentation directives parsed from `lines`.
    pub style: BlockStyle,
    /// Set by the editor; only affects rendering.
    pub disabled: bool,
}

impl Block {
    /// A short human label: the first one or two conditions that identify the rule.
    #[allow(dead_code)] // asserted by the filter tests
    pub fn summary(&self) -> String {
        const KEYS: [&str; 6] = ["BaseType", "Class", "Rarity", "StackSize", "AreaLevel", "DropLevel"];
        let mut parts: Vec<String> = Vec::new();
        for line in self.lines.iter().skip(1) {
            let trimmed = line.trim();
            if KEYS.iter().any(|k| trimmed.starts_with(*k)) {
                parts.push(trimmed.to_string());
                if parts.len() == 2 {
                    break;
                }
            }
        }
        if parts.is_empty() {
            let hint = self.inline.trim();
            if hint.is_empty() { self.kind.label().to_string() } else { hint.to_string() }
        } else {
            parts.join("  ·  ")
        }
    }

    /// Clean, human-scannable title for UI rows (without FilterBlade `%D7 $type->` noise).
    pub fn display_title(&self) -> String {
        if let Some(reject) = self.reject_label() {
            return format!("Rejects {reject}");
        }
        let base_types = self.quoted_values_for("BaseType");
        if !base_types.is_empty() {
            return join_preview_tokens(&base_types, 3);
        }
        let classes = self.quoted_values_for("Class");
        if !classes.is_empty() {
            let mut title = join_preview_tokens(&classes, 2);
            if let Some(rarity) = self.condition_value("Rarity") {
                title = format!("{rarity} · {title}");
            }
            return title;
        }
        if let Some(tags) = self.inline_tags_label() {
            return tags;
        }
        let conds = self.condition_lines();
        if let Some(first) = conds.first() {
            return first.clone();
        }
        let cleaned_inline = clean_inline_comment(&self.inline);
        if !cleaned_inline.is_empty() {
            return cleaned_inline;
        }
        self.kind.label().to_string()
    }

    /// Short item-like label rendered inside the miniature/full loot nameplate preview.
    pub fn preview_sample(&self) -> String {
        let base_types = self.quoted_values_for("BaseType");
        if let Some(first) = base_types.first() {
            if let Some(stack) = self.condition_value("StackSize") {
                return format!("{first} ({stack})");
            }
            return first.clone();
        }
        if let Some(tier) = self.condition_value("WaystoneTier") {
            return format!("Waystone (Tier {tier})");
        }
        let classes = self.quoted_values_for("Class");
        if let Some(first) = classes.first() {
            if let Some(rarity) = self.condition_value("Rarity") {
                return format!("{rarity} {first}");
            }
            return first.clone();
        }
        if let Some(reject) = self.reject_label() {
            return reject;
        }
        self.display_title()
    }

    /// Concise secondary hint for list rows that adds context without repeating `preview_sample`.
    pub fn row_hint(&self) -> Option<String> {
        let base_types = self.quoted_values_for("BaseType");
        if base_types.len() > 1 {
            return Some(format!("+{} more", base_types.len() - 1));
        }
        let classes = self.quoted_values_for("Class");
        if base_types.is_empty() && classes.len() > 1 {
            return Some(format!("+{} classes", classes.len() - 1));
        }
        for key in ["WaystoneTier", "ItemLevel", "AreaLevel", "DropLevel", "Quality", "Corrupted"] {
            if key == "WaystoneTier" && base_types.is_empty() {
                continue;
            }
            if let Some(val) = self.condition_value(key) {
                return Some(format!("{key} {val}"));
            }
        }
        None
    }

    /// Parsed `(key, formatted_value)` pairs for the inspector's condition cards.
    pub fn condition_pairs(&self) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for cond in self.condition_lines() {
            let (key, rest) = cond
                .split_once(char::is_whitespace)
                .unwrap_or((cond.as_str(), ""));
            let rest = rest.trim();
            if rest.is_empty() {
                out.push((key.to_string(), String::new()));
                continue;
            }
            let tokens = extract_value_tokens(rest);
            if tokens.len() > 1 && rest.contains('"') {
                let (op, _) = split_op(rest);
                let prefix = match op {
                    CmpOp::EqExact => "== ",
                    CmpOp::Neq => "!= ",
                    _ => "",
                };
                out.push((key.to_string(), format!("{prefix}{}", tokens.join(", "))));
            } else {
                out.push((key.to_string(), rest.to_string()));
            }
        }
        out
    }

    /// All condition lines (excluding presentation directives, the `Continue`
    /// property, and blank/comment lines).
    pub fn condition_lines(&self) -> Vec<String> {
        self.lines
            .iter()
            .skip(1)
            .map(|l| strip_inline_comment(l).trim().to_string())
            .filter(|l| !l.is_empty() && !is_style_directive(l) && !is_continue_property(l))
            .collect()
    }

    /// Style directive lines in a readable `Key: Value` form for the inspector.
    #[allow(dead_code)] // asserted by the filter tests
    pub fn style_lines(&self) -> Vec<String> {
        self.lines
            .iter()
            .skip(1)
            .map(|l| strip_inline_comment(l).trim().to_string())
            .filter(|l| !l.is_empty() && is_style_directive(l))
            .collect()
    }

    /// Whether a search query matches anywhere inside the block's full text or metadata.
    pub fn matches_query(&self, needle_lower: &str) -> bool {
        if needle_lower.is_empty() {
            return true;
        }
        if self.kind.label().to_ascii_lowercase().contains(needle_lower)
            || self.section.to_ascii_lowercase().contains(needle_lower)
            || self.inline.to_ascii_lowercase().contains(needle_lower)
            || self.display_title().to_ascii_lowercase().contains(needle_lower)
            || self
                .reject_label()
                .is_some_and(|label| label.to_ascii_lowercase().contains(needle_lower))
            || (self.reject_label().is_some() && "rejects".contains(needle_lower))
        {
            return true;
        }
        self.lines
            .iter()
            .any(|line| line.to_ascii_lowercase().contains(needle_lower))
    }

    fn quoted_values_for(&self, key: &str) -> Vec<String> {
        for line in self.lines.iter().skip(1) {
            let clean = strip_inline_comment(line).trim();
            if let Some(rest) = match_keyword(clean, key) {
                return extract_value_tokens(rest);
            }
        }
        Vec::new()
    }

    fn condition_value(&self, key: &str) -> Option<String> {
        for line in self.lines.iter().skip(1) {
            let clean = strip_inline_comment(line).trim();
            if let Some(rest) = match_keyword(clean, key) {
                let val = rest.trim();
                if !val.is_empty() {
                    return Some(val.to_string());
                }
            }
        }
        None
    }

    fn inline_tags_label(&self) -> Option<String> {
        let mut type_tag: Option<String> = None;
        let mut tier_tag: Option<String> = None;
        for token in self.inline.split_whitespace() {
            if let Some(val) = token.strip_prefix("$type->") {
                type_tag = Some(val.replace("->", " · "));
            } else if let Some(val) = token.strip_prefix("$tier->") {
                tier_tag = Some(val.replace("->", " "));
            }
        }
        match (type_tag, tier_tag) {
            (Some(ty), Some(tr)) if !tr.is_empty() => Some(format!("{ty} ({tr})")),
            (Some(ty), _) => Some(ty),
            _ => None,
        }
    }

    /// Deterministic hash over kind and non-empty lines for persisting toggles across restarts.
    fn content_hash(&self) -> u64 {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        let mut feed = |bytes: &[u8]| {
            for &b in bytes {
                hash ^= u64::from(b);
                hash = hash.wrapping_mul(0x0100_0000_01b3);
            }
            hash ^= 0xff;
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        };
        feed(self.kind.label().as_bytes());
        for line in &self.lines {
            let trimmed = line.trim();
            if !trimmed.is_empty() {
                feed(trimmed.as_bytes());
            }
        }
        hash
    }

    /// What a Hide rule rejects, in plain language, from the filter's `$type` tags.
    ///
    /// FilterBlade/NeverSink headers carry machine tags such as
    /// `$type->currency->essence`; the raw BaseType lists are unreadable in a list.
    /// Returns `None` for non-Hide blocks or tags we do not know, and the caller
    /// falls back to the raw condition summary.
    pub fn reject_label(&self) -> Option<String> {
        if self.kind != Kind::Hide {
            return None;
        }
        let inline = self.inline.to_ascii_lowercase();
        let mut kind = None;
        let mut tier = None;
        for token in inline.split_whitespace() {
            if let Some(value) = token.strip_prefix("$type->") {
                kind = Some(value);
            }
            if let Some(value) = token.strip_prefix("$tier->") {
                tier = Some(value);
            }
        }
        let kind = kind?;
        let tier = tier.unwrap_or("");
        let label = match kind {
            "hidelayer" => {
                if tier.contains("normalmagicendgame") {
                    "normal & magic endgame gear"
                } else if tier.contains("raresendgame") {
                    "rare endgame gear"
                } else if tier.contains("outdatedlevelflask") {
                    "outdated leveling flasks"
                } else if tier.contains("final") {
                    "leftover gear after the final hide layer"
                } else {
                    "endgame gear"
                }
            }
            "xenotiering" => "low-value runes, alloys and essences",
            "sockets->general" => "runes, soul cores and idols",
            "gems->uncut" => "uncut skill, spirit and support gems",
            "waystones" => "low-tier waystones",
            "currency->emotions" => "low-value liquid emotions",
            "currency->catalysts" => "catalysts",
            "currency->essence" => "low-value essences",
            "currency->omen" => "omens",
            "currency" => "low-value currency",
            "fragments->generic" => "tablets",
            "miscmapitemsextra" => "low-level trial keys (Djinn Barya)",
            "leveling->progressivehide" => {
                let rarity = if tier.starts_with("magic") { "magic" } else { "normal" };
                if let Some(level) = self.drop_level_limit() {
                    return Some(format!("{rarity} leveling gear below drop level {level}"));
                }
                return Some(format!("{rarity} leveling gear"));
            }
            _ => return None,
        };
        Some(label.to_string())
    }

    /// The `DropLevel < N` threshold, for the progressive leveling hides.
    fn drop_level_limit(&self) -> Option<u32> {
        let line = self
            .lines
            .iter()
            .map(|line| line.trim())
            .find(|line| line.starts_with("DropLevel"))?;
        line.split(|c: char| !c.is_ascii_digit())
            .find(|part| !part.is_empty())
            .and_then(|part| part.parse().ok())
    }

    /// Every condition in the block, for compact tooltips or previews.
    #[allow(dead_code)]
    pub fn full_conditions(&self) -> String {
        self.lines
            .iter()
            .skip(1)
            .map(|line| line.trim())
            .filter(|line| !line.is_empty())
            .map(|line| {
                let mut text: String = line.chars().take(220).collect();
                if line.chars().count() > 220 {
                    text.push('…');
                }
                text
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// Summary of a section in the loaded filter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SectionSummary {
    pub name: String,
    pub total: usize,
    pub disabled: usize,
}

/// Result of testing a PoE2 item (`Ctrl+C` text) against the loaded filter in top-to-bottom order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemMatch {
    pub item_title: String,
    pub item_facts: String,
    /// Winning `Show` / `Hide` / `Minimal` rule index, if any matched.
    pub matched_index: Option<usize>,
    /// Any `Continue` rules that matched and styled the item before the final match.
    pub continued_indices: Vec<usize>,
    /// Disabled rules that would have matched earlier if they had been enabled.
    pub skipped_disabled: Vec<usize>,
    /// Zone/world conditions (like `AreaLevel`) that could not be verified from item text alone.
    pub assumed_conditions: Vec<String>,
}

/// One element of the file, in original order.
#[derive(Debug, Clone)]
enum Item {
    /// A comment, blank line, or header-sheet line that belongs to the file itself.
    Raw(String),
    /// Index into [`FilterFile::blocks`].
    Block(usize),
}

#[derive(Debug, Clone, Default)]
pub struct FilterFile {
    items: Vec<Item>,
    pub blocks: Vec<Block>,
}

impl FilterFile {
    pub fn parse(text: &str) -> Self {
        let mut items: Vec<Item> = Vec::new();
        let mut blocks: Vec<Block> = Vec::new();
        // The block that subsequent indented/comment lines belong to, if any.
        let mut current: Option<usize> = None;
        let mut current_section = "General".to_string();

        for line in split_keep_terminator(text) {
            if let Some(kind) = Kind::from_line(&line) {
                let inline = inline_comment(&line);
                let index = blocks.len();
                blocks.push(Block {
                    kind,
                    inline,
                    section: current_section.clone(),
                    lines: vec![line],
                    continue_rule: false,
                    style: BlockStyle::default(),
                    disabled: false,
                });
                items.push(Item::Block(index));
                current = Some(index);
                continue;
            }

            match current {
                // A block runs until the next header or a blank line. Real filters
                // are inconsistent about indentation — NeverSink's levelling rules
                // have unindented properties — so indentation cannot decide this.
                // Blank lines are the reliable separator, and they stay raw.
                Some(index) => {
                    if line.trim().is_empty() {
                        current = None;
                        items.push(Item::Raw(line));
                    } else {
                        if is_continue_property(&line) {
                            blocks[index].continue_rule = true;
                        }
                        parse_style_line(&line, &mut blocks[index].style);
                        blocks[index].lines.push(line);
                    }
                }
                None => {
                    if let Some(sec) = parse_section_header(&line) {
                        current_section = sec;
                    }
                    items.push(Item::Raw(line));
                }
            }
        }

        Self { items, blocks }
    }

    /// Render the derived filter: our marker at the top, then every item in its
    /// original order, with disabled blocks commented out.
    pub fn render(&self) -> String {
        let mut out = String::with_capacity(128 * 1024);
        out.push_str(MANAGED_MARKER);
        out.push('\n');
        out.push_str("# Edit rules in Edgar; this file is regenerated every time you apply.\n\n");

        for item in &self.items {
            match item {
                Item::Raw(line) => out.push_str(line),
                Item::Block(index) => {
                    let block = &self.blocks[*index];
                    for line in &block.lines {
                        if block.disabled {
                            comment_out(&mut out, line);
                        } else {
                            out.push_str(line);
                        }
                    }
                }
            }
        }
        if !out.ends_with('\n') {
            out.push('\n');
        }
        out
    }

    /// The file body without our marker — used by the round-trip test.
    #[allow(dead_code)] // exercised by tests only
    pub fn render_body(&self) -> String {
        let rendered = self.render();
        let marker_end = rendered
            .find("\n\n")
            .map(|i| i + 2)
            .unwrap_or(rendered.len());
        rendered[marker_end..].to_string()
    }

    pub fn disabled_count(&self) -> usize {
        self.blocks.iter().filter(|b| b.disabled).count()
    }

    pub fn enabled_count(&self) -> usize {
        self.blocks.len() - self.disabled_count()
    }

    /// Ordered section summaries as they appear in the filter.
    pub fn sections(&self) -> Vec<SectionSummary> {
        let mut out: Vec<SectionSummary> = Vec::new();
        let mut index_by_name: HashMap<String, usize> = HashMap::new();
        for block in &self.blocks {
            if let Some(&pos) = index_by_name.get(&block.section) {
                out[pos].total += 1;
                if block.disabled {
                    out[pos].disabled += 1;
                }
            } else {
                index_by_name.insert(block.section.clone(), out.len());
                out.push(SectionSummary {
                    name: block.section.clone(),
                    total: 1,
                    disabled: usize::from(block.disabled),
                });
            }
        }
        out
    }

    /// Stable per-block keys across all blocks in order.
    pub fn block_keys(&self) -> Vec<String> {
        let mut seen: HashMap<(u8, u64), usize> = HashMap::new();
        let mut keys = Vec::with_capacity(self.blocks.len());
        for block in &self.blocks {
            let kind_id = match block.kind {
                Kind::Show => 0,
                Kind::Hide => 1,
                Kind::Minimal => 2,
                Kind::Continue => 3,
            };
            let h = block.content_hash();
            let occ = seen.entry((kind_id, h)).or_insert(0);
            let key = format!("{}:{}:{:016x}", block.kind.label(), *occ, h);
            *occ += 1;
            keys.push(key);
        }
        keys
    }

    /// Keys of currently disabled blocks, for saving in `state.json`.
    pub fn disabled_keys(&self) -> Vec<String> {
        self.block_keys()
            .into_iter()
            .zip(&self.blocks)
            .filter_map(|(k, b)| b.disabled.then_some(k))
            .collect()
    }

    /// Restore disabled flags from persisted keys.
    pub fn restore_disabled(&mut self, saved_keys: &[String]) {
        let set: HashSet<&str> = saved_keys.iter().map(String::as_str).collect();
        let keys = self.block_keys();
        for (block, key) in self.blocks.iter_mut().zip(keys) {
            block.disabled = set.contains(key.as_str());
        }
    }

    /// Evaluate a copied PoE2 item against this filter's rules in top-to-bottom order.
    pub fn match_item(&self, item: &crate::itemtext::Item) -> ItemMatch {
        let mut matched_index = None;
        let mut continued_indices = Vec::new();
        let mut skipped_disabled = Vec::new();
        let mut assumed_conditions = Vec::new();

        for (idx, block) in self.blocks.iter().enumerate() {
            let Some(assumed) = block_matches_item(block, item) else {
                continue;
            };
            if block.disabled {
                skipped_disabled.push(idx);
                continue;
            }
            for cond in assumed {
                if !assumed_conditions.contains(&cond) {
                    assumed_conditions.push(cond);
                }
            }
            if block.kind == Kind::Continue || block.continue_rule {
                continued_indices.push(idx);
                continue;
            }
            matched_index = Some(idx);
            break;
        }

        ItemMatch {
            item_title: item.title(),
            item_facts: item.facts(),
            matched_index,
            continued_indices,
            skipped_disabled,
            assumed_conditions,
        }
    }
}

/// Strip inline `# ...` comment outside quotes.
fn strip_inline_comment(line: &str) -> &str {
    let mut in_quotes = false;
    for (idx, ch) in line.char_indices() {
        match ch {
            '"' => in_quotes = !in_quotes,
            '#' if !in_quotes => return &line[..idx],
            _ => {}
        }
    }
    line
}

fn match_keyword<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let rest = line.strip_prefix(key)?;
    if rest.is_empty() || rest.starts_with(char::is_whitespace) {
        Some(rest)
    } else {
        None
    }
}

fn is_style_directive(line: &str) -> bool {
    const STYLE_KEYS: [&str; 11] = [
        "SetTextColor",
        "SetBackgroundColor",
        "SetBorderColor",
        "SetFontSize",
        "MinimapIcon",
        "PlayEffect",
        "PlayAlertSound",
        "PlayAlertSoundPositional",
        "CustomAlertSound",
        "DisableDropSound",
        "EnableDropSound",
    ];
    STYLE_KEYS.iter().any(|k| match_keyword(line, k).is_some())
}

/// The `Continue` property of a block (as opposed to a column-0 `Continue` header).
fn is_continue_property(line: &str) -> bool {
    match_keyword(strip_inline_comment(line).trim(), "Continue").is_some()
}

fn parse_style_line(line: &str, style: &mut BlockStyle) {
    let clean = strip_inline_comment(line).trim();
    if clean.is_empty() {
        return;
    }
    if let Some(rest) = match_keyword(clean, "SetTextColor") {
        style.text_color = parse_rgba(rest);
    } else if let Some(rest) = match_keyword(clean, "SetBackgroundColor") {
        style.background_color = parse_rgba(rest);
    } else if let Some(rest) = match_keyword(clean, "SetBorderColor") {
        style.border_color = parse_rgba(rest);
    } else if let Some(rest) = match_keyword(clean, "SetFontSize") {
        if let Some(size) = rest.split_whitespace().next().and_then(|s| s.parse::<u32>().ok()) {
            style.font_size = Some(size);
        }
    } else if let Some(rest) = match_keyword(clean, "MinimapIcon") {
        let parts: Vec<&str> = rest.split_whitespace().collect();
        if parts.len() >= 3 {
            if let Ok(size) = parts[0].parse::<u8>() {
                style.minimap_icon = Some(MinimapIcon {
                    size,
                    color: parts[1].to_string(),
                    shape: parts[2].to_string(),
                });
            }
        }
    } else if let Some(rest) = match_keyword(clean, "PlayEffect") {
        let parts: Vec<&str> = rest.split_whitespace().collect();
        if let Some(&color) = parts.first() {
            let temp = parts.get(1).is_some_and(|p| p.eq_ignore_ascii_case("Temp"));
            style.play_effect = Some(PlayEffect {
                color: color.to_string(),
                temp,
            });
        }
    } else if let Some(rest) = match_keyword(clean, "PlayAlertSound")
        .or_else(|| match_keyword(clean, "PlayAlertSoundPositional"))
    {
        let parts: Vec<&str> = rest.split_whitespace().collect();
        if let Some(&id) = parts.first() {
            let vol = parts.get(1).and_then(|v| v.parse::<u32>().ok());
            style.alert_sound = Some(AlertSound {
                label: format!("Sound {id}"),
                volume: vol,
            });
        }
    } else if let Some(rest) = match_keyword(clean, "CustomAlertSound") {
        let tokens = extract_value_tokens(rest);
        if let Some(path) = tokens.first() {
            let file_only = Path::new(path)
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| path.clone());
            let vol = tokens.get(1).and_then(|v| v.parse::<u32>().ok());
            style.alert_sound = Some(AlertSound {
                label: file_only,
                volume: vol,
            });
        }
    } else if match_keyword(clean, "DisableDropSound").is_some() {
        style.disable_drop_sound = true;
    } else if match_keyword(clean, "EnableDropSound").is_some() {
        style.disable_drop_sound = false;
    }
}

fn parse_rgba(rest: &str) -> Option<[u8; 4]> {
    let nums: Vec<u8> = rest
        .split_whitespace()
        .take(4)
        .filter_map(|s| s.parse::<u16>().ok().map(|v| v.min(255) as u8))
        .collect();
    if nums.len() >= 3 {
        Some([nums[0], nums[1], nums[2], nums.get(3).copied().unwrap_or(255)])
    } else {
        None
    }
}

fn parse_section_header(line: &str) -> Option<String> {
    let trimmed = line.trim();
    if !trimmed.starts_with('#') {
        return None;
    }
    let body = trimmed.trim_start_matches('#').trim();
    if body.is_empty() {
        return None;
    }
    // FilterBlade major sections: `# [[0100]] OVERRIDE` or `# [[0200]] Currency`.
    if let Some(after_open) = body.strip_prefix("[[") {
        if let Some((_, rest)) = after_open.split_once("]]") {
            let name = rest.trim().trim_matches(|c| c == '=' || c == '-').trim();
            if !name.is_empty() {
                return Some(name.to_string());
            }
        }
    }
    // `# section: quest`
    if let Some(rest) = body
        .strip_prefix("section:")
        .or_else(|| body.strip_prefix("Section:"))
    {
        let name = rest.trim();
        if !name.is_empty() {
            return Some(name.to_string());
        }
    }
    // `# === Section Name ===` or `# --- Section Name ---` (with at least 3 border chars).
    if body.starts_with("===") || body.starts_with("---") {
        let name = body
            .trim_matches(|c: char| c == '=' || c == '-' || c == '*' || c.is_whitespace())
            .trim();
        if name.len() >= 2 && name.chars().any(char::is_alphabetic) {
            return Some(name.to_string());
        }
    }
    None
}

fn clean_inline_comment(inline: &str) -> String {
    inline
        .trim_start_matches('#')
        .split_whitespace()
        .filter(|tok| !tok.starts_with('%') && !tok.starts_with('$'))
        .collect::<Vec<_>>()
        .join(" ")
}

fn extract_value_tokens(rest: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = rest.chars().peekable();
    while let Some(&ch) = chars.peek() {
        if ch.is_whitespace() {
            chars.next();
            continue;
        }
        if ch == '"' {
            chars.next();
            let mut buf = String::new();
            for c in chars.by_ref() {
                if c == '"' {
                    break;
                }
                buf.push(c);
            }
            if !buf.is_empty() {
                out.push(buf);
            }
        } else {
            let mut buf = String::new();
            while let Some(&c) = chars.peek() {
                if c.is_whitespace() {
                    break;
                }
                buf.push(c);
                chars.next();
            }
            if !matches!(buf.as_str(), "==" | "=" | "!=" | "<=" | ">=" | "<" | ">")
                && !buf.is_empty()
            {
                out.push(buf);
            }
        }
    }
    out
}

fn join_preview_tokens(tokens: &[String], limit: usize) -> String {
    if tokens.len() <= limit {
        tokens.join(", ")
    } else {
        let head = tokens[..limit].join(", ");
        format!("{head} +{} more", tokens.len() - limit)
    }
}

#[derive(Clone, Copy)]
enum CmpOp {
    EqExact,
    Contains,
    Neq,
    Lt,
    Lte,
    Gt,
    Gte,
}

fn split_op(rest: &str) -> (CmpOp, &str) {
    let trimmed = rest.trim();
    for (prefix, op) in [
        ("==", CmpOp::EqExact),
        ("!=", CmpOp::Neq),
        ("<=", CmpOp::Lte),
        (">=", CmpOp::Gte),
        ("<", CmpOp::Lt),
        (">", CmpOp::Gt),
        ("=", CmpOp::Contains),
    ] {
        if let Some(tail) = trimmed.strip_prefix(prefix) {
            return (op, tail.trim());
        }
    }
    (CmpOp::Contains, trimmed)
}

fn cmp_num(actual: i64, op: CmpOp, target: i64) -> bool {
    match op {
        CmpOp::EqExact | CmpOp::Contains => actual == target,
        CmpOp::Neq => actual != target,
        CmpOp::Lt => actual < target,
        CmpOp::Lte => actual <= target,
        CmpOp::Gt => actual > target,
        CmpOp::Gte => actual >= target,
    }
}

fn rarity_rank(name: &str) -> Option<i64> {
    match name.trim().to_ascii_lowercase().as_str() {
        "normal" => Some(0),
        "magic" => Some(1),
        "rare" => Some(2),
        "unique" => Some(3),
        _ => None,
    }
}

fn item_rarity_rank(rarity: crate::itemtext::Rarity) -> Option<i64> {
    use crate::itemtext::Rarity;
    match rarity {
        Rarity::Normal => Some(0),
        Rarity::Magic => Some(1),
        Rarity::Rare => Some(2),
        Rarity::Unique => Some(3),
        Rarity::Currency | Rarity::Gem | Rarity::Divination => Some(0),
        Rarity::Unknown => None,
    }
}

fn parse_bool(tok: &str) -> Option<bool> {
    match tok.trim().to_ascii_lowercase().as_str() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

/// Returns `Some(assumed_conditions)` when `block` matches `item`, or `None` when a known
/// condition rejects `item`.
fn block_matches_item(block: &Block, item: &crate::itemtext::Item) -> Option<Vec<String>> {
    let mut assumed = Vec::new();
    for cond in block.condition_lines() {
        let Some((key, rest)) = cond.split_once(char::is_whitespace).or(Some((cond.as_str(), ""))) else {
            continue;
        };
        let (op, val_str) = split_op(rest);
        let tokens = extract_value_tokens(val_str);

        match key {
            "Class" => {
                let Some(actual) = item.item_class.as_deref() else {
                    assumed.push(cond);
                    continue;
                };
                let actual_l = actual.to_ascii_lowercase();
                let hit = tokens.iter().any(|t| {
                    let tl = t.to_ascii_lowercase();
                    match op {
                        CmpOp::EqExact => actual_l == tl,
                        _ => actual_l.contains(&tl) || tl.contains(&actual_l),
                    }
                });
                let ok = if matches!(op, CmpOp::Neq) { !hit } else { hit };
                if !ok {
                    return None;
                }
            }
            "BaseType" => {
                let base_l = item.base_type.to_ascii_lowercase();
                let name_l = item.name.to_ascii_lowercase();
                let hit = tokens.iter().any(|t| {
                    let tl = t.to_ascii_lowercase();
                    match op {
                        CmpOp::EqExact => base_l == tl || name_l == tl,
                        _ => base_l.contains(&tl) || name_l.contains(&tl),
                    }
                });
                let ok = if matches!(op, CmpOp::Neq) { !hit } else { hit };
                if !ok {
                    return None;
                }
            }
            "Rarity" => {
                let Some(actual) = item_rarity_rank(item.rarity) else {
                    assumed.push(cond);
                    continue;
                };
                let hit = tokens
                    .iter()
                    .filter_map(|t| rarity_rank(t))
                    .any(|target| cmp_num(actual, op, target));
                if !hit {
                    return None;
                }
            }
            "ItemLevel" => {
                let Some(actual) = item.item_level.map(i64::from) else {
                    assumed.push(cond);
                    continue;
                };
                let Some(target) = tokens.first().and_then(|t| t.parse::<i64>().ok()) else {
                    continue;
                };
                if !cmp_num(actual, op, target) {
                    return None;
                }
            }
            "Quality" => {
                let actual = i64::from(item.quality.unwrap_or(0));
                let Some(target) = tokens.first().and_then(|t| t.parse::<i64>().ok()) else {
                    continue;
                };
                if !cmp_num(actual, op, target) {
                    return None;
                }
            }
            "StackSize" => {
                let actual = i64::from(item.stack_size.unwrap_or(1));
                let Some(target) = tokens.first().and_then(|t| t.parse::<i64>().ok()) else {
                    continue;
                };
                if !cmp_num(actual, op, target) {
                    return None;
                }
            }
            "Sockets" => {
                let actual = item
                    .sockets
                    .as_deref()
                    .map(|s| s.chars().filter(|c| !c.is_whitespace() && *c != '-').count() as i64)
                    .unwrap_or(0);
                let Some(target) = tokens.first().and_then(|t| t.parse::<i64>().ok()) else {
                    continue;
                };
                if !cmp_num(actual, op, target) {
                    return None;
                }
            }
            "Corrupted" => {
                let Some(expected) = tokens.first().and_then(|t| parse_bool(t)) else {
                    continue;
                };
                let actual = item.flags.iter().any(|f| f.eq_ignore_ascii_case("Corrupted"));
                if actual != expected {
                    return None;
                }
            }
            "Mirrored" => {
                let Some(expected) = tokens.first().and_then(|t| parse_bool(t)) else {
                    continue;
                };
                let actual = item.flags.iter().any(|f| f.eq_ignore_ascii_case("Mirrored"));
                if actual != expected {
                    return None;
                }
            }
            "Identified" => {
                let Some(expected) = tokens.first().and_then(|t| parse_bool(t)) else {
                    continue;
                };
                let unid = item
                    .flags
                    .iter()
                    .any(|f| f.eq_ignore_ascii_case("Unidentified"));
                if (!unid) != expected {
                    return None;
                }
            }
            "HasExplicitMod" => {
                let explicits = item.explicit_modifiers();
                let mod_tokens: Vec<&str> = tokens
                    .iter()
                    .map(String::as_str)
                    .filter(|t| t.parse::<i64>().is_err())
                    .collect();
                if !mod_tokens.is_empty() {
                    let hit = mod_tokens.iter().any(|needle| {
                        let nl = needle.to_ascii_lowercase();
                        explicits.iter().any(|m| m.to_ascii_lowercase().contains(&nl))
                    });
                    if !hit {
                        return None;
                    }
                }
            }
            // Zone / drop-source conditions are not stored in copied item text.
            "AreaLevel" | "DropLevel" | "WaystoneTier" | "GemLevel" | "MapTier" | "BlightedMap" => {
                assumed.push(cond);
            }
            _ => {
                assumed.push(cond);
            }
        }
    }
    Some(assumed)
}

/// Everything after the block keyword, e.g. `# %D7 $type->gold`.
fn inline_comment(line: &str) -> String {
    let body = line.trim_end();
    match body.split_once(char::is_whitespace) {
        Some((_, rest)) => rest.trim().to_string(),
        None => String::new(),
    }
}

fn comment_out(out: &mut String, line: &str) {
    let (body, terminator) = split_terminator(line);
    if body.trim().is_empty() {
        out.push_str(line);
        return;
    }
    out.push('#');
    out.push_str(body);
    out.push_str(terminator);
}

fn split_terminator(line: &str) -> (&str, &str) {
    if let Some(body) = line.strip_suffix("\r\n") {
        (body, "\r\n")
    } else if let Some(body) = line.strip_suffix('\n') {
        (body, "\n")
    } else if let Some(body) = line.strip_suffix('\r') {
        (body, "\r")
    } else {
        (line, "")
    }
}

/// Split into lines, keeping each line's own terminator so a round-trip is byte-exact.
fn split_keep_terminator(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut start = 0;
    for (i, ch) in text.char_indices() {
        if ch == '\n' {
            out.push(text[start..=i].to_string());
            start = i + 1;
        }
    }
    if start < text.len() {
        out.push(text[start..].to_string());
    }
    out
}

// ------------------------------------------------------------------- locations

/// The game's filter folder, if it exists on this machine.
pub fn game_folder() -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var("USERPROFILE").ok()?);
    [
        home.join("Documents/My Games/Path of Exile 2"),
        home.join("OneDrive/Documents/My Games/Path of Exile 2"),
    ]
    .into_iter()
    .find(|folder| folder.is_dir())
}

/// Every user `.filter` file inside `folder` (excluding our generated copy), newest first.
pub fn list_in_folder(folder: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut found: Vec<(std::time::SystemTime, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if path
                .file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case(MANAGED_NAME))
            {
                return None;
            }
            if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("filter")) {
                return None;
            }
            let modified = entry
                .metadata()
                .and_then(|m| m.modified())
                .unwrap_or(std::time::UNIX_EPOCH);
            Some((modified, path))
        })
        .collect();
    found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    found.into_iter().map(|(_, p)| p).collect()
}

/// Every user `.filter` file in the PoE2 game folder, newest first.
pub fn list_in_game_folder() -> Vec<PathBuf> {
    game_folder().map(|f| list_in_folder(&f)).unwrap_or_default()
}

/// Read a filter from disk.
pub fn load(path: &Path) -> Result<FilterFile> {
    let bytes = std::fs::read(path).with_context(|| format!("read {}", path.display()))?;
    let text = String::from_utf8_lossy(&bytes);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    Ok(FilterFile::parse(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "# header comment\n# second\n\nShow\n\tBaseType == \"Gold\"\n\tSetTextColor 255 255 255 255\n\n# section: quest\nHide\n\tClass \"Quest\"\n\nShow # a note\n\tStackSize >= 100\n";

    #[test]
    fn parses_blocks_and_kinds() {
        let f = FilterFile::parse(SAMPLE);
        assert_eq!(f.blocks.len(), 3);
        assert_eq!(f.blocks[0].kind, Kind::Show);
        assert_eq!(f.blocks[1].kind, Kind::Hide);
        assert_eq!(f.blocks[2].kind, Kind::Show);
    }

    #[test]
    fn summaries_identify_the_rule() {
        let f = FilterFile::parse(SAMPLE);
        assert_eq!(f.blocks[0].summary(), "BaseType == \"Gold\"");
        assert_eq!(f.blocks[1].summary(), "Class \"Quest\"");
        assert_eq!(f.blocks[2].summary(), "StackSize >= 100");
    }

    #[test]
    fn inline_comment_is_kept_separate_from_the_keyword() {
        let f = FilterFile::parse(SAMPLE);
        assert_eq!(f.blocks[2].inline, "# a note");
    }

    #[test]
    fn body_round_trips_byte_exactly() {
        // Nothing disabled: the rendered body must equal the input, ordering and all.
        assert_eq!(FilterFile::parse(SAMPLE).render_body(), SAMPLE);
    }

    #[test]
    fn crlf_body_round_trips_byte_exactly() {
        let crlf = SAMPLE.replace('\n', "\r\n");
        assert_eq!(FilterFile::parse(&crlf).render_body(), crlf);
    }

    #[test]
    fn section_comments_stay_between_their_blocks() {
        // The bug this guards: hoisting inter-block comments to the top would
        // scramble a real filter's section headers.
        let out = FilterFile::parse(SAMPLE).render();
        let gold = out.find("Gold").unwrap();
        let section = out.find("# section: quest").unwrap();
        let quest = out.find("Class \"Quest\"").unwrap();
        assert!(gold < section && section < quest, "comment moved:\n{out}");
    }

    #[test]
    fn disabled_blocks_are_commented_out_in_place() {
        let mut f = FilterFile::parse(SAMPLE);
        f.blocks[1].disabled = true;
        let out = f.render();
        assert!(out.contains("\n#Hide\n"), "header commented:\n{out}");
        assert!(out.contains("\n#\tClass \"Quest\"\n"), "properties commented:\n{out}");
        assert!(out.contains("\nShow\n\tBaseType == \"Gold\""), "others untouched");
    }

    #[test]
    fn disabling_is_idempotent_and_reversible() {
        let mut f = FilterFile::parse(SAMPLE);
        f.blocks[0].disabled = true;
        let once = f.render();
        f.blocks[0].disabled = false;
        let back = f.render();
        assert_eq!(back, FilterFile::parse(SAMPLE).render(), "restores exactly");
        assert!(once.contains("#Show"));
    }

    #[test]
    fn indented_keywords_are_properties_not_blocks() {
        let text = "Show\n\tBaseType == \"Show Case\"\n\tClass \"Thing\"\n";
        let f = FilterFile::parse(text);
        assert_eq!(f.blocks.len(), 1);
        assert_eq!(f.blocks[0].lines.len(), 3);
    }

    #[test]
    fn a_file_without_blocks_is_all_raw_and_survives() {
        let text = "# just a comment\n\n";
        let f = FilterFile::parse(text);
        assert!(f.blocks.is_empty());
        assert_eq!(f.render_body(), text);
    }

    #[test]
    fn handles_missing_trailing_newline() {
        let f = FilterFile::parse("Show\n\tClass \"X\"");
        assert_eq!(f.blocks.len(), 1);
        assert!(f.render().ends_with('\n'));
    }

    /// The strongest round-trip check: a real, 5,000-line community filter.
    ///
    /// Skipped when no sample is available; point `EDGAR_TEST_FILTER` at one to run it,
    /// so the fixture never ships with the app.
    #[test]
    fn real_filter_round_trips_byte_exactly() {
        let candidate = std::env::var("EDGAR_TEST_FILTER").map(std::path::PathBuf::from).ok();
        let Some(path) = candidate.filter(|p| p.is_file()) else {
            eprintln!("no real filter sample available; skipping");
            return;
        };
        let text = std::fs::read_to_string(&path).unwrap();
        let filter = FilterFile::parse(&text);
        assert!(filter.blocks.len() > 100, "expected a large filter, got {}", filter.blocks.len());
        let rendered = filter.render_body();
        if rendered != text {
            let mut problem = String::from("no differing line found (length differs)");
            for (i, (a, b)) in text.lines().zip(rendered.lines()).enumerate() {
                if a != b {
                    problem = format!("line {}:
  original: {a:?}
  rendered: {b:?}", i + 1);
                    break;
                }
            }
            panic!(
                "rendering changed the file body for {} ({} vs {} lines):
{problem}",
                path.display(),
                text.lines().count(),
                rendered.lines().count()
            );
        }
        eprintln!(
            "real filter: {} lines, {} blocks ({} show / {} hide)",
            text.lines().count(),
            filter.blocks.len(),
            filter.blocks.iter().filter(|b| b.kind == Kind::Show).count(),
            filter.blocks.iter().filter(|b| b.kind == Kind::Hide).count()
        );
    }

    /// Disabling a rule must change exactly that rule's lines and nothing else.
    ///
    /// This is the safety property a filter editor lives or dies by: a real filter
    /// has ~440 rules and ~5,300 lines, and a stray edit can silently ruin
    /// someone's loot experience for a whole league.
    #[test]
    fn disabling_one_rule_touches_only_that_rules_lines() {
        let candidate = std::env::var("EDGAR_TEST_FILTER").map(std::path::PathBuf::from).ok();
        let Some(path) = candidate.filter(|p| p.is_file()) else {
            eprintln!("no real filter sample available; skipping");
            return;
        };
        let text = std::fs::read_to_string(&path).unwrap();

        let mut parsed = FilterFile::parse(&text);
        let target = 5.min(parsed.blocks.len().saturating_sub(1));
        let block_lines = parsed.blocks[target].lines.len();
        parsed.blocks[target].disabled = true;
        let rendered = parsed.render_body();

        let before: Vec<&str> = text.lines().collect();
        let after: Vec<&str> = rendered.lines().collect();
        assert_eq!(before.len(), after.len(), "line count must not change");

        let changed: Vec<usize> =
            (0..before.len()).filter(|i| before[*i] != after[*i]).collect();
        assert_eq!(
            changed.len(),
            block_lines,
            "expected exactly {block_lines} changed lines, got {}",
            changed.len()
        );
        for i in &changed {
            assert!(
                after[*i].starts_with('#') && !before[*i].starts_with('#'),
                "line {} was not simply commented: {:?} -> {:?}",
                i + 1,
                before[*i],
                after[*i]
            );
        }
    }

    #[test]
    fn counts_reflect_toggles() {
        let mut f = FilterFile::parse(SAMPLE);
        assert_eq!((f.enabled_count(), f.disabled_count()), (3, 0));
        f.blocks[0].disabled = true;
        assert_eq!((f.enabled_count(), f.disabled_count()), (2, 1));
    }

    #[test]
    fn hide_rules_get_plain_language_reject_labels() {
        let f = FilterFile::parse(
            "Hide # $type->hidelayer $tier->normalmagicendgame\n\
             \tRarity Normal Magic\n\
             \tAreaLevel >= 65\n\n\
             Hide # $type->currency->essence\n\
             \tClass == \"Stackable Currency\"\n\n\
             Hide # $type->leveling->progressivehide $tier->normal1\n\
             \tDropLevel < 8\n\n\
             Show # $type->currency\n\
             \tClass == \"Stackable Currency\"\n",
        );
        assert_eq!(
            f.blocks[0].reject_label().as_deref(),
            Some("normal & magic endgame gear")
        );
        assert_eq!(f.blocks[1].reject_label().as_deref(), Some("low-value essences"));
        assert_eq!(
            f.blocks[2].reject_label().as_deref(),
            Some("normal leveling gear below drop level 8")
        );
        assert_eq!(f.blocks[3].reject_label(), None);
    }

    #[test]
    fn parses_style_directives_and_sections() {
        let src = "\
# [[0100]] Currency
Show # $type->currency $tier->t1
\tClass == \"Stackable Currency\"
\tBaseType == \"Divine Orb\" \"Mirror of Kalandra\"
\tSetTextColor 255 0 0 255
\tSetBackgroundColor 255 255 255 255
\tSetBorderColor 255 0 0 255
\tSetFontSize 45
\tMinimapIcon 0 Red Star
\tPlayEffect Red
\tPlayAlertSound 6 300

# === Endgame Hide ===
Hide # $type->hidelayer $tier->normalmagicendgame
\tRarity Normal Magic
\tAreaLevel >= 65
\tDisableDropSound
";
        let f = FilterFile::parse(src);
        assert_eq!(f.blocks.len(), 2);
        assert_eq!(f.blocks[0].section, "Currency");
        assert_eq!(f.blocks[1].section, "Endgame Hide");

        let s0 = &f.blocks[0].style;
        assert_eq!(s0.text_color, Some([255, 0, 0, 255]));
        assert_eq!(s0.background_color, Some([255, 255, 255, 255]));
        assert_eq!(s0.border_color, Some([255, 0, 0, 255]));
        assert_eq!(s0.font_size, Some(45));
        assert_eq!(
            s0.minimap_icon,
            Some(MinimapIcon {
                size: 0,
                color: "Red".into(),
                shape: "Star".into()
            })
        );
        assert_eq!(
            s0.play_effect,
            Some(PlayEffect {
                color: "Red".into(),
                temp: false
            })
        );
        assert_eq!(
            s0.alert_sound,
            Some(AlertSound {
                label: "Sound 6".into(),
                volume: Some(300)
            })
        );
        assert!(f.blocks[1].style.disable_drop_sound);
        assert_eq!(f.blocks[0].preview_sample(), "Divine Orb");
        assert!(f.blocks[0].matches_query("playalertsound"));
        assert!(f.blocks[1].matches_query("arealevel"));
    }

    #[test]
    fn disabled_keys_round_trip_and_item_matcher_respects_order() {
        let src = "\
Show
\tBaseType == \"Divine Orb\"
\tSetFontSize 45

Hide
\tRarity Normal
\tItemLevel < 80

Show
\tClass == \"Rings\"
\tRarity Rare
";
        let mut f = FilterFile::parse(src);
        f.blocks[1].disabled = true;
        let keys = f.disabled_keys();
        assert_eq!(keys.len(), 1);

        let mut restored = FilterFile::parse(src);
        restored.restore_disabled(&keys);
        assert!(!restored.blocks[0].disabled);
        assert!(restored.blocks[1].disabled);
        assert!(!restored.blocks[2].disabled);

        let ring = crate::itemtext::Item {
            item_class: Some("Rings".into()),
            rarity: crate::itemtext::Rarity::Rare,
            name: "Doom Circle".into(),
            base_type: "Sapphire Ring".into(),
            item_level: Some(75),
            ..Default::default()
        };
        let matched = f.match_item(&ring);
        assert_eq!(matched.matched_index, Some(2));

        let normal_ring = crate::itemtext::Item {
            item_class: Some("Rings".into()),
            rarity: crate::itemtext::Rarity::Normal,
            name: "Sapphire Ring".into(),
            base_type: "Sapphire Ring".into(),
            item_level: Some(50),
            ..Default::default()
        };
        let skipped = f.match_item(&normal_ring);
        assert_eq!(skipped.skipped_disabled, vec![1]);
        assert_eq!(skipped.matched_index, None);
    }

    #[test]
    fn a_continue_property_keeps_scanning_past_a_matching_block() {
        // Real filters write `Continue` as a property inside the block, not as a
        // column-0 keyword. The first rule matches but must not decide the item: the
        // rule below it supplies the styling.
        let src = "\
Show
\tBaseType == \"Sapphire Ring\"
\tContinue
\tSetTextColor 255 255 0 255

Show
\tClass == \"Rings\"
\tSetTextColor 255 0 0 255

Show
\tBaseType == \"Sapphire Ring\"
";
        let f = FilterFile::parse(src);
        assert!(f.blocks[0].continue_rule);
        assert!(!f.blocks[1].continue_rule);
        let ring = crate::itemtext::Item {
            item_class: Some("Rings".into()),
            rarity: crate::itemtext::Rarity::Rare,
            name: "Doom Circle".into(),
            base_type: "Sapphire Ring".into(),
            ..Default::default()
        };
        let matched = f.match_item(&ring);
        assert_eq!(matched.matched_index, Some(1), "the styled rule wins");
        assert_eq!(matched.continued_indices, vec![0]);
        assert!(
            matched.assumed_conditions.is_empty(),
            "Continue is a property, not an unverifiable condition: {:?}",
            matched.assumed_conditions
        );
    }
}
