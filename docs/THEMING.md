# Theming

Every page of the app can be restyled by a **theme**: a folder under `themes/` with a stylesheet of token values and, if it wants, rules on `data-ui` selectors and a few images or fonts. Exactly one theme is active for the whole install, guests and the sign-in page included. The look the app shipped with is the theme **Minimal** (`themes/minimal/`); **Notebook** (`themes/notebook/`, light only) is a fully decorated example that uses most of what this file describes; **Black and White** (`themes/black-and-white/`, light and dark) is strictly monochrome and shows how to carry meaning without colour (patterns, border styles, inversion).

You do not need to read the templates to write a theme. This file lists every token (section 2) and every tagged element (section 4).

## 1. How it fits together

- `static/css/**` is **structure**: layout, spacing, sizes and component shapes. It takes every colour, font, radius, border width and style, shadow and image from the tokens below and never names a colour or a font itself.
- `themes/<name>/theme.css` is the **look**. It is loaded after all structure CSS on every page, so it can set tokens and override any rule.
- Every visual element carries `data-ui="<tag>"` and `data-ui-kind="shared|region|unique"`. States and variants are separate attributes: `data-state` and `data-variant`, each a space-separated list (match one word with `~=`).

```css
[data-ui="sticky"][data-variant~="joke"] { rotate: -1deg; }
[data-ui="calendar-cell"][data-state~="today"] { outline: 2px solid var(--color-accent); }
```

Some states are standard HTML or ARIA and are not copied into `data-state`; use them directly: `[open]` on dropdowns, nav folders, date groups and the modal, `[aria-pressed="true"]` on segmented options, line types and timer focus buttons, `[aria-current]` on the current nav link and dropdown item (they also carry `data-state="current"`), `:disabled` on buttons, `[hidden]` on anything hidden.

### Kinds

- **region**: an area of the layout that appears once per page, and its parts (`nav`, `nav-link`, `main`, `page-header`, `guest-bar` ...).
- **shared**: a component reused across pages (`button`, `field`, `sticky`, `board`, `day-group`, `modal`, `script-page` ...).
- **unique**: something only one feature has (`cut-word`, `memorizer-pyramid`, `calendar-cell`, `stage-joke`, `cue-chip` ...).
- `layout` (kind shared) marks purely structural wrappers. Themes normally leave it alone.

### The active theme and how it is served

- The Settings page lists every built-in theme with its one-line description; **Use** makes it active. It is stored as `settings.theme` (default `notebook`) and takes effect on the next page load for everyone. An unknown stored name falls back to Notebook.
- Every page (owner, guest, sign-in, setup, error, tech view, memorizer, cowriter, print and stage view) loads its structure CSS, then `/theme/theme.css?v=<name>-<hash>`, and has `data-theme="<name>"` on `<html>`.
- `GET /theme/theme.css` and `GET /theme/assets/{file}` answer only from the active theme. Inactive themes have no URL. Files are the bytes embedded in the binary, handed out as they are: nothing is copied, cached or preloaded, and an inactive theme's stylesheet and assets are never read. The Settings page reads each theme's `theme.json` to build its list.
- Both routes are public. Assets must be plain file names (`[A-Za-z0-9._-]`, no `..`) with one of `.svg`, `.woff2`, `.png`, `.webp`; anything else is a 404.
- With the current `?v=` the response is `Cache-Control: public, max-age=31536000, immutable`. Without it (an asset referenced from `theme.css` as `url(assets/paper.png)`) the response is cacheable but revalidated by its `ETag`, so switching themes never shows stale files even when two themes use the same file name.
- The print page and the stage view keep one fixed look: they load the theme, then `static/pinned/print.css` or `static/pinned/stage.css` pins their tokens. Your `data-ui` rules still reach them (`print-*`, `stage-*` tags), the palette does not.
- The CSP only allows the app's own files (under a base path: fonts only from `<base>/theme/`, images from `<base>/static/` and `<base>/theme/`): no web fonts or images from other sites. Put them in `assets/`.

## 2. Tokens

Every token below is defined by Minimal in its light block, so a theme that sets only some of them still renders. Values in the table are Minimal's (light / dark).

### Colours

| Token | Controls | Minimal |
|---|---|---|
| `--color-page` | Page background (body, app frame, nav) | `#FFFFFF` / `#0F0F10` |
| `--color-surface` | Things on the page: buttons, fields, menus, modal, script pages, timer panel | `#FFFFFF` / `#0F0F10` |
| `--color-ink` | Text, strong lines and control borders | `#111111` / `#ECECEC` |
| `--color-muted` | Secondary text | `#5E5E5E` / `#A6A6A6` |
| `--color-line` | Hairlines between rows, script page border | `#E6E6E6` / `#2E2E31` |
| `--color-desk` | Recessed areas: desk behind script pages, outside-month days, hovered menu items, tags | `#F5F5F5` / `#1A1A1D` |
| `--color-accent` | Links, active nav item, primary buttons, progress, focus ring | `#0058A3` / `#6DB3F2` |
| `--color-on-accent` | Text on accent (primary buttons) | `#FFFFFF` / `#0F0F10` |
| `--color-on-ink` | Text on ink (badges, chosen segment, today, notices) | `#FFFFFF` / `#0F0F10` |
| `--color-highlight` | Marker yellow: banners, cue labels, goal reached | `#FFDB00` |
| `--color-on-highlight` | Text on highlight | `#111111` |
| `--color-sticky` | Yellow sticky and mark colour (also observation tags, comment marks, current tape note) | `#FFF1A0` / `#5A4C10` |
| `--color-sticky-alt` | Blue sticky colour (sketch idea tags) | `#DCEBFA` / `#1F3B58` |
| `--color-sticky-meta` | Small text on stickies | `#4A4A4A` / `#D6D6D6` |
| `--color-cut` | Struck words in cut mode | `#767676` / `#8C8C8C` |
| `--color-danger` | Destructive confirm buttons, form errors | `#B00020` / `#FF8A99` |
| `--color-ok` | The tick beside a verified backup | `#1B7F4B` / `#7DD9A6` |
| `--color-shadow` | Colour used by the shadow tokens | `rgba(0, 0, 0, 0.18)` / `rgba(0, 0, 0, 0.6)` |
| `--color-scrim` | Modal backdrop | `transparent` / `rgba(0, 0, 0, 0.72)` |
| `--color-focus-standup` | Stand-up focus in the timer, calendar and charts | `#FFDB00` |
| `--color-focus-sketch` | Sketch focus | `#0058A3` / `#4A9BE0` |
| `--color-focus-improv` | Improv focus | `#2E8B62` / `#3FB683` |
| `--color-focus-none` | No focus | `#BDBDBD` / `#6E6E73` |

