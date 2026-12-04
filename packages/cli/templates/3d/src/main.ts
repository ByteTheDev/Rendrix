import type { RendrixSceneDesc } from "rendrix";

const canvas = document.getElementById("scene") as HTMLCanvasElement;
const speed = document.getElementById("speed") as HTMLInputElement;
const readout = document.getElementById("readout") as HTMLOutputElement;

const desc: RendrixSceneDesc = {
  camera: { fovY: 45, position: [0, 0, 5], lookAt: [0, 0, 0] },
  meshes: [
    {
      geo: { kind: "box", size: 1.8 },
      material: { color: [0.3, 0.7, 1, 1], metal: 0.1, rough: 0.4, cull: "back" },
      transform: { rotEulerDeg: [25, 30, 0] },
    },
  ],
  lights: [
    { kind: "dir", dir: [0.3, -0.6, -1], color: [1, 1, 1], intensity: 1.1 },
    { kind: "ambient", color: [0.25, 0.25, 0.3], intensity: 1 },
  ],
};
const scene = RendrixScene.createScene(canvas, desc);

speed.addEventListener("input", () => {
  readout.textContent = `${speed.value}°/s`;
});

let angle = 30;
let last: number | undefined;
function frame(now: number): void {
  angle = (angle + ((now - (last ?? now)) / 1000) * speed.valueAsNumber) % 360;
  last = now;
  const box = scene.desc.meshes?.[0];
  if (box?.transform) box.transform.rotEulerDeg = [25, angle, 0];
  scene.update(scene.desc);
  requestAnimationFrame(frame);
}
requestAnimationFrame(frame);
