// Release target resolution. A target is the pair the runtime distribution is keyed by
// (`<platform>-<arch>`, e.g. `win32-x64`), plus the conventional executable suffix.
// All packaging decisions (runtime lookup, bundle layout, installer, icon format) use the
// *target*, never the host, so `rendrix package --target ...` can cross-package safely.

import { BuildError } from './build.mjs';

const TARGETS = new Map([
  ['win32-x64', { platform: 'win32', arch: 'x64' }],
  ['win32-x86', { platform: 'win32', arch: 'x86' }],
  ['win32-arm64', { platform: 'win32', arch: 'arm64' }],
  ['darwin-x64', { platform: 'darwin', arch: 'x64' }],
  ['darwin-arm64', { platform: 'darwin', arch: 'arm64' }],
  ['linux-x64', { platform: 'linux', arch: 'x64' }],
  ['linux-x86', { platform: 'linux', arch: 'x86' }],
  ['linux-arm64', { platform: 'linux', arch: 'arm64' }],
  ['linux-armv7', { platform: 'linux', arch: 'armv7' }],
  ['linux-riscv64', { platform: 'linux', arch: 'riscv64' }],
  // Mobile: `triple` is the Rust target the runtime is built for.
  ['android-arm64', { platform: 'android', arch: 'arm64', triple: 'aarch64-linux-android', abi: 'arm64-v8a' }],
  ['android-x64', { platform: 'android', arch: 'x64', triple: 'x86_64-linux-android', abi: 'x86_64' }],
  ['android-armv7', { platform: 'android', arch: 'armv7', triple: 'armv7-linux-androideabi', abi: 'armeabi-v7a' }],
  ['ios-arm64', { platform: 'ios', arch: 'arm64', triple: 'aarch64-apple-ios', simulator: false }],
  ['ios-sim-arm64', { platform: 'ios', arch: 'arm64', triple: 'aarch64-apple-ios-sim', simulator: true }],
  ['ios-sim-x64', { platform: 'ios', arch: 'x64', triple: 'x86_64-apple-ios', simulator: true }],
]);

