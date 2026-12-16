# Storage

`localStorage` is durable. Each app gets one SQLite database, and every mutation is a committed
transaction before `setItem` returns. An app that is killed — crashes, is closed by the OS, loses
power — reads back exactly the values it was told were saved, and never a half-written one.

The JavaScript surface is unchanged: `getItem`, `setItem`, `removeItem`, `clear`, `key`, `length`,
and property access (`localStorage.foo`, `delete localStorage.foo`, `Object.keys(localStorage)`) all
behave as before. `sessionStorage` is per-process and is not written to disk, as in a browser.

## Where it lives

| Target | Location |
|---|---|
| Windows | `%LOCALAPPDATA%\Rendrix\<app name>\storage.db` (plus `-wal`/`-shm` while the app runs) |
| macOS / BSD | `$HOME/.local/share/Rendrix/<app name>/storage.db` (`XDG_DATA_HOME` first when set) |
| Linux | `$XDG_DATA_HOME/Rendrix/<app name>/storage.db`, else `$HOME/.local/share/Rendrix/<app name>/` |
| Android / iOS | the app's private data directory (`storage.db`), as before |
| Web (wasm) | the page's own `localStorage`/`sessionStorage`, owned by `rendrix-web` |

`<app name>` is `AppBundle::name` with everything outside `[A-Za-z0-9-_]` replaced by `_`. Set
`RENDRIX_STORAGE_DIR` to override the base directory (portable installs, tests).

## Why SQLite

The previous format was one JSON file rewritten in full on every `setItem`. That is unsafe (a crash
during the rewrite loses the file) and degrades to O(n) per write. SQLite was chosen over the
alternatives because it is:

* **ACID with a documented crash model** — WAL journal, `synchronous = FULL`, so a commit is fsynced
  before `setItem` returns. This is the property the brief asked for and the one a hand-rolled
  append-log or a `sled`/`redb` embedded store would have to earn back with its own testing.
* **One file, no server, no threads** — `Connection` is owned by the runtime, used only from the
  script thread (all ops are synchronous `__native` calls).
* **Built from source** — the `bundled` feature compiles the SQLite amalgamation with `cc`, the
  toolchain QuickJS, `ring` and OpenH264 already require. No system library, no package manager
  step, and identical behaviour on every desktop, mobile and BSD target.
* **Portable and inspectable** — any SQLite tool can read an app's state.

Cost: the `rusqlite` + `libsqlite3-sys` compile adds a C build step and roughly 1 MB to a release
binary. `rusqlite` has no `wasm32-unknown-unknown` backend, so the web target is feature-gated out
and uses the browser's own storage instead (below).

Not chosen: IndexedDB-style structured stores and full SQL surfaces are a much larger API than
`Storage` needs; an append-only log needs a compaction story and its own crash tests; `redb`/`sled`
are pure Rust but neither is a single documented-format file with SQLite's history.

## Size limit

**5 MiB per app**, counted as UTF-8 bytes over every key plus every value (the quota a browser gives
one origin). Exceeding it makes `setItem` throw a `DOMException` named `QuotaExceededError`, and the
value is not stored — the same contract a browser offers. Replacing an existing key is charged the
difference, not the whole value. The limit is reported to script as `rendrix.store.quota`, and current
usage as `rendrix.store.usage()` (`{ bytes, quota }`).

The database file keeps its high-water page count after `clear()` (SQLite reuses those pages); the
quota is what bounds an app's data, not the file's size on disk.

## Old data

A `localStorage.json` written by an earlier version is imported into the database once, in a single
transaction, and then renamed `localStorage.json.imported`. Keys already in the database win, so an
interrupted import simply repeats on the next start. A file that cannot be parsed is kept as
`localStorage.json.unreadable` and does not block startup.

## Web target

A worker has no Web Storage, so on the web target the engine keeps both areas in memory and the page
owns the real `localStorage`/`sessionStorage`; the browser's own quota is the hard limit there. The
5 MiB check described here lives in the host's in-memory mirror, so it applies to every target,
including the page-backed one.

## Known gaps

* No `storage` events between windows or tabs, and no cross-process change notifications. Two
  instances of one app both write the same database; each sees only its own writes until it restarts.
* `sessionStorage` does not survive a restart.
* No encryption: anyone who can read the file can read the values. See
  [SAFETY.md](SAFETY.md).
* No streaming or transactional API over `Storage` (`rendrix.store` reports usage and quota only).
