# Rendrix roadmap

This page tracks open work on the current branch. See the [0.6.0 release notes](../RELEASE.md) and
[changelog](../CHANGELOG.md) for shipped changes, and [COMPATIBILITY.md](COMPATIBILITY.md) for
feature-level status and test evidence.

## Current priorities

1. **Validate desktop platforms and accessibility in practice.** CI runs engine tests on Windows, macOS and
   Linux, but GPU-visible manual runs are recorded only for Windows x64. No manual Narrator, NVDA,
   VoiceOver or Orca pass is recorded. Follow [RELEASE_CHECKLIST.md](RELEASE_CHECKLIST.md) and
   [A11Y_CHECKLIST.md](A11Y_CHECKLIST.md), then record the OS, hardware, build and results.
2. **Verify web-target behavior in browsers.** Chromium has a recorded SwiftShader WebGPU smoke run, and
   the WebGL2 fallback has a native pixel test under downlevel limits. Run the fallback in a browser
   without WebGPU and exercise a browser on a physical GPU. Browser-backed WebSockets, dedicated workers
   and storage have landed. Static import cycles and runaway-script interruption remain open.
3. **Measure scaling and reduce mutation latency.** The [performance audit](PERFORMANCE_AUDIT.md)
   records a quiet-machine median of 99.5 ms to first frame and 4.01 ms for a one-item text edit. Add
   50k+ node coverage and repeat the measurements on another machine and GPU. Reaching the 3 ms
   mutation goal depends on reducing the work Taffy does when a descendant invalidates a container.
4. **Close high-value compatibility gaps.** Prioritize rotated glyph runs in vertical writing modes,
   float interaction across containing blocks, percentage columns in auto-width tables and CSS mask
   sizing and positioning based on target applications. See the compatibility matrix for coverage.
5. **Improve developer inspection.** `--inspect` produces a JSON snapshot, and `--devtools` adds a live
   element picker, box model, computed styles and engine statistics. An attachable devtools protocol
   remains open.

## Known scope limits

- Rendrix is an application runtime with partial HTML, CSS and JavaScript coverage. See
  [SAFETY.md](SAFETY.md) for the execution and permissions model.
- The experimental GPU scene path supports instancing, shadows, PBR and static glTF. Animation and
  skinning remain open.
- Desktop audio and progressive H.264/MP4 video playback have landed. Mobile and web still lack a
  video decoder, and fragmented MP4, HLS and subtitles remain open across targets.
- Android and iOS support is experimental, with emulator and simulator smoke coverage. Device
  validation remains open. See [MOBILE.md](MOBILE.md).
- Packaging targets beyond Windows x64 have compile or cross-packaging coverage. See the
  [release checklist](RELEASE_CHECKLIST.md) for hardware verification.

## Verification notes

The compatibility matrix and tests beside the implementation describe feature coverage. The
[adapter guide](ADAPTERS.md) lists the recorded headless walkthroughs for React, Solid and Vue, including
React's passing 16-step real-runtime matrix. Those adapter runs were local. See the
[CI workflow](../.github/workflows/ci.yml) for the current automated checks and run the suites on
the revision you are building for current results.
