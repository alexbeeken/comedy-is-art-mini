# Notebook

A comedian's working notebook: a stack of ruled pages with a red margin on a
cloth cover, index tabs for the nav, taped sticky notes, hand-drawn buttons and boxes,
highlighter marks and pen doodles. Light only (`"dark": false`).

How it is built:

- `theme.css` sets every token from `docs/THEMING.md`, then styles `data-ui` tags. Every
  rule is scoped to `[data-theme="notebook"]`; rules that could reach the print page or
  the stage view exclude them, so those keep their pinned look.
- Image tokens (`--deco-*`) use absolute URLs (`url(/theme/assets/...)`) because a
  relative `url()` inside a custom property resolves against the stylesheet that uses it
  (`static/css/base.css`), not this file. Direct rules here use `url(assets/...)`.
- The page is `[data-ui="main"]`: ruled lines, header band and margin are background
  gradients; the stack of page edges is a stepped `box-shadow` (left, right and bottom on desktop; top
  and bottom on phones) and the index tabs slide a few pixels under it; a coffee ring is `main::after` behind the content.
- Stickies rotate by position (`nth-child`), carry tape (`::before`) and a curled corner
  (`::after`), and straighten on hover, focus and while dragged.

## Assets

All drawings in `assets/*.svg` are original work made for this theme and are covered by
the project licence.

| File | What |
|---|---|
| `mic.svg`, `plane.svg`, `stool.svg` | Page-title doodles for Stand-up, Sketch and Improv |
| `stopwatch.svg` | Timer panel |
| `bricks.svg` | Comedy-club wall on the sign-in page (with `mic.svg`) |
| `stars.svg` | Chalk stars at the foot of the nav |
| `arrow.svg` | Empty states |
| `coffee.svg` | Coffee ring on the page |
| `tape.svg`, `clip.svg` | Masking tape on stickies and the timer card, paper clip on script pages |
| `tick.svg`, `circle.svg`, `strike.svg`, `rule.svg` | Hand-drawn tick, circled choice, pen strike-through, ruled underline |

## Fonts

Both fonts are the Latin subsets as distributed by Google Fonts, unmodified, in WOFF2.

| File | Font | Used for | Licence |
|---|---|---|---|
| `assets/patrick-hand.woff2` | Patrick Hand, Copyright (c) 2010-2012 Patrick Wagesreiter | Labels, tabs, buttons, stickies, dates | SIL Open Font License 1.1, `OFL-PatrickHand.txt` |
| `assets/kalam-bold.woff2` | Kalam Bold, Copyright (c) 2014 Indian Type Foundry | Page titles and headings | SIL Open Font License 1.1, `OFL-Kalam.txt` |

Body text, form input and script pages stay in plain faces (`--font-body`,
`--font-script`).