// Rust triples and short aliases → the distribution key above. `macos` is accepted as an
// alias for `darwin`; platform-only aliases pick a conventional default arch (x64 on
// Windows/Linux, arm64 on macOS). Use an explicit triple or `<platform>-<arch>` key to be exact.
const ALIASES = new Map([
  ['windows', 'win32-x64'], ['win', 'win32-x64'], ['win32', 'win32-x64'],
  ['x86_64-pc-windows-msvc', 'win32-x64'], ['x86_64-pc-windows-gnu', 'win32-x64'],
  ['x86_64-windows', 'win32-x64'], ['win32-x86_64', 'win32-x64'],
  // 32-bit x86 Windows. `x86_64`/`x86-64` are 64-bit and intentionally map to win32-x64 above.
  ['win32-x86', 'win32-x86'], ['win32-ia32', 'win32-x86'],
  ['x86', 'win32-x86'], ['ia32', 'win32-x86'],
  ['i386', 'win32-x86'], ['i486', 'win32-x86'], ['i586', 'win32-x86'], ['i686', 'win32-x86'],
  ['i386-pc-windows-msvc', 'win32-x86'], ['i686-pc-windows-msvc', 'win32-x86'],
  ['i686-pc-windows-gnu', 'win32-x86'], ['i686-windows', 'win32-x86'],
  ['x86-pc-windows-msvc', 'win32-x86'], ['windows-x86', 'win32-x86'],
  ['windows-ia32', 'win32-x86'], ['win-x86', 'win32-x86'],
  ['aarch64-pc-windows-msvc', 'win32-arm64'], ['arm64-pc-windows-msvc', 'win32-arm64'],
  ['aarch64-windows', 'win32-arm64'], ['win32-aarch64', 'win32-arm64'],
  ['macos', 'darwin-arm64'], ['darwin', 'darwin-arm64'], ['mac', 'darwin-arm64'],
  ['apple-darwin', 'darwin-arm64'], ['aarch64-apple-darwin', 'darwin-arm64'],
  ['arm64-apple-darwin', 'darwin-arm64'], ['macos-arm64', 'darwin-arm64'],
  ['darwin-aarch64', 'darwin-arm64'],
  ['x86_64-apple-darwin', 'darwin-x64'], ['macos-x64', 'darwin-x64'],
  ['macos-intel', 'darwin-x64'], ['darwin-x86_64', 'darwin-x64'],
  ['linux', 'linux-x64'], ['x86_64-unknown-linux-gnu', 'linux-x64'],
  ['x86_64-unknown-linux-musl', 'linux-x64'], ['x86_64-linux', 'linux-x64'],
  ['aarch64-unknown-linux-gnu', 'linux-arm64'], ['aarch64-unknown-linux-musl', 'linux-arm64'],
  ['arm64-unknown-linux-gnu', 'linux-arm64'], ['aarch64-linux', 'linux-arm64'],
  // 32-bit x86 Linux. The bare `i386`/`i486`/`i586`/`i686` names stay Windows aliases (the
  // win32-x86 block above claimed them first), so the Linux key is reached through its Rust
  // triples or an explicit `linux-x86`-family name.
  ['linux-x86', 'linux-x86'], ['linux-ia32', 'linux-x86'],
  ['i686-unknown-linux-gnu', 'linux-x86'], ['i686-unknown-linux-musl', 'linux-x86'],
  ['i686-linux', 'linux-x86'], ['x86-linux', 'linux-x86'],
  // 32-bit ARM Linux (Raspberry Pi armhf). Node reports this host arch as `arm`.
  ['linux-armv7', 'linux-armv7'], ['armv7', 'linux-armv7'], ['armv7l', 'linux-armv7'],
  ['armhf', 'linux-armv7'], ['arm-linux', 'linux-armv7'],
  ['armv7-unknown-linux-gnueabihf', 'linux-armv7'], ['armv7-unknown-linux-musleabihf', 'linux-armv7'],
  // 64-bit RISC-V Linux. Both the `riscv64gc-*` and the historical `riscv64-*` triple resolve.
  ['linux-riscv64', 'linux-riscv64'], ['riscv64', 'linux-riscv64'],
  ['riscv64gc', 'linux-riscv64'], ['riscv64-linux', 'linux-riscv64'],
  ['riscv64-unknown-linux-gnu', 'linux-riscv64'], ['riscv64gc-unknown-linux-gnu', 'linux-riscv64'],
  // Android and iOS. The bare platform names pick what physical devices run.
  ['android', 'android-arm64'], ['aarch64-linux-android', 'android-arm64'],
  ['x86_64-linux-android', 'android-x64'], ['armv7-linux-androideabi', 'android-armv7'],
  ['ios', 'ios-arm64'], ['aarch64-apple-ios', 'ios-arm64'],
  ['ios-sim', 'ios-sim-arm64'], ['aarch64-apple-ios-sim', 'ios-sim-arm64'], ['x86_64-apple-ios', 'ios-sim-x64'],
]);

export function currentTarget() {
  // Node reports 32-bit x86 hosts as `ia32` and 32-bit ARM hosts as `arm`; the distribution
  // key/arch field uses `x86` / `armv7`.
  let arch = process.arch;
  if (process.platform === 'win32' && (arch === 'ia32' || arch === 'x86')) arch = 'x86';
  else if (process.platform === 'linux' && arch === 'arm') arch = 'armv7';
  return fromKey(`${process.platform}-${arch}`) || {
    platform: process.platform, arch: process.arch,
    key: `${process.platform}-${process.arch}`, exe: process.platform === 'win32' ? '.exe' : '',
  };
}

function fromKey(key) {
  const entry = TARGETS.get(key);
  if (!entry) return null;
  return { ...entry, key, exe: entry.platform === 'win32' ? '.exe' : '' };
}

/** Resolve a Rust triple, short alias or `<platform>-<arch>` key into a release target. */
export function resolveTarget(value) {
  if (!value) return currentTarget();
  const raw = String(value).trim().toLowerCase();
  const key = ALIASES.get(raw) || raw;
  const target = fromKey(key);
  if (!target) {
    throw new BuildError(`unknown target '${value}' (supported: ${[...TARGETS.keys()].join(', ')} or the equivalent Rust triple)`);
  }
  return target;
}

/** True when the packaged runtime must come from a distribution, not a local host build. */
export function isCrossTarget(target) {
  const host = currentTarget();
  return target.platform !== host.platform || target.arch !== host.arch;
}

export function supportedTargets() {
  return [...TARGETS.keys()];
}
