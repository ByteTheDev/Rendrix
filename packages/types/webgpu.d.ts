/**
 * WebGPU as Rendrix implements it, for projects whose TypeScript does not already declare it.
 * Add this file to `include` in tsconfig.json; leave it out when using `@webgpu/types` or a
 * TypeScript whose DOM library has WebGPU. What is missing or partial: docs/WEBGPU.md.
 */
type GPUSize = number;
type GPUFlags = number;
type GPUColor = readonly [number, number, number, number] | { r: number; g: number; b: number; a: number };
type GPUOrigin3D = readonly number[] | { x?: number; y?: number; z?: number };
type GPUExtent3D = readonly number[] | { width: number; height?: number; depthOrArrayLayers?: number };
type GPUTextureFormat =
  | "r8unorm" | "r8snorm" | "r8uint" | "r8sint" | "r16uint" | "r16sint" | "r16float" | "rg8unorm" | "rg8snorm" | "rg8uint" | "rg8sint"
  | "r32uint" | "r32sint" | "r32float" | "rg16uint" | "rg16sint" | "rg16float"
  | "rgba8unorm" | "rgba8unorm-srgb" | "rgba8snorm" | "rgba8uint" | "rgba8sint" | "bgra8unorm" | "bgra8unorm-srgb"
  | "rgb9e5ufloat" | "rgb10a2uint" | "rgb10a2unorm" | "rg11b10ufloat" | "rg32uint" | "rg32sint" | "rg32float" | "rgba16uint" | "rgba16sint" | "rgba16float" | "rgba32uint" | "rgba32sint" | "rgba32float"
  | "stencil8" | "depth16unorm" | "depth24plus" | "depth24plus-stencil8" | "depth32float" | "depth32float-stencil8"
  | `bc${string}` | `etc2-${string}` | `eac-${string}` | `astc-${string}`;
type GPUVertexFormat =
  | `${"uint8" | "sint8" | "unorm8" | "snorm8" | "uint16" | "sint16" | "unorm16" | "snorm16" | "float16"}${"" | "x2" | "x4"}`
  | `${"float32" | "uint32" | "sint32"}${"" | "x2" | "x3" | "x4"}` | "unorm10-10-10-2" | "unorm8x4-bgra";
type GPUCompareFunction = "never" | "less" | "equal" | "less-equal" | "greater" | "not-equal" | "greater-equal" | "always";
type GPUBlendFactor =
  | "zero" | "one" | "src" | "one-minus-src" | "src-alpha" | "one-minus-src-alpha" | "dst" | "one-minus-dst" | "dst-alpha" | "one-minus-dst-alpha"
  | "src-alpha-saturated" | "constant" | "one-minus-constant" | "src1" | "one-minus-src1" | "src1-alpha" | "one-minus-src1-alpha";
type GPUStencilOperation = "keep" | "zero" | "replace" | "invert" | "increment-clamp" | "decrement-clamp" | "increment-wrap" | "decrement-wrap";
type GPUErrorFilter = "validation" | "out-of-memory" | "internal";
type GPUTextureViewDimension = "1d" | "2d" | "2d-array" | "cube" | "cube-array" | "3d";
type GPUTextureAspect = "all" | "stencil-only" | "depth-only";
type GPUIndexFormat = "uint16" | "uint32";

interface GPUObjectBase { label: string }
interface GPUObjectDescriptorBase { label?: string }
interface GPUSupportedLimits { readonly [limit: string]: number }
interface GPUAdapterInfo { readonly vendor: string; readonly architecture: string; readonly device: string; readonly description: string; readonly isFallbackAdapter: boolean }

interface Navigator { /** Absent in the experimental web target. */ readonly gpu: GPU }
interface GPU {
  readonly wgslLanguageFeatures: ReadonlySet<string>;
  requestAdapter(options?: { powerPreference?: "low-power" | "high-performance"; forceFallbackAdapter?: boolean }): Promise<GPUAdapter | null>;
  getPreferredCanvasFormat(): "bgra8unorm" | "rgba8unorm";
}
interface GPUAdapter {
  readonly features: ReadonlySet<string>;
  readonly limits: GPUSupportedLimits;
  readonly info: GPUAdapterInfo;
  requestDevice(descriptor?: GPUDeviceDescriptor): Promise<GPUDevice>;
}
interface GPUDeviceDescriptor extends GPUObjectDescriptorBase { requiredFeatures?: Iterable<string>; requiredLimits?: Record<string, number | undefined>; defaultQueue?: GPUObjectDescriptorBase }
interface GPUDeviceLostInfo { readonly reason: "unknown" | "destroyed"; readonly message: string }
interface GPUError { readonly message: string }
interface GPUValidationError extends GPUError {}
interface GPUOutOfMemoryError extends GPUError {}
interface GPUInternalError extends GPUError {}
interface GPUPipelineError extends DOMException { readonly reason: "validation" | "internal" }
interface GPUUncapturedErrorEvent extends Event { readonly error: GPUError }
declare var GPUValidationError: { prototype: GPUValidationError; new (message: string): GPUValidationError };
declare var GPUOutOfMemoryError: { prototype: GPUOutOfMemoryError; new (message: string): GPUOutOfMemoryError };
declare var GPUInternalError: { prototype: GPUInternalError; new (message: string): GPUInternalError };

