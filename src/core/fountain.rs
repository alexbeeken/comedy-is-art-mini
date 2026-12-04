//! Fountain screenplay parsing (SPEC section 7, fountain). Pure, no I/O.
//!
//! A page break (`===`) is kept as an `Action` element whose text is exactly `===`;
//! `paginate` honours it and `render_html` skips it. Title-page lines are dropped.
//!
//! A card's text is read in one of two forms (`Form`): a formatted script (Fountain) or a
//! bit (one person talking, plain text). Every caller goes through `Form::of(is_bit)`.

/// The kind of a script block, matching the editor's block types.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ElementKind {
    Scene,
    Action,
    Character,
    Dialogue,
    Parenthetical,
    Transition,
    Cue,
}

/// One block of a script.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Element {
    pub kind: ElementKind,
    pub text: String,
    /// For `Cue`: its number in order of appearance, starting at 1.
    pub cue_number: Option<u32>,
}

/// One spoken line: the normalised part label and what is said.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub part: String,
    pub text: String,
}

/// One printed page (about 55 lines).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Page {
    pub number: u32,
    pub elements: Vec<Element>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RenderOpts {
    /// Include `[[CUE: …]]` lines.
    pub cues: bool,
}

const PAGE_LINES: usize = 55;
const WIDTH_ACTION: usize = 60;
const WIDTH_DIALOGUE: usize = 35;
const WIDTH_PAREN: usize = 25;
const BREAK: &str = "===";

fn is_break(e: &Element) -> bool {
    e.kind == ElementKind::Action && e.text == BREAK
}

/// Removes inline `[[notes]]`.
fn strip_notes(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(a) = rest.find("[[") {
        out.push_str(&rest[..a]);
        match rest[a..].find("]]") {
            Some(b) => rest = &rest[a + b + 2..],
            None => {
                rest = "";
                break;
            }
        }
    }
    out.push_str(rest);
    out
}

fn cue_text(line: &str) -> Option<String> {
    let inner = line.strip_prefix("[[")?.strip_suffix("]]")?;
    if inner.contains("[[") || inner.contains("]]") {
        return None;
    }
    let head = inner.get(..4)?;
    if !head.eq_ignore_ascii_case("cue:") {
        return None;
    }
    Some(inner[4..].trim().to_string())
}

fn has_lower(s: &str) -> bool {
    s.chars().any(|c| c.is_lowercase())
}

fn has_upper(s: &str) -> bool {
    s.chars().any(|c| c.is_uppercase())
}

fn is_scene(line: &str) -> bool {
    ["int.", "ext.", "est.", "i/e."].iter().any(|p| {
        line.as_bytes()
            .get(..p.len())
            .is_some_and(|h| h.eq_ignore_ascii_case(p.as_bytes()))
    })
}

const TITLE_KEYS: [&str; 9] = [
    "title",
    "credit",
    "author",
    "authors",
    "source",
    "draft date",
    "date",
    "contact",
    "copyright",
];

fn is_title_line(line: &str) -> bool {
    match line.split_once(':') {
        Some((k, _)) => TITLE_KEYS.contains(&k.trim().to_ascii_lowercase().as_str()),
        None => false,
    }
}

/// The one part of a bit: every line of a bit is the performer's own.
pub const ME: &str = "ME";

/// How a card's text is read. `body` is stored verbatim in both forms; switching the form
/// only changes how it is read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    /// A formatted script (Fountain).
    Script,
    /// A bit: one person talking, written as ordinary text.
    Bit,
}

impl Form {
    /// The form for a row's `is_bit` column.
    pub fn of(is_bit: bool) -> Self {
        if is_bit {
            Form::Bit
        } else {
            Form::Script
        }
    }

    pub fn is_bit(self) -> bool {
        self == Form::Bit
    }

    /// The text as blocks.
    pub fn parse(self, src: &str) -> Vec<Element> {
        match self {
            Form::Script => parse(src),
            Form::Bit => parse_bit(src),
        }
    }

    /// Distinct part labels: a script's characters, or `["ME"]` for a bit with any line.
    pub fn parts(self, src: &str) -> Vec<String> {
        match self {
            Form::Script => parts(src),
            Form::Bit if self.dialogue(src).is_empty() => Vec::new(),
            Form::Bit => vec![ME.to_string()],
        }
    }

    /// Spoken lines in order: a script's dialogue, or every paragraph of a bit as `ME`.
    pub fn dialogue(self, src: &str) -> Vec<Line> {
        match self {
            Form::Script => dialogue(src),
            Form::Bit => parse_bit(src)
                .into_iter()
                .filter(|e| e.kind != ElementKind::Cue && !is_break(e))
                .map(|e| Line {
                    part: ME.to_string(),
                    text: e.text,
                })
                .collect(),
        }
    }

    /// Pages the text fills.
    pub fn page_count(self, src: &str) -> usize {
        page_count(&self.parse(src))
    }

