// Android (.apk) and iOS (.app / .ipa) packaging. Layout and metadata generation are pure so they
// are testable on any host; only the final Android assembly (aapt2, zipalign, apksigner) and iOS
// signing (codesign) need the platform SDKs.

import os from 'node:os';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { existsSync, readdirSync } from 'node:fs';
import { readFile, writeFile, mkdir, mkdtemp, copyFile, chmod, rm } from 'node:fs/promises';
import { BuildError } from './build.mjs';
import { bundleId, xmlEscape, zipDirectory } from './packaging.mjs';

/** Name of the bundle inside a mobile package; mirrors `bundle::BUNDLE_FILE` in the runtime. */
export const BUNDLE_FILE = 'app.rdxapp';
const NATIVE_LIB = 'rendrix_runtime';
const ORIENTATIONS = ['any', 'portrait', 'landscape'];

/** Optional `"mobile"` block of rendrix.json, with defaults. */
export async function mobileConfig(project) {
  let raw = {};
  try { raw = JSON.parse(await readFile(path.join(project.dir, 'rendrix.json'), 'utf8')).mobile || {}; }
  catch (e) { if (e.code !== 'ENOENT') throw new BuildError(`rendrix.json: ${e.message}`); }
  const id = raw.id === undefined ? bundleId(project) : String(raw.id);
  // The intersection of Android package names and Apple bundle identifiers.
  if (!/^[A-Za-z][A-Za-z0-9_]*(\.[A-Za-z][A-Za-z0-9_]*)+$/.test(id)) {
    throw new BuildError(`rendrix.json: "mobile.id" must be a reverse-DNS identifier such as com.example.app (got '${id}')`);
  }
  const orientation = raw.orientation === undefined ? 'any' : raw.orientation;
  if (!ORIENTATIONS.includes(orientation)) {
    throw new BuildError(`rendrix.json: "mobile.orientation" must be one of ${ORIENTATIONS.join(', ')}`);
  }
  if (raw.versionCode !== undefined && !(Number.isInteger(raw.versionCode) && raw.versionCode > 0)) {
    throw new BuildError('rendrix.json: "mobile.versionCode" must be a positive integer');
  }
  return { id, orientation, versionCode: raw.versionCode };
}

/** Monotonic Android versionCode derived from `major.minor.patch`. */
export function versionCodeFor(version) {
  const [major = 0, minor = 0, patch = 0] = String(version).split(/[.+-]/).map(n => Number.parseInt(n, 10) || 0);
  return Math.max(1, major * 1000000 + Math.min(minor, 999) * 1000 + Math.min(patch, 999));
}

// ----- Android --------------------------------------------------------------------------------

export const ANDROID_MIN_SDK = 26;
// 34 keeps the classic (non edge-to-edge-enforced) window behaviour; raise it with
// RENDRIX_ANDROID_TARGET_SDK for store submissions that require a newer level.
export const ANDROID_TARGET_SDK = 34;

export function androidManifest(project, { id, version, versionCode, orientation = 'any', targetSdk = ANDROID_TARGET_SDK }) {
  const network = project.permissions?.network ? '\n  <uses-permission android:name="android.permission.INTERNET" />' : '';
  const locked = orientation === 'any' ? '' : `\n        android:screenOrientation="${orientation === 'portrait' ? 'sensorPortrait' : 'sensorLandscape'}"`;
  // `hasCode="false"`: the platform's NativeActivity loads the library, so there is no dex.
  return `<?xml version="1.0" encoding="utf-8"?>
<manifest xmlns:android="http://schemas.android.com/apk/res/android"
    package="${xmlEscape(id)}"
    android:versionCode="${versionCode}"
    android:versionName="${xmlEscape(version)}">
  <uses-sdk android:minSdkVersion="${ANDROID_MIN_SDK}" android:targetSdkVersion="${targetSdk}" />${network}
  <application
      android:label="${xmlEscape(project.title || project.name)}"
      android:icon="@mipmap/ic_launcher"
      android:hasCode="false"
      android:extractNativeLibs="true">
    <activity
        android:name="android.app.NativeActivity"
        android:exported="true"${locked}
        android:configChanges="orientation|screenSize|smallestScreenSize|screenLayout|keyboard|keyboardHidden|navigation|density|uiMode|locale|layoutDirection|fontScale"
        android:theme="@android:style/Theme.DeviceDefault.NoActionBar"
        android:windowSoftInputMode="adjustResize">
      <meta-data android:name="android.app.lib_name" android:value="${NATIVE_LIB}" />
      <intent-filter>
        <action android:name="android.intent.action.MAIN" />
        <category android:name="android.intent.category.LAUNCHER" />
      </intent-filter>
    </activity>
  </application>
</manifest>
`;
}

