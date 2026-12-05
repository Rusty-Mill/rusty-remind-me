# ADR-0042: Serve the dashboard as plain JavaScript from the binary, with no CDN

Status: Accepted (2026-12-05; D220 direction, D221 stack; card #1685, parent #764)
Date: 2026-12-05

Supersedes the vendored-JSX and CDN part of
[ADR-0008](0008-dashboard-vendored-jsx-and-cors.md). ADR-0008's CORS part
stands unchanged.

## Context

ADR-0008 served the dashboard as the reference's React component: React,
ReactDOM and Babel Standalone from unpkg.com (pinned, with SRI), and the
source compiled in the browser on every load. The #764 audit measured what
that costs: 3.4 MB fetched from another host, about 1.5 s to first content,
no use offline, and muted text at 2.7:1 contrast. About 350 inline style
objects meant that any restyle was a rewrite.

Nano picked direction A "Press room", Mill Board's sibling (D220). The stack
default is plain JavaScript with no framework, build step or CDN, using Mill
Board's tokens and fonts (D221). Mill Board ships the same way: one page
embedded with `include_str!`.

## Decision

1. **`GET /` is one page built from files embedded in the binary.** The
   files are `dashboard.css`, then the scripts in `DASHBOARD_SOURCES` order:
   `logic.js`, `dom.js`, `api.js`, `stores.js`, `views.js`, `forms.js` and
   `app.js`. Each script is its own classic `<script>` block. They share one
   global scope and run in document order, so the order is load-bearing, as
   it was before. There is no module system, bundler or transpiler, and the
   page needs nothing at runtime but the browser.
2. **Rendering is a small `h(tag, attrs, ...children)` that builds DOM nodes
   directly.** A view is a function of the state object `S` that returns
   nodes. `mount` replaces a region's children and puts focus and the caret
   back on the element with the same `k` key, so typing survives a render.
   Renders are coalesced to one per animation frame, and the modal layer
   renders on its own. Text only ever enters the page as text nodes. The
   old wiki-snippet `dangerouslySetInnerHTML` is gone.

   This differs from D221's wording "tagged-template rendering". Tagged
   templates produce HTML strings, so every interpolation has to be escaped
   by hand. Building nodes directly removes that class of bug, with the same
   lack of dependencies.
3. **Domain logic stays out of rendering.** `logic.js` holds only pure
   functions: no DOM, no fetch and no state. It is unit-tested under Node
   (`tests/dashboard_js/logic.test.js`, a CI job). Data loading lives in
   `stores.js`, and the views only read state and call the stores.
4. **Tokens are Mill Board's**, as CSS custom properties written with
   `light-dark()`. The OS scheme picks light or dark, and `data-theme` on
   `<html>` overrides it.
   - One value differs from Mill Board: light-mode `--cyan` is `#066e9b`
     instead of `#0a7fb3`, which is 4.47:1 on white and fails AA as text.
   - Text uses only ink, mute, cyan, magenta, red and ok. Yellow is a fill.
   - Categories are text badges, not colours.
5. **Fonts are Hanken Grotesk and Barlow Condensed woff2, with their OFL
   texts.** They are copied from Mill Board and served from
   `/ui/fonts/{file}`. That path is outside `/api/`, so it needs no key. The
   new `Body::Bytes` variant serves the font bytes as they are compiled in,
   with a one-year `Cache-Control`.
6. **The API key is asked for in the page**, not with `window.prompt`. A
   401 opens a key form. Requests that fail while it is open wait for the
   same answer, then retry once.

Every screen keeps its behaviour, and no route, query parameter or schema
changed.

## Consequences

- The page works offline and asks no other host for anything. A Rust test
  rejects `src="http`, `@import`, `unpkg`, `text/babel` and `React` in the
  served page. The smoke test sees no request to another host, and
  measured first contentful paint at about 50 ms on localhost.
- The served page is about 95 KB, plus 57 KB of fonts that are fetched
  once and cached.
- There is no virtual DOM. A render rebuilds its region. That is cheap at
  this size (200 cards at most), and the per-frame coalescing and separate
  modal layer keep typing smooth. If a later slice needs fine-grained
  updates, vendoring Preact and htm is a separate D3 ask (D221).
- `tests/dashboard_js/smoke.playwright.js` opens every screen and form in
  light and dark mode. It checks WCAG AA contrast on every visible text
  element, checks that a 390 px viewport does not scroll sideways, and
  checks the key form. It needs Playwright and a running server, so it is
  run by hand (instructions are in the file), not in CI.

## Alternatives considered

- **Keep React and add a node JSX build step.** This adds a toolchain and a
  build step the repo does not have (a D3 ask), and still leaves a
  framework in place for a page this small.
- **Vendor Preact and htm.** This is a new dependency, and so a D3 ask. It
  is kept open for later (D221).
- **Tagged-template HTML strings.** See decision 2: they need hand
  escaping, where nodes need none.
