//! The sketch board: Ideas, Legs, Drafts hell, Ready (SPEC section 7, "sketch board").
//!
//! Every card is one `scripts` row. In Ideas it is a note (`is_note = 1`, the whole text in
//! `body`); from Legs on it is a script. Only `move_card` changes a card's column, and the
//! card's form changes with it: Ideas -> Legs splits the note into title and body,
//! Legs -> Ideas joins them back. The script editor modal, `PUT /api/scripts/{id}`, print
//! and export live in `editor`.

use askama::Template;
use axum::extract::{Path, Query, State};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use axum_extra::extract::cookie::CookieJar;
use rusqlite::{Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::json;

use crate::app::AppState;
use crate::core::activity::{self, Kind};
use crate::core::auth::Owner;
use crate::core::bundles::{self, GroupQuery, Grouping, Span, SpanQuery};
use crate::core::error::{ApiError, ApiResult, PageResult};
use crate::core::fountain::Form;
use crate::core::limits;
use crate::core::page::{render, Page};
use crate::core::paging::{self, Cursor, PageQuery, Place};
use crate::core::stars::{self, Filter, ShowQuery, StarredQuery};
use crate::core::time;
use crate::features::guests::{drop_orphan_snapshots, snapshot_script};

/// The board's columns, left to right.
pub const COLS: [&str; 4] = ["ideas", "legs", "drafts", "ready"];

/// The message for a stale note save (another tab saved first).
pub const STALE_NOTE: &str = "This note changed in another tab — reload";

pub fn col_label(col: &str) -> &'static str {
    match col {
        "ideas" => "Ideas",
        "legs" => "Legs",
        "drafts" => "Drafts hell",
        "ready" => "Ready",
        _ => "",
    }
}

/// A note's first line (its title on the card and after Ideas -> Legs), trimmed.
pub fn note_title(text: &str) -> &str {
    text.split('\n').next().unwrap_or("").trim()
}

/// Ideas -> Legs: title = the note's first line, script text = the rest (verbatim).
pub fn split_note(text: &str) -> (&str, &str) {
    match text.split_once('\n') {
        Some((first, rest)) => (first.trim(), rest),
        None => (text.trim(), ""),
    }
}

/// Legs -> Ideas: title + newline + script text.
pub fn join_note(title: &str, body: &str) -> String {
    format!("{title}\n{body}")
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/sketch/board", get(sketch_board))
        .route("/sketch/board/more", get(board_more))
        .route("/sketch/board/bundle", get(board_bundle))
        .route("/sketch/pitches", get(old_board))
        .route("/sketch/scripts", get(old_board))
        .route("/sketch/notes/{id}/modal", get(note_modal))
        .route("/api/sketch/notes", post(create_note))
        .route("/api/sketch/notes/{id}", put(save_note))
        .route("/api/scripts/{id}/move", post(move_card))
        .route("/api/scripts/{id}/portfolio", post(portfolio))
        .route("/api/scripts/{id}/archive", post(archive))
        .route("/api/scripts/{id}/star", post(star))
        .route("/api/scripts/{id}/bit", post(set_bit))
        .route("/api/scripts/{id}/card", get(card))
}

// ------------------------------------------------------------------ cards

struct Card {
    id: i64,
    col: String,
    title: String,
    excerpt: String,
    /// "started 12-01-26" or "ready 12-01-26" (scripts), "12-01-26" (notes).
    date_label: String,
    pages: usize,
    days: i64,
    in_portfolio: bool,
    starred: bool,
    /// A bit rather than a formatted script (dormant while a note).
    is_bit: bool,
}

impl Card {
    fn is_note(&self) -> bool {
        self.col == "ideas"
    }

    fn is_ready(&self) -> bool {
        self.col == "ready"
    }

    fn badge(&self) -> String {
        format!("{} {}", self.days, plural(self.days as usize, "day"))
    }

