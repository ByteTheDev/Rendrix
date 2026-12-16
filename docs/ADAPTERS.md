# Framework adapters

Rendrix ships a direct-DOM JSX runtime (`rendrix/jsx-runtime`) and, next to it, optional
packages that let a real UI framework drive the same DOM. None of them includes a browser:
`document.createElement`, attributes, events, CSS, layout and the GPU renderer are the engine's
own, and the framework talks to them through the small host surface each one exposes.

| Package | Framework (pinned) | Status | Example |
|---|---|---|---|
| `packages/react-adapter` | `react@19.3.1` + `react-reconciler@0.34.0` + `scheduler@0.28.0` | ✅ | [examples/react-contacts](../examples/react-contacts) |
| `packages/solid-adapter` | `solid-js@1.9.19` | ✅ | [examples/solid-contacts](../examples/solid-contacts) |
| `packages/vue-adapter` | `vue@3.5.24` | 🟡 experimental | [examples/vue-contacts](../examples/vue-contacts) |

The per-capability matrix (what each adapter covers and what it does not) is the
[Framework adapters section of COMPATIBILITY.md](COMPATIBILITY.md#framework-adapters); each
package's `README.md` carries the details, the pinned version and the known divergences.

## How each one hooks in

| Adapter | Mechanism | Where the host surface lives |
| --- | --- | --- |
| React | `react-reconciler` host config: create/append/insert/remove, text and attribute patching, per-element `addEventListener` | `packages/react-adapter/src/host.js` |
| Solid | No renderer at all — Solid patches DOM nodes directly; the adapter re-exports `solid-js` and supplies the few missing globals | `packages/solid-adapter/src/index.js`, `src/shim.js` |
| Vue | `createRenderer` custom renderer: `nodeOps` + `patchProp` over the real DOM | `packages/vue-adapter/src/index.js` |

Two of the three need a vendored copy of the framework's runtime, because their npm packages
ship CommonJS (React) or a bundler build that reads `process.env` (Vue). Those copies are
generated, git-ignored and asserted by `scripts/vendor.mjs` in the package; `npm test` (and the
`pretest` hook) regenerate them, and a version bump fails loudly instead of silently shipping a
different framework than the one the tests were written against.

## Proving one works

Every adapter's suite does two things against the real runtime (headless, no window):

1. A **fixture matrix** — mount, a click-driven update, a keyed list, an input, conditional
   teardown with cleanup, and unmount — written in the framework's own idioms, replayed through
   `rendrix run --headless --script`.
2. The **example app walk-through** — it builds `examples/<name>` with the type-check on, then
   replays that example's own `e2e.json` (async fetch, filter, detail, form validation, add and
   delete). If the example stops working, the adapter's suite fails.

```
cd packages/react-adapter && npm test        # or solid-adapter / vue-adapter
```

Tests skip themselves (with a reason) when no `rendrix-runtime` binary is available; build one
with `npm run runtime` at the repo root or point `RENDRIX_RUNTIME` at it. No CI job shells into
these packages yet, so the matrix is evidence from a recorded run, not a gated check.

Running an example by hand:

```
node packages/cli/bin/rendrix.mjs dev examples/react-contacts      # a window, hot reload
node packages/cli/bin/rendrix.mjs run examples/solid-contacts --headless \
  --script examples/solid-contacts/e2e.json --screenshot shot.png
```

## Writing JSX for an adapter

`rendrix build` pins `jsxImportSource` to `rendrix`, so plain `.tsx` compiles to the engine's
direct-DOM runtime. A file opts into an adapter's JSX runtime with a single leading comment:

```tsx
/** @jsxImportSource rendrix-react-adapter */
import { render, useState } from "rendrix-react-adapter";
```

The build resolves the import the transform synthesizes (`rendrix-react-adapter/jsx-runtime`)
like any written one, and the project's `tsconfig.json` should set the same
`jsxImportSource` so the type-check agrees with the build. `examples/react-contacts` is written
this way.

Solid's JSX without its compiler keeps `h`'s rule — a prop is dynamic only if it is a function —
so `examples/solid-contacts` uses `h` directly, which is what the adapter's README documents.

## Adding another framework

The bar is: a host surface over `document.createElement`/`insertBefore`/`setAttribute`/
`addEventListener`, a shim for any missing global, a vendored runtime if the package does not
ship usable ESM, one fixture matrix, and one example app with an `e2e.json`. Keep the engine
untouched unless the framework exposes a genuine DOM behaviour gap — in that case report the
missing behaviour to the engine owners rather than working around it in the adapter.