### Stickies

| Token | Controls | Minimal |
|---|---|---|
| `--sticky-observation` | Fill of observation stickies | `var(--color-sticky)` |
| `--sticky-joke` | Fill of joke stickies | `var(--color-sticky)` |
| `--sticky-pitch` | Fill of pitch stickies | `var(--color-sticky-alt)` |
| `--sticky-script` | Fill of script cards | `var(--color-sticky-alt)` |
| `--sticky-mixed` | Fill of a bundle that holds both yellow and blue cards | `#E6DAF7` |
| `--tally-joke` | Fill of the calendar's joke circle, apart from the observation yellow | `#F8C4BA` |
| `--sticky-text` | Text colour on stickies | `var(--color-ink)` |
| `--sticky-rotate` | `rotate` of every sticky (`none` or an angle) | `none` |
| `--sticky-image` | Background image on stickies (paper, tape) | `none` |
| `--shadow-sticky` | Shadow under stickies | `none` |

### Focus

| Token | Controls | Minimal |
|---|---|---|
| `--focus-ring-color` | Keyboard focus outline on controls | `var(--color-accent)` |
| `--focus-ring-ink` | Focus outline on stickies and cut words | `var(--color-ink)` |
| `--focus-ring-width` | Width of focus outlines | `2px` |

### Type

| Token | Controls | Minimal |
|---|---|---|
| `--font-body` | Everything by default | `"Noto Sans", "Helvetica Neue", Arial, sans-serif` |
| `--font-heading` | Page titles, section and column headings, modal titles, the big question | `var(--font-body)` |
| `--font-script` | Script pages, codes and tokens | `"Courier Prime", "Courier New", Courier, monospace` |
| `--font-mono` | Portfolio reading view | `ui-monospace, "Courier New", Courier, monospace` |
| `--font-hand` | Sticky notes (a handwriting face fits here) | `var(--font-body)` |
| `--heading-weight` | Weight of all headings | `700` |
| `--heading-tracking` | Letter spacing of page titles | `-0.02em` |

### Shape

| Token | Controls | Minimal |
|---|---|---|
| `--radius-sm` | Controls: buttons, fields, segmented switches, tags, dropdown toggles | `0` |
| `--radius-md` | Surfaces: stickies, cards, modal, menus, banners, script pages, timer panel, notices | `0` |
| `--radius-lg` | Joke rows in sets | `6px` |
| `--radius-pill` | Badges | `999px` |
| `--border-width` | Control and frame borders in ink | `1px` |
| `--line-width` | Hairlines | `1px` |
| `--rule-width` | Heavy rules under headings and above lists | `2px` |
| `--border-style` | Style of all of the above (`solid`, `dashed` ...) | `solid` |
| `--shadow-surface` | Shadow of the modal | `none` |
| `--shadow-drag` | Sticky being dragged | `0 6px 18px var(--color-shadow)` |
| `--shadow-popover` | Timer panel | `0 6px 24px var(--color-shadow)` |
| `--shadow-sheet` | Timer panel as a bottom sheet on phones | `0 -6px 24px var(--color-shadow)` |

### Images

Use `url(/theme/assets/<file>)` or `none`. The path must be absolute: a relative `url()` inside a custom property is resolved against the stylesheet that uses the property (structure CSS under `/static/css/`), not the one that sets it, so `url(assets/x.svg)` in a token asks for `/static/css/assets/x.svg`. Plain rules written in `theme.css` itself (`background: url(assets/x.svg)`, `@font-face`) may stay relative. `tests/theming.rs` checks both.

| Token | Controls | Minimal |
|---|---|---|
| `--page-image` | Background image of the page (body and app frame) | `none` |
| `--nav-image` | Background image of the nav | `none` |
| `--surface-texture` | Background image of surfaces: modal, script pages, deck card, timer panel | `none` |
| `--deco-nav` | Decoration drawn after the nav's last link (`content` of `[data-ui=nav]::after`) | `none` |
| `--deco-page-header` | Decoration after the page title (`[data-ui=page-header]::after`) | `none` |
| `--deco-empty` | Decoration before empty-state text (`[data-ui=empty-state]::before`) | `none` |

The `--deco-*` slots are `content` values, so an image there is inline by default; style the pseudo-element to place it, for example `[data-ui="page-header"]::after { display: block; margin-top: 6px; }`.

## 3. Write your own theme

