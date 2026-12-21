/** The `rendrix` module: native platform, desktop, system, fs, database, networking and security APIs. */
export const version: string;
export function quit(): void;

export interface RendrixWindowState {
  width: number;
  height: number;
  x?: number;
  y?: number;
  maximized?: boolean;
  minimized?: boolean;
  fullscreen?: boolean;
}

export const window: {
  setTitle(title: string): void;
  close(): void;
  resize(width: number, height: number): void;
  open(url?: string, target?: string, features?: string): Window | null;
  setMinSize(width: number, height: number): void;
  setMaxSize(width: number, height: number): void;
  setPosition(x: number, y: number): void;
  setAlwaysOnTop(on: boolean): void;
  setDecorations(on: boolean): void;
  setResizable(on: boolean): void;
  setClickThrough(on: boolean): void;
  setTransparent(on: boolean): void;
  setFullscreen(on: boolean): void;
  minimize(): void;
  maximize(): void;
  unmaximize(): void;
  focus(): void;
  center(): void;
  setTaskbarProgress(state: "none" | "indeterminate" | "normal" | "error" | "paused", value?: number): void;
  setBadge(text: string): void;
  saveState(): RendrixWindowState;
  restoreState(): RendrixWindowState | null;
};

export const clipboard: {
  readText(): Promise<string>;
  writeText(text: string): Promise<void>;
};

export const store: {
  readonly quota: number;
  usage(): { bytes: number; quota: number };
};

export interface RendrixFileStat {
  size: number;
  isFile: boolean;
  isDirectory: boolean;
  isSymlink: boolean;
  readonly: boolean;
  mode: number;
  mtimeMs: number | null;
  atimeMs: number | null;
  ctimeMs: number | null;
}

export interface RendrixWalkEntry {
  path: string;
  isFile: boolean;
  isDirectory: boolean;
  isSymlink: boolean;
  size: number;
}

export interface RendrixArchiveEntry {
  name: string;
  size: number;
  compressedSize?: number;
  method?: number;
  type?: "file" | "dir";
}

export interface RendrixWatchEvent {
  id: number;
  event: "create" | "modify" | "remove";
  path: string;
}

export interface RendrixFileLock {
  id: number;
  unlock(): Promise<boolean>;
}

export interface RendrixMmap {
  readonly size: number;
  read(offset?: number, len?: number): Uint8Array;
  close(): boolean;
}

export interface RendrixFileStream {
  readonly id: number;
  read(len?: number, offset?: number): { bytesRead: number; eof: boolean; data: Uint8Array };
  write(data: Uint8Array | ArrayBuffer | string): number;
  close(): boolean;
}

