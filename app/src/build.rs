//! Importing Path of Building (PoE 2) build exports.
//!
//! A PoB "export code" is `base64(zlib(xml))`, URL-safe and usually without padding.
//! The XML carries everything a display-only build screen needs: class and ascendancy,
//! allocated passive node ids, socketed gems, and the item text of each equipped item.
//!
//! Item text is *the same format* the game puts on the clipboard, so each `<Item>` is
//! parsed by [`crate::itemtext`] rather than by a second, divergent parser.
//!
//! No Path of Building install, no Lua, no calculation: this reads a file format.

use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE, URL_SAFE_NO_PAD};

use crate::itemtext::{self, Item, Rarity};

/// The most XML a code may decompress to. A real build is tens of kilobytes; a code
/// claiming hundreds would be a paste error or a decompression bomb, and is refused
/// before it is materialised rather than after.
pub const MAX_DECODED_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, Clone, Default)]
pub struct Build {
    pub class: Option<String>,
    pub ascendancy: Option<String>,
    pub level: Option<u32>,
    /// Passive node ids the build allocates.
    pub nodes: Vec<u32>,
    /// `(group label, gem names)` for each enabled skill group.
    pub skills: Vec<(String, Vec<String>)>,
    pub items: Vec<Item>,
}

impl Build {
    pub fn title(&self) -> String {
        match (&self.class, &self.ascendancy) {
            (Some(class), Some(ascendancy)) if !ascendancy.is_empty() => {
                format!("{class} · {ascendancy}")
            }
            (Some(class), _) => class.clone(),
            _ => "Unknown build".to_string(),
        }
    }

    #[allow(dead_code)] // used by the parser test below; the page shows the same facts in a strip
    pub fn summary(&self) -> String {
        let mut parts = vec![self.title()];
        if let Some(level) = self.level {
            parts.push(format!("level {level}"));
        }
        parts.push(format!("{} passives", self.nodes.len()));
        parts.push(format!("{} skills", self.skills.len()));
        parts.push(format!("{} items", self.items.len()));
        parts.join(" · ")
    }

    /// The identity facts the import summary presents, as `(label, value)`.
    ///
    /// These are the fields a PoB export actually carries, so a build whose XML has
    /// no `<Build>` element reports `Unknown`/`None` rather than inventing numbers.
    pub fn identity(&self) -> Vec<(&'static str, String)> {
        vec![
            ("Class", self.class.clone().unwrap_or_else(|| "Unknown".into())),
            ("Ascendancy", self.ascendancy.clone().unwrap_or_else(|| "None".into())),
            ("Level", self.level.map_or_else(|| "—".into(), |l| l.to_string())),
            ("Passive points", self.nodes.len().to_string()),
            ("Skill groups", self.skills.len().to_string()),
            ("Items", self.items.len().to_string()),
        ]
    }

    /// The gear worth a glance in the import summary: uniques first, then the rest in
    /// export order, at most `limit` rows. Full lists stay in their own panes.
    pub fn headline_items(&self, limit: usize) -> Vec<&Item> {
        let mut out: Vec<&Item> =
            self.items.iter().filter(|item| item.rarity == Rarity::Unique).collect();
        out.extend(self.items.iter().filter(|item| item.rarity != Rarity::Unique));
        out.truncate(limit);
        out
    }
}