const versionOrder = (a, b) => a.localeCompare(b, 'en', { numeric: true });
const newest = dir => (existsSync(dir) ? readdirSync(dir).sort(versionOrder).reverse() : []);

export function androidSdkRoot(env = process.env) {
  // Only `env` decides where to look, so callers can point the search elsewhere.
  const home = env.HOME || env.USERPROFILE;
  const candidates = [
    env.ANDROID_HOME, env.ANDROID_SDK_ROOT,
    env.LOCALAPPDATA && path.join(env.LOCALAPPDATA, 'Android', 'Sdk'),
    home && path.join(home, 'Library', 'Android', 'sdk'),
    home && path.join(home, 'Android', 'Sdk'),
  ].filter(Boolean);
  return candidates.find(p => existsSync(path.join(p, 'build-tools'))) || null;
}

export function findAndroidTools(env = process.env) {
  const sdk = androidSdkRoot(env);
  if (!sdk) throw new BuildError('the Android SDK was not found. Install it (Android Studio or the command-line tools, with build-tools and a platform) and set ANDROID_HOME.');
  const exe = process.platform === 'win32' ? '.exe' : '';
  const buildTools = newest(path.join(sdk, 'build-tools')).map(v => path.join(sdk, 'build-tools', v))
    .find(dir => existsSync(path.join(dir, 'aapt2' + exe)));
  if (!buildTools) throw new BuildError(`no Android build-tools in ${sdk} (install with: sdkmanager "build-tools;35.0.0")`);
  const androidJar = newest(path.join(sdk, 'platforms')).map(v => path.join(sdk, 'platforms', v, 'android.jar')).find(p => existsSync(p));
  if (!androidJar) throw new BuildError(`no Android platform in ${sdk} (install with: sdkmanager "platforms;android-35")`);
  const javaBin = env.JAVA_HOME ? path.join(env.JAVA_HOME, 'bin') : '';
  return {
    aapt: path.join(buildTools, 'aapt' + exe),
    aapt2: path.join(buildTools, 'aapt2' + exe),
    zipalign: path.join(buildTools, 'zipalign' + exe),
    // Run the jar directly: the `apksigner` wrapper is a .bat on Windows.
    apksignerJar: path.join(buildTools, 'lib', 'apksigner.jar'),
    androidJar,
    java: javaBin ? path.join(javaBin, 'java' + exe) : 'java',
    keytool: javaBin ? path.join(javaBin, 'keytool' + exe) : 'keytool',
  };
}

function tool(command, args, options = {}) {
  const r = spawnSync(command, args, { encoding: 'utf8', windowsHide: true, ...options });
  if (r.error) throw new BuildError(`could not run ${path.basename(command)}: ${r.error.message}`);
  if (r.status !== 0) throw new BuildError(`${path.basename(command)} failed:\n${(r.stderr || r.stdout || `exit ${r.status}`).trim()}`);
  return r.stdout;
}

/** The release keystore from the environment, or a locally generated debug one. */
async function signingKey(tools, env) {
  if (env.RENDRIX_ANDROID_KEYSTORE) {
    if (!env.RENDRIX_ANDROID_KEYSTORE_PASSWORD) throw new BuildError('RENDRIX_ANDROID_KEYSTORE needs RENDRIX_ANDROID_KEYSTORE_PASSWORD');
    return { file: path.resolve(env.RENDRIX_ANDROID_KEYSTORE), password: env.RENDRIX_ANDROID_KEYSTORE_PASSWORD, alias: env.RENDRIX_ANDROID_KEY_ALIAS, debug: false };
  }
  const file = path.join(os.homedir(), '.rendrix', 'android-debug.keystore');
  if (!existsSync(file)) {
    await mkdir(path.dirname(file), { recursive: true });
    // The conventional, public Android debug credentials: they protect nothing.
    tool(tools.keytool, ['-genkeypair', '-keystore', file, '-storepass', 'android', '-keypass', 'android', '-alias', 'androiddebugkey', '-keyalg', 'RSA', '-keysize', '2048', '-validity', '10000', '-dname', 'CN=Android Debug,O=Android,C=US']);
  }
  return { file, password: 'android', alias: 'androiddebugkey', debug: true };
}

