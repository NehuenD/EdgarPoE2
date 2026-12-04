//! The guides page: pick, read.

use rune::tok::{self, type_};
use rune::{El, ScrollSpec, col, el, row, text, text_input};

use crate::app::State;
use crate::guides;
use crate::ui;

/// Rebuild the library index, so guides added to the folder while the app runs appear.
pub fn run_rescan(s: &mut State) {
    guides::invalidate();
    s.guide_keys = guides::list();
    s.guide_selected = None;
    s.guides_status = match s.guide_keys.len() {
        0 => "No guides in your folder yet".to_string(),
        1 => "1 guide in your library".to_string(),
        count => format!("{count} guides in your library"),
    };
}

// ---------------------------------------------------------------- inline text

/// The guides' own bracketed presentation markup. `[center]` is layout, not promotion, so
/// the reader is where it goes away.
const BRACKET_MARKUP: &[&str] = &[
    "b", "/b", "i", "/i", "u", "/u", "s", "/s", "center", "/center", "left", "/left", "right",
    "/right", "quote", "/quote", "justify", "/justify",
];

/// One line of inline Markdown reduced to the text the reader shows.
///
/// `**bold**` -> `bold`, `[label](url)` -> `label`, `![alt](src)` -> nothing (the guide
/// assets are not shipped, so an image has nothing to draw), `[b]`/`[center]` -> nothing.
fn inline(line: &str) -> String {
    let unlinked = unwrap_links(line);
    let unmarked = strip_bracket_markup(&unlinked);
    strip_emphasis(&unmarked)
}

/// `[label](url)` -> `label`; `![alt](url)` -> nothing; anything that is not a link is
/// copied through unchanged, so a stray `[` cannot eat the rest of the line.
fn unwrap_links(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    while i < line.len() {
        let rest = &line[i..];
        let image = rest.starts_with("![");
        let opens = if image {
            i + 2
        } else if rest.starts_with('[') {
            i + 1
        } else {
            let ch = rest.chars().next().expect("i is on a char boundary");
            out.push(ch);
            i += ch.len_utf8();
            continue;
        };
        let closed = line[opens..]
            .find(']')
            .map(|p| opens + p)
            .filter(|&close| line[close + 1..].starts_with('('))
            .and_then(|close| line[close + 2..].find(')').map(|end| (close, close + 2 + end)));
        match closed {
            Some((close, end)) => {
                if !image {
                    out.push_str(&line[opens..close]);
                }
                i = end + 1;
            }
            None => {
                // Not a link after all: copy the opening bracket and carry on.
                out.push_str(&line[i..opens]);
                i = opens;
            }
        }
    }
    out
}

