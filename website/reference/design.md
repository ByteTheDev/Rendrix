# Designing apps

Rendrix renders real CSS, so an app can look like anything. This page covers the design kit
(`rendrix/ui`), the designed templates, a workflow for agents that checks every change visually,
and the CSS the engine handles differently from a browser.

## Start from a designed template

```sh
rendrix init my-app --template dashboard      # graphite theme
rendrix init my-app --template notes --theme atelier
```

| Template | What it is | Theme |
|---|---|---|
| `dashboard` | Analytics: sidebar, KPI cards with sparklines, bar chart, live table, range switch | graphite |
| `notes` | Writing app: notebooks and tags, searchable note list, focused editor | paper |
| `music` | Player: generative album art, track list, shelf, transport bar | nocturne |
| `chat` | Messaging: inbox, bubbles, attachments, composer, details pane | studio |
| `kanban` | Board: tinted columns, labels, filters, move and add cards | brutal |
| `console` | Developer console: services, live log stream, command line | terminal |
| `settings` | Preferences: section nav, profile form, switches, plan, danger zone | atelier |

The plain templates (`app`, `form`, `list-detail`, `3d`, `webgpu`, `shader-playground`) have no kit; add one with `--theme`.
Each designed template is a complete, working app. Start from the closest one and change the
content and structure. That is faster than starting from an empty page and gives a better result.

## The design kit

`rendrix ui add [dir] --theme <name>` copies the kit into `ui/` and links it from `index.html`:

```html
<link rel="stylesheet" href="ui/rendrix-ui.css">     <!-- tokens + base + components -->
<link rel="stylesheet" href="ui/themes/graphite.css"> <!-- one theme -->
<link rel="stylesheet" href="styles.css">             <!-- your app -->
```

`rendrix ui theme <name>` switches themes, and `rendrix ui themes` lists them. Fonts are bundled
(OFL, see `ui/fonts/OFL.txt`), so a theme looks the same on every machine.

| Theme | Character | Good for |
|---|---|---|
| `graphite` | Near-black instrument, hairlines, one electric accent, tight type | Pro tools, dashboards, editors |
| `paper` | Warm paper, serif display, vermilion accent, rules instead of shadows | Writing, reading, journals, portfolios |
| `atelier` | Sage canvas, soft cards, large soft shadows, rounded | Settings, wellness, calm consumer apps |
| `studio` | Cream canvas, extra-bold grotesque, hot coral, playful | Social, creative, friendly consumer apps |
| `nocturne` | Violet-black with colour glows, wide display face | Media, music, games |
| `brutal` | Off-white, 2px ink outlines, hard offset shadows that collapse on press | Boards, tools with attitude, landing screens |
| `terminal` | Phosphor green on black, all monospace, amber warnings | Developer tools, consoles, monitors |

Pick by what the app is about, not by default. A meditation app in `terminal` or a log viewer in
`studio` reads as a mistake.

## Components

Plain class names, no JavaScript. The same markup looks completely different per theme.

| Area | Classes |
|---|---|
| Layout | `stack` `stack-sm` `stack-lg` `row` `row-sm` `row-between` `wrap` `grow` `center` `grid-2` `grid-3` `grid-4` `grid-auto` `container` `scroll` |
| Shell | `app-shell` (sidebar + main grid) `sidebar` `sidebar-section` `brand` `brand-mark` `nav-item` (`.active`, `.count`) `app-main` `topbar` `app-content` `page-header` `toolbar` |
| Type | `display` `title` `subtitle` `eyebrow` `muted` `faint` `small` `tiny` `strong` `num` `accent` `truncate` `clamp-2` |
| Buttons | `btn` + `btn-primary` `btn-soft` `btn-ghost` `btn-danger`, sizes `btn-sm` `btn-lg` `btn-icon` `btn-block`, `btn-group` |
| Forms | `field` `field-label` `field-hint` `field-error` `input` `input-sm` `textarea` `input-group` `switch` `check` `radio` `seg` `tabs` / `tab` |
| Surfaces | `card` `card-header` `card-title` `card-footer` `card-flush` `card-interactive` `panel` `inset` `well` `glass` `elevated` |
| Data | `badge` (+ `-accent` `-success` `-warning` `-danger` `-solid`) `dot` `tag` `kbd` `avatar` (`-sm` `-lg`) `avatar-stack` `stat` `stat-label` `stat-value` `stat-delta` (`.up` `.down`) `progress` `bars` `list` `list-item` `table` `kv` |
| Overlays | `scrim` `dialog` `dialog-title` `dialog-actions` `menu` `menu-item` `menu-sep` `toast` `toast-stack` `tooltip` `callout` (`-warning` `-danger`) `empty` `empty-mark` `skeleton` `spinner` |

