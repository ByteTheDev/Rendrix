# Rendrix Implementation Roadmap

Date of original audit: 2026-11-14. **Updated 2026-12-09** to reflect the 0.5.4 release. Status reflects
verified source and tests, not README claims. The authoritative feature list is
[COMPATIBILITY.md](COMPATIBILITY.md); measurements are in [PERFORMANCE_AUDIT.md](PERFORMANCE_AUDIT.md).
0.5.2 (2026-12-03) added container units, the range input, table spans, notifications, global shortcuts,
the tray and new CLI templates; 0.5.3 (2026-12-05) added desktop services and experimental Android/iOS
support; 0.5.4 (2026-12-09) adds `<audio>` playback, WOFF/WOFF2 `@font-face`, float text wrap, the
constraint-validation bubble and the `rendrix docs`/`mcp`/`setup` commands. The last exact full-workspace
count is from 2026-11-24: 410 Rust tests passing (2 ignored), 44 CLI tests and 2 Solid adapter tests; a
later full-workspace run during 0.5.4 development was green but recorded only approximately (~450 across
the crates), and the rest of 0.5.2–0.5.4 was verified per crate. Re-run `cargo test --workspace` on the
revision you are building for the current count.

## Current state

The last exact full-workspace count is from 2026-11-24: **410 passed / 0 failed / 2 ignored** (the two
ignored session-level variants are superseded by engine/renderer-level tests); CLI 44/44, Solid adapter
2/2. A later full-workspace run during 0.5.4 development was green but recorded only approximately (~450
across the crates), and 0.5.2–0.5.4 were otherwise verified per crate. The React adapter's 3 tests,
including its 16-step real-runtime matrix, pass. CSS at-rules, compositing, DOM APIs, canvas, forms, text, media
and the web target are **committed and released** in 0.5.0 through 0.5.4.

Landed task IDs: R0.2, R1.1–R1.4, R2.1, R2.3, R3.1, R3.2, R3.5, R4.1–R4.3,
R5.1 (Solid, React, Vue experimental), R5.2 (snapshot inspector), plus 3D scenes, the wasm web target and mobile-input scaffolding.
Partial: R3.3, R3.4, R2.3 (real-OS verification of notifications/shortcuts/tray), R6.3 (audio landed;
the video frame pipeline is in place, but no codec is compiled in), R6.4 distribution. Open: R2.2, the web-target follow-ups,
manual accessibility verification, a quiet-machine cold-start absolute and scale measurement. A
concurrent-load cold-start re-measurement landed in 0.5.1 (see R1.3 and the performance audit).

## Guiding priorities (updated 2026-12-10)

1. ~~Re-measure cold start on a quiet machine.~~ Done: 99.5 ms first frame (median of 5 quiet runs),
   startup 454.3 ms — `docs/PERFORMANCE_AUDIT.md`, section "Quiet-machine baseline".
2. Mutation latency under 3 ms (120 FPS) - **open, re-scoped as "needs a Taffy change"**. Quiet
   measurement: 4.01 ms for a one-item text edit after removing two whole-tree layout passes. The
   residual is Taffy's own solve: 1.03 ms at 1,000 items rising to 4.32 ms at 3,000, because Taffy 0.9
   clears the caches of every ancestor when a descendant is marked dirty and then re-runs a dirty flex
   container over all of its siblings. Removing it needs a Taffy change (an upstream fix, or a vendored
   patch), which is a dependency decision, not an implementation detail.
3. macOS/Linux validation on real hardware plus the manual screen-reader pass in [A11Y_CHECKLIST.md](A11Y_CHECKLIST.md).
4. Web-target gaps: browser verification of the WebGL2 fallback, import cycles, runaway-script interrupt.
5. Scale measurement: 50k+ nodes and a second machine/GPU.
6. Compatibility gaps with high web value: the remaining CSS rows in COMPATIBILITY.md (rotated
   vertical glyph runs, floats across containing blocks, percentage table columns).
7. Ecosystem: the overlay inspector on top of the `--inspect` snapshot has landed (`--devtools`); the
   React adapter's integration test is green as of 0.5.5 development. A devtools protocol has not.

## Phase 0 — Stabilize and measure

### R0.1 Fix review and commit — done
- The CSS parser (non-finite keyframe offsets), border-width, QuickJS array unwrap and session element-unwrap
  fixes landed with the engine rewrite and are shipped in 0.5.0/0.5.1. No uncommitted batch is pending.

