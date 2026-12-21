# Native API: the rendrix module

```ts
import rendrix, { window, clipboard, fs, dialog, shell, update, globalShortcut, tray, gfx, quit } from "rendrix";
```

| Member | Signature | Permission |
|---|---|---|
| `version` | `string` | |
| `quit` | `() => void` | |
| `window` | `setTitle(title)`, `close()`, `resize(width, height)` | |
| `clipboard` | `readText(): Promise<string>`, `writeText(text): Promise<void>` | |
| `fs` | `readTextFile(path)`, `writeTextFile(path, data)`, `exists(path)`, `readDir(path)` (all promises) | `fs_read` / `fs_write` |
| `dialog` | `showOpenDialog({ title, filters, multiple, properties })`, `showSaveDialog({ title, defaultPath, filters })` → `Promise<string[] \| null>` | |
| `shell` | `openExternal(url)`: `http(s)` and `mailto:` only | |
| `update` | `check(feedUrl, version?)`, `download(url, sha256)`, `install(path)` | |
| `globalShortcut` | `register(accelerator, callback)`, `unregister(accelerator)`, `unregisterAll()`, `isRegistered(accelerator)` | `shortcuts`, desktop only |
| `tray` | `create({ tooltip, icon, menu })` → handle with `update`, `destroy`, `click` and `select` events | `tray`, desktop only |
| `gfx` | `createShader`, `createCompute`, `stats()`, `supported`, `adapter`, `memoryBudget`; see [Shaders](shaders.md) | native targets |

Paths given to `fs` are canonicalised and must lie inside a granted directory.

## Example

```ts
import { dialog, fs } from "rendrix";

const picked = await dialog.showOpenDialog({ filters: [{ name: "Text", extensions: ["txt"] }] });
if (picked) console.log(await fs.readTextFile(picked[0]!)); // needs permissions.fs_read to cover the file
```

## 3D scenes

`RendrixScene.createScene(canvasOrSelector, desc)` returns a handle (`update`, `setCamera`, `addBox`,
`addPlane`, `remove`). `desc` has `camera`, `meshes`, `lights` and `background`. A `<rendrix-scene>` element or
`<canvas data-3d>` renders on the GPU; a plain `<canvas>` is rasterized on the CPU. `getContext("webgl")` is a
small subset only.

Several of these APIs are partial or unverified on some platforms; see [Compatibility](compatibility.md).
