# Rendrix v0.6.0

**Base:** `main` @ `afdf4a1c` · 101 commits since `v0.5.4` · 209 files changed

---

## What this release is

v0.5.x taught Rendrix to render a document. v0.6.0 is the release where it starts handling the things
that actually break in the wild: **real media files**, **real 3D scenes**, and the **CSS layout cases**
— tables, floats, masks, vertical text — that a synthesised test document never exercises. The browser
target closed its three largest holes, the accessibility tree began carrying what authors write, and
formatting dates and money no longer needs a bundled library. Alongside that, the operational side
got real: CI that can be trusted, and a release you cut with one command.

Every item below is on `main`, and where a measurement is quoted it is written down in
[docs/PERFORMANCE_AUDIT.md](docs/PERFORMANCE_AUDIT.md), [docs/WPT.md](docs/WPT.md),
[docs/RELEASE_CHECKLIST.md](docs/RELEASE_CHECKLIST.md), [docs/LOCALES.md](docs/LOCALES.md),
`size-budgets.json` or [CHANGELOG.md](CHANGELOG.md).

---

## Highlights

### Media — `<video>` plays real files

- **H.264 in MP4 decodes and paints.** Cisco's OpenH264 compiled from C source plus `mp4parse` for
  demuxing; a decoded frame becomes the element's GPU texture and paints through the same quad as
  `<img>`, so intrinsic sizing, `object-fit`, border radii, clips and opacity all apply. Later
  pictures are paint-only.
- **B-frames, rotation metadata and non-square pixels all work** — the three things a synthetic clip
  never exercises. Presentation order comes from `ctts` offsets, the `tkhd` matrix turns portrait
  phone clips upright, and `pasp`-style ratios are resampled to square pixels. A seek into a B-frame
  stream returns the pixels sequential playback would have shown.
- **The audio format matrix is tested, and it found three bugs.** MP3, AAC-in-MP4, FLAC and Ogg
  Vorbis each have a committed half-second fixture and tests for decode, duration, channel layout,
  seek and end of stream. The fixes: MP4 duration now comes from the edit list rather than the
  sample-table sum (a 0.5 s AAC track reports 0.5 s, not 0.557 s, and priming samples are trimmed);
  a decoded packet's channel layout overrides the container guess (mono AAC was being read as
  stereo); and seeking at or past the end is an orderly end of stream instead of a decode error.
- **A finished element is no longer `paused`.** Reaching the end sets `ended` and leaves `paused`
  false, as the web platform does.

### 3D — shadows, instancing, PBR, glTF

- **The forward pass stopped being a Blinn-Phong demo.** Shadow maps (single-cascade orthographic
  for the first directional light, cube map for the first point light, 3×3 PCF), instancing
  (`meshes[].instances` draws N copies from one instance buffer — 1000 boxes is one draw call where
  1000 meshes are a thousand), and GGX metallic/roughness PBR with an analytic split-sum environment
  term so metal no longer reads black.
- **glTF 2.0 import.** `RendrixScene.loadGltf()` loads a `.glb` or a `.gltf` with embedded buffers:
  static triangle meshes, node hierarchy as world matrices, `pbrMetallicRoughness` factors, base-colour
  textures, `emissiveFactor`, `alphaMode: BLEND` and `doubleSided`.

### CSS and layout fidelity

- **Shrink-to-fit tables and `table-layout: fixed`.** An auto-width table is as wide as its columns
  instead of filling its container, and a column's declared width is a minimum it may still grow past.
- **Floats pack side by side and shrink to their content** — several floats fit one line until the
  block's width runs out, instead of each starting a new line below the last.
- **`mask-image` masks per pixel.** The compositing layer samples the mask's alpha across the box
  instead of folding it into one average opacity, so a gradient or a shaped PNG masks exactly.
- **`writing-mode` lays text out in vertical columns** (`vertical-rl` / `vertical-lr`), with the
  inline limit and the physical `(width, height)` answer threaded through the measurer.