/// Drop `[b]`, `[/center]`, `[color=red]` and friends, leaving ordinary brackets alone.
fn strip_bracket_markup(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    while i < line.len() {
        let rest = &line[i..];
        if rest.starts_with('[') {
            if let Some(inner_end) = rest.find(']') {
                let inner = &rest[1..inner_end];
                let markup = BRACKET_MARKUP.contains(&inner)
                    || inner.starts_with("color=")
                    || inner.starts_with("size=");
                if markup {
                    i += inner_end + 1;
                    continue;
                }
            }
        }
        let ch = rest.chars().next().expect("i is on a char boundary");
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// `**bold**` -> `bold`, `` `code` `` -> `code`, runs of whitespace collapsed.
///
/// Single `*` and `_` italics are deliberately left alone: the guides spell build names
/// like `cast_on_crit`, and guessing there would mangle more than it fixes.
fn strip_emphasis(line: &str) -> String {
    line.replace("**", "")
        .replace("__", "")
        .replace('`', "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

// ------------------------------------------------------------------- parsing

/// One parsed Markdown block. The guides are written in a small subset of Markdown, so
/// this is a block scanner rather than a general-purpose parser.
enum Block {
    Heading { level: usize, text: String },
    Paragraph(String),
    Bullet(String),
    Numbered { marker: String, text: String },
    Table(Table),
    Rule,
}

/// A Markdown table: one header row plus body rows, every cell already inline-cleaned.
struct Table {
    headers: Vec<String>,
    rows: Vec<Vec<String>>,
}

/// Split a document into blocks. Blank lines close a paragraph; every other block is
/// classified from its first characters, which is the whole of the guides' Markdown.
fn parse_blocks(source: &str) -> Vec<Block> {
    let lines: Vec<&str> = source.lines().collect();
    let mut blocks: Vec<Block> = Vec::new();
    let mut paragraph: Vec<String> = Vec::new();
    let mut i = 0;

    while i < lines.len() {
        let trimmed = lines[i].trim();
        if trimmed.is_empty() {
            flush(&mut paragraph, &mut blocks);
            i += 1;
            continue;
        }
        if trimmed.starts_with('#') {
            let level = trimmed.chars().take_while(|c| *c == '#').count();
            let heading = inline(trimmed.trim_start_matches('#'));
            flush(&mut paragraph, &mut blocks);
            if !heading.is_empty() {
                blocks.push(Block::Heading { level, text: heading });
            }
            i += 1;
            continue;
        }
        if trimmed.starts_with('|') {
            flush(&mut paragraph, &mut blocks);
            let mut table = Table { headers: Vec::new(), rows: Vec::new() };
            while i < lines.len() {
                let candidate = lines[i].trim();
                if !candidate.starts_with('|') {
                    break;
                }
                if !is_table_separator(candidate) {
                    let cells = table_cells(candidate);
                    if table.headers.is_empty() {
                        table.headers = cells;
                    } else {
                        table.rows.push(cells);
                    }
                }
                i += 1;
            }
            if !table.headers.is_empty() {
                blocks.push(Block::Table(table));
            }
            continue;
        }
        if let Some((marker, rest)) = numbered_item(trimmed) {
            flush(&mut paragraph, &mut blocks);
            blocks.push(Block::Numbered { marker: marker.to_string(), text: inline(rest) });
            i += 1;
            continue;
        }
        if let Some(item) = bullet_item(trimmed) {
            flush(&mut paragraph, &mut blocks);
            blocks.push(Block::Bullet(inline(item)));
            i += 1;
            continue;
        }
        if is_rule(trimmed) {
            flush(&mut paragraph, &mut blocks);
            blocks.push(Block::Rule);
            i += 1;
            continue;
        }
        if let Some(quote) = trimmed.strip_prefix('>') {
            paragraph.push(inline(quote.trim_start()));
            i += 1;
            continue;
        }
        paragraph.push(inline(trimmed));
        i += 1;
    }
    flush(&mut paragraph, &mut blocks);
    blocks
}

/// `- item`, `* item` or `+ item`.
fn bullet_item(line: &str) -> Option<&str> {
    ["- ", "* ", "+ "]
        .iter()
        .find_map(|marker| line.strip_prefix(marker))
}

/// `---`, `***` or `___`.
fn is_rule(line: &str) -> bool {
    let marks: Vec<char> = line.chars().filter(|c| !c.is_whitespace()).collect();
    marks.len() >= 3 && matches!(marks[0], '-' | '*' | '_') && marks.iter().all(|c| *c == marks[0])
}

/// `| a | b |` -> `["a", "b"]`, inline-cleaned.
///
/// `\|` is an escaped pipe inside a cell, not a column break: the waystone guides put
/// regex alternations in table cells (`"reflect\|recovery\|critical"`), and splitting on
/// those turned a two-column table into five.
fn table_cells(line: &str) -> Vec<String> {
    let trimmed = line.trim();
    let inner = trimmed.strip_prefix('|').unwrap_or(trimmed);
    let inner = inner.strip_suffix('|').unwrap_or(inner);
    let mut cells = Vec::new();
    let mut current = String::new();
    let mut chars = inner.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&'|') => {
                chars.next();
                current.push('|');
            }
            '|' => {
                cells.push(inline(current.trim()));
                current.clear();
            }
            _ => current.push(c),
        }
    }
    cells.push(inline(current.trim()));
    cells
}

/// The `| --- | :---: |` row that separates a table's header from its body.
fn is_table_separator(line: &str) -> bool {
    let trimmed = line.trim();
    let hyphen = trimmed.contains('-');
    hyphen && trimmed.chars().all(|c| matches!(c, '|' | '-' | ':' | ' '))
}

// ----------------------------------------------------------------- rendering

/// The guide's sections: (block index, level, text) for real headings.
///
/// The reader cannot scroll to an element on demand, so a section is opened by starting
/// the render at its block — the chosen section becomes the top of the view.
pub fn outline(source: &str) -> Vec<(usize, usize, String)> {
    parse_blocks(source)
        .into_iter()
        .enumerate()
        .filter_map(|(index, block)| match block {
            Block::Heading { level, text } if level <= 3 && !text.is_empty() => {
                Some((index, level, text))
            }
            _ => None,
        })
        .take(40)
        .collect()
}

/// Render a slice of Markdown into the reader column: headings, paragraphs, list items
/// and real tables, on the app's own type scale. `max_lines` bounds very long guides;
/// the tail is reported rather than dropped silently. `from` starts the render at a block.
fn render_markdown(source: &str, max_lines: usize, from: Option<usize>) -> El {
    let mut column = col().w_full().gap(7.0);
    let mut shown = 0usize;
    let mut truncated = false;

    let blocks = parse_blocks(source);
    let start = from.unwrap_or(0).min(blocks.len());
    for block in blocks.into_iter().skip(start) {
        let cost = match &block {
            Block::Table(table) => table.rows.len() + 1,
            _ => 1,
        };
        if shown >= max_lines {
            truncated = true;
            break;
        }
        shown += cost;
        column = column.child(match block {
            Block::Heading { level, text } => heading_el(level, &text),
            Block::Paragraph(line) => body_el(&line),
            Block::Bullet(line) => hang("•", &line),
            Block::Numbered { marker, text } => hang(&marker, &text),
            Block::Table(table) => table_el(&table),
            Block::Rule => ui::rule(),
        });
    }
    if truncated {
        column = column.child(
            text("Guide truncated — open the .md for the rest".to_string())
                .font(ui::META)
                .color(ui::text_muted()),
        );
    }
    column
}

/// A contents strip above the guide: opening a section starts the render there.
fn contents_strip(s: &State, source: &str) -> El {
    let entries = outline(source);
    if entries.len() < 2 {
        return row();
    }
    let shown = entries.len().min(8);
    let mut chips = row().w_full().items_center().gap(6.0).flex_wrap();
    if s.guide_from.is_some() {
        chips = chips.child(ui::chip("Start of guide", true).on_press(|s: &mut State| {
            s.guide_from = None;
        }));
    }
    for (index, level, label) in entries.iter().take(shown) {
        let active = s.guide_from == Some(*index);
        let label = if *level >= 3 {
            format!("· {label}")
        } else {
            label.clone()
        };
        let index = *index;
        chips = chips.child(ui::chip(label, active).on_press(move |s: &mut State| {
            s.guide_from = Some(index);
        }));
    }
    if entries.len() > shown {
        chips = chips.child(
            text(format!("+{} more", entries.len() - shown))
                .font(ui::CAPTION)
                .color(ui::text_muted()),
        );
    }
    ui::card()
        .w_full()
        .child(
            col()
                .w_full()
                .gap(6.0)
                .padding(10.0)
                .child(ui::eyebrow("Contents"))
                .child(chips),
        )
}

fn heading_el(level: usize, line: &str) -> El {
    // The guides are headed `## Section`, `### Subsection`; give the reader a real
    // hierarchy and a gap above each heading so a long guide has visible sections.
    let (style, colour, top) = match level {
        1 => (ui::TITLE, ui::text_primary(), 0.0),
        2 => (
            rune::tok::TextStyle::new(15.5, 600.0).tracking(-0.25),
            ui::text_primary(),
            10.0,
        ),
        _ => (ui::LABEL_ON, ui::accent_soft(), 6.0),
    };
    text(line.to_string())
        .font(style)
        .color(colour)
        .wrap()
        .pt(top)
}

fn body_el(line: &str) -> El {
    text(line.to_string())
        .font(ui::BODY)
        .color(ui::text_primary())
        .wrap()
}

/// A list line: fixed-width gutter for the marker, wrapping text beside it.
fn hang(marker: &str, line: &str) -> El {
    row()
        .w_full()
        .gap(8.0)
        .items_start()
        .child(
            text(marker.to_string())
                .font(ui::CAPTION)
                .color(ui::text_muted())
                .w(20.0),
        )
        .child(
            text(line.to_string())
                .font(ui::BODY)
                .color(ui::text_primary())
                .wrap()
                .grow(1.0)
                .min_w(0.0),
        )
}

/// A real table: header band, hairline, zebra body. Column widths follow the longest
/// cell in each column, so `Part | Value` does not read as one run-on line.
fn table_el(table: &Table) -> El {
    let columns = table
        .headers
        .len()
        .max(table.rows.iter().map(Vec::len).max().unwrap_or(0))
        .max(1);
    let weights = column_weights(table, columns);

    let mut head = row().w_full().items_center().px(10.0).py(7.0);
    for column in 0..columns {
        let label = table.headers.get(column).map(String::as_str).unwrap_or("");
        head = head.child(table_cell(label, weights[column], true, column));
    }

    let mut body = col().w_full().child(head).child(ui::rule());
    for (index, cells) in table.rows.iter().enumerate() {
        let mut line = row().w_full().items_center().px(10.0).py(6.0);
        if index % 2 == 1 {
            line = line.fill(ui::line(0.02));
        }
        for column in 0..columns {
            let value = cells.get(column).map(String::as_str).unwrap_or("");
            line = line.child(table_cell(value, weights[column], false, column));
        }
        body = body.child(line);
    }
    body.radius(10.0).border(1.0, ui::line(0.05))
}

fn table_cell(value: &str, weight: f32, header: bool, column: usize) -> El {
    let (style, colour) = if header {
        (ui::MICRO, ui::text_muted())
    } else if column == 0 {
        (ui::LABEL, ui::text_secondary())
    } else {
        (ui::BODY, ui::text_primary())
    };
    let shown = if header { value.to_uppercase() } else { value.to_string() };
    text(shown)
        .font(style)
        .color(colour)
        .wrap()
        .grow(weight)
        .min_w(0.0)
}

/// Relative column width from the longest cell, clamped so one long cell cannot swallow
/// the table.
fn column_weights(table: &Table, columns: usize) -> Vec<f32> {
    let mut longest = vec![6usize; columns];
    for (column, header) in table.headers.iter().enumerate() {
        longest[column] = longest[column].max(header.chars().count());
    }
    for cells in &table.rows {
        for (column, cell) in cells.iter().enumerate().take(columns) {
            longest[column] = longest[column].max(cell.chars().count());
        }
    }
    let total: f32 = longest.iter().sum::<usize>().max(1) as f32;
    longest
        .iter()
        .map(|chars| ((*chars as f32 / total) * columns as f32).clamp(0.6, 2.4))
        .collect()
}

/// `1. text` -> `("1.", "text")`.
fn numbered_item(line: &str) -> Option<(&str, &str)> {
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    if digits == 0 || digits > 3 {
        return None;
    }
    let rest = &line[digits..];
    let after = rest.strip_prefix(". ")?;
    Some((&line[..digits + 1], after))
}

/// Close the paragraph being collected, if any, as one block.
fn flush(paragraph: &mut Vec<String>, blocks: &mut Vec<Block>) {
    if paragraph.is_empty() {
        return;
    }
    let joined = paragraph.join(" ");
    paragraph.clear();
    if !joined.trim().is_empty() {
        blocks.push(Block::Paragraph(joined));
    }
}

// ------------------------------------------------------------------ searching

/// How many guides one frame may open to look inside them.
///
/// A title match is free; a body match costs one read. Guides are under 15 KB, so
/// four hundred keeps even a worst-case frame to a few megabytes of reading when a query
/// matches no titles at all.
const BODY_SEARCH_READS: usize = 400;

/// The search field, split into its language filter and its terms.
#[derive(Debug, PartialEq, Eq)]
struct Query<'a> {
    /// The terms with the `lang:` prefix removed, as typed.
    needle: &'a str,
    /// The language the prefix asked for; `None` means every language.
    language: Option<guides::Language>,
}