/// Decode a PoB export code into its XML.
///
/// Every failure path returns a sentence a user can act on: empty paste, bad base64,
/// not-zlib, oversized, not XML, or not a Path of Building export.
pub fn decode(code: &str) -> Result<String> {
    // PoB codes are pasted with newlines and may or may not be padded.
    let cleaned: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    if cleaned.is_empty() {
        bail!("the code is empty");
    }

    // Try the encodings a code can arrive in, most likely first.
    let bytes = URL_SAFE_NO_PAD
        .decode(cleaned.as_bytes())
        .or_else(|_| URL_SAFE.decode(cleaned.as_bytes()))
        .or_else(|_| STANDARD.decode(cleaned.as_bytes()))
        .context("the code is not valid base64")?;

    // Read one byte past the ceiling, so "at the limit" and "over the limit" differ
    // without ever holding an unbounded payload in memory.
    let mut out = Vec::new();
    flate2::read::ZlibDecoder::new(bytes.as_slice())
        .take(MAX_DECODED_BYTES as u64 + 1)
        .read_to_end(&mut out)
        .context("the code did not decompress (expected zlib)")?;
    if out.len() > MAX_DECODED_BYTES {
        bail!(
            "the build is too large: its code decompresses to more than {} MB",
            MAX_DECODED_BYTES / (1024 * 1024)
        );
    }
    let out = String::from_utf8(out).context("the decoded build is not valid UTF-8")?;
    if out.trim().is_empty() {
        bail!("the code decoded to nothing");
    }
    Ok(out)
}

/// Parse the XML a build code carries.
pub fn parse_xml(xml: &str) -> Result<Build> {
    let doc = roxmltree::Document::parse(xml).context("the build XML did not parse")?;
    let root = doc.root_element();
    if root.tag_name().name() != "PathOfBuilding" {
        bail!(
            "the XML is not a Path of Building export: its root is <{}>, expected <PathOfBuilding>",
            root.tag_name().name()
        );
    }
    let mut build = Build::default();

    for node in doc.descendants() {
        match node.tag_name().name() {
            "Build" => {
                build.class = attr(&node, "className");
                build.ascendancy = attr(&node, "ascendClassName");
                build.level = attr(&node, "level").and_then(|l| l.parse().ok());
            }
            "Spec" => {
                // Node lists can be long and comma separated.
                if build.nodes.is_empty() {
                    if let Some(nodes) = attr(&node, "nodes") {
                        build.nodes = nodes
                            .split(',')
                            .filter_map(|id| id.trim().parse::<u32>().ok())
                            .collect();
                    }
                }
            }
            "Skill" => {
                let enabled = attr(&node, "enabled").as_deref() != Some("false");
                if !enabled {
                    continue;
                }
                let label = attr(&node, "label").unwrap_or_default();
                let gems: Vec<String> = node
                    .children()
                    .filter(|c| c.is_element() && c.tag_name().name() == "Gem")
                    .filter(|c| attr(c, "enabled").as_deref() != Some("false"))
                    .filter_map(|c| attr(&c, "nameSpec").or_else(|| attr(&c, "skillId")))
                    .collect();
                if !gems.is_empty() {
                    build.skills.push((label, gems));
                }
            }
            "Item" => {
                // The element's text is an item dump in the game's own format.
                let text = node.text().unwrap_or_default();
                if let Some(item) = itemtext::parse(text) {
                    build.items.push(item);
                }
            }
            _ => {}
        }
    }

    if build.nodes.is_empty()
        && build.skills.is_empty()
        && build.items.is_empty()
        && build.class.is_none()
    {
        bail!("the XML does not look like a Path of Building export");
    }
    Ok(build)
}

/// Decode and parse in one step.
pub fn import(code: &str) -> Result<Build> {
    parse_xml(&decode(code)?)
}

/// Maximum GGG build file size accepted by the installer (16 MiB).
pub const MAX_GGG_BUILD_BYTES: u64 = 16 * 1024 * 1024;

/// PoE2's in-game Build Planner folder (`Documents\My Games\Path of Exile 2\Builds`).
pub fn ggg_builds_folder() -> Option<PathBuf> {
    crate::filter::game_folder().map(|folder| folder.join("Builds"))
}

/// Trim whitespace and matching surrounding quotes (Explorer "Copy as path" adds them).
pub fn strip_quotes(raw: &str) -> &str {
    let trimmed = raw.trim();
    if trimmed.len() >= 2
        && ((trimmed.starts_with('"') && trimmed.ends_with('"'))
            || (trimmed.starts_with('\'') && trimmed.ends_with('\'')))
    {
        &trimmed[1..trimmed.len() - 1]
    } else {
        trimmed
    }
}

