# Runtime isolation

The unit of application state is one `Session`. A native window and a headless
driver each own one session and one renderer. Construct a session on the thread
that will pump it. A second thread can construct another session, including
from the same bundle. Keep the engine and renderer paired because image ids
and dirty upload queues belong to that pair.

## Ownership and teardown

| Owner | State | Lifetime |
| --- | --- | --- |
| Native window | Modifier keys, cursor, IME, accessibility cache, overlay inspector, frame deadline | The event loop routes by window id. A script handle is scoped to the opener's generation. Closing one window leaves siblings alive. Explicit app quit still ends the loop. |
| Session | Input, focus, JS runtime and DOM engine | Each timer deadline is converted from its own runtime clock before the event loop chooses the earliest wake. |
| JS host | Path2D handles, timers, cookies, async result queues, media, storage connection, desktop registrations | QuickJS owns the listener and callback graphs. Dropping the host releases native handles, including paths that never ran a JS finalizer. External strong references held by an embedder extend the referenced object's lifetime. |
| Engine | Node arena, styles, layout, CPU scenes, canvas bitmaps, pending draws and video frames | Both collection paths retire node caches together. Retired canvas, video and inline SVG ids reach the renderer before new uploads, including when an arena slot is recycled. |
| Display list | Optional scene store, keyed by local node id | Repaint moves the store forward. Layer lists and explicit snapshots share immutable data. A write with outstanding snapshots uses copy-on-write. The last snapshot releases its payloads. |
| Scene store | GPU scene descriptions, document material ids and per-import embedded images | Removing an import frees its images. Deleting a script texture invalidates its GPU copy on the next render. CPU texture bytes remain available for a new renderer. |
| Renderer | GPU device handles, textures, pipelines, atlases and geometry buffers | Revision stamps invalidate changed geometry and textures. Ordinary frames compare one material stamp. Device resources follow wgpu handle lifetimes, including in-flight submissions. |
| WebGPU and `gfx` handles | Buffers, textures, pipelines, shaders and effects made by script | A table in the JS host. Handles carry a generation, so a stale one is an error and one from another session finds nothing. Freed by `destroy`, by garbage collection or with the host; the per-session memory budget covers buffers and textures. |
| Canvas store | GPU canvases, recorder, glyph and image cache | Belongs to the engine and its device. A canvas texture goes with its node. |
| Worker registry | Thread handles, stop flags and delivery queue | A worker owns a separate QuickJS runtime. The immutable bundle snapshot can be shared. Cancellation interrupts JS and wakes parked workers. A single final close follows earlier messages and context teardown. Shutdown disconnects the old event channel. |
| DevTools server | Listener, client transports and protocol state | One server targets the original primary session. Shutdown interrupts sockets including partially received handshakes and frames, then waits for connection threads and their writers. Clients never move to a surviving child. |

## Shared state inventory

* The CSS UA sheet is immutable. The per-thread stylesheet cache is bounded
  to 64 entries and checks the full source for equality. A long-lived thread
  can retain that generation of parsed styles after session teardown.
* Font metadata is shared on disk. Concurrent publishers use separate temporary
  files. Font databases, custom faces and glyph caches belong to each text
  system. Font-load and script-run thread locals report the last measurement
  on that thread. They are diagnostics and do not decide rendering or scheduling.
* The vendored cosmic-text variation table interns immutable axis settings
  under a mutex. Its 16-bit ids travel with glyph keys. It is capped at 65,534
  sets and has no eviction. The vendored Taffy debug logger is diagnostic.
* Relaxed atomic sequences allocate GPU revisions, native routing ids and
  temporary names. They do not hold application objects or resolve DOM ids.
  Benchmark and regression allocators and test directory counters are test-only.
* Global hotkey and tray event sources require a shared dispatcher on the OS
  event thread. Routing entries belong to registered backends. Apple's
  notification center and permission state are shared, with process-wide
  callback routes removed on notifier drop. Freedesktop and portal listeners
  use private bus connections that close on teardown.
* Native clipboard, gamepad hardware, app-level hot reload and durable storage
  are intentionally shared. Session storage and cookie jars are private.
  Opening the same app data directory exposes the same SQLite data. A storage
  connection belongs to its host. In-memory sessions avoid the durable store.
* Mobile launchers set data-directory environment defaults at startup.
  Web builds install a panic reporter and use a dedicated browser worker
  realm per app. Hosting multiple JS preludes in one browser global is unsupported.

## Rust integration changes

Use `list.scenes_mut().upsert_json(id, json)` for a standalone display list.
The low-level standalone 3D pass accepts an explicit `&SceneStore`.
Use `engine.scenes_mut()` for an engine-backed host. Script textures use the
store's `set_scene_texture` and `remove_scene_texture` methods. The old free
functions could not identify the owning document. Canvas operations now use
`CanvasStore` and `PathStore`. The TypeScript API and numeric DOM ids are unchanged.

## Limits and verification

* Shutdown uses a 500 ms worker budget. A blocked native call can outlive it.
  Native fetch and media threads check weak owner tokens between reads. An
  in-progress DNS lookup, blocking read, dialog, font scan or decoder call may
  finish later. No JS context is sent to those threads. WebSocket shutdown
  interrupts the connected socket, including a pending server handshake.
* Worker and protocol channels remain unbounded. Per-tick delivery limits
  protect frame work but do not impose producer backpressure. Long-lived
  documents also retain their decoded URL image cache and explicitly staged
  textures until removal or teardown.
* Run `cargo test --workspace` from the engine directory. GPU tests require an
  available adapter. The repeated-window test exercises the headless driver,
  including actual renderer creation and pixel readback.
* Run `cargo run -p rendrix-runtime --example isolation` for a matched,
  optimized development-profile comparison. The harness warms five cycles,
  measures 50 single-thread lifetimes, then times four threads running ten
  cycles each. Creation includes bundle setup. Mutation timing includes one
  JS script call with 1,000 attribute writes and excludes layout and rendering.
  Rust allocation deltas exclude QuickJS's C heap, GPU and OS allocations.
  Concurrent timing includes instrumentation contention and thread startup.
