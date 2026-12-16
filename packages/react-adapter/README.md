# rendrix-react-adapter

> **Status: experimental, verified end to end.** `node --test test/*.test.mjs` in this package runs a
> 16-step headless matrix on the real runtime — mount, Suspense fallback then resolve, a click-driven
> update, conditional unmount with effect/layout cleanup, a keyed list update and root unmount — plus
> the vendored-API and shim tests. It needs a built `rendrix-runtime`: run `npm run runtime` at the repo
> root, or point `RENDRIX_RUNTIME` at one. CI does not shell into this package, so the matrix is
> evidence from a recorded local run rather than a gated job.

Run [React](https://react.dev/) components on Rendrix's DOM. A `react-reconciler` host
config maps React's operations onto `document.createElement` / text / attribute patching —
there is **no `react-dom` and no second renderer**. The adapter is a thin, adapter-scoped
package over the real `react@19.3.1` + `react-reconciler@0.34.0` + `scheduler@0.28.0`
(declared in this package's own `package.json`; nothing else in the monorepo depends on
them).

```js
import { useState, render, h } from 'rendrix-react-adapter';

function Counter() {
  const [n, setN] = useState(0);
  return h('button', { onClick: () => setN(n + 1) }, `n=${n}`);
}
const unmount = render(h(Counter, null), document.getElementById('root'));
// ... later: unmount() removes everything and runs all cleanups.
```

## Props model with `h` (no compiler)

Without the JSX compiler there is one rule to remember: **props are plain values, compared
by identity on every render** — the exact opposite of the solid adapter, where a function
prop is a reactive accessor. Here a function prop is just a function:

```js
// static after first render: the child text only changes when the parent re-renders.
h('button', { onClick: () => setN(n + 1) }, `n=${n}`);
// dynamic attributes are plain values too — re-render to update them:
h('span', { className: on ? 'on' : 'off', style: { color: on ? 'red' : 'blue' } });
// conditional children are ternaries, lists are `array.map` (with `key`):
show ? h(Child, { n }) : h('i', null, 'hidden');
items.map(item => h('li', { key: item }, item));
```

`useState`/`useReducer`/`useMemo`/`useCallback`/`useRef`/`useContext`, `Suspense`/`lazy`,
`memo`/`forwardRef`, `createPortal`-free trees, and cleanup-returning effects all behave as
in the browser, because they run against the real DOM.

## Lifecycle

React has no `onMount`/`onCleanup` primitives; the adapter exports thin equivalents built
on effects (same semantics — mount-only setup, cleanup on unmount):

```js
import { onMount, onCleanup, useEffect, useLayoutEffect } from 'rendrix-react-adapter';

onMount(() => { const sub = subscribe(); return () => sub.unsubscribe(); });
onCleanup(() => console.log('unmounted'));
useLayoutEffect(() => { /* runs synchronously after DOM commit */ }, [dep]);
useEffect(() => { /* runs asynchronously via the scheduler */ return () => cleanup(dep); }, [dep]);
```

## Events

Event props (`onClick`, …) are attached with `addEventListener` **per element** (React's
root delegation is a `react-dom` concern and does not exist here). Three props are
normalized to the native event the element actually fires:

| prop | listens to |
| --- | --- |
| `onChange` on text-like `input` / `textarea` | `input` (per keystroke, React semantics) |
| `onChange` on checkbox / radio / file / `select` | `change` |
| `onFocus` / `onBlur` | `focusin` / `focusout` (these bubble; the handler still receives a `FocusEvent`) |
| anything else `onXxx` | the lowercased native event (`onClick` → `click`, `onDoubleClick` → `dblclick`) |

Non-function `onXxx` values are ignored (never set as attributes). Updates published from
inside a listener commit on the sync lane, so the DOM is current by the next task.

## Example

`examples/react-contacts` is the end-to-end proof a person can run: a list/detail/form app
with an async `fetch` of a bundled asset, a filter, a detail pane and a validated form that
adds and deletes contacts. It is written in TSX with the per-file pragma above, so it covers
the adapter's JSX path as well as the host config. The adapter's test suite builds it with the
type-check on and replays its `e2e.json` in the real runtime:

```
bun install
node packages/cli/bin/rendrix.mjs check examples/react-contacts     # type-check (TSX)
mkdir -p .rendrix-shots                       # where the walk-through writes its PNGs
node packages/cli/bin/rendrix.mjs run examples/react-contacts --headless \
  --script examples/react-contacts/e2e.json \
  --screenshot .rendrix-shots/react/final.png
```

(`rendrix dev examples/react-contacts` opens the same app in a window.)

## What the vendor step does

`react`, `react-reconciler` and `scheduler` ship **CommonJS only**, and the Rendrix build
pipeline bundles ES modules (a bare `require` / `module.exports` has no host in the
runtime). `scripts/vendor.mjs` therefore generates ESM ports of the three pinned
`cjs/*.production.js` builds into `src/vendor/` (asserted: exact versions, no
`process.env`, no stray `require(`). The ports are git-ignored and regenerated by
`npm test` (via `pretest`), by the test run itself (`ensureVendor()`), and on demand:

```
node scripts/vendor.mjs
```

`src/shim.js` documents the (currently empty) set of globals React needs beyond the
prelude — today there are none: the scheduler falls back to `setTimeout(..., 0)` when
`MessageChannel` is absent, and everything else it touches exists.

## Divergences and limits

- **Sync mount, async effects.** `render`/`unmount` commit synchronously (legacy
  `ReactDOM.render` semantics via `updateContainerSync` + `flushSync`), and event-handler
  updates flush on a microtask. Passive effects (`useEffect`, `onMount`/`onCleanup`) flush
  asynchronously through the vendored scheduler — headless tests observe them after
  `wait`/`settle` steps. Programmatic updates outside events use the default (concurrent)
  lane; wrap them in the exported `flushSync` for deterministic commits (the fixture does
  this for its `setX` helpers).
- **Suspense timing.** Falling back and resolving work, including `hideInstance` /
  `unhideInstance` around Offscreen. React keeps a fresh fallback on screen for a short
  throttle window before committing fast-resolving content; the test's first `wait` covers
  it (~300 ms here).
- **Controlled inputs are semi-controlled.** `value`/`checked`/`selected` set the property
  and mirror the attribute, and `onChange` is normalized (table above), but React's
  value-restoration (clobbering user edits when the prop is unchanged) is not implemented.
- **No SSR / hydration.** `createContainer` is created fresh per `render`; hydration and
  `renderToString` entry points have no Rendrix host and are not exposed.
- **TSX needs a per-file pragma.** `buildApp` pins `jsxImportSource` to `rendrix` (the engine's
  direct-DOM runtime); a `.tsx`/`.jsx` file opts into this adapter's runtime with one line:
  `/** @jsxImportSource rendrix-react-adapter */`, and the build resolves the synthesized
  `<pkg>/jsx-runtime` import like any other (§ build pipeline). The project-level
  `jsxImportSource` in `tsconfig.json` is what the type-check reads, so set it to match.
  Without the pragma, `.tsx` compiles to the engine runtime and never reaches React.
- **No SVG namespace.** Elements are built with `document.createElement`; SVG tags become
  plain unknown elements. Real SVG rendering needs engine support and is out of scope.
- **React 19 rules apply.** String refs are removed (use callback refs / `useRef`); error
  boundaries, `useId`, transitions and `useSyncExternalStore` behave as in React 19.
  View Transitions and `Activity` have no host and are out of scope.
- **Pinned versions.** Verified against `react@19.3.1` + `react-reconciler@0.34.0` +
  `scheduler@0.28.0` (exact pins). Newer 19.x releases should work if they keep the same
  host surface; the vendor script fails loudly if the CJS shape it ports ever changes.
