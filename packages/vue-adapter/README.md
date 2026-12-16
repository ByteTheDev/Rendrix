# rendrix-vue-adapter — experimental

Run [Vue 3](https://vuejs.org/) components on Rendrix's DOM. Vue's runtime is host-agnostic:
`createRenderer` takes the host operations and returns `createApp`/`render` backed by them.
This package supplies those operations over Rendrix's real DOM, so the real
`@vue/runtime-core` drives the tree and Vue's browser runtime (`@vue/runtime-dom`) is never
used.

**Status: experimental.** The surface below is covered by a headless matrix and a full
example app; it is not a compatibility promise for arbitrary Vue code.

```js
import { createApp, defineComponent, ref, h } from 'rendrix-vue-adapter';

const Counter = defineComponent({
  setup() {
    const n = ref(0);
    return () => h('button', { onClick: () => n.value++ }, 'n=' + n.value);
  },
});

const app = createApp(Counter);
app.mount(document.getElementById('root'));
// later: app.unmount()
```

## Target

| | |
| --- | --- |
| Framework | `vue@3.5.24` (exact pin; `package.json` here, plus the vendor script) |
| Runtime entry | `createRenderer` from `@vue/runtime-core`, bundled in the vendored build |
| Verified by | `packages/vue-adapter/test/adapter.test.mjs` (mount/patch/event/cleanup matrix in the real runtime) and `examples/vue-contacts` (a list/detail/form app replayed step by step) |

## What works

- Composition API: `ref`, `reactive`, `computed`, `watch` (with the per-run cleanup argument),
  `watchEffect`, `provide`/`inject`, `defineComponent` with `props`/`emits`/`setup`,
  `onMounted`/`onUnmounted`/`onUpdated`, `nextTick`.
- Render functions via `h` (see the template note below): keyed lists, components with props
  and events, slots, fragments, `key`, `ref`.
- Patching onto the real DOM: `class` (string/array/object), `style` (string/object/array,
  numeric `px`), `id`, attributes, boolean attributes (`disabled`, `checked`, `selected`, …),
  `innerHTML`/`textContent`, and `value` on form controls kept in sync with the property.
- Events: `onClick` and every other `onXxx` through `addEventListener` on the element, with the
  `Once`/`Capture`/`Passive` suffixes; handlers are swapped in place, so no listener leaks.
- Lifecycle teardown: unmounting removes nodes and runs `onUnmounted`, watcher cleanups and
  provide/inject scopes.

## What does not work

- **Templates / `template:` strings / SFCs.** The vendored build is runtime-only; Vue's
  template compiler is not included. Use render functions (`h`) — or compile ahead with your
  own toolchain and ship the resulting render function.
- **Built-in DOM-only components**: `Transition`/`TransitionGroup` depend on CSS transition
  events and Vue's DOM `v-show` directive details; `Teleport` targets need a real document
  body; `KeepAlive` is untested. None are covered by the matrix, so treat them as unverified.
- **Directives that assume the browser DOM** (`v-model` compiled form, `v-html` compiled
  flags, `v-show` via compiled templates) — the runtime counterparts exist, but there is no
  template compiler to emit them.
- **SVG.** `createElement` is `document.createElement`, so SVG tags become plain elements;
  real SVG rendering needs engine support.
- **SSR / hydration.** `createSSRApp` is re-exported from Vue but has no Rendrix host; only
  client mounting is supported here.
- **Suspense with async setup** is untested — the runtime supports it, but nothing in the
  matrix exercises the fallback timing.

## How it fits together

| File | Role |
| --- | --- |
| `src/index.js` | The host operations (`nodeOps` + `patchProp`), `createRenderer`, and `createApp`/`mount` |
| `src/shim.js` | Globals Vue touches that the Rendrix prelude omits (today: `SVGElement`) |
| `src/vendor/vue.js` | Generated ESM copy of `vue.runtime.esm-browser.prod.js` (git-ignored) |
| `scripts/vendor.mjs` | Regenerates the copy, asserting the pinned version and that it is self-contained |

`vue`'s package entry is the *bundler* build (`vue.runtime.esm-bundler.js`), which reads
`process.env.NODE_ENV`; Rendrix has no `process`, and the build pipeline resolves bare
specifiers at bundle time, so importing `vue` directly would ship those reads into the
runtime. The browser build is already plain ESM with the dev/prod switch folded in, so
`scripts/vendor.mjs` copies it and asserts (exact version, no `process.env`, no imports) that
the copy is still what the adapter was tested against. `npm test` regenerates it via `pretest`.

## Example

`examples/vue-contacts` is the end-to-end proof: a list/detail/form app with an async fetch of
a bundled asset, a filter, favourites in a `reactive(Set)`, a validated form, and a toast whose
timer is cleaned up by `watch`. Build and run it with the CLI:

```
bun install                                                   # workspace links + vue
node packages/vue-adapter/scripts/vendor.mjs                  # generate src/vendor/vue.js
mkdir -p .rendrix-shots                                # where the walk-through writes PNGs
node packages/cli/bin/rendrix.mjs run examples/vue-contacts --headless \
  --script examples/vue-contacts/e2e.json --screenshot .rendrix-shots/vue/final.png
```

(`rendrix dev examples/vue-contacts` opens the same app in a window.)
