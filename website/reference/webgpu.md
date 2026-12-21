# WebGPU

`navigator.gpu` is WebGPU over the native device that draws the window: `wgpu` on Vulkan, Metal, D3D12 or GL,
with no browser involved. A canvas drawn with it is composited with the rest of the page on the GPU,
without a copy through the CPU.

Status: **implemented, new in 0.6.7**. It runs on real hardware on Windows x64 (NVIDIA RTX 3060, Vulkan). Other
platforms are compiled and tested in CI only. The web target has no `navigator.gpu`.

```ts
const adapter = await navigator.gpu.requestAdapter();
if (!adapter) throw new Error("no usable GPU");
const device = await adapter.requestDevice();
const context = document.querySelector("canvas")!.getContext("webgpu")!;
context.configure({ device, format: navigator.gpu.getPreferredCanvasFormat() });
```

`rendrix init my-app --template webgpu` is a complete starting point; `examples/webgpu` has a triangle, GPU
particles and several canvases on one device. For TypeScript, add `rendrix/webgpu.d.ts` to `include`
(the template does), unless your project already has WebGPU types.

## What works

| Area | Status | Notes |
|---|---|---|
| Adapter, device, features, limits | ✅ | Features and limits have to be requested, and requests beyond the adapter are refused. Every `GPUDevice` of a session is a view of the session's one native device. |
| Buffers, `mapAsync`, `getMappedRange`, `mappedAtCreation` | ✅ | Mapping is asynchronous; nothing waits for the GPU. |
| Textures, views, samplers | ✅ | 1D, 2D, 3D, arrays, cubes, mip levels, multisampling. Compressed formats when the adapter has the feature. |
| Bind groups and layouts, `layout: "auto"` | ✅ | |
| WGSL modules, `getCompilationInfo()` | ✅ | Validated by naga. Lines and columns refer to your code. |
| Render and compute pipelines, constants, blending, depth and stencil | ✅ | |
| Render and compute passes, indirect draws, render bundles | ✅ | |
| Occlusion and timestamp queries | ✅ | Timestamps need the `timestamp-query` feature. |
| `queue.submit`, `writeBuffer`, `writeTexture`, `copyExternalImageToTexture`, `onSubmittedWorkDone` | ✅ | |
| Error scopes, `uncapturederror`, `GPUDevice.lost`, `destroy()` | ✅ | An uncaptured error that nobody handles is logged to the console. |
| Canvas: `configure`, `getCurrentTexture`, resizing, `alphaMode` | ✅ | `drawImage(canvas)` and `getImageData` read a WebGPU canvas. |

## Partial or unsupported

What is not supported throws or reports a validation error; nothing pretends to have worked.

| Feature | Behaviour |
|---|---|
| `importExternalTexture`, `texture_external` | Throws `NotSupportedError`. Draw the video to a canvas and use `copyExternalImageToTexture`. |
| `depthSlice` in colour attachments (rendering to 3D textures) | Validation error. |
| `setVertexBuffer(slot, null)` | Throws `NotSupportedError`. |
| `null` entries in `vertex.buffers` | Validation error. |
| Canvas `colorSpace` other than `"srgb"`, `toneMapping: "extended"` | `configure` throws `TypeError`. |
| `copyExternalImageToTexture` | Destination must be an 8-bit `rgba` or `bgra` format. Pixels pass through the CPU. |
| Reading an `rgba16float` canvas with `drawImage` or `getImageData` | Not supported. |
| `create*PipelineAsync` | Compiles on the calling thread, then resolves. |
| Limits above the defaults that you did not request | Not enforced: the device accepts what the adapter supports. Call `requestDevice` with what you need, so that it fails early on a smaller GPU. |
| Workers | `navigator.gpu` exists in the window's context only. |
| Web target, WebGL2 | No `navigator.gpu`. |

A shader that never ends blocks the GPU like in any application. The driver resets the device after its own
timeout, which is then reported as a lost device.

## Memory and lifetime

* `destroy()` frees a buffer or texture now. Objects you drop are freed after the next garbage
  collection; work already submitted finishes first.
* `rendrix.gfx.stats()` lists live objects by kind and the bytes buffers and textures hold.
* `rendrix.gfx.memoryBudget` (2 GiB by default) limits those bytes per session. An allocation beyond it
  fails with a `GPUOutOfMemoryError`.
* Closing a window frees everything its script created.

## Losing the device

After a driver update, a GPU reset or an unplugged GPU, Rendrix opens a new device, draws the page
again and resolves `device.lost` with reason `"unknown"`. WebGPU objects are gone at that point, as the standard
says: request a device again and rebuild. Canvas 2D contents are lost too, and the canvas
receives `contextlost` and `contextrestored`. Shaders applied with [`rendrix.gfx`](shaders.md) come back by themselves.

The recovery path is covered by a test that simulates the loss; it has not been exercised by a real driver
reset.

## Isolation

Handles are numbers that only mean something to the session that made them, and they are never
reused for another object: a stale handle is an error, not someone else's texture. Validation errors
reach the session that caused them. All windows share one process, so this is protection against mistakes,
not a sandbox; see [SAFETY.md](safety.md).
