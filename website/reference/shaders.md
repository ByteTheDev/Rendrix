# Shaders on elements

`rendrix.gfx` draws any element through a WGSL function of yours, and runs compute shaders without the
WebGPU ceremony. New in 0.6.7. Native targets only: in the web target `gfx.supported` is `false` and the other
members throw.

```ts
import { gfx } from "rendrix";

const wave = gfx.createShader({
  uniforms: { amount: 0.5, tint: "#38bdf8" },
  code: `
    fn effect(in: EffectInput) -> vec4f {
      let uv = in.uv + vec2f(sin(in.uv.y * 20.0 + in.time) * 0.02 * u.amount, 0.0);
      return sampleContent(uv) * u.tint;
    }`,
});
const applied = wave.apply(document.querySelector(".card")!);
applied.set({ uniforms: { amount: 1 } });
applied.dispose(); // the card is drawn normally again
```

The element stays an element: it is laid out, focused, clicked and read by assistive technology as before. Only
its pixels change. `rendrix init my-app --template shader-playground` gives you an editor with live errors.

## What the function sees

| Name | Meaning |
|---|---|
| `in.uv` | Position in the border box, 0 to 1. Outside that range on the margin. |
| `in.position`, `in.size` | The same position, and the box, in CSS pixels. |
| `in.time` | Seconds since the shader was applied. |
| `in.scale` | Device pixels per CSS pixel. |
| `sampleContent(uv)` | The element with its children, as it would have been drawn. |
| `u.<name>` | Your uniforms. |
| `<name>`, `linearSampler` | Your textures (`texture_2d<f32>`) and a filtering sampler. |

Colours are **premultiplied** sRGB, in and out: return `vec4f(rgb * a, a)`. The result is clipped to the
rounded border box plus `margin`, and `opacity`, `filter`, `mask` and `mix-blend-mode` then apply to it.

The function has access to its element's pixels, its uniforms and its textures. Any other binding is a
compile error, so a shader cannot read the rest of the page or another window.

## Uniforms and textures

The defaults decide the types: a number is `f32`; 2, 3, 4 or 16 numbers are `vec2f`, `vec3f`, `vec4f` or
`mat4x4f`; a CSS colour string is `vec4f`. Layout and padding are handled for you. `set()` checks names and sizes.

Textures are named in `textures` and given to `apply` or `set` as a canvas, `ImageBitmap`, `ImageData`, loaded
`<img>` or a `GPUTexture`. All but the last are copied at that moment; call `set({ textures })` again after drawing
on the canvas. A `GPUTexture` is used directly, so what WebGPU renders into it shows without a copy. At
most 8 textures and 4096 bytes of uniforms per shader.

## Errors

`shader.ready` rejects with a `ShaderError`, and the console shows it:

```text
shader 'wave' does not compile
  3:16 no definition in scope for identifier: `nope`
    |   return vec4f(nope, a, a, a);
    |                ^
```

`error.messages` has `line`, `column` and `message`. An element whose shader does not compile is drawn normally.

## Animation and cost

A shader that reads `in.time` redraws its window on every frame while its element is on the page; `animate:
false` stops that, and then only changes to the element, uniforms or textures draw. The element needs
an offscreen texture of its size and one extra pass per frame.

## Compute

```ts
const double = gfx.createCompute({
  code: `
    @group(0) @binding(0) var<storage, read_write> data: array<f32>;
    @group(0) @binding(1) var<uniform> factor: vec4f;
    @compute @workgroup_size(64) fn main(@builtin(global_invocation_id) id: vec3u) {
      if (id.x < arrayLength(&data)) { data[id.x] *= factor.x; }
    }`,
});
const [result] = await double.run(Math.ceil(values.length / 64), [values, { uniform: new Float32Array([2, 0, 0, 0]) }]);
```

`run` uploads the arrays to bindings 0, 1, … of group 0, dispatches, and resolves with new arrays holding the
storage buffers afterwards. The shader has to use every binding it is given. Buffers are pooled between runs; for work
that stays on the GPU, use [WebGPU](webgpu.md) directly.

## Ownership

An effect belongs to its element: it is freed with `dispose()`, when another shader is applied to the
element, or with the element itself. `shader.dispose()` removes the shader from all of its elements. After a lost
device, shaders are compiled and applied again with their current uniforms and textures.

## Limits

* Content that overflows the border box is clipped, except on `margin`.
* The part of an element outside the window is transparent to `sampleContent`.
* On `<body>`, the page background is not part of the content: it belongs to the root.
* One effect per element. Nest elements to chain shaders.
