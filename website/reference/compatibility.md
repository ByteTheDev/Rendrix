# Compatibility matrix

Rendrix is **not a browser** and does not claim browser compatibility. This page lists what is
implemented and covered by an automated test (✅), implemented with known gaps (🟡), and not
implemented (❌). Anything not listed is not supported. Tests live next to the code:
`engine/crates/*/src` (unit), `engine/crates/rendrix-runtime/tests` (input/frame integration, GPU pixels),
`packages/cli/test` (build pipeline, runs bundles in the real runtime).

Manually verified platform: **Windows 11, NVIDIA GeForce RTX 3060, Vulkan** (windowed at 125 % DPI and
headless). macOS and Linux are built and tested in CI (`.github/workflows/ci.yml`), but no GPU-visible
manual run has been recorded there; GPU tests skip themselves when CI has no adapter. The same distinction
applies to the non-x64 Windows and Linux packaging targets: compile-checked or cross-packaged, not manually
run on hardware here.

Architecture note: the verified Windows platform above is **x64**. Windows **ARM64** (`aarch64-pc-windows-msvc`,
key `win32-arm64`) and **x86 / 32-bit** (`i686-pc-windows-msvc` / `i686-pc-windows-gnu`, aliases `x86` / `ia32`,
key `win32-x86`) are supported packaging targets compile-checked in CI, but neither has been manually run on
hardware here — treat them as packaged/compile-checked, not hardware-verified.

The same applies to the non-x64/arm64 Linux keys: `linux-x86` (`i686-unknown-linux-gnu`), `linux-armv7`
(`armv7-unknown-linux-gnueabihf`, aliases `armv7` / `armhf`, the Raspberry Pi 32-bit target) and
`linux-riscv64` (`riscv64gc-unknown-linux-gnu`, alias `riscv64`) are **packaging targets** — the CLI resolves
and cross-packages them (target resolution is test-covered), and CI compile-checks the runtime for each
triple, but no Linux build of any architecture has been manually run with GPU-visible output here.

## JavaScript and modules

| Feature | Status | Notes |
|---|---|---|
| ES2023 language, classes, private fields, `async`/`await`, generators | ✅ | Provided by the pinned QuickJS-ng through `rquickjs 0.14`, including `BigInt`, `WeakRef`, `FinalizationRegistry`, `Object.groupBy`, `toSorted` and `Array.fromAsync`. The last three come from the vendored QuickJS-ng and are not separately covered by in-tree tests |
| ES modules, relative imports, top-level `await` | ✅ | Bare specifiers resolved at build time (ESM packages only) |
| Dynamic `import()` | ✅ | Provided by QuickJS; the build rewrites static and dynamic specifiers to bundle paths (variable specifiers pass through to the runtime loader). Covered by CLI rewrite tests and `rendrix-js` chunk/TLA ordering tests plus a `Session` end-to-end test |
| CommonJS / `require` / Node built-ins | ❌ | Build error with an explanation |
| TypeScript, TSX | ✅ | Same transpile/bundle path as JS; type-checked with project `tsconfig.json` (`allowJs: true`, `checkJs: false` default; `rendrix build/check --check-js` opts JS into checking). Directories with TS/JSX must go through `rendrix dev`/`build` — `AppBundle::from_directory` is dev-JS-only and errors actionably |
| Source maps | ✅ | `tsc` maps stored per module in `bundle.sourceMaps` (`rendrix-app/1` unchanged — additive field); runtime remaps `at name (file:line:col)` frames, invalid maps ignored |
| Promises, microtask order, `queueMicrotask`, unhandled-rejection events | ✅ | Runaway scripts are interrupted by an execution budget (default 5 s/task) and reported as errors |
| `setTimeout`/`setInterval`/`requestAnimationFrame` | ✅ | Frame-driven rAF; timers on the platform clock |
| `Intl`, `WebAssembly`, `Temporal` | ❌ | Not provided by the prelude or the pinned QuickJS build; `toLocaleString` works without locale data. Dedicated `Worker` is implemented and tested — see the Workers row below |

## DOM