/// Validate and copy a `.build`, `.json`, or `.zip` build-planner file into `dest_dir`.
pub fn install_ggg_build_to(source: &Path, dest_dir: &Path) -> Result<PathBuf> {
    if !source.is_file() {
        bail!("file not found: {}", source.display());
    }
    let ext = source
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if !matches!(ext.as_str(), "build" | "json" | "zip") {
        bail!("expected a .build, .json, or .zip file (got .{ext})");
    }
    let meta = std::fs::metadata(source).with_context(|| format!("stat {}", source.display()))?;
    if meta.len() == 0 {
        bail!("the build file is empty");
    }
    if meta.len() > MAX_GGG_BUILD_BYTES {
        bail!("the build file exceeds 16 MB");
    }
    let file_name = source
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty() && !n.contains('/') && !n.contains('\\') && *n != "." && *n != "..")
        .context("invalid file name")?;

    std::fs::create_dir_all(dest_dir)
        .with_context(|| format!("create {}", dest_dir.display()))?;
    let dest = dest_dir.join(file_name);
    let bytes = std::fs::read(source).with_context(|| format!("read {}", source.display()))?;
    let tmp = dest.with_extension(format!("{ext}.tmp"));
    std::fs::write(&tmp, &bytes).with_context(|| format!("write {}", tmp.display()))?;
    // `rename` already replaces an existing destination on Windows, and deleting it
    // first would leave no installed build at all if the rename then failed.
    if let Err(err) = std::fs::rename(&tmp, &dest) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err).with_context(|| format!("install {}", dest.display()));
    }
    Ok(dest)
}

/// Install a compatible `.build` file into the detected PoE2 `Builds` directory.
pub fn install_ggg_build(source: &Path) -> Result<PathBuf> {
    let dir = ggg_builds_folder()
        .context("Path of Exile 2 folder was not found under Documents\\My Games")?;
    install_ggg_build_to(source, &dir)
}

/// List installed `.build` / `.json` / `.zip` filenames in `dir`.
pub fn list_ggg_builds(dir: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if !path.is_file() {
                return None;
            }
            let ext = path.extension()?.to_str()?.to_ascii_lowercase();
            if !matches!(ext.as_str(), "build" | "json" | "zip") {
                return None;
            }
            path.file_name()?.to_str().map(str::to_string)
        })
        .collect();
    names.sort_by_key(|a| a.to_ascii_lowercase());
    names
}

fn normalize_class(raw: &str) -> String {
    let lower = raw.trim().to_ascii_lowercase();
    lower.strip_suffix('s').unwrap_or(&lower).to_string()
}

/// Find the best matching equipped item in this build for `candidate`.
pub fn matching_equipped<'a>(items: &'a [Item], candidate: &Item) -> Option<&'a Item> {
    if let Some(cls) = candidate.item_class.as_deref() {
        let target = normalize_class(cls);
        if let Some(found) = items.iter().find(|item| {
            item.item_class
                .as_deref()
                .is_some_and(|c| normalize_class(c) == target)
        }) {
            return Some(found);
        }
    }
    let cand_base = candidate.base_type.trim().to_ascii_lowercase();
    if !cand_base.is_empty() {
        if let Some(found) = items
            .iter()
            .find(|item| item.base_type.trim().to_ascii_lowercase() == cand_base)
        {
            return Some(found);
        }
        // Fallback: match trailing slot keyword (Ring, Amulet, Belt, Boots, Gloves, Helmet, Body Armour, Quiver, Shield, Bow, Staff, Wand).
        if let Some(keyword) = cand_base.split_whitespace().last() {
            if keyword.len() >= 3 {
                return items.iter().find(|item| {
                    item.base_type
                        .to_ascii_lowercase()
                        .split_whitespace()
                        .last()
                        == Some(keyword)
                });
            }
        }
    }
    None
}

impl Build {
    pub fn matching_equipped(&self, candidate: &Item) -> Option<&Item> {
        matching_equipped(&self.items, candidate)
    }
}