- **Conformance is recorded with the build it came from:** 17/18 (94.4%) on the WPT subset in
  [docs/WPT.md](docs/WPT.md), dated 2026-12-09 and pinned to the runtime commit it ran against.

### Web target

- **`localStorage`/`sessionStorage` persist through the page**, backed by the origin's real storage
  rather than a per-run copy.
- **WebSockets and dedicated Workers run on the browser's own implementations.** Both previously
  answered `error` — the native transport needs an OS thread per connection or per worker and wasm
  has none. A browser `WebSocket` keeps the native event order and the 16-messages-per-frame budget;
  a browser `Worker` runs the bundle module (its relative imports rewritten to blob URLs) with
  `postMessage` on the same `structuredClone` codec, so a worker behaves as it does on desktop apart
  from running on the browser's engine.
- **`prefers-reduced-motion` and `prefers-contrast` follow the browser.** `matchMedia` answers from
  the page's own queries, updates on the browser's `change` event rather than a synthetic `resize`,
  and `@media (prefers-reduced-motion: reduce)` in a stylesheet re-filters with it.
  `prefers-contrast` is tri-state (`more`/`less`/`no-preference`) instead of one boolean.

### Accessibility

- **ARIA reaches the accessibility tree.** `aria-expanded`, `aria-checked` (including `mixed`),
  `aria-pressed`, `aria-selected`, `aria-disabled`, `aria-required`, `aria-invalid`, `aria-live` (with
  the implicit politeness of `status`/`alert`), `aria-level`, `aria-setsize`/`aria-posinset`,
  `aria-current` and `aria-haspopup` are read, `aria-labelledby`/`aria-describedby`/`aria-controls`/
  `aria-activedescendant` are exposed as node relations, and `<img alt="">` is decorative. Repaints
  push a diff: a repaint that changes nothing sends nothing.
- **Focus behaves.** `tabindex="-1"` takes programmatic focus but is not a tab stop, `aria-modal`
  traps Tab and pulls focus in, and removing the focused element or its dialog returns focus to the
  control that held it before. `role="button"` elements answer Enter and Space.
- **The engine-painted select and date picker are keyboard operable** — a `listbox` of `option`s
  driven by arrows/Home/End with `aria-activedescendant`, and a modal `dialog` that focuses the
  selected day and announces each day by its full date.

### Storage and network APIs

- **`localStorage` is durable.** One SQLite database per app (WAL, `synchronous = FULL`, one
  transaction per mutation) instead of a JSON file rewritten on every write, so a value is on disk
  before `setItem` returns and a process killed at any point reads back exactly what it was told was
  saved. A test spawns a child, writes, aborts it mid-run, and reads the values back from a second
  process. 5 MiB per app is enforced with a `QuotaExceededError` and reported by
  `rendrix.store.quota`/`usage()`; a pre-existing `localStorage.json` is imported once and renamed.
  SQLite comes from the bundled C source, so no system library is needed on any target; `rusqlite`
  has no wasm32 backend, so the web target keeps its in-memory areas. See
  [docs/STORAGE.md](docs/STORAGE.md).
- **`XMLHttpRequest` 2.0.** `open`/`send`/`setRequestHeader`/`getResponseHeader`/
  `getAllResponseHeaders`/`overrideMimeType`/`abort`, `readyState` 0→1→2→3→4 with `readystatechange`
  and the `loadstart`/`progress`/`load`/`error`/`abort`/`timeout`/`loadend` sequence (plus
  `xhr.upload` events), `responseType` `""`/`text`/`json`/`arraybuffer`/`blob`, and a configurable
  `timeout`. It rides the same host request as `fetch`, so `permissions.network`, `data:` URLs and
  bundled asset paths behave identically.

### Internationalization

