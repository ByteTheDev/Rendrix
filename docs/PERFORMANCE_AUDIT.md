# Rendrix Performance Audit

Original audit: 2026-11-14; latest measurements recorded here: 2026-12-21 (graphics). Platform: Windows 11,
NVIDIA GeForce RTX 3060, Vulkan, 125% DPI, headless and windowed. All numbers are measurements on this
machine only; macOS/Linux have not been measured.

> **Read this as a chronological log, not a single result.** Each section below is dated and captures the
> numbers from one run (or a small set of runs) at that point in the tree. Later sections supersede earlier
> ones where they overlap, and some runs were contaminated by concurrent builds — those are called out and
> discarded in place. No figure here is a quiet-machine absolute unless explicitly labelled as such. Test
> counts quoted in passing (234 / 375 / 393) are historical observations from different runs, not a current
> count; `cargo test --workspace` on the revision you are building is authoritative. The display-list figures
> quoted throughout (119 items / 1 batch / 773 instances) are observations of the benchmark's 1,000-item
> fixture, not hardcoded constants.

## Executive summary

- **Graphics (2026-12-21, release build, interleaved A/B against 0.6.6):** Canvas 2D scenes take
  3–240 times less time per frame, pages with cached layers 1.5–3.3 times less; DOM scenarios, startup and
  process memory are unchanged. See "Graphics expansion" below.
- **DOM (2026-12-18, non-LTO interleaved A/B):** per-frame whole-tree work outside layout was
  removed; every scenario is 40–66% faster and a one-item text edit is 1.08 ms, under the `< 3 ms`
  goal. See "Per-frame whole-tree work removed outside layout" below; the bullets that follow
  predate it.
- **Interactive scenarios fit a 60 FPS budget (16.7 ms).** Quiet-machine medians (2026-12-10): hover
  1.74 ms, scroll 1.97 ms, a one-item text edit 4.01 ms, add/remove of ten items 3.17 ms, viewport resize
  9.84 ms. 120 FPS (8.3 ms) is met for hover and scrolling; mutations are not under the 3 ms goal, and the
  remaining cost is Taffy re-solving the changed item's siblings — see the 2026-12-10 section.
- **The old whole-tree bottleneck is fixed.** Incremental box generation, stylesheet/`RuleSet` caching and viewport-dependency pruning landed; the remaining mutation cost is the Taffy re-solve plus `InlineContent::key` rehashing, not full box-tree rebuilds.
- **Viewport resize is no longer the worst case** (7.8–10.1 ms in later runs, down from ~36–39 ms): CSS restyle is ~0.35–0.40 ms when no media-dependent rules changed; the residual is Taffy re-solving 9,009 nodes.
- **Cold start, measured quietly, is 99.5 ms to first frame** (median of 5 runs on a machine with no
  other compiler running, 2026-12-10; startup 454.3 ms). The earlier 81.0 ms figure was taken under
  concurrent load and is superseded — see "Quiet-machine baseline" below. Goal `< 200 ms`: met.
- **Idle applications do no work** (no timer/animation/pending change → no frame); an idle frame is GPU-only when one is produced.
- **Executable size:** ~13.8 MB was a historical *packaged app* figure from an older thin-LTO profile. The current profile (fat LTO, one codegen unit, stripped symbols) produced a bare Windows `rendrix-runtime.exe` of 15,877,632 bytes (15.14 MB) on 2026-11-16; no like-for-like A/B of the two profiles exists. See [PERF_BINARY_SIZE.md](PERF_BINARY_SIZE.md). GPU instance buffer grows to the next power of two.

## Measured results (bench)

Command: `cargo run --release -p rendrix-runtime --manifest-path engine/Cargo.toml -- bench 1000` (1000 list items, 9009 DOM nodes, 1000×700 @1×, median of N frames, CPU pipeline + GPU submission/completion, excluding vsync).

| Scenario | total ms | style ms | layout ms | paint ms | GPU ms |
|---|---:|---:|---:|---:|---:|
| Idle frame (nothing changed) | 1.09 | 0.00 | 0.00 | 0.00 | 0.32 |
| Toggle a class on 1 item | 6.92 | 0.06 | 5.25 | 0.17 | 0.52 |
| Change text of 1 item | 8.42 | 0.01 | 6.28 | 0.19 | 0.58 |
| Hover change (pointer moves between items) | 1.03 | 0.03 | 0.00 | 0.00 | 0.31 |
| Scroll by one wheel notch | 1.16 | 0.02 | 0.00 | 0.12 | 0.31 |
| Add + remove 10 items | 7.09 | 0.03 | 5.26 | 0.16 | 0.52 |
| Viewport resize (full restyle + relayout) | 36.12 | 22.72 | 11.62 | 0.19 | 0.57 |
| JS handler: classList.toggle via script | 7.57 | 0.05 | 5.55 | 0.17 | 0.75 |
| Startup (runtime + JS builds DOM + first frame) | 607.2 ms (819.2 ms of it the first frame) | — | — | — | — |
| Last display list | 119 items; GPU batches 1; instances 773 | — | — | — | — |

Source: `engine/crates/rendrix-runtime/src/bench.rs`, `main.rs` (bench command). Numbers vary by several tenths of a millisecond between runs and were measured on one machine.

## Reproduced baseline (HEAD, 2026-11-14, Subagent 5)

Commit `d4740ef`, quiet machine, same setup (Windows 11, RTX 3060, Vulkan, 1000×700 @1×).
Confirms the table above within run-to-run variance. The M0 `shapes`/`restyles`/`layouts`
columns did not exist at this commit (added on `dev` after); dev-tree medians for the new
columns are pending a green tree.