### R0.2 Expand benchmarks
- **Status:** done. Criterion micro-benchmarks live in `engine/crates/*/benches/` (css, engine, taffy,
  text, js, pipeline) plus a Node transpile bench; allocation/shape assertions in
  `rendrix-runtime/tests/regression.rs`. Timing is informational; budgets are asserted.

## Phase 1 — Performance foundations

### R1.1 Incremental box generation — done
Persistent per-element boxes and dirty-subtree patching replace the full `build_root` rebuild. Correctness
is guarded by `patch_tree_splices_non_root_units_instead_of_rebuilding` and
`patched_tree_matches_full_rebuild_across_mutations`. Mutations improved from ~8.7 ms to ~6.5–7 ms,
and to 4.01 ms for a one-item text edit once the two whole-tree post-passes were gated (2026-12-10).

### R1.2 Media-query-aware restyle — done
Stylesheet/`RuleSet` caching plus media/viewport-dependency flags skip restyle when viewport-dependent rules
are absent. Viewport resize improved from ~36 ms to ~10 ms (below the 15 ms goal).

### R1.3 Cold-start font cache — done; quiet absolute recorded
The font database is serialized to a disk cache (keyed to reject tampering) and shaping uses an LRU with
quantised widths. 0.5.1 added template rewraps, parallel first-frame prewarm, a background font-DB load and
headless-init overlap; medians of three concurrent-load `bench 1000` runs reported a first frame of 416.0 →
81.0 ms and startup 684.6 -> 419.5 ms. **The 81.0 ms figure was measured under concurrent load and is
superseded**: the quiet-machine median is **99.5 ms to first frame** with 454.3 ms of startup
(2026-12-10, five runs, no other compiler on the box), in
[PERFORMANCE_AUDIT.md](PERFORMANCE_AUDIT.md) section "Quiet-machine baseline".

### R1.4 Glyph atlas LRU — done
Least-recently-used eviction replaces the full clear; overflow recovery is covered by a renderer pixel test.

## Phase 2 — Accessibility and platform

### R2.1 Accessibility tree (AccessKit) — tree and focus tested, manual verification open
`rendrix-js` builds role/name/state/bounds from the DOM, reflects the ARIA state and relation
attributes to the tree, and pushes a diff instead of the whole tree on each repaint;
`accesskit_winit` bridges UIA/NSAccessibility/AT-SPI and routes AT actions into `Session`. Tab order,
`tabindex=-1`, `aria-modal` focus trapping, focus restore on removal, and keyboard operation of the
engine-painted select popup and date picker are covered by `tests/a11y.rs`, with tree shape in
`tests/platform.rs` and `tests/regression.rs`.
**No manual Narrator/NVDA/VoiceOver/Orca pass has been recorded** — see [A11Y_CHECKLIST.md](A11Y_CHECKLIST.md).

### R2.2 macOS and Linux validation — open
CI config builds and tests three desktop targets, but no results are recorded and no hardware run has been
done. Font paths, clipboard and IME are the expected portability risks. Procedure:
[RELEASE_CHECKLIST.md](RELEASE_CHECKLIST.md).

### R2.3 Platform services — mostly done
Native file dialogs (`rfd`), multi-window, native file drag-and-drop, external links and the update client
are implemented and tested (`tests/platform.rs`). 0.5.2 added notifications, global shortcuts and the tray
(Windows, macOS, Linux; notifications also on the web and in the iOS backend), tested against a headless
backend; hands-on checks per OS are still open.
Android and iOS shells and packaging exist as an experimental first version ([MOBILE.md](MOBILE.md)); device
testing, a composing Android IME, system clipboard and platform dialogs remain.

## Phase 3 — Rendering and web platform

### R3.1 Canvas 2D — done (subset)
CPU-rasterized, GPU-composited context: paths, fill/stroke/gradients, transforms, text, shadows, images,
`get/putImageData`, `toDataURL`/`toBlob`, clipping, Porter-Duff and separable blend modes, `Path2D` and
`OffscreenCanvas`. Video sources, patterns, canvas filters and `webgpu`/`bitmaprenderer` contexts remain out.

### R3.2 IntersectionObserver — done
Thresholds, `rootMargin` and per-frame delivery, with observer tests in `rendrix-js`.

### R3.3 Form controls — partial
Undo/redo, full constraint validation API, select popup and keyboard navigation, file and date pickers,
`stepUp`/`stepDown`/`valueAsDate`, native file drops and the range input (0.5.2) are in. Open: visual
script-synthesized draggable-element DnD.

