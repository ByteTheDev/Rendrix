import { render } from "rendrix/jsx-runtime";
import { http } from "rendrix";

const server = http.createServer(
  async (req) => ({
    status: 200,
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ ok: true, method: req.method, path: req.path }),
  }),
  { host: "127.0.0.1", port: 0 },
);

render(
  <main>
    <h1>Rendrix Network Service</h1>
    <pre>{`Listening on http://${server.address}`}</pre>
  </main>,
  document.getElementById("root")!,
);