/** Assemble and sign an APK. Returns `{ out, debugSigned }`. */
export async function writeApk({ out, project, version, runtime, bundle, target, png, config, env = process.env }) {
  const library = await readFile(runtime);
  if (library.subarray(0, 4).toString('latin1') !== '\x7fELF') {
    throw new BuildError(`${runtime} is not an Android shared library (build it with: node scripts/build-mobile-runtime.mjs ${target.key})`);
  }
  const tools = findAndroidTools(env);
  const stage = await mkdtemp(path.join(os.tmpdir(), 'rendrix-apk-'));
  try {
    const assets = path.join(stage, 'assets');
    const res = path.join(stage, 'res', 'mipmap-xxxhdpi');
    const libRel = `lib/${target.abi}/lib${NATIVE_LIB}.so`;
    await mkdir(assets, { recursive: true });
    await mkdir(res, { recursive: true });
    await mkdir(path.join(stage, 'lib', target.abi), { recursive: true });
    await writeFile(path.join(assets, BUNDLE_FILE), JSON.stringify(bundle));
    await writeFile(path.join(res, 'ic_launcher.png'), png);
    await writeFile(path.join(stage, libRel), library);
    const manifest = path.join(stage, 'AndroidManifest.xml');
    const targetSdk = Number(env.RENDRIX_ANDROID_TARGET_SDK) || ANDROID_TARGET_SDK;
    await writeFile(manifest, androidManifest(project, { ...config, version, versionCode: config.versionCode || versionCodeFor(version), targetSdk }));

    const compiled = path.join(stage, 'res.zip');
    const unsigned = path.join(stage, 'unsigned.apk');
    const aligned = path.join(stage, 'aligned.apk');
    tool(tools.aapt2, ['compile', '--dir', path.join(stage, 'res'), '-o', compiled]);
    tool(tools.aapt2, ['link', '-o', unsigned, '-I', tools.androidJar, '--manifest', manifest, '-A', assets, compiled]);
    // aapt records the path as given, so add the library relative to the staging root.
    tool(tools.aapt, ['add', unsigned, libRel], { cwd: stage });
    tool(tools.zipalign, ['-f', '4', unsigned, aligned]);

    const key = await signingKey(tools, env);
    await mkdir(path.dirname(out), { recursive: true });
    const args = ['-jar', tools.apksignerJar, 'sign', '--ks', key.file, '--ks-pass', 'env:RENDRIX_KS_PASS', '--v4-signing-enabled', 'false', '--out', out];
    if (key.alias) args.push('--ks-key-alias', key.alias);
    tool(tools.java, [...args, aligned], { env: { ...env, RENDRIX_KS_PASS: key.password } });
    return { out, debugSigned: key.debug };
  } finally {
    await rm(stage, { recursive: true, force: true });
  }
}

// ----- iOS ------------------------------------------------------------------------------------

export const IOS_MIN_VERSION = '15.0';

function plistValue(value) {
  if (value === true) return '<true/>';
  if (Array.isArray(value)) return `<array>${value.map(plistValue).join('')}</array>`;
  if (typeof value === 'number') return `<integer>${value}</integer>`;
  if (typeof value === 'object') return `<dict>${Object.entries(value).map(([k, v]) => `<key>${xmlEscape(k)}</key>${plistValue(v)}`).join('')}</dict>`;
  return `<string>${xmlEscape(value)}</string>`;
}

