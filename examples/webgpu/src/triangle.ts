import { surface } from "./device.js";

const CODE = /* wgsl */ `
  struct Varying { @builtin(position) position: vec4f, @location(0) colour: vec3f }
  @vertex fn vs(@builtin(vertex_index) i: u32) -> Varying {
    var corners = array(vec2f(0.0, 0.8), vec2f(-0.8, -0.8), vec2f(0.8, -0.8));
    var colours = array(vec3f(1.0, 0.3, 0.3), vec3f(0.3, 1.0, 0.4), vec3f(0.3, 0.5, 1.0));
    return Varying(vec4f(corners[i], 0.0, 1.0), colours[i]);
  }
  @fragment fn fs(in: Varying) -> @location(0) vec4f { return vec4f(in.colour, 1.0); }`;

/** Draw once: the canvas keeps its content until something draws on it again. */
export function triangles(device: GPUDevice, ids: string[]): void {
  const module = device.createShaderModule({ code: CODE });
  const pipeline = device.createRenderPipeline({ layout: "auto", vertex: { module }, fragment: { module, targets: [{ format: navigator.gpu.getPreferredCanvasFormat() }] } });
  const encoder = device.createCommandEncoder();
  ids.forEach((id, i) => {
    const view = surface(id, device).getCurrentTexture().createView();
    const pass = encoder.beginRenderPass({ colorAttachments: [{ view, loadOp: "clear", storeOp: "store", clearValue: i ? [0.1, 0.05, 0.2, 1] : [0.05, 0.1, 0.1, 1] }] });
    pass.setPipeline(pipeline);
    pass.draw(3);
    pass.end();
  });
  device.queue.submit([encoder.finish()]);
}
