# Native module SDK implementation report

## Scope and decisions

This is a desktop preview targeting 0.7.0. The existing workspace release version remains unchanged.
Applications opt in through nativeModules. The CLI builds a per-project Rust launcher that registers
trusted ABI entry points and checks the application bundle before exposing them to QuickJS.
The ordinary runtime has no dynamic discovery mechanism. This preserves the existing Chromium-free
renderer and avoids trusting a library path supplied by an arbitrary app bundle. The launcher
currently embeds the expected bundle for comparison in addition to the packaged trailer. This
duplicates app data and adds startup work, especially for large assets.

ABI 1 uses a synchronous request and borrowed response callback, with a session instance per open.
The QuickJS adapter owns conversion and completion delivery. Native tasks use dedicated bounded
background threads, cooperative cancellation and timer polling. Existing dedicated workers are
separate JS contexts and receive no module registry. JS bindings use UTF-8 JSON for control values
and a raw byte lane for buffers. Calls involving records and numbers still incur serialization.
See the [guide](NATIVE_MODULES.md) for the trust boundary, lifetimes and public interface.

## Changed files by responsibility

- engine/Cargo.toml and Cargo.lock register four new crates under engine/crates.
  rendrix-native-abi defines the request layout and include/rendrix.h and rendrix.hpp.
  rendrix-native provides type conversion, resources, lifecycle and dispatch.
  rendrix-native-macros generates function, module and record interfaces.
  rendrix-native-host owns inspection, loading, QuickJS conversion, jobs and tests/bridge.rs.
- rendrix-js/Cargo.toml and src/{quickjs,engine_trait,runtime}.rs add optional installation
  and diagnostic access. rendrix-runtime/Cargo.toml and src/{session,main,inspector}.rs
  integrate the launcher, session checks and snapshots.
- packages/cli/bin/rendrix.mjs and src/app/{build,commands,native,native-types}.mjs plus
  native-bridge.js implement project discovery, CLI commands, typing, packaging and restart.
  packages/cli/test/native.test.mjs covers metadata, authorization, binary headers and declarations.
- examples/native/{math,image,resource,events,c,cpp,app} contain the independently built
  examples and typed walkthrough. scripts/native-e2e.mjs tests packaged execution, static C/C++
  linkage and rejection of modified inputs. scripts/native-bench.mjs runs release measurements.
- README.md, CHANGELOG.md, packages/cli/README.md, docs/COMPATIBILITY.md, this report,
  the SDK guide and the [measurement file](native-windows-x64.json) document the work.

## Verification

Windows x64, Rust 1.98.0 MSVC, MinGW GCC/G++, Node 26.15.1, RTX 3060 via Vulkan.
Only the Windows host was exercised. Results are local, without a remote CI run.

| Check | Result |
| --- | --- |
| cargo test --workspace --manifest-path engine/Cargo.toml | 693 passed, 3 ignored |
| CLI, tooling and adapter tests | 79, 22 and 11 passed respectively |
| Native host | QuickJS lifecycle, GC, concurrent admission, shutdown, cancellation, ABI, initialization, argument, isolation and buffer cases passed |
| Native application | All six modules executed. Release package with Rust math linked statically and five DLLs passed its scripted assertion. Inspector showed zero pending tasks and handles at snapshot |
| Alternate package | Static Rust, C and C++ plus three Rust DLLs passed. Modified bundle and DLL were rejected |
| Rendering walkthroughs | Counter, React, Solid and Vue passed. The rotating cube pixel check failed at step 7 on the branch release. It passed in one main release run. Debug results varied. Cause unresolved |
| WPT subset | 17/18 in the branch debug and main release runs. Both reported x=96 instead of 100 in table-sections-caption-col |
| Native analysis | GCC and G++ compiled both examples with -fanalyzer -Wall -Wextra -Werror. Miri was unavailable on stable. No dynamic sanitizer coverage |

The initial workspace run stopped at missing rustdoc. The new crates now follow the workspace's
doctest-disabled convention. No doctests were run. No runtime or rendering assertions were removed.
The WPT runner used temporary output paths to leave the historical report intact.

## Release measurements

Baseline was the local main checkout at feaab58aa96014bbaf1dff5d8bcc2e74cc312e74.
The engine subtree was clean. The comparison used the same Rust toolchain and release profile.
Four alternating runs of the 1,000-item pipeline benchmark produced these medians in milliseconds.
The sample is small and startup varies substantially. These measurements cannot establish
a speedup or rule out performance regressions.

| Scenario | Main | SDK branch, feature off |
| --- | ---: | ---: |
| Startup | 542.72 | 527.84 |
| First frame | 172.56 | 157.07 |
| Idle frame | 0.397 | 0.389 |
| Scroll | 1.327 | 1.205 |
| Add/remove ten items | 2.486 | 2.510 |
| Resize | 7.787 | 7.226 |

Both ordinary release executables were 22,436,352 bytes. The demo launcher was 22,665,728
bytes, including linked math, schema and reference bundle. The packaged executable was
22,688,621 bytes plus 1,847,925 bytes across five DLLs, excluding the inventory.
The launcher difference is specific to this app.

For the native-only operations main has no equivalent API. Median of four release demo runs,
including JS wrapper costs and with tracing disabled.

| Operation | Median |
| --- | ---: |
| C zero-argument call | 2.01 µs |
| Rust addition | 2.78 µs |
| Two records and a record result | 6.04 µs |
| 256-byte round trip | 3.55 µs |
| 1 MiB round trip | 632.62 µs |
| Counter creation and disposal | 5.73 µs |
| Dispatch four async jobs | 0.303 ms |
| Entire headless demo process, including GPU setup and async assertions | 695.76 ms |

Each four-job run delivered 60 progress events and observed 36 animation-frame callbacks
over roughly 162 ms. This measures timer-based work. Isolated module startup, per-callback
latency and rendering under sustained CPU-intensive computation remain unmeasured.

### Reproduction

Build a release runtime from main and retain it separately. Build this branch's ordinary
release runtime, then run these commands from the repository root with dependencies installed.

```sh
node packages/cli/bin/rendrix.mjs build examples/app-3d
node packages/cli/bin/rendrix.mjs package examples/native/app
node scripts/native-e2e.mjs
node scripts/native-bench.mjs PATH_TO_MAIN_RUNTIME engine/target/release/rendrix-runtime.exe examples/native/app/dist/NativeDemo.exe
```

## Remaining release work

- Test Linux and macOS, add mobile and cross-target workflows, verify native signing,
  installers and reproducible builds. The current component inventory omits transitive
  dependencies. Generated launchers require a source checkout and local compilers.
- Review ABI stability across toolchains, strengthen schema validation, add sanitizer runs,
  and address the unresolved cube walkthrough before release.
- Extend the binary lane beyond one argument, add more direct primitive conversions,
  and support general callback arguments and long-lived event producers beyond job progress.
- Permissions currently validate declarations and expose capability bits. No privileged
  native host services or OS isolation are provided. Trusted libraries can bypass flags.
  Hash verification assumes an installation directory protected from concurrent changes.
- Diagnostics count input bytes and handles. They do not measure all native allocations,
  retain historical initialization failures or measure asynchronous execution latency.
  Library mappings last for the process. Shutdown does not forcibly terminate native code.
- Further engineering is needed to eliminate duplicate bundle storage, limit accumulated
  development artifacts, and verify release behavior across repeated rebuilds.