- **`Intl` over bundled CLDR 48 data — ECMA-402 formatting without ICU.**
  `Intl.NumberFormat` (decimal, percent, currency with symbol/code/name and accounting negatives,
  compact notation, fraction and significant digits, grouping, sign display), `DateTimeFormat` (date
  and time styles, component options, `formatToParts`), `PluralRules` (cardinal and ordinal),
  `RelativeTimeFormat` and `Collator`, with `localeCompare` and the `toLocale*` methods routed
  through them in the window and in workers. Six locales ship — `en-US`, `en-GB`, `de-DE`, `fr-FR`,
  `es-ES`, `ja-JP` — as a curated subset costing **5.7 KB for `en-US` and 36 KB for all six**,
  against **379 KB** of CLDR data for the `formatjs` polyfill alone. Deliberate gaps are reported
  rather than approximated; [docs/LOCALES.md](docs/LOCALES.md) lists every one.

### Adapters and ecosystem

- **Runnable React and Solid examples** — small but real apps (async fetch, filtered list, detail
  pane, validated form) that each adapter's test suite builds and replays in the real runtime, so the
  examples are proof rather than decoration.
- **Experimental Vue 3 adapter** (`packages/vue-adapter`) via `createRenderer`, with its own example.
- **Per-file JSX runtime:** a `/** @jsxImportSource <pkg> */` pragma lets a `.tsx` file target a
  different runtime than the build's default, and the synthesised import is resolved and bundled like
  a written one.

### Developer tooling

- **`--devtools` overlay inspector** with an element picker, box model, computed style and live engine
  statistics — ordinary DOM drawn by the engine itself, fed by the same snapshot as `--inspect`,
  requested only while the panel is open and never installed in a build started without the flag.

### Platform fixes

- **Linux and BSD: a GPU without Vulkan no longer stops the window opening.** The desktop backend set
  now also enables GL/EGL and retries with a software adapter when no hardware one exists, and asks
  only for the limits the adapter reports.
- **Unix: packed programs are executable and self-update works across filesystems.** `pack` wrote its
  output with mode 0644, so a program packed directly rather than through `rendrix package` could not
  be launched; it now inherits the runtime's execute bits. `update.install` renamed the download from
  the temp directory straight over the executable, which fails with `EXDEV` wherever `/tmp` is a
  separate filesystem; it now copies next to the executable, sets the mode first, and renames.
- **macOS: notification click and dismiss events survive extra windows.** Each window built its own
  `UNUserNotificationCenter` setup and replaced the process-wide delegate, which the center holds
  weakly, so closing a `window.open` window silenced events for every window. One shared center now
  serves them all.
- **Linux: windows carry the application's name as their Wayland `app_id` / X11 `WM_CLASS`**, so
  compositors can match a `.desktop` file, group windows and pick an icon instead of seeing an
  anonymous window.
- **`KeyboardEvent.code` reports `MetaLeft`/`MetaRight`** for the Command and Windows keys; the native
  shell had been forwarding winit's `SuperLeft`/`SuperRight`.
- **A timed-out swapchain acquire no longer loses the frame.** On `SurfaceError::Timeout` the engine
  had already consumed its display list and nothing asked again, which could leave a window stale
  after being un-minimized; it now requests a forced present.
- **A listener that owns `currentTarget` no longer aborts a dispatch.** Solid's delegated handlers
  replace `currentTarget` with a getter-only accessor, which made the dispatcher throw on its way out
  of `dispatchEvent` — skipping bubbling and the form submission behind a submit button.

### Performance

- **Layout no longer pays two whole-tree walks it cannot use.** The float/clear re-arrange pass and
  Taffy's mixed-`calc()` probe now run only when some live computed style actually needs them. Quiet-machine
  medians over five interleaved runs, display list unchanged: one-item text edit **4.44 → 4.01 ms**,
  add/remove ten items **3.98 → 3.17 ms**, hover **2.04 → 1.74 ms**, scroll **2.31 → 1.97 ms**,
  viewport resize **10.67 → 9.84 ms**, idle **1.99 → 1.78 ms**.
