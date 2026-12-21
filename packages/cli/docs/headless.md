# Headless testing and screenshots

The runtime can run an app against an offscreen GPU target, replay input through the same path as a real
window, assert on the page and write screenshots. A GPU adapter is still required.

## Screenshot

```sh
rendrix run my-app --headless --screenshot shot.png --size 800x600
rendrix render page.html -o page.png
```

## Scripted run

The folder for screenshots must already exist.

```sh
mkdir out
rendrix run my-app --headless --script steps.json --screenshot out/last.png
```

`steps.json` is an array:

```json
[
  { "type": "expect", "js": "document.getElementById('label').textContent", "equals": "No clicks yet." },
  { "type": "click", "selector": "#go" },
  { "type": "expect", "js": "document.getElementById('label').textContent", "equals": "Clicked 1 times." },
  { "type": "screenshot", "path": "after-click.png" }
]
```

| Step | Fields | Notes |
|---|---|---|
| `click` | `selector`, or `x`, `y` | Clicks the centre of the element |
| `move`, `down`, `up` | `selector`, or `x`, `y` | |
| `type` | `text` | Types into the focused element; click it first |
| `key` | `key`, `ctrl`, `shift`, `alt` | For example `Enter`, `Tab`, `ArrowDown` |
| `wheel` | `selector` or `x`, `y`; `dx`, `dy` | |
| `resize` | `width`, `height` | Logical pixels |
| `wait` | `ms` (default 50) | Runs frames for that long |
| `settle` | `ms` (default 2000) | Runs until idle |
| `eval` | `js` | Prints the value |
| `expect` | `js`, `equals` | Non-strings are compared as JSON text |
| `screenshot` | `path` | Relative to the folder of `--screenshot`, else the working directory |

The first failing step stops the run with a non-zero exit code and a message naming the step.

## Inspector snapshot

The runtime binary (not the CLI) can dump live engine state:

```sh
rendrix-runtime run dist/my-app.rdxapp --headless --inspect snapshot.json
```

It contains the viewport, engine statistics, up to 500 elements with tag, id, class, rectangle and
`display`, focus, JavaScript memory and pending work, and the last 20 console entries.

## Overlay inspector

`--devtools` installs the overlay panel in the running app — the same snapshot, on screen instead of in a
file:

```sh
rendrix dev --devtools          # F12 or Ctrl+Shift+I toggles the panel
rendrix-runtime run app.rdxapp --devtools
rendrix-runtime run app.rdxapp --headless --devtools --screenshot inspector.png   # starts open
```

The panel has an element picker (click an element), its box model (margin/border/padding/content and the
border-box), its computed style (the properties this engine implements; unsupported ones are left out), and
live engine statistics. Numbers are pulled only while the panel is open — ten times a second — and a build
started without `--devtools` installs nothing and does nothing extra per frame.

## Attachable devtools protocol

`--devtools-port <port>` (pass `0` for an ephemeral port) starts a localhost-only (`127.0.0.1`)
Chrome DevTools Protocol subset over HTTP discovery + WebSocket:

```sh
rendrix dev --devtools-port 9222
rendrix run my-app --headless --devtools-port 0
rendrix-runtime run dist/my-app.rdxapp --headless --devtools-port 9222
```

The runtime prints `[devtools] listening on http://127.0.0.1:<port> (ws://127.0.0.1:<port>/devtools/page/1)`.
`GET /json/version` and `GET /json/list` return standard CDP discovery JSON. Supported WebSocket domains:

- `Runtime`: `enable`, `disable`, `evaluate` (`returnByValue`, `exceptionDetails` with source-map-remapped stacks), `consoleAPICalled` replay and live streaming
- `Log`: `enable`, `disable`, `entryAdded` (warnings/errors)
- `DOM`: `enable`, `disable`, `getDocument`, `describeNode`, `querySelector`, `querySelectorAll`, `getOuterHTML`, `getBoxModel`, `getNodeForLocation`, `setAttributeValue`, `removeAttribute`, `focus`, `documentUpdated`
- `CSS`: `enable`, `disable`, `getComputedStyleForNode`, `getInlineStylesForNode`
- `Page`: `enable`, `disable`, `getLayoutMetrics`, `captureScreenshot` (PNG base64)
- `Input`: `dispatchMouseEvent`, `dispatchKeyEvent`, `insertText`
- `Overlay`: `enable`, `disable`, `highlightNode`, `hideHighlight`
- `Rendrix`: `getSnapshot` (same payload as `--inspect`), `getStats`, `getGraphics` (adapter, GPU resources, canvas backends, shader errors; draw calls, passes, layers and timings of the last frame from the second call on, until `{ "measure": false }`), `overlay.{open,close,toggle,select,state}`, `reload` (state-preserving hot reload), `close`

Requests with non-loopback `Host` headers or non-loopback `Origin` headers on WebSocket upgrade are rejected
with `403 Forbidden`. When `--devtools-port` is omitted, no listener thread or socket is created.
