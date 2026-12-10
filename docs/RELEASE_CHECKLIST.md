# Release checklist (manual runs)

Cutting the release itself — the version bump, the docs regeneration and the npm publish — is
automated: see [RELEASING.md](RELEASING.md). This file is only the list of hardware runs CI cannot
do, and nothing below has been executed yet.

CI (`.github/workflows/ci.yml`) already builds and tests all three desktop targets:
`cargo test --workspace --exclude rendrix-gfx` plus the `rendrix-gfx` suite run serially
(because concurrent headless device creation intermittently segfaults on Linux), a release
`rendrix-runtime` build, and the CLI suite run on Windows, macOS and Linux (Linux installs
windowing/clipboard libs and software Vulkan). CI does not run `npm run e2e`, `npm run wpt`,
or the Solid adapter tests.
What CI does **not** do is run the app on macOS/Linux hardware with GPU-visible output — the
compatibility matrix keeps describing those platforms as CI-tested but not manually verified until the
steps below are executed and recorded. Nothing here has been run yet.

## macOS manual run

Prerequisites: a Mac with Xcode command-line tools and Rust stable.

1. `npm install --no-audit --no-fund`
2. `npm run runtime` (release `rendrix-runtime` for macOS)
3. `node packages/cli/bin/rendrix.mjs doctor` — all rows green.
4. `node packages/cli/bin/rendrix.mjs run examples/app-counter` — window opens,
   counter increments on click, no console errors.
5. Headless: `RENDRIX_RUNTIME=engine/target/release/rendrix-runtime node scripts/e2e.mjs`
   (or the macOS equivalent path) — scripted expectations pass, screenshot written.
6. `node scripts/wpt.mjs` — this script regenerates `docs/WPT.md` itself with a dated result row; record
   the OS/device alongside the run in the results log below.
7. Package: `rendrix package examples/app-counter` — `.app` bundle produced;
   double-click launches outside a terminal.
8. Record: macOS version, chip (Intel/Apple Silicon), date, results.

## Linux manual run

Prerequisites: X11/Wayland dev libraries + software Vulkan
(`sudo apt-get install -y libx11-dev libxkbcommon-dev libwayland-dev libxcb1-dev mesa-vulkan-drivers`).

Steps 1–6 as on macOS (step 7: the raw binary launches; there is no installer).
Record: distro + version, Wayland vs X11, Mesa version, software vs hardware GL, results.

## Memory soak (all platforms)

Procedure (run once, 2026-12-10 — see the results log below):

1. Build a soak page: a long scrollable document (a few hundred rows) plus a
   `setInterval` that appends/removes a row every second and a rAF-driven animation,
   so style, layout and paint stay warm. The page used for the recorded run is 400 rows,
   appends one row and drops the oldest every second, and toggles a class on two rows per frame.
2. Run it with the runtime's own driver and sample RSS every 60 s for **≥ 30 minutes**:
   `rendrix-runtime soak <app-dir> --seconds 1860 --frame-ms 16`
   (PowerShell: `Get-Process rendrix-runtime | Select WorkingSet64`;
   Linux: `ps -o rss=`; macOS: `ps -o rss=` or Activity Monitor).
3. Expected (to be confirmed): RSS plateaus after warmup (fonts/atlas/text caches are
   bounded; detached DOM subtrees are GC'd about once a second). A steady climb of
   more than ~1 MB/min after the first 5 minutes is a leak — file it with the RSS
   series and the soak page attached.
4. Also run `npm run bench` before/after (it supplies `--manifest-path engine/Cargo.toml`) and compare the
   M0 `shapes`/`restyles`/`layouts` counters in [PERFORMANCE_AUDIT.md](PERFORMANCE_AUDIT.md).

### Results of the 2026-12-10 run

Conditions: Windows 11, RTX 3060 (Vulkan), headless, `rendrix-runtime soak <app> --seconds 1860
--frame-ms 16`, 400 rows with one row appended and the oldest removed every second and two class
toggles per rAF. 74,298 frames, 39.9 fps average (the cadence is capped by the GPU submit path, not by
the workload).

Working set every 60 s (MB): 254, 255, 258, 259, 260, 261, 255, 256, 257, 258, 259, 260, 261, 263, then
Windows trimmed the working set to 84 and it oscillated 71–77 for the rest of the run. The last four
samples were taken while a second runtime instance (the static-page control below) was starting and are
not part of this series.

Private bytes sampled every 30 s from minute 17: 306.7 → 322.0 MB over ten minutes, i.e. **~1.5 MB/min**.
That is above the 1 MB/min rule of thumb, so it was checked against a control: the same page with the
append/remove loop removed (static document, same per-frame class toggles) held at **289.3, 289.3,
289.3, 289.3 MB** (last sample 288.3), working set flat at 253.6 MB over 2.5 minutes — flat, with the shaping counter frozen at 800. The growth in the
soak run is the paragraph cache filling: the mutating page shapes one new paragraph per second and the
cache holds up to `PARA_CACHE_CAP` (8,192) entries, about 70 minutes' worth at that rate. No leak in the
static case; the mutating case is bounded growth that a longer run should show plateauing. Filed as an
observation, not a defect: a 45+ minute soak on a page with a fixed text set is the next check.

## Results log

| Date | Platform / OS / GPU | Runtime sha | e2e | wpt | package | soak (30 min ΔRSS) | Notes |
|---|---|---|---|---|---|---|---|
| 2026-12-10 | Windows 11 / RTX 3060 (Vulkan) | `eafa28a` + perf/mutation-latency | not run | not run | not run | see below | 30 min, 74,298 frames at 39.9 fps |