    fn badge_title(&self) -> String {
        format!(
            "Script text edited on {} {}",
            self.days,
            plural(self.days as usize, "day")
        )
    }

    /// "2 pages", or "bit · 2 pages" for a bit.
    fn pages_label(&self) -> String {
        let pages = format!("{} {}", self.pages, plural(self.pages, "page"));
        if self.is_bit {
            format!("bit · {pages}")
        } else {
            pages
        }
    }
}

fn plural(n: usize, word: &str) -> String {
    if n == 1 {
        word.to_string()
    } else {
        format!("{word}s")
    }
}

/// A short single-line excerpt of a note's text after its first line.
fn excerpt(text: &str) -> String {
    let rest = text.split_once('\n').map_or("", |(_, r)| r);
    let flat = rest.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out: String = flat.chars().take(140).collect();
    if flat.chars().count() > 140 {
        out.push('…');
    }
    out
}

struct Column {
    key: &'static str,
    label: &'static str,
    cards: Vec<Card>,
    /// The heading count, what is not loaded yet and what the Starred filter holds back
    /// (`data-unloaded` and `data-hidden`, so `CIA.board` keeps the count true).
    counts: stars::Counts,
    more: Option<String>,
    /// Grouped by date: today's cards in full, then `piles` (see `core::bundles`).
    bundled: bool,
    /// Today's date, shown above today's cards of a bundled column that has some.
    today: Option<String>,
    piles: Vec<bundles::Pile>,
}

/// The date a card is filed under in Bundles: the one its label shows.
const DAY_EXPR: &str =
    "COALESCE(CASE WHEN col = 'ideas' THEN NULL ELSE finalized_day END, first_draft_day)";

