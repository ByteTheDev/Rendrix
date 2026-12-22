import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, writeFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { validate, checkImage, prepare } from '../src/app/native.mjs';
import { bindings } from '../src/app/native-types.mjs';

const manifest = {name:'@test/lib',abi:1,version:'1.0.0',license:'MIT',permissions:{},language:'rust'};
test('native manifests reject incompatible versions, paths, unknown capabilities and missing fields', () => {
  validate(manifest);
  for (const patch of [{abi:2},{name:'../evil'},{permissions:{fs:true}},{permissions:{network:1}},{license:''},{language:'js'}])
    assert.throws(() => validate({...manifest,...patch}));
});

test('module authorization precedes compilation and inspection', t => {
  const dir = mkdtempSync(path.join(tmpdir(),'rdx-native-'));
  t.after(() => rmSync(dir,{recursive:true,force:true}));
  const write = m => writeFileSync(path.join(dir,'native.json'),JSON.stringify(m));
  const auth = {name:manifest.name,link:'dynamic',permissions:{network:false},allow:['network']};
  assert.throws(() => prepare(dir,false,auth),/native.json/);
  write({...manifest,permissions:{network:true}});
  assert.throws(() => prepare(dir,false,auth),/denied native capability network/);
  write({...manifest,target:'wrong-arch'});
  assert.throws(() => prepare(dir,false,auth),/Expected native target/);
  write({...manifest,artifact:'native.json',target:process.platform+'-'+process.arch,sha256:'untrusted'});
  assert.throws(() => prepare(dir,false,auth),/SHA-256/);
  write(manifest);
  assert.throws(() => prepare(dir,false,{...auth,name:'other'}),/Unauthorized/);
});

test('native image checks validate machine type and shared-library flag before load', () => {
  const pe = Buffer.alloc(128);
  pe.write('MZ'); pe.writeUInt32LE(64,60); pe.write('PE',64);
  pe.writeUInt16LE(0x8664,68);
  assert.throws(() => checkImage(pe,'win32','x64'));
  pe.writeUInt16LE(0x2000,86);
  checkImage(pe,'win32','x64');
  assert.throws(() => checkImage(pe,'win32','arm64'));
  const elf = Buffer.alloc(64);
  elf.writeUInt32BE(0x7f454c46); elf[4]=2; elf[5]=1;
  elf.writeUInt16LE(3,16); elf.writeUInt16LE(183,18);
  checkImage(elf,'linux','arm64');
  assert.throws(() => checkImage(elf,'linux','x64'));
  const mach = Buffer.alloc(32);
  mach.writeUInt32LE(0xfeedfacf); mach.writeUInt32LE(0x100000c,4); mach.writeUInt32LE(6,12);
  checkImage(mach,'darwin','arm64');
  assert.throws(() => checkImage(mach,'darwin','x64'));
});

test('bindings preserve optional and binary arguments and reject ambiguous export tables', () => {
  const f = {name:'read',async:true,args:[['data','Uint8Array'],['n','number | null | undefined']],result:'Uint8Array'};
  const schema = {abi:1,exports:[f]};
  const {ts} = bindings('demo',schema);
  assert.match(ts,/data: ArrayBuffer \| ArrayBufferView, n\?: number/);
  assert.match(ts,/NativeTask<Uint8Array>/);
  assert.throws(() => bindings('demo',{...schema,exports:[f,f]}));
  assert.throws(() => bindings('demo',{...schema,exports:[{...f,args:[f.args[0],f.args[0]]}]}));
});
