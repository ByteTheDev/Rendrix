# Native modules for Rendrix 0.7 (preview)

**Treat native packages, source builds, manifests and their dependencies as trusted machine code.**
Building, checking, testing and inspecting a project can execute build scripts, library initializers
and module code. Review the project first. In-process code can read process memory, call OS APIs,
crash the app or ignore cancellation. Permission flags constrain cooperation with Rendrix. They
cannot isolate native code. Use a separate OS-sandboxed process for untrusted computation.

## Run the reference application

Use a Rendrix checkout with workspace dependencies installed, a Rust desktop toolchain and a C/C++
compiler. The CLI uses Node during development. Packaged applications use QuickJS and the native
renderer directly. On Windows the C examples use MinGW GCC and G++ and the Rust build uses MSVC.
Set CC and CXX to GCC-compatible compiler executables when necessary. Set RENDRIX_ENGINE to the
absolute engine source directory if the CLI is installed separately.

```sh
node packages/cli/bin/rendrix.mjs run examples/native/app --headless --script examples/native/app/e2e.json
node packages/cli/bin/rendrix.mjs package examples/native/app
```

The demo imports six packages. It passes numbers, optional arguments, an array, records and
typed-array subviews, converts a PNG with Rust's image crate, cancels a task, handles progress,
disposes a counter twice, checks invalid access and calls both C and C++.

## Create a module outside this checkout

With the CLI on PATH, run the following in a trusted development directory.

```sh
rendrix native init my-math rust
cd my-math
rendrix native check
rendrix native inspect
rendrix native test
rendrix native types
rendrix native build --release
rendrix native package
```

The Rust template refers to the SDK by absolute path. For a portable source package, vendor
rendrix-native, rendrix-native-macros and rendrix-native-abi as sibling directories and adjust
the dependency. The crates do not require the engine workspace. Keep the rlib and cdylib crate
types and the dynamic feature. Link the rlib with that feature disabled. The macro exports
the C symbol when the dynamic feature is enabled. Use Rust edition 2021.

```rust
use rendrix_native::prelude::*;

#[rendrix_export]
fn add(a: f64, b: f64) -> f64 { a + b }

#[rendrix_export]
async fn invert(mut data: NativeBuffer, task: Task<'_>) -> Result<NativeBuffer, NativeError> {
    for chunk in data.0.chunks_mut(4096) {
        if task.cancelled() { return Err("cancelled".into()); }
        for byte in chunk { *byte = !*byte; }
    }
    Ok(data)
}

#[rendrix_module]
fn initialize(module: &mut Module) {
    module.export(add);
    module.export(invert);
}
```

The registration function runs for inspection and when opening a session. Keep it deterministic
and side-effect free. Use module.lifecycle(open, close) for per-instance effects. The open function
returns Result<(), NativeError>. A successful open gets one close after the last outstanding call.
Provide an explicit return type even for unit. Names are exported as written. Task is injected
and omitted from TypeScript. Exports become registration functions in Rust. Keep reusable logic
in ordinary functions.

## Authorize and import

Add an entry to the application's rendrix.json for each trusted module. Paths resolve from the
project directory. A module outside the app directory avoids accidental asset inclusion.

```json
{
  "name": "Example",
  "nativeModules": {
    "my-math": { "path": "../my-math", "link": "static", "allow": [] }
  }
}
```

```ts
import { add, invert } from "my-math";
console.log(add(10, 20));
const job = invert(new Uint8Array([10, 20]));
const unsubscribe = job.onProgress(value => console.log(value));
job.then(bytes => console.log(bytes)).catch(console.error).finally(unsubscribe);
// Call job.cancel() to request cancellation.
```

The CLI derives JS and declaration files from the inspected export table. Project checking maps
package names to generated declarations under .rendrix/types. The bundler supplies ordinary ES
modules. For IDEs install the generated npm package or map the declarations in tsconfig paths.
An ordinary runtime has no native registry. Use rendrix run, dev or package with the project.
A native build produces an app-specific launcher plus the bundle. Keep the launcher paired with
its exact bundle. Development changes restart the process. Shared libraries stay mapped until exit.

### Type and error contracts

* Use f64, i32, u32, String, bool, (), Vec<f64>, Option<T>, serde_json::Value or NativeBuffer.
  Trailing Option arguments may be omitted. Null maps to None. Structured calls use UTF-8 JSON,
  so cycles, BigInt, NaN, infinities and lossless 64-bit integers are outside the contract.
* Derive serde::Serialize, serde::Deserialize and NativeRecord on named structs with ordinary
  JSON fields. See [math](../examples/native/math/src/lib.rs). Fields use their Rust names.
  NativeRecord has no support for generics, custom Serde representation or nested binary data.
  The native_type! macro is an escape hatch for explicitly describing other Serde types.
* Module metadata supports primitive constants, numeric enum maps and class definitions.
  See [resource](../examples/native/resource/src/lib.rs) for the constructor, getter, method
  and dispose mapping. The generator hides implementation functions from package exports.
  Handles are local numeric table keys. Never persist them or rely on their secrecy.
  Task::with holds the resource mutex during the closure. Keep it short and avoid reentry.
  Each module instance holds up to 1,024 resources. Dispose in a finally block. QuickJS
  FinalizationRegistry provides best-effort cleanup, with session close as a fallback.
* Return Result<T, NativeError> for recoverable failures. A module error becomes a thrown
  Error or promise rejection with code and message. TypeScript cannot declare thrown types.
  Argument conversion and host failures may throw ordinary JS errors. Rust panics are caught
  for unwinding builds. Aborts, native faults and foreign exceptions are outside this protection.