| Feature | Status | Notes |
|---|---|---|
| Node, Element, Text, Comment, Document, DocumentFragment, tree mutation, errors as `DOMException` | ✅ | |
| Attributes, `classList`, `dataset`, `style` (live), `innerHTML`/`outerHTML`, `insertAdjacent*`, `cloneNode` | ✅ | HTML parser is tolerant, not the full HTML5 tree builder (no foster parenting) |
| `querySelector(All)`, `matches`, `closest`, `getElementsBy*` | ✅ | Type/class/id/attribute selectors, all combinators, `:not :is :where :nth-* :first/last-child :empty :root :hover :active :focus :focus-visible :disabled :checked`, `:has()` (descendant/child/sibling combinators). `:focus-visible` follows input modality (keyboard/a11y/programmatic focus shows it, pointer focus does not) |
| Events: capture/target/bubble, `once`, `passive`, `signal`, `on*` properties, `stopImmediatePropagation`, `CustomEvent` | ✅ | |
| Mouse/Pointer/Wheel/Keyboard/Input/Focus/Submit events from the OS | ✅ | Touch (tap/pan/fling/long-press/multi-touch, `touch-action`) and desktop gamepads (`gilrs`) are forwarded into the same `Session`; pointer capture is a no-op. Android and iOS shells are experimental (see below) |
| Form controls: `input` (text-like, checkbox, radio, button), `textarea`, `select`, `button`, `label`, `form` | 🟡 | Typing, caret, selection, clipboard, `input`/`change`, label and submit activation work. Undo/redo via Ctrl+Z/Y (50-entry per-control history). Full constraint validation (`validity`, `checkValidity`/`reportValidity`/`setCustomValidity`, `required`/`pattern`/`minlength`/`maxlength`/`min`/`max`/`step`, email/url/number types, `invalid` events; `reportValidity` focuses the first invalid control and paints a validation bubble anchored to it — engine-drawn in the app's own palette, placed below the control or above it when there is no room, always inside the viewport, with the browser wording for the failing constraint (`validationMessage`), dismissed on the next `input` or `blur`, and mirrored into the accessibility tree as an `alert` carrying the message). `select` has keyboard navigation (arrows/Home/End) and `showPicker()` (renders an in-engine popup list). `stepUp`/`stepDown`/`valueAsDate` work. `input[type=file].showPicker()` opens the real OS file dialog (populates `files` with `File` objects carrying `path`, bytes still read via `rendrix.fs` with permission); `input[type=date].showPicker()` opens an in-engine calendar. Popups are engine-rendered, not OS widgets |
| `<input type="range">` | 🟡 | Track and thumb rendering, pointer and touch drag along the track (`input` while dragging, one `change` at the end), arrows/PageUp/PageDown/Home/End, `min`/`max`/`step` sanitising, `value`/`valueAsNumber`, silent `stepUp`/`stepDown`, slider role and values in the accessibility tree. Vertical (`writing-mode: vertical-*`) and right-to-left (`direction: rtl` or `dir="rtl"`). No `list` tick marks or `::-webkit-slider-*` styling |
| `getBoundingClientRect`, `offset*`, `client*`, `scroll*`, `scrollIntoView`, `elementFromPoint`, `getComputedStyle` | 🟡 | `getComputedStyle` implements a fixed list of properties (display, position, colour, size, margin/padding/border, font, opacity, overflow, z-index, transform, filter, backdrop-filter, clip-path, mask-image, text-shadow, text-overflow, custom properties); others return `""` |
| `MutationObserver` | ✅ | childList, attributes (+filter, old value), characterData, subtree |
| `ResizeObserver` | ✅ | `contentRect` plus `contentBoxSize`/`borderBoxSize`/`devicePixelContentBoxSize`; `observe(el, { box })` accepts `content-box`, `border-box` and `device-pixel-content-box`, with DPR scaling and invalid-value errors. Delivered per animation frame; covered by `rendrix-js` tests |
| `IntersectionObserver`, Shadow DOM, custom elements, `Range`/`Selection`, `contenteditable`, drag and drop | ✅/🟡 | `IntersectionObserver` ✅ (thresholds, rootMargin). Shadow DOM ✅ minimal: `attachShadow({mode})` open/closed roots, `shadowRoot`, `customElements.define/get/whenDefined/upgrade` with `connectedCallback`/`disconnectedCallback` on insert/remove. `Range` ✅ (offsets, `selectNode/Contents`, `cloneRange`), `Selection` ✅ singleton (`addRange`/`getRangeAt`/`selectAllChildren`/`toString`). `contenteditable` ✅ reflection + `document.designMode` + `execCommand('insertText'/'delete'/'selectAll')`. Drag and drop 🟡: native OS file drops only (see row below) |

## CSS

| Feature | Status | Notes |
|---|---|---|
| Cascade: origin, specificity, `!important`, source order, inheritance, `inherit`/`initial`/`unset`, custom properties and `var()` with fallbacks | ✅ | |
| Media queries (`width`, `height`, `orientation`, `prefers-color-scheme`, `resolution`, `and`/`not`/`,`) | ✅ | Re-evaluated on resize |
| Box model, `box-sizing`, margin/padding/border, `border-radius` | ✅ | Per-side border colours and dashed/dotted styles render in the shader (`double` falls back to solid) |
| `display`: block, inline, inline-block, flex, inline-flex, grid, table roles, list-item, none, contents | ✅/🟡 | Block/flex/grid/none/contents ✅. Table roles (`table`, `table-row`, `table-cell`, row groups, caption, columns) parse and collapse to a grid-like layout (🟡, see Tables row). `list-item` behaves as block; `<li>` keeps its marker run |
| Flexbox (all properties) | ✅ | Taffy |
| Grid (tracks, `repeat`, `minmax`, `fr`, auto-fill/fit, line and span placement, gaps) | ✅ | `grid-template-areas` and `grid-area` names implemented |
| Positioning: relative, absolute, fixed, sticky, z-index and stacking order | 🟡 | `sticky` lays out at its static position and clamps inside the nearest scrollport at paint time (release within the containing block is not modelled); static position of auto-inset absolutes is the container origin |
| Overflow: hidden/clip/scroll/auto, wheel scrolling, nested scrollers | ✅ | Scrollbars are overlay indicators, not draggable |
| Tables (`display: table` / `table-row` / `table-cell`, row groups, `caption`, `table-layout`) | 🟡 | Collapses to a grid-like layout: one track per column, sized by content (an explicit `grid-template-*` wins), rows and row groups dissolve, cells are grid items. `<col>`/`<colgroup>` (`span`, CSS `width` or the `width` attribute) and single-column cell widths size columns, and a declared width is a minimum the column may still grow past for its content; when every column has a px width they share the table width in proportion. A table with `width: auto` shrinks to fit: `max(min-content, min(available, max-content))` over its columns, so it no longer fills the containing block, and the result is the same for `inline-table`. `table-layout: fixed` takes the columns from the declarations only — an explicit width is used as-is (no content floor) and undeclared columns share the rest equally — from the first row the same as any other, so later-row content does not resize a fixed table. `colspan` and `rowspan` (including `rowspan="0"` and updates from script) place cells in the grid, with at most 64 columns. Leftover width is shared by the grid algorithm, so columns can differ from browsers by some pixels; percentage column widths inside an auto-width table size to their content (there is no table width to resolve against until it exists). Anonymous table objects and missing-`tbody` insertion are ❌ |
| Container query units (`cqw`, `cqh`, `cqi`, `cqb`, `cqmin`, `cqmax`) | 🟡 | Resolve against the content box of the nearest `container-type` ancestor (`cqh`/`cqb` need `container-type: size`), else the viewport. `cqi`/`cqb` and `inline-size`/`block-size` follow the element's `writing-mode`. A container size change settles before the frame is painted (up to 8 passes). `writing-mode` does not make text or box layout vertical |
| Floats (`float: left` / `right`, `clear`) | 🟡 | Floated boxes pin to the content edge, are taken out of flow (the siblings after them flow back up beside them), and text inside the same block flows around them: line boxes shorten beside a float, lines that sit entirely below it use the full width again, and the block's auto height follows its in-flow content. Floats pack side by side: a float takes the highest line where its side has room beside the floats already placed (a left float slides past them, a right float pins to the far edge), so several floats fit one line until the block's width runs out, and a float's top is never above an earlier float's top. An auto-width float shrinks to fit its content. `clear: left`/`right`/`both` pushes a box below every preceding float on the cleared side. Gap: floats never interact across containing blocks, so a float in one block does not narrow the next block's lines. Text with `text-transform` does not wrap, since shaping offsets no longer map onto the source runs |
| Multi-column (`column-count`, `column-width`, `columns`, `column-span: all`) | 🟡 | The container becomes N equal `1fr` tracks (from `column-count`, or derived from `column-width` against the viewport width); children flow row-wise. No balancing, no `column-fill`, non-`all` spanners ignored, `column-rule` ❌ |
| `writing-mode` | ❌ | |
| Text: font family/size/weight/style, line-height, letter-spacing, alignment, decoration, transform, `white-space`, wrapping | ✅ | Shaping is cosmic-text (bidi/complex scripts are not covered by tests). `text-overflow: ellipsis` ✅ (nowrap, longest-`…`-fitting prefix via binary search, multi-run preserving); `word-break` (`normal`/`break-all`/`keep-all`) and `-webkit-line-clamp` ✅ (line-limited content rewrite with a trailing `…`); `text-shadow` renders as shadow-tinted text copies beneath the text (offset exact; blur softens through reduced alpha — a box-blur approximation) |
| Colours (hex, `rgb`, `hsl`, named, alpha), gradients (linear/radial, ≤ 4 stops), `box-shadow` (outer + inset), `opacity`, `background-image: url()`, `object-fit` | 🟡 | Shadow blur is an analytic approximation. `opacity` on a subtree creates an isolated offscreen group, so overlapping translucent siblings blend with each other before compositing (nested opacity multiplies correctly). Small images (≤512 px per edge) pack into a shared atlas and batch into one draw; large images and canvases keep dedicated textures |
| 2D `transform`, `transform-origin` | ✅ | No 3D, no `perspective` |
| Transitions and `@keyframes` animations | ✅ | Animatable: opacity, colours, lengths, margin/padding, inset, transform, box-shadow, gap, flex-grow, font-size. Others switch discretely |
| `calc()` | ✅ | Mixed units (`%` + px offsets, viewport units baked), `+ - * /`, parens and nesting; pure expressions fold to `Px`/`Percent` |
| `@font-face` | ✅ | Bundled TTF, OTF, TTC and WOFF/WOFF2, every container unpacked to SFNT in-engine (WOFF2 = one Brotli table stream plus the `glyf`/`loca` transform; WOFF1 = per-table zlib). A font that is already SFNT pays only a 4-byte signature check and no copy. Gaps: WOFF2 font collections (`ttcf`), the WOFF2 `hmtx` transform (rare, not emitted by current encoders) and `unicode-range`/`format()`/`local()` hints are ignored |
| `::before`/`::after` with string `content` | ✅ | `attr()`, counters, images ❌ |
| `filter`, `backdrop-filter`, `clip-path`, `mask` | 🟡 | Effects that read pixels run through an isolated offscreen compositing layer: `filter: blur()` is a separable two-pass Gaussian (~±3.5σ, 14 taps; brightness/grayscale stay exact pointwise), `backdrop-filter` really filters the painted backdrop (also with translucent page backgrounds, without double-compositing), and `clip-path: polygon()` clips per pixel. `inset()`/`circle()`/`ellipse()` clips remain exact. `mask-image: url()` still applies the mask's average alpha (spatially-varying masks remain approximated — the layer has a mask slot but paint does not fill it yet). All four establish a stacking context. Nesting (`&` + descendant + `@media`-in-rule scoping) ✅ and `@import` ✅ are implemented. `@supports` conditions are really evaluated against the property parser (`and`/`or`/`not()`, `selector()`); `@layer` ordering ✅ (normal order, reversed for `!important`); `@container` size queries ✅ against the nearest `container-type` ancestor's box (the size map is refreshed from layout and settles before the frame is painted; the `cq*` units are the row above) |

## Web platform APIs

| API | Status | Notes |
|---|---|---|
| `URL`, `URLSearchParams` | ✅ | No IDNA/punycode |
| `TextEncoder`, `TextDecoder` | ✅ | UTF-8, latin1/ascii |
| `AbortController`/`AbortSignal` (`timeout`, `any`) | ✅ | |
| `fetch`, `Headers`, `Request`, `Response`, `Blob`, `File`, `FormData` | 🟡 | Relative URLs read bundled assets; `data:` URLs; `http(s)` only when `permissions.network` is true. `FormData` encodes RFC 7578 multipart; a per-app session cookie jar persists cookies for the process lifetime with `Max-Age`/`Expires` expiry and a live `document.cookie` view (`navigator.cookieEnabled` is `true`). `document.cookie` is scoped to the `rendrix://app` origin, so it does not see cookies from HTTP fetch hosts. No streaming `ReadableStream` bodies (`Body.body` is `null`; use `text()`/`json()`/`arrayBuffer()`), no CORS/cache — documented native scope: Rendrix is a single-origin `rendrix://app` runtime, not a browser |
| `WebSocket` | ✅ | `ws://`/`wss://` (rustls, native cert roots posture matching `ureq`), subprotocols, text/binary (binaryType `arraybuffer`/`blob`), `bufferedAmount`, close codes/reasons, `wss` needs `permissions.network` (loopback `ws://127.0.0.1` is always allowed for tests). Delivery is frame-budgeted (≤16 messages/frame, spill to next tick) and never blocks the frame loop |
| `localStorage`, `sessionStorage` | ✅ | Local storage is a per-user JSON file keyed by app name; no `storage` events |
| `crypto.getRandomValues`, `randomUUID`, `crypto.subtle.digest` | 🟡 | OS CSPRNG. `subtle.digest` supports SHA-1/256/384/512 and accepts `ArrayBuffer`/views; other `SubtleCrypto` methods (`importKey`, `sign`, `encrypt`, …) ❌ |
| `structuredClone`, `atob`/`btoa`, `performance.now`, `matchMedia`, `console` | ✅ | |
| `navigator.clipboard` | 🟡 | Text only; fed by Copy/Cut in text controls |
| Images via `<img>`, CSS backgrounds, `new Image()` with `load`/`error` | 🟡 | PNG is tested. JPEG, GIF (first frame) and WebP go through the same `image`-crate decoder but have no tests. SVG (`.svg` files, inline `<svg>`, and SVG `drawImage` sources): `rect`/`circle`/`ellipse`/`line`/`polyline`/`polygon`/`path` (M/L/H/V/C/S/Q/T/Z) with solid fills and strokes, CPU-rasterized with no new dependencies (hand-rolled, mirrors the Canvas2D raster conventions); `<text>`, gradients, filters, masks, percentage lengths, external refs ❌. No animation |
| `location`, `history` | 🟡 | In-memory; there is no navigation |
| Canvas 2D | ✅ (subset) | `getContext('2d')` returns a full CPU-rasterized context composited as a GPU texture: paths/fill (`nonzero`/`evenodd`)/stroke, transforms, linear/radial/conic gradients, `Path2D` (own path object for `fill`/`stroke`/`clip`; no SVG-string constructor), `clip()` (intersecting, restored on `save`/`restore`), `fillText`/`strokeText`/`measureText` with `font`/`textAlign`/`textBaseline` (shaped through the shared `TextSystem`; glyphs stay axis-aligned under rotation/skew), shadows (`shadowColor`/`Blur`/`OffsetX`/`OffsetY`, box-blur approximation; `drawImage` casts no shadow), `drawImage`, `get/putImageData`, `toDataURL`, `toBlob` (PNG), and `globalCompositeOperation` (Porter-Duff modes plus separable blends; non-separable hue/saturation/color/luminosity fall back to source-over). `OffscreenCanvas` ✅ (backed by a detached canvas, `convertToBlob`/`transferToImageBitmap`); video sources, patterns, filters and `webgpu`/`bitmaprenderer` (null) remain ❌. Canvas draws mark only the canvas element dirty |
| Canvas 3D (WebGL subset + `RendrixScene`) | 🟡 (subset) | One JS desc API, **two rendering paths**. `RendrixScene.createScene(canvas, desc)` / `setCamera` / `addBox` / `addPlane` / `update` / `remove` (+ `Rendrix3D.createBoxScene`); alias `canvas.getContext('webgl'|'webgl2')` supports `clearColor`/`clear`/`enable(DEPTH_TEST)`/`viewport`, `createBuffer`/`bindBuffer`/`bufferData`, `drawArrays(TRIANGLES)` and a `{position,color}` uniform path. **Plain `<canvas>`**: CPU-rasterized into the bitmap (flat Lambert + ambient, painter's algorithm, no depth buffer or clipping). **`<rendrix-scene>` / `<canvas data-3d>`**: GPU wgpu forward pass (`scene3d.wgsl`) with Depth24Plus testing, indexed meshes, frustum culling, Blinn-Phong with up to 4 directional + 4 point lights (optional range falloff) plus summed ambient, `material.color[3] < 1` alpha blending with back-to-front sorting, `material.cull: "none"|"back"|"front"`, and per-scene/per-mesh dynamic uniform slots (multiple scenes per frame). Desc: `camera{ fovY,near,far,position,lookAt }`, `meshes[{ geo{ kind:"box"|"plane"|"sphere"|"tris",size|verts|uvs }, material{ color,metal,rough,emissive,cull,textureId }, transform{ pos,rotEulerDeg,scale } }]`, `lights[{ kind:"dir"|"ambient"|"point",dir|pos,color,intensity,range }]`, `background`. `RendrixScene.setTexture(id, rgba, w, h)` stages an RGBA texture for `material.textureId`; procedural primitives have 0..1 UVs, `tris` accepts explicit `geo.uvs` or falls back to a planar X/Y projection. A scene-owned canvas repaints fully per upload; empty transparent scenes are a no-op; scenes die with their element. Still ❌: shadows, glTF, PBR, skeletal animation, instancing, real WebGL shaders/framebuffers/`drawElements`, `webgpu` context — unsupported WebGL calls log `console.warn` and no-op (never crash) |
| Dedicated Workers, Service Workers | 🟡/❌ | Dedicated `Worker` ✅: isolated `JsRuntime` per thread, `postMessage`/`onmessage`, binary/`structuredClone` payloads, error events, `terminate()`/`close()`, timers/console (data: `fetch` only), 16-msg/frame pump cap, 500 ms bounded shutdown. No `SharedArrayBuffer`, no DOM/window access, no nested workers, `transfer` is cloned. Service Workers ❌ |
| `Notification` | 🟡 | Needs `permissions.notifications`. Desktop shells report `granted` without a prompt; browsers and bundled macOS/iOS applications can report `default` until `requestPermission()` is answered. Constructor, `tag` replacement, `close()`, the prompt flow and `show`/`click`/`close`/`error` events are tested against the headless backend. Backends: Windows toasts, `org.freedesktop.Notifications` (Linux/BSD), `UNUserNotificationCenter` (macOS/iOS; unbundled macOS programs use `osascript` and report no `click`/`close`) and the page's `Notification` (web). None has been run to show a real notification; the macOS, Linux, iOS and web ones are only type-checked. `icon` accepts bundled assets and `data:` URLs (ignored on macOS/iOS). No actions or service-worker notifications. Android ❌ |
| XMLHttpRequest, IndexedDB, Geolocation | ❌ | Not defined |
| `<audio>` (media element API) | 🟡 | `HTMLAudioElement`, and the media half of `HTMLVideoElement`, decode and play WAV, FLAC, Ogg Vorbis, MP3 and AAC-in-MP4 through the new `rendrix-media` crate (pure-Rust decoding via symphonia 0.5, MPL-2.0). `src` takes a bundled asset path, a `data:` URL or an `http(s)` URL (the last under `permissions.network`; bundled assets and `data:` URLs need no permission). Properties: `src`/`currentSrc`, `play()` (rejects with `NotSupportedError` when the resource cannot play), `pause()`, `load()`, `currentTime` (read and seek), `duration`, `volume`/`muted`/`loop`, `paused`, `ended`, `readyState`, `networkState`, `error` (`MediaError.code`), `canPlayType`, `preload`/`autoplay`/`controls` (reflected only). Events: `loadstart`, `loadedmetadata`, `canplay`, `canplaythrough`, `play`, `pause`, `timeupdate`, `seeking`, `seeked`, `ended`, `error`. **The clock is the output device's consumed-frame count**, not a timer, so `currentTime` is monotonic while playing and lands exactly on a seek target; tests drive it through an in-memory sink and never open a device. Output is WASAPI/CoreAudio/ALSA through cpal on Windows, macOS and Linux desktop; Android, iOS and the web target build and run the clock but make no sound yet (a `play()` there reports an actionable `error`). Approximations: no native controls widget; `play()` settles on request rather than on the first rendered frame; `timeupdate` every 0.25 s of media time; a seek is sample-accurate for PCM/WAV and packet-trimmed for other containers; sample-rate conversion to the device rate is linear interpolation with no anti-aliasing filter; `volume` is applied by the output stage, so a muted element still advances its clock |
| `<video>` (pictures) | 🟡 | H.264 in a progressive MP4 decodes to pictures on Windows, macOS and Linux: OpenH264 (Cisco's decoder, built from source, BSD-2-Clause) behind the `h264` feature of `rendrix-media`, with `mp4parse` (MPL-2.0) demuxing the container. `videoWidth`/`videoHeight` and `duration` come from the video track, a picture is the newest frame due at the playback clock, and `currentTime = t` seeks to the nearest keyframe at or before `t` and rolls forward to the picture playing at `t`. A decoded frame becomes a GPU texture keyed by the element and paints through the same quad as `<img>` (intrinsic size from the frame, `object-fit`, border radii, clips, opacity); a new frame repaints without re-solving layout (measured at 1280×720: ~3 µs median paint per picture, first picture ~+25 µs for its one layout). A file with no audio track plays against a silent stream. Known gaps: progressive MP4 only — no fragmented MP4, HLS, VP9/AV1/WebM, subtitles, B-frame reordering beyond the timestamps the container states, or multiple video tracks; Android, iOS and the web target have no decoder yet (`<video>` there plays audio only and `videoWidth` stays `0`); no audio/video sync adjustment beyond the shared clock |
| Drag and drop | 🟡 | Native OS file drops deliver `dragenter`/`dragover`/`drop`/`dragleave` with a `DataTransfer` whose `files` carry `name` + Rendrix-extension `path` (read bytes only via `rendrix.fs` with permission). No draggable-element DnD, no `dragstart` synthesis from script yet |
| `matchMedia` refinement | 🟡 | `prefers-reduced-motion` and `prefers-contrast` are answered on all native targets from `RENDRIX_REDUCED_MOTION=1` / `RENDRIX_CONTRAST_MORE=1`; real per-OS preference queries are not implemented on any platform yet |
| `rendrix` module: `window`, `clipboard`, `quit`, `fs`, `dialog`, `shell`, `update` | ✅ | `fs` is limited to directories listed in `permissions.fs_read`/`fs_write`; `dialog`/`shell`/`update` documented below |

## Measured performance (M0 harness)

Pipeline numbers live in [PERFORMANCE_AUDIT.md](https://github.com/ByteTheDev/Rendrix/blob/main/docs/PERFORMANCE_AUDIT.md) (the `bench 1000`
scenarios plus the M0 per-scenario `shapes`/`restyles`/`layouts` counters). Node-side
build costs, measured on this machine (Windows 11, RTX 3060) with
`node packages/cli/bench/transpile.bench.mjs`:

| Build step | Median |
|---|---:|
| `transpileModule`, one 1 KB TS file | 1.26 ms (200 iters) |
| `buildApp`, 200-module project, no typecheck | 392.07 ms (5 iters) |
| `buildApp`, 200-module project, with typecheck | 237.50 ms (3 iters, warm cache — run after the no-typecheck group) |

Micro-benches (Criterion, dev-only, never shipped): `engine/crates/*/benches/`
(`css`, `engine`, `taffy`, `text`, `js`, `pipeline`). Timing is informational in CI;
allocation/shape-count deltas are asserted in `rendrix-runtime/tests/regression.rs`.

## Conformance (WPT subset)

[WPT.md](https://github.com/ByteTheDev/Rendrix/blob/main/docs/WPT.md) tracks a curated CSS layout subset (tables, floats, multi-column, plus
grid/flexbox regression guards) executed against the real headless runtime with
`node scripts/wpt.mjs` (needs a built runtime). Pass rate is appended to
`scripts/wpt-history.json` on every run and rendered into that page. It measures the
subset only — no browser parity is claimed, and it is not the full web-platform-tests suite.

## Application platform

| Capability | Status |
|---|---|
| Native window (winit), DPI scaling, resize, title, close | ✅ Windows x64 (manually verified); macOS/Linux built and tested in CI, not manually GPU-verified; Windows ARM64/x86 compile-checked, not run on hardware here |
| Mouse, keyboard, wheel, text input, IME commit | ✅ Windows x64 (IME composition itself untested) |
| System clipboard | ✅ via `arboard` (text) |
| Single standalone executable (`rendrix package`) | ✅ Windows x64 (no external runtime; the bare `rendrix-runtime.exe` measured ~15–16 MB under the current release profile — see [PERF_BINARY_SIZE.md](https://github.com/ByteTheDev/Rendrix/blob/main/docs/PERF_BINARY_SIZE.md)); Windows ARM64/x86 packages plus macOS `.app` bundle and Linux binary layouts are wired in the CLI (compile-checked in CI, not run here) |
| File dialogs, multi-window, auto-update, accessibility tree | 🟡 | Implemented (rows below) |
| Global shortcuts (`rendrix.globalShortcut`) | 🟡 | Needs `permissions.shortcuts`. `register`/`unregister`/`unregisterAll`/`isRegistered`, accelerator parsing and permission refusal are tested headlessly. Windows x64: registration and delivery checked once by posting `WM_HOTKEY` to the app's own window; no physical key press verified. macOS, Linux X11 and the Wayland XDG portal backend have never run. Under Wayland registration resolves before the user confirms the portal dialog, and the desktop may assign another key. Desktop only |
| System tray (`rendrix.tray`) | 🟡 | Needs `permissions.tray`. One icon per window with tooltip, icon and a menu with submenus (4 levels) and checkable items; `click` and `select` events tested headlessly. Windows x64: icon creation and left-click delivery checked once (before submenus were added) by posting the tray message to the app's own window; the icon's appearance and menu selection were not verified. macOS and Linux/BSD (StatusNotifierItem; GNOME needs an AppIndicator extension) have never run. Desktop only |
| Native file dialogs | ✅ | `rendrix.dialog.showOpenDialog({ title, filters: [{ name, extensions }], multiple, properties: ['openDirectory'] })` and `showSaveDialog({ title, defaultPath, filters })` → `Promise<string[] | null>`; OS UI runs on a worker thread (never blocks the frame loop); `Headless::set_dialog_mock` / `host.set_dialog_mock` for tests |
| External links | ✅ | `rendrix.shell.openExternal(url)` — `http(s)`/`mailto:` only, fire-and-forget |
| Multi-window | 🟡 | `window.open(url, target, 'width=W,height=H')` boots a real second window with an isolated `Session` (own engine + JS context); `handle.close()` / per-window close box drops it; last window out quits. No shared document/clipboard beyond the OS clipboard yet |
| Accessibility tree | 🟡 | AccessKit bridge (`accesskit_winit`: UIA/NSAccessibility/AT-SPI) with role/name/state/bounds built from the DOM, AT actions (Click/Focus/Blur/SetValue/ReplaceSelectedText) routed to session entry points, updates pushed on repainted frames only; `prefers-reduced-motion`/`prefers-contrast` via `matchMedia` (environment-variable backed on all native targets). No manual Narrator/NVDA/VoiceOver/Orca pass yet — do not claim support (unexecuted procedure: [A11Y_CHECKLIST.md](https://github.com/ByteTheDev/Rendrix/blob/main/docs/A11Y_CHECKLIST.md)) |
| App updates | 🟡 | `rendrix.update.check(feedUrl, version?)` → manifest `{ version, url, sha256 }`; `download(url, sha256)` verifies SHA-256 into a staged file; `install(path)` swaps the binary and relaunches (`quitAndInstall` semantics; Windows move-aside rename). Manifest written by `rendrix package --manifest` |
| Code signing / installers | 🟡 | Helpers wired: `rendrix package --sign` (RENDRIX_SIGN_COMMAND / platform env), `--installer nsis` (Windows), `--manifest/--manifest-key/--publish-url`; macOS notarization helper present. No signed/macOS/Linux install runs yet |
| Hot reload (`rendrix dev`) | ✅ | Rebuild diffs `bundle.modules`, writes `.rendrix/hot-update.json`; the running app picks it up via `RENDRIX_HOT_FILE` polling and hot-swaps modules in a fresh JS runtime on the live DOM (state preservation is script-cooperative; failed updates keep the last-good tree with the error logged). `--no-hot` restores restart behavior. End-to-end no-restart path verified at session level + CLI diff/sidecar tests |
| Inspector | ✅ | `rendrix-runtime --inspect out.json` (headless) dumps a JSON snapshot: DOM node table (capped at 500), computed styles, layout rects, `EngineStats` (incl. shaping signals), console tail, runtime errors. `--devtools` opens a live overlay panel in a windowed or headless run (F12 / Ctrl+Shift+I): element picker, box model, computed style of the picked element, engine statistics — fed by the same snapshot, requested only while the panel is open, so an un-enabled build pays nothing. It draws with ordinary DOM, so it needs nothing from the renderer; tests: `scripts/devtools-overlay.test.mjs` (panel, picker, box model, feed), `engine/crates/rendrix-runtime` snapshot tests |
| Headless page render (`rendrix render page.html -o out.png` / `out.pdf` / `frames/`) | ✅ | PNG screenshot, one-page PDF, or a PNG frame sequence (the handoff the /video pipeline consumes; mp4 encoding is explicitly out of scope) through the existing headless path (`--screenshot` / `--pdf` / `--frame-dir`). Typechecking off; only the page plus the files it references are staged |
| Solid adapter | ✅ | `packages/solid-adapter` (upstream `solid-js@1.9.19`, adapter-scoped dep) renders on the Rendrix DOM: mount/update/unmount/cleanup/events/`Show`/`For`/memo, `h` + `jsx-runtime` mapping, `onMount`/`onCleanup`, click handling. Headless 14-step matrix green. Limitations: `SVGElement` shim included; post-dispatch `currentTarget` cleanup warning is benign; `classList`-object-with-accessors is static (use function-valued props); `Show`/`For` need accessor props; no SSR/hydration; TSX `jsxImportSource` pragma unsupported (`buildApp` pins `rendrix`) |

## Web target (wasm32-unknown-unknown, `rendrix-web`)

The same engine (CSS, DOM, layout, text, wgpu renderer, Web API prelude) compiled to WebAssembly.
It runs in a dedicated Worker (`engine/crates/rendrix-web`): the page owns the real `<canvas>` and the
OS events and forwards them (`web/rendrix-web.js`); the worker runs the rAF loop (`web/rendrix-worker.js`)
and reports back what the page must do (cursor, soft keyboard, title, clipboard writes, external links).
`cargo check --target wasm32-unknown-unknown` passes for
`rendrix-css/-dom/-layout/-core/-gfx/-js`, `rendrix-runtime` (lib + the native-only CLI, which is a
wasm stub) and `rendrix-web`. Native-only code in `rendrix-js/src/host.rs` (`std::thread` fetch,
`rfd` dialogs, shell `Command`, the updater, `tungstenite`, worker threads) and the QuickJS backend
(`rquickjs`) are gated `not(wasm32)`; timers use `web_time::Instant` (`std::time::Instant` panics on wasm).

| Capability | Status | Notes |
|---|---|---|
| JavaScript engine | 🟡 | The browser's own engine, not QuickJS: `BrowserEngine` (`rendrix-web/src/engine.rs`) routes `__native(op, ...args)` to the same `DomHost`, runs the same prelude, and forwards console output to the page. No bundling of an engine in the wasm binary; browser JIT performance |
| ES modules | 🟡 | Each bundle module becomes a Blob URL with static specifiers rewritten post-order to dependency URLs, so the browser loader does linking, TLA and live bindings. Literal and computed `import()` go through `__rendrix_dynImport`, resolved against the bundle map at call time; unknown specifiers reject. **Static import cycles cannot be expressed with Blob URLs and are reported as errors** — keep the module graph acyclic for the web target. `boot` (`DOMContentLoaded`/`load`) is deferred until the module queue is idle, as in a page |
| Tasks and microtasks | 🟡 | Microtasks cannot be drained on demand (`run_jobs` is a no-op; promise jobs run when control returns to the worker event loop). The frame loop still settles several extra frames after input so queued jobs land. **No execution-budget interrupt**: a runaway script hangs the worker (the page stays alive), whereas native QuickJS is preempted after 5 s/task |
| Rendering | 🟡 | wgpu `BROWSER_WEBGPU \| GL` on the transferred `OffscreenCanvas`, with downlevel WebGL2 limits requested where WebGPU is missing. Instance creation probes for a *usable* WebGPU adapter (`new_instance_with_webgpu_detection`): a bare `Instance::new` locks onto the WebGPU-only path from `navigator.gpu` alone, which headless Chromium (SwiftShader) exposes without being able to create an adapter. A manually reported headless Chromium 153 run was green (10 checks: mount, rAF frames, in-app clicks, storage, dialog rejection, WS error event) with SwiftShader WebGPU flags (`--enable-unsafe-swiftshader --in-process-gpu --disable-gpu-sandbox`); no automated browser driver test is checked into this repository, and real-GPU runs are untested. When the device has no storage buffers, the renderer now uses a uniform-backed 48-instance array with chunked draws and a uniform polygon buffer instead of SSBOs; a native pixel test under `downlevel_webgl2_defaults()` is identical to the WebGPU path, and the native single-storage-buffer path is unchanged. A real no-WebGPU browser run is still unrecorded, so treat this target as unverified on such browsers |
| Input and environment | ✅ | Pointer/touch/wheel, keys, IME composition, text commit, paste, resize/DPR, focus, safe area, keyboard height, `prefers-color-scheme`, `maxTouchPoints`, gamepads (polled on the page — the Gamepad API is main-thread only) are forwarded by `rendrix-web.js`. `WebApp::eval` evaluates expressions in the app for diagnostics/tests |
| `fetch` | ✅ | Browser `fetch` behind the host HTTP hook (forbidden headers are dropped by the browser); `data:` and bundle-relative URLs as on native |
| Clipboard | 🟡 | App copies are forwarded to `navigator.clipboard`; pastes arrive as page events. No `clipboardchange` events |
| `localStorage`/`sessionStorage` | 🟡 | In-memory only on the web target; nothing is persisted to browser `localStorage` yet (hook is follow-up work) |
| `rendrix.fs` | ❌ | No filesystem on the web target: every op fails with the permission error |
| `rendrix.dialog` | 🟡 | Rejects actionably (`file dialogs are not available on the web target (use an <input type=file> element instead)`) instead of pretending the user cancelled |
| `rendrix.shell.openExternal` | ✅ | Forwarded to the page, which opens `http(s)`/`mailto:` in a new tab (`noopener,noreferrer`) |
| `WebSocket` | ❌ | The socket handshake needs an OS thread per connection: script gets an `error` event (`WebSocket is not available on the web target yet`). Browser-backed sockets are follow-up work |
| Dedicated Workers | ❌ | Spawning answers `error` + `close` (`Workers are not supported on the web target yet`); the main-thread `Worker` class still exists for feature detection. Browser-Worker backing is follow-up work |
| `rendrix.update` | ❌ | Rejects actionably (`app updates do not apply to the web target`) |
| `matchMedia` refinement | 🟡 | `prefers-color-scheme` follows the page; `prefers-reduced-motion`/`prefers-contrast` still read the (absent on wasm) env overrides — pushing the browser settings through is follow-up work |

## Android and iOS (experimental)

Both platforms run the same engine and window shell as desktop. Usage and prerequisites are in
[MOBILE.md](mobile.md). CI builds both runtimes, packages `examples/app-counter` and launches it on an
Android emulator and an iOS simulator. **Nothing has been run on a physical device.**

| Capability | Status | Notes |
|---|---|---|
| Android runtime and `.apk` (arm64, x86_64, armv7) | 🟡 | `NativeActivity`, no Java; Vulkan with GLES fallback; arm64 and x86_64 are built in CI, armv7 is not |
| iOS runtime, `.app` and `.ipa` (device, simulator) | 🟡 | Metal; device signing needs your identity and provisioning profile and has not been exercised |
| Touch, gestures, safe-area insets | 🟡 | `Session` behaviour is tested (`tests/mobile.rs`); documents are inset from system bars by default |
| Surface loss on background/foreground (Android) | 🟡 | Surface is recreated; app state is kept while the process lives |
| Back button (Android) | ✅ | Cancelable `keydown` with `key: "GoBack"`; otherwise the app exits (`tests/mobile.rs`) |
| Soft keyboard | 🟡 | Shown while a text control has focus. Android's `NativeActivity` has no composing IME, so some keyboards deliver little or no text; `env(keyboard-inset-height)` is not fed |
| Fonts | 🟡 | Inter is embedded as the default sans-serif; system fonts are scanned for other families and scripts |
| `localStorage`, `fetch`, `WebSocket` | 🟡 | Same implementations as desktop; storage lives in the app's private directory |
| Clipboard | ❌ | In-process only |
| File dialogs, `openExternal`, self-update, `window.open`, gamepads | ❌ | Rejected or ignored |
| Screen readers | ❌ Android / untested iOS | |
| `rendrix dev` / `run` on a device | ❌ | Package, then install with `adb` or `simctl` |
| Notifications | 🟡 iOS / ❌ Android | The iOS backend is type-checked but has not been exercised; Android refuses the API |
