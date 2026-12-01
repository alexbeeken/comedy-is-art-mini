//! Fountain screenplay parsing (SPEC section 7, fountain). Owned by its own issue.
//!
//! These are placeholder bodies returning trivial defaults so callers work before the
//! fountain issue lands. The public signatures are fixed.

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

/// Parses Fountain text into blocks.
pub fn parse(_src: &str) -> Vec<Element> {
    Vec::new()
}

/// Distinct character labels above dialogue (trimmed, uppercased, one trailing `(…)` removed).
pub fn parts(_src: &str) -> Vec<String> {
    Vec::new()
}

/// Spoken lines only: no headings, action, parentheticals, transitions or cues.
pub fn dialogue(_src: &str) -> Vec<Line> {
    Vec::new()
}

/// Splits elements into pages of about 55 lines.
pub fn paginate(_elements: &[Element]) -> Vec<Page> {
    vec![Page {
        number: 1,
        elements: Vec::new(),
    }]
}

/// Number of pages the elements fill.
pub fn page_count(_elements: &[Element]) -> usize {
    1
}

/// Escaped HTML for the elements; class names match the editor CSS.
pub fn render_html(_elements: &[Element], _opts: RenderOpts) -> String {
    String::new()
}
