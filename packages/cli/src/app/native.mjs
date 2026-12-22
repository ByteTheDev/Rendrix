import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { spawnSync } from 'node:child_process';
import { readFileSync, writeFileSync, existsSync, mkdirSync, realpathSync, copyFileSync } from 'node:fs';
import { createHash, verify } from 'node:crypto';
import { bindings } from './native-types.mjs';

const engine = path.resolve(process.env.RENDRIX_ENGINE || fileURLToPath(new URL('../../../../engine', import.meta.url)));
const target = path.join(engine, 'target');
const include = path.join(engine, 'crates/rendrix-native-abi/include');
const exe = process.platform === 'win32' ? '.exe' : '';
const extension = { win32: '.dll', linux: '.so', darwin: '.dylib' }[process.platform];
const platform = process.platform + '-' + process.arch;
const json = JSON.stringify;
const read = p => JSON.parse(readFileSync(p, 'utf8'));
const hash = p => createHash('sha256').update(readFileSync(p)).digest('hex');
const write = (p, text) => {
  if (!existsSync(p) || readFileSync(p,'utf8') !== text) writeFileSync(p,text);
};
function run(cmd, args, cwd) {
  const r = spawnSync(cmd,args,{cwd,encoding:'utf8',stdio:['ignore','pipe','inherit'],maxBuffer:32<<20});
  if (r.error) throw r.error;
  if (r.status !== 0) throw Error(cmd + ' failed ' + (r.signal ?? r.status) + '\n' + r.stdout);
  return r.stdout;
}
// Inspect image headers before attempting to run any initializer. The platform
// loader still validates relocation, OS versions and dependent libraries.
export function checkImage(data, os = process.platform, cpu = process.arch) {
  let found;
  if (os === 'win32' && data.length >= 64 && data.readUInt16LE(0) === 0x5a4d) {
    const off = data.readUInt32LE(60);
    if (off <= data.length - 24 && data.readUInt32LE(off) === 0x4550 && (data.readUInt16LE(off+22) & 0x2000))
      found = ({ 0x8664:'x64', 0xaa64:'arm64', 0x14c:'ia32' })[data.readUInt16LE(off+4)];
  } else if (os === 'linux' && data.length >= 52 && data.readUInt32BE(0) === 0x7f454c46 &&
             data[5] === 1 && data.readUInt16LE(16) === 3) {
    found = ({ 62:'x64',183:'arm64',3:'ia32',40:'arm',243:'riscv64' })[data.readUInt16LE(18)];
    if (data[4] !== (['ia32','arm'].includes(cpu) ? 1 : 2)) found = undefined;
  } else if (os === 'darwin' && data.length >= 32 && data.readUInt32LE(0) === 0xfeedfacf && data.readUInt32LE(12) === 6) {
    found = ({ 0x1000007:'x64', 0x100000c:'arm64' })[data.readUInt32LE(4)];
  }
  if (found !== cpu) throw Error('Expected a shared library for ' + os + '-' + cpu + ', got ' + (found || 'invalid or unsupported image'));
}
export function validate(m) {
  if (!m || m.abi !== 1) throw Error('Expected native ABI 1');
  if (typeof m.name !== 'string' || !/^(?:@[a-z0-9_-]+\/)?[a-z][a-z0-9_-]*$/.test(m.name) ||
      !/^\d+\.\d+\.\d+$/.test(m.version) || !['c','cpp','rust'].includes(m.language) ||
      typeof m.license !== 'string' || !m.license || !m.permissions || m.permissions.constructor !== Object)
    throw Error('Invalid native manifest name, version, language, license or permissions');
  for (const [k,v] of Object.entries(m.permissions)) {
    if (!['filesystem','network','gpu'].includes(k) || typeof v !== 'boolean') throw Error('Unknown native capability ' + k);
  }
}
function compile(dir,m,release) {
  const profile = release ? 'release' : 'debug';
  if (m.language === 'rust') {
    const lines = run('cargo',['build','--features','dynamic','--message-format=json-render-diagnostics',
      '--target-dir',path.join(target,'modules'),...(release ? ['--release'] : [])],dir);
    const artifacts = lines.trim().split('\n').map(JSON.parse);
    const lib = artifacts.find(a => a.reason === 'compiler-artifact' && a.target.crate_types.includes('cdylib') &&
      realpathSync(a.manifest_path) === realpathSync(path.join(dir,'Cargo.toml')));
    if (!lib) throw Error('Expected a Rust cdylib with feature dynamic');
    return { file:lib.filenames.find(f => f.endsWith(extension)), crate:lib.target.name };
  }
  const cpp = m.language === 'cpp';
  const out = path.join(dir,'.rendrix',profile);
  mkdirSync(out,{recursive:true});
  const file = path.join(out,'module' + extension);
  run(cpp ? process.env.CXX || 'g++' : process.env.CC || 'gcc',
    [cpp ? '-std=c++17' : '-std=c11',release ? '-O3' : '-g','-I',include,
      ...(exe ? ['-static','-static-libgcc',...(cpp ? ['-static-libstdc++'] : [])] : ['-fPIC']),
      process.platform === 'darwin' ? '-dynamiclib' : '-shared','module.' + m.language,'-o',file],dir);
  return {file};
}
let inspector;
export function prepare(dir,release=false,auth) {
  dir = realpathSync(dir);
  const m = read(path.join(dir,'native.json'));
  validate(m);
  if (!extension || (m.target && m.target !== platform)) throw Error('Expected native target ' + platform);
  if (auth) {
    if (auth.allow !== undefined && (!Array.isArray(auth.allow) || auth.allow.some(k => !['filesystem','network'].includes(k)))) throw Error('Invalid native allow list');
    if (auth.name !== m.name || !['static','dynamic'].includes(auth.link)) throw Error('Unauthorized native module ' + m.name);
    for (const [k,v] of Object.entries(m.permissions)) if (v && (!auth.allow?.includes(k) || k === 'gpu' ||
      (k === 'network' ? !auth.permissions.network : !(auth.permissions.fs_read.length || auth.permissions.fs_write.length))))
      throw Error(m.name + ' denied native capability ' + k);
  }
  let file, crate;
  if (Object.hasOwn(m,'artifact')) {
    file = realpathSync(path.resolve(dir,m.artifact));
    if (path.relative(dir,file).startsWith('..') || path.isAbsolute(path.relative(dir,file)) ||
        m.target !== platform || hash(file) !== m.sha256 || auth && auth.sha256 !== m.sha256)
      throw Error('Native path, target or pinned SHA-256 mismatch');
  } else ({ file, crate } = compile(dir,m,release));
  checkImage(readFileSync(file));
  const sha256 = hash(file);
  if (auth?.sha256 && auth.sha256 !== sha256) throw Error('Pinned native SHA-256 mismatch');
  if (auth && Object.hasOwn(auth,'publicKey') && (typeof auth.publicKey !== 'string' || !auth.publicKey)) throw Error('Missing native signature verification key');
  if (auth?.publicKey && !verify(null,readFileSync(file),auth.publicKey,Buffer.from(m.signature || '', 'base64')))
    throw Error('Invalid native signature');
  if (!inspector) {
    run('cargo',['build','-p','rendrix-native-host','--target-dir',path.join(target,'sdk')],engine);
    inspector = path.join(target,'sdk/debug/rendrix-native-host' + exe);
  }
  const schema = JSON.parse(run(inspector,[file,sha256],dir));
  const {js,ts} = bindings(m.name,schema);
  if (auth?.link === 'static' && m.artifact) throw Error('Static linking requires module source');
  return {dir,m,file,crate,sha256,schema,js,ts,link:auth?.link};
}
export function nativeCommand([cmd,...args]) {
  const release = args.includes('--release') || cmd === 'package';
  const [folder='.',language='rust'] = args.filter(a => a !== '--release');
  if (args.some(a => a.startsWith('--') && a !== '--release')) throw Error('Only --release is supported. Build on the target platform.');
  const dir = path.resolve(folder);
  if (cmd === 'init') {
    const name = path.basename(dir);
    const m = {name,language,version:'1.0.0',license:'MIT',abi:1,permissions:{}};
    validate(m);
    mkdirSync(dir);
    write(path.join(dir,'native.json'),json(m,null,2));
    if (language === 'rust') {
      mkdirSync(path.join(dir,'src'));
      write(path.join(dir,'Cargo.toml'),`[workspace]
[package]
name="${name}"
edition="2021"
version="1.0.0"
[lib]
crate-type=["cdylib","rlib"]
[features]
dynamic=[]
[dependencies]
rendrix-native={path=${json(path.join(engine,'crates/rendrix-native'))}}
`);
      write(path.join(dir,'src/lib.rs'),`use rendrix_native::prelude::*;
#[rendrix_export]
fn add(a:f64,b:f64)->f64{a+b}
#[rendrix_module]
fn initialize(m:&mut Module){m.export(add)}
`);
    } else copyFileSync(path.join(engine,'../examples/native',language,'module.'+language),path.join(dir,'module.'+language));
    return 0;
  }
  if (!['inspect','test','check','types','build','package'].includes(cmd)) throw Error('Unknown native command');
  const {m,file,sha256,schema,js,ts} = prepare(dir,release);
  if (cmd === 'test') {
    if (m.language === 'rust' && !m.artifact)
      console.log(run('cargo',['test','--lib','--target-dir',path.join(target,'modules')],dir));
    run(inspector,[file,sha256,'--open'],dir);
  }
  if (['types','package','build'].includes(cmd)) {
    const out = path.join(dir,'dist',platform);
    mkdirSync(out,{recursive:true});
    write(path.join(out,'index.d.ts'),ts);
    write(path.join(out,'index.js'),js);
    if (cmd !== 'types') {
      const artifact = 'module' + extension;
      copyFileSync(file,path.join(out,artifact));
      write(path.join(out,'native.json'),json({...m,target:platform,artifact,sha256},null,2));
      write(path.join(out,'package.json'),json({name:m.name,version:m.version,license:m.license,type:'module',main:'index.js',types:'index.d.ts',os:[process.platform],cpu:[process.arch]},null,2));
    }
  }
  console.log(json({name:m.name,sha256,platform,schema},null,2));
  return 0;
}
export function linkApp(project,bundle,release=false) {
  if (!project.plugins?.length) return;
  const dir = path.join(project.dir,'.rendrix','launcher');
  mkdirSync(path.join(dir,'src'),{recursive:true});
  const dep = name => json(path.join(engine,'crates',name));
  const deps = [], registrations = [], builds = [], externs = [];
  const sbom = [];
  for (const [i,p] of project.plugins.entries()) {
    const {m,sha256,schema,link} = p;
    const caps = Number(!!m.permissions.network) + 2*Number(!!m.permissions.filesystem);
    let entry;
    if (link === 'static' && m.language !== 'rust') {
      const symbol = 'rdx_entry_' + i;
      const src = path.join(p.dir, 'module.' + m.language);
      builds.push(`cc::Build::new().cpp(${m.language === 'cpp'}).std("${m.language === 'cpp' ? 'c++17' : 'c11'}")
        .include(${json(include)}).file(${json(src)}).define("rendrix_module_v1", "${symbol}")
        .define("RDX_STATIC", "1").compile("${symbol}");`);
      externs.push(`extern "C" {fn ${symbol}(request:*mut rendrix_native_host::abi::Request)->i32;}`);
      entry = `Plugin::linked(${symbol})`;
    } else if (link === 'static') {
      const meta = JSON.parse(run('cargo',['metadata','--format-version=1','--no-deps'],p.dir));
      const pkg = meta.packages.find(x => realpathSync(x.manifest_path) === realpathSync(path.join(p.dir,'Cargo.toml')));
      deps.push(`mod${i} = { package=${json(pkg.name)}, path=${json(p.dir)} }`);
      entry = `Plugin::linked(mod${i}::rendrix_module_v1)`;
    } else {
      p.sidecar = sha256 + extension;
      entry = `Plugin::load(&root.join("${p.sidecar}"),"${sha256}")?`;
    }
    registrations.push(`Registration{name:${json(m.name)}.into(),version:${json(m.version)}.into(),plugin:unsafe{${entry}},caps:${caps},schema:serde_json::from_str(include_str!("../schema${i}.json")).unwrap()}`);
    write(path.join(dir,'schema'+i+'.json'),json(schema));
    sbom.push({name:m.name,version:m.version,license:m.license,link,inspectionArtifactSha256:sha256,permissions:m.permissions});
  }
  write(path.join(dir,'Cargo.toml'),`[workspace]
[package]
name="rendrix-native-app-${createHash('sha256').update(dir).digest('hex').slice(0,16)}"
version="0.7.0"
edition="2021"
[dependencies]
rendrix-runtime={path=${dep('rendrix-runtime')},features=["native-modules"]}
rendrix-gfx={path=${dep('rendrix-gfx')}}
rendrix-native-host={path=${dep('rendrix-native-host')}}
serde_json="1"
${deps.join('\n')}
[build-dependencies]
cc="1"
[patch.crates-io]
taffy={path=${json(path.join(engine,'vendor/taffy'))}}
cosmic-text={path=${json(path.join(engine,'vendor/cosmic-text'))}}
[profile.dev]
opt-level=1
[profile.release]
lto="fat"
codegen-units=1
strip="symbols"
`);
  write(path.join(dir,'build.rs'), 'fn main(){\n' + builds.join('\n') + '\n}');
  const lock = path.join(dir,'Cargo.lock');
  if (!existsSync(lock)) copyFileSync(path.join(engine,'Cargo.lock'),lock);
  write(path.join(dir,'bundle.json'),json(bundle));
  write(path.join(dir,'src/main.rs'),`#[path=${json(path.join(engine,'crates/rendrix-runtime/src/main.rs'))}]
mod cli;
use rendrix_native_host::{Plugin, Registration};
${externs.join('\n')}
fn main()->Result<(),String>{
 let root = std::env::current_exe().map_err(|e|e.to_string())?.parent().unwrap().to_owned();
 let modules = vec![${registrations.join(',')}];
 let bundle = rendrix_runtime::bundle::AppBundle::from_json(include_str!("../bundle.json"))?;
 rendrix_runtime::session::NATIVE_MODULES.set((bundle,modules)).map_err(|_|"duplicate native registry")?;
 std::env::remove_var("RENDRIX_HOT_FILE");
 cli::main();
 Ok(())
}`);
  const artifacts = JSON.parse(run('cargo',['metadata','--format-version=1','--no-deps'],dir));
  if (artifacts.packages.length !== 1) throw Error('Invalid launcher workspace');
  const buildDir = target;
  run('cargo',['build','--target-dir',buildDir,...(release ? ['--release'] : [])],dir);
  const compiled = path.join(buildDir,release ? 'release' : 'debug',artifacts.packages[0].name+exe);
  // Running executables cannot be replaced on Windows. Give dev launches a
  // separate content-addressed path, leaving Cargo free to relink.
  const rt = release ? compiled : path.join(dir, hash(compiled)+exe);
  if (!release && (!existsSync(rt) || hash(rt) !== hash(compiled))) copyFileSync(compiled,rt);
  project.nativeSbom = json(sbom,null,2);
  stage(project,rt);
  return rt;
}
export function stage(project,executable) {
  if (!project.nativeSbom) return [];
  const files = [executable+'.native.json'];
  write(files[0],project.nativeSbom);
  for (const p of project.plugins) if (p.sidecar) {
    const dest = path.join(path.dirname(executable),p.sidecar);
    if (existsSync(dest) && realpathSync(path.dirname(dest)) !== path.dirname(realpathSync(dest))) throw Error('Native sidecar escapes destination');
    if (!existsSync(dest) || hash(dest)!==p.sha256) copyFileSync(p.file,dest);
    if (hash(dest)!==p.sha256) throw Error('Native artifact changed during staging');
    files.push(dest);
  }
  return files;
}
