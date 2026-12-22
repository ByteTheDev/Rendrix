# Changelog

## Unreleased

### Native module SDK preview for 0.7.0

- Added a versioned C ABI, Rust export macros, C++ helpers, typed package bindings and an
  opt-in QuickJS host for trusted desktop extensions.
- Added native project tooling, source linking, hash-pinned library packaging, session
  diagnostics and [six reference modules](examples/native).
- See [native module limitations](docs/NATIVE_MODULES.md) before distributing applications.

## 0.6.7

### Added
- **WebGPU.** `navigator.gpu` runs on the native GPU API: adapters and devices with real limits and features, buffers and textures, bind groups, WGSL, render and compute pipelines, asynchronous mapping, error scopes, device loss, and `canvas.getContext('webgpu')`. Unsupported features throw or report an error; they are listed in `docs/WEBGPU.md`. Types are opt-in from `packages/types/webgpu.d.ts`.
- **Shaders.** `rendrix.gfx` applies a WGSL function to any element or canvas, with typed uniforms, textures and animation, and runs compute shaders. A shader sees only its element and what it was given. Compile errors carry the line and column of your source. See `docs/SHADERS.md`.
- **Canvas 2D on the GPU** for canvases of at least 128×128. The software rasterizer remains for small canvases and where there is no GPU, and both produce the same picture within rounding.
- **Layer cache and damage tracking.** A layer whose content is unchanged is composited from a kept texture, and on pages without layers only the changed area of a frame is redrawn. See `docs/GRAPHICS.md`.
- Recovery from a lost GPU device: a new device is opened, images, canvases and shader effects are restored, and script is told through `device.lost`.
- `rendrix.gfx.stats()`, `rendrix.gfx.memoryBudget`, a graphics section in DevTools, and `Rendrix.getGraphics` in the DevTools protocol. Nothing is measured unless asked.
- Templates `webgpu` and `shader-playground`; examples `webgpu`, `shaders` and `canvas-2d`; `rendrix-runtime bench graphics`.

### Fixed
- Content that follows a nested layer keeps the transforms and clips of its ancestors. In 0.6.6 it lost them.
- The `app-3d` walkthrough no longer depends on which face of the cube is under the pixel it probes.

### Performance
- Release builds of both versions, medians: 10,000 canvas shapes 92 → 25 ms, 60 large gradients 22 → 2.9 ms, `putImageData` of 512×512 277 → 1.2 ms, 1,000 labels 17 → 3.8 ms, 40 translucent cards with one changing 3.2 → 1.3 ms. DOM scenarios, startup and process memory are unchanged. Measured on one machine (Windows, RTX 3060); see `docs/PERFORMANCE_AUDIT.md`.

### Changed
- `wgpu-core` 25.0.2 is vendored with one change: losing a device no longer deadlocks while its resources are released (`engine/vendor/wgpu-core/RENDRIX-PATCHES.md`).
- The Windows runtime is 0.87 MB (3.9 %) larger.

### Known limits
- Canvas 2D edges are still not antialiased, and `filter` and patterns on the context are not supported.
- The graphics work was run on hardware only on Windows with an NVIDIA GPU. The web target has no WebGPU or shaders and draws Canvas 2D in software.
### Added
- **System APIs (`rendrix.sys`, `rendrix.env`, `rendrix.process`, `rendrix.ipc`, `rendrix.app`)**: OS info, CPU/memory/battery/network/disk metrics, theme, monitor enumeration, permission-gated env vars and shell-free process spawning with output streaming, Unix domain socket IPC, single-instance locking, startup/protocol/file-association registration (Linux XDG), and deep-link polling.
- **Filesystem expansion (`rendrix.fs`)**: Binary I/O, atomic writes, `stat`/`lstat`, `mkdir`/`remove`/`rename`/`copyFile`/`chmod`, temp files/dirs, advisory file locks, read-only `mmap` (`memmap2`), streaming chunk handles, directory watching, streaming checksums (`sha-1`/`256`/`384`/`512`, `crc32`), `dirSize`, `walkDir`, trash integration (Linux/macOS), GZIP, and ZIP/TAR archives with traversal protection.
- **Storage & databases (`rendrix.db`, `rendrix.kv`, `rendrix.preferences`, `rendrix.credentials`, `indexedDB`)**: Background-thread async SQLite with prepared statements, parameterized queries, transactions, migrations, `VACUUM INTO` backup, `InterruptHandle` cancellation, query diagnostics, persistent KV/preferences, AES-256-GCM + PBKDF2 record encryption helpers, OS keychain bridge (`secret-tool`/`security`), and SQLite-backed `indexedDB` subset. Fixed missing `store` named ES module export.
- **Native networking (`rendrix.net`, `rendrix.http`, `rendrix.ws`, `EventSource`)**: TCP client/server, UDP sockets, HTTP/1.1 server, RFC 6455 WebSocket server, DNS lookup, streaming file downloads with progress/cancellation, configurable HTTP cache, proxy/timeout settings, and request/byte diagnostics.
- **Desktop & diagnostics**: Expanded `WindowCommand` controls (min/max size, position, always-on-top, decorations, resizable, click-through, transparent, fullscreen, minimize/maximize/unmaximize, focus, center, relaunch, state persistence), `logging.rs` rotating structured logger + JSON crash reports, and DevTools CDP extensions (`Rendrix.getResourceStats`, `getMemoryStats`, `getPermissions`, `getNetworkLog`, `getQueryLog`, `getDiagnosticsReport`).
- **Web Platform compatibility**: Full `SubtleCrypto` (`AES-GCM`, `HMAC`, `ECDSA` P-256/P-384, `Ed25519`, `PBKDF2`, `HKDF` via `ring`), bulk `crypto.getRandomValues`, `ReadableStream`/`WritableStream`/`TransformStream`, `CompressionStream`/`DecompressionStream` (`flate2`), `MessageChannel`/`MessagePort`, `BroadcastChannel`, `URLPattern`, `PerformanceObserver`/User Timing, `EventSource`, and enhanced `structuredClone`.
- **Security & permissions**: Expanded default-deny `Permissions`/`PermissionConfig` (`network_allowlist`, `network_server`, `env_read`/`write`, `process`/`process_allowlist`, `keychain`, `screen_capture`, `media_capture`, `background_service`, `db`, `max_execution_ms`, `max_memory_mb`, `csp`), runtime permission revocation, and Ed25519 detached signature verification (`rendrix.security.verifyEd25519`).
- **Mobile & media**: Truthful `MobileBackend` capability abstraction (`rendrix.mobile`), `Player` playback rate control, WebVTT/SRT subtitle parser (`rendrix-media::subtitles`), and audio waveform RMS/peak/bucket analyzer (`rendrix-media::waveform`).
- **CLI & packaging**: Added `info`, `inspect`, `benchmark`, `profile`, `test`, `audit`, `migrate`, `sbom` (CycloneDX 1.5), `licenses`, `verify`, `upgrade`, Linux `.deb`/Flatpak/AppImage metadata generators, config validation, and `database`/`service`/`utility` templates. Updated `packages/types/index.d.ts`.


## 0.6.6