    /// A script's page count from its stored `pages`; counted from `body` when none is
    /// stored (callers select `body` only in that case).
    pub fn pages_or_count(stored: Option<i64>, is_bit: bool, body: Option<&str>) -> usize {
        match stored {
            Some(n) => n.max(0) as usize,
            None => Self::of(is_bit).page_count(body.unwrap_or("")),
        }
    }

    /// The value of `scripts.pages` for a script past Ideas with this text and form. Every
    /// statement that writes `body` or `is_bit` stores this, so the rule lives here.
    pub fn stored_pages(is_bit: bool, body: &str) -> i64 {
        Self::of(is_bit).page_count(body) as i64
    }
}

/// Reads a bit: every non-blank line is one `Action` paragraph, kept as typed (only the
/// line's ends trimmed). A line that is exactly `[[CUE: text]]` is still a numbered `Cue`
/// and one that is exactly `===` a page break; nothing else is detected.
pub fn parse_bit(src: &str) -> Vec<Element> {
    let mut out = Vec::new();
    let mut cues = 0u32;
    for raw in src.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(t) = cue_text(line) {
            cues += 1;
            push(&mut out, ElementKind::Cue, t, Some(cues));
        } else {
            push(&mut out, ElementKind::Action, line.to_string(), None);
        }
    }
    out
}