interface GPUDevice extends EventTarget, GPUObjectBase {
  readonly features: ReadonlySet<string>;
  readonly limits: GPUSupportedLimits;
  readonly adapterInfo: GPUAdapterInfo;
  readonly queue: GPUQueue;
  readonly lost: Promise<GPUDeviceLostInfo>;
  onuncapturederror: ((event: GPUUncapturedErrorEvent) => unknown) | null;
  addEventListener(type: "uncapturederror", listener: (event: GPUUncapturedErrorEvent) => unknown, options?: boolean | AddEventListenerOptions): void;
  addEventListener(type: string, listener: EventListenerOrEventListenerObject | null, options?: boolean | AddEventListenerOptions): void;
  destroy(): void;
  createBuffer(descriptor: GPUBufferDescriptor): GPUBuffer;
  createTexture(descriptor: GPUTextureDescriptor): GPUTexture;
  createSampler(descriptor?: GPUSamplerDescriptor): GPUSampler;
  createBindGroupLayout(descriptor: GPUBindGroupLayoutDescriptor): GPUBindGroupLayout;
  createPipelineLayout(descriptor: GPUPipelineLayoutDescriptor): GPUPipelineLayout;
  createBindGroup(descriptor: GPUBindGroupDescriptor): GPUBindGroup;
  createShaderModule(descriptor: GPUObjectDescriptorBase & { code: string }): GPUShaderModule;
  createRenderPipeline(descriptor: GPURenderPipelineDescriptor): GPURenderPipeline;
  createComputePipeline(descriptor: GPUComputePipelineDescriptor): GPUComputePipeline;
  createRenderPipelineAsync(descriptor: GPURenderPipelineDescriptor): Promise<GPURenderPipeline>;
  createComputePipelineAsync(descriptor: GPUComputePipelineDescriptor): Promise<GPUComputePipeline>;
  createCommandEncoder(descriptor?: GPUObjectDescriptorBase): GPUCommandEncoder;
  createRenderBundleEncoder(descriptor: GPURenderBundleEncoderDescriptor): GPURenderBundleEncoder;
  createQuerySet(descriptor: GPUObjectDescriptorBase & { type: "occlusion" | "timestamp"; count: number }): GPUQuerySet;
  pushErrorScope(filter: GPUErrorFilter): void;
  popErrorScope(): Promise<GPUError | null>;
}

interface GPUBufferDescriptor extends GPUObjectDescriptorBase { size: GPUSize; usage: GPUFlags; mappedAtCreation?: boolean }
interface GPUBuffer extends GPUObjectBase {
  readonly size: number;
  readonly usage: GPUFlags;
  readonly mapState: "unmapped" | "pending" | "mapped";
  mapAsync(mode: GPUFlags, offset?: number, size?: number): Promise<void>;
  getMappedRange(offset?: number, size?: number): ArrayBuffer;
  unmap(): void;
  destroy(): void;
}
interface GPUTextureDescriptor extends GPUObjectDescriptorBase {
  size: GPUExtent3D; format: GPUTextureFormat; usage: GPUFlags; mipLevelCount?: number; sampleCount?: number; dimension?: "1d" | "2d" | "3d"; viewFormats?: Iterable<GPUTextureFormat>;
}
interface GPUTexture extends GPUObjectBase {
  readonly width: number; readonly height: number; readonly depthOrArrayLayers: number; readonly mipLevelCount: number; readonly sampleCount: number;
  readonly dimension: "1d" | "2d" | "3d"; readonly format: GPUTextureFormat; readonly usage: GPUFlags;
  createView(descriptor?: GPUTextureViewDescriptor): GPUTextureView;
  destroy(): void;
}
interface GPUTextureViewDescriptor extends GPUObjectDescriptorBase {
  format?: GPUTextureFormat; dimension?: GPUTextureViewDimension; usage?: GPUFlags; aspect?: GPUTextureAspect; baseMipLevel?: number; mipLevelCount?: number; baseArrayLayer?: number; arrayLayerCount?: number;
}
interface GPUTextureView extends GPUObjectBase { readonly __gpuTextureView: never }
interface GPUSamplerDescriptor extends GPUObjectDescriptorBase {
  addressModeU?: "clamp-to-edge" | "repeat" | "mirror-repeat"; addressModeV?: "clamp-to-edge" | "repeat" | "mirror-repeat"; addressModeW?: "clamp-to-edge" | "repeat" | "mirror-repeat";
  magFilter?: "nearest" | "linear"; minFilter?: "nearest" | "linear"; mipmapFilter?: "nearest" | "linear"; lodMinClamp?: number; lodMaxClamp?: number; compare?: GPUCompareFunction; maxAnisotropy?: number;
}
interface GPUSampler extends GPUObjectBase { readonly __gpuSampler: never }

