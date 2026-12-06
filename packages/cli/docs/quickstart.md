# Quickstart

## Requirements

* Node.js 18 or newer.
* Rust (stable) and a C/C++ toolchain, to build the runtime from the repository.
* A GPU driver for Vulkan, Metal or DirectX 12.

## Build the runtime (from a repository checkout)

```sh
git clone https://github.com/ByteTheDev/Rendrix
cd Rendrix
npm install
npm run runtime                                  # cargo build --release -p rendrix-runtime
node packages/cli/bin/rendrix.mjs doctor
```

The CLI looks for the runtime in `RENDRIX_RUNTIME`, then the copy shipped in the npm package
(`runtime/<platform>-<arch>/`), then `engine/target/{release,debug}`, then `$RENDRIX_HOME/runtime/<platform>-<arch>/`.

## Create an app

```sh
rendrix init my-app              # --template app (default) | form | list-detail | 3d
cd my-app
rendrix dev                      # native window; rebuilds and hot-swaps on change
```

Inside a checkout, `rendrix` means `node <repo>/packages/cli/bin/rendrix.mjs`.

## A complete app

```tsx
import { render } from "rendrix/jsx-runtime";

let clicks = 0;
const label = (<p id="label">No clicks yet.</p>) as HTMLParagraphElement;

render(
  <main>
    <h1>Hello, Rendrix</h1>
    {label}
    <button id="go" onClick={() => { label.textContent = `Clicked ${++clicks} times.`; }}>Click me</button>
  </main>,
  document.getElementById("root")!,
);
```

## Check, build, ship

```sh
rendrix check                    # type errors only
rendrix build                    # dist/my-app.rdxapp
rendrix run                      # build and run once
rendrix package                  # one standalone executable, no Node or browser needed
```
