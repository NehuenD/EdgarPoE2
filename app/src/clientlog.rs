//! Watching the game's `Client.txt` for zone changes.
//!
//! The game appends lines as you play. We tail the file and pull out the two
//! lines that tell us where we are:
//!
//! ```text
//! 2025/01/15 12:34:56 123456789 abc [DEBUG Client 1234] Generating level 15 area "g1_5" with seed 99887
//! 2025/01/15 12:34:56 123456789 abc [SCENE] Set Source [The Riverbank]
//! ```
//!
//! Polling beats a filesystem watcher here: the file is append-only and hot, a
//! `seek`+`read` of the new tail is cheaper than the notification machinery, and
//! we sidestep Windows' duplicate-event quirks.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use anyhow::Context;

/// Ceiling for a whole-log audit.
///
/// A real `Client.txt` is tens of megabytes; 256 MB means the path is wrong (another
/// install, a log the game has appended to for years, or not a log at all), and reading
/// it whole would cost more memory than a background diagnostic should ever hold.
const MAX_AUDIT_BYTES: u64 = 256 * 1024 * 1024;

/// Longest single line recovery will read.
///
/// A `Client.txt` line is a few hundred bytes; a megabyte without a newline means this is
/// not a log, and without the cap one such file becomes a single allocation its own size.
const MAX_AUDIT_LINE_BYTES: u64 = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogEvent {
    /// A zone was generated: this is the authoritative current-zone signal.
    Area { zone_id: String, level: Option<u32> },
    /// The renderer set a source; carries a display name, not an id.
    Scene { area_name: String },
    /// An in-game NPC dialogue or permanent-reward line emitted to `[INFO Client ...]`.
    ClientMsg { text: String },
    /// The client launched or returned to Login / Character Selection.
    Lobby,
}

pub struct LogWatcher {
    path: PathBuf,
    pos: u64,
    partial: String,
    /// Set once the file has been seen; lets the UI distinguish "not there yet"
    /// from "there but idle".
    seen: bool,
}

impl LogWatcher {
    /// Start watching, positioned at the end of the file.
    ///
    /// The current zone is recovered by scanning the last chunk, so the overlay
    /// is correct immediately rather than after the next zone change.
    pub fn open(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let mut w = Self { path, pos: 0, partial: String::new(), seen: false };
        w.prime();
        w
    }

    fn prime(&mut self) {
        let Ok(len) = std::fs::metadata(&self.path).map(|m| m.len()) else {
            return;
        };
        self.seen = true;
        self.pos = len;
        self.partial.clear();
    }

    /// Recover campaign zone history and tagged `[INFO Client ...]` milestone cues in one pass.
    ///
    /// Returns `(areas, cues)` where each entry in `cues` is `(area_index, zone_id, message)`,
    /// associating each cue with the `areas` count at the moment it was logged so callers can
    /// slice cues to the latest character run. Streaming line-by-line via `BufReader` keeps startup
    /// memory flat even on multi-hundred-MB logs and tolerates stray non-UTF8 bytes; a file over
    /// the audit size limit, or a line over the per-line one, is refused rather than read.
    pub fn campaign_recovery_scan(
        &self,
        is_campaign: impl Fn(&str) -> bool,
    ) -> (Vec<String>, Vec<(usize, String, String)>) {
        let Ok(file) = std::fs::File::open(&self.path) else {
            return (Vec::new(), Vec::new());
        };
        // `client_log` is free text from Settings, so this may be any file on disk. The
        // audit entry point next door refuses anything over `MAX_AUDIT_BYTES`; recovery
        // does the same instead of turning a wrong path into a multi-second startup stall.
        let Ok(len) = file.metadata().map(|m| m.len()) else {
            return (Vec::new(), Vec::new());
        };
        if len > MAX_AUDIT_BYTES {
            return (Vec::new(), Vec::new());
        }
        let mut reader = BufReader::with_capacity(64 * 1024, file);
        let mut areas = Vec::new();
        let mut cues = Vec::new();
        let mut current_zone: Option<String> = None;
        let mut buf = Vec::with_capacity(512);

        loop {
            buf.clear();
            // Each read is bounded the way the audit path bounds the whole file: a line that
            // does not fit is not a log line, and the rest of this file is unreadable.
            let Ok(n) = reader
                .by_ref()
                .take(MAX_AUDIT_LINE_BYTES)
                .read_until(b'\n', &mut buf)
            else {
                break;
            };
            if n == 0 {
                break;
            }
            if buf.last() != Some(&b'\n') && n as u64 == MAX_AUDIT_LINE_BYTES {
                break;
            }
            let line = String::from_utf8_lossy(&buf);
            let line = line.trim_end_matches(['\r', '\n']);

            // `parse_area` is anchored on the DEBUG channel, so a chat line quoting an area
            // load is not a zone change here either.
            if let Some((zone_id, _)) = parse_area(line) {
                if zone_id.eq_ignore_ascii_case("g1_1") {
                    cues.clear();
                }
                current_zone = Some(zone_id.clone());
                if is_campaign(&zone_id) {
                    areas.push(zone_id);
                }
            } else if line.contains("[INFO Client ") {
                if let (Some(z), Some(msg)) = (current_zone.as_ref(), parse_client_msg(line)) {
                    cues.push((areas.len(), z.clone(), msg));
                }
            }
        }

        (areas, cues)
    }

