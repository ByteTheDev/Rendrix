import fs from 'node:fs';
const read = (p) => fs.readFileSync(p, 'utf8').replace(/\r\n/g, '\n');

// ---------------------------------------------------------------- COMPATIBILITY.md
{
  const p = 'docs/COMPATIBILITY.md';
  let s = read(p);
  const oldRow = s.split('\n').find((l) => l.startsWith('| `<video>` (pictures) |'));
  if (!oldRow) throw new Error('video row missing');
  const row =
    '| `<video>` (pictures) | ❌ | The picture path is in place and tested: a decoded frame becomes a GPU texture keyed by the element, paints through the same quad as `<img>` (intrinsic size from the frame, `object-fit` honoured, border radii, clips, opacity), and a new frame repaints without re-solving layout (measured at 1280×720: ~3 µs median paint per picture, first picture ~+25 µs for its one layout). What is missing is the decoder: no video codec is compiled into this build, so a real file plays its audio track only, `videoWidth`/`videoHeight` stay `0` and nothing is composited. Frames reach the engine through `Engine::set_video_frame` (used by the decode-ahead pipeline and by tests, which run a generated frame source). The decoder is the pending decision in R6.3 |';
  s = s.replace(oldRow, row);
  fs.writeFileSync(p, s);
  console.log('compatibility updated');
}

// ---------------------------------------------------------------- ROADMAP.md
{
  const p = 'docs/ROADMAP.md';
  let s = read(p);
  const old = s.split('\n').find((l) => l.startsWith('| R6.3 Media playback'));
  if (!old) throw new Error('roadmap row missing');
  const row =
    '| R6.3 Media playback (`<video>`/`<audio>`) | Audio half landed: `rendrix-media` (pure-Rust decoding, device-driven playback clock) and the `HTMLAudioElement`/`HTMLMediaElement` API with events. Video: the frame pipeline landed (decode-ahead worker, per-element GPU texture, `<img>`-equivalent paint with intrinsic size and `object-fit`, paint-only invalidation) and is tested with a generated frame source; a video decoder is not chosen yet — the open decision is a pure-Rust H.264 path (OpenH264, BSD) versus a native FFmpeg build across the packaging targets |';
  s = s.replace(old, row);
  fs.writeFileSync(p, s);
  console.log('roadmap updated');
}

// ---------------------------------------------------------------- CHANGELOG.md
{
  const p = 'CHANGELOG.md';
  let s = read(p);
  if (s.includes('video picture path')) {
    console.log('changelog: already present');
  } else {
    const anchor = '  Playback time is driven by the output device\'s consumed frames, not a timer.';
    if (!s.includes(anchor)) throw new Error('changelog anchor missing');
    const add = [
      anchor,
      '- **`<video>` picture path (R6.3):** a decoded frame becomes the element\'s GPU texture',
      '  (`Engine::set_video_frame` → `Renderer::upload_video`, one texture per element however many',
      '  frames play) and paints through the same quad as `<img>`, so intrinsic size, `object-fit`,',
      '  border radii, clips and opacity all apply. The first picture re-solves layout once; later',
      '  pictures are paint-only (~3 µs median at 1280×720). A decode-ahead worker paces frames to the',
      '  playback clock and drops late ones. No video codec is compiled in yet, so a real file still',
      '  plays only its audio track — that decoder is the open R6.3 decision.',
    ].join('\n');
    s = s.replace(anchor, add);
    fs.writeFileSync(p, s);
    console.log('changelog updated');
  }
}
