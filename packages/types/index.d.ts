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

/** A uniform value: `f32`, `vec2f`, `vec3f`, `vec4f`, `mat4x4f` (column by column), or a CSS colour as a `vec4f`. */
export type RendrixUniform = number | string | readonly number[] | Float32Array;
/** Anything with pixels. A `GPUTexture` must be a filterable, single-sampled 2D texture with TEXTURE_BINDING usage. */
export type RendrixShaderTexture = HTMLCanvasElement | OffscreenCanvas | ImageBitmap | ImageData | HTMLImageElement | { readonly width: number; readonly height: number; createView(): unknown };
/** Why a shader does not compile, located in the code you passed. */
export interface RendrixShaderError extends Error {
  readonly name: "ShaderError";
  /** Line and column count from 1; 0 when the problem has no place in your code. */
  readonly messages: ReadonlyArray<{ readonly type: "error"; readonly message: string; readonly line: number; readonly column: number }>;
}
export interface RendrixShaderOptions<U extends Record<string, RendrixUniform>, T extends string> {
  /** Uniforms to change; the others keep the defaults given to `createShader`. */
  uniforms?: { [K in keyof U]?: RendrixUniform };
  textures?: { [K in T]?: RendrixShaderTexture | null };
  /** Redraw every frame. Defaults to whether the code reads `in.time`. */
  animate?: boolean;
  /** CSS pixels around the border box that the shader may also draw on. Default 0. */
  margin?: number;
}
/** One element drawn through a shader. */
export interface RendrixShaderEffect<U extends Record<string, RendrixUniform>, T extends string> {
  readonly shader: RendrixShader<U, T>;
  readonly element: Element;
  set(options: Pick<RendrixShaderOptions<U, T>, "uniforms" | "textures">): this;
  /** Draw the element normally again and free what the effect holds. */
  dispose(): void;
}
export interface RendrixShader<U extends Record<string, RendrixUniform> = {}, T extends string = never> {
  readonly label: string;
  /** Rejects with a {@link RendrixShaderError}, which is also logged. */
  readonly ready: Promise<RendrixShader<U, T>>;
  /** Draw `element` and its content through the shader, replacing any effect it had. */
  apply(element: Element, options?: RendrixShaderOptions<U, T>): RendrixShaderEffect<U, T>;
  /** Remove the shader from every element and free it. */
  dispose(): void;
}
export type RendrixComputeData = Float32Array | Int32Array | Uint32Array;
export interface RendrixCompute {
  readonly label: string;
  readonly ready: Promise<RendrixCompute>;
  /**
   * Bind `buffers` to group 0 in order, dispatch, and resolve with the storage buffers afterwards.
   * `{ uniform }` binds a uniform buffer, which is not returned.
   */
  run<T extends RendrixComputeData>(workgroups: number | readonly [number, number?, number?], buffers?: ReadonlyArray<T | { uniform: RendrixComputeData }>): Promise<T[]>;
  dispose(): void;
}
export interface RendrixGraphicsStats {
  /** Buffers and textures created through WebGPU and `gfx`, in bytes. */
  memory: { bytes: number; budget: number };
  /** Live objects by kind. */
  resources: Record<string, number>;
  /** Totals since the session started. */
  webgpu: { submits: number; renderPasses: number; computePasses: number; draws: number; dispatches: number; pipelines: number; errors: number };
  canvas2d: { primitives: number; draws: number; passes: number; submits: number; readbacks: number; textureBytes: number; accelerated: number };
  canvases: Array<{ node: number; width: number; height: number; backend: "cpu" | "gpu" | "webgpu" }>;
  /** The most recent GPU errors. */
  errors: string[];
}
/** Shader effects on elements, compute, and GPU statistics. See docs/SHADERS.md. */
export const gfx: {
  /** Whether a GPU is attached. Always false in the web target, where the functions below throw. */
  readonly supported: boolean;
  readonly adapter: { readonly vendor: string; readonly description: string; readonly backend: string; readonly type: string; readonly driver: string } | null;
  /** Compile `fn effect(in: EffectInput) -> vec4f`; `uniforms` gives names, types and defaults. */
  createShader<U extends Record<string, RendrixUniform> = {}, T extends string = never>(descriptor: {
    code: string;
    uniforms?: U;
    textures?: readonly T[] | Record<T, RendrixShaderTexture | null>;
    animate?: boolean;
    label?: string;
  }): RendrixShader<U, T>;
  createCompute(descriptor: { code: string; entryPoint?: string; constants?: Record<string, number>; label?: string }): RendrixCompute;
  stats(): RendrixGraphicsStats;
  /** Bytes WebGPU and `gfx` may hold in this session; more fails with an out-of-memory error. */
  memoryBudget: number;
};

declare const rendrix: { version: string; engine: "rendrix"; quit: typeof quit; window: typeof window; clipboard: typeof clipboard; fs: typeof fs; dialog: typeof dialog; shell: typeof shell; update: typeof update; globalShortcut: typeof globalShortcut; tray: typeof tray; gfx: typeof gfx };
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