Markup for the components that need a particular structure:

```html
<div class="app-shell">
  <nav class="sidebar"><div class="brand"><span class="brand-mark"></span>Beacon</div>
    <a class="nav-item active">Overview <span class="count">12</span></a></nav>
  <main class="app-main"><header class="topbar">…</header><div class="app-content">…</div></main>
</div>

<div class="stat"><span class="stat-label">Revenue</span><span class="stat-value">$48.2k</span>
  <span class="stat-delta up">+12.4%</span></div>
<div class="seg"><button class="active">7d</button><button>30d</button></div>
<button class="switch" aria-checked="true"><span></span></button>
<span class="check on"></span>
<div class="progress"><span style="width: 64%"></span></div>
<div class="bars"><span style="height: 40%"></span><span style="height: 75%"></span></div>
```

## Tokens and theme hooks

Change the look with tokens in your own `styles.css`, not by overriding component rules:

```css
:root {
  --accent: oklch(68% 0.19 35);           /* brand colour; --accent-soft/-line follow via color-mix */
  --radius-lg: 18px;
  --font-display: "Space Grotesk", sans-serif;
}
```

* Scale: `--space-0`…`--space-10`, `--text-2xs`…`--text-5xl`, `--radius-xs`…`--radius-xl`, `--radius-pill`,
  `--shadow-sm` `--shadow` `--shadow-lg`, `--control-height`, `--sidebar-width`, `--content-max`.
* Colour: `--bg` `--surface` `--surface-2` `--surface-3` `--border` `--border-strong` `--text` `--text-2`
  `--text-3` `--accent` `--accent-2` `--accent-text` `--accent-soft` `--accent-line` `--focus` `--success`
  `--warning` `--danger` `--info` `--chart-1`…`--chart-5`, plus `--bg-texture` for a pattern on the canvas.
* Type: `--font-sans` `--font-display` `--font-mono` `--label-font` `--weight-display` `--tracking-display`
  `--tracking-label` `--label-transform`.
* Per-component hooks, unset by default: `--card-bg` `--card-border` `--card-radius` `--card-shadow`
  `--card-title-size` `--btn-radius` `--btn-shadow` `--btn-transform` `--btn-font` `--input-bg` `--input-radius`
  `--nav-active-bg` `--nav-active-text` `--sidebar-bg` `--topbar-bg` `--stat-font` `--stat-weight`
  `--stat-tracking` `--badge-radius` `--avatar-radius` `--lift-transform` `--press-transform` `--bar-fill`
  `--progress-fill` `--switch-radius` `--toast-bg` `--dialog-radius`.

A theme is one file of these variables plus `@font-face` rules. Copy one from `ui/themes/` to make your own.

## Making it not look generic

What makes an interface look machine-made: one blue accent, a centred card on a grey page,
everything the same size, Inter everywhere, emoji as icons, gradient text, and lorem-ipsum-level copy.
What avoids it:

1. **Commit to a direction.** Choose a theme for what the app is, then push it further: the display
   face at a large size, the theme's texture, its corner and shadow style used consistently.
2. **Real content.** Real names, plausible numbers (`$48,210`, not `$1,234`), dates, states such as
   errors, empty, and long text that truncates. Design with the data the app will show.
3. **Hierarchy through scale.** One element per screen is large (a `display` heading, a `stat-value`, a
   cover). Labels are small (`eyebrow`, `stat-label`). Avoid five medium-size things competing.
4. **Density that fits the job.** Tools are dense (32px rows, 13px text); consumer apps breathe.
   Do not put a dashboard's padding on a music player.
5. **Colour with a job.** The accent marks the one primary action and the current selection. State
   colours mean state. Use `color-mix(in oklab, var(--accent) 14%, transparent)` for tints instead of new hues.
6. **Make visuals from CSS.** Gradients (linear, radial, conic, repeating) for covers and charts,
   `bars` and `progress` for data, shapes for icons. The `music` template's album art is pure CSS.
7. **Finish the states.** Hover, `:focus-visible`, active and disabled are styled by the kit.
   Use them on custom elements too, and include an `empty` state.

## The visual check loop

Always look at what you built. A headless render takes about a second:

```sh
rendrix check                                  # types + CSS the engine would ignore
rendrix render . -o shot.png --size 1280x800   # look at shot.png
rendrix render . -o phone.png --size 390x844   # narrow windows too
```

For screens behind interaction, script it: `rendrix render . -o after.png --script steps.json` with
`click`/`type`/`wait` steps (see [Headless](headless.md)). Fix what looks wrong, render again, and repeat.
Do not report a design as finished from the code alone.

## CSS the engine handles differently