interface GPUBindGroupLayoutEntry {
  binding: number; visibility: GPUFlags;
  buffer?: { type?: "uniform" | "storage" | "read-only-storage"; hasDynamicOffset?: boolean; minBindingSize?: number };
  sampler?: { type?: "filtering" | "non-filtering" | "comparison" };
  texture?: { sampleType?: "float" | "unfilterable-float" | "depth" | "sint" | "uint"; viewDimension?: GPUTextureViewDimension; multisampled?: boolean };
  storageTexture?: { access?: "write-only" | "read-only" | "read-write"; format: GPUTextureFormat; viewDimension?: GPUTextureViewDimension };
}
interface GPUBindGroupLayoutDescriptor extends GPUObjectDescriptorBase { entries: Iterable<GPUBindGroupLayoutEntry> }
interface GPUBindGroupLayout extends GPUObjectBase { readonly __gpuBindGroupLayout: never }
interface GPUPipelineLayoutDescriptor extends GPUObjectDescriptorBase { bindGroupLayouts: Iterable<GPUBindGroupLayout | null> }
interface GPUPipelineLayout extends GPUObjectBase { readonly __gpuPipelineLayout: never }
interface GPUBufferBinding { buffer: GPUBuffer; offset?: number; size?: number }
interface GPUBindGroupDescriptor extends GPUObjectDescriptorBase { layout: GPUBindGroupLayout; entries: Iterable<{ binding: number; resource: GPUBufferBinding | GPUTextureView | GPUSampler }> }
interface GPUBindGroup extends GPUObjectBase { readonly __gpuBindGroup: never }

interface GPUCompilationMessage { readonly message: string; readonly type: "error" | "warning" | "info"; readonly lineNum: number; readonly linePos: number; readonly offset: number; readonly length: number }
interface GPUShaderModule extends GPUObjectBase { getCompilationInfo(): Promise<{ readonly messages: ReadonlyArray<GPUCompilationMessage> }> }
interface GPUProgrammableStage { module: GPUShaderModule; entryPoint?: string; constants?: Record<string, number> }
interface GPUVertexBufferLayout { arrayStride: number; stepMode?: "vertex" | "instance"; attributes: Iterable<{ format: GPUVertexFormat; offset: number; shaderLocation: number }> }
interface GPUBlendComponent { operation?: "add" | "subtract" | "reverse-subtract" | "min" | "max"; srcFactor?: GPUBlendFactor; dstFactor?: GPUBlendFactor }
interface GPUColorTargetState { format: GPUTextureFormat; blend?: { color: GPUBlendComponent; alpha: GPUBlendComponent }; writeMask?: GPUFlags }
interface GPUStencilFaceState { compare?: GPUCompareFunction; failOp?: GPUStencilOperation; depthFailOp?: GPUStencilOperation; passOp?: GPUStencilOperation }
interface GPURenderPipelineDescriptor extends GPUObjectDescriptorBase {
  layout: GPUPipelineLayout | "auto";
  vertex: GPUProgrammableStage & { buffers?: Iterable<GPUVertexBufferLayout> };
  primitive?: { topology?: "point-list" | "line-list" | "line-strip" | "triangle-list" | "triangle-strip"; stripIndexFormat?: GPUIndexFormat; frontFace?: "ccw" | "cw"; cullMode?: "none" | "front" | "back"; unclippedDepth?: boolean };
  depthStencil?: { format: GPUTextureFormat; depthWriteEnabled?: boolean; depthCompare?: GPUCompareFunction; stencilFront?: GPUStencilFaceState; stencilBack?: GPUStencilFaceState; stencilReadMask?: number; stencilWriteMask?: number; depthBias?: number; depthBiasSlopeScale?: number; depthBiasClamp?: number };
  multisample?: { count?: number; mask?: number; alphaToCoverageEnabled?: boolean };
  fragment?: GPUProgrammableStage & { targets: Iterable<GPUColorTargetState | null> };
}
interface GPUComputePipelineDescriptor extends GPUObjectDescriptorBase { layout: GPUPipelineLayout | "auto"; compute: GPUProgrammableStage }
interface GPURenderPipeline extends GPUObjectBase { getBindGroupLayout(index: number): GPUBindGroupLayout; readonly __gpuRenderPipeline: never }
interface GPUComputePipeline extends GPUObjectBase { getBindGroupLayout(index: number): GPUBindGroupLayout; readonly __gpuComputePipeline: never }