1. Copy `themes/minimal/` to `themes/<name>/` (lowercase letters, digits and `-`).
2. Edit `theme.json`:
   ```json
   { "name": "<name>", "label": "Shown in Settings", "description": "One line.", "dark": false }
   ```
   Optional: `"preload": ["hand.woff2"]` lists fonts from `assets/` that every page preloads (`<link rel="preload" as="font" crossorigin>` before the stylesheets, with the same `?v=` URL the stylesheet requests, so the font is fetched once and is there at first paint). List only the fonts the first screen uses (a regular and a heading face, not every weight). Names must be plain `.woff2` files that exist in `assets/`; anything else is ignored. Themes using system fonts leave it out.
   `dark` says whether the theme defines a dark palette. With `false`, put only a light `:root` block in `theme.css`: the app never assumes dark tokens exist, so your light palette shows even when the system is dark. Set `color-scheme: light` in that block so form controls match.
3. In `theme.css`, set every token in section 2. The structure CSS reads all of them and a missing one falls back to the CSS initial value (often transparent or zero), so start from Minimal's full list and change values.
4. Restyle anything further with `data-ui` selectors (section 4). Your rules load last; for rules the structure CSS writes with two classes, match its specificity, for example `[data-ui="button"][data-variant~="primary"]`.
5. Put fonts and images in `assets/` (`.woff2`, `.svg`, `.png`, `.webp`) and reference them: relatively in rules (`src: url(assets/hand.woff2)`), absolutely in token values (`--page-image: url(/theme/assets/paper.webp)`).
6. Build: themes are embedded in the binary. `build.rs` makes cargo rebuild when anything under `themes/` is added, removed or edited, so a new theme folder needs no other change. `cargo test` checks that the package is complete and that every `url()` names one of its assets. Pick it in Settings.

Keep it light: the app runs on a Raspberry Pi Zero. Prefer SVG and a single WOFF2 subset over large images.

### Things that bite

- Two-class structure rules win over one attribute selector. Scope your rules (`[data-theme="<name>"] [data-ui="..."]`) or match the structure's specificity. Cards on the sketch board get their blue from `.sk .sticky`; `[data-ui="sticky"][data-variant~="pitch"]` alone does not beat it.
- A bit (a sketch card written as plain text) is drawn on the same `script-page` with `data-state~="bit"`; `static/css/script.css` gives it `--font-body`. A rule of yours that sets a font on `script-page` or `script-line` should leave bits out, for example `[data-ui="script-page"]:not([data-state~="bit"])`.
- The print page and the stage view use some shared tags too (`site`, `script-page`, `script-line`, `script-cue-label`, `link`). Exclude them, for example `[data-ui="script-page"]:not([data-variant~="print"])`, or your look leaks onto the printed script.
- `rotate`, `transform`, `filter` or `contain` on the nav, `nav-list` or `timer-slot` make that element the containing block of the timer panel (`position: fixed`), which then opens inside it. Decorate them without those properties.
- `--sticky-rotate` also applies to the sticky being dragged (`[data-state~="dragging"]`); set it back to `0deg` there if you rotate stickies.
- `--deco-*` images are inline replaced content at the SVG's own `width`/`height`; size them in the SVG file and place them on the pseudo-element (`display`, `margin`, `vertical-align`).
- Segmented options, line types and timer focus buttons have only `aria-pressed`, no `data-state`.
- The error page (`[data-ui="site"][data-variant~="error"]`) has no `app` wrapper: its `main` sits directly in the body.
- Minimal's light `--color-scrim` is `transparent`; set a real one.

## 4. Registry

Every `data-ui` tag in the app. A test (`tests/theming.rs`) fails if a template, script or Rust string uses a tag that is not listed here, if the kind on an element differs from this list, or if a template element (other than `html`, `head`, `meta`, `title`, `link`, `script`, `style`, `option`, `br`) has no tag. Scripts tag what they create with `CIA.ui(el, name, kind, variant)` (`ui()` in the print and stage scripts, which run without `core.js`).

"Where" names the pages; "owner layout" means every owner page, "guest layout" every guest, sign-in and setup page.

### Regions (24)

The owner nav, top to bottom: `nav-list` holds Home and the shared pages (`nav-link`), a `nav-rule`, three `nav-folder`s (Stand-up, Sketch, Improv) with their pages, the `timer-slot` and Settings. On phones (700px and narrower) the nav itself is only the top bar (`nav-bar`: `nav-menu-button` and `timer-peek`); `nav-list` becomes a drawer over the page with a `nav-scrim` behind it and a `nav-drawer-head` holding `nav-close`.

| Tag | Kind | What it is | Where | Variants | States |
|---|---|---|---|---|---|
| `app` | region | The page frame: nav plus main (owner), or guest bar plus main. | owner layout, guest layout | guest |  |
| `guest-bar` | region | Slim top bar on guest, sign-in and setup pages. | guest layout |  |  |
| `guest-bar-item` | region | Other text in the guest bar. | cowriter comments, guest layout, guest pages, guest script, memorizer, tech view |  |  |
| `guest-bar-link` | region | A link in the guest bar. | cowriter comments, guest script, memorizer, tech view |  |  |
| `guest-bar-title` | region | Bold first item in the guest bar. | cowriter comments, guest layout, guest pages, memorizer, tech view |  |  |
| `main` | region | The main content area. | every page |  |  |
| `nav` | region | Left navigation, sticky to the viewport (only the top bar on phones). | owner layout |  | open (phone drawer open) |
| `nav-bar` | region | Phone top bar: Menu and the timer. Hidden on wider screens. | owner layout |  |  |
| `nav-close` | region | "Close" link at the top of the phone drawer. | owner layout |  |  |
| `nav-drawer-head` | region | Row holding `nav-close`. Hidden on wider screens. | owner layout |  |  |
| `nav-folder` | region | A mode folder (`details`). Several can be open; the one holding the current page always is. | owner layout | standup, sketch, improv | current; `[open]` |
| `nav-folder-body` | region | The folder's indented pages. | owner layout |  |  |
| `nav-folder-label` | region | Folder name. | owner layout |  |  |
| `nav-folder-toggle` | region | Clickable folder row (`summary`); its `::before` is the open/closed caret. | owner layout |  |  |
| `nav-here` | region | "You are here" mark on the current folder (a yellow square in Minimal). | owner layout |  |  |
| `nav-link` | region | A link in the nav. | owner layout | home, folder (a page in a folder), settings | current |
| `nav-list` | region | Everything below the top bar: the side column, or the phone drawer. | owner layout |  |  |
| `nav-menu-button` | region | "Menu" in the phone top bar (`aria-expanded`). | owner layout |  |  |
| `nav-rule` | region | Hairline (`hr`) between the shared pages and the folders. | owner layout |  |  |
| `nav-scrim` | region | Dimmed page behind the open phone drawer; tapping it closes the drawer. | owner layout |  |  |
| `page-header` | region | The page title (`h1`). Gets the `--deco-page-header` slot. | every page | date |  |
| `site` | region | The `<body>` of every page. | every page | owner, guest, print, stage, error |  |
| `skip-link` | region | "Skip to content" link, shown on keyboard focus. | owner layout |  |  |
| `timer-slot` | region | Where the writing timer sits in the nav. | owner layout |  | running |

