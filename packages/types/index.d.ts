/** The `rendrix` module: application, window, clipboard and (permission-gated) filesystem APIs. */
export const version: string;
export function quit(): void;
export const window: {
  setTitle(title: string): void;
  close(): void;
  resize(width: number, height: number): void;
};
export const clipboard: { readText(): Promise<string>; writeText(text: string): Promise<void> };
export const fs: {
  readTextFile(path: string): Promise<string>;
  writeTextFile(path: string, data: string): Promise<void>;
  exists(path: string): Promise<boolean>;
  readDir(path: string): Promise<string[]>;
};
export interface RendrixFileFilter {
  name: string;
  extensions: string[];
}
export const dialog: {
  showOpenDialog(options?: { title?: string; filters?: RendrixFileFilter[]; multiple?: boolean; properties?: string[] }): Promise<string[] | null>;
  showSaveDialog(options?: { title?: string; defaultPath?: string; filters?: RendrixFileFilter[] }): Promise<string[] | null>;
};
export const shell: { openExternal(url: string): Promise<void> };
export const update: {
  check(feedUrl: string, version?: string): Promise<{ version: string; url: string; sha256: string } | null>;
  download(url: string, sha256: string): Promise<string>;
  install(path: string): Promise<void>;
};

/** System-wide keyboard shortcuts. Desktop only; needs `permissions.shortcuts`. */
export const globalShortcut: {
  /** e.g. `"CommandOrControl+Shift+K"`. Needs Control, Alt or Meta unless the key is a function key. */
  register(accelerator: string, callback: (accelerator: string) => void): Promise<void>;
  unregister(accelerator: string): Promise<void>;
  unregisterAll(): Promise<void>;
  isRegistered(accelerator: string): boolean;
};

export type RendrixTrayMenuItem =
  | { id: string; label: string; enabled?: boolean }
  /** Choosing it flips `checked`; the `select` event carries the new state. */
  | { type: "checkbox"; id: string; label: string; checked?: boolean; enabled?: boolean }
  /** Opens a submenu; menus nest at most 4 levels. */
  | { label: string; submenu: RendrixTrayMenuItem[]; id?: string; enabled?: boolean }
  | { type: "separator" };
export interface RendrixTrayOptions {
  tooltip?: string;
  /** A bundled asset path or a base64 `data:` URL. */
  icon?: string;
  menu?: RendrixTrayMenuItem[];
}
/** Emits `click`, and `select` (a `CustomEvent<{ id: string; checked?: boolean }>`) for menu items. */
export interface RendrixTray extends EventTarget {
  update(options: RendrixTrayOptions): Promise<void>;
  destroy(): void;
}
/** One tray icon per window. Desktop only (Linux needs a StatusNotifier host); needs `permissions.tray`. */
export const tray: { create(options?: RendrixTrayOptions): Promise<RendrixTray> };

declare const rendrix: { version: string; engine: "rendrix"; quit: typeof quit; window: typeof window; clipboard: typeof clipboard; fs: typeof fs; dialog: typeof dialog; shell: typeof shell; update: typeof update; globalShortcut: typeof globalShortcut; tray: typeof tray };
export default rendrix;

/* ------------------------------------------------------------------ */
/* 3D scenes (v1 subset). Primary API: RendrixScene on <canvas>;       */
/* aliases: Rendrix3D desc helpers + a minimal WebGL-subset context.   */
/* See engine/crates/rendrix-js/src/scene3d.rs for the desc schema.    */
/* ------------------------------------------------------------------ */

/** Camera block of a 3D scene description. */
export interface RendrixSceneCamera {
  fovY?: number;
  near?: number;
  far?: number;
  /** World-space eye position. */
  position?: [number, number, number];
  /** World-space look-at target. */
  lookAt?: [number, number, number];
}

/** Geometry block. `size`: box `[x,y,z]`|scalar, plane `[w,h]`|scalar, sphere radius. */
export interface RendrixSceneGeo {
  kind: "box" | "cube" | "plane" | "quad" | "sphere" | "ball" | "tris" | "triangles";
  size?: number | [number] | [number, number] | [number, number, number];
  /** Triangle soup: flat `[x,y,z,…]` (multiple of 9) with optional index triples. */
  verts?: number[];
  indices?: number[];
}

export interface RendrixSceneMaterial {
  /** `[r,g,b]`/`[r,g,b,a]` in 0-1 (or 0-255) or a CSS color string.
   * `a < 1` selects the GPU alpha-blended pipeline; opaque meshes render first. */
  color?: [number, number, number] | [number, number, number, number] | string;
  metal?: number;
  rough?: number;
  emissive?: number;
  /** Which faces the GPU pipeline culls. Defaults to `"none"` (double-sided). */
  cull?: "none" | "back" | "front";
  /** Id registered with `RendrixScene.setTexture`. Textures sample with primitive UVs. */
  textureId?: number;
}

