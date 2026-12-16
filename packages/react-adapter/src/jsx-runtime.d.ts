// Types for `rendrix-react-adapter/jsx-runtime`, so a file can opt into the adapter's JSX
// with a per-file pragma under the CLI's pinned tsconfig:
//
//   /** @jsxImportSource rendrix-react-adapter */
//
// Props are checked loosely: the element type is the real React element shape (opaque here,
// since React's types live in `@types/react`), and every intrinsic attribute is accepted —
// the host config passes unknown attributes through to `setAttribute`.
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
