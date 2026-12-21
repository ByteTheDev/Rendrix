import { surface } from "./device.js";

const COUNT = 20000;
const CODE = /* wgsl */ `
  struct Particle { position: vec2f, velocity: vec2f }
  struct Frame { step: f32, pull: f32 }
  @group(0) @binding(0) var<storage, read_write> particles: array<Particle>;
  @group(0) @binding(1) var<uniform> frame: Frame;

  @compute @workgroup_size(64) fn move_particles(@builtin(global_invocation_id) id: vec3u) {
    if (id.x >= arrayLength(&particles)) { return; }
    var p = particles[id.x];
    let r = max(length(p.position), 0.08);
    p.velocity -= p.position / (r * r) * frame.pull * frame.step;
    p.velocity *= 0.999;
    p.position += p.velocity * frame.step;
    if (abs(p.position.x) > 1.0) { p.velocity.x = -p.velocity.x; p.position.x = clamp(p.position.x, -1.0, 1.0); }
    if (abs(p.position.y) > 1.0) { p.velocity.y = -p.velocity.y; p.position.y = clamp(p.position.y, -1.0, 1.0); }
    particles[id.x] = p;
  }`;
const DRAW = /* wgsl */ `
  struct Varying { @builtin(position) position: vec4f, @location(0) speed: f32 }
  @vertex fn vs(@builtin(vertex_index) i: u32, @location(0) position: vec2f, @location(1) velocity: vec2f) -> Varying {
    let corner = vec2f(f32(i & 1u), f32(i >> 1u)) * vec2f(0.004, 0.007);
    return Varying(vec4f(position + corner, 0.0, 1.0), length(velocity));
  }
  @fragment fn fs(in: Varying) -> @location(0) vec4f {
    return vec4f(mix(vec3f(0.1, 0.4, 1.0), vec3f(1.0, 0.6, 0.3), clamp(in.speed, 0.0, 1.0)), 1.0) * 0.5;
  }`;

export function particles(device: GPUDevice, id: string): { draw(step: number, pull: number): void } {
  const context = surface(id, device);
  const start = new Float32Array(COUNT * 4);
  for (let i = 0; i < COUNT; i++) {
    const angle = Math.random() * Math.PI * 2, r = 0.2 + Math.random() * 0.75;
    start.set([Math.cos(angle) * r, Math.sin(angle) * r, -Math.sin(angle) * 0.6, Math.cos(angle) * 0.6], i * 4);
  }
  const positions = device.createBuffer({ size: start.byteLength, usage: GPUBufferUsage.STORAGE | GPUBufferUsage.VERTEX | GPUBufferUsage.COPY_DST });
  device.queue.writeBuffer(positions, 0, start);
  const frame = device.createBuffer({ size: 16, usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST });
  const move = device.createComputePipeline({ layout: "auto", compute: { module: device.createShaderModule({ code: CODE }) } });
  const module = device.createShaderModule({ code: DRAW });
  const add = { srcFactor: "one", dstFactor: "one" } as const;
  const show = device.createRenderPipeline({
    layout: "auto",
    vertex: { module, buffers: [{ arrayStride: 16, stepMode: "instance", attributes: [{ shaderLocation: 0, offset: 0, format: "float32x2" }, { shaderLocation: 1, offset: 8, format: "float32x2" }] }] },
    fragment: { module, targets: [{ format: navigator.gpu.getPreferredCanvasFormat(), blend: { color: add, alpha: add } }] },
    primitive: { topology: "triangle-strip" },
  });
  const group = device.createBindGroup({ layout: move.getBindGroupLayout(0), entries: [{ binding: 0, resource: { buffer: positions } }, { binding: 1, resource: { buffer: frame } }] });

  return {
    draw(step, pull) {
      device.queue.writeBuffer(frame, 0, new Float32Array([step, pull, 0, 0]));
      const encoder = device.createCommandEncoder();
      const compute = encoder.beginComputePass();
      compute.setPipeline(move);
      compute.setBindGroup(0, group);
      compute.dispatchWorkgroups(Math.ceil(COUNT / 64));
      compute.end();
      const pass = encoder.beginRenderPass({ colorAttachments: [{ view: context.getCurrentTexture().createView(), loadOp: "clear", storeOp: "store", clearValue: [0.02, 0.02, 0.05, 1] }] });
      pass.setPipeline(show);
      pass.setVertexBuffer(0, positions);
      pass.draw(4, COUNT);
      pass.end();
      device.queue.submit([encoder.finish()]);
    },
  };
}
