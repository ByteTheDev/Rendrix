# Build pipeline

The runtime never sees TypeScript. `rendrix build` does all compilation in Node.

1. **Load the project.** Read and validate `rendrix.json`.
2. **Type-check** with the project's `tsconfig.json` (skipped by `--no-typecheck`). Any error fails the build.
3. **Walk the entry scripts.** Each `<script src>` in `index.html` is compiled, and its imports recursively.
   Remote script tags are not loaded (a warning).
4. **Resolve imports.** Relative paths try `.ts .tsx .mts .jsx .js .mjs` and `index.*`; `./x.js` may refer to
   `./x.ts`. Bare specifiers resolve from `node_modules` through `exports` (`import`, `module`, `browser`,
   `default`), then `module` or `main`. `node:` and `http(s):` imports are errors. CommonJS files are errors.
5. **Transpile** each module to ES2022 with the TypeScript compiler API and rewrite every import specifier to
   a path inside the bundle. `import "./a.css"` becomes a module that appends a `<style>` element;
   `import data from "./a.json"` becomes a default export.
6. **Collect assets** and write the bundle.

## The bundle format: rendrix-app/1

A `.rdxapp` file is one JSON object.

| Field | Content |
|---|---|
| `format` | `"rendrix-app/1"` |
| `name`, `title`, `width`, `height` | App identity and window |
| `html` | The document, with script `src` rewritten to bundle keys |
| `modules` | Bundle path → ES2022 JavaScript |
| `sourceMaps` | Bundle path → source map, used to point error stacks at your TS lines |
| `assets` | Path → `{ "text": … }` or `{ "base64": … }` |
| `permissions` | Copied from `rendrix.json` |

## Standalone executables

`rendrix package` copies the runtime executable and appends the bundle with a trailer:
`[bundle JSON][u64 little-endian length]["RENDRAPP"]`. At start the runtime reads the trailer of its own
file. macOS produces an `.app`, Linux a `.tar.gz`, Android an `.apk`, iOS an `.app` and `.ipa`. The bundle is
not integrity-checked at run time, and packages are unsigned unless you sign them.

## Directory loading parity

When `rendrix-runtime` is given a project directory directly, plain JS-only directories (relative `.js`/`.mjs`
imports and built-in modules only) load directly in Rust. If the directory contains TypeScript/JSX sources
(`.d.ts` ignored), bare specifiers, unsupported schemes (`node:`/`http(s):`), CSS/JSON/extensionless/missing
relative imports, CommonJS markers, or non-JS `<script src>` entries, `AppBundle::from_directory` delegates
straight to `rendrix build` (via `RENDRIX_CLI`, the workspace `packages/cli/bin/rendrix.mjs`, or `rendrix` on
`PATH`), or fails with an actionable error listing every reason if no `rendrix.json` or CLI is available.
`rendrix render <dir>` also calls `buildApp` directly when `<dir>` contains `rendrix.json`.

## Hot reload

`rendrix dev` rebuilds on change, diffs `bundle.modules` and writes `.rendrix/hot-update.json`. The running
app polls that file, checks the new modules in a scratch session, then runs them in a fresh JavaScript
runtime over the **same live DOM**. A failing update keeps the previous runtime.

Module-level variables restart and timers are re-armed. DOM state such as focus, input values and scroll
survives only if your entry script rebuilds the DOM idempotently (for example with `render()`).
`--no-hot` restarts the app instead.
