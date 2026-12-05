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