fn bundle_source(key: &'static str, only: bool) -> bundles::Source<'static> {
    bundles::Source {
        table: "scripts",
        day_expr: DAY_EXPR,
        kind_expr: "CASE WHEN is_note = 1 THEN 'pitch' ELSE 'script' END",
        path: "/sketch/board/bundle",
        col: key,
        starred: only,
        today: time::today_date(),
    }
}

/// The cards of one bundle span of a column (today onwards, or one earlier day).
fn bundle_cards(
    conn: &Connection,
    src: &bundles::Source,
    span: &Span,
    after: Option<&Cursor>,
    limit: i64,
) -> rusqlite::Result<(Vec<Card>, Option<String>)> {
    let select = SELECT.replace("\n     FROM scripts s", ", s.position\n     FROM scripts s");
    src.cards(conn, &select, span, after, limit, |r| {
        Ok((r.get(11)?, r.get(0)?, card_from_row(r)?))
    })
}

/// Board columns: first page size and the most a client may ask for.
const COLUMN_PAGE: i64 = 30;
const COLUMN_MAX: i64 = 100;

/// `s.text` is what a card needs of the body: the start of a note (its title and excerpt;
/// the whole note when its first line is longer than `NOTE_HEAD`), the whole body of a
/// script only when `pages` is not stored yet, else NULL.
const SELECT: &str = "SELECT s.id, s.col, s.title,
        CASE WHEN s.col = 'ideas' THEN
               CASE WHEN instr(substr(s.body, 1, 2000), char(10)) = 0 THEN s.body
                    ELSE substr(s.body, 1, 2000) END
             WHEN s.pages IS NULL THEN s.body END,
        s.first_draft_day, s.finalized_day,
        s.in_portfolio, (SELECT count(*) FROM script_days d WHERE d.script_id = s.id),
        s.starred, s.is_bit, s.pages
     FROM scripts s";

fn card_from_row(r: &rusqlite::Row) -> rusqlite::Result<Card> {
    let col: String = r.get(1)?;
    let title: String = r.get(2)?;
    let body: Option<String> = r.get(3)?;
    let body = body.unwrap_or_default();
    let first: String = r.get(4)?;
    let finalized: Option<String> = r.get(5)?;
    let note = col == "ideas";
    let is_bit: bool = r.get(9)?;
    let date_label = match (note, finalized) {
        (true, _) => time::fmt_day(&first),
        (false, Some(d)) => format!("ready {}", time::fmt_day(&d)),
        (false, None) => format!("started {}", time::fmt_day(&first)),
    };
    Ok(Card {
        id: r.get(0)?,
        title: if note {
            note_title(&body).to_string()
        } else {
            title
        },
        excerpt: if note { excerpt(&body) } else { String::new() },
        pages: if note {
            0
        } else {
            Form::pages_or_count(r.get(10)?, is_bit, Some(&body))
        },
        col,
        date_label,
        days: r.get(7)?,
        in_portfolio: r.get::<_, i64>(6)? == 1,
        starred: r.get(8)?,
        is_bit,
    })
}

fn load_one(conn: &Connection, id: i64) -> ApiResult<Card> {
    conn.query_row(
        &format!("{SELECT} WHERE s.id = ?1 AND s.archived_at IS NULL"),
        [id],
        card_from_row,
    )
    .map_err(ApiError::from)
}

/// One page of a column (after `after`), plus the next page's URL.
fn column_page(
    conn: &Connection,
    key: &str,
    only: bool,
    after: Option<&Cursor>,
    limit: i64,
) -> rusqlite::Result<(Vec<Card>, Option<String>)> {
    let select = SELECT.replace("\n     FROM scripts s", ", s.position\n     FROM scripts s");
    let (cards, next) = paging::board_page(conn, &select, key, only, after, limit, |r| {
        Ok((r.get(11)?, r.get(0)?, card_from_row(r)?))
    })?;
    let more = next.map(|c| {
        let mut params = vec![("col", key)];
        if only {
            params.push(("starred", "1"));
        }
        paging::more_url("/sketch/board/more", &params, &c)
    });
    Ok((cards, more))
}

fn load_board(conn: &Connection, only: bool, grouped: bool) -> rusqlite::Result<Vec<Column>> {
    let mut cols = Vec::new();
    for key in COLS {
        let (total, starred): (i64, i64) = conn.query_row(
            "SELECT count(*), COALESCE(sum(starred), 0) FROM scripts
              WHERE col = ?1 AND archived_at IS NULL",
            [key],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let shown = if only { starred } else { total };
        let bundled = grouped && shown > bundles::THRESHOLD;
        let (cards, more, piles) = if bundled {
            let src = bundle_source(key, only);
            let (cards, more) =
                bundle_cards(conn, &src, &Span::From(src.today), None, bundles::DAY_PAGE)?;
            (cards, more, src.piles(conn)?)
        } else {
            let (cards, more) = column_page(conn, key, only, None, COLUMN_PAGE)?;
            (cards, more, Vec::new())
        };
        cols.push(Column {
            key,
            label: col_label(key),
            counts: stars::counts(total, starred, cards.len() as i64, only),
            today: (bundled && !cards.is_empty()).then(|| bundles::day_label(time::today_date())),
            cards,
            more,
            bundled,
            piles,
        });
    }
    Ok(cols)
}

enum BundleBody {
    Piles(Vec<bundles::Pile>),
    Cards(Vec<Card>, Option<String>),
}

/// `GET /sketch/board/bundle?col=legs&day=2026-12-02` (or `month=2026-11`, or
/// `from=…&after=…` for more of today): what an opened pile shows (HTML). A month gives
/// its day piles, a day its cards.
async fn board_bundle(
    _: Owner,
    State(st): State<AppState>,
    Query(q): Query<ColumnQuery>,
    Query(f): Query<StarredQuery>,
    Query(s): Query<SpanQuery>,
    Query(p): Query<PageQuery>,
) -> ApiResult<Response> {
    let Some(key) = COLS.into_iter().find(|c| *c == q.col) else {
        return Err(ApiError::invalid(
            "Column must be ideas, legs, drafts or ready.",
        ));
    };
    let Some(span) = s.span() else {
        return Err(ApiError::invalid("Unknown bundle."));
    };
    let limit = p.limit(bundles::DAY_PAGE, bundles::DAY_MAX);
    let src = bundle_source(key, f.only());
    let body = st.db.with(|conn| -> rusqlite::Result<_> {
        Ok(match span {
            Span::Month(first) => BundleBody::Piles(src.month(conn, first)?),
            _ => {
                let (cards, more) = bundle_cards(conn, &src, &span, p.cursor().as_ref(), limit)?;
                BundleBody::Cards(cards, more)
            }
        })
    })?;
    Ok(match body {
        BundleBody::Piles(piles) => Html(bundles::PilesTpl { piles }.render()?).into_response(),
        BundleBody::Cards(cards, more) => {
            Html(ColumnMoreTpl { cards, more }.render()?).into_response()
        }
    })
}

#[derive(Template)]
#[template(path = "scripts/board_more.html")]
struct ColumnMoreTpl {
    cards: Vec<Card>,
    more: Option<String>,
}

#[derive(Deserialize)]
struct ColumnQuery {
    col: String,
}

/// `GET /sketch/board/more?col=legs&after=…`: the next cards of one column (HTML).
async fn board_more(
    _: Owner,
    State(st): State<AppState>,
    Query(q): Query<ColumnQuery>,
    Query(f): Query<StarredQuery>,
    Query(p): Query<PageQuery>,
) -> ApiResult<Response> {
    let Some(key) = COLS.into_iter().find(|c| *c == q.col) else {
        return Err(ApiError::invalid(
            "Column must be ideas, legs, drafts or ready.",
        ));
    };
    let limit = p.limit(COLUMN_PAGE, COLUMN_MAX);
    let (cards, more) = st
        .db
        .with(|conn| column_page(conn, key, f.only(), p.cursor().as_ref(), limit))?;
    Ok(Html(ColumnMoreTpl { cards, more }.render()?).into_response())
}

#[derive(Template)]
#[template(path = "scripts/board.html")]
struct BoardTpl {
    page: Page,
    /// Only starred cards are shown.
    only: bool,
    /// The grouping is Bundles rather than Show all.
    bundles: bool,
    columns: Vec<Column>,
    max: usize,
}

#[derive(Template)]
#[template(path = "scripts/card.html")]
struct CardTpl {
    c: Card,
}

async fn sketch_board(
    _: Owner,
    page: Page,
    State(st): State<AppState>,
    jar: CookieJar,
    Query(show): Query<ShowQuery>,
    Query(group): Query<GroupQuery>,
) -> PageResult {
    let filter = Filter::read(&jar, "sketch", &show);
    let grouping = Grouping::read(&jar, "sketch", &group);
    let only = filter.on;
    let columns = st.db.with(|conn| load_board(conn, only, grouping.on))?;
    render(&BoardTpl {
        page: page.at("/sketch/board", "Board"),
        only,
        bundles: grouping.on,
        columns,
        max: limits::NOTE,
    })
    .map(|res| grouping.remember(filter.remember(res)))
}

/// The Pitches and Scripts boards became the one board.
async fn old_board(_: Owner) -> Redirect {
    Redirect::to("/sketch/board")
}

async fn card(_: Owner, State(st): State<AppState>, Path(id): Path<i64>) -> ApiResult<Response> {
    let c = st.db.with(|conn| load_one(conn, id))?;
    Ok(Html(CardTpl { c }.render()?).into_response())
}

// ------------------------------------------------------------------ notes

#[derive(Deserialize)]
struct NewNote {
    text: String,
}

/// Creates a note at the top of Ideas. Used by the board's add box and the /ideas wall.
async fn create_note(
    _: Owner,
    State(st): State<AppState>,
    Json(req): Json<NewNote>,
) -> ApiResult<Json<serde_json::Value>> {
    let text = req.text.trim().to_string();
    limits::required("Idea", &text, limits::NOTE)?;
    let id = st.db.with(|conn| -> rusqlite::Result<i64> {
        let id = insert_note(conn, &text, true)?;
        activity::log(conn, Kind::PitchAdded, Some(id))?;
        Ok(id)
    })?;
    Ok(Json(json!({ "id": id, "text": text, "col": "ideas" })))
}

/// Inserts a note in Ideas (at the top, or at the bottom) and returns its id.
pub fn insert_note(conn: &Connection, text: &str, top: bool) -> rusqlite::Result<i64> {
    let pos: f64 = conn.query_row(
        if top {
            "SELECT COALESCE(MIN(position), 0) - 1 FROM scripts WHERE col = 'ideas' AND archived_at IS NULL"
        } else {
            "SELECT COALESCE(MAX(position), 0) + 1 FROM scripts WHERE col = 'ideas' AND archived_at IS NULL"
        },
        [],
        |r| r.get(0),
    )?;
    let now = time::now_utc();
    let today = time::today();
    conn.execute(
        "INSERT INTO scripts (title, body, stage, is_note, position, first_draft_day, pitch_day,
                              created_at, updated_at)
         VALUES ('', ?1, 'first', 1, ?2, ?3, ?3, ?4, ?4)",
        (text, pos, &today, &now),
    )?;
    Ok(conn.last_insert_rowid())
}

#[derive(Template)]
#[template(path = "scripts/note.html")]
struct NoteTpl {
    id: i64,
    version: i64,
    text: String,
    day: String,
    max: usize,
    starred: bool,
}

async fn note_modal(_: Owner, State(st): State<AppState>, Path(id): Path<i64>) -> Response {
    let row = st.db.with(|conn| {
        conn.query_row(
            "SELECT version, body, first_draft_day, starred FROM scripts
             WHERE id = ?1 AND col = 'ideas' AND archived_at IS NULL",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, String>(2)?, r.get(3)?)),
        )
    });
    let (version, text, day, starred) = match row {
        Ok(r) => r,
        Err(e) => return ApiError::from(e).into_response(),
    };
    let tpl = NoteTpl {
        id,
        version,
        text,
        day: time::fmt_day(&day),
        max: limits::NOTE,
        starred,
    };
    match tpl.render() {
        Ok(html) => Html(html).into_response(),
        Err(e) => ApiError::internal(e).into_response(),
    }
}

#[derive(Deserialize)]
struct SaveNote {
    text: String,
    base_version: i64,
}

/// Saves a note's text verbatim (it may be empty while editing; moving it to Legs needs a
/// first line). Bumps `version`, so comments made on an older version show it changed.
async fn save_note(
    _: Owner,
    State(st): State<AppState>,
    Path(id): Path<i64>,
    Json(req): Json<SaveNote>,
) -> ApiResult<Json<serde_json::Value>> {
    limits::max_len("The note", &req.text, limits::NOTE)?;
    let version = st.db.with(|conn| -> ApiResult<i64> {
        let tx = conn.transaction()?;
        let (version, col, body): (i64, String, String) = tx.query_row(
            "SELECT version, col, body FROM scripts WHERE id = ?1 AND archived_at IS NULL",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        if col != "ideas" {
            return Err(ApiError::conflict(
                "This card is a script now. Open it from the board.",
            ));
        }
        if version != req.base_version {
            return Err(ApiError::conflict(STALE_NOTE));
        }
        if body == req.text {
            return Ok(version);
        }
        tx.execute(
            "UPDATE scripts SET body = ?1, version = version + 1, updated_at = ?2 WHERE id = ?3",
            (&req.text, time::now_utc(), id),
        )?;
        // an edited idea counts toward the day's streak
        tx.execute(
            "INSERT OR IGNORE INTO note_days (script_id, day) VALUES (?1, ?2)",
            (id, time::today()),
        )?;
        tx.commit()?;
        Ok(version + 1)
    })?;
    Ok(Json(json!({ "id": id, "version": version })))
}

// ------------------------------------------------------------------ moving

/// Where the card lands: before `before_id`; else right after `after_id`; else at the
/// top with `top`; else at the end (see `paging::Place`).
#[derive(Deserialize)]
struct MoveReq {
    col: String,
    #[serde(default)]
    before_id: Option<i64>,
    #[serde(default)]
    after_id: Option<i64>,
    #[serde(default)]
    top: bool,
}

fn col_index(col: &str) -> Option<usize> {
    COLS.iter().position(|c| *c == col)
}

/// The only code path that changes a card's column. One column at a time, either way;
/// the card's form follows the column it lands in.
async fn move_card(
    _: Owner,
    State(st): State<AppState>,
    Path(id): Path<i64>,
    Json(req): Json<MoveReq>,
) -> ApiResult<Json<serde_json::Value>> {
    let Some(to) = col_index(&req.col) else {
        return Err(ApiError::invalid(
            "Column must be ideas, legs, drafts or ready.",
        ));
    };
    st.db.with(|conn| -> ApiResult<()> {
        let tx = conn.transaction()?;
        let (old, title, body, is_bit): (String, String, String, bool) = tx.query_row(
            "SELECT col, title, body, is_bit FROM scripts WHERE id = ?1 AND archived_at IS NULL",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;
        let from = col_index(&old).unwrap_or(to);
        if from.abs_diff(to) > 1 {
            return Err(ApiError::invalid(format!(
                "Move one column at a time: from {} the card can go to {}.",
                col_label(&old),
                neighbours(from)
            )));
        }
        let position = place(
            &tx,
            id,
            &req.col,
            Place::from_request(req.before_id, req.after_id, req.top),
        )?;
        let now = time::now_utc();
        match (old.as_str(), req.col.as_str()) {
            ("ideas", "legs") => {
                let (title, rest) = split_note(&body);
                if title.is_empty() {
                    return Err(ApiError::invalid(
                        "The note's first line becomes the script's title. Write one first.",
                    ));
                }
                if title.chars().count() > limits::TITLE {
                    return Err(ApiError::invalid(format!(
                        "The note's first line becomes the script's title, which can be at most {} characters. Break the line first.",
                        limits::TITLE
                    )));
                }
                tx.execute(
                    "UPDATE scripts SET is_note = 0, stage = 'first', title = ?1, body = ?2,
                       position = ?3, updated_at = ?4, pages = ?5 WHERE id = ?6",
                    (
                        title,
                        rest,
                        position,
                        &now,
                        Form::stored_pages(is_bit, rest),
                        id,
                    ),
                )?;
                activity::log(&tx, Kind::ScriptStarted, Some(id))?;
            }
            ("legs", "ideas") => {
                let text = join_note(&title, &body);
                if text.chars().count() > limits::NOTE {
                    return Err(ApiError::invalid(
                        "Title and script together are longer than a note can be (100,000 characters).",
                    ));
                }
                tx.execute(
                    "UPDATE scripts SET is_note = 1, stage = 'first', title = '', body = ?1, pages = NULL,
                       position = ?2, updated_at = ?3 WHERE id = ?4",
                    (&text, position, &now, id),
                )?;
            }
            ("drafts", "ready") => {
                tx.execute(
                    "UPDATE scripts SET stage = 'final', finalized_day = ?1, ready_snapshot_id = NULL,
                       position = ?2, updated_at = ?3 WHERE id = ?4",
                    (time::today(), position, &now, id),
                )?;
                activity::log(&tx, Kind::ScriptFinalized, Some(id))?;
                drop_orphan_snapshots(&tx)?;
            }
            ("ready", "drafts") => {
                // Guests keep the text as it was when it left Ready.
                let snap = snapshot_script(&tx, id)?;
                tx.execute(
                    "UPDATE scripts SET stage = 'middle', finalized_day = NULL, in_portfolio = 0,
                       ready_snapshot_id = ?1, position = ?2, updated_at = ?3 WHERE id = ?4",
                    (snap, position, &now, id),
                )?;
            }
            (_, to) => {
                let stage = match to {
                    "drafts" => "middle",
                    "ready" => "final",
                    _ => "first",
                };
                tx.execute(
                    "UPDATE scripts SET stage = ?1, position = ?2, updated_at = ?3 WHERE id = ?4",
                    (stage, position, &now, id),
                )?;
            }
        }
        if old != req.col {
            activity::moved(&tx, "sketch", id, &old, &req.col)?;
        }
        tx.commit()?;
        Ok(())
    })?;
    Ok(Json(json!({ "id": id, "col": req.col })))
}

fn neighbours(i: usize) -> String {
    let mut v = Vec::new();
    if i > 0 {
        v.push(col_label(COLS[i - 1]));
    }
    if i + 1 < COLS.len() {
        v.push(col_label(COLS[i + 1]));
    }
    v.join(" or ")
}

/// Position in `col` at `at`, leaving out the moved card. A neighbour that is not in the
/// column (moved or archived meanwhile) puts the card at the end, as before paging.
fn place(conn: &Connection, id: i64, col: &str, at: Place) -> rusqlite::Result<f64> {
    match paging::board_position(conn, "scripts", col, id, at)? {
        Some(p) => Ok(p),
        None => Ok(paging::board_position(conn, "scripts", col, id, Place::End)?.unwrap_or(1.0)),
    }
}

// ------------------------------------------------------------------ script or bit

#[derive(Deserialize)]
struct BitReq {
    on: bool,
    base_version: i64,
}

/// `POST /api/scripts/{id}/bit` `{on, base_version}`: makes a script card a bit (plain text,
/// one person) or a script again. `body` is untouched; only how it is read changes, so
/// `version` and `updated_at` move on (open guest pages see "edited since"). No edit day,
/// no activity. Setting the form it already has changes nothing.
async fn set_bit(
    _: Owner,
    State(st): State<AppState>,
    Path(id): Path<i64>,
    Json(req): Json<BitReq>,
) -> ApiResult<Json<serde_json::Value>> {
    let (version, pages) = st.db.with(|conn| -> ApiResult<(i64, i64)> {
        let tx = conn.transaction()?;
        let row: Option<(i64, bool, String)> = tx
            .query_row(
                "SELECT version, is_bit, body FROM scripts
                 WHERE id = ?1 AND archived_at IS NULL AND col <> 'ideas'",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((version, is_bit, body)) = row else {
            return Err(ApiError::not_found());
        };
        if version != req.base_version {
            return Err(ApiError::conflict(crate::features::editor::STALE));
        }
        // The form changes how the text is read, so it changes the page count.
        let pages = Form::stored_pages(req.on, &body);
        if is_bit == req.on {
            return Ok((version, pages));
        }
        tx.execute(
            "UPDATE scripts SET is_bit = ?1, pages = ?2, version = version + 1, updated_at = ?3
             WHERE id = ?4",
            (req.on, pages, time::now_utc(), id),
        )?;
        tx.commit()?;
        Ok((version + 1, pages))
    })?;
    Ok(Json(json!({
        "id": id,
        "is_bit": req.on,
        "version": version,
        "pages": pages,
    })))
}

// ------------------------------------------------------------------ portfolio, archive

#[derive(Deserialize)]
struct PortfolioReq {
    on: bool,
}

async fn portfolio(
    _: Owner,
    State(st): State<AppState>,
    Path(id): Path<i64>,
    Json(req): Json<PortfolioReq>,
) -> ApiResult<Json<serde_json::Value>> {
    st.db.with(|conn| -> ApiResult<()> {
        let col: Option<String> = conn
            .query_row(
                "SELECT col FROM scripts WHERE id = ?1 AND archived_at IS NULL",
                [id],
                |r| r.get(0),
            )
            .optional()?;
        match col.as_deref() {
            None => return Err(ApiError::not_found()),
            Some("ready") => {}
            Some(_) => {
                return Err(ApiError::conflict(
                    "Only Ready scripts go in the portfolio.",
                ))
            }
        }
        conn.execute(
            "UPDATE scripts SET in_portfolio = ?1, updated_at = ?2 WHERE id = ?3",
            (req.on, time::now_utc(), id),
        )?;
        Ok(())
    })?;
    Ok(Json(json!({ "id": id, "in_portfolio": req.on })))
}

#[derive(Deserialize)]
struct StarReq {
    on: bool,
}

/// `POST /api/scripts/{id}/star`: sets or clears a card's favourite mark. It is not an
/// edit: `version` and `updated_at` stay as they were.
async fn star(
    _: Owner,
    State(st): State<AppState>,
    Path(id): Path<i64>,
    Json(req): Json<StarReq>,
) -> ApiResult<Json<serde_json::Value>> {
    st.db.with(|conn| stars::set(conn, "scripts", id, req.on))?;
    Ok(Json(json!({ "id": id, "starred": req.on })))
}

/// Archives a card from any column; it keeps its column and returns there on restore.
async fn archive(
    _: Owner,
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> ApiResult<Json<serde_json::Value>> {
    let n = st.db.with(|conn| {
        let now = time::now_utc();
        conn.execute(
            "UPDATE scripts SET archived_at = ?1, updated_at = ?1 WHERE id = ?2 AND archived_at IS NULL",
            (now, id),
        )
    })?;
    if n == 0 {
        return Err(ApiError::not_found());
    }
    Ok(Json(json!({ "id": id })))
}

/// Runs once at startup after migrations: stores `pages` for every script that has none
/// yet (rows from before migration 350). Idempotent: with nothing to do it reads no bodies.
pub fn startup(state: &AppState) {
    if let Err(e) = state.db.with(backfill_pages) {
        eprintln!("could not store script page counts: {e}");
    }
}

fn backfill_pages(conn: &mut Connection) -> rusqlite::Result<()> {
    let todo: Vec<(i64, bool, String)> = conn
        .prepare("SELECT id, is_bit, body FROM scripts WHERE pages IS NULL AND col <> 'ideas'")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    if todo.is_empty() {
        return Ok(());
    }
    let tx = conn.transaction()?;
    for (id, is_bit, body) in todo {
        tx.execute(
            "UPDATE scripts SET pages = ?1 WHERE id = ?2",
            (Form::stored_pages(is_bit, &body), id),
        )?;
    }
    tx.commit()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn note_round_trip() {
        let (t, b) = split_note("Gym for ghosts\nINT. GYM\n\nA ghost lifts.");
        assert_eq!((t, b), ("Gym for ghosts", "INT. GYM\n\nA ghost lifts."));
        assert_eq!(
            join_note(t, b),
            "Gym for ghosts\nINT. GYM\n\nA ghost lifts."
        );
        assert_eq!(split_note("One line"), ("One line", ""));
        let back = join_note("One line", "");
        assert_eq!(split_note(&back), ("One line", ""));
    }

    #[test]
    fn excerpts_are_short_and_flat() {
        assert_eq!(excerpt("Title only"), "");
        assert_eq!(excerpt("T\n a\n\n b "), "a b");
        assert!(excerpt(&format!("T\n{}", "x ".repeat(200))).ends_with('…'));
    }

    #[test]
    fn only_neighbours() {
        assert_eq!(neighbours(0), "Legs");
        assert_eq!(neighbours(1), "Ideas or Drafts hell");
        assert_eq!(neighbours(3), "Drafts hell");
    }
}