### Buffers, callbacks and threads

One top-level binary argument is supported. Pass an ArrayBuffer or any typed view. A full-span
view uses the underlying buffer, a subview copies the addressed region, and elements retain their
native byte representation. The module sees raw bytes, independent of the view's element type.

* Rust &[u8] borrows immutable input for the call only. Synchronous calls borrow QuickJS storage
  directly. No JS execution or buffer detachment is permitted during the borrow.
* NativeBuffer owns a Vec copy, can be mutated and drops normally. For asynchronous calls the
  host first copies input into thread-owned storage. Borrowing this snapshot avoids another copy.
* Output slices are borrowed until emit returns. The host copies once into a Vec and transfers
  that allocation to a QuickJS ArrayBuffer. The JS result is a Uint8Array. Neither side frees
  the other's allocations. Empty and absent buffers are distinct.
* Each input lane and terminal packet has a 32 MiB limit. Apply separate decoded-size limits,
  as in [image](../examples/native/image/src/lib.rs). JSON serialization may allocate before
  the bridge checks size. SDK code cannot bound a plugin's internal allocations.
* Async exports run on background threads using pollster. Futures requiring a particular
  executor need their own runtime. Up to eight jobs per instance and 32 active worker threads
  per process are admitted. Saturation rejects new work. A 4 ms JS timer polls completion.
  The host queues up to eight progress packets of at most 64 KiB each, dropping excess progress.
  Each listener runs on the owning JS thread. Exceptions in listeners go to the console.
  Use progress for transient updates, the result for reliable data. See [events](../examples/native/events/src/lib.rs).
* Cancellation is cooperative. The worker must check Task::cancelled. The promise rejects
  when the worker returns. Context teardown cancels jobs and drops receivers. No worker holds
  QuickJS values. A noncooperating call can retain native state and its worker until process exit.

## C and C++

Run `rendrix native init my-c c` or `rendrix native init my-cpp cpp`. The CLI builds module.c
or module.cpp and supplies [rendrix.h](../engine/crates/rendrix-native-abi/include/rendrix.h)
and [rendrix.hpp](../engine/crates/rendrix-native-abi/include/rendrix.hpp). Follow the standalone
[C](../examples/native/c/module.c) and [C++](../examples/native/cpp/module.cpp) implementations.
ABI 1 uses the platform C calling convention, native size_t, pointer alignment and fixed-width
tags. Check abi and size before using the request. Reject unknown operations. Extend the struct
only at the end, and negotiate incompatible changes through a new versioned entry symbol.

DESCRIBE emits JSON with abi and an ordered exports array. Each entry includes name, args
(pairs of parameter name and TS type), result and async. OPEN sets a non-null instance pointer.
CALL uses a zero-based export index and a JSON argument array with a null binary placeholder.
Emit one JSON, BYTES or ERROR packet. An error carries code and message. Use EVENT for progress
and HANDLE_OPEN / HANDLE_CLOSE with empty slices for accounting. Do not retain any request,
callback or slice. Calls on one instance may overlap. CLOSE releases the instance on the thread
of the last owner. Catch exceptions before returning to C.

## Distribution, permissions and troubleshooting

The required native.json fields are name, version (three decimal components), language
(rust, c or cpp), abi (1), license and permissions. Supported permission names are network,
filesystem and gpu. The app must explicitly allow each true flag. Network additionally needs
the app network grant, filesystem needs a nonempty read or write list. GPU requests are denied.
Task::capabilities reports network bit 0 and filesystem bit 1. ABI 1 grants no filesystem,
network or GPU service callbacks. Use normal permission-checked Rendrix APIs from JS.
The flags never enforce OS access on a native module.

Prefer static source linking. Dynamic mode uses DLL, SO or dylib files on matching desktop
hosts. The CLI checks image headers and requires the inspector to load the library. The launcher
pins SHA-256 and schema, loading only named adjacent sidecars. Keep the installation directory,
dependencies and OS search paths trusted and non-writable by attackers. Hash checking and opening
are separate operations. The loader cannot prevent a concurrent replacement or audit transitive
system libraries. On Windows the loader searches the DLL directory and System32 for dependencies.

Native package writes an npm-ready dist/<platform>-<arch> directory. Distribute it with npm pack
or your own tooling. Set link to dynamic, path to the installed package directory and sha256
in the app entry to the independently reviewed artifact digest. To require a signature, set
publicKey in the app entry to the trusted Ed25519 public PEM and signature in native.json to a
base64 signature over the exact binary. This authenticates the binary only. Independently pin
and review the manifest. Application packaging emits a native component inventory beside the
executable. Static inspection hashes describe the probe builds, not the final linked code.
Use the existing application signing workflow for the distribution. Ship all sidecars.

Set RENDRIX_NATIVE_TRACE=1 before starting the runtime and pass --inspect snapshot.json.
The nativeModules array includes versions, capability bits, outstanding jobs, resource counts,
input byte totals and synchronous microseconds. Initialization errors and leaked handles are
reported on stderr. Check the target, dependency availability, ABI and hash before diagnosing
a load failure. Regenerate the package and declarations after any schema change.

Desktop host builds only. No mobile, web, worker-context, cross-target, universal Mach-O or NSIS
workflow is supported in this preview. C/C++ builds assume one translation unit. Static builds
also need a host-loadable inspection artifact. No automatic registry, hot unloading, arbitrary
JS function argument transport or full allocator tracking is provided.

