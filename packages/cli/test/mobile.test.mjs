import test from 'node:test';
import assert from 'node:assert/strict';
import os from 'node:os';
import path from 'node:path';
import { inflateSync } from 'node:zlib';
import { mkdtemp, readFile, writeFile, rm } from 'node:fs/promises';
import { resolveTarget, isCrossTarget } from '../src/app/target.mjs';
import { androidManifest, findAndroidTools, iosPlist, mobileConfig, signIosApp, versionCodeFor, writeApk, writeIosApp, writeIpa, BUNDLE_FILE } from '../src/app/mobile.mjs';
import { defaultPng } from '../src/app/icon.mjs';
import { findRuntime } from '../src/app/commands.mjs';

const project = { name: 'counter', title: 'A <Counter> & "co"', permissions: { network: false } };
const temp = () => mkdtemp(path.join(os.tmpdir(), 'rendrix-mobile-'));

test('mobile targets resolve from keys, platform names and Rust triples', () => {
  assert.equal(resolveTarget('android').key, 'android-arm64');
  assert.equal(resolveTarget('aarch64-linux-android').abi, 'arm64-v8a');
  assert.equal(resolveTarget('x86_64-linux-android').key, 'android-x64');
  assert.equal(resolveTarget('ios').simulator, false);
  assert.equal(resolveTarget('aarch64-apple-ios-sim').key, 'ios-sim-arm64');
  assert.equal(resolveTarget('armv7').key, 'linux-armv7', 'the bare arch alias keeps meaning Linux');
  assert.equal(isCrossTarget(resolveTarget('android-arm64')), true);
});

test('mobile runtimes never come from the desktop RENDRIX_RUNTIME override', () => {
  const saved = process.env.RENDRIX_RUNTIME;
  process.env.RENDRIX_RUNTIME = process.execPath;
  try {
    assert.notEqual(findRuntime(resolveTarget('android-arm64')), process.execPath);
    assert.notEqual(findRuntime(resolveTarget('ios-arm64')), process.execPath);
  } finally {
    if (saved === undefined) delete process.env.RENDRIX_RUNTIME;
    else process.env.RENDRIX_RUNTIME = saved;
  }
});

test('mobile config defaults and validates', async () => {
  const dir = await temp();
  try {
    const write = mobile => writeFile(path.join(dir, 'rendrix.json'), JSON.stringify({ name: 'counter', mobile }));
    await write(undefined);
    assert.deepEqual(await mobileConfig({ ...project, dir }), { id: 'dev.rendrix.counter', orientation: 'any', versionCode: undefined });
    await write({ id: 'com.example.app', orientation: 'portrait', versionCode: 7 });
    assert.deepEqual(await mobileConfig({ ...project, dir }), { id: 'com.example.app', orientation: 'portrait', versionCode: 7 });
    for (const bad of [{ id: 'nodots' }, { id: 'com.1x' }, { orientation: 'sideways' }, { versionCode: 0 }]) {
      await write(bad);
      await assert.rejects(mobileConfig({ ...project, dir }), /mobile\./);
    }
  } finally { await rm(dir, { recursive: true, force: true }); }
});

test('version codes increase with the version', () => {
  assert.equal(versionCodeFor('1.2.3'), 1002003);
  assert.equal(versionCodeFor('0.0.0'), 1);
  assert.ok(versionCodeFor('0.10.0') > versionCodeFor('0.9.9'));
});

test('the Android manifest declares a code-free NativeActivity and only requested permissions', () => {
  const xml = androidManifest(project, { id: 'com.example.app', version: '1.0.0', versionCode: 3 });
  assert.match(xml, /android:hasCode="false"/);
  assert.match(xml, /android:name="android\.app\.lib_name" android:value="rendrix_runtime"/);
  assert.match(xml, /android:label="A &lt;Counter&gt; &amp; &quot;co&quot;"/);
  assert.doesNotMatch(xml, /INTERNET|screenOrientation/);
  const networked = androidManifest({ ...project, permissions: { network: true } }, { id: 'a.b', version: '1', versionCode: 1, orientation: 'portrait' });
  assert.match(networked, /android\.permission\.INTERNET/);
  assert.match(networked, /sensorPortrait/);
});

test('APK assembly rejects a wrong runtime and reports a missing SDK', async () => {
  const dir = await temp();
  try {
    const runtime = path.join(dir, 'lib.so');
    await writeFile(runtime, 'MZ not elf');
    const args = { out: path.join(dir, 'a.apk'), project, version: '1.0.0', runtime, bundle: {}, target: resolveTarget('android-arm64'), png: defaultPng(192), config: { id: 'a.b' }, env: {} };
    await assert.rejects(writeApk(args), /not an Android shared library/);
    assert.throws(() => findAndroidTools({ ANDROID_HOME: path.join(dir, 'none'), LOCALAPPDATA: dir }), /Android|build-tools/);
  } finally { await rm(dir, { recursive: true, force: true }); }
});

test('the iOS .app and .ipa layouts keep the bundle outside the executable', async () => {
  const dir = await temp();
  try {
    const runtime = path.join(dir, 'rendrix-runtime');
    await writeFile(runtime, 'binary');
    const appDir = path.join(dir, 'counter.app');
    const target = resolveTarget('ios-arm64');
    await writeIosApp({ appDir, project, version: '1.0.0', runtime, bundle: { format: 'rendrix-app/1' }, target, png: defaultPng(180), config: { id: 'com.example.app', orientation: 'landscape' } });
    assert.equal(await readFile(path.join(appDir, 'counter'), 'utf8'), 'binary');
    assert.deepEqual(JSON.parse(await readFile(path.join(appDir, BUNDLE_FILE), 'utf8')), { format: 'rendrix-app/1' });
    const plist = await readFile(path.join(appDir, 'Info.plist'), 'utf8');
    assert.match(plist, /<key>CFBundleIdentifier<\/key><string>com\.example\.app<\/string>/);
    assert.match(plist, /<key>UILaunchScreen<\/key><dict><\/dict>/);
    assert.match(plist, /iPhoneOS/);
    assert.doesNotMatch(plist, /UIInterfaceOrientationPortrait/);
    assert.match(iosPlist(project, { id: 'a.b', version: '1', simulator: true }), /iPhoneSimulator/);
    const ipa = await readFile(await writeIpa(appDir, path.join(dir, 'a.ipa')));
    assert.ok(ipa.includes(Buffer.from('Payload/counter.app/Info.plist')));
    await assert.rejects(signIosApp(appDir, target, { RENDRIX_IOS_IDENTITY: 'x' }, 'darwin'), /both/);
    assert.equal(await signIosApp(appDir, target, {}, 'linux'), 'unsigned');
  } finally { await rm(dir, { recursive: true, force: true }); }
});

test('the generated icon holds a zlib stream that decodes to the full image', () => {
  const png = defaultPng(192);
  const at = png.indexOf('IDAT');
  const pixels = inflateSync(png.subarray(at + 4, at + 4 + png.readUInt32BE(at - 4)));
  assert.equal(pixels.length, (192 * 4 + 1) * 192);
});
