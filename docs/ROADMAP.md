# Rendrix roadmap

**Status reviewed: 2026-12-14.** This page records verified open work and points to the source of truth for
implemented features. It replaces earlier milestone notes and test counts that no longer describe the
current checkout. The latest tagged/released version documented here is 0.5.3; consult [CHANGELOG.md](../CHANGELOG.md)
for shipped changes and [COMPATIBILITY.md](COMPATIBILITY.md) for feature-level status and test evidence.

## Current priorities

1. **Validate desktop platforms and accessibility in practice.** CI runs engine tests on Windows, macOS and
   Linux, but GPU-visible manual runs are recorded only for Windows x64. No manual Narrator, NVDA,
   VoiceOver or Orca pass is recorded. Follow [RELEASE_CHECKLIST.md](RELEASE_CHECKLIST.md) and
   [A11Y_CHECKLIST.md](A11Y_CHECKLIST.md), then record the OS, hardware, build and results.
2. **Verify web-target behavior in browsers.** The WebGL2 fallback has a native downlevel-limits pixel test,
   but no recorded browser run without WebGPU. Browser-backed WebSocket, Workers and persistent storage,
   import cycles and runaway-script interruption remain open; see [COMPATIBILITY.md](COMPATIBILITY.md).
3. **Measure scaling on more than one machine.** The published performance numbers are single-machine
   observations. Add a quiet-machine cold-start measurement, 50k+ node coverage and a second machine/GPU
   before treating them as general performance claims.
4. **Close high-value compatibility gaps.** Current documented gaps include WOFF2, vertical text and box
   layout, full table and float behavior, validation bubble UI, and spatially varying masks. Prioritize based
   on target applications and add tests with each implementation.
5. **Check the experimental React adapter's real-runtime integration.** Existing project docs report one
   integration failure, but that report predates this status review and has not been rerun here. Verify the
   current test before treating it as a confirmed live failure or promoting the adapter.
6. **Improve developer inspection.** `--inspect` produces a JSON snapshot; an interactive overlay or
   devtools protocol has not been implemented.

## Known scope limits

- Rendrix is an application runtime, not a browser. It does not promise full HTML/CSS/JavaScript parity or
  isolate hostile code; see [SAFETY.md](SAFETY.md).
- The 3D scene API is experimental, not a full 3D engine. Media playback is not implemented.
- Android and iOS support is experimental. CI emulator/simulator smoke checks do not replace device
  validation; see [MOBILE.md](MOBILE.md).
- Packaging targets beyond Windows x64 are compile-checked or cross-packaged, not all hardware-verified.

## Verification notes

The compatibility matrix and tests beside the implementation are authoritative for feature support. CI
configuration is in [.github/workflows/ci.yml](../.github/workflows/ci.yml). This review updated documentation
against the checked-in source and release notes; it did not execute the test suite or manually run platform,
screen-reader or browser checks. Do not infer a fresh pass/fail result from this page.
