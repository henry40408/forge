# Design

- Swiss Style: grid, flush left, hierarchy by size and weight, whitespace, one accent
- `packages/ui` is the only source of CSS, JS, and the page shell
- Class names describe a visual role any app can use; apps adapt to this file, never the reverse
- New components enter this file and `packages/ui` before any app uses them
- Values live in `packages/ui/static/style.css`; tests in `packages/ui` enforce every rule they can

## Look

- System fonts only; two weights; five sizes plus a smaller icon letter
- Flush left, ragged right; nothing centered or justified
- One column; on wide screens `.split` puts the heading beside the content, `.cards` places items side by side, the first ones larger, and `.cells` places the parts of each list row side by side
- On the widest screens the first six `.cards` sit three in a row and the rest four; this layout belongs to article lists
- `.numbers` shows up to four key figures, in one row on wide screens; it shares no layout with `.cards`
- No horizontal page scroll from 320px
- Black, white, and grays plus Swiss flag red `#da291c`
- Red marks only the top bar, alerts, errors, problem states, and focus
- A card has a rule on top and no box; its title and text are cut after a few lines; only the title and source are links
- A muted card has a regular-weight title
- `.picks` is a list with a checkbox before each row; `.bar` above it holds the actions and stays visible while scrolling
- `.state` is a bold status after a square: red for problems, black for normal, gray and hollow for inactive
- Read-only fields hold values to copy and use the monospace font
- `<mark>` shows matched text in bold, without a background
- A disabled button is gray and keeps its place
- Site icons have a white background in light and dark mode
- No shadows, gradients, rounded corners, or decorative images
- Dark mode follows the system setting

## Access

- WCAG 2.2 AA contrast in light and dark
- Everything works by keyboard with a visible focus ring
- Every page works without JavaScript; no external fonts or resources

## Apps

- Build pages with `ui::page` or `ui::bare_page`
- The header shows the app name, linked to the app's home page
- The nav starts with a link to the home page, even though the app name links there too
- On narrow screens the nav opens from a menu button in the header
- The footer shows the app name and version, only on pages behind login
- Semantic HTML first, then attributes, then classes: `meta`, `error`, `group`, `icon`, `list`, `muted`, `stack`, `split`, `cards`, `numbers`, `cells`, `picks`, `bar`, `state`, `visually-hidden`
- Content shown in place uses the native `popover` attribute
- Help that opens and closes uses the native `<details>` element
- No CSS, JS, `<style>`, `style=`, or inline scripts in apps
- Every page test calls `ui::assert_contract`
- `<article data-remember-position>` returns the reader to where they left off
- `data-refresh-on-return` reloads the page when the browser restores it on Back
- `<form data-replace-page="id">` shows the answer in place of the current page, so Back skips the old one; `id` is the element to show after an error