### R3.4 CSS gaps — partial
Landed: `:has()`, `@supports` (real evaluation), `@layer` (reversed for `!important`), `@container` size
queries, nesting, `@import`, `calc()` with mixed units, `grid-template-areas`, `word-break`, line-clamp,
`text-overflow: ellipsis`, real blur/backdrop-filter/polygon clips, per-side border colours and dashed/
dotted borders, `:focus-visible`, font-DB cache. Container units, table spans and column sizing landed in 0.5.2, and WOFF/WOFF2 `@font-face` containers
landed with the web-font decode. Shrink-to-fit tables with `table-layout: fixed`, side-by-side
float packing with shrink-to-fit floats, per-pixel `mask-image` and vertical column layout for
`writing-mode` landed with the fidelity batch (the matrix rows in COMPATIBILITY.md carry the
remaining detail: percentage columns in an auto-width table, floats that never reach across
containing blocks, and rotated vertical glyph runs). Open: the rest of the CSS gap list.

### R3.5 Shadow DOM and custom elements — done (minimal)
Open/closed shadow roots, `customElements.define/get/whenDefined/upgrade` and connected/disconnected
callbacks. No closed-root styling APIs or full form-associated custom elements.

### R3.6 3D scenes — experimental, GPU path upgraded
`RendrixScene.createScene(...)` plus a `webgl`/`webgl2` alias rasterize JSON-described scenes into a canvas
texture; a GPU scene backend (`scene3d.rs`, `Item::Scene3D`) composites `<rendrix-scene>` / `<canvas data-3d>`
hosts. The JS→GPU bridge was repaired (it silently rejected every scene before) and the GPU forward pass now
has Depth24Plus testing, up to 4 directional + 4 point lights with range falloff, alpha blending with
back-to-front sorting, optional backface culling, frustum culling, and UV-mapped material textures
(`RendrixScene.setTexture`). Still missing: shadows, glTF, PBR, skeletal animation, instancing, and
real WebGL shaders/framebuffers. This is not a full 3D engine.

### R3.7 Web target (`rendrix-web`) — experimental
The same engine compiled to wasm runs in a Worker using the browser's JS engine. Pointer/touch/keyboard/IME,
fetch, canvas and rendering work under SwiftShader WebGPU. The renderer now has a WebGL2 fallback
(uniform-backed instances and polygon clip, selected from device limits) covered by a native
downlevel-limits pixel test; a browser run without WebGPU is still unrecorded. Storage persists through
the page's own `localStorage`/`sessionStorage`, WebSockets and dedicated workers run on the browser's
own APIs, and `prefers-reduced-motion`/`prefers-contrast` follow the page's media queries (adaptive
stylesheets follow `prefers-reduced-motion` too). Open: browser verification of a real GPU-page load,
static import cycles, and a runaway-script interrupt (native QuickJS has a 5 s/task budget; the
browser's engine has none).

## Phase 4 — JavaScript and TypeScript parity

### R4.1 Direct JS support — done
`--check-js` and the `allowJs: true` / `checkJs: false` contract, an actionable dev-loader error for TS/JSX
directories, and JS/linker micro-benchmarks all landed.

### R4.2 Source maps — done
`tsc` maps stored per module in `bundle.sourceMaps` (an additive `rendrix-app/1` field); the runtime remaps
`at name (file:line:col)` frames. Invalid maps are ignored.

### R4.3 Hot reload — done
The dev loop diffs `bundle.modules`, writes `.rendrix/hot-update.json`, and the running app hot-swaps modules
in a fresh JS runtime on the live DOM. State preservation is script-cooperative; failed updates keep the
last-good tree. `--no-hot` restores restart behaviour.

## Phase 5 — Developer ecosystem

### R5.1 Framework adapters — React and Solid done, Vue experimental
`packages/solid-adapter` runs upstream `solid-js` on the Rendrix DOM (mount/update/cleanup/events/`Show`/`For`,
14-step headless matrix). `packages/react-adapter` is an experimental `react-reconciler` host config whose
3 tests pass, including a 16-step headless matrix (mount, events, update, Suspense fallback → resolve,
conditional unmount + cleanup, keyed list update, root unmount). `packages/vue-adapter` is a new
experimental `createRenderer` custom renderer over the same DOM (Composition API, `watch` cleanups,
components/props/emits, keyed lists), runtime-only — no templates. Each of the three ships a runnable
example app (`examples/{react,solid,vue}-contacts`) whose walk-through its test suite replays. A `.tsx`
file can now target an adapter's JSX runtime with a per-file `@jsxImportSource` pragma (the build resolves
the import the transform synthesizes). CI still does not run the adapter packages' tests, so every matrix
is a recorded local run.