| Scenario | total ms | style ms | layout ms | paint ms | GPU ms |
|---|---:|---:|---:|---:|---:|
| Idle frame (nothing changed) | 1.00 | 0.00 | 0.00 | 0.00 | 0.29 |
| Toggle a class on 1 item | 8.66 | 0.06 | 6.71 | 0.21 | 0.54 |
| Change text of 1 item | 9.24 | 0.01 | 7.42 | 0.21 | 0.53 |
| Hover change (pointer moves between items) | 1.02 | 0.03 | 0.00 | 0.00 | 0.31 |
| Scroll by one wheel notch | 1.22 | 0.02 | 0.00 | 0.15 | 0.31 |
| Add + remove 10 items | 10.12 | 0.04 | 7.72 | 0.24 | 0.58 |
| Viewport resize (full restyle + relayout) | 38.85 | 25.17 | 11.93 | 0.19 | 0.54 |
| JS handler: classList.toggle via script | 7.35 | 0.05 | 5.66 | 0.19 | 0.52 |
| Startup (runtime + JS builds DOM + first frame) | 617.2 ms (796.7 ms of it the first frame) | — | — | — | — |
| Last display list | 119 items; GPU batches 1; instances 773 | — | — | — | — |

Note: one earlier `dev`-tree run on the same machine showed far worse numbers
(resize ~107 ms, toggle ~40 ms), but it ran concurrently with a full-workspace
compilation and against mid-flight uncommitted edits, so it is **not** a baseline —
it is reported to the main agent as a contaminated observation only.

## M0 Criterion medians (quiet runs, 2026-11-14, Subagent 5)

Same machine. Criterion default statistics (100 samples); medians below, intervals in
`target/criterion`. CSS group re-ran quiet after a first attempt overlapped a
workspace compile (the first attempt's `add_stylesheet` median was ~2× inflated —
contention artifact, discarded).

| Bench | Median |
|---|---:|
| `css/parse_bench_stylesheet` (~210-rule sheet) | 316.18 µs |
| `css/ruleset_add_stylesheet` (same sheet) | 148.54 µs |
| `css/compute_style_single` | 2.8654 µs |
| `css/compute_style_9k_tree` | 14.356 ms (~1.6 µs/element) |
| `css/compute_style_ruleset_size/0` | 3.7709 µs |
| `css/compute_style_ruleset_size/500` | 3.5744 µs |
| `css/compute_style_ruleset_size/1000` | 2.6274 µs |

Caveat: the ruleset-size trio is noise-dominated (±1 µs flips order between runs) —
group-order/cache-warmth effects, not a scaling signal. A conclusive scaling claim needs
interleaved same-process measurement. Taffy/text/js/pipeline bench medians are pending
(a green tree, then quiet runs).

## Integrated result (dev, 2026-11-14, main agent)

Same machine/setup. All five subagent tracks + main-agent wiring
(`AppBundle.source_maps`, session map load, `--check-js`, `EngineStats`
shaping signals) integrated; `cargo test --workspace` green (see §Test
results in the final report). `cargo run --release -p rendrix-runtime --
bench 1000`:

| Scenario | total ms | style ms | layout ms | paint ms | GPU ms | shapes | restyles | layouts |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Idle frame | 1.05 | 0.00 | 0.00 | 0.00 | 0.29 | 0.0 | 0.0 | 0.0 |
| Toggle a class on 1 item | 7.19 | 0.05 | 5.44 | 0.18 | 0.45 | 0.0 | 1.0 | 1.0 |
| Change text of 1 item | 7.57 | 0.01 | 5.66 | 0.16 | 0.46 | 2.0 | 1.0 | 1.0 |
| Hover change | 1.03 | 0.03 | 0.00 | 0.00 | 0.30 | 0.0 | 1.0 | 0.0 |
| Scroll one notch | 1.21 | 0.02 | 0.00 | 0.14 | 0.31 | 0.0 | 1.0 | 0.0 |
| Add + remove 10 items | 7.19 | 0.03 | 5.30 | 0.15 | 0.48 | 0.0 | 1.0 | 1.0 |
| Viewport resize | **11.54** | **0.40** | **9.62** | 0.16 | 0.46 | 0.0 | 0.0 | 1.0 |
| JS `classList.toggle` | 5.67 | 0.05 | 4.21 | 0.13 | 0.43 | 0.0 | 1.0 | 1.0 |
| Startup | 627.8 ms (914.2 ms first frame) | — | — | — | — | — | — | — |
| Last display list | 119 items; batches 1; instances 773 | — | — | — | — | — | — | — |

vs HEAD baseline: resize 38.85 → 11.54 ms (style 25.17 → 0.40, restyles
1.0 → 0.0 — P2 stylesheet cache + P3 dependency pruning firing; layout
11.93 → 9.62 is Taffy re-solve of 9k nodes, the retained floor). Resize
<15 ms goal: met. Mutations 7–10 → 5.7–7.6 ms (layout −20–40% from P1
patching + P5 allocation discipline); <3 ms / 120 FPS mutation goal: not
met — residual is per-frame Taffy sync+solve plus `InlineContent::key`
rehashing (follow-ups, not regressions). Hover/scroll/idle ≤1.25 ms
preserved; GPU ≤0.5 ms; display list identical (119/1/773). Startup
unchanged (font-DB cold-start work, R1.3, explicitly deferred).

## Post A3/A4/D2–D4 integration (same machine, main agent)

A3 canvas + A4 workers + D2/D3 wiring integrated (canvas/worker/inspector all
inert when unused: no `<canvas>`, no workers, inspector on-demand only).
`cargo test --workspace`: 234 passed / 0 failed / 2 ignored (documented
follow-ups). `cargo run --release -p rendrix-runtime -- bench 1000`:

