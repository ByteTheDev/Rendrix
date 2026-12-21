// ----- WebGPU and rendrix.gfx, loaded on first use ----------------------------------------------
// webgpu.js costs applications that never draw with the GPU nothing but this block.
const CompileFunction = Function;
let gpuModule = null;
function loadGpu() {
  if (!gpuModule) {
    gpuModule = new CompileFunction('env', N('gpu_source'))({
      N, EventTarget, Event, DOMException, ID, HTMLCanvasElement, HTMLImageElement, ImageData, ImageBitmap, OffscreenCanvas, canvasFlush, settleCanvas, wrap, console: consoleObj,
    });
  }
  return gpuModule;
}
gpuLoader = loadGpu;
Object.defineProperty(navigatorObj, 'gpu', { configurable: true, enumerable: true, get: () => loadGpu().gpu });
for (const name of ['GPU', 'GPUAdapter', 'GPUAdapterInfo', 'GPUDevice', 'GPUBuffer', 'GPUTexture', 'GPUTextureView', 'GPUSampler', 'GPUBindGroupLayout', 'GPUBindGroup', 'GPUPipelineLayout', 'GPUShaderModule', 'GPUCompilationInfo',
  'GPUComputePipeline', 'GPURenderPipeline', 'GPUCommandBuffer', 'GPUCommandEncoder', 'GPUComputePassEncoder', 'GPURenderPassEncoder', 'GPURenderBundle', 'GPURenderBundleEncoder', 'GPUQueue', 'GPUQuerySet',
  'GPUCanvasContext', 'GPUDeviceLostInfo', 'GPUError', 'GPUValidationError', 'GPUOutOfMemoryError', 'GPUInternalError', 'GPUPipelineError', 'GPUUncapturedErrorEvent']) {
  Object.defineProperty(global, name, {
    configurable: true, enumerable: false, get: () => loadGpu().classes[name],
    set(value) { Object.defineProperty(global, name, { value, writable: true, configurable: true }); },
  });
}
for (const [name, flags] of Object.entries({
  GPUBufferUsage: { MAP_READ: 1, MAP_WRITE: 2, COPY_SRC: 4, COPY_DST: 8, INDEX: 16, VERTEX: 32, UNIFORM: 64, STORAGE: 128, INDIRECT: 256, QUERY_RESOLVE: 512 },
  GPUTextureUsage: { COPY_SRC: 1, COPY_DST: 2, TEXTURE_BINDING: 4, STORAGE_BINDING: 8, RENDER_ATTACHMENT: 16 },
  GPUShaderStage: { VERTEX: 1, FRAGMENT: 2, COMPUTE: 4 },
  GPUMapMode: { READ: 1, WRITE: 2 },
  GPUColorWrite: { RED: 1, GREEN: 2, BLUE: 4, ALPHA: 8, ALL: 15 },
})) Object.defineProperty(global, name, { value: Object.freeze(flags), writable: true, configurable: true });

// From native code: finished operations, or a device attached (`reason` says why it replaced one).
Object.defineProperty(global, '__rendrix_gpuEvent', { configurable: true, value: (kind, data, reason) => {
  if (gpuModule) gpuModule.event(kind, data, reason);
  if (kind !== 'attached' || reason === undefined) return;
  for (const id of data) {
    const el = wrap(id);
    if (!el || !el._ctx2d) continue;
    el._ctx2d._resetCache();
    if (el.dispatchEvent(new Event('contextlost', { cancelable: true }))) el.dispatchEvent(new Event('contextrestored'));
  }
} });