### Added
- Attachable devtools: `--devtools-port` starts a CDP-subset protocol server (HTTP discovery at `/json/version` and `/json/list`, WebSocket at `/devtools/page/1`). It is off by default, binds only to `127.0.0.1`, and rejects non-loopback `Host` and `Origin` headers to block DNS rebinding. Documented in `docs/headless.md`.
- The CLI's dev loader now matches the runtime's bundle behaviour, and the bundle pipeline is documented in `docs/pipeline.md`.
- Each Rendrix session owns its graphics and resource lifetimes, so sessions are isolated from one another. Worker teardown runs `closed` as the final action, after context teardown. A runnable example lives at `engine/crates/rendrix-runtime/examples/isolation.rs`.

### Security
- `rendrix.shell.openExternal` accepts only `http://` and `https://` URLs and no longer goes through `cmd /C start`; on Windows it calls `ShellExecuteW` directly, so shell metacharacters in a URL cannot run commands.
- Self-update downloads must use `https://` (plain `http://` is allowed only for loopback hosts) and must carry a SHA-256. A staged file is re-verified immediately before it replaces the running executable, and `update_install` refuses any path that was not staged in the current session.
- Filesystem access rejects dangling symlinks and checks the canonical parent for new files, so a write cannot land outside the allowed directory.
- Cookies: the `Secure` flag is honoured (a Secure cookie is never sent over plain `http://`), and the document's `document.cookie` jar is isolated from external `http://app/` hosts.
- Worker and WebSocket event queues are budgeted per tick; overflow is kept in strict FIFO order so `CLOSE` never overtakes trailing messages.

### Performance
- Per-frame whole-tree scans outside layout are gone: DOM GC sweeps only trees that hold created, detached or released nodes; `has_aria_modal` and `has_canvas` are cached flags; box-unit lookups follow DOM ancestors.
- DOM queries stream instead of allocating per node, and interaction updates are limited to the affected ancestor paths.
- Viewport-only resizes hint the root to the layout sync instead of re-syncing the whole tree.
- Box-id maps and the paragraph cache use an Fx-style hasher.
- Benchmarks settle between scenarios so leftover transitions do not skew the next one. Interleaved A/B runs: every bench scenario 40–66% faster; a one-item text edit went from 2.79 to 1.08 ms. Details in `docs/PERFORMANCE_AUDIT.md`.

### Changed
- The default app icon is the Rendrix logo mark instead of a generated "R" tile.

## 0.6.5

- Added seven app templates, a bundled UI kit with seven themes and fonts, and CSS diagnostics in `rendrix check`.
- Expanded CSS rendering with layered backgrounds, modern colors and gradients, gradient masks, variable fonts, and blurred text shadows.
- Added anchor positioning, 3D transforms, view transitions, scroll snapping, scroll-driven animations, SVG and ray motion paths, and wrapping around float shapes and image silhouettes.
- Improved animation of automatic heights, mixed CSS lengths, math functions, shadows, and filters.
- Serialized SQLite quota checks across writers, made failed legacy storage reads retryable, and tightened app version and bundled runtime validation.

## 0.6.0

### Fixed
- **`<video>` plays real-world files.** Three things a synthetic clip never exercises now work, each
  proven against a real ffmpeg-encoded file and covered by a committed regression fixture
  (`engine/crates/rendrix-media/tests/assets/`, <50 KB total): B-frames (presentation order comes from
  the `ctts` composition offsets, so pictures are handed out at their real times and `duration` is the
  last presentation time rather than the last sample in the file), rotation metadata (the `tkhd` matrix
  turns phone-style portrait clips upright, and `videoWidth`/`videoHeight` report the displayed size),
  and non-square pixels (a `pasp`-style ratio is recovered from `tkhd`'s stated presentation size and
  the picture is resampled to square pixels, so a 2:1 clip displays twice as wide instead of squashed).
  A seek into a B-frame stream returns the same pixels sequential playback would have shown.
- **The audio format matrix is tested, not just claimed — and it found three bugs.** MP3,
  AAC-in-MP4, FLAC and Ogg Vorbis each have a committed half-second fixture (silence, a tone burst,
  silence) and tests for decode, stated duration, channel layout, a seek that lands in the burst and
  one that lands in the silence, and an orderly end of stream. `tests/assets/README.md` holds the
  ffmpeg command that regenerates every fixture. The fixes:
  - MP4 duration comes from the edit list (`elst`) — the presentation length and the encoder's
    priming — instead of the sample-table sum, so a 0.5 s AAC track reports 0.5 s rather than
    0.557 s, and the priming samples are trimmed from playback.
  - A decoded packet's channel layout now overrides the container/codec-parameter guess (symphonia
    reports stereo for mono AAC), and the first packet is decoded during load so the element
    reports the real `channels` before it creates its audio sink. Mono AAC-in-MP4 used to be
    interpreted as stereo, halving its duration and corrupting the framing.
  - Seeking at or past the end is an orderly end of stream (the element reaches `ended`) instead of
    a `DecodeError`, on every container.
- **A finished `<audio>`/`<video>` is no longer `paused`.** Reaching the end sets `ended` and leaves
  `paused` false, as the web platform does, so `currentTime = 0.5` on a finished clip plays on
  instead of doing nothing until `play()` is called. `pause()` on a finished element pauses it and
  keeps `ended`.
- **A real B-frame clip is pinned as painting while it plays**, not only after a seek: an element
  test drives the committed `ramp_bframes.mp4` and asserts successive pictures reach the GPU.
- **Linux and BSD: a GPU without Vulkan no longer stops the window opening.** The wgpu backend set for
  desktops was `PRIMARY` (Vulkan, Metal, D3D12), which leaves out GL, so a machine whose only usable driver
  is Mesa GL/EGL found no adapter. Linux and the BSDs now also enable GL (a working Vulkan GPU still wins,
  wgpu ranks by device type), retry with a software adapter when no hardware one exists, and request only
  the limits the adapter reports instead of always asking for the full desktop set. Unchanged on Windows
  and macOS for any adapter that meets the defaults. Not run on a Linux GPU: the GL path is compile-checked
  in CI only.

### Performance
- **Layout no longer pays two whole-tree walks it cannot use.** The `float`/`clear` re-arrange pass and
  Taffy's mixed-`calc()` probe ran over every box on every layout; both now run only when some live
  computed style actually floats, clears or carries a `calc()` dimension. The engine counts those styles
  as they are written, replaced and freed (including `::before`/`::after`), so a float or `calc()`
  appearing or disappearing later still re-arms the pass. Quiet-machine medians, five interleaved runs
  against the previous build: a one-item text edit 4.44 → 4.01 ms, add/remove ten items 3.98 → 3.17 ms,
  hover 2.04 → 1.74 ms, scroll 2.31 → 1.97 ms, resize 10.67 → 9.84 ms, idle 1.99 → 1.78 ms, with the
  display list unchanged. See [docs/PERFORMANCE_AUDIT.md](docs/PERFORMANCE_AUDIT.md).
- **The benchmark reports where layout time goes.** `npm run bench` now splits the layout column into
  box generation and Taffy work, splits Taffy again into sync / solve / collect, and prints a `csv,` line
  per scenario so runs can be diffed by parsing. On 1,000 items a one-item text edit spends 1.08 ms of
  its 1.41 ms layout inside Taffy's own solve — re-solving the whole flex column, not the changed node.
