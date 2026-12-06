# @renasine-studios/rendrix (CLI)

The `rendrix` command builds and runs TypeScript applications on the Rendrix engine.

```sh
rendrix init my-app     # new project; --template app (default) | form | list-detail | 3d
rendrix dev             # build, open a native window, rebuild + restart on change
rendrix build           # type-check + compile to dist/<name>.rdxapp
rendrix run             # build and run once   (--headless --screenshot out.png --script steps.json --size WxH)
rendrix render page.html -o out.png   # headless page render: PNG, PDF (-o out.pdf), or PNG frames (-o dir/ for /video)
rendrix check           # type-check only
rendrix package         # standalone executable (needs a built runtime; see below)
rendrix clean           # delete the project's dist/ and .rendrix/ folders
rendrix doctor          # toolchain, GPU adapter and project checks
rendrix docs            # read the documentation (--search words, --json)
rendrix mcp             # serve the documentation to AI agents (MCP over stdio)
rendrix setup           # asks whether to add that MCP server to Claude Code or Cursor
```

The CLI drives the Rust runtime (`rendrix-runtime`). The published package ships it under
`runtime/<platform>-<arch>/`; the CLI looks there after `RENDRIX_RUNTIME`, and before `engine/target/{release,debug}`
and `$RENDRIX_HOME/runtime/<platform>-<arch>/`. In a repository checkout, build it with
`cargo build --release -p rendrix-runtime --manifest-path engine/Cargo.toml`.

`rendrix build` compiles every module to ES2022 JavaScript (the runtime never sees TypeScript), resolves
imports (ESM packages from `node_modules` only), and writes a `rendrix-app/1` JSON bundle. Type errors fail
the build unless `--no-typecheck` is given. Source: `src/app/`. Tests: `npm test` in this directory.

`src/signing.mjs` and `src/installer/` are code-signing and NSIS helpers from earlier tooling; they are not
wired into any command yet.
