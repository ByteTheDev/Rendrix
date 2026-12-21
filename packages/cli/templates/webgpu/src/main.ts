import shader from "./scene.wgsl.js";

const canvas = document.getElementById("stage") as HTMLCanvasElement;
const speed = document.getElementById("speed") as HTMLInputElement;
const status = document.getElementById("status") as HTMLElement;

async function start(): Promise<void> {
  const adapter = await navigator.gpu?.requestAdapter();
  if (!adapter) throw new Error("This machine has no usable GPU.");
  const device = await adapter.requestDevice();
  device.addEventListener("uncapturederror", (event) => { status.textContent = event.error.message; });

  const format = navigator.gpu.getPreferredCanvasFormat();
  const context = canvas.getContext("webgpu")!;
  context.configure({ device, format });

  const module = device.createShaderModule({ code: shader });
  const problem = (await module.getCompilationInfo()).messages.find((m) => m.type === "error");
  if (problem) throw new Error(`scene.wgsl.ts ${problem.lineNum}:${problem.linePos} ${problem.message}`);

  const pipeline = device.createRenderPipeline({ layout: "auto", vertex: { module }, fragment: { module, targets: [{ format }] } });
  const scene = device.createBuffer({ size: 16, usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST });
  const group = device.createBindGroup({ layout: pipeline.getBindGroupLayout(0), entries: [{ binding: 0, resource: { buffer: scene } }] });

  let angle = 0;
  let last = performance.now();
  let alive = true;
  const frame = (now: number): void => {
    if (!alive) return;
    angle += ((now - last) / 1000) * (speed.valueAsNumber / 60);
    last = now;
    device.queue.writeBuffer(scene, 0, new Float32Array([angle, canvas.width / canvas.height, 0, 0]));
    const encoder = device.createCommandEncoder();
    const pass = encoder.beginRenderPass({
      colorAttachments: [{ view: context.getCurrentTexture().createView(), loadOp: "clear", storeOp: "store", clearValue: [0.05, 0.05, 0.08, 1] }],
    });
    pass.setPipeline(pipeline);
    pass.setBindGroup(0, group);
    pass.draw(3, 12);
    pass.end();
    device.queue.submit([encoder.finish()]);
    requestAnimationFrame(frame);
  };
  requestAnimationFrame(frame);
  status.textContent = adapter.info.description;

  // After a driver reset everything has to be created again.
  void device.lost.then((info) => {
    alive = false;
    if (info.reason !== "destroyed") void start();
  });
}

start().catch((error: Error) => { status.textContent = error.message; });
