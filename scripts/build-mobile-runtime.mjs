#!/usr/bin/env node
// Cross-build the runtime for Android or iOS: `node scripts/build-mobile-runtime.mjs <target>`.
// Android needs the NDK (ANDROID_NDK_HOME, or one installed in the SDK) and libclang; iOS needs
// macOS with Xcode. Both need the Rust target: `rustup target add <triple>`.

import path from 'node:path';
import { existsSync, readdirSync } from 'node:fs';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { resolveTarget } from '../packages/cli/src/app/target.mjs';
import { androidSdkRoot, ANDROID_MIN_SDK, IOS_MIN_VERSION } from '../packages/cli/src/app/mobile.mjs';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const fail = message => { console.error(`error: ${message}`); process.exit(1); };

const target = resolveTarget(process.argv[2] || fail('usage: build-mobile-runtime.mjs <android-arm64|android-x64|android-armv7|ios-arm64|ios-sim-arm64|ios-sim-x64>'));
const underscored = target.triple.replaceAll('-', '_');
const upper = underscored.toUpperCase();
const env = { ...process.env };
const manifest = ['--release', '-p', 'rendrix-runtime', '--target', target.triple, '--manifest-path', path.join(root, 'engine', 'Cargo.toml')];
let args;

function findNdk() {
  const explicit = env.ANDROID_NDK_HOME || env.ANDROID_NDK_ROOT;
  if (explicit) return explicit;
  const sdk = androidSdkRoot();
  const dir = sdk && path.join(sdk, 'ndk');
  if (!dir || !existsSync(dir)) return null;
  const latest = readdirSync(dir).sort((a, b) => a.localeCompare(b, 'en', { numeric: true })).pop();
  return latest ? path.join(dir, latest) : null;
}

if (target.platform === 'android') {
  const ndk = findNdk() || fail('the Android NDK was not found: set ANDROID_NDK_HOME or install it with sdkmanager "ndk;27.2.12479018"');
  const host = { linux: 'linux-x86_64', darwin: 'darwin-x86_64', win32: 'windows-x86_64' }[process.platform];
  const llvm = path.join(ndk, 'toolchains', 'llvm', 'prebuilt', host);
  const exe = process.platform === 'win32' ? '.exe' : '';
  const clang = path.join(llvm, 'bin', 'clang' + exe);
  if (!existsSync(clang)) fail(`${clang} does not exist`);
  // armv7 is spelled differently by clang than by Rust.
  const clangTarget = `${target.triple.replace(/^armv7-/, 'armv7a-')}${ANDROID_MIN_SDK}`;
  const sysroot = path.join(llvm, 'sysroot').replaceAll('\\', '/');
  env[`CC_${underscored}`] = clang;
  env[`CFLAGS_${underscored}`] = `--target=${clangTarget}`;
  env[`AR_${underscored}`] = path.join(llvm, 'bin', 'llvm-ar' + exe);
  env[`CARGO_TARGET_${upper}_LINKER`] = clang;
  // 16 KiB pages are required by current Android devices.
  env[`CARGO_TARGET_${upper}_RUSTFLAGS`] = `-C link-arg=--target=${clangTarget} -C link-arg=-Wl,-z,max-page-size=16384`;
  env[`BINDGEN_EXTRA_CLANG_ARGS_${underscored}`] = `--target=${clangTarget} --sysroot="${sysroot}"`;
  args = ['rustc', ...manifest, '--lib', '--crate-type', 'cdylib'];
} else if (target.platform === 'ios') {
  if (process.platform !== 'darwin') fail('building the iOS runtime requires macOS with Xcode');
  const sdkName = target.simulator ? 'iphonesimulator' : 'iphoneos';
  const sdk = spawnSync('xcrun', ['--sdk', sdkName, '--show-sdk-path'], { encoding: 'utf8' });
  if (sdk.status !== 0) fail(`xcrun could not locate the ${sdkName} SDK (is Xcode installed?)`);
  const arch = target.arch === 'x64' ? 'x86_64' : 'arm64';
  env.IPHONEOS_DEPLOYMENT_TARGET = IOS_MIN_VERSION;
  env[`BINDGEN_EXTRA_CLANG_ARGS_${underscored}`] = `--target=${arch}-apple-ios${IOS_MIN_VERSION}${target.simulator ? '-simulator' : ''} -isysroot "${sdk.stdout.trim()}"`;
  args = ['build', ...manifest, '--bin', 'rendrix-runtime'];
} else {
  fail(`${target.key} is not a mobile target`);
}

const result = spawnSync('cargo', args, { stdio: 'inherit', env });
if (result.error) fail(result.error.message);
process.exit(result.status ?? 1);
