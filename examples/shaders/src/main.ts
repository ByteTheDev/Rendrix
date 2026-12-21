import { gfx } from "rendrix";

const element = <T extends HTMLElement>(id: string): T => document.getElementById(id) as T;
const status = element("status");

// Procedural: the element's own content is ignored.
const sky = gfx.createShader({
  label: "sky",
  uniforms: { horizon: "#f59e0b", zenith: "#1e3a8a", speed: 0.15 },
  code: /* wgsl */ `
    // Integer arithmetic: equal cells must give equal values, which fract(sin(x) * big) does not promise.
    fn hash(p: vec2f) -> f32 {
      let v = vec2u(vec2i(p)); var h = (v.x * 1597334677u) ^ (v.y * 3812015801u);
      h = (h ^ (h >> 15u)) * 2246822519u; return f32(h >> 8u) / 16777216.0;
    }
    fn noise(p: vec2f) -> f32 {
      let i = floor(p); let f = fract(p); let s = f * f * (3.0 - 2.0 * f);
      return mix(mix(hash(i), hash(i + vec2f(1.0, 0.0)), s.x), mix(hash(i + vec2f(0.0, 1.0)), hash(i + vec2f(1.0, 1.0)), s.x), s.y);
    }
    fn effect(in: EffectInput) -> vec4f {
      var p = in.position / 60.0 + vec2f(in.time * u.speed, 0.0);
      var cloud = 0.0; var weight = 0.5;
      for (var i = 0; i < 5; i++) { cloud += noise(p) * weight; p *= 2.03; weight *= 0.5; }
      let colour = mix(u.zenith.rgb, u.horizon.rgb, in.uv.y);
      return vec4f(mix(colour, vec3f(1.0), smoothstep(0.45, 0.8, cloud)), 1.0);
    }`,
});
sky.apply(element("sky"));

// Post-processing: the element is drawn as usual and then sampled somewhere else.
const ripple = gfx.createShader({
  label: "ripple",
  uniforms: { centre: [0.5, 0.5], strength: 0 },
  animate: false,
  code: /* wgsl */ `
    fn effect(in: EffectInput) -> vec4f {
      let d = in.uv - u.centre; let r = length(d);
      return sampleContent(in.uv + d * sin(r * 40.0) * 0.05 * u.strength);
    }`,
});
const card = element("ripple");
const rippled = ripple.apply(card);
card.addEventListener("pointermove", (event) => {
  const box = card.getBoundingClientRect();
  rippled.set({ uniforms: { centre: [(event.clientX - box.left) / box.width, (event.clientY - box.top) / box.height], strength: 1 } });
});
card.addEventListener("pointerleave", () => rippled.set({ uniforms: { strength: 0 } }));

// A Canvas 2D drawing as a texture.
const mask = document.createElement("canvas");
mask.width = mask.height = 128;
const g = mask.getContext("2d")!;
g.fillStyle = "#000";
g.fillRect(0, 0, 128, 128);
for (let i = 0; i < 400; i++) {
  g.fillStyle = `rgba(255, 255, 255, ${Math.random() * 0.4})`;
  g.beginPath();
  g.arc(Math.random() * 128, Math.random() * 128, 2 + Math.random() * 12, 0, Math.PI * 2);
  g.fill();
}
const dissolve = gfx.createShader({
  label: "dissolve",
  uniforms: { amount: 0.6 },
  textures: ["mask"],
  code: /* wgsl */ `
    fn effect(in: EffectInput) -> vec4f {
      let m = textureSample(mask, linearSampler, in.uv).r;
      return sampleContent(in.uv) * smoothstep(m - 0.05, m + 0.05, u.amount);
    }`,
});
const dissolved = dissolve.apply(element("reveal"), { textures: { mask } });
const amount = element<HTMLInputElement>("amount");
amount.addEventListener("input", () => dissolved.set({ uniforms: { amount: amount.valueAsNumber / 100 } }));

// Compute: sum of squares of a million numbers, in 64 partial sums.
const sum = gfx.createCompute({
  label: "sum of squares",
  code: /* wgsl */ `
    @group(0) @binding(0) var<storage, read_write> values: array<f32>;
    @group(0) @binding(1) var<storage, read_write> sums: array<f32>;
    @compute @workgroup_size(64) fn main(@builtin(global_invocation_id) id: vec3u) {
      let share = arrayLength(&values) / 64u;
      var total = 0.0;
      for (var i = 0u; i < share; i++) { let v = values[id.x * share + i]; total += v * v; }
      sums[id.x] = total;
    }`,
});
const values = new Float32Array(1 << 20).fill(0.5);

Promise.all([sky.ready, ripple.ready, dissolve.ready, sum.run(1, [values, new Float32Array(64)])])
  .then(([, , , [, sums]]) => { status.textContent = `compute: ${sums.reduce((a, b) => a + b, 0)}`; })
  .catch((error: Error) => { status.textContent = error.message; });
