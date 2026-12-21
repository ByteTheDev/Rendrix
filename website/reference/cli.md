# CLI reference

`[dir]` defaults to the current directory.

| Command | Does |
|---|---|
| `rendrix init <dir> [--name N] [--template T] [--theme X]` | New project. Templates: `app`, `form`, `list-detail`, `3d`, `webgpu`, `shader-playground`, and designed apps `dashboard`, `notes`, `music`, `chat`, `kanban`, `console`, `settings` (each with its own [design](design.md) theme). `--theme` installs the design kit with that theme. The folder must be empty or new. |
| `rendrix dev [dir] [--no-hot] [--devtools] [--devtools-port P]` | Build, open a window, rebuild on change. Runs until Ctrl+C. |
| `rendrix build [dir] [--out file] [--no-typecheck] [--check-js]` | Write `dist/<name>.rdxapp`. |
| `rendrix check [dir] [--check-js] [--strict]` | Type-check, then list CSS declarations the engine ignores (`file:line` and a fix). `--strict` makes those an error. |
| `rendrix ui themes [--json]` | List the design kit's themes. |
| `rendrix ui add [dir] --theme X` | Copy the design kit (tokens, components, theme, its fonts) into `ui/` and link it from `index.html`. |
| `rendrix ui theme <name> [dir]` | Switch the project's theme. |
| `rendrix run [dir] [--headless] [--screenshot png] [--script json] [--size WxH] [--scale S] [--devtools] [--devtools-port P] [--inspect json]` | Build and run once. |
| `rendrix render <page.html\|dir> -o out.png\|out.pdf\|frames/` | Headless render of a page. Also `--size`, `--scale`, `--frames`, `--frame-ms`, `--script`. Default size 1280x720. No type-check. |
| `rendrix package [dir]` | Standalone app. Options: `--out`, `--runtime`, `--target`, `--icon`, `--installer none\|nsis\|zip\|tarball`, `--sign`, `--manifest`, `--manifest-key`, `--publish-url`, `--app-version`. |
| `rendrix clean [dir]` | Delete `dist/` and `.rendrix/` (only inside a project). |
| `rendrix doctor [dir] [--json]` | Check Node, TypeScript, runtime and CLI version compatibility, GPU adapter/backend, native WebGPU availability, platform capabilities, system dependencies, and project config (including `tsconfig.json`), with remediation hints. `--json` prints a machine-readable report. Non-zero exit on errors. |
| `rendrix docs [page] [--search words] [--json]` | Read these docs in the terminal. |
| `rendrix mcp` | Serve these docs to agents over the Model Context Protocol (stdio). |
| `rendrix setup` | Ask whether to add the MCP server to Claude Code or Cursor. `--yes` adds it to every one found. |
| `rendrix mcp install [--client claude\|cursor] [--yes]` | The same; `--client` installs into that one without asking. |
| `rendrix version`, `rendrix help` | |

## Targets

`win32-x64`, `win32-arm64`, `win32-x86`, `darwin-x64`, `darwin-arm64`, `linux-x64`, `linux-x86`,
`linux-arm64`, `linux-armv7`, `linux-riscv64`, plus `android-arm64`, `android-x64`, `android-armv7`,
`ios-arm64`, `ios-sim-arm64`, `ios-sim-x64`. Rust triples also work. Cross-packaging needs `--runtime` or
`RENDRIX_HOME`; a local `engine/target` build is used only for the host. Only Windows x64 is verified on
hardware.

## Exit codes

`0` success. `1` build, type or runtime error, printed to stderr. `2` unknown command.

## Environment variables

| Variable | Effect |
|---|---|
| `RENDRIX_RUNTIME` | Path to the runtime executable |
| `RENDRIX_CLI` | Path to `rendrix` / `rendrix.mjs` used when `rendrix-runtime <dir>` delegates TS/JSX/bare-specifier directories to `rendrix build` |
| `RENDRIX_HOME` | Directory holding `runtime/<platform>-<arch>/` |
| `RENDRIX_DUMP_FRAME=file.png` | Write the frame the window presents |
| `RENDRIX_TRACE_EVENTS=1` | Log window events |
| `RENDRIX_REDUCED_MOTION=1`, `RENDRIX_CONTRAST_MORE=1` | Answer those media queries |
