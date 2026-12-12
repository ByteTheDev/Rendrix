// Types for the adapter surface. Vue ships its own types (`vue` is a dependency of this
// package, pinned), so everything except the mount entry points is simply re-exported: the
// composition API, `h`, `defineComponent`, `ref`/`computed`/`watch`, and the component types.
export * from 'vue';
import type { App, Component } from 'vue';

/**
 * Create an app bound to Rendrix's DOM (the custom renderer's `createApp`, not
 * `@vue/runtime-dom`'s). `app.mount(container)` accepts an element or a selector.
 */
export declare function createApp(rootComponent: Component, rootProps?: Record<string, unknown> | null): App;

/** Mount `component` into `container`; returns an `unmount` closure. */
export declare function mount(component: Component, container: Element, props?: Record<string, unknown> | null): () => void;

export declare const render: (...args: unknown[]) => unknown;
export { h } from 'vue';
