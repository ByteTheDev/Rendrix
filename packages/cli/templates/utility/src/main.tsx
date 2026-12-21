import { render } from "rendrix/jsx-runtime";
import { app, sys } from "rendrix";

const info = sys.info();
const cpu = sys.cpu();
const mem = sys.memory();
const locked = app.requestSingleInstanceLock();

render(
  <main>
    <h1>Rendrix System Utility</h1>
    <pre>{JSON.stringify({ singleInstance: locked, info, cpu, mem }, null, 2)}</pre>
  </main>,
  document.getElementById("root")!,
);
