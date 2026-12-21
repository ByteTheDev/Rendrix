import { spawnSync } from 'node:child_process';
import { statSync } from 'node:fs';
import path from 'node:path';

const [main, branch, demo] = process.argv.slice(2);
if (!demo) throw Error('Pass main runtime, feature-off runtime, and packaged NativeDemo executable paths');
function run(file, args) {
  const start = performance.now();
  const result = spawnSync(path.resolve(file), args, { encoding: 'utf8', timeout: 60000 });
  if (result.error) throw result.error;
  const text = result.stdout + result.stderr;
  if (result.status !== 0) throw Error(text);
  return { text, wallMs: performance.now() - start };
}
const report = {};
for (const [label, file] of Object.entries({main, branch, demo})) {
  report[label] = { bytes:statSync(file).size, samples:[] };
}
for (let i = 0; i < 4; i++) {
  for (const label of i%2 ? ['branch','main'] : ['main','branch']) {
    const file = label === 'main' ? main : branch;
    const { text } = run(file,['bench','1000']);
    const metrics = {};
    for (const line of text.split(/\r?\n/)) {
      if (!line.startsWith('csv,')) continue;
      const [,key,time] = line.split(',');
      if (Number.isFinite(Number(time))) metrics[key] = Number(time);
    }
    report[label].samples.push(metrics);
    const test = run(file,['run','examples/app-3d/dist/cube.rdxapp','--headless','--inspect','engine/target/bench-3d.json']);
    metrics.app3dWallMs = test.wallMs;
  }
  const startup = run(demo,['--headless']);
  if (!startup.text.includes('Native SDK passed')) throw Error(startup.text);
  const { text } = run(demo,['--headless','--script','examples/native/app/benchmark.json']);
  report.demo.samples.push({ wallMs:startup.wallMs, log:text.split(/\r?\n/).filter(x => x.startsWith('[log]')) });
}
console.log(JSON.stringify(report,null,2));
