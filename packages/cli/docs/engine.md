# Engine internals

The Rust workspace lives in `engine/crates/`.

| Crate | Owns | Interface others rely on |
|---|---|---|
| `rendrix-css` | Parser, selectors, specificity, cascade, `var()`, media queries, keyframes, interpolation | `SelectorElement`, `ComputedStyle`, `compute_style` |
| `rendrix-dom` | Arena DOM, mutation records, queries, tolerant HTML parser and serializer, form state, dirty tracking, node GC | `Document` |
| `rendrix-layout` | Box tree and layout trait; persistent Taffy backend (flex, grid, block) | `LayoutNode`, `LayoutEngine`, `TextMeasurer` |
| `rendrix-gfx` | Display list, text shaping, glyph atlas, wgpu renderer, Canvas 2D, SVG, 3D scenes | `DisplayList`, `TextSystem`, `Renderer`, `Canvas` |
| `rendrix-core` | The `Engine`: style, box generation, layout, paint, hit testing, scrolling, text editing | `Engine::update`, `hit_test`, `display_list` |
| `rendrix-js` | `JsEngine` trait, QuickJS backend, module loader, DOM and Web API prelude, host operations, workers, source maps, accessibility tree | `JsEngine`, `Host`, `JsRuntime` |
| `rendrix-runtime` | Bundle loader, `Session`, window and headless drivers, inspector, benchmark | `Session`, `AppBundle` |
| `rendrix-web` | Experimental wasm target running in a browser Worker | `WebApp` |

## DOM

Nodes live in a Rust arena and are addressed by id. JavaScript objects are weak handles registered with a
`FinalizationRegistry`; wrappers of connected nodes are also held strongly so identity, custom properties
and listeners survive garbage collection. Detached subtrees with no live wrapper are swept about once a
second. Every mutation records what became dirty, which drives the incremental pipeline.

## CSS

Text is parsed into rules, rules are indexed, and for each element the cascade orders matches by origin,
importance, specificity and source order, resolves custom properties and produces a `ComputedStyle`. The
selector code works on a trait, not on the DOM type.

## Boxes and layout

Box generation applies the formatting rules: block, inline, flex and grid containers, anonymous boxes,
inline formatting contexts, whitespace collapsing, replaced elements, form controls and generated content.
Layout consumes boxes and computed styles, never DOM types. Taffy keeps its tree between frames, so
unchanged subtrees reuse cached results.

## Text

Shaping uses cosmic-text. A paragraph cache keyed by content and width serves both measurement during layout
and drawing during paint, so text is shaped once per change. Layout only sees the `TextMeasurer` trait.

## Display list and renderer

Paint emits items in paint order: rects, shadows, text, images, 3D scenes, and push/pop pairs for clips,
transforms, opacity, filters and layers. Rounded rects, borders, gradients and shadows are evaluated in the
shader. Ordinary frames use one pipeline and usually one draw call. Small images pack into a shared atlas.
Effects that must read pixels (`filter: blur()`, `backdrop-filter`, polygon clips, group opacity) render into
offscreen compositing layers, which are reused while their content is unchanged. Canvas 2D and WebGPU canvases are
textures on the renderer's device. See [Graphics](graphics.md).

## Replaceable parts

Only `quickjs.rs` names the QuickJS binding; another JavaScript engine implements the `JsEngine` trait and
routes `__native` to the host. Layout is behind `LayoutEngine`.

## Known limits

* A mutation on a page of about 9,000 nodes costs several milliseconds in layout.
* Floats are out of flow and text flows around them (line boxes shorten beside a float); tables and
  multi-column are grid-like approximations.
* Auto-inset absolute boxes use the containing block origin.
* Each window has its own document and JavaScript context. One process, no sandbox.
