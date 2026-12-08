import fs from 'node:fs';

const read = (p) => fs.readFileSync(p, 'utf8');
const write = (p, s) => fs.writeFileSync(p, s);

// ---------------------------------------------------------------- COMPATIBILITY.md
{
  const p = 'docs/COMPATIBILITY.md';
  let s = read(p);
  const oldRow = '| `<video>`/`<audio>` | ❌ | Not implemented |';
  if (!s.includes(oldRow)) throw new Error('compatibility row not found');
  const rows = [
    '| `<audio>` (media element API) | 🟡 | `HTMLAudioElement`, and the media half of `HTMLVideoElement`, decode and play WAV, FLAC, Ogg Vorbis, MP3 and AAC-in-MP4 through the new `rendrix-media` crate (pure-Rust decoding via symphonia 0.5, MPL-2.0). `src` takes a bundled asset path, a `data:` URL or an `http(s)` URL (the last under `permissions.network`; bundled assets and `data:` URLs need no permission). Properties: `src`/`currentSrc`, `play()` (rejects with `NotSupportedError` when the resource cannot play), `pause()`, `load()`, `currentTime` (read and seek), `duration`, `volume`/`muted`/`loop`, `paused`, `ended`, `readyState`, `networkState`, `error` (`MediaError.code`), `canPlayType`, `preload`/`autoplay`/`controls` (reflected only). Events: `loadstart`, `loadedmetadata`, `canplay`, `canplaythrough`, `play`, `pause`, `timeupdate`, `seeking`, `seeked`, `ended`, `error`. **The clock is the output device\'s consumed-frame count**, not a timer, so `currentTime` is monotonic while playing and lands exactly on a seek target; tests drive it through an in-memory sink and never open a device. Output is WASAPI/CoreAudio/ALSA through cpal on Windows, macOS and Linux desktop; Android, iOS and the web target build and run the clock but make no sound yet (a `play()` there reports an actionable `error`). Approximations: no native controls widget; `play()` settles on request rather than on the first rendered frame; `timeupdate` every 0.25 s of media time; a seek is sample-accurate for PCM/WAV and packet-trimmed for other containers; sample-rate conversion to the device rate is linear interpolation with no anti-aliasing filter; `volume` is applied by the output stage, so a muted element still advances its clock |',
    '| `<video>` (pictures) | ❌ | The element, its media API and its audio track work (the `<audio>` row above applies), but no video frame is decoded or painted: `videoWidth`/`videoHeight` stay `0` and nothing is composited. Inline video needs a video decoder — see R6.3 |',
  ];
  s = s.replace(oldRow, rows.join('\n'));
  write(p, s);
  console.log('compatibility updated');
}

// ---------------------------------------------------------------- ROADMAP.md
{
  const p = 'docs/ROADMAP.md';
  let s = read(p);
  const oldRow = '| R6.3 Media playback (`<video>`/`<audio>`) | Not started |';
  if (!s.includes(oldRow)) throw new Error('roadmap row not found');
  s = s.replace(
    oldRow,
    '| R6.3 Media playback (`<video>`/`<audio>`) | Audio half landed: `rendrix-media` (pure-Rust decoding, device-driven playback clock) and the `HTMLAudioElement`/`HTMLMediaElement` API with events. Not started: video frame decoding and painting, which needs a video decoder decision (ffmpeg-class native build vs. a narrower H.264 path) before it is scheduled |',
  );
  write(p, s);
  console.log('roadmap updated');
}

// ---------------------------------------------------------------- CHANGELOG.md
{
  const p = 'CHANGELOG.md';
  let s = read(p);
  if (s.includes('### Added') && s.startsWith('# Changelog')) {
    const entry = `# Changelog

## Unreleased

### Added
- **Media playback, audio half (`<audio>`, R6.3):** a new \`rendrix-media\` crate decodes audio in pure
  Rust (symphonia: WAV, FLAC, Ogg Vorbis, MP3, AAC-in-MP4) and plays it through an \`AudioSink\` with two
  backends — a real OS device (cpal: WASAPI, CoreAudio, ALSA) and an in-memory sink used by headless runs
  and every test, so CI never opens audio hardware. \`HTMLMediaElement\`/\`HTMLAudioElement\`/
  \`HTMLVideoElement\` exist with the web platform's surface: \`src\` (bundled asset, \`data:\` URL or
  \`http(s)\`), \`play()\`/promise rejections, \`pause()\`, \`load()\`, \`currentTime\` (seek-accurate),
  \`duration\`, \`volume\`/\`muted\`/\`loop\`, \`paused\`, \`ended\`, \`readyState\`, \`networkState\`,
  \`error\`/\`MediaError\`, \`canPlayType\`, and the \`loadstart\`/\`loadedmetadata\`/\`canplay\`/
  \`canplaythrough\`/\`play\`/\`pause\`/\`timeupdate\`/\`seeking\`/\`seeked\`/\`ended\`/\`error\` events.
  Playback time is driven by the output device's consumed frames, not a timer.
- Linux builds of the engine now need ALSA headers (\`libasound2-dev\`); CI installs them.

`;
    s = s.replace('# Changelog\n\n', entry);
    write(p, s);
    console.log('changelog updated');
  } else {
    console.log('changelog: unexpected shape, skipped');
  }
}

// ---------------------------------------------------------------- CI: ALSA for Linux legs
{
  const p = '.github/workflows/ci.yml';
  let s = read(p);
  s = s.replaceAll('sudo apt-get install -y libx11-dev libxkbcommon-dev libwayland-dev libxcb1-dev mesa-vulkan-drivers libudev-dev', 'sudo apt-get install -y libx11-dev libxkbcommon-dev libwayland-dev libxcb1-dev mesa-vulkan-drivers libudev-dev libasound2-dev');
  s = s.replaceAll('sudo apt-get install -y gcc-${{ matrix.cross }} g++-${{ matrix.cross }} libudev-dev', 'sudo apt-get install -y gcc-${{ matrix.cross }} g++-${{ matrix.cross }} libudev-dev libasound2-dev');
  write(p, s);
  console.log('ci updated');
}