fn attr(node: &roxmltree::Node<'_, '_>, name: &str) -> Option<String> {
    node.attribute(name).map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A real export code, produced by zlib+base64 of a sample build XML.
    const CODE: &str = include_str!("../tests/fixtures/pob-code.txt");
    const XML: &str = include_str!("../tests/fixtures/pob-xml.txt");

    /// Lines with trailing carriage returns stripped, so the tests do not care which
    /// line endings the fixture was checked out with.
    fn lines_of(text: &str) -> Vec<&str> {
        text.trim().lines().map(str::trim_end).collect()
    }

    #[test]
    fn a_real_code_decodes_to_its_xml() {
        let decoded = decode(CODE).expect("fixture code decodes");
        assert!(decoded.contains("<PathOfBuilding>"), "got {} bytes", decoded.len());
        assert_eq!(lines_of(&decoded), lines_of(XML), "round-trips to the exact XML");
    }

    #[test]
    fn the_build_header_is_read() {
        let build = parse_xml(XML).expect("fixture parses");
        assert_eq!(build.class.as_deref(), Some("Ranger"));
        assert_eq!(build.ascendancy.as_deref(), Some("Deadeye"));
        assert_eq!(build.level, Some(87));
        assert_eq!(build.title(), "Ranger · Deadeye");
    }

    #[test]
    fn passive_allocations_are_parsed() {
        let build = parse_xml(XML).unwrap();
        assert_eq!(build.nodes, vec![1234, 5678, 9012, 3456, 7890, 2468, 1357]);
    }

    #[test]
    fn enabled_skills_are_kept_and_disabled_ones_dropped() {
        let build = parse_xml(XML).unwrap();
        assert_eq!(build.skills.len(), 2, "the disabled group is skipped");
        assert_eq!(build.skills[0].0, "Lightning Arrow");
        assert_eq!(build.skills[0].1, vec!["Lightning Arrow", "Added Lightning Damage"]);
        assert!(
            build.skills.iter().all(|(_, gems)| !gems.iter().any(|g| g == "Should Not Appear"))
        );
    }

    #[test]
    fn items_are_parsed_with_the_clipboard_parser() {
        let build = parse_xml(XML).unwrap();
        assert_eq!(build.items.len(), 2);
        assert_eq!(build.items[0].base_type, "Sapphire Ring");
        assert_eq!(build.items[0].item_level, Some(80));
        assert!(build.items[0].flags.contains(&"Corrupted".to_string()));
        assert_eq!(build.items[1].name, "Andvarius");
    }

    #[test]
    fn the_summary_describes_the_build() {
        let build = parse_xml(XML).unwrap();
        let summary = build.summary();
        assert!(summary.contains("Ranger · Deadeye"));
        assert!(summary.contains("level 87"));
        assert!(summary.contains("7 passives"));
        assert!(summary.contains("2 items"));
    }

    #[test]
    fn whitespace_and_newlines_in_a_pasted_code_are_ignored() {
        let with_newlines = format!("\n  {} \n", CODE.trim());
        assert_eq!(lines_of(&decode(&with_newlines).unwrap()), lines_of(XML));
    }

    /// zlib+base64 of arbitrary text: the outer layers of any PoB code.
    fn code_for(text: &str) -> String {
        use std::io::Write as _;
        let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        encoder.write_all(text.as_bytes()).expect("compress the payload");
        STANDARD.encode(encoder.finish().expect("finish the zlib stream"))
    }

    /// The full context chain, which is exactly what the page puts on its status line.
    fn message<T: std::fmt::Debug>(result: Result<T>) -> String {
        match result {
            Ok(value) => panic!("expected an error, got {value:?}"),
            Err(error) => format!("{error:#}"),
        }
    }

    #[test]
    fn an_empty_code_is_rejected() {
        let error = message(import(""));
        assert!(error.contains("empty"), "{error}");
    }

    #[test]
    fn a_whitespace_only_code_is_rejected() {
        let error = message(import("  \n\t\r\n "));
        assert!(error.contains("empty"), "{error}");
    }

    #[test]
    fn a_code_that_is_not_base64_is_rejected() {
        let error = message(import("definitely not a code ***"));
        assert!(error.contains("not valid base64"), "{error}");
    }

    #[test]
    fn base64_that_is_not_zlib_is_rejected() {
        // "hello world", base64-encoded: valid base64, not a zlib stream.
        let error = message(import("aGVsbG8gd29ybGQ="));
        assert!(error.contains("zlib"), "{error}");
    }

    #[test]
    fn zlib_that_is_not_xml_is_rejected() {
        let code = code_for("this is not xml at all");
        let error = message(import(&code));
        assert!(error.contains("did not parse"), "{error}");
    }

    #[test]
    fn xml_without_a_pathofbuilding_root_is_rejected() {
        let code = code_for("<Foo><Bar/></Foo>");
        let error = message(import(&code));
        assert!(error.contains("PathOfBuilding"), "{error}");
    }

    #[test]
    fn an_oversized_payload_is_rejected_with_a_clear_limit() {
        // Compresses to a few kilobytes, but would inflate past the ceiling.
        let code = code_for(&"a".repeat(MAX_DECODED_BYTES + 1));
        let error = message(import(&code));
        assert!(error.contains("too large"), "{error}");
        assert!(error.contains("8 MB"), "{error}");
    }

    #[test]
    fn a_real_fixture_code_imports() {
        let build = import(CODE).expect("fixture code imports");
        assert_eq!(build.class.as_deref(), Some("Ranger"));
        assert_eq!(build.ascendancy.as_deref(), Some("Deadeye"));
        assert_eq!(build.level, Some(87));
        assert_eq!(build.nodes.len(), 7);
        assert_eq!(build.items.len(), 2);
    }

    #[test]
    fn the_identity_lists_the_exported_header_and_counts() {
        let build = parse_xml(XML).unwrap();
        let identity = build.identity();
        let value = |label: &str| {
            identity.iter().find(|(name, _)| *name == label).map(|(_, value)| value.as_str())
        };
        assert_eq!(value("Class"), Some("Ranger"));
        assert_eq!(value("Ascendancy"), Some("Deadeye"));
        assert_eq!(value("Level"), Some("87"));
        assert_eq!(value("Passive points"), Some("7"));
        assert_eq!(value("Skill groups"), Some("2"));
        assert_eq!(value("Items"), Some("2"));
    }

    #[test]
    fn the_headline_items_put_uniques_first() {
        let build = parse_xml(XML).unwrap();
        let items = build.headline_items(1);
        assert_eq!(items.len(), 1, "the limit is honoured");
        assert_eq!(items[0].rarity, Rarity::Unique);
        assert_eq!(items[0].name, "Andvarius");
    }

    #[test]
    fn ggg_build_install_validates_and_copies() {
        let root = std::env::temp_dir().join(format!("poe2-ggg-build-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let src_dir = root.join("src");
        let dst_dir = root.join("Builds");
        std::fs::create_dir_all(&src_dir).unwrap();

        let bad_ext = src_dir.join("notes.txt");
        std::fs::write(&bad_ext, "hello").unwrap();
        assert!(install_ggg_build_to(&bad_ext, &dst_dir).is_err());

        let missing = src_dir.join("missing.build");
        assert!(install_ggg_build_to(&missing, &dst_dir).is_err());

        let good = src_dir.join("deadeye.build");
        std::fs::write(&good, r#"{"name":"Deadeye"}"#).unwrap();
        let installed = install_ggg_build_to(&good, &dst_dir).expect("installs .build");
        assert!(installed.is_file());
        assert_eq!(list_ggg_builds(&dst_dir), vec!["deadeye.build".to_string()]);
        assert_eq!(strip_quotes("  \"C:\\foo\\bar.build\" "), "C:\\foo\\bar.build");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn matching_equipped_normalises_singular_and_plural_item_classes() {
        let build = parse_xml(XML).unwrap();
        let candidate = Item {
            item_class: Some("Ring".into()),
            base_type: "Breach Ring".into(),
            ..Default::default()
        };
        let found = build.matching_equipped(&candidate).expect("finds Sapphire Ring");
        assert_eq!(found.base_type, "Sapphire Ring");
    }
}