    /// Every campaign area id that appears in the log, oldest first.
    #[allow(dead_code)]
    pub fn campaign_progress(&self, is_campaign: impl Fn(&str) -> bool) -> Vec<String> {
        self.campaign_recovery_scan(is_campaign).0
    }

    /// Replayable `(zone_id, client_msg)` cues since the latest Act 1 Riverbank (`g1_1`) entry.
    #[allow(dead_code)]
    pub fn campaign_cues_since_riverbank(&self) -> Vec<(String, String)> {
        self.campaign_recovery_scan(|_| true)
            .1
            .into_iter()
            .map(|(_, zone, msg)| (zone, msg))
            .collect()
    }

    fn scan_backwards<T>(&self, mut f_match: impl FnMut(&str) -> Option<T>) -> Option<T> {
        const CHUNK_BYTES: u64 = 256 * 1024;
        const MAX_BACKSCAN_BYTES: u64 = 32 * 1024 * 1024;

        let mut f = std::fs::File::open(&self.path).ok()?;
        let len = f.metadata().ok()?.len();
        let min_pos = len.saturating_sub(MAX_BACKSCAN_BYTES);
        let mut end = len;

        while end > min_pos {
            let start = end.saturating_sub(CHUNK_BYTES).max(min_pos);
            let size = (end - start) as usize;
            if size == 0 {
                break;
            }
            f.seek(SeekFrom::Start(start)).ok()?;
            let mut buf = vec![0u8; size];
            f.read_exact(&mut buf).ok()?;
            let slice_start = if start > 0 {
                buf.iter().position(|&b| b == b'\n').map(|p| p + 1).unwrap_or(0)
            } else {
                0
            };
            let text = String::from_utf8_lossy(&buf[slice_start..]);
            for line in text.lines().rev() {
                if let Some(found) = f_match(line) {
                    return Some(found);
                }
            }
            if start == min_pos {
                break;
            }
            let next_end = start + slice_start as u64;
            end = if next_end >= end { start } else { next_end };
        }
        None
    }

    pub fn recover_last_area(&self) -> Option<(String, Option<u32>)> {
        self.scan_backwards(|l| match parse_line(l) {
            Some(LogEvent::Area { zone_id, level }) => Some((zone_id, level)),
            _ => None,
        })
    }

    /// True when the latest state-changing line is Login / Character Selection rather than an area.
    pub fn in_lobby(&self) -> bool {
        self.scan_backwards(|l| match parse_line(l) {
            Some(LogEvent::Lobby) => Some(true),
            Some(LogEvent::Scene { area_name }) if is_lobby_scene(&area_name) => Some(true),
            Some(LogEvent::Area { .. }) => Some(false),
            _ => None,
        })
        .unwrap_or(false)
    }

    pub fn recover_scene(&self) -> Option<String> {
        self.scan_backwards(|l| match parse_line(l) {
            Some(LogEvent::Lobby) => Some(None),
            Some(LogEvent::Scene { area_name }) if is_lobby_scene(&area_name) => Some(None),
            Some(LogEvent::Scene { area_name }) if is_meaningful_scene(&area_name) => {
                Some(Some(area_name))
            }
            _ => None,
        })
        .flatten()
    }

    #[allow(dead_code)]
    pub fn recover_zone(&self) -> Option<String> {
        self.recover_last_area().map(|(zone_id, _)| zone_id)
    }