export const fs: {
  readTextFile(path: string): Promise<string>;
  writeTextFile(path: string, data: string): Promise<void>;
  exists(path: string): Promise<boolean>;
  readDir(path: string): Promise<string[]>;
  readFile(path: string): Promise<Uint8Array>;
  writeFile(path: string, data: Uint8Array | ArrayBuffer | string): Promise<void>;
  writeFileAtomic(path: string, data: Uint8Array | ArrayBuffer | string): Promise<void>;
  appendFile(path: string, data: Uint8Array | ArrayBuffer | string): Promise<void>;
  stat(path: string): Promise<RendrixFileStat>;
  lstat(path: string): Promise<RendrixFileStat>;
  mkdir(path: string, opts?: { recursive?: boolean }): Promise<void>;
  remove(path: string, opts?: { recursive?: boolean }): Promise<void>;
  rename(from: string, to: string): Promise<void>;
  copyFile(from: string, to: string): Promise<number>;
  chmod(path: string, mode: number): Promise<void>;
  mkdtemp(base?: string, prefix?: string): Promise<string>;
  createTempFile(base?: string, prefix?: string, ext?: string): Promise<string>;
  cleanupTemp(): Promise<number>;
  checksum(path: string, alg?: "sha-256" | "sha-384" | "sha-512" | "sha-1" | "crc32"): Promise<string>;
  dirSize(path: string): Promise<{ bytes: number; files: number }>;
  walkDir(path: string, opts?: { maxDepth?: number }): Promise<RendrixWalkEntry[]>;
  trash(path: string): Promise<string>;
  gzip(src: string, dst: string): Promise<number>;
  gunzip(src: string, dst: string): Promise<number>;
  zipCreate(src: string, dst: string): Promise<number>;
  zipList(path: string): Promise<RendrixArchiveEntry[]>;
  zipExtract(src: string, dst: string): Promise<RendrixArchiveEntry[]>;
  tarCreate(src: string, dst: string, opts?: { gzip?: boolean }): Promise<number>;
  tarList(path: string, opts?: { gzip?: boolean }): Promise<RendrixArchiveEntry[]>;
  tarExtract(src: string, dst: string, opts?: { gzip?: boolean }): Promise<RendrixArchiveEntry[]>;
  lock(path: string, opts?: { exclusive?: boolean }): Promise<RendrixFileLock>;
  openMmap(path: string): Promise<RendrixMmap>;
  openStream(path: string, mode?: "r" | "w" | "a"): Promise<RendrixFileStream>;
  watch(path: string, opts: { recursive?: boolean; intervalMs?: number }, cb: (ev: RendrixWatchEvent) => void): { id: number; close(): boolean };
  watch(path: string, cb: (ev: RendrixWatchEvent) => void): { id: number; close(): boolean };
  cancel(opId: number): boolean;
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

export interface RendrixSysInfo {
  platform: string;
  arch: string;
  family: string;
  kernelVersion: string | null;
  hostname: string | null;
  homeDir: string | null;
  tempDir: string;
  pid: number;
  endianness: "LE" | "BE";
  uptimeSeconds: number | null;
  theme: "dark" | "light" | "unknown";
  nowMs: number;
}
export interface RendrixCpuInfo {
  cores: number;
  model: string | null;
  frequencyMHz: number | null;
  loadAverage: number[] | null;
  utilizationPercent: number | null;
}
export interface RendrixMemoryInfo {
  totalBytes: number | null;
  freeBytes: number | null;
  availableBytes: number | null;
  usedBytes: number | null;
  swapTotalBytes: number | null;
  swapFreeBytes: number | null;
  processRssBytes: number | null;
}
export interface RendrixBatteryInfo {
  present: boolean;
  percent: number | null;
  charging: boolean | null;
  status: string;
}
export interface RendrixNetworkInfo {
  online: boolean;
  interfaces: Array<{ name: string; state: string; loopback: boolean; rxBytes: number; txBytes: number }>;
}
export interface RendrixMonitorInfo {
  name: string | null;
  width: number;
  height: number;
  scaleFactor: number;
  refreshRateMillihertz: number | null;
  x: number;
  y: number;
  primary: boolean;
}
export const sys: {
  info(): RendrixSysInfo;
  cpu(): RendrixCpuInfo;
  memory(): RendrixMemoryInfo;
  battery(): RendrixBatteryInfo;
  network(): RendrixNetworkInfo;
  uptime(): number;
  theme(): "dark" | "light" | "unknown";
  monitors(): RendrixMonitorInfo[];
  idleTimeMs(): number | null;
  setKeepAwake(on: boolean): boolean;
  disk(path: string): { filesystem: string; totalBytes: number; usedBytes: number; availableBytes: number; mountPoint: string };
};

/** Environment variable access (gated by `permissions.env_read` / `permissions.env_write`). */
export const env: {
  get(key: string): string | null;
  set(key: string, value: string): void;
  delete(key: string): void;
  list(): Record<string, string>;
};

export interface RendrixChildProcess extends EventTarget {
  readonly id: number;
  readonly pid: number;
  writeStdin(data: string): void;
  kill(): boolean;
}
/** Native process spawning without a shell (gated by `permissions.process` and optional `process_allowlist`). */
export const process: {
  spawn(program: string, args?: string[], opts?: { cwd?: string; env?: Record<string, string> }): RendrixChildProcess;
  list(): Array<{ id: number; pid: number; program: string; exited: boolean; exitCode: number | null }>;
};

export const ipc: {
  listen(name: string, onMessage: (msg: string) => void): { id: number; path: string; close(): boolean };
  connect(name: string, onMessage?: (msg: string) => void): { id: number; send(msg: string): void; close(): boolean };
};

export const app: {
  requestSingleInstanceLock(id?: string): boolean;
  getStartupEnabled(): boolean;
  setStartupEnabled(on: boolean): boolean;
  pollDeepLinks(): string[];
  registerProtocol(scheme: string): string;
  registerFileAssociation(mime: string): string;
  relaunch(): void;
  onBeforeQuit(cb: (ev: { preventDefault(): void }) => boolean | void): void;
};

export interface RendrixSqlMigration {
  version: number;
  name?: string;
  sql: string;
}
export interface RendrixSqlStatement {
  readonly id: number;
  run(params?: unknown[] | Record<string, unknown>): Promise<{ changes: number; lastInsertRowId: number; rows: number }>;
  get<T = Record<string, unknown>>(params?: unknown[] | Record<string, unknown>): Promise<T | null>;
  all<T = Record<string, unknown>>(params?: unknown[] | Record<string, unknown>): Promise<T[]>;
  finalize(): void;
}
export interface RendrixDbConnection {
  readonly id: number;
  readonly path: string;
  run(sql: string, params?: unknown[] | Record<string, unknown>): Promise<{ changes: number; lastInsertRowId: number; rows: number }>;
  get<T = Record<string, unknown>>(sql: string, params?: unknown[] | Record<string, unknown>): Promise<T | null>;
  all<T = Record<string, unknown>>(sql: string, params?: unknown[] | Record<string, unknown>): Promise<T[]>;
  exec(sql: string): Promise<{ ok: boolean }>;
  prepare(sql: string): Promise<RendrixSqlStatement>;
  transaction<T>(fn: (conn: RendrixDbConnection) => Promise<T>): Promise<T>;
  migrate(migrations: RendrixSqlMigration[]): Promise<{ applied: Array<{ version: number; name: string }> }>;
  backup(destPath: string): Promise<{ path: string }>;
  cancel(): boolean;
  close(): boolean;
}
/** Async background SQLite API (`:memory:` allowed; filesystem paths need `permissions.db` + fs permissions). */
export const db: {
  open(path?: string): Promise<RendrixDbConnection>;
  list(): Array<{ id: number; path: string }>;
  stats(): { queryCount: number; errorCount: number; totalMs: number; avgMs: number; maxMs: number; recent: unknown[] };
};

export const kv: {
  get(key: string): string | null;
  set(key: string, value: string): void;
  delete(key: string): void;
  keys(prefix?: string): string[];
  getJSON<T = unknown>(key: string): T | null;
  setJSON(key: string, value: unknown): void;
  encrypt(passphrase: string, plaintext: string): string;
  decrypt(passphrase: string, sealed: string): string;
};

export const preferences: {
  get<T = unknown>(key: string, fallback?: T): T | null;
  set(key: string, value: unknown): void;
  delete(key: string): void;
  all(): Record<string, unknown>;
};

/** OS keychain integration (gated by `permissions.keychain`). */
export const credentials: {
  set(service: string, account: string, secret: string): Promise<void>;
  get(service: string, account: string): Promise<string | null>;
  delete(service: string, account: string): Promise<boolean>;
};

export interface RendrixTcpSocket extends EventTarget {
  readonly id: number;
  readonly remoteAddress: string;
  write(data: Uint8Array | ArrayBuffer | string): void;
  close(): boolean;
}
export interface RendrixServerHandle {
  readonly id: number;
  readonly address: string;
  readonly port: number;
  close(): boolean;
}
export interface RendrixHttpRequest {
  method: string;
  path: string;
  peer: string;
  headers: Array<[string, string]>;
  body: Uint8Array;
}
export interface RendrixHttpResponse {
  status?: number;
  statusText?: string;
  headers?: Record<string, string>;
  body?: Uint8Array | ArrayBuffer | string;
}
export const net: {
  lookup(host: string, port?: number): Promise<{ addresses: string[] }>;
  connect(opts: { host: string; port: number; timeoutMs?: number }): RendrixTcpSocket;
  createServer(opts: { host?: string; port?: number }, onConnection: (ev: { connId: number; peer: string }) => void): RendrixServerHandle;
  createUdpSocket(opts?: { host?: string; port?: number }): RendrixServerHandle & EventTarget & {
    send(data: Uint8Array | ArrayBuffer | string, host: string, port: number): number;
  };
  download(url: string, dest: string, opts?: { signal?: AbortSignal; onProgress?: (ev: { loaded: number; total: number | null }) => void }): Promise<{ path: string; bytes: number; status: number }> & { cancel(): boolean };
  setCache(enabled: boolean, maxEntries?: number): void;
  clearCache(): void;
  setProxy(url: string): void;
  setTimeout(ms: number): void;
  intercept(fn: (req: unknown) => unknown): () => void;
  stats(): { requests: number; bytesRx: number; bytesTx: number; errors: number; cacheHits: number; recent: unknown[] };
};
export const http: {
  createServer(handler: (req: RendrixHttpRequest) => RendrixHttpResponse | Promise<RendrixHttpResponse>, opts?: { host?: string; port?: number }): RendrixServerHandle;
};
export const ws: {
  createServer(opts: { host?: string; port?: number }, onEvent: (ev: { event: string; connId: number; data?: string; isText?: boolean; path?: string; peer?: string }) => void): RendrixServerHandle;
};

/** Experimental mobile hardware capability bridge (reports unsupported truthfully on desktop). */
export const mobile: {
  capabilities(): { platform: string; experimental: boolean; capabilities: Record<string, boolean> };
  safeArea(): { top: number; right: number; bottom: number; left: number };
  keyboardHeight(): number;
  orientation(): string;
  lockOrientation(mode: string): void;
  haptic(style?: string): void;
  share(opts?: { title?: string; text?: string; url?: string }): void;
  requestPermission(permission: string): string;
  authenticateBiometric(reason?: string): boolean;
  accelerometer(): { x: number; y: number; z: number };
  gyroscope(): { x: number; y: number; z: number };
  lifecycle(): string;
};

export const security: {
  verifyEd25519(publicKey: BufferSource, message: BufferSource, signature: BufferSource): boolean;
  crc32(data: BufferSource): number;
};

export const permissions: {
  manifest(): Record<string, unknown>;
  revoke(name: string): boolean;
};

export const runtime: {
  memoryStats(): Record<string, number>;
  resourceStats(): Record<string, unknown>;
  gc(): void;
  setMemoryLimit(bytes: number): void;
};

export const features: {
  has(name: string): boolean;
  list(): string[];
};

/** System-wide keyboard shortcuts. Desktop only; needs `permissions.shortcuts`. */
export const globalShortcut: {
  register(accelerator: string, callback: (accelerator: string) => void): Promise<void>;
  unregister(accelerator: string): Promise<void>;
  unregisterAll(): Promise<void>;
  isRegistered(accelerator: string): boolean;
};

export type RendrixTrayMenuItem =
  | { id: string; label: string; enabled?: boolean }
  | { type: "checkbox"; id: string; label: string; checked?: boolean; enabled?: boolean }
  | { label: string; submenu: RendrixTrayMenuItem[]; id?: string; enabled?: boolean }
  | { type: "separator" };
export interface RendrixTrayOptions {
  tooltip?: string;
  icon?: string;
  menu?: RendrixTrayMenuItem[];
}
export interface RendrixTray extends EventTarget {
  update(options: RendrixTrayOptions): Promise<void>;
  destroy(): void;
}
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

declare const rendrix: {
  version: string;
  engine: "rendrix";
  quit: typeof quit;
  window: typeof window;
  clipboard: typeof clipboard;
  store: typeof store;
  fs: typeof fs;
  dialog: typeof dialog;
  shell: typeof shell;
  update: typeof update;
  globalShortcut: typeof globalShortcut;
  tray: typeof tray;
  gfx: typeof gfx;
  sys: typeof sys;
  env: typeof env;
  process: typeof process;
  ipc: typeof ipc;
  app: typeof app;
  db: typeof db;
  kv: typeof kv;
  preferences: typeof preferences;
  credentials: typeof credentials;
  net: typeof net;
  http: typeof http;
  ws: typeof ws;
  mobile: typeof mobile;
  security: typeof security;
  permissions: typeof permissions;
  runtime: typeof runtime;
  features: typeof features;
};
export default rendrix;

/* ------------------------------------------------------------------ */
/* 3D scenes (v1 subset). Primary API: RendrixScene on <canvas>;       */
/* aliases: Rendrix3D desc helpers + a minimal WebGL-subset context.   */
/* See engine/crates/rendrix-js/src/scene3d.rs for the desc schema.    */
/* ------------------------------------------------------------------ */

export interface RendrixSceneCamera {
  fovY?: number;
  near?: number;
  far?: number;
  position?: [number, number, number];
  lookAt?: [number, number, number];
}

export interface RendrixSceneGeo {
  kind: "box" | "cube" | "plane" | "quad" | "sphere" | "ball" | "tris" | "triangles";
  size?: number | [number] | [number, number] | [number, number, number];
  verts?: number[];
  indices?: number[];
}

export interface RendrixSceneMaterial {
  color?: [number, number, number] | [number, number, number, number] | string;
  metal?: number;
  rough?: number;
  emissive?: number;
  cull?: "none" | "back" | "front";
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
  kind?: "dir" | "directional" | "ambient" | "point";
  dir?: [number, number, number];
  direction?: [number, number, number];
  pos?: [number, number, number];
  position?: [number, number, number];
  color?: [number, number, number] | string;
  intensity?: number;
  range?: number;
}

export interface RendrixSceneDesc {
  camera?: RendrixSceneCamera;
  meshes?: RendrixSceneMesh[];
  lights?: RendrixSceneLight[];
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
  const RendrixScene: {
    setTexture(id: number, data: Uint8Array | Uint8ClampedArray | number[] | string, width: number, height: number): void;
    deleteTexture(id: number): void;
    createScene(target: HTMLCanvasElement | Element | string, desc?: RendrixSceneDesc): RendrixSceneHandle;
    getScene(target: HTMLCanvasElement | Element | string): RendrixSceneDesc | null;
  };
  const Rendrix3D: {
    createBoxScene(opts?: RendrixBoxSceneOptions): RendrixSceneDesc;
  };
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
