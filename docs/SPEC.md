# Comedy is Art — build spec

Single-user, self-hosted comedy writing practice app. Rust + SQLite, built for a Raspberry Pi Zero 2 W running DietPi next to other programs. Text and JSON only. License: AGPL-3.0.

The approved designs are in [`docs/design/index.html`](design/index.html) (open it in a browser; several frames are working prototypes). Section anchors: `#signin #home #questions #modes #standup #sketch #cues #tech #memorizer #guests #casting #timer #calendar #limits`. The CSS in that file (the `--m-*` tokens and the `.app` frame rules) is the source for the app's look, called **Lagom**. When this spec and the design disagree, this spec wins.

## 1. Principles

- Comedy is a daily practice. The app opens on Home, which shows today's two tasks.
- Everything is dated. Dates display as `MM-DD-YY` (`12-01-26`).
- Minimal, blog-like, light theme. White page, black text, hairlines, blue (`#0058A3`) for links and active items, yellow (`#FFDB00`) only for things worth marking (stickies use pale yellow `#FFF1A0`, sketch stickies pale blue `#DCEBFA`).
- Left navigation on every owner page. Phone: nav folds to a top bar.
- **Collapsed-list rule:** any page that is only a log or list (question log, archive, comment sessions) renders as date groups using `<details class="day">`, closed by default, with a count in the summary. Pages you act on (boards, Home) stay open.
- Row actions on log entries are hidden until the entry text is clicked.
- **Bounded lists** (issue #85): no page or API response carries an unbounded number of rows. Every list query has a `LIMIT`, and every paged endpoint takes `?after=<cursor>&limit=<n>` and clamps `limit` to its maximum. Paging is keyset (`WHERE (sort_key, id) < (?, ?) ORDER BY … LIMIT n`), never `OFFSET` (`core::paging`). The first page is server-rendered; a **Show more** button (`templates/_more.html`, `data-more` = the next page's URL, a real button, 44px on phones, no infinite scroll) fetches the next page as an HTML fragment and `CIA.more` appends it (JSON lists use `CIA.moreButton`). Counts in headings and summaries ("12 answers", column counts, "n of 100") are true totals, never the number loaded. Nothing becomes unreachable: what is not on the first page is reached by Show more, its day group, search, or the archive.
  - Boards (stand-up and sketch): 30 cards per column, Show more per column.
  - Ideas wall: 100 per day, then Show more; "Earlier walls": the 30 most recent days, then Show more (a day's wall opens on its own page).
  - Day-group logs (Inspiration answers, tape list): 30 groups a page; a group renders its first 30 entries and its own Show more for the rest. Archive: 50 rows a page, searched on the server across everything; a day split across pages joins one group. Comment sessions: 20 a page. Calendar day: 50 timer sessions, then Show more (the day's minutes are a SQL sum). Timer panel: today's latest 20 sessions and a link to the calendar day for all.
  - Guest codes and the cowriter script picker: 30, then Show more. Shows: 30, then Show more; with more than 30 scripts to add, a show's "Add a script" menu becomes a server search (30 at a time). Portfolio: 30. Sets: the "add a joke" picker and the backlog: 30, then Show more (search on the server once there are more than 30 jokes). Manage questions: 500 (the seed is about 400).
  - Home statistics and the calendar month are aggregate queries over a date range; the streak walks active days newest first and stops at the first gap.
  - Lists that are small by nature are capped where they are made (the request is refused with 422 past the cap) and read with the same `LIMIT`: notes per tape 1,000 (the tape view follows playback, so it lists them all), events per calendar day 100, weekly routine 200, scripts per show 100, sets 100, jokes per set 200, passkeys 50, comments per submitted session 200. A guest code's show menu offers the 100 most recent shows.
- Light footprint: no Node, no bundler, no JS framework, no background workers except where stated.

## 2. Stack

- Rust stable, edition 2021. Binary name `comedy`, crate `comedy-is-art`.
- `axum` on a **current-thread** `tokio` runtime. `rusqlite` with `bundled` SQLite, WAL mode, `foreign_keys=ON`.
- `askama` templates compiled into the binary. Static files embedded with `rust-embed` and served at `/static/…` with long cache headers and a build hash query string.
- Plain JavaScript files loaded with `<script defer>`. No inline scripts or styles (CSP forbids them).
- `chrono` for time. Timestamps are UTC ISO-8601 text (`2026-12-01T19:20:00Z`). `day` columns are local-date text `YYYY-MM-DD` from `core::time::today()`.
- Targets: `aarch64-unknown-linux-gnu` (primary, DietPi 64-bit) and `armv7-unknown-linux-gnueabihf`. Never require system OpenSSL; use rustls or pure-Rust crypto.
- Memory target: under ~20 MB resident. Avoid large in-memory caches.

### Configuration (environment variables)

| Variable | Default | Meaning |
|---|---|---|
| `COMEDY_DATA_DIR` | `./data` | Holds `comedy.db` and `secret.key` (both created `0600`) |
| `COMEDY_BIND` | `127.0.0.1:8087` | Listen address. Stays on localhost behind Caddy |
| `COMEDY_PUBLIC_URL` | `http://localhost:8087` | Public URL. Its origin drives `Secure` cookies, the WebAuthn rpId and expected origin and the CSRF check; the whole URL is the OAuth redirect base. An optional path (`https://example.org/writing`) is the **base path**: see below |
| `COMEDY_ANDROID_CERT` | none | SHA-256 fingerprint(s) of the certificate the Android app is signed with (`AA:BB:…`, comma separated). When set, `/.well-known/assetlinks.json` ties package `org.comedyisart.app` to this site (`handle_all_urls`, `get_login_creds`), so the app can use the site's passkeys. A malformed value stops the app at startup |

**Base path.** The app can be served under a path behind a reverse proxy that strips it (`deploy/nginx-subpath.example`). Routes, handlers and templates keep using root-absolute app paths (`/sketch/scripts`); one outermost response layer (`core::base`) adds the base to everything sent out: `Location` headers, cookie `Path` (`Path=/writing/`, so other apps on the host never get them), root-absolute `href`/`src`/`action`/`formaction`/`poster` in `text/html` (plus `data-base` on `<html>`), and `url(/...)` in served CSS (the theme stylesheet's ETag includes the base). Scripts build every URL with `CIA.url(path)`, which `CIA.api` and `CIA.openModal` call; `data-*` attributes hold app paths. The path must be segments of `[A-Za-z0-9._-]`; anything else stops the app at startup. With no path, output is unchanged.

## 3. Repo layout and the parallel-work rules

```
Cargo.toml
migrations/001_core.sql            full schema below
migrations/1NN_<feature>.sql       one reserved file per feature (starts as a comment)
seeds/                             questions.txt, improv.json
src/main.rs                        CLI (serve | reset-code), startup
android/                           the Android app: a WebView shell for the server (docs/ANDROID.md)
src/app.rs                         AppState, router assembly, middleware
src/core/                          db, time, auth extractors, page, activity, limits, error, testing
src/features/<feature>/mod.rs      pub fn router() -> Router<AppState>
templates/base.html                layout: nav (shared pages, mode folders), phone drawer
templates/<feature>/*.html
static/css/base.css                shared structure; colours, fonts and shapes come from theme tokens
themes/<name>/                     theme packages: theme.json, theme.css, assets/ (docs/THEMING.md)
static/css/<feature>.css
static/js/core.js                  window.CIA helpers
static/js/<feature>.js
tests/<feature>.rs                 integration tests
docs/
```

Feature modules: `auth, settings, home, questions, tape, calendar, journal, google, standup, scripts, editor, shows, guests, comments, memorizer, improv, sets, archive, portfolio`.

**Rules that keep parallel work from colliding. Follow them exactly.**

1. A feature issue edits only: its `src/features/<feature>/`, `templates/<feature>/`, `static/css/<feature>.css`, `static/js/<feature>.js`, `tests/<feature>.rs`, its reserved migration file, and any seed file the issue names.
2. Do not edit `Cargo.toml`, `Cargo.lock`, `src/app.rs`, `src/core/**`, `templates/base.html`, `static/css/base.css`, `static/js/core.js` or `migrations/001_core.sql` unless the issue says you own them. If you need a change there, make the smallest possible one and call it out at the top of the PR description.
3. Every dependency a feature needs should already be in `Cargo.toml`. If one is missing, add it and say so in the PR.
4. Every module, route and nav link already exists as a stub. Replace the stub; do not rename routes.
5. Schema is fixed in `001_core.sql`. A feature that needs more tables puts them in its reserved migration file.

## 4. HTTP conventions

- HTML pages at the routes in section 7. JSON APIs under `/api/<feature>/…`. HTML fragments for modals under the feature's page prefix, ending in `/modal`.
- JSON errors: `{"error":"human sentence"}` with 400/401/403/404/409/422. Validation failures are 422.
- **Auth (default deny).** Every handler takes one of the extractors from `core::auth`:
  - `Owner` — a valid owner session. Otherwise redirect to `/signin` (pages) or 401 (API).
  - `Viewer` — `Viewer::Owner` or `Viewer::Guest(GuestCtx { code_id, kind })` where kind is `Tech | Cowriter | Cast`.
  - `Public` — only for `/signin` (and its `/signin/pin`, `/signin/finish` steps, which act on a pending session), `/setup`, `/static`, `/theme`, `/healthz`, `/.well-known/assetlinks.json`.
  - Script and show access for guests always goes through `core::auth::access` (`can_read_script`, `can_read_show`, `scripts_for_guest`). Never hand-roll a guest check.
- **Sessions.** Cookie `cia_session` = 32 random bytes, base64url. DB stores only SHA-256 of it. `HttpOnly; SameSite=Lax; Path=/; Secure` when the public URL is https (`Path=<base>/` under a base path). Owner sessions last 30 days; a pending one (PIN or password still owed, `sessions.pending`) lasts 10 minutes and is no session to any extractor. Guest sessions end when their code expires or is revoked.
- **CSRF.** Middleware rejects any non-GET/HEAD request whose `Origin` (or, if absent, `Sec-Fetch-Site`) is not same-origin. `Origin` must equal the public origin exactly (scheme, host, port); only with a plain-http public URL (development) is `http://<Host>` also accepted. `CIA.api()` also sends `X-CIA: 1`, which the middleware requires on `/api/*`.
- **Security headers** on every response: `Content-Security-Policy`, `X-Content-Type-Options: nosniff`, `Referrer-Policy: same-origin`, `Cross-Origin-Opener-Policy: same-origin`, `Cross-Origin-Resource-Policy: same-origin`. The CSP (`Config::csp`) is `default-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'` for plain http at a domain root (development, first setup). With a base path or https it is limited to the app's own URL space, because the origin may hold other apps: with `P` = public URL + `/`, `default-src P; script-src Pstatic/js/; style-src Pstatic/ Ptheme/; img-src Pstatic/ Ptheme/; font-src Ptheme/; connect-src P; object-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action P`. Only the tape page widens it, by `frame-src https://www.youtube-nocookie.com` alone; no third-party script is ever loaded.
- Never log secrets, codes, tokens or cookie values.

## 5. Front-end conventions

`templates/base.html` gives every owner page: the left nav (below), a `content` block, and `head`/`scripts` blocks for feature CSS/JS. Guest pages use `templates/guest_base.html`: a slim top bar, no nav.

Every page template takes a `page: Page` (`core::page`) carrying the mode and the active nav item.

**Nav.** One fixed list, the same on every owner page, sticky to the viewport:

1. Home `/` (emphasised), Ideas `/ideas`, Inspiration `/inspiration`, Calendar `/calendar`, Journal `/journal`, Tape `/tape`
2. a hairline
3. three folders, each a `<details>` that opens and closes on click (several can be open), its pages indented under it:
   - Stand-up: Board `/standup/board`, Sets `/standup/sets`, Archive `/standup/archive`
   - Sketch: Board `/sketch/board`, Shows `/sketch/shows`, Portfolio `/sketch/portfolio`, Guest codes `/sketch/guests`, Archive `/sketch/archive`
   - Improv: Games `/improv/games`, Warm-ups `/improv/warmups`, Suggestions `/improv/suggestions`
4. Settings `/settings`, small, pinned to the bottom

The folder holding the current page is always rendered open and carries a "you are here" mark; the current link has `aria-current="page"`. Other folders open as this browser left them: `static/js/nav.js` writes the open folders to the `cia_nav` cookie (`standup.improv`, or `none`) whenever one is toggled, and the server renders them `open`. With no `cia_nav` yet, the current mode's folder is open.

On phones (700px and narrower) the nav is a slim top bar with **Menu**. Menu opens the same list as a drawer from the left over a dimmed page; it closes with its Close link, Escape or a tap outside, moves focus into the drawer and back to Menu, makes the page behind inert and stops it scrolling. Without JS, Menu and Close are plain `#nav-list` / `#main` links and the drawer opens on `:target`.

**Modes.** `standup | sketch | improv`. There is no mode switch. The current mode (the Notebook theme's doodle) is the mode of the last mode page visited: any successful HTML `GET` under `/standup`, `/sketch` or `/improv` stores it in the `cia_mode` cookie (middleware `core::page::remember_mode`); shared pages leave it alone. Default `standup`. `/mode/{mode}` still works for old bookmarks: it sets the cookie and opens the mode's first page.

**Theming.** Every element carries `data-ui` and `data-ui-kind` (and `data-state` / `data-variant` where they apply) from the registry in [`docs/THEMING.md`](THEMING.md); scripts tag what they create with `CIA.ui()`. One theme (`settings.theme`, default `notebook`) is active for the whole install.

**Shared CSS components** in `base.css` (class names match the design file): `.btn`, `.btn.primary`, `.seg`, `.field`, `.sticky`, `.badge`, `.board`/`.col`, `.wall`, `.modal` (on `<dialog>`), `details.day`, `.banner`, `.tag`, `.meta`, `.sec`, `.track`, `.dt` (big date heading), `.kicker`.

**`window.CIA` helpers** in `core.js`:

- `CIA.url(path)` → the app path as a URL under the base path (section 2). Every fetch, navigation or `href` a script builds goes through it, or through `CIA.api` / `CIA.openModal`, which call it.
- `CIA.api(method, path, body?)` → parsed JSON; throws `Error(message)` on non-2xx.
- `CIA.openModal(path)` → shows the shared `<dialog id="modal">` at once with `data-state="loading"` and a "Loading…" line, fetches the HTML fragment into it, fires `cia:modal-opened` once the content is in, and returns the dialog. A repeat open of the path still loading is ignored and a stale response is dropped; on an error the dialog closes and the promise rejects. `CIA.closeModal()`. Dispatches `cia:modal-closed` on `document` (not when closed before anything was shown).
- `CIA.board(rootEl, { onMove(id, toCol, beforeId|null, place), adjacent })` → pointer-based drag and drop for `.sticky[data-id]` inside `.col[data-col]`, plus a "Move to" menu on each sticky for touch and keyboard. With `adjacent: true` (the sketch board) only the neighbouring column(s) are drop targets and menu entries. Columns may be partly loaded: `place = { before, after, top }` names the loaded neighbour the card landed next to (the next card; else the previous one; else the top), and move APIs take `{col, before_id, after_id, top}` and place the card strictly between that neighbour and the next card in `(position, id)` order, loaded or not (`paging::board_position`). "Move to" puts the card at the top of the target column. A column's count is its true total (cards in the DOM plus `data-unloaded`); with the Starred filter on it reads "3 of 12" (`data-hidden` is what the filter holds back).
- `CIA.more(button)` / `<button data-more="/x/more?after=…">` → Show more: fetches the next page (an HTML fragment), inserts it before the button, replaces the button with the fragment's own (none = the end), skips elements whose `data-id` is already in the list and joins a `details[data-day]` already there; fires `cia:more-loaded` (`detail.added`) on the list. `CIA.moreButton(path, render)` is the same button for a JSON list (`{ items, next }`).
- `CIA.autosave(fn, ms = 2000, statusEl)` → debounced saver that updates a `[data-save-status]` element with `Saving…` / `Saved` / `Not saved, retrying` and the matching `data-state` (`saving`, `saved`, `error`), which the theme draws as a yellow, green or red badge. `.flush()` saves now and resolves to whether it saved; `.cancel()` stops it. A saver made while a modal is open fires `cia:saved` (`detail.url`, the modal's path) on `document` after each save.
- `CIA.queue()` → `{ push(task) }`: runs tasks one at a time, in order. Add boxes clear at once, show the new item with `data-state="pending"` and send through a queue, so quick submissions are neither dropped nor doubled; on failure the item goes and the text returns to the box if it is still empty.
- `CIA.counter(inputEl, max)` → shows `n / max` near the limit and enforces `maxlength`.
- `CIA.fmtDay('2026-12-01')` → `12-01-26`.
- `CIA.ui(el, name, kind, variant?)` → tags an element a script creates for themes and returns it; `CIA.state(el, token, on)` adds or removes one `data-state` word.

**Activity log.** When a feature changes something the calendar should mention, call `core::activity::log(conn, kind, ref_id)`. It is idempotent per `(day, kind, ref_id)`. Kinds: `sticky_added, joke_tightened, pitch_added, script_started, script_edited, script_finalized, answer_saved, tape_note_added, memorized`.

## 6. Data model (`migrations/001_core.sql`)

All tables `STRICT`. `id INTEGER PRIMARY KEY`. `created_at`/`updated_at` are UTC text. Text limits are enforced by `CHECK(length(col) <= N)`.

```
settings(key PK, value)                         -- setup_done, question_cycle_started_at, …
auth_owner(id=1, code_hash BLOB, created_at)
auth_secrets(kind 'password'|'pin' PK, salt BLOB, hash BLOB, mem_kib, passes, failures, locked_until NULL, updated_at)
passkeys(id, credential_id BLOB UNIQUE, public_key BLOB, sign_count, label<=60, created_at, last_used_at, phone 0|1)
sessions(token_hash BLOB PK, role 'owner'|'tech'|'cowriter'|'cast', guest_code_id→guest_codes CASCADE NULL,
         created_at, expires_at, last_seen_at, pending 'pin'|'finish' NULL)
guest_codes(id, kind 'tech'|'cowriter'|'cast', code_hash BLOB UNIQUE, label<=60 NULL, show_id→shows CASCADE NULL,
            created_at, expires_at, revoked_at NULL, last_used_at NULL)
guest_code_scripts(guest_code_id→guest_codes CASCADE, script_id→scripts CASCADE, part<=255 NULL, PK(both))
            -- cowriter: the hand-picked scripts. cast: the default part per script.
secrets(name PK, nonce BLOB, ciphertext BLOB)   -- encrypted with data/secret.key

stickies(id, kind 'observation'|'joke', col 'observation'|'joke'|'tightened'|'done', text<=500, position REAL, edited_day NULL,
         day, created_at, updated_at, archived_at NULL, source_answer_id→answers SET NULL NULL)
sticky_versions(id, sticky_id→stickies CASCADE, day, text<=500, word_count, created_at, UNIQUE(sticky_id, day))
sets(id, name<=255, created_at)
set_items(set_id→sets CASCADE, sticky_id→stickies CASCADE, position REAL, PK(both))

pitches(id, text<=255, col 'ideas'|'legs'|'ready', position REAL, day, created_at, updated_at, archived_at NULL,   -- legacy: read by migration 300 only
        source_answer_id→answers SET NULL NULL)
scripts(id, pitch_id→pitches SET NULL NULL, title<=255, body<=100000 DEFAULT '', stage 'first'|'middle'|'final',
        position REAL, version INTEGER DEFAULT 1, first_draft_day, finalized_day NULL, in_portfolio 0|1,
        created_at, updated_at, archived_at NULL,
        -- migration 300 (the sketch board):
        is_note 0|1 (1 only with stage 'first'), col (generated: is_note → 'ideas', first → 'legs',
        middle → 'drafts', final → 'ready'), pitch_day NULL, ready_snapshot_id→script_snapshots SET NULL NULL,
        -- migration 340 (bits): is_bit 0|1 (how `body` is read: 0 a script, 1 a bit; dormant while a note)
        -- migration 350: pages INTEGER NULL = stored page count of `body` read in its form (Form::stored_pages);
        --   NULL for a note and until the startup backfill (scripts::startup) has filled it. Written by every
        --   statement that sets `body` or `is_bit` (editor save, bit switch, Ideas→Legs; Legs→Ideas sets NULL).
        --   Lists (board, portfolio, shows) read it instead of the body and count from the body only if it is NULL.
script_days(script_id→scripts CASCADE, day, PK(both))    -- the badge: distinct local days the script text changed
shows(id, name<=255, show_day NULL, created_at)
show_scripts(show_id→shows CASCADE, script_id→scripts CASCADE, position REAL, PK(both))
comment_sessions(id, guest_code_id→guest_codes SET NULL NULL, author<=60 NULL, submitted_at)
comments(id, session_id→comment_sessions CASCADE, script_id→scripts CASCADE, quote<=1000, start_offset, end_offset,
         text<=255, resolved_at NULL)
-- script_snapshots (migration 220/comments) also carry is_bit 0|1 (340): the form the text had when taken.
memorizer_progress(script_id→scripts CASCADE, part<=255, target INTEGER, chunk INTEGER, updated_at, PK(script_id, part))

questions(id, text<=255 UNIQUE, builtin 0|1, retired_at NULL, created_at)
answers(id, question_id→questions SET NULL NULL, question_text<=255, text<=255, day, created_at,
        promoted_to 'observation'|'idea' NULL, sticky_id→stickies SET NULL NULL, pitch_id→pitches SET NULL NULL)

timer_sessions(id, day, started_at, ended_at NULL, last_heartbeat_at, focus 'standup'|'sketch'|'improv'|'none', seconds NULL)  -- history only: the writing timer was removed; nothing writes it, only Google sync reads it
note_days(script_id, day)                        -- days a sketch idea's text changed (for the streak)
events(id, day, kind 'writing'|'performing', title<=255, minutes NULL, focus, notes<=2000 DEFAULT '', planned 0|1,
       start_time NULL, created_at, updated_at)
routine(id, weekday 0-6 (0=Sunday), start_time NULL, title<=255, minutes, focus, created_at)
activity(id, day, at, kind, ref_id NULL, UNIQUE(day, kind, ref_id))

tapes(id, youtube_id, title<=255, day, created_at)
journal_entries(day PK 'YYYY-MM-DD' local, body<=100000, updated_at)
tape_notes(id, tape_id→tapes CASCADE, seconds INTEGER, text<=1000, created_at, updated_at)
```

## 7. Features

Each heading names the module and the design anchor.

### auth + settings (`#signin`)
- **First run.** With no `auth_owner` row, every route redirects to `/setup`. At startup the app generates a 12-digit setup code (shown as `4821-7390-1166`), keeps only its hash in memory, and prints it to stdout/journal: `Setup code: … (valid 15 minutes)`. It is single use, expires after 15 minutes (a restart makes a new one), and attempts are rate limited.
- The setup form takes the setup code, a new **PIN** (twice) and a new **backup password** (twice). Both are validated first, so a bad one does not use up the code. Entering them creates the owner with that PIN and password, signs in, and offers "Add a passkey". After setup `/setup` returns 404 forever.
- **Sign-in is a passkey, then the PIN.** Every passkey, in a browser or in the Android app, only starts a **pending** session (`sessions.pending = 'pin'`, 10 minutes) that opens `/signin/pin` and nothing else; no extractor accepts it. The right PIN makes it a full session.
- **The PIN once a day per device** (`migrations/390_pin_grants.sql`). A right PIN typed after a passkey leaves a grant: cookie `cia_pin` = 32 random bytes, base64url (`HttpOnly; SameSite=Strict; Secure` on https; `Max-Age` 24 hours), of which `pin_grants` stores only the SHA-256, with the passkey that signed in (`sessions.passkey_id` carries it through the pending session) and an `expires_at` 24 hours after the PIN was typed, never extended. A passkey sign-in that presents a live grant for that same passkey, whose assertion has the user-verified flag (fingerprint, face or screen lock), while the PIN is not locked, skips the PIN step and gets a full session at once; anything else goes to the PIN as before. The client asserts nothing: only the stored grant counts, and it is no session by itself. Grants end: all of them on a wrong PIN, a new PIN, a new password, "Sign out everywhere" and `reset-code`; that device's on sign-out; a passkey's when the passkey is removed (`ON DELETE CASCADE`). The password sign-in never writes one.
- **PIN.** 4 to 8 digits, Argon2id (19 MiB, 2 passes, own salt; the cost is stored with each hash, and a secret stored at a lower cost is hashed again at today's the next time it is entered correctly) in `auth_secrets`. Chosen at setup; changed at `/settings/pin`, which needs the password when a PIN already exists, and saving one lifts its lock.
- **Backup password.** 12 to 200 characters for a new one (one chosen when 8 was the minimum keeps working), not all one character or all digits, not starting with `cia_` or `cg_`, stored like the PIN. It stands in for the passkey, not for the PIN: when a PIN exists, a right password starts the same pending session a passkey does and the PIN page finishes it (it never starts a day without the PIN). It is the way in when no passkey is at hand. A forgotten PIN is replaced through `comedy reset-code`: the recovery code owes no PIN.
- **Sign-in page**: "Sign in with a passkey" button first, and a single field that accepts the backup password *or a guest code*. Owner → `/`. Guest → `/g`. Input shaped like a code (`cia_…`, `cg_…`) is never tried as the password, so a mistyped guest code cannot lock the owner out.
- **The lock** (password and PIN, each on its own). A wrong one locks it for 1 hour; each further wrong one in a row locks it for an hour longer (2, 3, …). While locked nothing is checked, and an attempt counts for nothing (neither towards the lock nor the per-IP limiter). A right one clears the count. The failure is recorded before the hash is computed, so racing requests get one check between them. The lock is in the database (`failures`, `locked_until`) and survives a restart. A locked password does not affect passkeys or guest codes. The password field is public, so anyone can start the password lock; the owner's ways past it are a passkey with the PIN, a known device, and `comedy reset-code`. **Known devices**: a signed-in owner's browser is given a `cia_device` cookie (random, 400 days, `HttpOnly`, `SameSite=Strict`; only its hash is stored, in `auth_devices`, at most 50) when it opens Home or Settings. A password entered with that cookie is checked against that device's own lock (same rule, its own count) instead of the shared one, so strangers' wrong passwords cannot lock the owner out of a browser they have used, and a stranger gains nothing: without the cookie they still meet the shared lock. Signing out everywhere, a new password and `reset-code` forget every device. Only someone who has passed a passkey can try a PIN, so a stranger cannot start the PIN lock.
- Guest codes and the recovery code: compare hashes in constant time (`subtle`). Rate limit failures per IP (in memory): 5 free, then exponential backoff to 15 min. Behind Caddy the client IP is the last `X-Forwarded-For` entry; trust it only when the peer is loopback, and only if it parses as an IP. A loopback peer without a usable one while the public URL is https or non-loopback means a misconfigured proxy: log a one-time warning, and treat that shared bucket so it can never lock the owner out (credentials in it are always checked and a correct one always gets in; only wrong ones are told to wait, and success does not reset it). A blocked address is never evicted from the limiter. After 50 wrong setup codes from all clients together the setup code is burned (logged); a restart prints a new one.
- **Passkeys** (WebAuthn, ES256): register from Settings, many per owner, labelled, removable. Sign-in is discoverable-credential, user verification preferred. rpId = host of `COMEDY_PUBLIC_URL`.
- **Android app** (`android/`, a WebView shell that marks its requests with `ComedyIsArtApp/` in the `User-Agent`; the mark only picks what is shown):
  - The **phone's passkey** is created from Settings inside the app, only once a PIN exists (`passkeys.phone = 1`, its own user handle so it sits beside a synced browser passkey). There is at most one: a new one replaces it. It is followed by the PIN like every passkey.
  - In the app the sign-in page shows only the passkey button once the phone has its passkey (`?password=1` brings the backup password field back), passkey sign-in names the phone's passkey in `allowCredentials`, and a sign-in lands on Settings until the phone's passkey exists.
  - `COMEDY_ANDROID_CERT` (the app's signing certificate fingerprints) makes the server answer `/.well-known/assetlinks.json`, which is what lets the app use the site's passkeys.
- **Finishing setup** (an install from before passwords and PINs, or after `reset-code`): when the owner lacks a password or a PIN, the recovery code `cia_` + 43 base62 chars (the former long code; SHA-256 in `auth_owner.code_hash`), the password, or a passkey (after its PIN, if there is one) signs in only to a pending session (`pending = 'finish'`) whose one page, `/signin/finish`, chooses what is missing and never replaces what exists. Once a password exists the code is dead.
- `comedy reset-code` (CLI, run on the Pi): removes the password, lifts both locks, prints a new recovery code, deletes all owner sessions and known devices. Passkeys and the PIN stay. Signing in with the recovery code asks for a new password and not for the PIN, so it is also the way to replace a forgotten PIN (Settings → PIN, with the new password).
- **Settings** `/settings`: passkeys, PIN (`/settings/pin`), backup password (`/settings/password`: current password, checked through the lock; saving signs out every other owner session), Android app (the phone's passkey), "Sign out everywhere", link to `/settings/google`.

### home (`#home`)
Date heading; **This week**: the calendar's seven days (Sunday to Saturday) holding today, drawn as the calendar draws them (the same `calendar/_cell.html`, each day linking to it in the calendar), with the week's totals of jokes, observations, pitches and movement above as the legend; beside the heading the **streak**: consecutive days, ending today or yesterday, on which at least one sticky or sketch card was created (`stickies.day`, `scripts.pitch_day`), edited (`sticky_versions.day`, `script_days.day`, `note_days.day`) or moved (`card_moves.day`), computed by `calendar::view::streak`. Then in-progress counts for stand-up and sketch. There is no to-do list, no writing goal and no timer.

### questions (`#questions`)
The nav entry is **Inspiration** (`/inspiration`, redirects to the mode last used, cookie `cia_inspiration`). Both modes share a heading with a mode dropdown. Modes: Questions (`/inspiration/questions`, below; `/questions` redirects there) and Random words (`/inspiration/words`): two random words from `seeds/words.txt`, a Cycle button (`C`), and the ideas-wall entry form, which saves through `POST /api/standup/stickies` (no `answers` row). `GET /api/inspiration/words?not=a,b` returns two new words.

Questions mode: one random active question at a time; answer box (255, counter); three saves: observation (creates a `stickies` row, kind+col `observation`), idea (creates a sketch note at the end of the board's Ideas column; `answers.pitch_id` stays NULL), just log. All save an `answers` row. Saving keeps the same question on screen (one question can inspire many answers); only "Different question" swaps it, without counting. No repeats until every active question has been answered since `question_cycle_started_at`. Log below: date groups, closed; click an answer to reveal "Make it an observation / sketch idea" on logged ones. Manage list: add own questions, retire. Seed from `seeds/questions.txt`.

### calendar (`#calendar`)
Month grid, week starts Sunday. Per day: the tallies below, then performances and planned items (planned = dotted edge). The line above the grid reads "Active on N of M days · P performances" (a day is active when it has a tally). Click a day: "what you touched" (aggregated from `activity`). "Log writing" and "Log performing" forms write `events`; items can be planned ahead. `routine` rows appear as planned items on their weekday from today forward. **Tallies:** each day's cell also carries small coloured circles, a number in each and no words, for what was jotted down and worked on, so a day shows even with no logged practice. Colour says what is counted (the name is in the circle's title and aria-label; Black and White shows a letter instead): observations (yellow), jokes (coral) and pitches (blue) written that day (counted from `stickies.day` by `kind` and `scripts.pitch_day`, archived cards included) and **movement** (purple): how many times a card went to a different column on either board that day. The four always sit in the same order and place (jokes, observations, pitches, movement: a row of four, or two by two on a phone), a kind with nothing that day leaving its place empty. Every such move adds a `card_moves` row (`migrations/360_card_moves.sql`, written by `core::activity::moved` from the two move handlers; reordering within a column does not count; history before the table existed is seeded from the three moves the activity log recorded). A legend under the focus legend gives the month's totals and is the key; the day detail adds "Movement: N cards moved to a new column".

### google
One-way push into a calendar the app creates (scope `https://www.googleapis.com/auth/calendar.app.created`). The installer pastes their own OAuth client id/secret at `/settings/google`; secret and refresh token are stored only via `secrets` (ChaCha20-Poly1305, key in `data/secret.key`). Pushes: planned items and performances as events, routine as weekly recurring events, and one summary event per past day that has rows in `timer_sessions` ("Wrote 42 min"; the timer is gone, so this only keeps the summaries of old sessions in place). A small queue table with retry; run on a timer inside the process, never blocking requests. Uses `ureq` + rustls.

### journal (`/journal`, `/journal/{YYYY-MM-DD}`)
One free-text page per local day. Only today's page can be written (autosaved with `PUT /api/journal/{day}`; an empty page deletes the row); a day that has passed is final ("in ink"): the PUT answers 409 for a past day and 422 for a future or invalid one, and a page open across midnight switches to read-only on the first 409 (typing in the last second or so before that save can be lost). Past days are read-only; a blank one says "Blank page. Nothing got written down on MM/DD/YY."; `/journal/{future}` is 404. Earlier / Today / Later are plain links and "Go to" is a GET form (`/journal?go=MM/DD/YY`, redirecting to the day, or the same page with "Write it as MM/DD/YY.", "That date doesn't exist." or "That day hasn't happened yet."). `journal.js` caches `GET /api/journal?around=YYYY-MM-DD` (25 days: 24 before and the day when it is today, else 12 either side clamped at today), flips pages with `history.pushState` and fetches the next batch within 5 pages of an edge. The writing area is a whole number of 28px lines (at most 22) laid on the Notebook page's rules and settles on a line after scrolling, never while a button or finger is down.

### tape
Paste a YouTube link → tape page with the embedded player (a plain `youtube-nocookie.com` embed with `enablejsapi=1`, driven by the iframe `postMessage` protocol from `tape.js`; the IFrame API script is not loaded; messages are accepted only from the embed's origin and window) and a notes column that follows playback. One key pauses and stamps a note at the current second; clicking a note seeks. Store only the video id and text.

### improv
Three pages, each a shuffle button over a deck from `seeds/improv.json` plus an optional countdown. Nothing saved.

### standup (`#standup`)
- **Ideas** `/ideas` (a shared page in the top nav block right after Home; visiting it does not change the mode; `/standup/ideas` redirects here, keeping `?day=`): wall for a day (`?day=`, default today). Switch Observation|Joke|Pitch (remembered in the browser, chosen before creating), one input with Add / Enter, counter follows the type (observation 1000, joke 1000, pitch 100,000). Observation and Joke create a stand-up sticky via `POST /api/standup/stickies`; Pitch creates a sketch note via `POST /api/sketch/notes` (top of the sketch board's Ideas column; the same call as the board's add box). The wall lists everything created that day from all three types, newest first: stickies open the sticky modal, pitches (sketch cards whose `pitch_day` is that day, whatever column they are in now, shown by their first line or title) are pitch-coloured with a "Pitch" label and link to `/sketch/board`. The "n of 100" count and the "Earlier walls" day groups include pitches (archived ones excluded).
- **Board** `/standup/board`: columns Observation, Joke, Tightened, Set / Backlog (`done`). Same stickies as the wall. Drag between columns (`CIA.board`). **A text change brings a sticky to the top of its column** (`save_text` gives it a `position` above the first card, unless it is already first) and sets `stickies.edited_day` to today; saving unchanged text, a star or a shorthand moves nothing. The reply carries `moved`, and the page then moves the card (or fetches the board again under Bundles).
- **Stars** (`migrations/330_stars.sql`, `core::stars`): every sticky and sketch card has a star in its top corner (`stickies.starred`, `scripts.starred`; `POST /api/standup/stickies/{id}/star` and `POST /api/scripts/{id}/star` with `{on}`; `S` on a focused sticky). A star is not an edit and stays through moves, archive and restore. The ideas wall, the stand-up board and the sketch board each have one star at the top (`data-ui="star-filter"`, a link to `?show=starred|all`): an outline while everything shows, filled while only starred cards show. It carries no page text; its name is its `aria-label` and `title` ("Show starred only" / "Showing starred only. Show all"). The choice is remembered per view on the device in the `cia_starred` cookie. Starred hides the rest: columns read "3 of 12", "Earlier walls" lists only days with starred notes, and Show more URLs carry `starred=1`. A card that loses its star while the filter is on leaves the view. Moves made while filtered land next to the visible neighbour.
- **Bundles** (`core::bundles`): both boards have one stack icon next to the star (`data-ui="group-filter"`, a link to `?group=all|bundles`, no page text, named by its `aria-label` and `title`): filled for **Bundles** (the default), an outline for **Show all** ( the views set to Show all are remembered on the device in the `cia_flat` cookie). Under Bundles a column with more than 10 cards (after the Starred filter) shows today's cards in full under a "Today" line, then one pile per earlier day of this month and one per earlier month, newest first. A pile is the colour of the cards in it (`data-variant` carries `observation`, `joke`, `pitch` or `script`); one holding both yellow and blue cards is light purple (`mixed`, `--sticky-mixed`). A pile is a button with a label ("Wed 2 Dec", "November", "November 2025") and a count badge; it holds no cards until opened. `GET /standup/board/bundle` and `GET /sketch/board/bundle` (`col` plus `month=YYYY-MM`, `day=YYYY-MM-DD` or `from=YYYY-MM-DD`, with `starred=1` and `after`) serve a month's day piles or a day's cards, 100 per page. A stand-up sticky is filed under the day its text was last changed (`COALESCE(edited_day, day)`), so an old joke being refined shows with today's cards; `day` stays the day it was written, for the wall and the calendar; a sketch card under the date its label shows. Columns at or under 10 cards stay the plain paged list. After a move the board is fetched again and the open piles reopened, because the card may now belong inside a pile.
- **Limits**: 255 while in Observation, 500 from Joke on (including when a joke is added from the wall). Moving back keeps longer text but blocks adding.
- **Tags** (`migrations/410_tags.sql`, `features/standup/tags.rs`): observations and jokes carry free-text tags (`sticky_tags(sticky_id, tag)`; a tag exists while a sticky carries it). A tag is trimmed, lowercase, a leading `#` dropped, inner spaces collapsed, at most 30 characters; at most 20 per sticky. `PUT /api/standup/stickies/{id}/tags` with `{tags: [...]}` replaces the set; the sticky modal has the editor (Enter adds, the x removes, a `<datalist>` suggests every tag in use). On the board a sticky shows its first three tags as one quiet line of `#tag` links, then `+N`. The board's only tag control is the **Filter** button ("Filter · 2" while two are picked): it opens a modal (`/standup/board/filter/modal`; without JS the page `/standup/board/filter`) that lists every tag in use with its count as checkboxes, a search box once there are more than 8, and Apply, a GET form that submits `?tag=a&tag=b` to the board. Next to the button the picked tags show as `#tag ×` links that drop one, and Clear. A sticky must carry every picked tag (AND, at most 5). While filtering, the columns are flat (no bundles), read "3 of 12", and Show more URLs carry the `tag` params.
- **Cut/edit modal** (`/standup/stickies/{id}/modal`): opens from a sticky in Joke or later. Cut mode: click words to strike/restore; live count, % cut, seconds at 150 wpm, goal = half the starting count (yellow when reached). Edit mode: textarea. Toggle freely; Undo; Start over. Autosaves (3 s) the kept text to the sticky and upserts today's `sticky_versions` row. Close, or "Close and move to Tightened". Observation stickies open a plain edit box.


### scripts: the sketch board (`#sketch`)
`/sketch/board`: one board, columns **Ideas → Legs → Drafts hell → Ready**. `/sketch/pitches` and `/sketch/scripts` redirect here. Every card is one `scripts` row for its whole life.
- **Ideas**: the card is a note (`is_note = 1`, the whole text in `body`, `title` empty). Created by the board's one-line add box or the `/ideas` wall (`POST /api/sketch/notes`, 100,000, top of Ideas, logs `pitch_added`). Card: first line as title, a short excerpt, the day. Opens the note modal `/sketch/notes/{id}/modal`: a large textarea; Enter is a new line; Save or Cmd/Ctrl+Enter saves (`PUT /api/sketch/notes/{id}` `{text, base_version}`, verbatim, bumps `version`); autosave 3 s; Escape/Close keeps the text.
- **Legs**, **Drafts hell**: a script (stage `first` / `middle`). **Ready**: a finished script (stage `final`, what "finalized" meant): shows' tech and cast codes, portfolio and memorizer key off it. Script cards: title, date, pages, a badge with the number of distinct days the script text was edited (count of `script_days`); click opens the editor modal.
- **Script or bit.** A card past Ideas is a formatted script or a **bit** (one person talking, ordinary text; `scripts.is_bit`). `POST /api/scripts/{id}/bit` `{on, base_version}` (owner) switches it: 404 for a missing, archived or note card, 409 with the editor's stale message when `base_version` is not current; it sets `is_bit`, bumps `version` and `updated_at`, never touches `body`, adds no `script_days` row and logs nothing; the value it already has changes nothing. Returns `{id, is_bit, version, pages}`. `is_bit` stays on the row while the card is a note and applies again back in Legs. A bit's card says "started 12-01-26 · bit · 2 pages". Everywhere a script renders inside `.page` (print, guest read, cowriter and owner comment pages, tech view) and on the portfolio reader, a bit's wrapper carries class `bit` and `data-state="bit"` and `script.css` draws it as regular text.
- **Moving** (`POST /api/scripts/{id}/move` `{col, before_id}`) is the only way a card changes column: drag (desktop) or "Move to" (touch, keyboard). One column at a time either way (drag targets and the menu offer only the neighbours; any other move is 422); reordering within a column is fine. Ideas → Legs: title = the note's first line (trimmed; blank or over 255 is 422), script text = the rest, verbatim; logs `script_started`. Legs → Ideas: note = title + newline + script text (over 100,000 is 422). Moves never bump `version`, so a round trip with no edits gives back identical title and text. While a note, the card's versions, snapshots, comments, cues, guest shares, show places, memorizer progress and edit days stay stored but dormant: it is in no show list or guest list, owner script pages 404, a cowriter code lists it as "Unavailable for now". Drafts hell → Ready sets `finalized_day` and logs `script_finalized`. Ready → Drafts hell clears `finalized_day` and `in_portfolio`, keeps the show place (flagged "not ready" for the owner), and snapshots the text into `ready_snapshot_id`: tech and cast guests keep reading that copy until it is Ready again.
- Ready cards offer "Memorize" and "In portfolio". "Archive" on every card; it returns to its column on restore.
### editor (`#sketch`, `#cues`)
- Modal fragment with the script editor: Courier page, one block per line, each block typed as scene / action / character / dialogue / parenthetical / transition / cue. Type is inferred by Fountain rules and can be forced with Tab (cycles) or the type row; Enter picks the natural next type. Body is saved as **Fountain** text; forced types use Fountain's forced markers. Cues are stored as `[[CUE: text]]` on their own line, numbered by order.
- `PUT /api/scripts/{id}` `{body, title, base_version}` → bumps `version`, inserts today into `script_days` when the body changed (any column), logs `script_edited`. Autosave 3 s after the last change; on failure keep text in `sessionStorage` and retry.
- **Full screen**: same element expanded to the viewport; Exit button or Esc returns to the modal. No navigation.
- **Cues**: drag the cue chip between lines, then type a description (255). Drag to move. Phone: "Add cue here".
- **Print** `/sketch/scripts/{id}/print` (with/without cues): 12 pt Courier, standard margins, title page, page numbers, `break-inside: avoid` on speeches. **Export** `/sketch/scripts/{id}/export.fountain`.
- "Comments (n)" link to `/sketch/scripts/{id}/comments`.
- A segmented "Script | Bit" in the header switches the form: it saves pending text, calls `POST /api/scripts/{id}/bit`, then reopens the modal. **A bit** is edited in one plain textarea in the body font (no line types, no cue chip); Enter is a new line, Tab moves focus. "Add cue" inserts a `[[CUE: ]]` line at the caret. Saving, autosave, the `sessionStorage` stash, the stale banner and the counter are the script's. Print keeps the title sheet, page numbers and With / Without cues, with the body as regular text; Export serves the body as it is (no `Title:` line) as `<slug>.txt`.

### fountain (`src/core/fountain.rs`, owned by its own issue)
Every caller reads a card's text through `Form::of(is_bit)` (`Form::Script | Form::Bit`): `form.parse`, `form.parts`, `form.dialogue`, `form.page_count`. A **bit** (`parse_bit`): every non-blank line is one `Action` paragraph kept as typed (line ends trimmed); a line that is exactly `[[CUE: text]]` is still a numbered `Cue` and `===` a page break; nothing else is detected (no title page, notes or forced markers). Its `parts` is `["ME"]` (`fountain::ME`) when it has a line, and `dialogue` every paragraph as `ME`. For a script: `parse(&str) -> Vec<Element>`, `parts(&str) -> Vec<String>` (distinct character labels above dialogue; normalise by trim, uppercase, and stripping one trailing `(…)`; otherwise exact), `dialogue(&str) -> Vec<Line{part,text}>` (spoken text only: no headings, action, parentheticals, transitions or cues), `paginate(&[Element]) -> Vec<Page>` (about 55 lines a page), `page_count`, `render_html(&[Element], RenderOpts{cues})` (escaped; classes match the editor CSS).

### shows (`#sketch`, `#tech`)
Shows page: create a show (name, date), add scripts, drag to reorder; each line shows the script's column and pages, and "not ready" when it is not in Ready; total pages ≈ minutes. **Tech view** `/sketch/shows/{id}/tech` (owner) and `/g/shows/{id}/tech` (tech guest, Ready scripts only, as their last Ready text): one script page at a time via `fountain::paginate`, cues marked, prev/next (buttons and arrow keys), sketch N of M. Polls `GET /api/shows/{id}/versions` every 30 s; if a script's `version` changed, show the yellow "edited since you opened it — Refresh" bar. No live update.

### guests (`#guests`, `#casting`)
`/sketch/guests`: create and revoke guest codes. Code = `cg_` + 40 base62 chars, shown once, only its hash stored.
- **Tech**: 30 days, one show, Ready scripts only (a script moved back out of Ready shows its last Ready text, `access::ready_text`); read scripts, tech view.
- **Cowriter**: 1 day, hand-picked scripts (any column but Ideas); read, comment. Creating the code snapshots each picked script at its current `version` into `script_snapshots` (two codes at the same version share one row) and links it in `guest_code_snapshots`. The cowriter's `/g/scripts/{id}` and `/g/scripts/{id}/comment` render the snapshot's title and body, never the live script, with "Version N, as of MM-DD-YY" in the top bar. Tech and cast guests see the live Ready script (or its last Ready text). A snapshot is deleted when no code, no comment and no `scripts.ready_snapshot_id` references it.
- **Cast**: 30 days, one show, Ready scripts only (as for tech); read, memorizer. Optional name and a default part per script, chosen from the parts of each script in its form (`ME` for a bit).
A snapshot (`script_snapshots`, and `access::ready_text`) keeps the form the text had when it was taken, so a cowriter's page and comment highlights never shift when the live card is switched later.
Revoking deletes the code's sessions. Guest home `/g` lists what the guest may open; `/g/scripts/{id}` is a read-only rendering. Guests never receive owner pages.

### comments (`#guests`)
Cowriter page `/g/scripts/{id}/comment`: warning banner (exact text: "Comments will be lost forever if you close the page without submitting. Refreshing is ok."), optional name, select text → comment (255) attached to the highlight, list of own comments with Delete, bottom bar Submit / Start over / Cancel. Unsent comments live in `sessionStorage`. Submit posts the batch as one `comment_sessions` row; submitted comments are final for the guest. Cowriters never see anyone else's comments. Owner page `/sketch/scripts/{id}/comments`: sessions as collapsed groups ("Sam · 12-01-26 14:10 · 2 comments", or "(anonymous)"), each comment with its quote; same name twice = two sessions. Owner can resolve or delete. Each comment stores the `snapshot_id` the server takes from the code's link (never from the request). A session shows "on version N (MM-DD-YY)"; opening it shows the snapshot text with each comment's highlight at its stored offsets, and "Your script has changed since this version" when the live script's `version` is newer. Sessions with no snapshot (made before snapshots) show the quote and the "text has changed" flag instead.

### memorizer (`#memorizer`)
For one Ready script and one part (a cast guest learns its last Ready text). Uses the form's `dialogue` (spoken lines only). **A bit** has one part, `ME`, and every paragraph is mine: the page does not ask who you are, owner progress is stored under `ME`, and a cast code's part (`ME` or none) is ignored. With no one else's lines, a run and "Practice again" start at my line itself (the line before only shows as context); Text mode is type → reveal → next and Spoken mode just waits out each line. Owner: `/sketch/scripts/{id}/memorize`, progress in `memorizer_progress`. Cast guest: `/g/scripts/{id}/memorize`, default part from `guest_code_scripts.part`, progress in `localStorage`. The design prototype's script is the reference for behaviour:
- Pyramid: learn my line 1; restart from the chunk start through line 2; and so on.
- **Text mode**: others' lines shown, click Next. My lines: type from memory (must be non-empty, never checked), then the real line is revealed. A brand-new line is shown first with "Hide it and try". At the newest line: **Have it** (add next line, restart run), **Don't have it** (restart same run), **Practice again** (repeat only this line from its cue).
- **Spoken mode**: `speechSynthesis` reads others' lines and advances by itself; my lines show the text and wait in silence (2 s + 70 ms per character), then advance automatically or on click (toggle). Stops at the newest line for the same three choices.
- "Start a chunk at this line" / "Chunk from the top" change where restarts go back to.
- Log `memorized` once per day per script.

### later (`sets`, `archive`, `portfolio`, dark theme)
Sets: ordered sets of tightened jokes with running time. Each joke has an optional shorthand (40, `stickies.shorthand`, shared by every set; empty falls back to its first three words) via `PUT /api/sets/stickies/{id}/shorthand`. `/standup/sets/{id}/stage` (owner) is a standalone always-dark, large-type stage list for planning and memory: the shorthands, numbered, in one list that scrolls when long. It has no script, no clock and nothing to tap, only an Exit link. (`sets.slot_seconds` is an unused leftover column.) Archive: archived stickies and sketch cards (ideas and scripts), date groups, restore to their column. Portfolio: Ready scripts flagged `in_portfolio`. Dark theme via `prefers-color-scheme`.

## 8. Text limits

Enforce in three places: `maxlength`/`CIA.counter` in the browser, validation in the handler (422), `CHECK` in the schema. Question 255, answer 1000, observation and joke stickies 1000, sketch note (pitch) 100,000, cue 255, comment 1000, script 100,000 (counter only near the limit). Use `core::limits` constants.

## 9. Testing and definition of done

- Integration tests in `tests/<feature>.rs` using `core::testing` (`TestApp::new()` → temp DB; `.owner()` and `.guest(kind, …)` give authenticated clients). Cover the happy path, each validation limit, and that every route rejects an unauthenticated request and the wrong role.
- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` all pass. CI runs the same.
- Pages work at 400 px wide and with keyboard only. No inline JS or CSS.
- One branch per issue named `issue-<n>-<slug>`, one PR whose description starts with `Closes #<n>`, lists anything touched outside the owned files, and says what was and was not verified.

## 10. Deployment

One binary, one systemd unit (`comedy.service`, runs as its own user, `MemoryMax`, hardening flags), one Caddy snippet (reverse proxy + automatic HTTPS). Release builds for both targets come from GitHub Actions. The install guide's order: install → run setup on the home network using the setup code from `journalctl -u comedy` → then expose through Caddy. Backups: `comedy backup <file>` using SQLite's online backup.