/// The `lang:en` prefix the field understands.
const LANGUAGE_PREFIXES: [(guides::Language, &str); 1] = [
    (guides::Language::English, "lang:en"),
];

/// Read the language prefix off the search text, leaving the terms behind.
///
/// The page owns no state and `State` lives in app.rs, so the language filter rides in the
/// search text instead of a new field: a chip rewrites the prefix, the user can type or
/// delete it, and one parser serves both.
fn parse_query(raw: &str) -> Query<'_> {
    let text = raw.trim();
    for (language, prefix) in LANGUAGE_PREFIXES {
        if let Some(rest) = strip_prefix_ci(text, prefix) {
            return Query { needle: rest.trim_start(), language: Some(language) };
        }
    }
    Query { needle: text, language: None }
}

/// `prefix` at the start of `text`, ignoring ASCII case; `None` otherwise.
fn strip_prefix_ci<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let head = text.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix).then(|| &text[prefix.len()..])
}

/// The search text a chip press should leave behind: the terms, with `language` in front.
fn with_language(raw: &str, language: Option<guides::Language>) -> String {
    let terms = parse_query(raw).needle.trim();
    let prefix = language.and_then(language_prefix).unwrap_or_default();
    match terms.is_empty() {
        true => prefix.to_string(),
        false if prefix.is_empty() => terms.to_string(),
        false => format!("{prefix} {terms}"),
    }
}

