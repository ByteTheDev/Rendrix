import { openDevice } from "./device.js";
import { particles } from "./particles.js";
import { triangles } from "./triangle.js";

const status = document.getElementById("status") as HTMLElement;
const pull = document.getElementById("pull") as HTMLInputElement;
const pause = document.getElementById("pause") as HTMLButtonElement;
let running = true;

async function start(): Promise<void> {
  const device = await openDevice((message) => { status.textContent = message; });
  triangles(device, ["triangle", "triangle-2"]);
  const system = particles(device, "particles");
  let last = performance.now();
  const frame = (now: number): void => {
    system.draw(Math.min(0.03, (now - last) / 1000), pull.valueAsNumber / 100);
    last = now;
    if (running) requestAnimationFrame(frame);
  };
  requestAnimationFrame(frame);
  pause.addEventListener("click", () => {
    running = !running;
    pause.textContent = running ? "Pause" : "Play";
    if (running) { last = performance.now(); requestAnimationFrame(frame); }
  });
  // A driver reset or a removed GPU ends the device; a new one starts over.
  void device.lost.then((info) => { if (info.reason !== "destroyed") void start(); });
}
start().catch((error: Error) => { status.textContent = error.message; });
