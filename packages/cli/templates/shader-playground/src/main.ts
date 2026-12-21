import { gfx, type RendrixShader, type RendrixShaderEffect } from "rendrix";

const stage = document.getElementById("stage") as HTMLElement;
const amount = document.getElementById("amount") as HTMLInputElement;
const code = document.getElementById("code") as HTMLTextAreaElement;
const problem = document.getElementById("problem") as HTMLElement;

// `in` has uv, position, size, time and scale; `u` has the uniforms declared below.
code.value = `fn effect(in: EffectInput) -> vec4f {
  let wave = sin(in.uv.y * 18.0 + in.time * 2.0) * 0.03 * u.amount;
  let shift = vec2f(0.012, 0.0) * u.amount;
  let uv = in.uv + vec2f(wave, 0.0);
  let c = sampleContent(uv);
  return vec4f(sampleContent(uv + shift).r, c.g, sampleContent(uv - shift).b, c.a);
}
`;

type Uniforms = { amount: number };
let shader: RendrixShader<Uniforms> | undefined;
let effect: RendrixShaderEffect<Uniforms, never> | undefined;

async function compile(): Promise<void> {
  if (!gfx.supported) {
    problem.textContent = "This machine has no usable GPU.";
    return;
  }
  const next = gfx.createShader({ code: code.value, uniforms: { amount: amount.valueAsNumber / 100 }, label: "playground" });
  try {
    await next.ready;
  } catch (error) {
    // The last shader that worked stays on the element.
    problem.textContent = (error as Error).message;
    return;
  }
  problem.textContent = "";
  effect = next.apply(stage);
  shader?.dispose();
  shader = next;
}

let timer = 0;
code.addEventListener("input", () => {
  clearTimeout(timer);
  timer = setTimeout(() => { compile().catch((error: Error) => { problem.textContent = error.message; }); }, 250);
});
amount.addEventListener("input", () => effect?.set({ uniforms: { amount: amount.valueAsNumber / 100 } }));
requestAnimationFrame(() => { compile().catch((error: Error) => { problem.textContent = error.message; }); });
