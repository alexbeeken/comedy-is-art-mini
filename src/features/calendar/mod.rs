//! Writing calendar: month grid, day detail, practice/performance log, weekly routine.

mod api;
mod view;

use askama::Template;
use axum::extract::{Path, Query, State};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, patch, post};
use axum::Router;
use serde::Deserialize;

use crate::app::AppState;
use crate::core::auth::Owner;
use crate::core::error::{ApiError, ApiResult, PageError, PageResult};
use crate::core::page::{render, Page};
use crate::core::paging::PageQuery;
use crate::core::time;
use view::{DayDetail, EventForm, Month, RoutineForm};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/calendar", get(calendar))
        .route("/calendar/day/{day}", get(day_fragment))
        .route("/calendar/day/{day}/sessions", get(day_sessions))
        .route("/calendar/routine", get(routine_page))
        .route("/api/calendar/events", post(api::create_event))
        .route(
            "/api/calendar/events/{id}",
            patch(api::update_event).delete(api::delete_event),
        )
        .route("/api/calendar/routine", post(api::create_routine))
        .route(
            "/api/calendar/routine/{id}",
            patch(api::update_routine).delete(api::delete_routine),
        )
}

#[derive(Deserialize)]
struct CalQuery {
    month: Option<String>,
    day: Option<String>,
    /// Prefill for the performance form (used by the stage view's "Log this performance").
    title: Option<String>,
    minutes: Option<String>,
    focus: Option<String>,
}

#[derive(Template)]
#[template(path = "calendar/index.html")]
struct IndexTpl {
    page: Page,
    month: Month,
    detail: Option<DayDetail>,
    new_forms: Vec<EventForm>,
}

#[derive(Template)]
#[template(path = "calendar/day.html")]
struct DayTpl {
    detail: DayDetail,
}

#[derive(Template)]
#[template(path = "calendar/routine.html")]
struct RoutineTpl {
    page: Page,
    rows: Vec<RoutineForm>,
    new_row: RoutineForm,
}

async fn calendar(
    _: Owner,
    page: Page,
    State(state): State<AppState>,
    Query(q): Query<CalQuery>,
) -> PageResult {
    let today = time::today_date();
    let first = match q.month.as_deref() {
        None | Some("") => view::month_start(today),
        Some(m) => view::parse_month(m)
            .ok_or_else(|| PageError::bad_request("The month must look like 2026-12."))?,
    };
    let selected = q
        .day
        .as_deref()
        .filter(|d| d.len() == 10)
        .and_then(time::parse_day);
    let goal = page.goal_minutes;
    let (month, detail) = state.db.with(|conn| -> rusqlite::Result<_> {
        let month = view::build_month(conn, first, today, goal, selected)?;
        let detail = match selected {
            Some(d) => Some(view::build_day(conn, d, today)?),
            None => None,
        };
        Ok((month, detail))
    })?;
    let form_day = selected.unwrap_or(today);
    let mut performance = EventForm::blank("performance", form_day, today);
    if let Some(title) = q.title.as_deref().filter(|t| !t.trim().is_empty()) {
        performance.title = title.trim().chars().take(255).collect();
        performance.minutes = q
            .minutes
            .as_deref()
            .and_then(|m| m.parse::<u32>().ok())
            .filter(|m| (1..=1440).contains(m))
            .map(|m| m.to_string())
            .unwrap_or_default();
        if let Some(f) = q
            .focus
            .as_deref()
            .filter(|f| view::FOCI.iter().any(|(k, _)| k == f))
        {
            performance.focus = f.to_string();
        }
        performance.prefilled = true;
    }
    let new_forms = vec![EventForm::blank("practice", form_day, today), performance];
    render(&IndexTpl {
        page: page.at("/calendar", "Calendar"),
        month,
        detail,
        new_forms,
    })
}

async fn day_fragment(
    _: Owner,
    State(state): State<AppState>,
    Path(day): Path<String>,
) -> Response {
    let Some(d) = Some(&day)
        .filter(|d| d.len() == 10)
        .and_then(|d| time::parse_day(d))
    else {
        return ApiError::bad_request("The day must look like 2026-12-01.").into_response();
    };
    let today = time::today_date();
    match state.db.with(|conn| view::build_day(conn, d, today)) {
        Ok(detail) => match (DayTpl { detail }).render() {
            Ok(html) => Html(html).into_response(),
            Err(e) => ApiError::internal(e).into_response(),
        },
        Err(e) => ApiError::from(e).into_response(),
    }
}

#[derive(Template)]
#[template(path = "calendar/sessions_more.html")]
struct SessionsMoreTpl {
    sessions: Vec<view::SessionRow>,
    more: Option<String>,
}

/// `GET /calendar/day/{day}/sessions?after=…`: a day's later timer sessions (HTML).
async fn day_sessions(
    _: Owner,
    State(state): State<AppState>,
    Path(day): Path<String>,
    Query(p): Query<PageQuery>,
) -> ApiResult<Response> {
    if day.len() != 10 || time::parse_day(&day).is_none() {
        return Err(ApiError::bad_request("The day must look like 2026-12-01."));
    }
    let limit = p.limit(view::DAY_SESSIONS, view::DAY_SESSIONS_MAX);
    let (sessions, more) = state
        .db
        .with(|conn| view::day_sessions(conn, &day, p.cursor().as_ref(), limit))?;
    Ok(Html(SessionsMoreTpl { sessions, more }.render()?).into_response())
}

async fn routine_page(_: Owner, page: Page, State(state): State<AppState>) -> PageResult {
    let rows = state.db.with(|conn| view::routine_rows(conn))?;
    render(&RoutineTpl {
        page: page.at("/calendar", "Weekly routine"),
        rows,
        new_row: RoutineForm::blank(),
    })
}