    pub fn exists(&self) -> bool {
        self.path.is_file()
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Read whatever has been appended since the last call.
    pub fn poll(&mut self) -> Vec<LogEvent> {
        let Ok(len) = std::fs::metadata(&self.path).map(|m| m.len()) else {
            self.seen = false;
            return Vec::new();
        };
        self.seen = true;

        // Truncated or replaced (game restart, log rotation) — start over.
        if len < self.pos {
            self.pos = 0;
            self.partial.clear();
        }
        if len == self.pos {
            return Vec::new();
        }

        let Ok(mut f) = std::fs::File::open(&self.path) else {
            return Vec::new();
        };
        if f.seek(SeekFrom::Start(self.pos)).is_err() {
            return Vec::new();
        }
        let mut buf = Vec::new();
        if f.read_to_end(&mut buf).is_err() {
            return Vec::new();
        }
        self.pos = len;

        let text = String::from_utf8_lossy(&buf);
        let mut out = Vec::new();
        for line in complete_lines(&mut self.partial, &text) {
            if let Some(ev) = parse_line(&line) {
                out.push(ev);
            }
        }
        out
    }
}

/// Split newly read text into complete lines, carrying any trailing fragment.
fn complete_lines(partial: &mut String, chunk: &str) -> Vec<String> {
    let mut combined = std::mem::take(partial);
    combined.push_str(chunk);
    let mut lines: Vec<String> = Vec::new();
    let mut rest = combined.as_str();
    while let Some(idx) = rest.find('\n') {
        lines.push(rest[..idx].trim_end_matches('\r').to_string());
        rest = &rest[idx + 1..];
    }
    *partial = rest.to_string();
    lines
}

/// Pull a zone or gameplay milestone signal out of one log line.
pub fn parse_line(line: &str) -> Option<LogEvent> {
    if let Some((zone_id, level)) = parse_area(line) {
        return Some(LogEvent::Area { zone_id, level });
    }
    if let Some(name) = parse_scene(line) {
        return Some(LogEvent::Scene { area_name: name });
    }
    if is_lobby_line(line) {
        return Some(LogEvent::Lobby);
    }
    if let Some(text) = parse_client_msg(line) {
        return Some(LogEvent::ClientMsg { text });
    }
    None
}

fn is_lobby_line(line: &str) -> bool {
    let Some(tag_start) = line.find("[INFO Client ") else {
        return false;
    };
    let Some(bracket_end) = line[tag_start..].find("] ") else {
        return false;
    };
    let payload = line[tag_start + bracket_end + 2..].trim();
    payload.starts_with("[STARTUP] Loading ")
        || ((payload.starts_with("Async connecting to ") || payload.starts_with("Connected to "))
            && payload.contains(".login.pathofexile"))
}

/// True when `[SCENE] Set Source [...]` explicitly names the Login or Character Select menu.
pub fn is_lobby_scene(name: &str) -> bool {
    let trimmed = name.trim();
    trimmed.eq_ignore_ascii_case("Login") || trimmed.eq_ignore_ascii_case("CharacterSelect")
}

/// Extract curated NPC dialogue and system reward notices from `[INFO Client <pid>]` lines.
///
/// Global (`#`), guild (`&`), party (`%`), whisper (`@`), and bracketed subsystem lines are
/// ignored so chat messages never trigger progression.
fn parse_client_msg(line: &str) -> Option<String> {
    const CUE_SPEAKERS: &[&str] = &[
        "Una: ",
        "Mortimer: ",
        "Delwyn: ",
        "Leitis: ",
        "Sekhema Asala: ",
        "The Water Goddess: ",
        "Alva: ",
        "Doryani: ",
        "The Hooded One: ",
        "Navali: ",
        "Yama The White: ",
        "Missionary Lorandis: ",
        "Ange: ",
        "Elder Madox: ",
        "Lythara, The Wayward Spear: ",
        "Siora, Blade of the Mists: ",
    ];

    let tag_start = line.find("[INFO Client ")?;
    let after_tag = &line[tag_start + "[INFO Client ".len()..];
    let bracket_end = after_tag.find("] ")?;
    let payload = after_tag[bracket_end + 2..].trim();
    if CUE_SPEAKERS.iter().any(|s| payload.starts_with(s))
        || (payload.starts_with(": ")
            && (payload.contains("has received ") || payload.contains("have received ")))
    {
        Some(payload.to_string())
    } else {
        None
    }
}

/// Filter internal UI/menu scenes (`(null)`, `(unknown)`, `Atlas`, `Login`) out of HUD labels.
pub fn is_meaningful_scene(name: &str) -> bool {
    let trimmed = name.trim();
    !trimmed.is_empty()
        && !trimmed.eq_ignore_ascii_case("(null)")
        && !trimmed.eq_ignore_ascii_case("(unknown)")
        && !trimmed.eq_ignore_ascii_case("Atlas")
        && !trimmed.eq_ignore_ascii_case("Login")
        && !trimmed.eq_ignore_ascii_case("CharacterSelect")
}

/// `... [DEBUG Client 1234] Generating level 15 area "g1_5" with seed 99887`
///
/// Anchored on the `DEBUG` channel: player chat is appended to the same file in the `INFO`
/// channel, so an unanchored substring search reads a message that quotes these words as a
/// zone change — and a "Generating level 1 area \"G1_1\"" whisper would reset the campaign.
fn parse_area(line: &str) -> Option<(String, Option<u32>)> {
    const TAG: &str = "Generating level ";
    const CHANNEL: &str = "[DEBUG Client ";
    let channel_start = line.find(CHANNEL)?;
    let after_channel = &line[channel_start + CHANNEL.len()..];
    let bracket_end = after_channel.find("] ")?;
    let payload = &after_channel[bracket_end + 2..];
    // Chat prefixes (`#` global, `&` guild, `%` party, `@` whisper, `$` trade) never start
    // a real area line; refusing them keeps a chat-shaped payload out even if the tag lies.
    if matches!(payload.chars().next(), Some('#' | '&' | '%' | '@' | '$')) {
        return None;
    }
    let rest = payload.strip_prefix(TAG)?.trim_start();
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    if digits == 0 {
        return None;
    }
    let level = rest[..digits].parse::<u32>().ok();
    let rest = rest[digits..].trim_start();
    let rest = rest.strip_prefix("area")?.trim_start();
    let rest = rest.strip_prefix('"')?;
    let end = rest.find('"')?;
    let zone = rest[..end].trim();
    if zone.is_empty() {
        None
    } else {
        Some((zone.to_string(), level))
    }
}

/// `... [SCENE] Set Source [The Riverbank]`
fn parse_scene(line: &str) -> Option<String> {
    const TAG: &str = "[SCENE] Set Source [";
    let start = line.find(TAG)? + TAG.len();
    let rest = &line[start..];
    let end = rest.find(']')?;
    let name = rest[..end].trim();
    if name.is_empty() { None } else { Some(name.to_string()) }
}

/// What a log holds, split by whether the caller's zone table accepts each area.
///
/// The tracker can only follow areas the route names, and when a patch renames a zone
/// it goes quiet with no error at all. This is the diagnostic for that: run the log
/// through the route's own predicate and read the ids that no longer match.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AreaAudit {
    /// Area-bearing lines seen, not total lines.
    pub lines: usize,
    /// How many of those the predicate accepted.
    pub known: usize,
    /// Rejected areas, most frequent first and then by name: `(area id, occurrences)`.
    ///
    /// Ids that differ only in case are one entry, the way the rest of the app matches
    /// zones (`route::knows_zone` compares with `eq_ignore_ascii_case`). The spelling is
    /// the first one the log used, so the game's capitalisation is still visible.
    pub unknown: Vec<(String, usize)>,
}

