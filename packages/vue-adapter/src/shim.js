// Rendrix DOM compatibility shims for Vue 3 (adapter-owned, not engine-owned).
//
// The Rendrix prelude exposes a small DOM subset, so a few globals Vue's runtime touches are
// missing. Each shim below is a no-op-compatible stub that lets the real `vue` runtime load
// unmodified; the engine itself is untouched (this file ships with the adapter, so a future
// prelude addition simply overrides the `??=` assignment).
//
// Verified surface (vue@3.5.24, `vue.runtime.esm-browser.prod.js`):
// - `SVGElement` is referenced by the DOM runtime's tag checks; Rendrix has no SVG DOM, so
//   the stub only satisfies the `instanceof` checks (always false). Real SVG rendering needs
//   engine support and is out of scope for this adapter.
// - `document.createElementNS` exists in the prelude and ignores the namespace, so the
//   renderer never needs it.
// - `queueMicrotask`, `Promise`, `MutationObserver` and `IntersectionObserver` already exist.

globalThis.SVGElement ??= class SVGElement {};
