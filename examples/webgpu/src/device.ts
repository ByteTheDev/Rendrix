/** The device every surface shares, with uncaptured errors shown instead of lost. */
export async function openDevice(report: (message: string) => void): Promise<GPUDevice> {
  const adapter = await navigator.gpu.requestAdapter();
  if (!adapter) throw new Error("no GPU adapter");
  const device = await adapter.requestDevice();
  device.addEventListener("uncapturederror", (event) => report(event.error.message));
  report(adapter.info.description);
  return device;
}

export function surface(id: string, device: GPUDevice, alphaMode: "opaque" | "premultiplied" = "opaque"): GPUCanvasContext {
  const context = (document.getElementById(id) as HTMLCanvasElement).getContext("webgpu");
  if (!context) throw new Error("no WebGPU context");
  context.configure({ device, format: navigator.gpu.getPreferredCanvasFormat(), alphaMode });
  return context;
}