/// The token a chip writes for one language; `Other` has no chip.
fn language_prefix(language: guides::Language) -> Option<&'static str> {
    LANGUAGE_PREFIXES
        .iter()
        .find(|(known, _)| *known == language)
        .map(|(_, prefix)| *prefix)
}

/// The library rows a query asks for.
///
/// A title match costs nothing and shows under the title alone. Everything else is read:
/// the first line containing the terms becomes the row's context, so a guide called
/// "Atlas" can be found by a phrase that only appears in its body.
///
/// The rows are owned so `State` can keep them: the view runs on every commit, and reading
/// the library there cost up to [`BODY_SEARCH_READS`] file opens per redraw.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuideMatch {
    pub key: String,
    /// Where the terms were found in the body, when the title did not match.
    pub hit: Option<(usize, String)>,
}

fn search(guides: &[guides::Guide], query: &Query<'_>) -> Vec<GuideMatch> {
    let needle = query.needle.trim().to_ascii_lowercase();
    let mut reads = BODY_SEARCH_READS;
    let mut rows = Vec::new();
    for guide in guides {
        if query.language.is_some_and(|language| guide.language != language) {
            continue;
        }
        if needle.is_empty() || guide.title.to_ascii_lowercase().contains(&needle) {
            rows.push(GuideMatch { key: guide.key.clone(), hit: None });
            continue;
        }
        if reads == 0 {
            continue;
        }
        reads -= 1;
        if let Some(found) = guides::read(&guide.key)
            .and_then(|text| guides::find_in_text(&text, &needle))
        {
            rows.push(GuideMatch { key: guide.key.clone(), hit: Some(found) });
        }
    }
    rows
}