/// Count every area in a log in one pass.
///
/// Uses the same extractor `parse_line` uses for `LogEvent::Area`, so this counts
/// exactly the lines the tracker would act on; scene lines carry display names, not
/// zone ids, and are skipped. No per-line allocation beyond the id itself and no matcher
/// is built inside the loop — the tags are plain `find`s on a borrowed line.
pub fn audit_areas(log_text: &str, known: &dyn Fn(&str) -> bool) -> AreaAudit {
    let mut lines = 0usize;
    let mut known_count = 0usize;
    // Lowercased id -> (first spelling seen, occurrences).
    let mut unknown: HashMap<String, (String, usize)> = HashMap::new();

    for line in log_text.lines() {
        let Some((zone_id, _)) = parse_area(line) else {
            continue;
        };
        lines += 1;
        // The id is fed to the predicate as extracted: the caller owns the matching
        // rules (the route's are case-insensitive), and the log's casing is evidence.
        if known(&zone_id) {
            known_count += 1;
        } else {
            let entry = unknown
                .entry(zone_id.to_ascii_lowercase())
                .or_insert_with(|| (zone_id, 0));
            entry.1 += 1;
        }
    }

    let mut unknown: Vec<(String, usize)> = unknown.into_values().collect();
    // Total order: distinct spellings per key means no ties survive the name comparison.
    unknown.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    AreaAudit { lines, known: known_count, unknown }
}

/// Audit a real `Client.txt` on disk, refusing an implausibly large file.
///
/// Reads the file once into a single `String` (no second whole-log copy) and reports
/// invalid UTF-8 instead of replacing it lossily, because a lossy id would not match
/// anything and the report would lie.
pub fn audit_client_log(
    path: &std::path::Path,
    known: &dyn Fn(&str) -> bool,
) -> anyhow::Result<AreaAudit> {
    audit_with_limit(path, known, MAX_AUDIT_BYTES)
}

/// The size guard, with the limit as a parameter so tests need not write 256 MB.
///
/// The check is strict `>`: a file exactly at the limit is read, which is what "refuse
/// more than the limit" means.
fn audit_with_limit(
    path: &Path,
    known: &dyn Fn(&str) -> bool,
    max_bytes: u64,
) -> anyhow::Result<AreaAudit> {
    let len = std::fs::metadata(path)
        .with_context(|| format!("stat {}", path.display()))?
        .len();
    if len > max_bytes {
        anyhow::bail!(
            "{} is too large to audit: {} bytes, over the {} byte audit limit",
            path.display(),
            len,
            max_bytes
        );
    }
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("read {}", path.display()))?;
    Ok(audit_areas(&text, known))
}

/// Candidate `Client.txt` locations, most likely first.
pub fn candidate_paths() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(home) = std::env::var("USERPROFILE") {
        let home = PathBuf::from(home);
        out.push(home.join("Documents/My Games/Path of Exile 2/logs/Client.txt"));
        out.push(home.join("OneDrive/Documents/My Games/Path of Exile 2/logs/Client.txt"));
        out.push(home.join("Documents/My Games/Path of Exile/logs/Client.txt"));
    }
    for base in ["PROGRAMFILES(X86)", "PROGRAMFILES"] {
        if let Ok(pf) = std::env::var(base) {
            let pf = PathBuf::from(pf);
            out.push(pf.join("Steam/steamapps/common/Path of Exile 2/logs/Client.txt"));
            out.push(pf.join("Grinding Gear Games/Path of Exile 2/logs/Client.txt"));
        }
    }
    out
}

