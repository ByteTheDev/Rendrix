// Build all examples from source in a fresh app. Link C and C++ statically here
// to complement the dynamic C and C++ configuration in examples/native/app.
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { mkdtempSync, readFileSync, writeFileSync, copyFileSync, rmSync } from 'node:fs';
import { spawnSync } from 'node:child_process';
import { tmpdir } from 'node:os';
import assert from 'node:assert/strict';
import { build, packExecutable } from '../packages/cli/src/app/commands.mjs';
import { stage } from '../packages/cli/src/app/native.mjs';

const src = fileURLToPath(new URL('../examples/native/app/',import.meta.url));
const dir = mkdtempSync(path.join(tmpdir(),'rendrix-native-'));
const read = p => JSON.parse(readFileSync(p,'utf8'));
const run = (file,args) => {
  const proc = spawnSync(file,args,{encoding:'utf8',env:{...process.env,RENDRIX_NATIVE_TRACE:'1'}});
  if (proc.error) throw proc.error;
  return proc;
};
try {
  const config = read(path.join(src,'rendrix.json'));
  for (const entry of Object.values(config.nativeModules)) {
    entry.path = path.resolve(src,entry.path);
    if (['c','cpp'].includes(path.basename(entry.path))) entry.link = 'static';
  }
  writeFileSync(path.join(dir,'rendrix.json'),JSON.stringify(config));
  for (const file of ['main.ts','index.html','tsconfig.json']) copyFileSync(path.join(src,file),path.join(dir,file));
  const {bundle, project, out} = await build(dir);
  const exe = path.join(dir,process.platform === 'win32' ? 'demo.exe' : 'demo');
  await packExecutable(project.runtime,bundle,exe);
  const files = stage(project,exe);
  const snap = path.join(dir,'snapshot.json');
  const result = run(exe,['--headless','--script',path.join(src,'e2e.json'),'--inspect',snap]);
  assert.equal(result.status,0,result.stderr);
  const modules = read(snap).nativeModules;
  assert.equal(modules.length,6);
  assert.ok(modules.every(m => m.calls && !m.pending && !m.activeHandles));
  writeFileSync(out,JSON.stringify({...bundle,name:'Changed'}));
  assert.match(run(exe,['run',out,'--headless']).stderr,/different application bundle/);
  writeFileSync(files[1],'invalid image');
  assert.match(run(exe,['--headless']).stderr,/SHA-256 mismatch/);
  console.log('Native package passed, including modified bundle and library rejection.');
} finally {
  rmSync(dir,{recursive:true,force:true});
}