- **Cold start is 99.5 ms to first frame** (median of five quiet runs), 454.3 ms of startup.
- **The benchmark reports where layout time goes** — box generation vs Taffy, and Taffy split into
  sync / solve / collect, plus a `csv,` line per scenario so runs can be diffed.
- **A soak driver exists** (`rendrix-runtime soak <app> --seconds N`), and the first 30-minute run is
  recorded in [docs/RELEASE_CHECKLIST.md](docs/RELEASE_CHECKLIST.md): 74,298 frames, with the drift
  measured against a static-page control and attributed to the bounded paragraph cache rather than an
  unbounded leak.

### Release engineering

- **One command cuts a release:** `npm run release -- <version|major|minor|patch>` rewrites all
  sixteen version tokens and *fails rather than shipping one stale*. `--dry-run` and `--check` included.
- **Tag-triggered publish:** `.github/workflows/release.yml` runs on `v*`, refuses a tag that disagrees
  with any version token, runs the CLI suite and publishes with provenance.
- **CI caches compilation and shards the long legs.** `sccache` plus `Swatinem/rust-cache`; two engine
  shards per OS; a dedicated runtime/size job; PR runs cancel superseded runs instead of queueing.
- **A `wasm-check` leg now checks `rendrix-web` for wasm32** — the first CI evidence that target has ever
  had, after it could stop compiling on `main` unnoticed.
- **Adapter suites run in CI** against the runtime binary the `runtime` job builds, so they no longer
  skip themselves for want of a runtime.
- **A binary size budget is enforced**, and both budgets were raised for two measured causes:
  `rusqlite` compiling the bundled SQLite C source into every target (~1.88 MiB of the step measured
  2026-12-11), and the `Intl` prelude with its 36,579 B of CLDR data. The CI-measured release build is
  **21,418,496 B on `win32-x64`** against a **21,846,866 B** budget, and **16,719,912 B on
  `android-arm64`** against **17,054,310 B** — measurement plus the file's usual 2% headroom.

---

## Upgrade notes

- **Version:** `0.5.4` → `0.6.0`.
- **Linux engine builds now need ALSA headers** (`libasound2-dev`). CI installs them.
- **H.264 is on for Windows, macOS and Linux** and off for Android, iOS and wasm, where `<video>` still
  plays its audio track and names the missing decoder rather than failing silently.
- **Video seek semantics changed:** `currentTime = t` restarts at the nearest keyframe and rolls forward
  to the picture playing at `t`, so a seek into a B-frame stream returns the correct frame rather than a
  later one.
- **A finished `<audio>`/`<video>` is no longer `paused`.** If you were keying off `paused` to detect
  end-of-playback, key off `ended`.
- **`localStorage` is a SQLite database per app**, not a JSON file rewritten on every write. An
  existing `localStorage.json` is imported once and renamed `localStorage.json.imported`. Storage is
  capped at 5 MiB per app, refuses writes past it with `QuotaExceededError`, and is not encrypted —
  any process running as the user can read it.
- **`XMLHttpRequest` refuses synchronous requests.** `open(..., false)` throws `NotSupportedError`,
  because a blocking request would stall the frame loop.
- **`Intl` has no time-zone database.** `timeZone` accepts `'UTC'`, a fixed offset, or nothing; a named
  IANA zone such as `'America/New_York'` throws a `RangeError` that says why.
- **The runtime binary grew, and the size budgets say so.** `win32-x64` is budgeted at 21,846,866 B and
  `android-arm64` at 17,054,310 B; see `size-budgets.json` for the measured numbers and both causes.
- **Publishing a `v*` tag requires the `NPM_TOKEN` repository secret.** Without it the tag build fails at
  publish rather than uploading nothing; see [docs/RELEASING.md](docs/RELEASING.md).

---

## Known limitations

Stated plainly, because a release note that overstates is worse than a short one.