/// Parses Fountain text into blocks.
pub fn parse(src: &str) -> Vec<Element> {
    let lines: Vec<&str> = src.lines().collect();
    let mut out: Vec<Element> = Vec::new();
    let mut i = 0;
    if lines.first().is_some_and(|l| is_title_line(l)) {
        while i < lines.len() && !lines[i].trim().is_empty() {
            i += 1;
        }
    }
    let mut cues = 0u32;
    let mut in_dialogue = false;
    let mut prev_blank = true;
    while i < lines.len() {
        let raw = lines[i].trim();
        let next_nonblank = lines.get(i + 1).is_some_and(|l| !l.trim().is_empty());
        i += 1;
        if raw.is_empty() {
            in_dialogue = false;
            prev_blank = true;
            continue;
        }
        let was_blank = prev_blank;
        prev_blank = false;
        if let Some(t) = cue_text(raw) {
            cues += 1;
            push(&mut out, ElementKind::Cue, t, Some(cues));
            continue;
        }
        let cleaned = strip_notes(raw);
        let line = cleaned.trim();
        if line.is_empty() {
            continue;
        }
        if line == BREAK {
            push(&mut out, ElementKind::Action, BREAK.to_string(), None);
            in_dialogue = false;
            continue;
        }
        if in_dialogue {
            if line.starts_with('(') && line.ends_with(')') {
                push(&mut out, ElementKind::Parenthetical, line.to_string(), None);
            } else if let Some(last) = out.last_mut().filter(|e| e.kind == ElementKind::Dialogue) {
                last.text.push(' ');
                last.text.push_str(line);
            } else {
                push(&mut out, ElementKind::Dialogue, line.to_string(), None);
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix('!') {
            push(&mut out, ElementKind::Action, rest.trim().to_string(), None);
        } else if let Some(rest) = line.strip_prefix('>') {
            push(
                &mut out,
                ElementKind::Transition,
                rest.trim().to_string(),
                None,
            );
        } else if let Some(rest) = line.strip_prefix('.').filter(|r| !r.starts_with('.')) {
            push(&mut out, ElementKind::Scene, rest.trim().to_string(), None);
        } else if let Some(rest) = line.strip_prefix('@').filter(|_| next_nonblank) {
            push(
                &mut out,
                ElementKind::Character,
                rest.trim().to_string(),
                None,
            );
            in_dialogue = true;
        } else if is_scene(line) {
            push(&mut out, ElementKind::Scene, line.to_string(), None);
        } else if line.ends_with("TO:") && !has_lower(line) {
            push(&mut out, ElementKind::Transition, line.to_string(), None);
        } else if was_blank && next_nonblank && !has_lower(line) && has_upper(line) {
            push(&mut out, ElementKind::Character, line.to_string(), None);
            in_dialogue = true;
        } else {
            push(&mut out, ElementKind::Action, line.to_string(), None);
        }
    }
    out
}

fn push(out: &mut Vec<Element>, kind: ElementKind, text: String, cue_number: Option<u32>) {
    out.push(Element {
        kind,
        text,
        cue_number,
    });
}

fn normalise_part(label: &str) -> String {
    let mut s = label.trim().to_uppercase();
    if s.ends_with(')') {
        if let Some(open) = s.rfind('(') {
            s.truncate(open);
        }
    }
    s.trim().to_string()
}

fn speeches(elements: &[Element]) -> Vec<Line> {
    let mut out = Vec::new();
    let mut who = String::new();
    for e in elements {
        match e.kind {
            ElementKind::Character => who = normalise_part(&e.text),
            ElementKind::Dialogue if !who.is_empty() => out.push(Line {
                part: who.clone(),
                text: e.text.clone(),
            }),
            ElementKind::Scene | ElementKind::Action | ElementKind::Transition => who.clear(),
            _ => {}
        }
    }
    out
}

/// Distinct character labels above dialogue (trimmed, uppercased, one trailing `(…)` removed).
pub fn parts(src: &str) -> Vec<String> {
    let mut v: Vec<String> = speeches(&parse(src)).into_iter().map(|l| l.part).collect();
    v.sort();
    v.dedup();
    v
}

/// Spoken lines only: no headings, action, parentheticals, transitions or cues.
pub fn dialogue(src: &str) -> Vec<Line> {
    speeches(&parse(src))
}

/// Number of lines `text` takes when word-wrapped to `width` characters.
fn wrapped_lines(text: &str, width: usize) -> usize {
    let mut lines = 1;
    let mut col = 0;
    for word in text.split_whitespace() {
        let mut len = word.chars().count();
        if col > 0 && col + 1 + len <= width {
            col += 1 + len;
            continue;
        }
        if col > 0 {
            lines += 1;
        }
        while len > width {
            lines += 1;
            len -= width;
        }
        col = len;
    }
    lines
}

fn element_lines(e: &Element) -> usize {
    let width = match e.kind {
        ElementKind::Dialogue => WIDTH_DIALOGUE,
        ElementKind::Parenthetical => WIDTH_PAREN,
        _ => WIDTH_ACTION,
    };
    wrapped_lines(&e.text, width)
}

/// Lays the elements out in pages of about 55 lines and calls `page` with each page's
/// range of `elements` (a page break never sits inside a range). Always at least one page
/// (an empty range when there is nothing to show). Nothing is cloned here.
fn layout(elements: &[Element], mut page: impl FnMut(std::ops::Range<usize>)) {
    let mut start = 0usize; // first element of the page being filled
    let mut end = 0usize; // one past its last element
    let mut pages = 0usize;
    let mut used = 0usize;
    let mut i = 0;
    while i < elements.len() {
        let e = &elements[i];
        if is_break(e) {
            if end > start {
                page(start..end);
                pages += 1;
                used = 0;
            }
            i += 1;
            start = i;
            end = i;
            continue;
        }
        // A character label travels with the element that follows it.
        let take = if e.kind == ElementKind::Character
            && elements
                .get(i + 1)
                .is_some_and(|n| !is_break(n) && n.kind != ElementKind::Character)
        {
            2
        } else {
            1
        };
        let group = &elements[i..i + take];
        let body: usize = group.iter().map(element_lines).sum::<usize>() + (take - 1);
        let filled = end > start;
        if filled && used + 1 + body > PAGE_LINES {
            page(start..end);
            pages += 1;
            start = i;
            used = body;
        } else {
            used += body + usize::from(filled);
        }
        i += take;
        end = i;
    }
    if end > start || pages == 0 {
        page(start..end);
    }
}

/// Splits elements into pages of about 55 lines.
pub fn paginate(elements: &[Element]) -> Vec<Page> {
    let mut pages: Vec<Page> = Vec::new();
    layout(elements, |r| {
        pages.push(Page {
            number: pages.len() as u32 + 1,
            elements: elements[r].to_vec(),
        });
    });
    pages
}

/// Number of pages the elements fill (the same layout as `paginate`, without copying).
pub fn page_count(elements: &[Element]) -> usize {
    let mut n = 0;
    layout(elements, |_| n += 1);
    n.max(1)
}

fn escape(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
}

/// Escaped HTML for the elements; class names match the editor CSS, and each line is
/// tagged `data-ui="script-line"` with its kind as `data-variant` (docs/THEMING.md).
pub fn render_html(elements: &[Element], opts: RenderOpts) -> String {
    let mut out = String::new();
    let mut counter = 0u32;
    for e in elements {
        if is_break(e) {
            continue;
        }
        let (class, variant) = match e.kind {
            ElementKind::Scene => ("scene", "scene"),
            ElementKind::Action => ("action", "action"),
            ElementKind::Character => ("who", "character"),
            ElementKind::Dialogue => ("speech", "dialogue"),
            ElementKind::Parenthetical => ("paren", "parenthetical"),
            ElementKind::Transition => ("transition", "transition"),
            ElementKind::Cue => {
                counter += 1;
                if opts.cues {
                    out.push_str(
                        "<p class=\"cue\" data-ui=\"script-line\" data-ui-kind=\"shared\" data-variant=\"cue\">\
                         <b data-ui=\"script-cue-label\" data-ui-kind=\"shared\">Cue ",
                    );
                    out.push_str(&e.cue_number.unwrap_or(counter).to_string());
                    out.push_str("</b>");
                    escape(&e.text, &mut out);
                    out.push_str("</p>\n");
                }
                continue;
            }
        };
        out.push_str("<p class=\"");
        out.push_str(class);
        out.push_str("\" data-ui=\"script-line\" data-ui-kind=\"shared\" data-variant=\"");
        out.push_str(variant);
        out.push_str("\">");
        escape(&e.text, &mut out);
        out.push_str("</p>\n");
    }
    out
}