| Scenario | total ms | style ms | layout ms | paint ms | GPU ms | shapes | restyles | layouts |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Idle frame | 1.21 | 0.00 | 0.00 | 0.00 | 0.50 | 0.0 | 0.0 | 0.0 |
| Toggle a class on 1 item | 6.98 | 0.05 | 5.24 | 0.17 | 0.71 | 0.0 | 1.0 | 1.0 |
| Change text of 1 item | 6.92 | 0.01 | 4.98 | 0.16 | 0.70 | 2.0 | 1.0 | 1.0 |
| Hover change | 1.23 | 0.03 | 0.00 | 0.00 | 0.50 | 0.0 | 1.0 | 0.0 |
| Scroll one notch | 1.31 | 0.01 | 0.00 | 0.10 | 0.50 | 0.0 | 1.0 | 0.0 |
| Add + remove 10 items | 6.72 | 0.03 | 4.81 | 0.13 | 0.66 | 0.0 | 1.0 | 1.0 |
| Viewport resize | **10.07** | **0.35** | **8.11** | 0.16 | 0.68 | 0.0 | 0.0 | 1.0 |
| JS `classList.toggle` | 6.48 | 0.05 | 4.62 | 0.15 | 0.80 | 0.0 | 1.0 | 1.0 |
| Startup | 588.0 ms (726.2 ms first frame) | — | — | — | — | — | — | — |
| Last display list | 119 items; batches 1; instances 773 | — | — | — | — | — | — | — |

No regressions vs the 11.54 ms table: resize improved further (11.54 → 10.07),
mutations flat-to-better, idle/hover/scroll within run-to-run variance, display
list identical (119/1/773 — canvas adds zero batches when unused).

## Re-measurement note (2026-11-16)

A disk-backed font-database cache and LRU glyph atlas landed after the tables above. Two `bench 1000`
re-runs on the same machine while other work was compiling produced **inconsistent, contention-affected
numbers** (idle 2.05 ms then 5.01 ms, first-frame 970 ms then 1458 ms, total startup 1117 ms then 903 ms —
the latter reporting a first frame longer than the total). These runs are **discarded as contaminated**,
not published as results. The last clean table above remains the reference. Re-run on a quiet machine with
no concurrent builds and replace the startup/first-frame rows before making a cold-start claim.

## Post renderer-fixes run (2026-11-16)

After the renderer correctness/scale work (dynamic 3D uniforms, isolated group opacity, separable blur,
shared image atlas), a release `bench 1000` run on the reference machine produced: idle 1.79 ms, hover
1.54 ms, scroll 3.47 ms, class toggle 4.35 ms, text change 6.93 ms, add/remove 5.14 ms, resize 7.81 ms,
JS toggle 3.68 ms; GPU 0.62–0.78 ms; display list still 119 items / 1 batch / 773 instances. These numbers
are in the same band as the last clean table above (run-to-run variance on this machine is several tenths
of a millisecond and larger under contention); they confirm **no regression** to the ordinary, layer-free
frame path. Startup was 952 ms total with a 782 ms first frame — still a single observation and not a
cold-start conclusion; the font-DB cache work needs a dedicated quiet re-measurement.

## Post dirty-aware sync / incremental collect run (2026-11-16)

After T1 (dirty-aware Taffy sync) and T2 (in-place `LayoutResult` carry-forward) landed, plus
T3's startup instrumentation, a quiet-ish `bench 1000` re-run on the reference machine
(second of two runs; the first was contention-affected and is discarded) produced:

| Scenario | total ms | style ms | layout ms | paint ms | GPU ms | layouts |
|---|---:|---:|---:|---:|---:|---:|
| Idle frame | 1.67 | 0.00 | 0.00 | 0.00 | 0.70 | 0.0 |
| Toggle a class on 1 item | **4.78** | 0.05 | 2.57 | 0.20 | 0.83 | 0.0 |
| Change text of 1 item | **6.19** | 0.01 | 3.77 | 0.15 | 0.88 | 1.0 |
| Hover change | 1.83 | 0.04 | 0.00 | 0.00 | 0.79 | 0.0 |
| Scroll one notch | 4.48 | 0.03 | 2.17 | 0.21 | 0.79 | 1.0 |
| Add + remove 10 items | **6.04** | 0.03 | 3.60 | 0.12 | 0.80 | 1.0 |
| Viewport resize | **9.37** | 0.39 | 6.87 | 0.14 | 0.80 | 1.0 |
| JS `classList.toggle` | **4.69** | 0.05 | 2.39 | 0.21 | 0.80 | 0.0 |

**Interpreting these numbers honestly.** Against the older "Post A3/A4/D2–D4" table
(6.98 / 6.92 / 6.72 / 10.07 / 6.48 ms) these figures look like 7–32% wins. Against the
*more recent* "Post renderer-fixes" run (4.35 / 6.93 / 5.14 / 7.81 / 3.68 ms) several of
them are slightly slower. Both earlier rows are single observations on a machine whose
run-to-run variance is large — an immediately preceding re-run of this benchmark showed
uniformly ~2× higher GPU timings with no code change between them. So the only safe
claim is that the new path is **in the same performance band**, with no measured regression
that rises above the noise floor; the percentage deltas above should not be published as
speedups without an interleaved, quiet-machine A/B.

The structural changes are independent of that noise and are verified by tests:
`layouts = 0.0` for class/JS toggles (no Taffy solve at all, via the paint-only fast path plus
dirty-box plumbing), clean subtrees skipping `to_taffy()` conversion, and unchanged boxes
being carried forward in place instead of rebuilding a ~9,000-entry map. Display list is
unchanged at 119 items / 1 batch / 773 instances. That run reported 393 passing Rust tests (2 pre-existing
ignored), including new equivalence tests for dirty-aware sync and incremental collect; other documents in
this repo record 375 for a similar period, so treat both as historical observations rather than a current count.
A fair A/B needs an interleaved same-process harness, which is a follow-up.

Startup remains the unresolved cost: the new breakdown reports a ~775–1086 ms first frame,
~680–986 ms of which is shaping ~9,985 paragraphs (with font DB load at ~17 ms from cache
and JS DOM construction at ~56–60 ms). The `< 0.2 s` first-frame goal is **not** met; the
shaping count is inherent to the benchmark's unique text and already deduplicated by
`content.key()` and width-bucketing. See `docs/PERF_RESIZE_DESIGN.md` for the resize analysis
and `docs/PERF_BINARY_SIZE.md` for the (unverified) release-profile size work.

## Post cache/nowrap observation (2026-11-18)