### R5.2 Devtools / inspector — snapshot and overlay done; no devtools protocol
`rendrix-runtime --inspect out.json` dumps DOM, computed styles, layout rects, engine stats and console tail
with zero per-frame cost. `--devtools` adds a live overlay panel in a running app — element picker, box
model, computed style of the picked element and engine statistics — fed by the same snapshot and asking for
one only while the panel is open, so a build without the flag pays nothing. It is drawn with ordinary DOM,
so it needs nothing from the renderer. Still open: an attachable devtools protocol (no CDP-style socket), and
the panel itself has no text/node inspection beyond element, box model, style and stats.

### R5.3 Headless rendering — done
`rendrix render <page.html|dir> -o out.png|out.pdf|frames/` produces PNG, a one-page PDF or a PNG frame
sequence (the handoff to the video pipeline).

## Phase 6 — Application capabilities (longer term)

| Task | Status |
|---|---|
| R6.1 Multi-process / security model | Not started; single-process with capability grants is the current scope. Execution limits are not a sandbox |
| R6.2 3D rendering | Experimental scene API landed (R3.6); a full 3D engine is a separate effort |
| R6.3 Media playback (`<video>`/`<audio>`) | Landed on the desktop targets: `rendrix-media` (pure-Rust audio decoding, device-driven playback clock, `HTMLAudioElement`/`HTMLMediaElement` with events), the frame pipeline (decode-ahead worker, per-element GPU texture, `<img>`-equivalent paint with intrinsic size and `object-fit`, paint-only invalidation) and a real video decoder — OpenH264 (Cisco, BSD-2-Clause, built from source) over `mp4parse` for progressive H.264-in-MP4, with keyframe-accurate seeking. Open follow-ups: no decoder on Android/iOS/web, and no fragmented MP4, HLS, VP9/AV1/WebM or subtitles anywhere |
| R6.4 Distribution | Signing, NSIS installer, manifest and update client are wired; no signed/macOS/Linux install runs are recorded |
| R6.5 Mobile shells | Experimental: Android and iOS runtimes and packaging, exercised on emulator/simulator in CI only |

## Task ordering (current)

| Order | Task | Impact |
|---:|---|---|
| 1 | Re-measure cold start on a quiet machine and publish mutation numbers | Performance claims |
| 2 | macOS/Linux validation + manual AT pass | Real-world use |
| 3 | Browser verification of the WebGL2 fallback and web-target API gaps | Browser target viability |
| 4 | 50k-node and second-machine benchmarks | Scaling knowledge |
| 5 | CSS/API gap list (R3.3/R3.4) | Web compatibility |
| 6 | React adapter integration test and overlay inspector (both landed) | Ecosystem |

## What Rendrix is NOT close to today

- Browser: no full HTML5 tree builder, no security/multi-process model, no navigation, no full CSS.
- IDE class app: no terminal/pty, no process model; the devtools overlay is in-process only (no attachable protocol).
- Full 3D engine or video editor: the GPU scene path has depth testing, but there is no PBR, glTF, skeletal animation or instancing; no media decoding or timeline either.
- Complex multi-window desktop: several windows, dialogs, tray and global shortcuts exist; none are verified beyond Windows.

## Dependencies and blockers

- Cold-start and mutation work depend on trustworthy measurements, not on new architecture.
- Web-target features are independent of native features but must not regress the 1 ms hover/scroll path.
- Framework adapters depend on DOM fidelity (R3.3/R3.4) and stable hot reload (R4.3); a template compiler
  for the Vue adapter would additionally need a build-pipeline hook.
- macOS/Linux validation and the AT pass need hardware/CI runs, not code changes alone.

## Tests required per phase

- Performance: re-run `bench 1000` on a quiet machine after each change; keep the equivalence tests green.
- Platform: `tests/platform.rs`, `tests/mobile.rs`, plus recorded manual runs per OS.
- Rendering: `tests/paint_gaps.rs` and renderer pixel tests for every compositing change.
- Web platform: `rendrix-js` tests plus the curated WPT subset (`node scripts/wpt.mjs`).
- Developer ecosystem: CLI tests, hot-reload session tests, the React/Solid/Vue adapter matrices and
  their example walk-throughs.
