// Types for `rendrix-solid-adapter/jsx-runtime`, so a file can opt into the adapter's JSX
// with a per-file pragma under the CLI's pinned tsconfig:
//
//   /** @jsxImportSource rendrix-solid-adapter */
//
// The element type is an application-defined node and every attribute is accepted: the
// runtime maps host tags through `solid-js/h`, which decides property vs attribute. Solid's
// own JSX types live in `solid-js/jsx-runtime` and are not re-exported here (they describe
// the compiler's output, where every prop is a getter).
export namespace JSX {
  type Element = unknown;
  interface ElementChildrenAttribute {
    children: {};
  }
  type Child = unknown;
  interface IntrinsicAttributes {
    key?: string | number;
  }
  interface IntrinsicElements {
    [tag: string]: {
      children?: Child;
      [attr: string]: unknown;
    };
  }
}

export function jsx(type: unknown, props: Record<string, unknown> | null, key?: string | number): unknown;
export function jsxs(type: unknown, props: Record<string, unknown> | null, key?: string | number): unknown;
export function jsxDEV(type: unknown, props: Record<string, unknown> | null, key?: string | number): unknown;
export const Fragment: unique symbol;