/// Everything [`search`] reads out of the query, so the cache can tell two queries apart.
fn query_key(query: &Query<'_>) -> String {
    format!(
        "{}\u{1}{:?}",
        query.needle.trim().to_ascii_lowercase(),
        query.language
    )
}

/// Whether `s` already holds the rows `query` asks for, for a library at `generation`.
fn cache_is_fresh(s: &State, query: &Query<'_>, generation: u64) -> bool {
    s.guide_matches_generation == generation && s.guide_matches_query == query_key(query)
}

/// Rebuild the search rows when the query or the library changed, and re-read the selected
/// guide only when the selection or the library changed.
///
/// The view runs on every commit — each keystroke, each page change, and every idle redraw
/// the mascot's blink asks for — so the reads happen here, once per change, instead of in
/// [`page`]. An empty query matches every title and opens nothing.
pub fn poll(s: &mut State) -> bool {
    let mut changed = false;
    let generation = guides::generation();
    let query = parse_query(&s.guide_search.text);
    if !cache_is_fresh(s, &query, generation) {
        s.guide_matches = search(&s.guide_keys, &query);
        s.guide_matches_query = query_key(&query);
        s.guide_matches_generation = generation;
        changed = true;
    }
    if s.guide_text_generation != generation
        || s.guide_text_key.as_deref() != s.guide_selected.as_deref()
    {
        let selected = s.guide_selected.clone();
        s.guide_text = selected.as_deref().and_then(guides::read).unwrap_or_default();
        s.guide_text_key = selected;
        s.guide_text_generation = generation;
        changed = true;
    }
    changed
}

/// The selected guide's text: the poll cache when it is current, else a direct read for the
/// one frame that arrives before the first poll.
fn selected_text(s: &State) -> Option<String> {
    let cached = s.guide_text_generation == guides::generation()
        && s.guide_text_key == s.guide_selected;
    if cached {
        return Some(s.guide_text.clone());
    }
    s.guide_selected.as_deref().and_then(guides::read)
}