- **The manual screen-reader pass has not been run.** [docs/A11Y_CHECKLIST.md](docs/A11Y_CHECKLIST.md)
  splits its steps into what a test asserts about the tree and what only a person driving Narrator,
  NVDA, VoiceOver or Orca can confirm. The second column is unexecuted.
- **Accessibility gaps remain in the tree itself:** `display: none` subtrees are not pruned, there is
  no `aria-owns` or radiogroup relation, and contrast has not been measured.
- **macOS and Linux hardware verification is unrecorded.** The GL fallback, the shared notification
  center, the Wayland `app_id` and the swapchain-timeout present are compile-checked or unit-tested
  only; none has been observed on the machine it is for.
- **The WPT subset is 17/18, not clean.** `table-sections-caption-col` fails one check: in a 200px
  two-column table the second cell starts at `x = 96` where the browser gives 100, so the columns come
  out slightly uneven. The figure covers this project's own subset only and claims no browser parity.
- **Mutation latency is 4.01 ms, not the 3 ms goal.** The residual is Taffy's whole-column flex re-solve
  returning ancestors stale; closing it needs a Taffy change, and the scaling curve is written down in
  [docs/PERFORMANCE_AUDIT.md](docs/PERFORMANCE_AUDIT.md) for whoever picks it up.
- **The soak run characterised the growth, it did not prove a plateau.** Private bytes drifted about
  1.5 MB/min over ten minutes while the page appended a row per second; the control page was flat, so
  the drift is the paragraph cache filling toward its 8,192-entry cap. A 45-minute run over a fixed text
  set is the check that would confirm it.
- **`Intl` scope:** no IANA time-zone data, no scientific or engineering notation, no `unit` style, no
  `formatRange`, `numberingSystem` is always `latn`, and collation is a Unicode-decomposition ordering
  without per-locale tailorings (Swedish `å ä ö` sort with their base letters). `currencyDisplay: 'name'`
  names the currencies with a local symbol plus a curated 27 and falls back to the ISO code otherwise.
  [docs/LOCALES.md](docs/LOCALES.md) is the full list.
- **`XMLHttpRequest` scope:** synchronous requests throw, the transport buffers so `readyState` 2 and 3
  arrive with the body, `responseType = "document"` is ignored, and XHR is not defined inside workers.
- **glTF scope:** static meshes only. Skinning, morph targets, animation, glTF cameras/lights, sparse
  accessors, Draco/meshopt/KTX2 and external `.bin` files are rejected or ignored with a named error.
- **`mask-image` scope:** the mask covers the border box; there is no `mask-size`, `mask-position`,
  `mask-repeat` or `mask-mode` yet.
- **`writing-mode` scope:** glyphs inside a vertical column are drawn on the horizontal baseline, so a
  column reads sideways rather than rotated. `text-orientation` is the remaining gap.
- **Float scope:** a float does not narrow the lines of a sibling block — the containing-block
  boundary is the remaining gap.
- **Storage scope:** another tab's writes are not merged (no `storage` events), nothing is encrypted,
  and a corrupt database leaves script with storage that dies with the process.
- **Window icons are still not set** on Linux, even though windows now have an `app_id` to attach one to.
- **H.264 scope:** progressive MP4 only — no fragmented MP4, HLS, VP9/AV1/WebM or subtitles.
- **The Vue adapter is experimental** and pins `vue@3.5.24`.

---

## Not in this release

- **The Taffy layout change that closes the 3 ms mutation goal.** It is the next substantive engine
  item; [docs/PERFORMANCE_AUDIT.md](docs/PERFORMANCE_AUDIT.md) records where the 4.01 ms goes and how
  the cost scales.
- **The manual assistive-technology pass.** [docs/A11Y_CHECKLIST.md](docs/A11Y_CHECKLIST.md) is a
  procedure until someone runs it on a built app.
- **macOS and Linux hardware verification** — including the GL-only adapter path on real hardware.
- **A browser pass on the web target:** loading a real GPU page and exercising the browser-backed
  APIs in an actual browser is still open work, and the WebGL2 fallback has not been verified there.