- **A memory soak driver exists.** `rendrix-runtime soak <app> --seconds N [--frame-ms MS]` runs an app's
  frame loop headless for a fixed wall-clock span, so the soak in
  [docs/RELEASE_CHECKLIST.md](docs/RELEASE_CHECKLIST.md) is reproducible; the first 30-minute run is
  recorded in its results log.
- **macOS: notification click and dismiss events survive extra windows.** Each window built its own
  `UNUserNotificationCenter` setup and replaced the process-wide delegate; closing a `window.open` window
  dropped the delegate (the center holds it weakly) and silenced events for all windows. One shared center
  and delegate now serve every window. Compile-checked in CI only; never run on a Mac.
- **`KeyboardEvent.code` for the Command / Windows key is `MetaLeft` / `MetaRight`.** The native shell
  forwarded winit's debug name, `SuperLeft` / `SuperRight`, so a script checking `e.code === 'MetaLeft'`
  (the Command key on macOS) never matched on any desktop. `key` was already `"Meta"`. Unit-tested on
  the winit key table; a physical key press on macOS has not been observed.
- **Linux: windows carry the application's name as their Wayland `app_id` / X11 `WM_CLASS`.** winit sets an
  `app_id` only when asked and the shell never asked, so every Wayland window was anonymous: compositors
  could not match a `.desktop` file, group windows in the taskbar or pick an icon. The id is the bundle name
  restricted to desktop-file-id characters (`My App` → `My-App`). The slug is unit-tested; the compositor
  side has not been observed on a Wayland desktop. Window icons are still not set (design gap, see the
  report).
- **Unix: packed programs are executable and self-update works across filesystems.** `rendrix-runtime pack`
  wrote its output with mode 0644, so a program packed directly (not through `rendrix package`, which
  already ran `chmod`) could not be launched on Linux or macOS; the output now inherits the runtime's
  execute bits. `update.install` renamed the download straight from the temp directory over the running
  executable, which fails with `EXDEV` wherever `/tmp` is a separate filesystem (tmpfs on most Linux
  distributions) and only added the execute bit after the swap; it now copies next to the executable,
  sets the mode first, and renames atomically. Covered by a unit test; the `EXDEV` case itself needs a
  Linux machine with tmpfs `/tmp`.
- **A timed-out swapchain acquire no longer loses the frame.** On `SurfaceError::Timeout` the driver returned
  without presenting, but the engine had already consumed its display list, so nothing asked for the frame
  again and the window could stay stale after being un-minimized or un-occluded (seen as a risk on
  Wayland/Vulkan). It now requests a forced present. Compile-checked only; the timeout needs a compositor
  that withholds buffers to reproduce.

### Added
- **Runnable adapter examples and a Vue 3 adapter (R5.1):** `examples/react-contacts` and
  `examples/solid-contacts` are small but real apps — an async `fetch` of a bundled asset, a
  filtered list, a detail pane and a validated form that adds and deletes contacts — built and
  run through the CLI (`rendrix check` / `run --headless --script`). Each adapter's test suite
  builds its example with the type-check on and replays its `e2e.json` in the real runtime, so
  the examples are proof rather than decoration. `packages/vue-adapter` is a new **experimental**
  package: a `createRenderer` custom renderer (`nodeOps` + `patchProp`) runs the pinned
  `vue@3.5.24` runtime over Rendrix's real DOM, with `examples/vue-contacts` as its walk-through.
  The Vue runtime is vendored from the self-contained browser ESM build because `vue`'s package
  entry reads `process.env`. `docs/ADAPTERS.md` and the new Framework adapters section of
  `docs/COMPATIBILITY.md` state the pinned version and the gaps for each adapter.
- **JSX runtime per file:** a `.tsx`/`.jsx` source can choose its JSX runtime with a leading
  `/** @jsxImportSource <pkg> */` comment, overriding the build's pinned `rendrix`. The import
  the transform synthesizes (`<pkg>/jsx-runtime`) is now resolved and bundled like a written
  one, which is what lets a React component file target `rendrix-react-adapter` under the CLI.