export function iosPlist(project, { id, version, orientation = 'any', simulator = false }) {
  const portrait = ['UIInterfaceOrientationPortrait'];
  const landscape = ['UIInterfaceOrientationLandscapeLeft', 'UIInterfaceOrientationLandscapeRight'];
  const orientations = orientation === 'portrait' ? portrait : orientation === 'landscape' ? landscape : [...portrait, ...landscape];
  const entries = {
    CFBundleName: project.name,
    CFBundleDisplayName: project.title || project.name,
    CFBundleIdentifier: id,
    CFBundleVersion: version,
    CFBundleShortVersionString: version,
    CFBundleExecutable: project.name,
    CFBundlePackageType: 'APPL',
    CFBundleInfoDictionaryVersion: '6.0',
    CFBundleSupportedPlatforms: [simulator ? 'iPhoneSimulator' : 'iPhoneOS'],
    CFBundleIconFiles: ['AppIcon.png'],
    LSRequiresIPhoneOS: true,
    MinimumOSVersion: IOS_MIN_VERSION,
    UIDeviceFamily: [1, 2],
    // Without a launch screen iOS runs the app letterboxed at a legacy size.
    UILaunchScreen: {},
    UISupportedInterfaceOrientations: orientations,
  };
  const body = Object.entries(entries).map(([k, v]) => `  <key>${k}</key>${plistValue(v)}`).join('\n');
  return `<?xml version="1.0" encoding="UTF-8"?>\n<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">\n<plist version="1.0">\n<dict>\n${body}\n</dict>\n</plist>\n`;
}

/** Create an iOS .app directory (flat layout). The bundle is a resource, never appended. */
export async function writeIosApp({ appDir, project, version, runtime, bundle, target, png, config }) {
  await rm(appDir, { recursive: true, force: true });
  await mkdir(appDir, { recursive: true });
  const executable = path.join(appDir, project.name);
  await copyFile(runtime, executable);
  await chmod(executable, 0o755);
  await writeFile(path.join(appDir, BUNDLE_FILE), JSON.stringify(bundle));
  await writeFile(path.join(appDir, 'AppIcon.png'), png);
  await writeFile(path.join(appDir, 'Info.plist'), iosPlist(project, { ...config, version, simulator: target.simulator }));
  await writeFile(path.join(appDir, 'PkgInfo'), 'APPL????');
  return { appDir, executable };
}

/**
 * Sign an assembled .app. Simulator builds get an ad-hoc signature; device builds need
 * RENDRIX_IOS_IDENTITY and RENDRIX_IOS_PROFILE. Returns 'adhoc', 'identity' or 'unsigned'.
 */
export async function signIosApp(appDir, target, env = process.env, platform = process.platform) {
  const identity = env.RENDRIX_IOS_IDENTITY;
  const profile = env.RENDRIX_IOS_PROFILE;
  if (!target.simulator && Boolean(identity) !== Boolean(profile)) {
    throw new BuildError('device signing needs both RENDRIX_IOS_IDENTITY and RENDRIX_IOS_PROFILE');
  }
  if (platform !== 'darwin') {
    if (identity && !target.simulator) throw new BuildError('signing an iOS app requires macOS (codesign)');
    return 'unsigned';
  }
  if (target.simulator) {
    tool('codesign', ['--force', '--sign', '-', appDir]);
    return 'adhoc';
  }
  if (!identity) return 'unsigned';
  const stage = await mkdtemp(path.join(os.tmpdir(), 'rendrix-ios-'));
  try {
    await copyFile(profile, path.join(appDir, 'embedded.mobileprovision'));
    // The entitlements a binary may claim are exactly those its provisioning profile grants.
    const decoded = path.join(stage, 'profile.plist');
    const entitlements = path.join(stage, 'entitlements.plist');
    tool('security', ['cms', '-D', '-i', profile, '-o', decoded]);
    await writeFile(entitlements, tool('plutil', ['-extract', 'Entitlements', 'xml1', '-o', '-', decoded]));
    tool('codesign', ['--force', '--sign', identity, '--entitlements', entitlements, appDir]);
    return 'identity';
  } finally {
    await rm(stage, { recursive: true, force: true });
  }
}

/** An .ipa is a ZIP holding `Payload/<Name>.app`. */
export async function writeIpa(appDir, out) {
  await writeFile(out, await zipDirectory(appDir, `Payload/${path.basename(appDir)}`));
  return out;
}