Single quiet-machine `bench 1000` run after raising `PARA_CACHE_CAP` to 8192 and collapsing
nowrap widths to one shaping. The scenario table is unchanged within run-to-run variance;
the first-frame numbers moved substantially:

| Metric | Previous reference | This observation |
|---|---:|---:|
| Startup total | 588–952 ms | 670.4 ms |
| First frame (CPU) | 726–1086 ms | 313.0 ms |
| First-frame paragraphs shaped | ~9,985 | 4,017 |
| Frame-1 text cache | not instrumented | 23,051 hits, 4,017 entries |
| Viewport resize | 7.81–10.07 ms | 8.24 ms |

The shape count is the meaningful change: with a cache large enough to hold a first-frame key
set, layout→paint and repeat lookups hit instead of re-shaping evicted entries. The nowrap
normalization does not affect this benchmark (its content uses normal `white-space`). First
frame is still well above the `< 0.2 s` goal, and ~268 ms of its ~286 ms layout time is
shaping; deriving min-content widths from the max-content paragraph instead of shaping at
width 0 remains the next real lever. Treat this as one observation, not a published result —
re-run on a quiet machine before replacing the numbers above.

## Cold start re-measured and cut (2026-11-22, cold-start track)

**Measurement conditions, read first.** All numbers below are medians of 3 `bench 1000` release
runs on the reference machine **while two other agents were building and testing on it** —
they are relative signals under concurrent load, not quiet-machine absolutes; the maintainer
should re-measure quietly after merge. The "before" medians were taken the same way, minutes
earlier, on the same tree state. The working tree also contains the layout track's in-flight
Taffy/boxtree work, so steady-state scenario rows are **not** attributable to this track; the
startup/first-frame rows are (they are dominated by phases the layout track does not touch,
and the new breakdown rows attribute them exactly).

### What the profile showed (evidence before fixing)

- First frame was ~85% text shaping: 416.0 ms total, of which 354.4 ms shaped 4,017
  paragraphs (~2 per unique content: min-content at width 0 + max-content unconstrained).
  Taffy's own solve was ~29 ms (383.4 layout minus the shaping inside it); restyle ~30 ms;
  paint and first GPU submit ≤5 ms.
- A probe built each paragraph twice — fresh full shape vs clone-of-shaped-buffer + re-wrap —
  and compared full glyph geometry: **bit-for-bit identical** (widths, line counts, glyph
  positions, metadata), with the rewrap at ~2–25 µs vs ~12–240 µs per full shape.
- Startup (684.6 ms median) split into: GPU context init **~544 ms** (wgpu instance +
  adapter + device), session construction ~114 ms (font DB 24 + JS DOM 71 + parse/engine),
  renderer pipelines ~28 ms — all strictly serial before this work.

### What landed

1. **Template rewraps** (`rendrix-gfx/text.rs`): the first fully shaped paragraph per content
   is registered as a template; every other width for that content clones its cosmic-text
   `Buffer` and re-wraps (cosmic keeps the shaped `ShapeLine` in a cloned `BufferLine`, and
   `set_size` only re-runs the wrapping). Pinned bit-for-bit by
   `rewrap_is_measurement_identical` over wrapping/CJK/hard-break/multi-size content.
   `shape_count` now counts full rustybuzz shapes; new `rewrap_count` counts rewraps.
2. **First-frame parallel prewarm**: after the first box build the engine collects every
   inline content (`rendrix-core` hook, first frame only) and `TextSystem::prewarm_parallel`
   shapes them across worker threads (each with its own `FontSystem` from a cloned font DB,
   deterministic) plus the width-0 variant by rewrap, inserting both under the exact cache
   keys Taffy will query. Below 16 fresh contents it no-ops; worker failure degrades to
   on-demand shaping. Identity pinned by `prewarm_parallel_matches_on_demand_and_leaves_hits`.
3. **Font DB loads on a background thread** (disk cache or full system scan), started in
   `TextSystem::new()`, joined at the first font use — overlapping DOM parse + JS eval
   instead of blocking startup. A dead loader falls back to a synchronous load.
4. **Headless driver overlap** (`rendrix-runtime/headless.rs`): `Session::new` (CPU-only) now
   runs while the GPU context + renderer initialize on a worker thread. The **windowed**
   driver keeps serial init (surface/event-loop/a11y ordering, untestable headless from this
   track) — adopting the same overlap there is a noted follow-up.

### Before/after (medians of 3, concurrent load, `bench 1000`)

| Metric | Before | After | Note |
|---|---:|---:|---|
| Startup (Headless::new) | 684.6 ms | **419.5 ms** | session + font DB now hide under GPU init |
| First frame (CPU) | 416.0 ms | **81.0 ms** | goal `< 200 ms` met; worst of 3 runs was 94.9 ms |
| — first Taffy layout | 383.4 ms | 14.5 ms | measurements hit the prewarmed cache |
| — shaping work | 354.4 ms / 4,017 full shapes | 228.5 ms cumulative / 2,008 full + 2,009 rewraps | executed in **~37–42 ms wall** across workers |
| — first parallel prewarm | — | 37.2 ms | new phase between box build and Taffy |
| — first restyle | 30.2 ms | 24.8 ms | unchanged path, run-to-run variance |
| Font DB load | 24.1 ms (serial) | 14.7 ms (background) | off the startup path entirely |
| JS DOM construction | 71.3 ms | 65.1 ms | unchanged |
| Other setup (GPU init + parse + engine) | 586.2 ms | 339.7 ms | remaining startup floor is wgpu init |
| First GPU submit | 3.3–4.4 ms | 3.3–4.3 ms | unchanged |
| Display list | 119 items / 1 batch / 773 instances | identical | pixels unchanged |

Full-scan robustness check: with `RENDRIX_NO_FONT_CACHE=1` (no disk cache) the background
full system scan (54 ms that run, OS-warm) stays fully hidden under GPU init + JS eval.