Storage` is durable.** Local storage is one SQLite database per app
  (`%LOCALAPPDATA%\Rendrix\<app>\storage.db`; `$XDG_DATA_HOME`/`~/.local/share` elsewhere) instead of
  a JSON file rewritten on every write. Every mutation is a transaction on a WAL database with
  `synchronous = FULL`, so a value is on disk before `setItem` returns: a process killed at any point
  reads back exactly what it was told was saved, never a half-written file. A test spawns a child
  that writes and then aborts mid-run, and a second process reads the values back. SQLite is compiled
  from its bundled C source, so no system library is required on any target; `rusqlite` has no wasm32
  backend, so the web target keeps its in-memory areas. 5 MiB per app, counted as UTF-8 bytes over
  keys and values, is enforced with a `QuotaExceededError`, and `rendrix.store.quota` /
  `rendrix.store.usage()` report the limit and current usage on every target. A pre-existing `localStorage.json` is
  imported once and renamed `localStorage.json.imported`; a corrupt database or a refused write leaves
  the app running and tells script instead of pretending it saved. New
  [docs/STORAGE.md](docs/STORAGE.md) documents the file, the quota and the crash model.
- **`XMLHttpRequest` (XHR 2.0).** `open`/`send`/`setRequestHeader`/`getResponseHeader`/
  `getAllResponseHeaders`/`overrideMimeType`/`abort`, `readyState` 0 to 1 to 2 to 3 to 4 with
  `readystatechange` and the `loadstart`/`progress`/`load`/`error`/`abort`/`timeout`/`loadend`
  sequence (plus `xhr.upload` events when a body is sent), `responseType` `""`/`text`/`json`/
  `arraybuffer`/`blob`, `status`/`statusText`/`responseURL`/`responseXML` and a configurable
  `timeout`. It rides the same host request as `fetch`, so `permissions.network`, `data:` URLs and
  bundled asset paths behave identically, and forbidden request headers are dropped as a browser
  drops them. Gaps, all in the compatibility matrix: synchronous requests throw `NotSupportedError`
  (they would stall the frame loop), the transport buffers so states 2 and 3 arrive with the body,
  `responseType = "document"` is ignored, and workers still do not define XHR.

- **3D: shadows, instancing and metallic/roughness PBR (R6.2).** The wgpu forward pass stops being
  a Blinn-Phong demo:
  - **Shadow maps.** `"shadows": true` (or `{enabled, mapSize, bias, point}`) renders the first
    directional light into a single-cascade orthographic depth map fitted to the scene (2048² by
    default, 3×3 PCF, one-texel normal offset) and the first point light into a cube map of
    `mapSize/2` per face. The accuracy story is written down: a 2048 map over a 10-unit scene
    resolves ~1 cm and softness is about one texel; there is no cascade split and no PCSS.
  - **Instancing.** `meshes[].instances` draws N copies of one geometry from a single instance
    buffer: 1000 boxes is one draw call where 1000 meshes are a thousand. The new
    `benches/scene3d.rs` measures both and prints the draw counts (`last_3d_draws`).
  - **PBR.** GGX metallic/roughness shading with Smith-Schlick visibility and Schlick Fresnel
    replaces the flat Lambert+Blinn term, and the summed ambient light feeds an analytic
    split-sum environment term so metal no longer reads black. Approximations are documented in
    the shader and the matrix: no IBL probe or BRDF LUT, no area lights, no tonemapping/sRGB
    encode.
- **glTF 2.0 import.** `RendrixScene.loadGltf(host, file, {camera, lights, shadows})` loads a
  `.glb` or a `.gltf` with embedded buffers into a GPU scene: static triangle meshes, the node
  hierarchy as world matrices, `pbrMetallicRoughness` factors, base-colour textures (PNG/JPEG from a
  `data:` URI or a bufferView), `emissiveFactor`, `alphaMode: BLEND` and `doubleSided`. Skinning,
  morph targets, animation, glTF cameras/lights, sparse accessors, Draco/meshopt/KTX2 and external
  `.bin` files are out of scope and are rejected or ignored with a named error.
- **`mask-image` masks per pixel (R3.3).** The compositing layer now samples the mask image's
  alpha across the box instead of folding the mask into one average opacity, so a gradient, a
  shaped PNG or a mask that fades one edge masks exactly: a solid box under a half transparent
  / half opaque mask paints two different colours instead of one. The mask covers the border box
  (no `mask-size`/`mask-position`/`mask-repeat`/`mask-mode` yet), and an unresolved image
  paints no mask.
- **Accessibility: ARIA reflected to the AccessKit tree, incremental pushes (R2.1).** The tree now
  reads the state authors actually write: `aria-expanded`, `aria-checked` (including `mixed`),
  `aria-pressed`, `aria-selected`, `aria-disabled`, `aria-required`, `aria-invalid`, `aria-live`
  (plus the implicit politeness of `status`/`alert`), `aria-level`, `aria-setsize`/`aria-posinset`,
  `aria-current` and `aria-haspopup`, with `aria-labelledby`/`aria-describedby`/`aria-controls`/
  `aria-activedescendant` exposed as node relations and `aria-describedby` carried as a description
  instead of being flattened into the name. `<img alt="">` is decorative and no longer announced.
  Repaints push a diff of the tree rather than the whole thing: a repaint that changes nothing sends
  nothing, and flipping one `aria-expanded` sends that one node.
- **Accessibility: focus management (R2.1).** `tabindex="-1"` elements take programmatic focus but
  are no longer tab stops; `aria-modal="true"` traps Tab/Shift+Tab and pulls focus inside when it
  opens; removing the focused element — or the dialog holding it — returns focus to the control that
  held it before. `role="button"`-style elements respond to Enter and Space like the native controls
  they imitate. `Document::focused()` reads a maintained field instead of scanning the tree.
- **Accessibility: the engine-painted pickers are keyboard operable (R2.1).** The select popup is a
  `listbox` of `option`s driven by arrows/Home/End with `aria-activedescendant`, Enter/Space
  commits, Escape closes without committing, Tab closes and moves on, and the control reports
  `aria-expanded`/`aria-controls` while it is open. The date picker is a modal `dialog` with a live
  month label: it focuses the selected day, moves with the arrow keys, announces each day by its full
  date, picks with Enter, and closes with Escape — both ways returning focus to the field. Escape
  also dismisses the constraint-validation bubble.
- **Web target: WebSockets.** The browser's own `WebSocket` now backs the host's socket surface,
  because the native transport needs one OS thread per connection and wasm has none. The event
  sequence is the native one — `open` (with the negotiated subprotocol), then `message`s, then one
  `close` with the peer's code and reason (or a single `error` and a synthetic close when the
  handshake fails) — and messages still enter script through the same 16-per-frame budget, so the
  spill to the next tick behaves identically. Text and binary payloads both work (`binaryType`
  controls the shape script sees), and `send`/`close` from script go straight to the browser
  socket. The browser owns `Origin` for its own sockets, so the engine's synthetic origin is
  ignored on this target.
- **Web target: dedicated Workers.** `new Worker(...)` now runs the bundle module in a real browser
  worker instead of answering `error` + `close`. Module resolution, liveness, `terminate()` and the
  per-frame delivery cap are still the registry's, and `postMessage` keeps its
  `structuredClone` semantics across the boundary, so a worker behaves the same as on desktop
  apart from running on the browser's engine. Module workers get their bundle-relative imports
  rewritten to blob URLs, since a worker created from a blob has no bundle directory to resolve
  against. A worker's `console` output is not forwarded to the engine's console.
- **Web target: `prefers-reduced-motion` and `prefers-contrast` follow the browser.** `matchMedia`
  answers from the page's own media queries instead of an environment variable, updates when the
  browser reports a change (a `change` event, no `resize`), and the same preference now re-filters
  stylesheets, so `@media (prefers-reduced-motion: reduce)` matches. `prefers-contrast` is tracked
  as `more`/`less`/`no-preference` rather than the previous single boolean.
- **`Intl` over bundled CLDR data:** ECMA-402 formatting without ICU. `Intl.NumberFormat` covers
  decimal, percent, currency (symbol/code/name, accounting negatives), compact notation, fraction and
  significant digits, grouping and sign display; `DateTimeFormat` covers date/time styles and
  component options with `formatToParts`; `PluralRules` (cardinal and ordinal), `RelativeTimeFormat`
  and `Collator` (numeric, sensitivity, caseFirst, ignorePunctuation) complete the set, and
  `String.prototype.localeCompare` plus `Number`/`BigInt`/`Date.prototype.toLocale*` route through
  them in the window and in workers. Six locales ship — en-US, en-GB, de-DE, fr-FR, es-ES and ja-JP —
  as a generated CLDR 48 subset costing 5.7 KB for en-US and 36 KB for all six, against 379 KB of
  CLDR data for the formatjs polyfill alone. Deliberate gaps, reported rather than approximated: no
  IANA time-zone database (named zones throw; `UTC`, fixed offsets and the system zone work), no
  scientific notation, no `unit` style, no range formatting, and collation is a
  Unicode-decomposition ordering without per-locale tailorings. Details: `docs/LOCALES.md`.
- **`<video>` decodes H.264 in MP4 (R6.3):** a new `h264` feature on `rendrix-media` compiles Cisco's
  OpenH264 from its C source (BSD-2-Clause; the same `cc` toolchain that already builds QuickJS and
  `ring`, so no new build requirement) and demuxes the container with `mp4parse` (MPL-2.0, the parser
  Firefox ships). A real file now paints pictures: `videoWidth`/`videoHeight` and `duration` come from
  the track, pictures arrive on the playback clock the audio already uses, and `currentTime = t` restarts
  at the nearest keyframe and rolls forward to the picture playing at `t`. Scope is deliberately narrow:
  progressive MP4 only (no fragmented MP4, HLS, VP9/AV1/WebM or subtitles), one H.264 video track, and
  seeking through the sample tables (`stts`/`stsc`/`stsz`/`stco`/`stss`). The feature is on for
  Windows, macOS and Linux — the targets whose C toolchain is proven — and off on Android, iOS and wasm,
  where `<video>` still plays its audio track and names the missing decoder. A file with no audio track
  now plays too: a silent stream gives the clock (the sink's frame count) something to count. Tests
  encode their own clip at test time with OpenH264 and write the MP4 by hand, so no binary fixture is
  committed, and a corrupt or non-H.264 file is a decode error rather than a panic or a hang.
- **`<video>` picture path (R6.3):** a decoded frame becomes the element's GPU texture
  (`Engine::set_video_frame` → `Renderer::upload_video`, one texture per element however many frames
  play) and paints through the same quad as `<img>`, so intrinsic size, `object-fit`, border radii,
  clips and opacity all apply. The first picture re-solves layout once; later pictures are paint-only
  (~3 µs median at 1280×720). A decode-ahead worker paces frames to the playback clock and drops late
  ones. The decoder itself is the separate H.264 entry above.
- Linux engine builds now need ALSA headers (`libasound2-dev`); CI installs them.
- **Release cutting is one command:** `npm run release -- <version|major|minor|patch>` rewrites every
  place the version lives (root, `packages/cli` and `packages/types` manifests, `[workspace.package]`,
  the nine `rendrix-*` entries in `engine/Cargo.lock`, `bun.lock` and `rendrix.version` in the JS
  prelude — sixteen tokens, and it fails rather than shipping one stale), regenerates the website
  docs, verifies them, and commits `chore(release): X.Y.Z`. `--dry-run` prints the whole plan and
  writes nothing; `--check` verifies agreement without touching anything.
- **Tag-triggered npm publish:** `.github/workflows/release.yml` runs on `push: tags: ['v*']`, refuses a tag that disagrees with `packages/cli`'s version or with any
  other version token, runs the CLI suite and `npm publish --provenance --access public`. A manual
  dispatch does the same checks plus a `--dry-run` publish. Publishing needs the `NPM_TOKEN`
  repository secret; see `docs/RELEASING.md`.
- **CI caches compilation and shards the long legs:** `sccache` (GitHub Actions cache backend) plus
  `Swatinem/rust-cache` for the cargo registry and target directory on every cargo leg, so the legs
  that build the same crate graph share one another’s work instead of each starting cold. The engine
  suite is split into two shards per OS (the wgpu pair and everything else), the Windows release build,
  the CLI suite and the size check moved into their own job instead of running on all three desktop
  legs, and the `x86_64-pc-windows-msvc` cross-compile leg is gone because it duplicated the Windows
  engine leg. Superseded pull-request runs cancel instead of queueing behind the previous push.
  A `wasm-check` leg now runs `cargo check --target wasm32-unknown-unknown -p rendrix-web`, which is the
  first CI evidence the browser build has ever had — nothing built `rendrix-web` for wasm32 before, so it
  could stop compiling on `main` unnoticed.
- **Adapter suites in CI:** a new `adapters` job runs every `packages/*-adapter` test suite and then
  replays each example's own `e2e.json` (`node scripts/e2e.mjs --all`), against the runtime binary
  built by the `runtime` job rather than building a second one. React, Solid and any adapter added
  later are covered by the directory glob; the suites previously ran nowhere and skipped themselves
  for want of a runtime. `app-3d` is skipped there (`E2E_SKIP`): its walkthrough probes a pixel the scene draws,
  and a CI runner only offers the Microsoft Basic Render Driver, so that check asserts nothing on it.
- **Linux cross-compile legs pinned to `ubuntu-24.04`** with a retried cross-toolchain install: a
  runner-image roll left `gcc-riscv64-linux-gnu` (and, in the same image, `libudev-dev`) unresolvable,
  so that leg died in twelve seconds at apt before compiling anything.
- **Binary size budget:** `size-budgets.json` records a byte budget per packaging target and
  `scripts/check-binary-size.mjs` enforces it in CI, failing with the overage and naming the budget to
  raise. An unbudgeted target is reported with the number to record rather than failing the build.
- **Overlay inspector (R5.2):** `--devtools` (or `rendrix dev --devtools`) installs a panel in the
  running app, toggled with F12 or Ctrl+Shift+I, with an element picker, the picked element’s box
  model and computed style, and live engine statistics. It is fed by the same `inspector::snapshot` as
  `--inspect`, requested at most ten times a second and only while the panel is open; a build started
  without the flag installs no script and does no extra work per frame. The panel is ordinary DOM drawn
  by the engine itself — no renderer changes — and its computed-style list shows only the properties
  this engine implements.

### Added
- **Shrink-to-fit tables and `table-layout` (R3.3).** `width` accepts the `fit-content` keyword and
  layout resolves it: a box takes `max(min-content, min(available, max-content))` measured from its
  own content, and the pass re-lays the tree out only when a width actually moves, so documents
  without one pay nothing. An auto-width `display: table` / `inline-table` now uses it, so a table is
  as wide as its columns instead of filling its container, and a column's declared width is a
  minimum it may still grow past. `table-layout: fixed` is implemented: columns come from `<col>`
  and declared cell widths with no content floor, and the undeclared ones share the remaining width
  equally.

### Added
- **Floats pack side by side, and shrink to their content (R3.3).** A float now takes the highest
  line where its side has room beside the floats already placed, so several floats fit one line
  until the block's width runs out instead of each one starting a new line below the last; a
  float's top is never above an earlier float's top. `clear` still drops a box below every
  preceding float on its side. An auto-width float shrinks to fit its content instead of sizing
  like a block. What remains is the containing-block boundary: floats still do not narrow the
  lines of a sibling block.

### Added
- **`writing-mode` lays text out in vertical columns (R3.3).** In `vertical-rl`/`vertical-lr` the
  inline axis is the physical height: a paragraph takes its column length from the box's own
  `height` (max-content when there is none) and its width is its columns, with a declared `width`
  still winning as the block size. `TextMeasurer::measure` takes the inline limit in the content's
  writing mode and answers the physical `(width, height)`, `rendrix-gfx`'s measurer transposes the
  runs to match, and `getComputedStyle().writing-mode` reports the value. Glyphs inside a column
  are still drawn on the horizontal baseline, so a vertical column reads sideways rather than
  rotated; `text-orientation` and rotated vertical runs are the remaining gap.

### Changed
- **Local storage format.** `localStorage` moved from `localStorage.json` to `storage.db` (SQLite), and
  the old file is imported on first start. Storage writes now fail loudly (`QuotaExceededError`,
  `UnknownError`) instead of being silently dropped.

### Fixed
- **React adapter integration test (R5.1).** `packages/react-adapter`'s headless matrix now runs green,
  all 16 steps. The failure was in the test, not the adapter: its first step asserted the `Suspense`
  fallback, but the fixture's `lazy()` resolved from a microtask and the runtime settles pending
  microtasks and timers in the frame a headless step runs, so the fallback was always replaced before
  step 1 read the tree (`#sf` was `null`, which is where the `textContent` error came from). The
  fixture now holds the module behind an explicit `resolveLazy()` that the script calls, so the
  fallback is observable and the resolve path runs in order. The README and ROADMAP claims that the
  adapter's real-runtime test fails are gone.

## 0.5.4 — Audio playback, web fonts, float text wrap and validation bubbles

### Added
- **Audio playback.** `<audio>` (and the media half of `<video>`) now load, decode and play WAV, FLAC,
  Ogg Vorbis, MP3 and AAC-in-MP4 through a new `rendrix-media` crate: pure-Rust decoding via symphonia
  0.5 (MPL-2.0) and cpal output (Apache-2.0/MIT). The playback clock is the output device's
  consumed-frame count, not a timer, so `currentTime` is monotonic while playing and lands exactly on a
  seek target. Output goes through WASAPI, CoreAudio and ALSA on Windows, macOS and Linux desktop;
  headless runs and tests use an in-memory sink and never open a device, and Android, iOS and the web
  target build and run the clock but make no sound (a `play()` there reports an actionable `error`).
  The element takes a bundled asset path, a `data:` URL or an `http(s)` URL (the last under
  `permissions.network`) and implements `src`/`currentSrc`, `play`/`pause`/`load`, `currentTime`
  (read and seek), `duration`, `volume`/`muted`/`loop`, `paused`, `ended`, `readyState`, `networkState`,
  `error`, `canPlayType` and the `loadstart`/`loadedmetadata`/`canplay`/`canplaythrough`/`play`/`pause`/
  `timeupdate`/`seeking`/`seeked`/`ended`/`error` events. `<video>` decodes no pictures yet:
  `videoWidth`/`videoHeight` stay `0` and nothing is composited, because inline video still needs a
  decoder decision. Approximations: no native controls widget, `play()` settles on the request rather
  than on the first rendered frame, `timeupdate` fires every 0.25 s of media time, a seek is
  sample-accurate only for PCM/WAV (other containers trim to the decoded packet), and resampling to the
  device rate is linear interpolation. Linux builds now need `libasound2-dev`.
- **Failed validation is visible.** `reportValidity()` (and a blocked `form.requestSubmit()`) now paints
  a bubble anchored to the offending control, with the browser wording for the failing constraint in
  `validationMessage`. It is engine-drawn in the app's palette, sits below the control or above it when
  there is no room and always stays inside the viewport, disappears on the next `input` or `blur`, and
  appears in the accessibility tree as an `alert` so the message is not lost to a screen reader.
- `@font-face` now loads WOFF2 and WOFF files as well as TTF/OTF/TTC. Both containers are unpacked
  back to SFNT in the engine (WOFF2: one Brotli-compressed table stream plus the `glyf`/`loca`
  transform; WOFF1: per-table zlib), so shaping, measurement and the paragraph cache are unchanged
  and a font that is already SFNT costs one 4-byte signature check. New dependencies:
  `brotli-decompressor` (BSD-3-Clause) and `miniz_oxide` (MIT/Zlib), both pure Rust, so every
  packaging target still builds.
- **Floats take text with them.** A `float: left | right` box is now out of flow: the siblings after
  it flow back up beside it, and the text in that block wraps around the float the way a browser
  does — line boxes shorten next to the float, lines below it use the full width again, stacked
  floats narrow successive bands, and the block's auto height follows its in-flow content. `clear`
  still pushes boxes below preceding floats. Gaps: an explicit width is still required (auto-width
  floats size like blocks) and floats pack only in the block direction (no side-by-side packing), and
  text with `text-transform` does not wrap because the shaping offsets no longer map onto the source runs.
- **Docs for people and for agents.** `rendrix docs [page] [--search words] [--json]` reads the
  documentation in the terminal, `rendrix mcp` serves the same pages to agents as a read-only MCP server
  over stdio (list pages, read a page, search), and `rendrix setup` / `rendrix mcp install --client
  claude|cursor` add that server to Claude Code or Cursor after asking. `install.sh` and `install.ps1`
  offer the same step, and `website/documentation.html` embeds every page as Markdown, so one `curl`
  returns the whole documentation.

### Changed
- The README and landing page are back in line with the compatibility matrix: video pictures rather than
  "video/audio playback" sit in the not-yet list, WOFF2 is no longer listed as missing, and the remaining
  table and float gaps are the ones the matrix names.
- `docs/COMPATIBILITY.md` records `cqw`/`cqh` container units as supported, which 0.5.3 shipped with a
  layout test behind them.
- Engine/CLI/types packages now report version `0.5.4`.
  still pushes boxes below preceding floats.
- **Media playback, audio half (`<audio>`, R6.3):** a new `rendrix-media` crate decodes audio in pure
  Rust (symphonia: WAV, FLAC, Ogg Vorbis, MP3, AAC-in-MP4) and plays it through an `AudioSink` with two
  backends — a real OS device (cpal: WASAPI, CoreAudio, ALSA) and an in-memory sink used by headless
  runs and every test, so CI never opens audio hardware. `HTMLMediaElement`, `HTMLAudioElement` and
  `HTMLVideoElement` exist with the web platform surface: `src` (bundled asset, `data:` URL or
  `http(s)`), `play()` with spec promise rejections, `pause()`, `load()`, `currentTime`
  (seek-accurate), `duration`, `volume`/`muted`/`loop`, `paused`, `ended`, `readyState`,
  `networkState`, `error`/`MediaError`, `canPlayType`, and the `loadstart`/`loadedmetadata`/
  `canplay`/`canplaythrough`/`play`/`pause`/`timeupdate`/`seeking`/`seeked`/`ended`/`error` events.
  Playback time is driven by the output device's consumed frames, not a timer.
- **`<video>` picture path (R6.3):** a decoded frame becomes the element's GPU texture
  (`Engine::set_video_frame` → `Renderer::upload_video`, one texture per element however many frames
  play) and paints through the same quad as `<img>`, so intrinsic size, `object-fit`, border radii,
  clips and opacity all apply. The first picture re-solves layout once; later pictures are paint-only
  (~3 µs median at 1280×720). A decode-ahead worker paces frames to the playback clock and drops late
  ones. The decoder itself is the separate H.264 entry above.
- Linux engine builds now need ALSA headers (`libasound2-dev`); CI installs them.

## 0.5.3 — Desktop services, mobile support, range input, table spans and container units

### Added
- **Web target: `localStorage`/`sessionStorage` persist.** The browser's own storage now backs both
  areas. Script stays synchronous — the host keeps a mirror of each area in memory — while the page
  reads the real `localStorage`/`sessionStorage` once at mount (the snapshot that seeds the mirror)
  and applies every write the engine reports on the next frame message. A value set with
  `localStorage.setItem` survives a reload; `sessionStorage` survives that tab's reloads and goes
  with the tab. The Web Storage API does not exist inside a Worker, which is where the engine runs,
  so this is the only route to it. A page that refuses storage (sandboxed iframe, blocked
  third-party data) starts with empty areas and stays in memory, and writes another tab makes are
  not merged (`storage` events from other tabs are not forwarded).
- **Android and iOS (experimental):** the runtime now builds for both; `rendrix package --target
  android-arm64|android-x64|android-armv7` produces a signed APK and `--target
  ios-arm64|ios-sim-arm64|ios-sim-x64` an `.app` (plus `.ipa` for devices). See `docs/MOBILE.md`.
- `Notification` (web-standard constructor, `permission`, `requestPermission`, `title`/`body`/`icon`/`tag`/
  `silent`, `show`/`click`/`close`/`error` events), gated by `permissions.notifications`.
- `rendrix.globalShortcut` and `rendrix.tray` (desktop only), gated by `permissions.shortcuts` and
  `permissions.tray`. Tray menus nest and have checkable items. Linux uses StatusNotifierItem and, on
  Wayland, the XDG shortcut portal. Headless runs use an in-memory backend that never touches the desktop.
- Notification backends for Linux (D-Bus), macOS/iOS (`UNUserNotificationCenter`) and the web target.
- CSS container query units `cqw`, `cqh`, `cqi`, `cqb`, `cqmin`, `cqmax`, and `writing-mode`, `direction`,
  `inline-size`, `block-size`.
- `<input type="range">` (horizontal, vertical and right-to-left): rendering, pointer and touch drag, arrow/Page/Home/End keys, `min`/`max`/`step`,
  `input`/`change` events and a slider accessibility node.
- Table `colspan` and `rowspan`, content-sized columns and `<col>`/cell widths.
- `rendrix init --template form|list-detail|3d`, `rendrix clean`, `--help`/`-h`/`--version`.
- Headless script steps `down` and `up`.

### Fixed
- Setting an input's or textarea's `value` from script now repaints the control.
- `stepUp`/`stepDown` no longer fire `input`/`change`.
- `rendrix init` keeps the whole directory name when it starts with a digit (`3d` becomes `app-3d`).

### Changed
- Table columns are no longer equal by default; they follow their content.
- `@container` conditions and container units take effect in the same frame as the layout that changes them.
- Engine/CLI/types packages now report version `0.5.3`.

## 0.5.2 — npm scope move

- The CLI is published as `@renasine-studios/rendrix` (moved from `@bytethedeveloper/rendrix`).

## 0.5.1 — Startup, animation layout and architecture targets

Patch release on top of 0.5.0. Full details are in the 0.5.0 sections below; the changes since the
0.5.0 tag are:

- **Startup:** first frame cut roughly 5× (template rewraps and parallel text prewarm); font database loads
  on a background thread. See *Cold start (2026-11-22)*.
- **Layout:** animations stay on the incremental layout path instead of forcing a full re-solve.
- **Packaging:** 32-bit Windows (`win32-x86`), 32-bit Linux (`linux-x86`), ARMv7 (`linux-armv7`) and
  RISC-V 64 (`linux-riscv64`) targets join the existing x64/ARM64 packages.
- **CI:** rendrix-gfx tests run serialized on Linux, fixing an intermittent SIGSEGV.
- Engine/CLI/types packages now report version `0.5.1`.

## 0.5.0 — Rendrix becomes a rendering engine and application runtime

Direction change: Rendrix no longer targets Electron compatibility or a static HTML-subset compiler. It is
an independent engine that runs TypeScript applications with its own DOM, CSS engine, layout, GPU renderer
and runtime. See `docs/ENGINE_ASSESSMENT.md`.

### Added
- `engine/` Rust workspace: `rendrix-css`, `rendrix-dom`, `rendrix-layout`, `rendrix-gfx`, `rendrix-core`,
  `rendrix-js` (QuickJS behind a `JsEngine` trait), `rendrix-runtime` (winit window, headless driver,
  benchmark, standalone packaging).
- Web platform layer: DOM, events, forms/text editing, selectors, `fetch`, `URL`, storage, observers,
  transitions/animations, timers/`requestAnimationFrame`, images (see `docs/COMPATIBILITY.md`).
- New CLI: `rendrix init | dev | build | run | check | package | doctor` with TypeScript type-checking, TSX
  (`rendrix/jsx-runtime`), `node_modules` ESM resolution and `.rdxapp` / standalone executable output.
- Multi-architecture Windows packaging: `--target win32-x86` (32-bit, `i686-pc-windows-msvc` /
  `i686-pc-windows-gnu`, aliases `x86` / `ia32`) joins `win32-x64` and `win32-arm64`; x64 is hardware-verified,
  the other two are compile-checked in CI but not run here.
- Multi-architecture Linux packaging: `--target linux-x86` (`i686-unknown-linux-gnu`), `linux-armv7`
  (`armv7-unknown-linux-gnueabihf`, aliases `armv7` / `armhf`, the Raspberry Pi 32-bit target; 32-bit ARM
  hosts, which Node reports as arch `arm`, auto-detect to it) and `linux-riscv64`
  (`riscv64gc-unknown-linux-gnu`, alias `riscv64`) join `linux-x64` / `linux-arm64`; all three are
  compile-checked in CI only, not run on hardware here.
- `examples/app-counter` and a scripted end-to-end test (`npm run e2e`); `npm run bench`.
- Offscreen compositing layers: real `backdrop-filter`, true Gaussian `filter: blur()` and per-pixel
  `clip-path: polygon()` (ordinary frames keep the single-draw-call path).
- CSS text: `word-break` and `-webkit-line-clamp` (line-limited content with a trailing ellipsis).
- CSS at-rules: real `@supports` condition evaluation, `@layer` ordering (reversed for `!important`),
  and `@container` size queries against `container-type` ancestors.
- `:focus-visible` follows input modality (keyboard/a11y vs pointer).
- Borders: per-side colours and real dashed/dotted rendering in the shader.
- Web APIs: `document.cookie` sync with the session jar plus `Max-Age`/`Expires` expiry;
  `crypto.subtle.digest` (SHA-1/256/384/512); Canvas `toBlob`, `OffscreenCanvas` and
  non-`source-over` `globalCompositeOperation`.
- Form pickers: `input[type=file].showPicker()` uses the OS file dialog, with in-engine popups for
  `<select>` and `input[type=date]`.

### Renderer correctness and scale (2026-11-16)
- Fixed multi-mesh and multi-scene 3D rendering: frame/mesh uniforms now use 256-byte dynamic offsets, so each draw keeps its own transform, material and camera. Covered by a two-mesh pixel test.
- `opacity` on a subtree now creates an isolated offscreen group, so overlapping translucent children blend correctly instead of pairwise against the backdrop.
- `backdrop-filter` no longer double-composites the backdrop when the page background is translucent.
- Blur is a separable two-pass Gaussian (14 taps, ~±3.5σ) instead of a truncated 5×5 kernel. Layer frames share one GPU snapshot of the painted prefix, one encoder and one submit; the offscreen target pool is capped at 32 with LRU eviction.
- 3D scene retrieval is a cheap `Arc` clone instead of deep-copying every mesh (up to ~1M vertices) twice per frame.
- Small images (≤512 px per edge) pack into a shared atlas and merge into one draw batch; large images and dynamic canvases keep dedicated textures.
- All passes in a layered frame (flat runs, backdrop snapshots, blur, composite, blit) are recorded in display-list order into one encoder and submitted once; flat content after a layer paints above it again, and a layer's backdrop excludes later content. Pooled layer targets are cleared to transparent each frame, and `backdrop-filter` grayscale/brightness now affect the backdrop.
- Fixed zero-size `render_to_rgba`, frame-wide profiling counters for layered frames, and mid-frame glyph-atlas recycling inside nested layers.

### Performance and web target (2026-11-18)
- First-frame shaping: `nowrap`/`pre` text now shares one shaping across min-content, max-content and definite-width queries instead of up to three, with a geometry-identity test. The paragraph LRU grows to 8192 entries so a ~10k-key first frame no longer thrashes; small apps still allocate only what they use. The benchmark's startup breakdown now prints frame-1 cache hits and cache size.
- WebGL2 fallback: the renderer no longer needs shader storage buffers. Instance data is read from a 48-entry uniform array with chunked draws, and polygon clipping uses a uniform buffer, both selected from device limits so the native WebGPU path is byte-for-byte unchanged. A native regression test renders identical pixels under `downlevel_webgl2_defaults()`. A real no-WebGPU browser run is still unrecorded.
- The two superseded ignored Session-level tests now print why they were replaced instead of panicking with `todo!()`, so `cargo test -- --ignored` stays green.

### Cold start (2026-11-22)
- First-frame text no longer re-runs rustybuzz per width: the first fully shaped paragraph per content becomes a *template*, and every other width (min-content, max-content, definite) re-wraps a clone of its cosmic-text buffer. A geometry-identity test (`rewrap_is_measurement_identical`, over wrapping/CJK/hard-break/multi-size content) pins the clone+rewrap bit-for-bit to a fresh shape; the probe measured it ~5–15× cheaper. `TextSystem` gains `rewrap_count`/`rewrap_nanos`, and `shape_count` now counts full shapes only.
- The first frame prewarms in parallel: after the first box build the engine hands every inline content to `TextSystem::prewarm_parallel`, which shapes them across worker threads (each with its own `FontSystem` built from a cloned font database) plus the width-0 variants by rewrap, and inserts both under the exact cache keys Taffy will query. On-demand identity is test-pinned; below 16 fresh contents the prewarm no-ops, and a failed worker degrades to on-demand shaping. New `EngineStats::first/last_prewarm_micros` keep the phase attributable.
- The font database now loads on a background thread (disk cache or full system scan), overlapping DOM parse + JS evaluation; the first font use joins it, and a dead loader thread falls back to a synchronous load. `TextSystem::fonts` is private behind an `ensure_loaded` accessor as part of this.
- The headless driver builds its `Session` while the GPU context and renderer initialize on a worker thread (both phases were serial). The windowed driver keeps serial init for now (surface/event-loop ordering is untestable from a headless track) — noted as a follow-up.
- `bench 1000` medians under concurrent load (two other agents building on the same machine; relative signals — re-measure quietly): startup 684.6 → 419.5 ms, first frame 416.0 → **81.0 ms** (the `< 0.2 s` goal), 4,017 full shapes → 2,008 full + 2,009 rewraps executed in ~37–42 ms of prewarm wall time, first Taffy layout 383.4 → 14.5 ms (measurement cache hits), display list unchanged (119 items / 1 batch / 773 instances). The startup breakdown prints the new rewrap, prewarm and background-load rows.

### Removed
- Electron compatibility layer, Electron project importer and their docs/examples.
- GPUI legacy host and the M0 static-tree renderer (`native/`), the build-time HTML/CSS compiler and the
  `{ state, actions }` backend model, old host fetching/packaging scripts, old CI workflows.
  Migration notes: `docs/ENGINE_ASSESSMENT.md` §4.

### Known limitations (as of the 2026-11-11 rewrite checkpoint)
Windows was the only verified platform and there was no accessibility tree at that checkpoint. Both have
since changed: an AccessKit tree and OS bridge are implemented, but no manual screen-reader pass has been
recorded. See [docs/COMPATIBILITY.md](docs/COMPATIBILITY.md) and
[docs/A11Y_CHECKLIST.md](docs/A11Y_CHECKLIST.md) for the current state.

## Historical — the 2026-11-11 rewrite decision

This section records a decision, **not** the current state of the product. On 2026-11-11 the owner
authorized replacing the WebView/Electron-compatibility direction with an independent rendering engine;
the pre-rewrite tree is preserved on branch `backup/webview-era` (tag `webview-era-checkpoint`, commit
`0fc860b`). The plan was executed by the 0.5.0 release: the Electron compatibility layer, Electron importer,
WebView host and legacy GPUI host were removed, and `engine/` became the only engine. The bundle trailer
magic is `RENDRAPP` (`engine/crates/rendrix-runtime/src/bundle.rs`), the app format is `rendrix-app/1`, the
CLI command is `rendrix`, and the home-directory override is `RENDRIX_HOME`.

The detailed "Unreleased" notes that once lived here described intermediate states (a still-working legacy
host, an Electron importer, M1–M3 feature ladders) that no longer exist; they were removed rather than left to
be read as current. Entries below this section are release history as originally written under the old name.

## 0.4.0

First stable release of the 0.4.0 series, graduating the beta.4 work (full Electron compatibility coverage, native UI/menus, host builds). See the beta.2 notes below for the feature set.

## 0.4.0-beta.2

This is a beta. Interfaces may change before 0.4.0, and the platform hosts for macOS and Linux have been built by CI but not yet run by hand.

0.4.0-beta.2 supersedes 0.4.0-beta.1, which is deprecated. The beta.1 package was published with a Linux host build failure: the `xattr` dependency did not compile on Linux (fixed by vendoring `xattr` 0.2.3 under `native/patches`).

### Added

- **Electron import.** `rendrix import electron <dir>` converts an Electron project into a Rendrix project and writes a review report. `rendrix run`, `build` and the target shortcuts also accept Electron project directories. The importer does not modify the source project.
- **Electron compatibility runtime.** `require('electron')`, `fs`, `path`, `os`, `child_process`, `https` and `net` are provided by shims. Every Electron 33 export is classified as implemented, partial or unsupported in the coverage ledger, and a test fails when the ledger is out of date.
- **Electron shims on the native renderer.** The native renderer runs the same shims through new `api.native` operations: `app`, `clipboard`, `dialog`, `shell`, `net`, `power` and `screen`.
- **Named filesystem roots.** `api.native.filesystem` operations accept `{ root, path }`. The root can be a permission root, `userData`, or a file the user picked in a dialog. Picked files are granted for that one file only.
- **WebView renderer.** Set `renderer: "webview"` to render with the platform browser engine (WebView2, WKWebView or WebKitGTK).
- **Prebuilt hosts and packaging.** Hosts for six targets are downloaded and verified against `hosts.json`. Windows packaging can produce a signed executable and an NSIS installer.

### Changed

- Clipboard, dialog, power-blocker, external-link and HTTPS code is shared by both hosts in `native/src/platform.rs`.
- The browser preview's `api.native` has the new operations, which reject with a message that they need the native or WebView host.
- `fs.readdir` returns names, as Electron does. `withFileTypes` returns entries with `isDirectory()` and `isFile()`. `fs.stat` reports `mtime` and `mtimeMs`.
- `userData` is created when the app starts, so the first write to it succeeds.

### Fixed

- A backend action can await a host call that was started while the backend loaded, such as `app.whenReady()`. Previously the action failed with "did not finish".

### Known limits

- The native renderer has one window and no page. `window.create`, `window.load` and `ipc.invoke` from the backend are unavailable. `webContents.send` messages are dropped with a warning, and close listeners cannot cancel a close.
- Tray, global shortcuts, cursor position and display events were partial or unsupported in the old Electron-compatibility layer. The coverage ledger was removed with that layer in 0.5.0; tray and global shortcuts are still unimplemented in Rendrix (see [ROADMAP.md](docs/ROADMAP.md)).
- GPUI does not report a scale factor per display, so the native renderer reports the app window's scale factor for every display.
- The browser preview does not run the Electron shims.
- Clipboard, dialogs and power blockers work on Windows only.
- Accessibility: native `aria-*` and `role` metadata is preserved but not exposed to the OS. GPUI 0.2.2 has no accessibility API, so this needs an upgrade or bridge layer; scope before promising screen-reader support.
- Motion on the native path: CSS transitions, animations and transforms are reported as unsupported. A GPUI animation primitive would close this; otherwise use the WebView renderer for motion.
- Signing and update support: packages are produced unsigned by default; signing, notarization and in-app updates are handled outside the tool or remain roadmap work.

The old `docs/SUPPORTED_SYNTAX.md` `api.native` reference was removed with the Electron-compatibility layer in 0.5.0; current capabilities are listed in [docs/COMPATIBILITY.md](docs/COMPATIBILITY.md).
