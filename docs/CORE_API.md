# Core API quick reference for feature work

Read this with `docs/SPEC.md`. It lists what the scaffold already gives you. Open the files for exact signatures.

## Handlers and pages (`core::page`, `core::error`)

```rust
async fn page(_: Owner, page: Page) -> PageResult {
    render(&Tpl { page: page.at("/tape", "Tape") /* route, title */ })
}
```

- `Page` is an extractor with `mode`, `active`, `title`, `goal_minutes` and `page.asset("css/x.css")` (cache-busted URL).
- Templates: `{% extends "base.html" %}` with blocks `head`, `content`, `scripts`; the struct needs `page: Page`. Guest pages extend `guest_base.html` (extra block `bar`).
- `render(&impl Template) -> PageResult`. Errors: `ApiError` / `PageError` with `bad_request, unauthorized, forbidden, not_found, conflict, invalid (422), internal`; both convert from `rusqlite::Error` (no rows → 404). Result types `ApiResult<T>`, `PageResult`.
- Replace the stub helpers (`not_built…`) in your module; unbuilt APIs currently return 501.

## Auth (`core::auth`)

- Extractors: `Owner`, `Public`, `Viewer` (`Viewer::Owner` | `Viewer::Guest(GuestCtx { code_id, kind })`, `GuestKind::{Tech, Cowriter, Cast}`). A guest hitting an owner page is redirected to `/g`; an owner API returns 403.
- `hash_token`, `new_token(prefix, len)`, `new_session_token`, `hashes_equal` (constant time), `create_session(conn, viewer) -> token`, `delete_sessions(conn, SessionScope::{Token, AllOwner, GuestCode(id)})`, `session_cookie`, `clear_session_cookie`, `client_ip`, `rate_client(headers, peer, config) -> RateClient { ip, shared }` (sign-in rate limiting; `shared` = a proxy sent no usable `X-Forwarded-For`, see SPEC section 7, auth).
- Guest access: `access::can_read_script`, `access::can_read_show`, `access::scripts_for_guest`. Archived scripts are hidden from guests.

## Data (`core::db`, `core::time`, `core::limits`, `core::activity`)

- `state.db.with(|conn| …)`.
- `time::today()`, `now_utc()`, `fmt_day()` (`MM-DD-YY`), `parse_day`, `parse_utc`, `fmt_utc`.
- `limits::` constants plus `max_len(field, value, max)` and `required(field, value, max)` → `Result<(), ApiError>`.
- `activity::log(conn, Kind, Option<ref_id>)`.

## Bounded lists (`core::paging`, issue #85)

- Every list query has a `LIMIT`. Paged endpoints take `Query<PageQuery>` (`?after=&limit=`): `p.limit(default, max)` clamps, `p.cursor()` decodes the keyset `Cursor { keys, id }` (`Cursor::of(&[key], id).encode()`; `paging::real(f64)` for REAL keys). Fetch `limit + 1` rows and `paging::trim(&mut rows, limit)` says whether a next page exists; `paging::more_url(path, &[(k, v)], &cursor)` is its app path.
- Templates: `{% let more = x.more.clone() %}{% include "_more.html" %}` renders the Show more button (nothing when `None`) as the last child of the list; fragment endpoints render the next items plus `_more.html`.
- Helpers: `board_page` (a board column by `(position, id)`), `board_position` + `Place` (where a moved card lands), `DayLog::groups` / `day_entries` (day-group logs: groups a page, entries per group).

## Tests (`core::testing`)

- `TestApp::new()` (has an owner) / `TestApp::empty()` (no owner); `TestApp::with_base("/writing")` / `empty_with_base` serve under a base path (requests use app paths, responses carry the base; `.base()`); `TestApp::with_public_url("https://example.org/writing")` / `empty_with_url` take any public URL (clients send its origin as `Origin`). Clients: `.anon()`, `.owner()`, `.guest(kind, Option<show_id>, &[script_ids])`.
- Fixtures: `.add_script(title, stage, body)`, `.add_note(text)` (a sketch idea in Ideas), `.add_show(name, &[ids])`, `.guest_code(kind, show, scripts, expires_at)`, `.db()`.
- `Client`: `.get(path)`, `.post_form(path, &[(k, v)])`, `.api(Method, path, Option<Value>)` (sends `Origin` and `X-CIA` like `CIA.api`). Responses: `status`, `.json()`, `.location()`, `.header()`, `.redirects_to()`, `.is_denied()`.
- `TestApp` runs startup hooks, so a hook must not spawn tasks unless a tokio runtime is present.

## Front-end rules forced by the CSP

- Under a base path or https the CSP is scoped to the app's URL space (`Config::csp`): scripts only from `<base>/static/js/`, styles and images from `<base>/static/` and `<base>/theme/`, fonts from `<base>/theme/`, `fetch` and forms under `<base>/`. No third-party script anywhere (the tape page drives a plain YouTube iframe with `postMessage`).
- No inline `<script>`, no `style=""` attributes. Progress bars take `data-w="62"` (percent).
- Board stickies are `div.sticky[data-id]` inside `.col[data-col]`, never `<button>` (`CIA.board` adds a "Move to" control inside each).
- `core.js` auto-wires: `data-modal="url"` (opens the shared `<dialog id="modal">`), `[data-close]`, `[data-reveal]` inside `[data-row]` (click a row to show its actions), `data-max="255"` (counter; `CIA.counter(input, n)` again on the same input only changes the limit). Events on `document`: `cia:modal-opened`, `cia:modal-closed`.
- Fonts are system fallbacks; no web fonts.
- `X-CIA: 1` is required on non-GET `/api/*`; use `CIA.api`.
- The app may run under a base path (SPEC section 2). Templates and handlers write root-absolute app paths (`href="/x"`, `Redirect::to("/x")`, `Path=/`) and `core::base` adds the base on the way out. Scripts never put a root-absolute path into `fetch`, `location`, `href` or `src` directly: use `CIA.url('/x')`, `CIA.api` or `CIA.openModal` (enforced by `tests/base_path.rs`). `data-*` attributes carry app paths.

## Routes that belong to core

`/mode/{mode}` (sets `cia_mode`, redirects), `/healthz`, `/static/*`, and in debug builds only `/dev/signin`.
