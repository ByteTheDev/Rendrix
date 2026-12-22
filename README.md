# Rendrix

[Native module SDK preview](docs/NATIVE_MODULES.md) - Build trusted Rust, C and C++ extensions
with generated TypeScript bindings for desktop QuickJS applications.

**If you can build it with TypeScript, you should be able to build it with Rendrix.**

Rendrix is a rendering engine and application runtime. Your TypeScript runs in an embedded JavaScript
engine (QuickJS), builds a real DOM, is styled by a real CSS engine, laid out with flexbox/grid/block
layout and drawn directly on the GPU with wgpu. **No Chromium. No Electron. No WebView.** Rendrix owns the
runtime, the rendering pipeline and the application platform, and is not trying to be Electron or a browser.

> **Status: early.** The first end-to-end milestone works on Windows; the web-platform surface is broad but
> incomplete, and several capabilities are approximations rather than full browser implementations.
> [docs/COMPATIBILITY.md](docs/COMPATIBILITY.md) lists exactly what is supported, partial and missing,
> and marks ✅ only where there is a test. macOS and Linux are built and tested in CI but have not been
> manually run with GPU-visible output. Rendrix is not a sandbox for hostile code; see
> [docs/SAFETY.md](docs/SAFETY.md).

```tsx
import { render } from "rendrix/jsx-runtime";

let clicks = 0;
const label = (<p>No clicks yet.</p>) as HTMLParagraphElement;

render(
  <main>
    <h1>Hello, Rendrix</h1>
    {label}
    <button onClick={() => { label.textContent = `Clicked ${++clicks} times.`; }}>Click me</button>
  </main>,
  document.getElementById("root")!,
);
```

```text
TypeScript + CSS ──rendrix build──▶ ES modules ──▶ QuickJS ──▶ DOM ──▶ style ──▶ layout ──▶ display list ──▶ wgpu
                                                       ▲                                                       │
                                   click / key / wheel ┴──────── winit window, DOM events, default actions ◀────┘
```

## Try it

```sh
npm install
npm run runtime                       # cargo build --release -p rendrix-runtime  (needs Rust)
node packages/cli/bin/rendrix.mjs doctor
npm run example                       # examples/app-counter in a native window, rebuilding on change
npm run e2e                           # scripted headless run with screenshots in .rendrix-shots/
npm test                              # Rust workspace + CLI tests
npm run wpt                           # curated CSS layout conformance subset
```

Create your own: `rendrix init my-app && cd my-app && rendrix dev` (`--template form`, `list-detail`, `3d`,
`webgpu` or `shader-playground` for other starting points). Designed starting points: `dashboard`, `notes`, `music`, `chat`, `kanban`,
`console` and `settings`. Each one uses a theme from the `rendrix/ui` design kit: graphite, paper, nocturne,
studio, brutal, terminal or atelier, with bundled fonts. Add the kit to any project with
`rendrix ui add --theme <name>`. See [Designing apps](packages/cli/docs/design.md). Ship it: `rendrix package` produces one
standalone executable that needs no Node, Bun or browser. The bare Windows `rendrix-runtime.exe` built with
the current release profile is roughly 15–16 MB; the older ≈13.8 MB figure was a *packaged app* from a
pre-0.5.0 revision and is not comparable (see [PERF_BINARY_SIZE.md](docs/PERF_BINARY_SIZE.md)). Packaging is target-driven:
`rendrix package --target win32-x86` (also `i686-pc-windows-msvc` / `ia32`) cross-packages 32-bit Windows
alongside `win32-x64` and `win32-arm64`; Linux covers `linux-x64` / `linux-arm64` plus the 32-bit
`linux-x86` (`i686-unknown-linux-gnu`), `linux-armv7` (`armv7-unknown-linux-gnueabihf`, the Raspberry Pi
32-bit target) and `linux-riscv64` (`riscv64gc-unknown-linux-gnu`) keys; x64 is the only architecture
verified on hardware here. Headless rendering to PNG, PDF or a PNG frame sequence: `rendrix render page.html -o out.png`.

Android and iOS are **experimental**: `rendrix package --target android-arm64` builds an APK and
`--target ios-arm64` (or `ios-sim-arm64`) an iOS app. See [docs/MOBILE.md](docs/MOBILE.md).

CLI: `init`, `dev`, `build`, `run`, `check`, `package`, `render`, `doctor`. Details in
[docs/BUILDING.md](docs/BUILDING.md).

## What is in the box

* **Runtime.** QuickJS behind a replaceable `JsEngine` trait, ES modules with top-level `await`, promises,
  timers, `requestAnimationFrame`, TypeScript and TSX compiled at build time, source maps and a 5 s/task
  execution-budget interrupt for runaway scripts. Dedicated Workers run in their own threads.
* **DOM and events.** Node/Element/Document APIs, selectors (including `:has()` and `:focus-visible`),
  forms with undo, constraint validation that paints a message bubble on a failed submit, and pickers,
  text editing, capture/bubble events driven by real OS
  input, `MutationObserver`, `ResizeObserver`, `IntersectionObserver`, Shadow DOM, custom elements,
  `Range`/`Selection`, `contenteditable` and native file drag-and-drop.
* **CSS.** Cascade, specificity, inheritance, `var()`, media queries, `@supports`, `@layer`, `@container`,
  nesting, `@import`, transitions, keyframes, transforms, gradients, shadows, flexbox, grid, positioning,
  overflow/scrolling, filters, `backdrop-filter`, `clip-path` and text effects. Floats are out of flow
  and text flows around them: line boxes shorten beside a `float: left | right`, lines below it use the
  full width again, and stacked floats narrow successive bands (auto-width floats, side-by-side packing
  and crosses between containing blocks are still missing). Tables and multi-column remain grid-like
  approximations. `@font-face` takes bundled TTF, OTF and TTC as well as WOFF and WOFF2, which are
  unpacked to SFNT inside the engine. See the matrix for exact gaps.