pub fn page(s: &State, _t: &tok::Theme) -> El {
    let selected_text = selected_text(s).unwrap_or_default();
    let selected_title = s
        .guide_selected
        .as_deref()
        .and_then(|key| s.guide_keys.iter().find(|g| g.key == key))
        .map(|g| g.title.clone())
        .unwrap_or_else(|| "nothing selected".into());

    let query = parse_query(&s.guide_search.text);
    // `poll` keeps the rows for this query; the fallback covers a view that arrives before
    // the first poll (a freshly opened page, a test), so the list is never briefly empty.
    let fresh_rows;
    let filtered: &[GuideMatch] = if cache_is_fresh(s, &query, guides::generation()) {
        &s.guide_matches[..]
    } else {
        fresh_rows = search(&s.guide_keys, &query);
        &fresh_rows[..]
    };
    let by_key: std::collections::HashMap<&str, &guides::Guide> =
        s.guide_keys.iter().map(|guide| (guide.key.as_str(), guide)).collect();

    let mut list = col().w_full();
    for matched in filtered.iter().take(300) {
        let Some(guide) = by_key.get(matched.key.as_str()).copied() else {
            continue;
        };
        let active = s.guide_selected.as_deref() == Some(guide.key.as_str());
        let key = guide.key.clone();
        let mut labels = col().gap(1.0).grow(1.0).min_w(0.0).child(
            text(guide.title.clone())
                .font(ui::BODY)
                .color(if active {
                    ui::text_primary()
                } else {
                    ui::text_secondary()
                })
                .truncate_middle(),
        );
        if let Some((number, snippet)) = matched.hit.as_ref() {
            labels = labels.child(
                text(format!("line {number}: {snippet}"))
                    .font(ui::META)
                    .color(ui::text_muted())
                    .truncate_middle()
                    .help(snippet.clone()),
            );
        }
        let mut line = ui::list_row(format!("guide-{}", guide.key))
            .child(
                el()
                    .w(26.0)
                    .h(18.0)
                    .radius(4.0)
                    .center()
                    .fill(ui::sunken())
                    .child(
                        text(guide.language.label())
                            .font(ui::NUMBER)
                            .color(ui::text_muted()),
                    ),
            )
            .child(labels)
            .on_press(move |s: &mut State| {
                s.guide_selected = Some(key.clone());
                s.guide_from = None;
                s.mark_state_dirty();
            });

        if active {
            line = line.fill(ui::raised());
        }
        list = list.child(line);
    }
    if filtered.is_empty() {
        list = list.child(
            col()
                .w_full()
                .center()
                .gap(6.0)
                .padding(24.0)
                .child(
                    text(if s.guide_keys.is_empty() {
                        "Nothing here yet"
                    } else {
                        "No guide matches"
                    })
                    .font(ui::TITLE)
                    .color(ui::text_primary()),
                )
                .child(
                    text(if s.guide_keys.is_empty() {
                        "Drop .md files into the guides folder, then press Rescan."
                    } else {
                        "Clear the search field to list every guide."
                    })
                    .font(ui::BODY)
                    .color(ui::text_secondary()),
                ),
        );
    }

    let library = ui::pane()
        .w(360.0)
        .min_w(360.0)
        .h_full()
        .min_h(0.0)
        .child(ui::pane_head(
            "Library",
            match s.guide_keys.len() {
                1 => "1 guide".to_string(),
                count => format!("{count} guides"),
            },
        ))
        .child(ui::rule())
        .child(
            // The chips write the `lang:` prefix the search field already understands;
            // that is where the filter lives because the page owns no state of its own.
            row()
                .w_full()
                .items_center()
                .gap(6.0)
                .px(14.0)
                .pt(10.0)
                .child(ui::chip("All", query.language.is_none()).on_press(|s: &mut State| {                    let text = with_language(&s.guide_search.text, None);
                    s.guide_search.replace_text(text);
                }))
                .child(
                    ui::chip("English", query.language == Some(guides::Language::English))
                        .on_press(|s: &mut State| {
                            let text = with_language(
                                &s.guide_search.text,
                                Some(guides::Language::English),
                            );
                            s.guide_search.replace_text(text);
                        }),
                ),
        )
        .child(
            row()
                .w_full()
                .items_center()
                .gap(10.0)
                .px(14.0)
                .pt(8.0)
                .pb(10.0)
                .child(
                    text("Find")
                        .font(ui::LABEL)
                        .color(ui::text_secondary()),
                )
                .child(
                    ui::field("guide-search")
                        .grow(1.0)
                        .min_w(0.0)
                        .child(
                            text_input(&s.guide_search, type_::LABEL)
                                .color(ui::text_primary())
                                .single_line()
                                .w_full()
                                .min_w(0.0)
                                .placeholder("Search, or lang:en", ui::text_muted())
                                .help(
                                    "Searches guide titles and their text. Start with lang:en \
                                     to filter to English guides.",
                                )
                                .on_edit(|s: &mut State| &mut s.guide_search),
                        ),
                ),
        )
        .child(ui::rule())
        .child(
            list.scroll(ScrollSpec { stick_bottom: false })
                .scroll_edge_fade(14.0)
                .grow(1.0)
                .min_h(0.0)
                .padding(6.0),
        );

    let body = if selected_text.is_empty() {
        ui::empty_state(
            "Reader",
            "No tome open",
            "Select a guide on the left, or drop .md files into your library folder.",
        )
    } else {
        col()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .child(contents_strip(s, &selected_text))
            .child(
                render_markdown(&selected_text, 400, s.guide_from)
                    .max_w(760.0)
                    .scroll(ScrollSpec { stick_bottom: false })
                    .scroll_edge_fade(18.0)
                    .grow(1.0)
                    .min_h(0.0)
                    .padding(4.0),
            )
    };

    let reader = ui::pane()
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0)
        .child(ui::pane_head("Reading", selected_title))
        .child(ui::rule())
        .child(
            col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .padding(20.0)
                .child(body),
        );

    let head = ui::head_with(
        ui::page_head(
            "Guides",
            "Your local library of markdown guides, read offline.",
        ),
        ui::solid_button("Rescan").on_press(|s: &mut State| run_rescan(s)),
    );

    let status = if s.guides_status.is_empty() {
        "Guides are stored in your own folder; nothing is bundled with the app."
    } else {
        s.guides_status.as_str()
    };

    col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(16.0)
        .child(head)
        .child(
            row()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .gap(16.0)
                .child(library)
                .child(reader),
        )
        .child(ui::status_bar(status, !s.guides_status.is_empty()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_outline_lists_real_headings_with_their_block_indices() {
        let source = "intro\n\n## One\n\nbody text\n\n### Sub\n\n#### Too deep\n\n## Two\n";
        let outline = super::outline(source);
        assert_eq!(outline.len(), 3, "level 4 is not offered as a section");
        assert_eq!(outline[0].1, 2);
        assert_eq!(outline[0].2, "One");
        assert_eq!(outline[1].1, 3);
        assert_eq!(outline[2].2, "Two");
        assert!(outline[0].0 < outline[1].0 && outline[1].0 < outline[2].0);
    }

    #[test]
    fn numbered_steps_are_recognised() {
        assert_eq!(numbered_item("1. Start here"), Some(("1.", "Start here")));
        assert_eq!(numbered_item("12. Later"), Some(("12.", "Later")));
        assert_eq!(numbered_item("no number"), None);
        assert_eq!(numbered_item("2026. not a step"), None, "4 digits is not a list marker");
    }

    #[test]
    fn inline_markdown_is_reduced_to_plain_text() {
        assert_eq!(inline("[center]Intro text.[/center]"), "Intro text.");
        assert_eq!(inline("[b]Bold[/b] and [i]italic[/i]"), "Bold and italic");
        assert_eq!(inline("  plain  "), "plain");
        assert_eq!(inline("[youtube](https://youtu.be/x)"), "youtube");
        assert_eq!(inline("![image](guide-assets/a.png)"), "");
        assert_eq!(inline("**Corrupted Blood.** text"), "Corrupted Blood. text");
        assert_eq!(inline("a [stray bracket"), "a [stray bracket");
    }

    #[test]
    fn tables_become_rows_rather_than_pipe_text() {
        let source = "| Part | Value |\n| --- | --- |\n| Item type | Amulet |\n| Base | Gold Amulet |\n";
        let blocks = parse_blocks(source);
        let Block::Table(table) = &blocks[0] else {
            panic!("expected one table block, got {}", blocks.len())
        };
        assert_eq!(table.headers, ["Part", "Value"]);
        assert_eq!(table.rows.len(), 2, "header and separator are not body rows");
        assert_eq!(table.rows[1], ["Base", "Gold Amulet"]);
    }

    #[test]
    fn escaped_pipes_stay_inside_their_cell() {
        // The waystone guides put regex alternations in a two-column table; splitting on
        // the escaped pipes turned that row into five columns.
        let cells = table_cells(r#"| "reflect\|recovery\|critical" | Generic danger check. |"#);
        assert_eq!(cells, ["\"reflect|recovery|critical\"", "Generic danger check."]);
    }

    #[test]
    fn a_wide_table_keeps_every_column() {
        let source = "| a | b | c | d | e | f |\n| - | - | - | - | - | - |\n| 1 | 2 | 3 | 4 | 5 | 6 |\n";
        let blocks = parse_blocks(source);
        let Block::Table(table) = &blocks[0] else { panic!("expected a table") };
        assert_eq!(table.rows[0], ["1", "2", "3", "4", "5", "6"]);
        assert_eq!(column_weights(table, 6).len(), 6);
    }

    #[test]
    fn paragraphs_lists_and_steps_stay_separate_blocks() {
        let blocks = parse_blocks("One line\ncontinues\n\n- a bullet\n- another\n\n1. first step\n");
        assert!(matches!(&blocks[0], Block::Paragraph(p) if p == "One line continues"));
        assert!(matches!(&blocks[1], Block::Bullet(b) if b == "a bullet"));
        assert!(matches!(&blocks[2], Block::Bullet(_)));
        assert!(matches!(&blocks[3], Block::Numbered { .. }));
    }

    #[test]
    fn the_language_prefix_is_parsed_out_of_the_query() {
        let english = parse_query("  LANG:EN  atlas  ");
        assert_eq!(english.language, Some(guides::Language::English));
        assert_eq!(english.needle, "atlas", "the prefix is case-insensitive and its spaces go");

        assert_eq!(
            parse_query("lang:en"),
            Query { needle: "", language: Some(guides::Language::English) },
            "a bare prefix filters without terms"
        );
        assert_eq!(parse_query(""), Query { needle: "", language: None });
        assert_eq!(parse_query("atlas lang:en").language, None, "only a leading prefix filters");
        assert_eq!(parse_query("languid").language, None);
        assert_eq!(parse_query("lang:de atlas").language, None, "there is no German chip");
        // `prefix.len()` can fall inside a multi-byte character; `get` must refuse it.
        assert_eq!(parse_query("aaaaaaé").language, None);
    }

    #[test]
    fn a_redraw_reuses_the_rows_until_the_query_or_the_library_changes() {
        let mut s = crate::main_test_support::state();
        let generation = 7;
        s.guide_matches_query = query_key(&parse_query("atlas"));
        s.guide_matches_generation = generation;

        assert!(
            cache_is_fresh(&s, &parse_query("  ATLAS "), generation),
            "same query, same library"
        );
        assert!(
            !cache_is_fresh(&s, &parse_query("boss"), generation),
            "a new query must rebuild"
        );
        assert!(
            !cache_is_fresh(&s, &parse_query("atlas"), generation + 1),
            "a rescan must rebuild"
        );
    }

    #[test]
    fn the_search_cache_key_keeps_the_language_filter() {
        assert_eq!(query_key(&parse_query("  ATLAS ")), query_key(&parse_query("atlas")));
        assert_ne!(
            query_key(&parse_query("lang:en atlas")),
            query_key(&parse_query("atlas")),
            "the same terms under another language are another search"
        );
        assert_ne!(query_key(&parse_query("atlas")), query_key(&parse_query("atla")));
    }

    #[test]
    fn switching_language_keeps_the_terms_and_rewrites_the_prefix() {
        use guides::Language;
        assert_eq!(with_language("", Some(Language::English)), "lang:en");
        assert_eq!(with_language("lang:en atlas", None), "atlas");
        assert_eq!(with_language("atlas", Some(Language::English)), "lang:en atlas");
        assert_eq!(with_language("  ", None), "");
    }
}