export interface RendrixSceneTransform {
  pos?: [number, number, number];
  rotEulerDeg?: [number, number, number];
  scale?: number | [number, number, number];
}

export interface RendrixSceneMesh {
  geo: RendrixSceneGeo;
  material?: RendrixSceneMaterial;
  transform?: RendrixSceneTransform;
}

export interface RendrixSceneLight {
  /** `"dir"` (default), `"ambient"`, or `"point"`. */
  kind?: "dir" | "directional" | "ambient" | "point";
  /** Travel direction for directional lights. Alias: `direction`. */
  dir?: [number, number, number];
  direction?: [number, number, number];
  /** World-space position for point lights. Alias: `position`. */
  pos?: [number, number, number];
  position?: [number, number, number];
  color?: [number, number, number] | string;
  intensity?: number;
  /** Point-light falloff distance; 0 (default) means no attenuation. */
  range?: number;
}

/** Scene description shared with the GPU scene backend (forwards-compatible). */
export interface RendrixSceneDesc {
  camera?: RendrixSceneCamera;
  meshes?: RendrixSceneMesh[];
  lights?: RendrixSceneLight[];
  /** Transparent black by default; an opaque value wipes the canvas each upload. */
  background?: [number, number, number, number] | string;
}

export interface RendrixBoxOptions {
  size?: number | [number, number, number];
  color?: RendrixSceneMaterial["color"];
  pos?: [number, number, number];
  position?: [number, number, number];
  rot?: [number, number, number];
  rotEulerDeg?: [number, number, number];
  scale?: number | [number, number, number];
  emissive?: number;
}

export interface RendrixSceneHandle {
  readonly canvas: HTMLCanvasElement;
  readonly desc: RendrixSceneDesc;
  update(desc: RendrixSceneDesc): this;
  setCamera(cam: RendrixSceneCamera): this;
  addBox(opts?: RendrixBoxOptions): number;
  addPlane(opts?: RendrixBoxOptions): number;
  remove(): void;
}

export interface RendrixBoxSceneOptions {
  color?: [number, number, number] | [number, number, number, number];
  fovY?: number;
  camPos?: [number, number, number];
  size?: number | [number, number, number];
  angle?: [number, number, number];
}

declare global {
  /** Primary 3D API: desc-based scenes on `<canvas>` (and API-compatible `<rendrix-scene>` hosts). */
  const RendrixScene: {
    /** Stage an RGBA texture for a material's `textureId`. */
    setTexture(id: number, data: Uint8Array | Uint8ClampedArray | number[] | string, width: number, height: number): void;
    deleteTexture(id: number): void;
    createScene(target: HTMLCanvasElement | Element | string, desc?: RendrixSceneDesc): RendrixSceneHandle;
    getScene(target: HTMLCanvasElement | Element | string): RendrixSceneDesc | null;
  };
  /** Convenience desc builders over the primary RendrixScene API. */
  const Rendrix3D: {
    createBoxScene(opts?: RendrixBoxSceneOptions): RendrixSceneDesc;
  };
  /**
   * Minimal WebGL-subset context (v1) returned by `canvas.getContext('webgl'|'webgl2')`:
   * clearColor/clear/enable(DEPTH_TEST)/viewport, buffer upload for triangle soup,
   * drawArrays(TRIANGLES), plus stubs that warn-and-ignore everything else. The value
   * is structurally assignable to the DOM `WebGL2RenderingContext` type; only the
   * members below are implemented at runtime (documented subset).
   */
  interface RendrixWebGLContext {
    readonly canvas: HTMLCanvasElement | null;
    readonly drawingBufferWidth: number;
    readonly drawingBufferHeight: number;
    clearColor(r: number, g: number, b: number, a: number): void;
    clear(mask: number): void;
    enable(cap: number): void;
    disable(cap: number): void;
    viewport(x: number, y: number, w: number, h: number): void;
    createBuffer(): object;
    bindBuffer(target: number, buf: object | null): void;
    bufferData(target: number, data: ArrayBufferView | ArrayBuffer | number[], usage: number): void;
    drawArrays(mode: number, first: number, count: number): void;
    getParameter(p: number): unknown;
    getError(): number;
  }
  interface HTMLElementTagNameMap {
    "rendrix-scene": HTMLElement;
  }
}