The `< 0.2 s` first-frame goal is **met** for this benchmark under load. Startup's remaining
~340 ms is almost entirely wgpu adapter/device initialization — the next lever is GPU-context
work (or deferring first-frame GPU work), which is outside the text/startup track. Re-measure
quietly before publishing absolutes.

## Pipeline cost breakdown

- `Engine::update` in `engine/crates/rendrix-core/src/lib.rs`: refresh_rules → sweep GC → take dirty → restyle → tick_motion → (if needed) box tree build (`boxtree::Builder::build_root`) → Taffy layout (`TaffyEngine::layout`) → paint (display list).
- Idle: `has_pending_changes`/`needs_update` false → returns `UpdateInfo { repainted: false }` with no work; no frame produced by scheduler.
- Restyle is incremental for attribute/class/inline-style (dirty subtrees) and for hover/active/focus and child-list changes only the element itself, descending when computed style changed or stylesheet has non-local state/structural selectors.
- Layout results are incremental (Taffy keeps its tree between frames), and box generation is now patched
  per dirty subtree rather than rebuilt wholesale; Taffy still re-solves the affected layout tree.

## Bottleneck analysis

### Architectural vs implementation-level

1. **Box generation — fixed at the audit, now incremental.** The audit observed a ~5 ms whole-tree
   `build_root()`; boxes are now kept per element and dirty subtrees are patched (ROADMAP R1.1). This is no
   longer the dominant mutation cost.
2. **Full restyle on viewport change — fixed at the audit.** The audit observed ~23 ms of reparse and full
   restyle; stylesheet/`RuleSet` caching and viewport-dependency pruning (R1.2) reduced CSS work to
   ~0.35–0.40 ms on a static sheet.
3. **Cold start.** The ~0.75 s figure was measured before the font-DB disk cache, LRU glyph atlas, template
   rewraps, parallel prewarm and background font load. The 2026-11-22 section below reports an 81.0 ms first
   frame under concurrent load; a quiet-machine absolute is still unmeasured.
4. **Glyph atlas eviction — fixed at the audit.** The 2048×2048 atlas now uses LRU recycling rather than a
   full clear (R1.4; `renderer.rs`), so the one-frame stale-glyph risk from a full clear is gone.
5. **CPU-to-GPU transfer.** `queue.write_buffer` for instances + globals each frame; `write_texture` for glyph uploads. Measured GPU ~0.3–0.8 ms. Not a bottleneck today. For large UIs, instance buffer reallocation to next power of two is fine.
6. **Memory allocations.** Per-frame `Vec` allocations in flatten/paint were reduced by the allocation
   discipline work (P5); the retained per-mutation floor is Taffy sync/solve plus `InlineContent::key`
   rehashing, not a whole box-tree allocation.
7. **Frame pacing.** `PresentMode::AutoVsync`, `desired_maximum_frame_latency: 2`, `ControlFlow::Wait`/`WaitUntil`. Idle does no work. Good.
8. **Executable size.** The current release profile uses fat LTO, one codegen unit and `strip = "symbols"`
   (`engine/Cargo.toml`); the bare Windows runtime measured 15,877,632 bytes on 2026-11-16. The ~13.8 MB
   figure is a historical packaged-app measurement under the old thin-LTO profile — not a comparable A/B.
   See [PERF_BINARY_SIZE.md](PERF_BINARY_SIZE.md).
9. **Large application interfaces.** 9,009 nodes measured; hover ~1.0–1.8 ms, mutation ~4.4–8.4 ms across
   runs. Scaling beyond ~10k nodes is unmeasured; O(n) style/layout walks are the expected wall.

## Existing benchmarks

- `engine/crates/rendrix-runtime/src/bench.rs` (invoked by `rendrix-runtime bench <N>`): pipeline scenario benchmark with style/layout/paint/GPU breakdown. This is the primary benchmark.
  - Startup breakdown (additive, does not change the scenario table): separates font-DB load (`rendrix_gfx::text::last_font_db_load_nanos` / `last_font_db_cache_hit`), JS DOM construction (`rendrix_runtime::session::last_script_run_nanos`), and first-frame phases (restyle / box build / Taffy layout / text shaping / display paint latched in `EngineStats::first_*`, plus first GPU submit). These are distinct fields for a quiet-machine run to attribute cold start; the printed value is a single observation and is **not** a publishable number. Shaping time is snapshotted from `TextSystem::shape_nanos`. The first-frame shaping count is also reported.
- M0 counters in `bench.rs`: per-scenario medians of newly shaped paragraphs (`TextSystem::shape_count` deltas) and engine `restyles`/`layouts` deltas, alongside the CPU columns. `Renderer::atlas_evictions()` is public, but the harness does not print it; Taffy's `last_new_nodes`/`last_restyled_nodes` are public on `TaffyEngine` but are not exposed through `Engine`. See blockers below.
- Criterion micro-benches (dev-only, `criterion` dev-dependency, never shipped):
  - `rendrix-css/benches/css.rs`: `Stylesheet::parse`, `RuleSet::add_stylesheet`, `compute_style` single + 9k tree, ruleset-size scaling.
  - `rendrix-core/benches/engine.rs`: full rebuild of the 9k tree, class/text mutations, static-sheet resize, display-list traversal.
  - `rendrix-layout/benches/taffy.rs`: `TaffyEngine::layout` on 9k boxes, fixed vs varying widths.
  - `rendrix-gfx/benches/text.rs`: paragraph cache hit vs miss, wrapped measure.
  - `rendrix-js/benches/js.rs`: `call_global`, `__native` round-trip (`document.documentElement`), DOM fanout, task pump.
  - `rendrix-runtime/benches/pipeline.rs`: scripted `Session` frames (no GPU) + per-scenario allocated-byte deltas via a dev-only counting allocator.
  - Node: `packages/cli/bench/transpile.bench.mjs` (`transpileModule` single file + 200-module `buildApp`).