interface GPUDebugCommands { pushDebugGroup(label: string): void; popDebugGroup(): void; insertDebugMarker(label: string): void }
interface GPUBindingCommands {
  setBindGroup(index: number, group: GPUBindGroup | null, dynamicOffsets?: Iterable<number>): void;
  setBindGroup(index: number, group: GPUBindGroup | null, dynamicOffsets: Uint32Array, start: number, length: number): void;
}
interface GPUDrawCommands {
  setPipeline(pipeline: GPURenderPipeline): void;
  setVertexBuffer(slot: number, buffer: GPUBuffer, offset?: number, size?: number): void;
  setIndexBuffer(buffer: GPUBuffer, format: GPUIndexFormat, offset?: number, size?: number): void;
  draw(vertexCount: number, instanceCount?: number, firstVertex?: number, firstInstance?: number): void;
  drawIndexed(indexCount: number, instanceCount?: number, firstIndex?: number, baseVertex?: number, firstInstance?: number): void;
  drawIndirect(buffer: GPUBuffer, offset: number): void;
  drawIndexedIndirect(buffer: GPUBuffer, offset: number): void;
}
interface GPURenderPassDescriptor extends GPUObjectDescriptorBase {
  colorAttachments: Iterable<{ view: GPUTextureView; resolveTarget?: GPUTextureView; clearValue?: GPUColor; loadOp: "load" | "clear"; storeOp: "store" | "discard" } | null>;
  depthStencilAttachment?: { view: GPUTextureView; depthClearValue?: number; depthLoadOp?: "load" | "clear"; depthStoreOp?: "store" | "discard"; depthReadOnly?: boolean; stencilClearValue?: number; stencilLoadOp?: "load" | "clear"; stencilStoreOp?: "store" | "discard"; stencilReadOnly?: boolean };
  occlusionQuerySet?: GPUQuerySet;
  timestampWrites?: GPUPassTimestampWrites;
}
interface GPUPassTimestampWrites { querySet: GPUQuerySet; beginningOfPassWriteIndex?: number; endOfPassWriteIndex?: number }
interface GPURenderPassEncoder extends GPUObjectBase, GPUDebugCommands, GPUBindingCommands, GPUDrawCommands {
  setViewport(x: number, y: number, width: number, height: number, minDepth: number, maxDepth: number): void;
  setScissorRect(x: number, y: number, width: number, height: number): void;
  setBlendConstant(color: GPUColor): void;
  setStencilReference(reference: number): void;
  beginOcclusionQuery(index: number): void;
  endOcclusionQuery(): void;
  executeBundles(bundles: Iterable<GPURenderBundle>): void;
  end(): void;
}
interface GPUComputePassEncoder extends GPUObjectBase, GPUDebugCommands, GPUBindingCommands {
  setPipeline(pipeline: GPUComputePipeline): void;
  dispatchWorkgroups(x: number, y?: number, z?: number): void;
  dispatchWorkgroupsIndirect(buffer: GPUBuffer, offset: number): void;
  end(): void;
}
interface GPURenderBundleEncoderDescriptor extends GPUObjectDescriptorBase { colorFormats: Iterable<GPUTextureFormat | null>; depthStencilFormat?: GPUTextureFormat; sampleCount?: number; depthReadOnly?: boolean; stencilReadOnly?: boolean }
interface GPURenderBundleEncoder extends GPUObjectBase, GPUDebugCommands, GPUBindingCommands, GPUDrawCommands { finish(descriptor?: GPUObjectDescriptorBase): GPURenderBundle }
interface GPURenderBundle extends GPUObjectBase { readonly __gpuRenderBundle: never }
interface GPUTexelCopyBufferInfo { buffer: GPUBuffer; offset?: number; bytesPerRow?: number; rowsPerImage?: number }
interface GPUTexelCopyTextureInfo { texture: GPUTexture; mipLevel?: number; origin?: GPUOrigin3D; aspect?: GPUTextureAspect }
interface GPUCommandEncoder extends GPUObjectBase, GPUDebugCommands {
  beginRenderPass(descriptor: GPURenderPassDescriptor): GPURenderPassEncoder;
  beginComputePass(descriptor?: GPUObjectDescriptorBase & { timestampWrites?: GPUPassTimestampWrites }): GPUComputePassEncoder;
  copyBufferToBuffer(source: GPUBuffer, destination: GPUBuffer, size?: number): void;
  copyBufferToBuffer(source: GPUBuffer, sourceOffset: number, destination: GPUBuffer, destinationOffset: number, size?: number): void;
  copyBufferToTexture(source: GPUTexelCopyBufferInfo, destination: GPUTexelCopyTextureInfo, size: GPUExtent3D): void;
  copyTextureToBuffer(source: GPUTexelCopyTextureInfo, destination: GPUTexelCopyBufferInfo, size: GPUExtent3D): void;
  copyTextureToTexture(source: GPUTexelCopyTextureInfo, destination: GPUTexelCopyTextureInfo, size: GPUExtent3D): void;
  clearBuffer(buffer: GPUBuffer, offset?: number, size?: number): void;
  resolveQuerySet(querySet: GPUQuerySet, firstQuery: number, queryCount: number, destination: GPUBuffer, destinationOffset: number): void;
  finish(descriptor?: GPUObjectDescriptorBase): GPUCommandBuffer;
}
interface GPUCommandBuffer extends GPUObjectBase { readonly __gpuCommandBuffer: never }
interface GPUQuerySet extends GPUObjectBase { readonly type: "occlusion" | "timestamp"; readonly count: number; destroy(): void }
interface GPUQueue extends GPUObjectBase {
  submit(commandBuffers: Iterable<GPUCommandBuffer>): void;
  onSubmittedWorkDone(): Promise<void>;
  writeBuffer(buffer: GPUBuffer, bufferOffset: number, data: ArrayBuffer | ArrayBufferView, dataOffset?: number, size?: number): void;
  writeTexture(destination: GPUTexelCopyTextureInfo, data: ArrayBuffer | ArrayBufferView, dataLayout: { offset?: number; bytesPerRow?: number; rowsPerImage?: number }, size: GPUExtent3D): void;
  copyExternalImageToTexture(
    source: { source: HTMLCanvasElement | OffscreenCanvas | ImageBitmap | ImageData | HTMLImageElement; origin?: readonly number[] | { x?: number; y?: number }; flipY?: boolean },
    destination: GPUTexelCopyTextureInfo & { premultipliedAlpha?: boolean },
    size: GPUExtent3D,
  ): void;
}
interface GPUCanvasConfiguration { device: GPUDevice; format: GPUTextureFormat; usage?: GPUFlags; viewFormats?: Iterable<GPUTextureFormat>; colorSpace?: "srgb"; alphaMode?: "opaque" | "premultiplied" }
interface GPUCanvasContext {
  readonly canvas: HTMLCanvasElement;
  configure(configuration: GPUCanvasConfiguration): void;
  unconfigure(): void;
  getConfiguration(): GPUCanvasConfiguration | null;
  getCurrentTexture(): GPUTexture;
}
interface HTMLCanvasElement { getContext(contextId: "webgpu"): GPUCanvasContext | null }

declare const GPUBufferUsage: { readonly MAP_READ: 1; readonly MAP_WRITE: 2; readonly COPY_SRC: 4; readonly COPY_DST: 8; readonly INDEX: 16; readonly VERTEX: 32; readonly UNIFORM: 64; readonly STORAGE: 128; readonly INDIRECT: 256; readonly QUERY_RESOLVE: 512 };
declare const GPUTextureUsage: { readonly COPY_SRC: 1; readonly COPY_DST: 2; readonly TEXTURE_BINDING: 4; readonly STORAGE_BINDING: 8; readonly RENDER_ATTACHMENT: 16 };
declare const GPUMapMode: { readonly READ: 1; readonly WRITE: 2 };
declare const GPUShaderStage: { readonly VERTEX: 1; readonly FRAGMENT: 2; readonly COMPUTE: 4 };
declare const GPUColorWrite: { readonly RED: 1; readonly GREEN: 2; readonly BLUE: 4; readonly ALPHA: 8; readonly ALL: 15 };