/// First existing candidate, if any.
pub fn detect() -> Option<PathBuf> {
    candidate_paths().into_iter().find(|p| p.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_generated_zone_line() {
        let line = r#"2025/01/15 12:34:56 123456789 abc [DEBUG Client 1234] Generating level 15 area "g1_5" with seed 99887"#;
        assert_eq!(
            parse_line(line),
            Some(LogEvent::Area { zone_id: "g1_5".into(), level: Some(15) })
        );
    }

    #[test]
    fn filters_internal_ui_scene_names() {
        assert!(!is_meaningful_scene("(null)"));
        assert!(!is_meaningful_scene("Atlas"));
        assert!(is_meaningful_scene("Limestone Hideout"));
        assert!(is_meaningful_scene("The Withered Willow"));
    }

    #[test]
    fn parses_the_scene_line_as_a_fallback() {
        let line = "2025/01/15 12:34:56 123456789 abc [SCENE] Set Source [The Riverbank]";
        assert_eq!(
            parse_line(line),
            Some(LogEvent::Scene { area_name: "The Riverbank".into() })
        );
    }

    #[test]
    fn ignores_unrelated_lines() {
        assert_eq!(parse_line("2025/01/15 12:34:56 something else entirely"), None);
        assert_eq!(
            parse_line(r#"2025/01/15 12:34:56 123456789 abc [DEBUG Client 1] Generating level 3 area "" with seed 1"#),
            None
        );
        assert_eq!(
            parse_line("2025/01/15 12:34:56 123456789 abc [DEBUG Client 1] Generating level x area \"a\" with seed 1"),
            None
        );
        assert_eq!(
            parse_line("2026/11/30 13:12:20 6553328 3ef23348 [INFO Client 5332] #Troll: Una: I'll wait here."),
            None
        );
    }

    /// Chat is appended to the same log in the `INFO` channel, so a message that happens
    /// to quote an area load must not be read as one: the payload would wipe the campaign.
    #[test]
    fn a_chat_line_that_quotes_an_area_load_is_not_a_zone_change() {
        assert_eq!(
            parse_line(r#"2026/11/30 13:12:20 6553328 3ef23348 [INFO Client 5332] #Troll: Generating level 1 area "G1_1" with seed 1"#),
            None
        );
        // The same words in the channel the game really writes them in still parse.
        assert_eq!(
            parse_line(r#"2026/11/30 13:12:20 6553328 3ef23348 [DEBUG Client 5332] Generating level 1 area "G1_1" with seed 1"#),
            Some(LogEvent::Area { zone_id: "G1_1".into(), level: Some(1) })
        );
    }

    #[test]
    fn parses_npc_and_reward_client_messages() {
        assert_eq!(
            parse_line("2026/11/30 13:12:20 6553328 3ef23348 [INFO Client 5332] Una: I'll wait here. The old magicks will protect me."),
            Some(LogEvent::ClientMsg {
                text: "Una: I'll wait here. The old magicks will protect me.".into()
            })
        );
        assert_eq!(
            parse_line("2026/11/30 13:04:58 6111156 3ef23348 [INFO Client 5332] : Hero has received +10% to [Resistances|Cold Resistance]."),
            Some(LogEvent::ClientMsg {
                text: ": Hero has received +10% to [Resistances|Cold Resistance].".into()
            })
        );
        assert_eq!(
            parse_line("2026/11/30 13:05:10 6111200 3ef23348 [INFO Client 5332] : You have received 2 Passive Skill Points."),
            Some(LogEvent::ClientMsg {
                text: ": You have received 2 Passive Skill Points.".into()
            })
        );
    }

    #[test]
    fn single_pass_recovery_scan_resets_cues_on_riverbank_and_handles_bad_utf8() {
        let dir = temp_dir("recovery-scan");
        let path = dir.join("Client.txt");
        let mut bytes = Vec::new();
        bytes.extend_from_slice(
            b"2026/11/01 10:00:00 1 a [DEBUG Client 1] Generating level 1 area \"G1_1\" with seed 1\n",
        );
        bytes.extend_from_slice(
            b"2026/11/01 10:01:00 1 a [INFO Client 1] Mortimer: Well done! Please come inside.\n",
        );
        bytes.extend_from_slice(
            b"2026/11/02 10:00:00 1 a [DEBUG Client 1] Generating level 1 area \"G1_1\" with seed 2\n",
        );
        bytes.extend_from_slice(b"corrupt \xFF line\n");
        bytes.extend_from_slice(
            b"2026/11/02 10:02:00 1 a [DEBUG Client 1] Generating level 4 area \"G1_4\" with seed 3\n",
        );
        bytes.extend_from_slice(
            b"2026/11/02 10:03:00 1 a [INFO Client 1] Una: I'll wait here. The old magicks will protect me.\n",
        );
        std::fs::write(&path, bytes).unwrap();

        let watcher = LogWatcher::open(&path);
        let (areas, cues) = watcher.campaign_recovery_scan(|z| !z.is_empty());
        assert_eq!(areas, vec!["G1_1", "G1_1", "G1_4"]);
        assert_eq!(cues.len(), 1, "old run cues before latest G1_1 must be cleared");
        assert_eq!(cues[0].0, 3);
        assert_eq!(cues[0].1, "G1_4");
        assert!(cues[0].2.starts_with("Una: I'll wait here."));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn detects_login_and_character_select_lobby_state() {
        let dir = temp_dir("lobby-detect");
        let path = dir.join("Client.txt");
        let content = concat!(
            "2026/11/30 15:17:05 1 a [DEBUG Client 1] Generating level 16 area \"G2_1\" with seed 1\n",
            "2026/11/30 15:17:06 1 a [SCENE] Set Source [Vastiri Outskirts]\n",
            "2026/11/30 16:59:40 2 b [INFO Client 2] [STARTUP] Loading Start\n",
            "2026/11/30 16:59:40 2 b [INFO Client 2] [SCENE] Set Source [(unknown)]\n",
            "2026/11/30 16:59:51 2 b [INFO Client 2] Connected to sao.login.pathofexile2.com in 15ms.\n",
        );
        std::fs::write(&path, content).unwrap();
        let watcher = LogWatcher::open(&path);
        assert!(watcher.in_lobby(), "launch/login must detect lobby over prior session area");
        assert_eq!(watcher.recover_scene(), None, "prior character scene must not bleed into lobby");

        use std::io::Write;
        let mut f = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        writeln!(f, "2026/11/30 17:02:00 3 c [DEBUG Client 2] Generating level 1 area \"G1_1\" with seed 2").unwrap();
        writeln!(f, "2026/11/30 17:02:01 3 c [INFO Client 2] [SCENE] Set Source [The Riverbank]").unwrap();
        // Opening in-game EShop emits `(unknown)` and must NOT count as lobby.
        writeln!(f, "2026/11/30 17:02:05 3 c [INFO Client 2] [SCENE] Set Source [(unknown)]").unwrap();
        drop(f);
        assert!(!watcher.in_lobby(), "entering a zone + opening EShop stays out of lobby");
        assert!(!is_meaningful_scene("(unknown)"));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn partial_lines_are_carried_until_complete() {
        let mut partial = String::new();
        let first = complete_lines(&mut partial, "one\ntw");
        assert_eq!(first, vec!["one"]);
        assert_eq!(partial, "tw");
        let second = complete_lines(&mut partial, "o\n");
        assert_eq!(second, vec!["two"]);
        assert!(partial.is_empty());
    }

    #[test]
    fn tails_appended_lines_and_ignores_old_ones() {
        let dir = std::env::temp_dir().join(format!("edgar-clientlog-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Client.txt");

        std::fs::write(
            &path,
            "2025/01/15 10:00:00 old line\n\
             2025/01/15 10:00:01 1 a [DEBUG Client 1] Generating level 1 area \"g1_1\" with seed 1\n",
        )
        .unwrap();

        let mut w = LogWatcher::open(&path);
        assert_eq!(w.recover_zone().as_deref(), Some("g1_1"));
        // Opening does not replay history.
        assert!(w.poll().is_empty());

        use std::io::Write;
        let mut f = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        writeln!(f, "2025/01/15 10:00:02 1 a [DEBUG Client 1] Generating level 2 area \"g1_2\" with seed 2")
            .unwrap();
        drop(f);

        assert_eq!(
            w.poll(),
            vec![LogEvent::Area { zone_id: "g1_2".into(), level: Some(2) }]
        );
        assert!(w.poll().is_empty(), "no duplicate events");

        // A truncated log restarts cleanly instead of erroring.
        std::fs::write(&path, "").unwrap();
        assert!(w.poll().is_empty());
        let mut f = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        writeln!(f, "2025/01/15 10:00:03 1 a [DEBUG Client 1] Generating level 3 area \"g1_3\" with seed 3")
            .unwrap();
        drop(f);
        assert_eq!(
            w.poll(),
            vec![LogEvent::Area { zone_id: "g1_3".into(), level: Some(3) }]
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    /// A scratch directory per test: the pid alone would collide with the watcher test
    /// above if the names matched, so each caller passes its own.
    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("edgar-clientlog-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn audits_known_and_unknown_areas_in_frequency_order() {
        // Two campaign areas the route knows, three endgame areas it does not, a scene
        // line and an unrelated line that must not be counted as area-bearing.
        let log = r#"2025/01/15 10:00:00 1 a [DEBUG Client 1] Generating level 1 area "g1_1" with seed 1
2025/01/15 10:00:01 1 a [DEBUG Client 1] Generating level 2 area "MapWillow" with seed 2
2025/01/15 10:00:02 1 a [DEBUG Client 1] Generating level 3 area "g1_5" with seed 3
2025/01/15 10:00:03 1 a [DEBUG Client 1] Generating level 4 area "MapCrypt" with seed 4
2025/01/15 10:00:04 1 a [DEBUG Client 1] Generating level 5 area "IncursionTemple" with seed 5
2025/01/15 10:00:05 1 a [DEBUG Client 1] Generating level 6 area "MapWillow" with seed 6
2025/01/15 10:00:06 1 a [DEBUG Client 1] Generating level 7 area "MapCrypt" with seed 7
2025/01/15 10:00:07 1 a [DEBUG Client 1] Generating level 8 area "MapWillow" with seed 8
2025/01/15 10:00:08 1 a [DEBUG Client 1] Generating level 9 area "IncursionTemple" with seed 9
2025/01/15 10:00:09 1 a [SCENE] Set Source [The Riverbank]
2025/01/15 10:00:10 1 a an unrelated line"#;

        let campaign = ["g1_1", "g1_5"];
        let known = |id: &str| campaign.iter().any(|k| k.eq_ignore_ascii_case(id));
        let audit = audit_areas(log, &known);

        assert_eq!(audit.lines, 9, "only area-bearing lines count");
        assert_eq!(audit.known, 2);
        assert_eq!(
            audit.unknown,
            vec![
                // Count descending, then name ascending: both 2s are ordered by name.
                ("MapWillow".to_string(), 3),
                ("IncursionTemple".to_string(), 2),
                ("MapCrypt".to_string(), 2),
            ]
        );
        let counted: usize =
            audit.known + audit.unknown.iter().map(|(_, n)| n).sum::<usize>();
        assert_eq!(counted, audit.lines, "every area line is either known or unknown");
    }

    #[test]
    fn an_empty_log_audits_to_nothing() {
        let audit = audit_areas("", &|_: &str| true);
        assert_eq!(audit, AreaAudit::default());
        assert_eq!(audit.lines, 0);
        assert_eq!(audit.known, 0);
        assert!(audit.unknown.is_empty());
    }

    #[test]
    fn one_area_in_different_cases_is_one_unknown_entry() {
        // The game capitalises ids (`G1_1`) while the route data does not (`g1_1`), so an
        // audit that counted spellings separately would report the same area three times.
        let log = r#"2025/01/15 10:00:00 1 a [DEBUG Client 1] Generating level 1 area "MapWillow" with seed 1
2025/01/15 10:00:01 1 a [DEBUG Client 1] Generating level 2 area "mapwillow" with seed 2
2025/01/15 10:00:02 1 a [DEBUG Client 1] Generating level 3 area "MAPWILLOW" with seed 3
2025/01/15 10:00:03 1 a [DEBUG Client 1] Generating level 4 area "G1_1" with seed 4
2025/01/15 10:00:04 1 a [DEBUG Client 1] Generating level 5 area "g1_1" with seed 5"#;

        let known = |id: &str| id.eq_ignore_ascii_case("g1_1");
        let audit = audit_areas(log, &known);

        assert_eq!(audit.lines, 5);
        assert_eq!(audit.known, 2, "the known area still counts both spellings");
        assert_eq!(
            audit.unknown,
            vec![("MapWillow".to_string(), 3)],
            "one entry, keeping the first spelling the log used"
        );
    }

    #[test]
    fn an_oversized_log_is_refused_by_the_size_guard() {
        let dir = temp_dir("audit-limit");
        let path = dir.join("Client.txt");
        let content =
            "2025/01/15 10:00:00 1 a [DEBUG Client 1] Generating level 1 area \"g1_1\" with seed 1\n";
        std::fs::write(&path, content).unwrap();
        let len = std::fs::metadata(&path).unwrap().len();
        let everything_known = |_: &str| true;

        // The limit is a parameter precisely so this stays a small file; the public entry
        // point is the same code with MAX_AUDIT_BYTES.
        let error = audit_with_limit(&path, &everything_known, len - 1)
            .expect_err("a file over the limit is refused")
            .to_string();
        assert!(error.contains("too large"), "{error}");
        assert!(error.contains("audit limit"), "{error}");
        assert!(error.contains(&len.to_string()), "the error states the size: {error}");

        // Exactly at the limit is allowed, so the comparison is `>` and not `>=`.
        let at_limit = audit_with_limit(&path, &everything_known, len)
            .expect("a file at the limit is read");
        assert_eq!(at_limit.lines, 1);
        assert_eq!(at_limit.known, 1);

        // The public entry point routes through the same guard and reads a real path.
        let public = audit_client_log(&path, &everything_known).expect("a small log reads");
        assert_eq!(public.lines, 1);
        assert_eq!(public.known, 1);

        std::fs::remove_dir_all(&dir).ok();
    }

    /// Chat is written to the same file, so the recovery scan has to be anchored too: a
    /// message quoting an area load would otherwise reset the campaign it is recovering.
    #[test]
    fn recovery_ignores_a_chat_line_that_quotes_an_area_load() {
        let dir = temp_dir("recovery-chat");
        let path = dir.join("Client.txt");
        let content = concat!(
            "2026/11/01 10:00:00 1 a [DEBUG Client 1] Generating level 1 area \"G1_1\" with seed 1\n",
            "2026/11/01 10:01:00 1 a [DEBUG Client 1] Generating level 4 area \"G1_4\" with seed 2\n",
            "2026/11/01 10:02:00 1 a [INFO Client 1] #Troll: Generating level 1 area \"G1_1\" with seed 3\n",
            "2026/11/01 10:03:00 1 a [INFO Client 1] Una: I'll wait here. The old magicks will protect me.\n",
        );
        std::fs::write(&path, content).unwrap();

        let (areas, cues) = LogWatcher::open(&path).campaign_recovery_scan(|zone| !zone.is_empty());
        assert_eq!(areas, vec!["G1_1", "G1_4"], "the chat line is not an area load");
        assert_eq!(cues.len(), 1);
        assert_eq!(cues[0].1, "G1_4", "the cue belongs to the real zone");

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_line_longer_than_the_recovery_cap_is_not_read_as_a_log() {
        let dir = temp_dir("recovery-long-line");
        let path = dir.join("Client.txt");
        // No newline anywhere: without the per-line cap this file becomes one buffer the
        // size of the file, which is what a wrong `client_log` path looks like.
        std::fs::write(&path, vec![b'a'; MAX_AUDIT_LINE_BYTES as usize + 1]).unwrap();

        let watcher = LogWatcher::open(&path);
        let (areas, cues) = watcher.campaign_recovery_scan(|_| true);
        assert!(areas.is_empty());
        assert!(cues.is_empty());

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn invalid_utf8_is_reported_instead_of_replaced() {
        let dir = temp_dir("audit-utf8");
        let path = dir.join("Client.txt");
        std::fs::write(&path, [0x47, 0xFF, 0xFE, 0x0A]).unwrap();

        let error = audit_client_log(&path, &|_: &str| true)
            .expect_err("invalid UTF-8 is an error, not a lossy read")
            .to_string();
        assert!(error.contains("Client.txt"), "{error}");

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn recover_last_area_scans_beyond_initial_chunk() {
        let dir = temp_dir("backscan-large");
        let path = dir.join("Client.txt");
        let mut content = String::from(
            "2026/11/26 22:00:00 100 abc [DEBUG Client 1] Generating level 65 area \"HideoutLimestone\" with seed 1\n",
        );
        // Append > 200 KB of global chat noise after the last area line.
        let chat_line = "2026/11/26 22:01:00 101 def [INFO Client 1] #GlobalUser: testing chat spam past 128kb window\n";
        for _ in 0..2300 {
            content.push_str(chat_line);
        }
        assert!(content.len() > 200 * 1024);
        std::fs::write(&path, content).unwrap();

        let watcher = LogWatcher::open(&path);
        assert_eq!(
            watcher.recover_last_area(),
            Some(("HideoutLimestone".to_string(), Some(65)))
        );

        std::fs::remove_dir_all(&dir).ok();
    }
}

#[cfg(test)]
mod real_log_audit {
    use super::*;

    /// Counts what actually parses out of the real log, per event kind.
    ///
    /// Hand-written fixtures cannot tell you that a pattern never fires in practice;
    /// this can. Skipped when the game is not installed.
    #[test]
    fn audit_every_pattern_against_the_real_log() {
        let Some(path) = candidate_paths().into_iter().find(|p| p.exists()) else {
            eprintln!("no Client.txt available; skipping");
            return;
        };
        let Ok(text) = std::fs::read_to_string(&path) else {
            eprintln!("Client.txt unreadable; skipping");
            return;
        };

        let mut area = 0usize;
        let mut scene = 0usize;
        let mut area_tag = 0usize;
        let mut scene_tag = 0usize;
        for line in text.lines() {
            if line.contains("Generating level ") {
                area_tag += 1;
            }
            if line.contains("[SCENE] Set Source") {
                scene_tag += 1;
            }
            match parse_line(line) {
                Some(LogEvent::Area { .. }) => area += 1,
                Some(LogEvent::Scene { .. }) => scene += 1,
                Some(LogEvent::ClientMsg { .. }) | Some(LogEvent::Lobby) | None => {}
            }
        }
        eprintln!(
            "real log: {area_tag} area lines -> {area} parsed; {scene_tag} scene lines -> {scene} parsed"
        );
        assert!(area_tag > 0, "the log should contain area lines");
        assert_eq!(area, area_tag, "every area line should parse");
        assert_eq!(scene, scene_tag, "every scene line should parse");
    }
}
