# Project format

```text
my-app/
  rendrix.json      project settings and permissions
  index.html        the document; links stylesheets and module scripts
  styles.css
  src/main.tsx      entry module
  tsconfig.json     used by the type-checker
```

## rendrix.json

```json
{
  "name": "my-app",
  "version": "1.0.0",
  "entry": "index.html",
  "window": { "title": "My App", "width": 720, "height": 480 },
  "permissions": {
    "network": false,
    "fs_read": [],
    "fs_write": [],
    "notifications": false,
    "shortcuts": false,
    "tray": false
  },
  "mobile": { "id": "com.example.myapp", "orientation": "any", "versionCode": 1 }
}
```

| Key | Rules |
|---|---|
| `name` | Required. 1 to 64 letters, digits, `-` or `_`, starting with a letter. |
| `version` | Optional, used by `rendrix package`. Default `0.0.0`. |
| `entry` | HTML file. Default `index.html`. |
| `window.title` | Default: `name`. |
| `window.width`, `window.height` | Integers from 100 to 8192. Anything else falls back to 960 × 640. Ignored on phones. |
| `permissions` | Everything is denied unless set. `fs_read` and `fs_write` are lists of directories. |
| `rendering` | How the app uses the machine; see below. The defaults suit most apps. |
| `mobile` | Android and iOS only; see [Mobile](mobile.md). |

### rendering

```json
"rendering": { "threading": "auto", "workerThreads": "auto", "frameRate": "display", "powerMode": "balanced" }
```

| Key | Values |
|---|---|
| `threading` | `"auto"`: windows present from their own thread and large updates use worker threads. `"single"`: everything on one thread, for debugging or very small machines. |
| `workerThreads` | `"auto"`, or 0 to 16 worker threads shared by all windows. |
| `frameRate` | `"display"`, or a limit in frames per second (1 to 1000). |
| `powerMode` | `"balanced"`; `"performance"` uses more cores for large updates; `"efficiency"` uses two threads and at most 60 frames per second. |

What is drawn is the same with every setting.

## tsconfig.json

`"jsx": "react-jsx"` with `"jsxImportSource": "rendrix"`. `rendrix init` writes `paths` entries that point
`rendrix` and `rendrix/jsx-runtime` at the type declarations. `.js` files are bundled like `.ts` files but
are type-checked only with `--check-js`.

## Assets

Every other file in the project folder (CSS, images, fonts, data) is packed into the bundle as an asset,
except `node_modules`, `dist`, `target`, dot-directories and lockfiles. Files over 64 MB are skipped with a
warning. A relative `fetch("data.json")` reads the bundled asset and needs no permission.

Do not keep secrets in the project folder: they are packed into the app and nothing is encrypted.