`rendrix check` lists ignored declarations with a fix for each. The full list is in
[Compatibility](compatibility.md). The ones that affect design most:

* **Supported, use freely:** flex, grid (`repeat`, `minmax`, `auto-fill`, areas), `position: sticky`,
  `oklch()`/`lab()`/`color-mix()`, every gradient type with multiple background layers, `box-shadow`
  (inset, several), `filter` including `drop-shadow()`, `backdrop-filter`, `clip-path`, `mask-image`,
  transforms, transitions, `@keyframes`, `@font-face`, `@container`, `@media`, custom properties, `calc()`,
  `min()`/`max()`/`clamp()` (also mixing `%` with `px`, e.g. `width: min(100%, 640px)`), `text-wrap: balance`
  for headings and `pretty` for paragraphs (the kit sets both), `border-collapse`/`border-spacing` on tables,
  and logical `margin-inline`/`padding-block`/`inset-inline-start`.
* **Also supported, for richer surfaces:** blend modes (`mix-blend-mode`, `background-blend-mode`,
  `isolation`), `background-clip: text`, `border-image` (images and gradients), `background-attachment: fixed`,
  `-webkit-text-stroke`, `text-decoration-color`/`-style: wavy`/`-thickness` with `text-underline-offset`,
  `font-variant-numeric: tabular-nums` and `font-feature-settings`, `accent-color`, `color-scheme` with
  `light-dark()`, `@property` (typed, animatable custom properties), `attr()` in any property, CSS math
  (`round()`, `sin()`, `pow()`, …), mixed `min()`/`max()` nested in `calc()` and in grid tracks, the
  individual `translate`/`rotate`/`scale` properties, counters in `content`, `list-style-type`,
  `scroll-behavior: smooth`, `scrollbar-color`, `appearance: none`, `resize`, `object-position` and
  `text-indent`. Use them with intent: gradient text and blend modes read as decoration, so keep them for
  one hero moment, not every heading.
* **Depth and placement.** Use `perspective`, `transform-style: preserve-3d` and
  `backface-visibility: hidden` for a flipping card. For popovers, give the trigger an
  `anchor-name` and use `position-anchor` with `anchor()` on the positioned panel.
* **Motion.** Use scroll snapping for galleries, scroll-driven animations for reading progress,
  and view transitions for a shared element moving between screens. For an accordion, keep
  the content mounted and put padding on the inner child so the outer panel closes fully.

  ```css
  .details { overflow: hidden; height: 0; transition: height 220ms ease-out; }
  .details.open { height: auto; }
  @media (prefers-reduced-motion: reduce) { .details { transition: none; } }
  ```

* **Motion paths.** For a marker following a route, use SVG path data in CSS. Animate
  `offset-distance` from `0%` to `100%` to travel the path. Use `offset-rotate: 0deg` to
  keep a label upright or `auto` to point an arrow along the path.
  For radial menus, `offset-path: ray(90deg sides contain at 50% 50%)` moves a button
  from the center toward the right edge as `offset-distance` goes from 0% to 100%.

  ```css
  .marker {
    position: absolute;
    offset-path: path("M20 80 Q120 0 220 80");
    animation: travel 2s ease-in-out both;
  }
  @keyframes travel { from { offset-distance: 0%; } to { offset-distance: 100%; } }
  @media (prefers-reduced-motion: reduce) { .marker { animation: none; offset-distance: 100%; } }
  ```

* **Surface details.** Variable fonts accept `font-variation-settings`. Gradient masks accept
  `mask-size`, `mask-position` and `mask-repeat`. For a hover effect, transition `box-shadow`
  from `none` to a layered shadow. Keep filter functions in the same order across states
  so `filter` and `backdrop-filter` interpolate smoothly.
* **Editorial layouts.** Use `float: left; shape-outside: circle(50%)` on a square portrait
  to wrap text around its outline. Use `clip-path` to crop the image itself. Explicit-radius
  ellipses, polygons and insets also work as float shapes. For a transparent cutout, use
  `shape-outside: url("portrait.png"); shape-image-threshold: 0.5` to wrap around pixels
  above 50% opacity. If the asset cannot load, the float keeps its rectangular outline.
* **Scroll columns:** a flex column that scrolls needs `min-height: 0` on itself, and its direct children
  `flex-shrink: 0`. Otherwise children shrink to fit instead of overflowing.
* **Negative margins with `flex-shrink: 0`** can mis-size the row (overlapping avatars): keep `flex-shrink: 1`
  on the overlapped items and `flex-shrink: 0` on their container, as `.avatar-stack` does.
* **Textareas and inputs** are `content-box` like in browsers; the kit sets `box-sizing: border-box` on everything.