- Allocation/shape assertions live in `engine/crates/rendrix-runtime/tests/regression.rs` (idle/hover budgets, cache hit-rate); SA-track regression tests (dynamic import e2e, restyle equivalence, box determinism, dialog mock-op, ws validation) live there too, with `#[ignore]`d BLOCKERs for unlanded P1/G1/A5/A7 APIs.
- Rust unit tests in crates include micro-level assertions but no timing benchmarks (`#[bench]` absent).
- CLI tests measure build times incidentally (~20–600 ms) but are not performance benchmarks.

## Quiet-machine baseline, mutation attribution and two whole-tree walks removed (2026-12-10, RENA-15)

**Conditions.** Windows 11, RTX 3060, Vulkan, 1000x700 @1x, commit `eafa28a` plus this change, release
build, `CARGO_BUILD_JOBS=2`, **no other compiler running** (`tasklist | findstr rustc.exe` empty for the
whole sequence). The box had been under three concurrent builds for ~50 minutes before this window, so
this is the first genuinely quiet run of the benchmark in this tree. Five baseline and five optimised
runs were **interleaved** (baseline, optimised, baseline, …) so both sides share the same load and
thermal state; medians of the five below. The two binaries are otherwise identical apart from this
change.

### Where a mutation actually spends its time

The bench table now splits the `layout` column into `box` (box generation) and `taffy` (Taffy sync +
solve), and `taffy` again into `sync` (box→Taffy conversion), `solve` (Taffy's own compute) and
`collect` (geometry re-read). It also prints a `csv,` line per scenario so runs can be compared by
parsing rather than by eye.

Before this change, on a quiet machine, "change text of 1 item" at 1,000 items / 9,009 nodes cost
**4.44 ms** total, split as: layout 1.91 (box 0.14 + Taffy 1.77, of which solve 1.31), paint 0.22,
GPU 0.84, and ~1.3 ms of frame envelope that is not engine work at all.

Two corrections to earlier sections of this document:

- **`InlineContent::key` rehashing is not a cost.** The key is memoized per `InlineContent`
  (`OnceLock`, `rendrix-layout/src/lib.rs`), so a frame hashes at most once per text item it rebuilds —
  one item here. The earlier claim that it was part of the residual was never measured and is wrong.
- **The residual is the Taffy solve, and it scales with the number of *siblings* of the change, not
  with the number of changed nodes.** One text edit deep in a row re-solves the whole 1,000-item flex
  column: measured solve time is 0.16 ms at 100 items, 1.03 ms at 1,000 and 4.32 ms at 3,000.

### What changed

Two post-passes ran on every layout and walked the entire box tree even when they provably could not
change anything:

1. The `float`/`clear` re-arrange pass (`apply_float_clear`), which now runs only when some live
   computed style actually floats or clears.
2. Taffy's mixed-`calc()` probe (`has_calc_in_tree`), which now runs only when some live computed style
   carries a `calc()` dimension.

Both conditions are counted as styles are written, replaced and retired (`Engine::style_floats` /
`Engine::style_calcs`, incremented in `restyle_subtree` including `::before`/`::after`, decremented when
a style is replaced, freed or detached). The counts are exact, not a heuristic: the passes still run
whenever a float, a clear or a `calc()` exists anywhere, and a float added or removed several frames
later re-arms or retires them. `float_and_calc_style_counters_gate_the_post_passes` and
`float_added_later_still_re_arranges` pin that behaviour.

### Before / after (medians of 5 interleaved runs each)

| Scenario | before ms | after ms | Δ | after: layout (of which Taffy) | paint | GPU |
|---|---:|---:|---:|---:|---:|---:|
| Idle frame | 1.99 | **1.78** | −11% | 0.00 | 0.00 | 0.74 |
| Toggle a class on 1 item | 2.68 | **2.36** | −12% | 0.25 (0.00) | 0.20 | 0.79 |
| Change text of 1 item | 4.44 | **4.01** | −10% | 1.41 (1.08) | 0.22 | 0.84 |
| Hover change | 2.04 | **1.74** | −15% | 0.00 | 0.00 | 0.75 |
| Scroll one notch | 2.31 | **1.97** | −15% | 0.01 | 0.17 | 0.76 |
| Add + remove 10 items | 3.98 | **3.17** | −20% | 0.82 (0.62) | 0.20 | 0.78 |
| Viewport resize | 10.67 | **9.84** | −8% | 6.82 (6.82) | 0.22 | 0.86 |
| JS `classList.toggle` | 2.31 | **2.15** | −7% | 0.16 (0.00) | 0.18 | 0.77 |

Every scenario improved and none regressed, which is what removing work that scales with node count
should look like. The display list is unchanged (119 items / 1 batch / 773 instances).

### Honest status of the `< 3 ms` mutation goal

**Not met.** A one-item text edit is 4.01 ms median after this change (3.17 ms for add/remove of ten
items). Of those 4.01 ms, 1.08 ms is Taffy re-solving the 1,000-item flex column, 0.84 ms is GPU
submission, and ~1.3 ms is `frame()` envelope (JS tick, `after_layout`, pointer bookkeeping) that no
layout work touches. Removing the re-solve is not a local change: Taffy 0.9 clears the caches of every
ancestor when any descendant is marked dirty, and re-runs a dirty flex container's algorithm over all of
its children, so a deep edit re-solves the container no matter how small the change is. It needs either
a set of `compute_child_layout`-level defensive caches upstream, or a vendored patch — a dependency
decision, not an implementation detail.

### Quiet cold start

Same window, same binary: **first frame 99.5 ms median** (samples 91.5, 92.1, 99.5, 100.5, 118.0),
**startup 454.3 ms median** (409.5–526.3). This replaces the 81.0 ms concurrent-load figure as the
number to quote for this machine: the goal (`< 200 ms`) is met with margin, and the quiet number is
*larger* than the loaded one because the loaded runs had a warmer font cache, not a faster frame.

## Per-frame whole-tree work removed outside layout (2026-12-18)

**Conditions.** Same machine (Windows 11, RTX 3060, Vulkan, 1000x700 @1x). Both binaries built with
the *non-LTO* release overrides (`CARGO_PROFILE_RELEASE_LTO=false`, 16 codegen units) so the A/B
could be rebuilt quickly; absolute numbers are therefore not comparable with the fat-LTO tables above,
only the before/after ratio is. Five baseline and five optimised runs were **interleaved**; medians of
the five below. Another agent's build was running on the machine for part of the window, which
interleaving spreads over both sides. "Before" is `f52163f7` plus the bench change described below,
so both sides measure the same thing.

### What the profile showed

Timing every step of `Session::frame` showed that after a DOM mutation, most of the frame was not
style, layout or paint at all:

- **`sync_focus` (~0.6 ms per DOM change).** `modal_scope` walked all 9,009 nodes looking for
  `aria-modal`, on every frame whose `tree_epoch` moved.
- **The JS `afterTask` hook (~0.35 ms per task after a detach).** `nodesFreed` → native
  `take_freed` → `Document::collect_garbage`, a whole-arena mark-and-sweep with two full-size
  allocations, ran after *every* JS task once anything had been detached. A frame runs several tasks.
- **The canvas upload pass (~0.3 ms every rendered frame, windowed too).** `doc_canvases` walked the
  whole document for `<canvas>` elements before each render, through `depth_first`, which allocated
  a child vector per node. This was being counted in the bench's `GPU` column.
- **Box patching (~25 µs per patched unit).** Each lookup of a unit in the box tree was a whole-tree
  DFS, run several times per unit.
- **Viewport resize sync (1.3 ms).** A viewport-only resize reuses every box, but passed no dirty
  hint, so the Taffy sync re-converted all ~9k boxes.

### What changed

1. `Document::collect_garbage` inspects only the trees holding a node that was created, detached or
   released since the last sweep (each such event records the node). A detached tree can only become
   garbage through one of those events, so the freed set is the same as the full sweep's;
   `garbage_collection_matches_a_full_sweep` checks that against a reference whole-arena sweep.
2. `Document::depth_first` follows the sibling/parent links with no per-node allocation, and the new
   lazy `Document::walk` lets `getElementById`/`querySelector` stop at the first match.
3. Sticky `Document::has_aria_modal` / `has_canvas` flags (set when such an attribute or element is
   first created, never cleared) let `modal_scope` and the canvas pass skip their walks in documents
   that never had either. A stale `true` only costs the old walk.
4. Box-unit lookups in `patch_tree_with_units` descend along the DOM ancestors of the unit (box ids
   are node ids), falling back to the exhaustive search when that misses.
5. A viewport-only resize hints the root box to the Taffy sync; the sync's source-`Arc` check still
   re-syncs any box whose style changed. `viewport_only_resize_syncs_the_root_and_matches_a_fresh_layout`
   pins both the one-node sync and the geometry.
6. Layout maps keyed by box id (`LayoutResult.boxes`, the Taffy node cache, the collect sets) and the
   paragraph cache use an Fx-style integer hasher (`rendrix_layout::IdHasher`) instead of SipHash.
   The keys are engine-generated integers, so DoS resistance buys nothing there.

**Bench methodology fix.** Each scenario now calls `settle` first. Previously the 150 ms
`transition` left running by the class-toggle scenario was still running during the next scenarios,
adding ~30 animating units to each of their frames. Once frames got faster it showed up as phantom
box work in "hover". The "before" column below includes this fix too.

### Before / after (medians of 5 interleaved runs, non-LTO build)

| Scenario | before ms | after ms | Δ | CPU (total − GPU column) |
|---|---:|---:|---:|---:|
| Idle frame | 0.66 | **0.33** | −51% | 0.03 → 0.02 |
| Toggle a class on 1 item | 1.69 | **0.67** | −61% | 1.00 → 0.33 |
| Change text of 1 item | 2.79 | **1.08** | −61% | 2.00 → 0.71 |
| Hover change | 0.72 | **0.40** | −44% | 0.05 → 0.04 |
| Scroll one notch | 0.86 | **0.48** | −44% | 0.17 → 0.15 |
| Add + remove 10 items | 2.67 | **0.94** | −65% | 1.89 → 0.60 |
| Viewport resize | 8.58 | **5.11** | −40% | 7.50 → 4.56 |
| JS `classList.toggle` | 1.74 | **0.59** | −66% | 0.94 → 0.26 |
| Startup | 423.9 | 429.6 | +1% (noise) | |
| First frame | 90.8 | 88.1 | −3% (noise) | |

The `GPU` column also halved (e.g. idle 0.64 → 0.30 ms). The renderer did not change: that column
times `Headless::render_timed`, which includes the canvas walk from item 3. The display list is
unchanged (119 items / 1 batch / 773 instances).

**`< 3 ms` mutation goal: met on this build** (text edit 1.08 ms, add/remove of ten items 0.94 ms). What is
left of a text edit is mostly Taffy re-solving the 1,000-item flex column (~0.43 ms); of a resize,
Taffy's own solve (~3.0 ms, of which ~0.35 ms is text measurement). Neither moves without the
upstream Taffy cache change described in the 2026-12-10 section. Re-measure on a fat-LTO build on a
quiet machine before quoting absolutes.

## Graphics expansion, 0.6.7 against 0.6.6 (2026-12-21)

**Conditions.** Windows 11, RTX 3060, Vulkan, headless at 1x, fat-LTO release builds of both versions. "0.6.6" is the
release commit with only the benchmark command added. Three runs of each, interleaved; every number is
the median of the three runs' medians (or p95, p99). Up to 200 frames per scenario after ten warm-up frames.
Reproduce with `rendrix-runtime bench graphics`. A frame is the script that draws, the engine's frame, and
submission **including the wait for the GPU to finish**.

| Scenario | median ms | p95 ms | p99 ms | CPU ms | submit + GPU ms |
|---|---:|---:|---:|---:|---:|
| Canvas 2D, 10,000 shapes, 1280×720 | 92.5 → **25.0** | 97.3 → 26.4 | 97.7 → 28.5 | 88.5 → 23.8 | 3.90 → 0.83 |
| Canvas 2D, 50,000 shapes, 1280×720 | 366 → **119** | 375 → 121 | 378 → 125 | 362 → 118 | 3.91 → 1.23 |
| Canvas 2D, 60 large gradients, 1920×1080 | 22.0 → **2.92** | 23.8 → 3.49 | 25.3 → 3.69 | 13.8 → 0.75 | 8.13 → 2.15 |
| Canvas 2D, one small change, 1920×1080 | 2.08 → **0.39** | 2.92 → 1.91 | 3.15 → 2.02 | 0.08 → 0.05 | 1.98 → 0.34 |
| `putImageData` 512×512 | 277 → **1.17** | 282 → 2.73 | 286 → 2.89 | 275 → 0.77 | 2.17 → 0.40 |
| Canvas 2D, 1,000 text labels | 16.9 → **3.84** | 18.6 → 4.88 | 19.9 → 5.10 | 13.0 → 2.96 | 3.86 → 0.52 |
| 4 canvases, 1,000 shapes each | 49.3 → **10.4** | 53.0 → 11.8 | 53.8 → 12.5 | 45.5 → 9.63 | 3.58 → 0.58 |
| DOM, Canvas 2D and 3D together | 17.0 → **3.75** | 18.3 → 4.78 | 19.5 → 5.10 | 12.1 → 2.88 | 4.82 → 0.72 |
| 40 translucent cards, one changes | 3.24 → **1.33** | 4.09 → 2.31 | 4.37 → 2.48 | 0.56 → 0.47 | 2.66 → 0.86 |
| 40 translucent cards, all fade | 5.42 → **3.58** | 6.50 → 4.32 | 7.18 → 4.80 | 2.50 → 2.50 | 2.77 → 0.93 |
| 40 translucent cards, redrawn unchanged | 2.69 → **0.82** | 3.50 → 1.65 | 3.65 → 1.78 | 0.04 → 0.03 | 2.64 → 0.78 |
| Create, draw and destroy a session | 301 → 302 | 325 → 330 | | | |

New in 0.6.7, so without a baseline:

| Scenario | median ms | p95 ms | p99 ms |
|---|---:|---:|---:|
| 3D scene alone, 600×340 | 0.55 | 2.05 | 2.19 |
| WebGPU compute, 1M floats × 64 steps, copied in and out | 3.01 | 3.83 | 3.99 |
| WebGPU, 100,000 instances, one draw | 0.60 | 2.02 | 2.18 |
| Animated shader on 8 elements | 0.51 | 1.34 | 1.49 |

Where it comes from and where it stops:

- Shapes, gradients and images are shaded on the GPU and nothing is uploaded except spans and glyphs.
  50,000 shapes still take 118 ms: over 95 % of that is JavaScript and computing coverage on the CPU, so this case
  is **not** interactive. The same number of instances through WebGPU takes under a millisecond.
- `putImageData` used to pass pixels as a list of numbers; it now passes the buffer.
- Fading cards get cheaper on the GPU only. The 2.5 ms of style, layout and display list are as before.
- Draw calls: one per canvas in the shape scenarios (four with four canvases). 40 cards are 41 draws in 42 passes:
  each cached layer is still composited in a pass of its own.
- Renderer textures: 32 MB of atlases in every scenario, 47 MB with 40 cards (layers and the cache).
- GPU time by itself comes from timestamp queries through DevTools and is not part of this table.

**No DOM regression.** `bench 1000`, three interleaved runs, medians in ms (0.6.6 → 0.6.7): idle 0.42 → 0.29, class
toggle 1.21 → 1.24, text edit 2.00 → 1.94, hover 0.40 → 0.41, scroll 0.93 → 0.91, add and remove ten items
1.85 → 1.66, resize 5.59 → 5.65, toggle from script 1.27 → 1.22. First frame, eight alternating pairs:
124.9 → 123.9; startup: 423.9 → 431.5, with ranges that overlap (421–437 and 417–441). Peak working set of `examples/app-counter`
headless: 215 → 216 MB.

**Found while measuring.** One solid fill and one radial gradient in the same draw hung the GPU on this driver, because
the coverage loop had no constant bound. The loop is now a bounded binary search and a test draws that
combination. An earlier run suggested that 3D had become slower (5.1 → 10.9 ms); that build had the same loop, and with the fix the scene takes 0.7 ms.

## What has not been measured

- macOS/Linux performance (untested platform).
- A quiet-machine *phase* breakdown of cold start: the total and first frame are now quiet (99.5 ms /
  454.3 ms, 2026-12-10) but the per-phase rows in `StartupBreakdown` were not captured in that window.
- Large-interface scaling beyond 9009 nodes.
- Text shaping cost isolated (paragraph hit/miss Criterion benches exist; no published machine medians here).
- Atlas pressure (`Renderer::atlas_evictions()` is public, but the harness does not report it). Texture memory
  is reported by `bench graphics`.
- Damage tracking in a real window: tests check its pixels and its counters, no benchmark times it.
- The graphics work on any GPU other than the RTX 3060.
- Multi-frame animation cost over time.
- Per-scenario allocation bytes on the reference setup (harness records them; no published medians here).

## Recommendations (measurement, not implementation)

- Criterion benches for CSS parsing/cascade, engine and box build, Taffy layout, text, JS and the full
  pipeline already exist (see "Existing benchmarks"); the remaining work is to publish quiet-machine
  medians, not to add the harnesses.
- A per-scenario counting allocator already records allocated-byte deltas; publish medians from a quiet run.
- Measure on a second machine/GPU to validate portability of the ~1 ms idle claim.
- Measure with 50k+ nodes to expose O(n) limits.
- Interleave A/B runs in one process before publishing percentage speedups; the current run-to-run variance
  on the reference machine is large enough to invert conclusions.
- Do not optimize before measuring; the interactive 60 FPS targets are met, the mutation <3 ms target is not.