* **Rendering.** SDF rounded-rect/border/shadow shader, persistent glyph atlas, display list with culling,
  clipping and 2D transforms, a shared atlas that batches small images into one draw, offscreen compositing
  layers (isolated group opacity, separable Gaussian blur, real backdrop-filter) that are cached while unchanged,
  high-DPI, GPU-drawn Canvas 2D with a CPU fallback, SVG painting, and an experimental 3D scene API (`RendrixScene` plus a small
  WebGL subset). On one Windows 11 / RTX 3060 machine, a 9,009-node page re-renders a hover in
  ~1–1.8 ms, a DOM mutation in ~4.4–8.4 ms, and resizes in ~8–10 ms across recorded runs
  ([measurements](docs/PERFORMANCE_AUDIT.md), single-machine observations).
* **GPU access.** [WebGPU](docs/WEBGPU.md) through `navigator.gpu` and `canvas.getContext("webgpu")`, native
  over wgpu, and [`rendrix.gfx`](docs/SHADERS.md): draw any element through a WGSL function, or run a compute shader on
  typed arrays. New in 0.6.7 and run on one GPU so far (NVIDIA, Windows, Vulkan).
* **Web APIs.** `fetch` (with a cookie jar and `FormData`), `WebSocket`, `URL`, `localStorage`,
  `AbortController`, `TextEncoder`/`Decoder`, `matchMedia`, `structuredClone`, `crypto.getRandomValues`
  and `crypto.subtle.digest`, `<audio>` playback (WAV, FLAC, Ogg Vorbis, MP3 and AAC-in-MP4 through a
  pure-Rust decoder, clocked by the output device's consumed frames rather than a timer), images,
  clipboard and native dialogs.
* **Application platform.** winit window, DPI, multi-window, OS file dialogs, IME, clipboard,
  drag-and-drop, an AccessKit accessibility bridge, update checks, signing helpers, headless scripted
  testing (`--headless --script`, `--inspect`, `--screenshot`, `--pdf`, `--frame-dir`) and a frame benchmark.
* **Developer ecosystem.** `init/dev/build/run/check/package/render/doctor`, state-preserving hot reload,
  a direct-DOM JSX runtime, React/Solid/Vue adapters that run the real framework on this DOM
  (each with a runnable example app) and an experimental WebAssembly target (`rendrix-web`) that runs
  the same engine in a browser Worker with the browser's own JS engine.

Known gaps include manual screen-reader and macOS/Linux GPU-visible validation, a WebGL2 fallback run
in a browser without WebGPU, Service Workers, IndexedDB, and WebGPU in the web target and in workers. Remaining CSS gaps
include percentage columns in auto-width tables, floats spanning containing blocks, rotated vertical
glyph runs and mask sizing and positioning. See the [compatibility matrix](docs/COMPATIBILITY.md) for
feature-level status and test evidence and the [roadmap](docs/ROADMAP.md) for verification priorities.

## Repository

| Path | |
|---|---|
| `engine/` | Rust workspace: `rendrix-css`, `-dom`, `-layout`, `-gfx`, `-core`, `-js`, `-runtime`, `-web` |
| `packages/cli/` | The `rendrix` command (Node): build pipeline, packaging, templates, tests |
| `packages/types/` | TypeScript declarations and JSX types (`rendrix`, `rendrix/jsx-runtime`) |
| `packages/react-adapter/` | `react-reconciler` host config for React 19 on the Rendrix DOM, with integration coverage documented in the [adapter guide](docs/ADAPTERS.md) |
| `packages/solid-adapter/` | Solid reactivity adapter that renders on the Rendrix DOM |
| `packages/vue-adapter/` | Experimental `createRenderer` adapter: Vue 3 on the Rendrix DOM |
| `examples/react-contacts/`, `examples/solid-contacts/`, `examples/vue-contacts/` | A list/detail/form app per adapter, each with a scripted headless walk-through |
| `examples/app-counter/` | The milestone application and its scripted end-to-end test |
| `examples/app-3d/` | 3D scene example |
| `examples/webgpu/` | WebGPU triangle, compute-driven particles under DOM controls, several canvases on one device |
| `examples/shaders/` | Procedural and post-processing shaders on elements, a canvas as a texture, a compute kernel |
| `examples/canvas-2d/` | Up to 50,000 animated Canvas 2D shapes |
| `website/` | Marketing site, in-page documentation tabs (synced from `docs/`) and the full documentation page (`documentation.html`, built from `packages/cli/docs/` by `node website/build-docs.mjs`) |
| `video/` | Optional Remotion project that renders launch videos from the Render/frame-sequence pipeline (not part of the engine) |
| `docs/` | [Architecture](docs/ARCHITECTURE.md), [graphics](docs/GRAPHICS.md), [WebGPU](docs/WEBGPU.md), [shaders](docs/SHADERS.md), [adapters](docs/ADAPTERS.md), [compatibility](docs/COMPATIBILITY.md), [building](docs/BUILDING.md), [mobile](docs/MOBILE.md), [safety](docs/SAFETY.md), [performance](docs/PERFORMANCE_AUDIT.md), [binary size](docs/PERF_BINARY_SIZE.md), [roadmap](docs/ROADMAP.md), [accessibility plan](docs/ACCESSIBILITY_PLAN.md) |

Earlier versions of this project compiled a static HTML subset to a native view tree and shipped an Electron
compatibility layer. That direction was replaced; the old code remains in git history
(tag `checkpoint/pre-engine-transformation`).

MIT licensed.
