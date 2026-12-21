import { add, sum, Sign, PI, translate, byte_sum, copy } from '@example/math';
import { Counter } from '@example/resource';
import { ticks } from '@example/events';
import { grayscale } from '@example/image';
import { answer } from '@example/c';
import { answer as cpp } from '@example/cpp';

function check(ok: boolean) {
  if (!ok) throw Error('Native assertion failed');
}
async function run() {
  check(add(10,20) === 30 && sum([2,3]) === 5 && PI > 3 && Sign.Positive === 1);
  const view = new Uint8Array([9,2,3,9]).subarray(1,3);
  check(byte_sum(view) === 5 && copy(view)[1] === 3);
  check(translate({x:1,y:2},{x:3,y:4}).y === 6);
  check(answer() === 42 && cpp() === 42);
  const counter = new Counter(3);
  check(counter.increment(4) === 7 && counter.value === 7);
  counter.dispose();
  counter.dispose();
  let invalid = false;
  try { counter.increment(1); } catch { invalid = true; }
  check(invalid);
  const png = new Uint8Array([137,80,78,71,13,10,26,10,0,0,0,13,73,72,68,82,0,0,0,1,0,0,0,1,8,4,0,0,0,181,28,12,2,0,0,0,11,73,68,65,84,120,218,99,100,248,15,0,1,5,1,1,39,24,227,102,0,0,0,0,73,69,78,68,174,66,96,130]);
  const job = ticks(3);
  let count = 0;
  const unsubscribe = job.onProgress(() => count++);
  const cancelled = ticks(100);
  cancelled.cancel();
  const rejected = cancelled.then(() => false, () => true);
  const output = await grayscale(png);
  check(output[0] === 137 && output[25] === 0);
  check(await job === 3 && count === 3 && await rejected);
  unsubscribe();
  return 'Native SDK passed';
}
run().then(result => {
  console.log(result);
  document.getElementById('status')!.textContent = result;
}).catch(error => {
  console.error(String(error));
  document.getElementById('status')!.textContent = String(error);
});

// Run only when requested by benchmark.json. Timings include the JS bindings.
Object.assign(globalThis, {
  async nativeBench() {
    function sample(label: string, n: number, fn: () => unknown) {
      for (let i=0; i<Math.min(20,n); i++) fn();
      const start = performance.now();
      for (let i=0; i<n; i++) fn();
      console.log(label + ' us/op ' + (performance.now()-start)*1000/n);
    }
    const small = new Uint8Array(256);
    const large = new Uint8Array(1024*1024);
    sample('C no arguments',10000,answer);
    sample('Rust add',10000,() => add(1,2));
    sample('Rust record',5000,() => translate({x:1,y:2},{x:3,y:4}));
    sample('256B roundtrip',5000,() => copy(small));
    sample('1MiB roundtrip',50,() => copy(large));
    sample('create + dispose',2000,() => new Counter(1).dispose());
    let frames = 0, active = true;
    const frame = () => { frames++; if (active) requestAnimationFrame(frame); };
    requestAnimationFrame(frame);
    const start = performance.now();
    let events = 0;
    const jobs = Array.from({length:4}, () => ticks(15));
    for (const job of jobs) job.onProgress(() => events++);
    console.log('4 dispatches ms ' + (performance.now()-start));
    await Promise.all(jobs);
    active = false;
    console.log('events ' + events + ', frames ' + frames + ', elapsed ms ' + (performance.now()-start));
    Object.assign(globalThis, {finished:true});
  }
});
