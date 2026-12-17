import { render } from "rendrix/jsx-runtime";

// ---- data ---------------------------------------------------------------------------------
// A tiny deterministic generator so every range looks plausible without a server.
function series(seed: number, n: number, base: number, swing: number): number[] {
  let x = seed;
  return Array.from({ length: n }, (_, i) => {
    x = (x * 9301 + 49297) % 233280;
    return Math.round(base + Math.sin(i / 2.2 + seed) * swing * 0.5 + (x / 233280) * swing);
  });
}

type Range = "7d" | "30d" | "90d";
const ranges: Record<Range, { label: string; bars: number; seed: number }> = {
  "7d": { label: "Last 7 days", bars: 7, seed: 3 },
  "30d": { label: "Last 30 days", bars: 15, seed: 11 },
  "90d": { label: "Last quarter", bars: 13, seed: 29 },
};

const services = [
  { name: "api-gateway", region: "fra1", status: "healthy", p95: 84, rps: 1840 },
  { name: "billing", region: "iad1", status: "degraded", p95: 412, rps: 220 },
  { name: "search", region: "sfo2", status: "healthy", p95: 121, rps: 960 },
  { name: "media-worker", region: "fra1", status: "healthy", p95: 230, rps: 75 },
  { name: "notifications", region: "sin1", status: "down", p95: 0, rps: 0 },
];

const events = [
  { tone: "success", text: "Deploy #4821 promoted to production", when: "2m" },
  { tone: "warning", text: "billing p95 above 400ms for 10 min", when: "14m" },
  { tone: "danger", text: "notifications health check failing", when: "31m" },
  { tone: "accent", text: "New region sin1 attached to edge", when: "2h" },
  { tone: "", text: "Weekly report sent to 12 people", when: "1d" },
];

let range: Range = "30d";
let nav = "Overview";

// ---- view ---------------------------------------------------------------------------------
const fmt = (n: number) => (n >= 1e6 ? (n / 1e6).toFixed(2) + "M" : n >= 1000 ? (n / 1000).toFixed(1) + "k" : String(n));

function Spark(props: { values: number[]; up: boolean }) {
  const max = Math.max(...props.values);
  return (
    <div class={["spark", props.up ? "up" : "down"]}>
      {props.values.map((v) => <i style={{ height: `${Math.max(12, (v / max) * 100)}%` }}></i>)}
    </div>
  );
}

function Stat(props: { label: string; value: string; delta: string; up: boolean; seed: number }) {
  return (
    <div class="card stack-sm">
      <div class="row-between">
        <span class="stat-label">{props.label}</span>
        <Spark values={series(props.seed, 12, 40, 30)} up={props.up} />
      </div>
      <div class="stat-value">{props.value}</div>
      <div class={["stat-delta", props.up ? "up" : "down"]}>{(props.up ? "▲ " : "▼ ") + props.delta}</div>
    </div>
  );
}

function Chart() {
  const r = ranges[range];
  const values = series(r.seed, r.bars, 55, 45);
  const max = Math.ceil(Math.max(...values) / 20) * 20;
  return (
    <div class="card">
      <div class="card-header">
        <div class="stack-sm">
          <span class="eyebrow">Requests</span>
          <h3>{fmt(values.reduce((a, b) => a + b, 0) * 1000)} served</h3>
        </div>
        <span class="badge badge-accent"><span class="dot dot-accent"></span>Live</span>
      </div>
      <div class="chart">
        <div class="chart-axis">
          {[max, (max * 2) / 3, max / 3, 0].map((v) => <span>{Math.round(v)}k</span>)}
        </div>
        <div class="chart-plot">
          <div class="chart-grid"><i></i><i></i><i></i><i></i></div>
          <div class="bars">
            {values.map((v, i) => (
              <span class={i === values.length - 1 ? "dim" : ""} style={{ height: `${(v / max) * 100}%` }} title={`${v}k`}></span>
            ))}
          </div>
          <div class="chart-x"><span>{r.label}</span><span>today</span></div>
        </div>
      </div>
    </div>
  );
}

