# Rendrix v0.6.0

**Base:** `main` @ `456de470` · 72 commits since `v0.5.4` · 180 files changed

---

## What this release is

v0.5.x taught Rendrix to render a document. v0.6.0 is the release where it starts handling the things
that actually break in the wild: **real media files**, **real 3D scenes**, and the **CSS layout cases**
— tables, floats, masks, vertical text — that a synthesised test document never exercises. Alongside
that, the operational side got real: CI that can be trusted, and a release you cut with one command.

Every item below is on `main`, and where a measurement is quoted it is written down in
[docs/PERFORMANCE_AUDIT.md](docs/PERFORMANCE_AUDIT.md), [docs/WPT.md](docs/WPT.md),
[docs/RELEASE_CHECKLIST.md](docs/RELEASE_CHECKLIST.md) or [CHANGELOG.md](CHANGELOG.md).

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

- **`localStorage` and `sessionStorage` persist through the page**, backed by the origin's real
  storage rather than a per-run copy.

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
- **A listener that owns `currentTarget` no longer aborts a dispatch.** Solid's delegated click and
  input handlers replace `currentTarget` with a getter-only accessor, which made the dispatcher throw
  on its way out of `dispatchEvent` — skipping bubbling and the form submission behind a submit
  button. Only those two assignments are tolerant now; every other dispatch error keeps its own
  signalling.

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
- **A binary size budget is enforced.** `size-budgets.json` records a byte budget per packaging target
  and the check fails with the overage and names the budget to raise.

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
- **Publishing a `v*` tag requires the `NPM_TOKEN` repository secret.** Without it the tag build fails at
  publish rather than uploading nothing; see [docs/RELEASING.md](docs/RELEASING.md).

---

## Known limitations

Stated plainly, because a release note that overstates is worse than a short one.

- **The manual screen-reader pass has not been run.** [docs/A11Y_CHECKLIST.md](docs/A11Y_CHECKLIST.md)
  is a checklist, not a record.
- **macOS and Linux hardware verification is unrecorded.** The GL fallback path is compile-checked in CI
  and has not been observed drawing a frame on a GPU-only-under-GL machine.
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
- **glTF scope:** static meshes only. Skinning, morph targets, animation, glTF cameras/lights, sparse
  accessors, Draco/meshopt/KTX2 and external `.bin` files are rejected or ignored with a named error.
- **`mask-image` scope:** the mask covers the border box; there is no `mask-size`, `mask-position`,
  `mask-repeat` or `mask-mode` yet.
- **`writing-mode` scope:** glyphs inside a vertical column are drawn on the horizontal baseline, so a
  column reads sideways rather than rotated. `text-orientation` is the remaining gap.
- **Float scope:** a float does not narrow the lines of a sibling block — the containing-block
  boundary is the remaining gap.
- **Web storage scope:** another tab's writes are not merged; there are no `storage` events.
- **H.264 scope:** progressive MP4 only — no fragmented MP4, HLS, VP9/AV1/WebM or subtitles.
- **The Vue adapter is experimental** and pins `vue@3.5.24`.

---

## Not in this release

Opened and still unmerged at the cut; these are the first candidates for 0.6.1:

- **Platform and runtime polish (#40–#44):** the Unix `pack` executable bit and cross-filesystem
  self-update, `MetaLeft`/`MetaRight` key codes, the Wayland `app_id` / X11 `WM_CLASS`, one shared macOS
  notification center per process, and presenting instead of dropping a frame when a swapchain acquire
  times out. None of these is verified on macOS or Linux hardware yet.
- **The web-target gaps (#55, #57, #59, #60):** WebSockets and Workers on the browser's own
  implementations, `prefers-reduced-motion`/`prefers-contrast` following the browser, and durable
  `localStorage` on SQLite with `XMLHttpRequest` 2.0.
- **Accessibility (#56):** ARIA state and relations reflected to the accessibility tree with
  incremental pushes, and focus handling that makes engine-painted controls usable without a mouse.
- **`Intl` over bundled CLDR data (#61).**

The next substantive engine item is the Taffy layout change that closes the 3 ms mutation goal.
