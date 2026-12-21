# Safety and permissions

**Rendrix runs your application's code with the privileges of the user who starts it, plus a small set of
capability checks. It is not a sandbox for hostile code.** Only run applications you trust.

## What is enforced

| Capability | Default | How it is enforced |
|---|---|---|
| Network (`fetch`, `EventSource`, TCP/UDP, DNS) | **denied** | `permissions.network` in `rendrix.json`. When `permissions.network_allowlist` is non-empty, outbound hosts must match an exact host or `*.suffix` wildcard (otherwise rejected). WebSocket loopback (`localhost`, `127.0.0.1`, `::1`) remains allowed for local tests. |
| Network servers (`rendrix.net.createServer`, `http`, `ws`) | **denied** | Requires `permissions.network_server: true`. |
| File reads / writes (`rendrix.fs`) | **denied** | Paths are canonicalised and checked against `permissions.fs_read`/`fs_write`; dangling symlinks are rejected. ZIP/TAR extraction also rejects `..` traversal, absolute paths, drive prefixes, link entries, and payloads exceeding archive size limits. |
| Process spawning (`rendrix.process.spawn`) | **denied** | Requires `permissions.process: true` and passes argv directly with no shell. Optional `permissions.process_allowlist` restricts executable names/paths; `cwd` must lie inside `permissions.fs_read`. |
| Environment variables (`rendrix.env`) | **denied** | Scoped by `permissions.env_read` and `permissions.env_write` allowlists (`["*"]` grants all). |
| External SQLite databases (`rendrix.db.open`) | **denied** | `:memory:` and app-private KV/IndexedDB storage are permitted; filesystem database paths and backups require `permissions.db: true` plus `permissions.fs_read`/`fs_write` containment. |
| OS keychain (`rendrix.credentials`) | **denied** | Requires `permissions.keychain: true`. Reports unsupported honestly when no platform keychain backend is available. |
| Startup / protocol / file-association registration | **denied** | Requires `permissions.background_service: true`. |
| Screen / media capture flags | **denied** | `permissions.screen_capture` and `permissions.media_capture` default to `false`. |
| Relative `fetch`, images, fonts, stylesheets | bundled assets only | `DirAssets` and bundle assets reject `..` segments. |
| Remote script/module loading | **do not exist** | The build refuses `http(s):`/`node:` imports; the module loader only reads the bundle. |
| Runtime permission narrowing & auditing | enabled | `rendrix.permissions.revoke(name)` narrows live permissions (never escalates). `rendrix audit` scans manifests and sources for overbroad permissions, `eval`, insecure `http://`, and possible hardcoded secrets. |

Covered by tests: `filesystem_access_is_permission_gated`, `expansion.rs` (`fs_sys_db_kv_idb_permissions_and_window_commands`, `web_platform_streams_compression_channels_urlpattern_and_crypto`, `devtools_exposes_diagnostics_resources_memory_and_permissions`), `crypto_ext::tests`, `fs_ext::tests`, `sys::tests`, `net::tests`, `db::tests`, and `packages/cli/test/platform-expansion.test.mjs`.

## What is not enforced

* The execution budget is a liveness guard, not a sandbox: native QuickJS interrupts a task after 5 s (configurable via `permissions.max_execution_ms`) and reports it as an error, and memory is capped at 1 GiB (configurable via `permissions.max_memory_mb`) with a 2 MiB stack. Workers are separate JS contexts in the same process. On the experimental wasm target there is no execution-budget interrupt.
* QuickJS and native crates are not hardened against malicious inputs; treat untrusted images, fonts, archives, and HTML as a risk.
* Scripts can read the whole bundle and their own `localStorage`/KV databases (unencrypted SQLite files in the user data directory by default; use `rendrix.kv.encrypt`/`decrypt` for AES-256-GCM + PBKDF2 authenticated records).
* A bundle appended to an executable is not automatically signature-verified at launch. Signing helpers and `rendrix verify <exe>` (trailer + SHA-256 check) plus `rendrix.security.verifyEd25519` are available for opt-in verification.
* `crypto.getRandomValues` uses the OS CSPRNG via bulk `ring`/`getrandom` calls. `SubtleCrypto` supports `digest` (SHA-1/256/384/512), `AES-GCM` (128/256), `HMAC`, `ECDSA` (`P-256`/`P-384`), `Ed25519`, `PBKDF2`, and `HKDF`; static `ECDH` and RSA key operations remain unsupported and reject explicitly.

## Reporting

Open a private security advisory on the repository. Please include the bundle or script that reproduces
the behaviour.
