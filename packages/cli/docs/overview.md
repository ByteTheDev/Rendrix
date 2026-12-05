# Overview

Rendrix is a rendering engine and application runtime. You write TypeScript or TSX plus HTML and CSS;
Rendrix compiles it, runs it in an embedded JavaScript engine (QuickJS) against its own DOM, styles and
lays it out with its own CSS engine, and draws it with wgpu into a native window. There is no Chromium,
Electron, WebView or system browser, and Rendrix does not claim browser compatibility.

Status: early. Windows x64 is the only manually verified platform. Check [Compatibility](compatibility.md)
before relying on a web feature: anything not listed there is not supported.

## The whole system in one picture

```text
project/                         rendrix CLI (Node)                 rendrix-runtime (Rust)
  rendrix.json                   type-check (tsc)                   rendrix-js     QuickJS + Web APIs
  index.html        ── build ──▶ transpile to ES2022 modules ──▶    rendrix-core   DOM → style → boxes → layout → display list
  styles.css                     pack .rdxapp (JSON)                rendrix-gfx    wgpu renderer
  src/main.tsx                   or a standalone executable         winit          window and OS input
```

## Where to read next

| Question | Page |
|---|---|
| How do I install it, or add the MCP server? | [Install](install.md) |
| How do I create and ship an app? | [Quickstart](quickstart.md) |
| How is a project laid out? What does `rendrix.json` accept? | [Project format](project.md) |
| What happens between my TSX and the pixels? | [Build pipeline](pipeline.md), [Frame loop](frame-loop.md) |
| How do DOM, CSS, layout and drawing work inside? | [Engine internals](engine.md) |
| How does JavaScript run? How does JSX work? | [JavaScript runtime](javascript.md) |
| What can the `rendrix` module do? | [Native API](native-api.md) |
| Every command and flag | [CLI reference](cli.md) |
| How do I test or screenshot an app without a person? | [Headless testing](headless.md) |
| I am an AI agent | [Working with agents](agents.md) |

## Rules that surprise people

1. JSX creates real DOM nodes. There is no virtual DOM, no component state and no re-rendering. You update
   the DOM yourself.
2. Only ES modules. `require`, CommonJS packages, `node:` imports and `http(s):` imports fail the build.
3. Network, filesystem, notifications, global shortcuts and tray are denied unless `rendrix.json` grants them.
4. Not every web API exists. `XMLHttpRequest`, `IndexedDB`, `<video>`, `<audio>`, `Intl` and `WebAssembly`
   are missing.
