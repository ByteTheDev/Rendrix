import { gfx } from "rendrix";

const canvas = document.getElementById("stage") as HTMLCanvasElement;
const count = document.getElementById("count") as HTMLInputElement;
const status = document.getElementById("status") as HTMLElement;
const g = canvas.getContext("2d")!;
const colours = ["#e11d48", "#0ea5e9", "#22c55e", "#f59e0b", "#8b5cf6"];
let shown = 0;

function frame(now: number): void {
  const n = count.valueAsNumber, { width, height } = canvas, t = now / 1000;
  const start = performance.now();
  g.fillStyle = "#101014";
  g.fillRect(0, 0, width, height);
  // Shapes drawn one after another with few changes of state share a draw call.
  for (let i = 0; i < n; i++) {
    const a = i * 2.39996 + t * 0.2, r = Math.sqrt(i / n) * height * 0.62;
    g.fillStyle = colours[i % colours.length];
    g.beginPath();
    g.arc(width / 2 + Math.cos(a) * r, height / 2 + Math.sin(a) * r, 2.2, 0, Math.PI * 2);
    g.fill();
  }
  if (now - shown > 250) {
    shown = now;
    const backend = gfx.supported ? gfx.stats().canvases.find((c) => c.width === width)?.backend : "cpu";
    status.textContent = `${n} circles · ${(performance.now() - start).toFixed(1)} ms of script · ${backend}`;
  }
  requestAnimationFrame(frame);
}
requestAnimationFrame(frame);