### Shared components (89)

| Tag | Kind | What it is | Where | Variants | States |
|---|---|---|---|---|---|
| `back-link` | shared | The line holding a "Back to ..." link. | routine, owner comments, portfolio reader, ideas, tape view |  |  |
| `badge` | shared | Round count or day badge on a sticky or set row (on sketch script cards: the number of days the script text was edited). | sets, sketch board |  |  |
| `banner` | shared | Highlighted notice band. | setup, sign-in, home and settings (backup warning), cowriter comments, script editor, tech view | error |  |
| `board` | shared | A kanban board. | stand-up board, sketch board | standup, sketch |  |
| `board-column` | shared | A board column. | stand-up board, sketch board | the column key: observation, joke, tightened, done, ideas, legs, drafts, ready | over (drag target) |
| `board-column-count` | shared | Count in a column heading. | stand-up board, sketch board |  |  |
| `board-column-heading` | shared | Ruled heading of a column. | stand-up board, sketch board |  |  |
| `bundle` | shared | A pile of a column's older cards (Bundles grouping): a button that loads what it holds when opened. | stand-up board, sketch board | day, month; plus the colour of what it holds: observation, joke, pitch, script, mixed | open, loading; `[aria-expanded="true"]` when open |
| `bundle-count` | shared | Round badge with the number of cards in a pile. | stand-up board, sketch board |  |  |
| `bundle-label` | shared | The band across a pile with its day or month. | stand-up board, sketch board |  |  |
| `bundle-meta` | shared | Small line under a month pile's band ("5 days"). | stand-up board, sketch board |  |  |
| `bundle-sheet` | shared | A tilted sheet behind a pile's face (decoration). | stand-up board, sketch board |  |  |
| `bundle-today` | shared | "Today" line above today's cards in a bundled column. | stand-up board, sketch board |  |  |
| `button` | shared | Button or button-styled link. | unbuilt modals, archive, comments, any page (core.js), memorizer, questions, sets, tape view, owner layout (timer.js), sign-in, long code, setup, calendar, routine, cowriter comments, owner comments, script editor, Google settings, guest home, guest codes, guest script, home, games, warm-ups, suggestions, portfolio, portfolio reader, manage questions, random words, sketch board, note modal, settings, shows, tech view, sticky modal, tape | primary, small, large, danger (space separated, use `~=`) | disabled via `:disabled` |
| `caption` | shared | Small caption next to controls. | games, warm-ups |  |  |
| `checkbox` | shared | A checkbox. | owner layout (timer.js), calendar, guest codes, memorizer, sketch board |  |  |
| `checkbox-label` | shared | A `<label>` around a checkbox. | owner layout (timer.js), calendar, guest codes, memorizer, sketch board |  |  |
| `code` | shared | Inline code (commands, URLs). | long code, setup, Google settings |  |  |
| `code-token` | shared | The code itself. | long code, guest codes |  |  |
| `counter` | shared | "n / max" character counter under a field. | any page (core.js) |  | full |
| `day-group` | shared | Collapsed date group in a log (`details`). | archive, questions, owner comments, ideas, tape |  | `[open]` |
| `day-group-body` | shared | Entries inside an open group. | archive, questions, owner comments, ideas, tape |  |  |
| `day-group-count` | shared | Count in a group row. | archive, questions, owner comments, ideas, tape |  |  |
| `day-group-label` | shared | Date in a group row. | archive, questions, owner comments, ideas, tape |  |  |
| `day-group-summary` | shared | The clickable row of a date group. | archive, questions, owner comments, ideas, tape |  |  |
| `drop-placeholder` | shared | Dashed gap where a dragged sticky will land. | any page (core.js) |  |  |
| `dropdown-caret` | shared | The arrow in a dropdown toggle. | inspiration |  |  |
| `dropdown-check` | shared | The tick next to the current dropdown item. | inspiration |  |  |
| `dropdown-item` | shared | A choice in a dropdown. | script editor, inspiration |  | current |
| `dropdown-label` | shared | Text in a dropdown toggle or item. | inspiration |  |  |
| `dropdown-menu` | shared | The opened list of a dropdown. | script editor, inspiration |  |  |
| `dropdown-toggle` | shared | The visible box of a dropdown (`summary`). | inspiration |  |  |
| `empty-state` | shared | "Nothing here yet" text. Gets the `--deco-empty` slot. | sets, owner layout (timer.js), archive, calendar, owner comments, guest home, guest codes, portfolio, questions, settings, tech view, tape, tape view |  |  |
| `field` | shared | Text input, textarea or select. | comments, any page (core.js), memorizer, sets, tape view, archive, long code, setup, sign-in, calendar, routine, cowriter comments, Google settings, guest codes, games, warm-ups, questions, manage questions, random words, sketch board, note modal, settings, shows, ideas, sticky modal, tape | search, date, shorthand, slot, note |  |
| `field-label` | shared | A `<label>` that names or wraps a field. | any page (core.js), sets, calendar, routine, guest codes, games, warm-ups |  |  |
| `focus-bar` | shared | Stacked bar of minutes per focus. | calendar, home |  |  |
| `focus-bar-segment` | shared | One focus in a focus bar. | calendar, home | standup, sketch, improv, none |  |
| `focus-dot` | shared | Small square in a focus colour. | owner layout (timer.js), calendar | standup, sketch, improv, none |  |
| `form` | shared | A form. | long code, setup, sign-in, Google settings, guest home, guest codes, manage questions, random words, sketch board, sets, settings, shows, ideas, tape, tape view |  |  |
| `form-error` | shared | Error or alert line under a form. | memorizer, sketch board, note modal, owner layout (timer.js), calendar, routine, owner comments, Google settings, guest codes, shows, ideas, tape, tape view |  |  |
| `group-filter` | shared | The Bundles grouping at the top of a board: one stack icon link, an outline for Show all and filled while the board is grouped into bundles. Its name is in `aria-label` and `title`, not in page text. | stand-up board, sketch board |  | on |
| `inline-confirm` | shared | "Are you sure" row that replaces browser dialogs. | any page (core.js) |  |  |
| `inline-confirm-text` | shared | Question text of an inline confirm. | archive, any page (core.js) |  |  |
| `inline-prompt` | shared | One-field inline form (rename and similar). | any page (core.js) |  |  |
| `key-hint` | shared | Keyboard shortcut hint inside a button. | random words |  |  |
| `kicker` | shared | Small line above or under a title. | setup, calendar, routine, Google settings, guest stub, guest home, home, games, suggestions, warm-ups, portfolio, questions, manage questions, shows, ideas, stub, tape |  |  |
| `label` | shared | Small uppercase caption above a field. | owner layout (timer.js), long code, setup, sign-in, Google settings, suggestions, settings, tape, tape view |  |  |
| `layout` | shared | Purely structural wrapper (rows, grids, spacers, hidden data holders). Leave it alone. | memorizer, sets, owner layout (timer.js), archive, long code, calendar, routine, cowriter comments, script editor, Google settings, guest home, guest codes, guest script, home, games, suggestions, warm-ups, portfolio, portfolio reader, inspiration, questions, manage questions, random words, sketch board, note modal, settings, shows, tech view, board, ideas, sticky modal, tape |  |  |
| `link` | shared | Plain text link. | error pages, calendar, routine, owner comments, print, Google settings, guest home, portfolio reader, questions, manage questions, random words, settings, ideas, tape, tape view |  |  |
| `link-button` | shared | Button styled as a small underlined link. | shows |  |  |
| `log-entry` | shared | One entry in a log (answer, question, comment, archived item). | archive, questions, owner comments, manage questions | answer, question, comment, archive | open, retired, resolved, pending (an answer not confirmed by the server yet) |
| `log-entry-actions` | shared | Actions and tags of an entry. | archive, questions, owner comments, manage questions |  |  |
| `log-entry-text` | shared | The entry text; click shows its actions. | archive, questions, owner comments |  |  |
| `meta` | shared | Secondary text: dates, counts, hints, status lines. | unbuilt modals, any page (core.js), archive, games, warm-ups, memorizer, questions, sets, owner layout (timer.js), sign-in, long code, cowriter comments, owner comments, script editor, Google settings, guest codes, portfolio, portfolio reader, manage questions, random words, settings, tech view, sticky modal, tape, tape view |  |  |
| `modal` | shared | The shared dialog (`<dialog id="modal">`). Its backdrop is `--color-scrim`. | owner layout, guest layout |  | `[open]`; fullscreen while the editor is full screen; loading while its content is fetched (it holds only a `meta` "Loading…" line) |
| `modal-head` | shared | Title row of a modal. | unbuilt modals, script editor, sticky modal, note modal |  |  |
| `modal-title` | shared | Title in a modal head. | unbuilt modals, sticky modal, note modal |  |  |
| `move-menu` | shared | "Move to" control on a board sticky. | any page (core.js) |  |  |
| `move-menu-item` | shared | A column or extra action in the list. | any page (core.js) | extra |  |
| `move-menu-list` | shared | The opened list of columns. | any page (core.js) |  |  |
| `move-menu-toggle` | shared | The "Move to" link. | any page (core.js) |  |  |
| `notice` | shared | A notice that fades after a few seconds. | any page (core.js) |  |  |
| `notice-stack` | shared | Corner where page notices appear. | any page (core.js) |  |  |
| `one-time-code` | shared | Box showing a code once (long code, new guest code). | long code, guest codes |  |  |
| `one-time-code-title` | shared | Warning line in that box. | guest codes |  |  |
| `paragraph` | shared | Plain body paragraph. | error pages, long code, Google settings, guest home, home, memorizer, questions, settings, tape view |  |  |
| `progress-fill` | shared | The filled part of a progress bar. | memorizer, owner layout (timer.js), home, ideas |  |  |
| `progress-track` | shared | Thin progress bar. | memorizer, owner layout (timer.js), home, ideas | countdown |  |
| `record-detail` | shared | Small detail line under a record title. | guest codes, guest home |  |  |
| `record-label` | shared | Bold kind in a record title. | guest codes |  |  |
| `record-list` | shared | Ruled list of records (guest codes, guest scripts, parts). | guest home, guest codes | cast-parts, pick, unavailable (cowriter scripts that are ideas again) |  |
| `record-row` | shared | A row in a record list. | guest home, guest codes |  | ended, unavailable |
| `record-title` | shared | Main text of a record row. | guest home, guest codes |  |  |
| `save-status` | shared | Autosave status: a round badge and the words "Saved" / "Saving…" / "Not saved, retrying". | script editor, sticky modal, note modal, shows |  | saved, saving, error |
| `script-cue-label` | shared | The "Cue n" label of a cue line. | script pages, script editor |  |  |
| `script-desk` | shared | Grey desk behind script pages. | cowriter comments, owner comments, script editor, guest script, tech view | editor, tech, bit (the editor's desk for a bit) |  |
| `script-line` | shared | One line of a script. | script pages, script editor | scene, action, character, dialogue, parenthetical, transition, cue | dragging (cue) |
| `script-mark` | shared | Highlighted commented text in a script. | comments |  |  |
| `script-page` | shared | A script page in Courier; a bit's page in the body font (`class="page bit"`). | cowriter comments, owner comments, script editor, print, guest script, tech view | editor, read, comment, snapshot, tech, print | bit (a bit: regular text, no screenplay layout) |
| `section` | shared | A titled section of a page. | Google settings, settings |  |  |
| `section-heading` | shared | Ruled section heading (`.sec`). | sets, routine, cowriter comments, owner comments, Google settings, guest codes, home, questions, manage questions, settings, ideas |  |  |
| `segmented` | shared | Segmented switch (one choice of a few). | guest codes, memorizer, random words, settings, ideas, sticky modal, stand-up board, sketch board, script editor (Script / Bit) |  |  |
| `segmented-option` | shared | One option of a segmented switch. | guest codes, memorizer, random words, settings, ideas, sticky modal, stand-up board, sketch board, script editor |  | `aria-pressed="true"` is the chosen one (`aria-current` on the All / Starred links) |
| `session-focus` | shared | Focus of a session. | owner layout (timer.js), calendar |  |  |
| `session-length` | shared | Length of a session. | owner layout (timer.js), calendar |  |  |
| `session-list` | shared | List of timer sessions. | owner layout (timer.js), calendar |  |  |
| `session-row` | shared | One timer session. | owner layout (timer.js), calendar |  | running |
| `session-time` | shared | Start and end time of a session. | owner layout (timer.js), calendar |  |  |
| `show-more` | shared | The Show more button under a paged list (`CIA.more`). | stand-up board, sketch board, ideas, questions, manage questions, archive, tape, guest codes, owner comments, sets, shows, portfolio, calendar |  | loading |
| `star-filter` | shared | The Starred filter at the top of a wall or board: one star link, an outline for everything and filled while only starred cards show. Its name is in `aria-label` and `title`, not in page text. | ideas, stand-up board, sketch board |  | on |
| `star` | shared | Favourite star on a sticky and in its modal: an outline until set, then filled. | ideas, stand-up board, sketch board, sticky modal, note modal |  | `aria-pressed="true"` is a starred note |
| `sticky` | shared | A sticky note (idea, joke, pitch, script card). | sketch board, ideas, stand-up board | observation, joke, pitch (a sketch idea), script | dragging; pending (just added, not confirmed by the server yet); sketch board cards also their column: ideas, legs, drafts, ready |
| `sticky-actions` | shared | Row of actions on a sticky. | sketch board |  |  |
| `sticky-meta` | shared | Date and counts at the bottom of a sticky. | ideas, stand-up board, sketch board |  |  |
| `sticky-excerpt` | shared | A short excerpt of a sketch idea under its first line. | sketch board |  |  |
| `sticky-text` | shared | Main text of a sticky. | ideas, stand-up board, sketch board |  |  |
| `strong` | shared | Emphasised words in prose. | long code, Google settings |  |  |
| `tag` | shared | Small label chip. | memorizer, questions, manage questions, shows | observation, idea, log, builtin, yours, new, not-ready (a show script moved back out of Ready) |  |

### Unique elements (155)

| Tag | Kind | What it is | Where | Variants | States |
|---|---|---|---|---|---|
| `add-cue` | unique | "+ Add cue here" button in the editor margin. | script editor |  |  |
| `auth-panel` | unique | Sign-in, setup and long-code content. | long code, setup, sign-in |  |  |
| `bit-text` | unique | The text box of a bit (plain text, one person) in the editor, in place of the script page. | script editor |  |  |
| `calendar` | unique | Month grid. | calendar |  |  |
| `calendar-cell` | unique | A day in the month grid. | calendar |  | outside, today, goal, selected |
| `calendar-day-date` | unique | Day number. | calendar |  |  |
| `calendar-day-minutes` | unique | Minutes written that day. | calendar |  |  |
| `calendar-day-number` | unique | Link holding the day number and minutes. | calendar |  |  |
| `calendar-event` | unique | A logged or planned item. | calendar | performing, routine | planned |
| `calendar-weekday` | unique | Weekday header. | calendar |  |  |
| `comment-draft` | unique | A comment being written by a cowriter. | comments |  |  |
| `comment-list` | unique | The cowriter's comments. | cowriter comments |  |  |
| `comment-quote` | unique | Quoted script text of a comment. | comments |  |  |
| `countdown` | unique | Improv countdown row. | games, warm-ups |  |  |
| `countdown-clock` | unique | Countdown time. | games, warm-ups |  | done |
| `cue-chip` | unique | "Cue: drag into the script" chip ("Cue: tap to add" on touch screens). | script editor |  |  |
| `cue-delete` | unique | × on a cue in the editor. | script editor |  |  |
| `cue-drop-marker` | unique | Line showing where a dragged cue lands. | script editor |  |  |
| `cue-input` | unique | Cue description box in the editor. | script editor |  |  |
| `cut-count` | unique | Big word count in cut mode. | sticky modal |  | goal |
| `cut-score` | unique | Cut statistics row. | sticky modal |  |  |
| `cut-stat` | unique | One statistic. | sticky modal |  |  |
| `cut-stat-value` | unique | Its number. | sticky modal |  |  |
| `cut-word` | unique | A word button in cut mode. | ideas, board |  | struck |
| `cut-words` | unique | The joke as cuttable words. | sticky modal |  |  |
| `day-detail` | unique | Selected day panel under the calendar. | calendar |  |  |
| `day-detail-heading` | unique | Heading of a day panel column. | calendar |  |  |
| `day-detail-item` | unique | One thing touched that day. | calendar |  |  |
| `day-detail-list` | unique | List of things touched. | calendar |  |  |
| `day-detail-title` | unique | Date of the selected day. | calendar |  |  |
| `day-tallies` | unique | The row of badges in a day's cell. | calendar |  |  |
| `day-tally` | unique | One circle with a number: how many observations, jokes or pitches were written that day, or how many cards moved to a new column (movement). Colour says which: `--sticky-observation`, `--tally-joke`, `--sticky-pitch`, and `--sticky-mixed` for movement. No words; the name is in `title` and `aria-label`. `data-short` holds a letter (O, J, P, M) for a theme without colours to show. Each kind keeps its place in the cell; one with nothing that day is rendered `empty` (unseen, no number). | calendar | observation, joke, pitch, movement | empty |
| `day-tally-count` | unique | The number in a badge. | calendar |  |  |
| `deck-card` | unique | The drawn game or warm-up card. | games, warm-ups |  | error |
| `deck-card-text` | unique | How to play. | games, warm-ups |  |  |
| `deck-card-title` | unique | Name of the game. | games, warm-ups |  |  |
| `event-form` | unique | Log or routine form. | calendar, routine | performing, writing, routine |  |
| `event-row` | unique | Collapsible logged item in the day panel. | calendar |  |  |
| `event-row-summary` | unique | Its summary row. | calendar |  |  |
| `focus-legend` | unique | Focus colour legend. | calendar |  |  |
| `focus-legend-item` | unique | One legend entry. | calendar |  |  |
| `focus-option` | unique | A focus button in the timer. | owner layout (timer.js) | standup, sketch, improv, none | `aria-pressed` |
| `focus-picker` | unique | Focus buttons in the timer. | owner layout (timer.js) |  |  |
| `idea-count` | unique | Ideas counter with its bar. | ideas |  |  |
| `idea-count-number` | unique | "n of 100". | ideas |  |  |
| `idea-wall` | unique | Grid of today's idea stickies. | ideas |  |  |
| `inspiration-mode-picker` | unique | Questions / Random words dropdown. | inspiration |  | `[open]` |
| `line-type` | unique | A line type button in the editor toolbar. | script editor | scene, action, character, dialogue, parenthetical, transition | `aria-pressed` |
| `line-type-bar` | unique | Editor toolbar of line types. | script editor |  |  |
| `log-form` | unique | Collapsible "Log writing / Log performing" form. | calendar | performing, writing | `[open]` |
| `memorizer-cue` | unique | The line before yours. | memorizer |  |  |
| `memorizer-line` | unique | The line to learn or say. | memorizer |  |  |
| `memorizer-pyramid` | unique | Row of squares, one per line of yours. | memorizer |  |  |
| `memorizer-speaker` | unique | Who speaks the line. | memorizer | mine |  |
| `memorizer-stage` | unique | Where the current line shows. | memorizer |  |  |
| `memorizer-step` | unique | One square of the pyramid. | memorizer |  | learned, current, chunk |
| `memorizer-typed` | unique | What you typed. | memorizer |  |  |
| `month-nav` | unique | Previous and next month links. | calendar |  |  |
| `note-editor` | unique | The note modal of a sketch idea: one large text box. | note modal |  |  |
| `passkey` | unique | A passkey row. | settings |  |  |
| `passkey-label` | unique | Its name. | settings |  |  |
| `passkey-list` | unique | List of passkeys. | settings |  |  |
| `passkey-signin` | unique | Passkey sign-in block. | sign-in |  |  |
| `portfolio-item` | unique | A portfolio entry. | portfolio |  |  |
| `portfolio-list` | unique | Portfolio list. | portfolio |  |  |
| `portfolio-title` | unique | Script title link. | portfolio |  |  |
| `practice-stats` | unique | Streak and totals. | home |  |  |
| `print-bar` | unique | Links above the printed pages (hidden in print). | print |  |  |
| `print-button` | unique | Print button. | print |  |  |
| `print-menu` | unique | Print dropdown in the editor. | script editor |  | `[open]` |
| `print-page-number` | unique | Page number. | print |  |  |
| `print-sheet` | unique | One printed sheet. | print | title |  |
| `print-title` | unique | Title on the title sheet. | print |  |  |
| `print-title-line` | unique | Stage and date on the title sheet. | print |  |  |
| `question-prompt` | unique | Today's question, big. | questions |  | empty |
| `question-text` | unique | Question above an answer or in the manage list. | questions, manage questions |  |  |
| `routine-list` | unique | Weekly routine forms. | routine |  |  |
| `run-sheet` | unique | A show's running order. | shows |  |  |
| `run-sheet-actions` | unique | Up / Down / Remove. | shows |  |  |
| `run-sheet-length` | unique | Pages. | shows |  |  |
| `run-sheet-number` | unique | Position. | shows |  |  |
| `run-sheet-row` | unique | One script in the running order. | shows | total | dragging, over |
| `run-sheet-stage` | unique | Draft stage. | shows |  |  |
| `run-sheet-title` | unique | Script title. | shows |  |  |
| `script-editor` | unique | The editor modal content. | script editor |  | fullscreen, bit (editing a bit) |
| `script-reading` | unique | Portfolio reading view of a script. | portfolio reader |  | bit (a bit: regular text) |
| `script-title-input` | unique | Title box in the editor. | script editor |  |  |
| `set` | unique | A set (or the backlog). | sets | backlog |  |
| `set-head` | unique | Set name and controls. | sets |  |  |
| `set-item` | unique | A joke row in a set, the picker or the backlog. | sets | pick, backlog | dragging |
| `set-item-text` | unique | The joke text. | sets |  |  |
| `set-list` | unique | List of jokes. | sets | pick |  |
| `set-total` | unique | Set running time. | sets |  |  |
| `setup-step` | unique | A Google setup step. | Google settings |  |  |
| `setup-steps` | unique | Google setup steps. | Google settings |  |  |
| `show` | unique | A show. | shows |  |  |
| `show-title` | unique | Show name. | shows |  |  |
| `stage-body` | unique | Scrolling joke list area. | stage view |  |  |
| `stage-exit` | unique | "Exit" link back to Sets. | stage view |  |  |
| `stage-header` | unique | Set name and Exit bar. | stage view |  |  |
| `stage-hint` | unique | "This set has no jokes yet." | stage view |  |  |
| `stage-joke` | unique | A joke shorthand. | stage view |  |  |
| `stage-joke-number` | unique | Its number. | stage view |  |  |
| `stage-joke-text` | unique | Its text. | stage view |  |  |
| `stage-list` | unique | The jokes. | stage view |  |  |
| `stage-name` | unique | The set name. | stage view |  |  |
| `stat` | unique | One statistic. | home |  |  |
| `stat-label` | unique | Its name. | home |  |  |
| `stat-value` | unique | Its value. | home |  |  |
| `suggestion` | unique | One suggestion category row. | suggestions | locations, relationships, occupations, objects, emotions, first_lines |  |
| `suggestion-list` | unique | Suggestion rows. | suggestions |  |  |
| `suggestion-value` | unique | The drawn suggestion. | suggestions |  | empty |
| `tally-legend` | unique | The month's totals of the four badges under the focus legend; also their key. | calendar |  |  |
| `tally-legend-item` | unique | One entry of the tally legend. | calendar |  |  |
| `tape-frame` | unique | 16:9 video box. | tape view |  |  |
| `tape-item` | unique | A past tape. | tape |  |  |
| `tape-note` | unique | A timestamped note. | tape view |  | open, current |
| `tape-note-actions` | unique | Edit / Delete. | tape view |  |  |
| `tape-note-list` | unique | Notes list. | tape view |  |  |
| `tape-note-main` | unique | Note button (time and text). | tape view |  |  |
| `tape-note-text` | unique | Note text. | tape view |  |  |
| `tape-note-time` | unique | Note timestamp. | tape view |  |  |
| `tape-notes` | unique | Notes column. | tape view |  |  |
| `tape-player` | unique | Player column. | tape view |  |  |
| `tape-video` | unique | The YouTube player. | tape view |  |  |
| `tape-view` | unique | Player and notes. | tape view |  |  |
| `task` | unique | One of today's two tasks. | home |  | done |
| `task-check` | unique | Its tick box. | home |  | done |
| `task-detail` | unique | Progress text. | home |  |  |
| `mascot` | unique | Picture of Junebug the cat, top right. | home |  |  |
| `task-list` | unique | Today's tasks. | home |  |  |
| `task-title` | unique | Task name. | home |  |  |
| `tech-cues` | unique | Cues on the current page. | tech view |  |  |
| `tech-view` | unique | Tech view pager. | tech view |  |  |
| `backup-list` | unique | Backups the server holds. | settings |  |  |
| `backup-row` | unique | One backup. | settings |  | ok, bad |
| `backup-mark` | unique | Tick or cross in front of a backup. | settings |  | ok, bad |
| `backup-day` | unique | The day a backup was taken. | settings |  |  |
| `backup-status` | unique | Verified, Corrupted or Rejected. | settings |  |  |
| `theme-list` | unique | Installed themes. | settings |  |  |
| `theme-name` | unique | Theme label. | settings |  |  |
| `theme-option` | unique | One theme. | settings |  | current |
| `timer-button` | unique | Timer in the nav (opens the panel). | owner layout (timer.js) |  |  |
| `timer-clock` | unique | Big clock in the panel. | owner layout (timer.js) |  | goal |
| `timer-controls` | unique | Top half of the panel. | owner layout (timer.js) |  |  |
| `timer-counts` | unique | "Counts as Stand-up" under the nav timer: the focus the time goes to. | owner layout (timer.js) |  |  |
| `timer-goal` | unique | "of 30:00". | owner layout (timer.js) |  |  |
| `timer-head` | unique | "Today" row with Close. | owner layout (timer.js) |  |  |
| `timer-log` | unique | Today's sessions. | owner layout (timer.js) |  |  |
| `timer-log-heading` | unique | Its heading. | owner layout (timer.js) |  |  |
| `timer-panel` | unique | Timer popover (bottom sheet on phones). | owner layout (timer.js) |  |  |
| `timer-peek` | unique | Time in the phone top bar; opens the panel. Hidden on wider screens. | owner layout |  | running, goal |
| `timer-readout` | unique | Time in the nav button. | owner layout (timer.js) |  | goal |
| `timer-time` | unique | The running time. | owner layout (timer.js) |  |  |
| `week-chart` | unique | Last 7 days chart. | home |  |  |
| `week-day` | unique | Day label. | home |  |  |
| `week-minutes` | unique | Minutes. | home |  |  |
| `week-row` | unique | One day. | home |  |  |
| `word` | unique | A random word. | random words |  |  |
| `word-pair` | unique | The two random words. | random words |  |  |