function Services() {
  const tone: Record<string, string> = { healthy: "success", degraded: "warning", down: "danger" };
  return (
    <div class="card card-flush">
      <table class="table">
        <thead><tr><th>Service</th><th>Region</th><th>Status</th><th class="num">p95</th><th class="num">req/s</th></tr></thead>
        <tbody>
          {services.map((s) => (
            <tr>
              <td class="strong">{s.name}</td>
              <td class="muted mono">{s.region}</td>
              <td><span class={["badge", "badge-" + tone[s.status]]}><span class={["dot", "dot-" + tone[s.status]]}></span>{s.status}</span></td>
              <td class="num">{s.p95 ? s.p95 + "ms" : "—"}</td>
              <td class="num">{fmt(s.rps)}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

function Activity() {
  return (
    <div class="card">
      <div class="card-header"><h3>Activity</h3><button class="btn btn-ghost btn-sm">View all</button></div>
      {events.map((e) => (
        <div class="event">
          <span class={["dot", e.tone ? "dot-" + e.tone : ""]}></span>
          <span class="small">{e.text}</span>
          <span class="tiny faint mono">{e.when}</span>
        </div>
      ))}
    </div>
  );
}

function Content() {
  const r = ranges[range];
  const k = r.seed;
  return (
    <div class="stack-lg">
      <div class="page-header">
        <div class="stack-sm">
          <span class="eyebrow">{r.label}</span>
          <h1>Platform health</h1>
          <p class="subtitle">Traffic, latency and incidents across every region.</p>
        </div>
        <div class="row">
          <button class="btn">Export</button>
          <button class="btn btn-primary">New alert</button>
        </div>
      </div>
      <div class="grid-4">
        <Stat label="Requests" value={fmt(41200 + k * 913)} delta={`${(k / 3).toFixed(1)}%`} up seed={k} />
        <Stat label="Error rate" value={`${(0.2 + k / 100).toFixed(2)}%`} delta={`${(k / 40).toFixed(2)} pts`} up={false} seed={k + 1} />
        <Stat label="p95 latency" value={`${140 - k}ms`} delta={`${k}ms faster`} up seed={k + 2} />
        <Stat label="Uptime" value="99.97%" delta="0.01 pts" up seed={k + 3} />
      </div>
      <div class="split">
        <Chart />
        <Activity />
      </div>
      <Services />
    </div>
  );
}

const content = (<div class="app-content"></div>) as HTMLElement;
const navHost = (<nav class="stack-sm"></nav>) as HTMLElement;
const segHost = (<div class="seg"></div>) as HTMLElement;

function Nav() {
  const items: [string, number?][] = [["Overview"], ["Services", services.length], ["Incidents", 2], ["Deploys", 48], ["Settings"]];
  return (
    <>
      {items.map(([name, count]) => (
        <div class={["nav-item", name === nav ? "active" : ""]} onClick={() => { nav = name; update(); }}>
          {name}
          {count !== undefined ? <span class="count">{count}</span> : null}
        </div>
      ))}
    </>
  );
}

function update(): void {
  render(<Content />, content);
  render(<Nav />, navHost);
  render(
    <>
      {(Object.keys(ranges) as Range[]).map((key) => (
        <button class={key === range ? "active" : ""} onClick={() => { range = key; update(); }}>{key}</button>
      ))}
    </>,
    segHost,
  );
}

render(
  <div class="app-shell">
    <aside class="sidebar">
      <div class="brand"><span class="brand-mark"></span>Beacon</div>
      {navHost}
      <div class="sidebar-section eyebrow">Regions</div>
      {["fra1", "iad1", "sfo2", "sin1"].map((r, i) => (
        <div class="nav-item"><span class={["dot", i === 3 ? "dot-danger" : "dot-success"]}></span>{r}</div>
      ))}
      <div class="grow"></div>
      <div class="inset stack-sm">
        <div class="row-between small"><span class="strong">Error budget</span><span class="num faint">64%</span></div>
        <div class="progress"><span style="width: 64%"></span></div>
      </div>
    </aside>
    <main class="app-main">
      <header class="topbar">
        <div class="input-group" style="width: 300px">
          <span class="faint">⌕</span>
          <input class="input" placeholder="Search services, deploys…" />
          <span class="kbd">⌘K</span>
        </div>
        <div class="grow"></div>
        {segHost}
        <div class="avatar avatar-sm">JD</div>
      </header>
      {content}
    </main>
  </div>,
  document.getElementById("root")!,
);
update();
