# Graphics architecture

How a frame is drawn, who owns GPU memory, and what is reused between frames. The APIs built on this are
documented in [WEBGPU.md](webgpu.md) and [SHADERS.md](shaders.md); measurements are in
[PERFORMANCE_AUDIT.md](https://github.com/ByteTheDev/Rendrix/blob/main/docs/PERFORMANCE_AUDIT.md).

## One session, one device

A window's `Session` and its `Renderer` share one `GpuContext` (instance, adapter, device, queue). The page, Canvas
2D, WebGPU, 3D scenes and shader effects all use that device, so one can sample what another drew
without a transfer. Two windows share nothing on the GPU.

```text
DOM + CSS ─▶ display list ─┐
Canvas 2D ─▶ recorder ─────┤                       ┌▶ layers ─▶ blur / effect ─┐
WebGPU ────▶ canvas texture┼─▶ Renderer::render ───┤                           ├─▶ window
RendrixScene ▶ 3D pass ────┘                       └▶ flat content ────────────┘
```

Order within a frame: script runs and queues Canvas 2D and WebGPU work; layout and paint produce the display
list; the canvas recorder submits; the renderer draws.

## Canvas 2D

JavaScript does not cross into Rust for each call. Drawing calls append to a command buffer that is handed over once
per task, or when something needs the result (`getImageData`, `toDataURL`, `drawImage` of the canvas, `measureText`
does not).

A canvas of at least 128×128 pixels is drawn by the GPU backend (`canvas_gpu.rs`): one premultiplied
texture per canvas, which the renderer samples directly. Fills become spans of coverage computed on the CPU by the
same code as the software rasterizer and shaded on the GPU, so gradients, blending and
compositing run there and the two backends agree within rounding. Consecutive draws with the same blend state and
textures are one draw call. Glyphs come from an atlas, and images from a 128 MB least-recently-used cache.

The software backend remains for small canvases, for sessions without a GPU and for WebGL2. `getImageData` on a GPU
canvas waits for the GPU; no other call does. `rendrix.gfx.stats().canvases` tells which backend each canvas has.

Limits: edges are not antialiased, as before; translucent `putImageData`/`getImageData` round trips go through premultiplied
8-bit values and may differ by rounding; compositing operators touch only the covered pixels; `filter` and
patterns are not supported.

## Compositor

Content that only paints goes straight to the window in one pass. An offscreen layer exists where one is needed:
group opacity, `filter`, `backdrop-filter`, blend modes, masks, polygon clips and shader effects.

* **Layer cache.** A layer drawn twice with the same content is kept, and further frames composite the kept
  texture. Changing its opacity or moving it by whole pixels does not draw its content again. The cache holds 64 MB and
  drops what a frame did not use. Content that changes every frame is never stored. A fractional move or a scale
  draws the layer again, so text stays sharp.
* **Damage tracking.** On pages without layers or 3D, frames that change little are drawn into a texture the renderer
  owns, only where the display list differs, and that texture is copied to the window. The contents of
  swapchain images are never relied on. It starts after three small changes in a row, and a resize or a change
  over 40 % of the window draws everything. It is off for transparent windows and WebGL2.
* **Targets** are pooled, and each layer is cleared and drawn in a single pass.

`opacity` and `transform` animations still run on the CPU timeline and produce a display list per frame; the
layer cache is what makes such a frame cheap on the GPU.

## Resources and isolation

| Resource | Owner | Freed |
|---|---|---|
| WebGPU objects, shaders, effect textures | Handle table in the session's `Host` | `destroy`/`dispose`, garbage collection, session end |
| Canvas textures, recorder, glyph and image cache | `CanvasStore` in the session's `Engine` | With the canvas node or the session |
| Atlases, layer targets, layer cache | `Renderer` | Pools are bounded; with the window |

Handles pack a slot and a generation: a handle whose slot was reused is rejected. Each table belongs to a session,
so a handle from another window finds nothing. Buffers and textures created through WebGPU and `gfx`
count towards `gfx.memoryBudget`. Errors raised by one session's calls are collected in that session.
wgpu keeps a resource alive until submitted work that uses it is done.

## Losing the device

`DeviceHealth` records a loss from wgpu's callback. Before the next frame the driver opens a new device, builds a renderer,
queues all images again, replaces canvas textures, reports the loss to script and re-applies shader effects.

## Looking at it

The DevTools panel has a graphics section, and the protocol has `Rendrix.getGraphics`
(see [headless](https://github.com/ByteTheDev/Rendrix/blob/main/packages/cli/docs/headless.md)): adapter, live resources, memory, backend of each canvas, recent GPU errors, and
for the last frame draw calls, passes, layers and how many came from the cache, redrawn pixels, CPU time and GPU time. GPU
time needs timestamp queries and arrives a few frames late. None of this is measured unless DevTools ask.

`rendrix-runtime bench graphics` runs the graphics benchmarks; `RENDRIX_BENCH=text` limits them to the scenarios
whose names contain that text.

## Platforms

| Platform | State |
|---|---|
| Windows x64, NVIDIA RTX 3060, Vulkan | Tests, examples and benchmarks run on hardware |
| Other GPUs on Windows, macOS, Linux | Not run on hardware. CI builds and tests them; GPU tests skip without an adapter |
| Android, iOS | Not run on a device; CI only compiles them |
| Web target | Compile-checked. Canvas 2D is drawn in software; no `navigator.gpu` or `gfx` |

Without timestamp queries, GPU time is reported as `null`. Without a GPU, headless sessions still run script, layout and
Canvas 2D, and `requestAdapter()` resolves with `null`.
