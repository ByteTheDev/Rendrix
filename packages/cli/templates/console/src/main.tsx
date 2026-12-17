import { render } from "rendrix/jsx-runtime";

type Level = "info" | "warn" | "error" | "debug";
interface Line { ts: string; level: Level; src: string; msg: string }

const services = [
  { name: "gateway", state: "success", cpu: 34 },
  { name: "auth", state: "success", cpu: 12 },
  { name: "ledger", state: "warning", cpu: 81 },
  { name: "search-indexer", state: "success", cpu: 47 },
  { name: "mailer", state: "danger", cpu: 0 },
  { name: "scheduler", state: "success", cpu: 6 },
];
const sample: [Level, string, string][] = [
  ["info", "gateway", "GET /v2/accounts 200 12ms"],
  ["info", "gateway", "POST /v2/transfers 201 48ms"],
  ["debug", "auth", "token refreshed sub=u_8421 ttl=900s"],
  ["warn", "ledger", "slow query 412ms: SELECT * FROM entries WHERE …"],
  ["info", "search-indexer", "indexed 1,204 docs in 3.1s"],
  ["error", "mailer", "SMTP 421 4.7.0 try again later (attempt 3/5)"],
  ["info", "scheduler", "cron nightly-rollup started"],
  ["warn", "gateway", "upstream ledger p95=402ms above budget"],
];

let active = "gateway";
let levelFilter: Level | "all" = "all";
let paused = false;
let seq = 0;
const lines: Line[] = [];
const stamp = () => { const d = new Date(); return d.toTimeString().slice(0, 8) + "." + String(d.getMilliseconds()).padStart(3, "0"); };

function push(level: Level, src: string, msg: string): void {
  lines.push({ ts: stamp(), level, src, msg });
  if (lines.length > 400) lines.shift();
}
for (let i = 0; i < 26; i++) { const s = sample[i % sample.length]!; push(s[0], s[1], s[2]); }

const sideHost = (<aside class="sidebar"></aside>) as HTMLElement;
const logHost = (<div class="log"></div>) as HTMLElement;
const headHost = (<div class="pane-head"></div>) as HTMLElement;

function drawSide(): void {
  render(
    <>
      <div class="sidebar-section eyebrow" style="margin-top: 4px">Services · prod</div>
      {services.map((s) => (
        <div class={["svc", s.name === active ? "active" : ""]} onClick={() => { active = s.name; draw(); }}>
          <span class={["dot", "dot-" + s.state]}></span>
          <span class="truncate">{s.name}</span>
          <span class="cpu">{s.cpu}%</span>
        </div>
      ))}
      <div class="grow"></div>
      <div class="kv small" style="grid-template-columns: 70px 1fr">
        <span class="k">cluster</span><span class="v">eu-west-3</span>
        <span class="k">nodes</span><span class="v">12 / 12</span>
        <span class="k">build</span><span class="v">a41f9c2</span>
      </div>
    </>,
    sideHost,
  );
}

function drawHead(): void {
  const levels: (Level | "all")[] = ["all", "info", "warn", "error", "debug"];
  render(
    <>
      <span class="strong">{active}</span>
      <span class="badge badge-success">running</span>
      <div class="grow"></div>
      <div class="seg">
        {levels.map((l) => <button class={l === levelFilter ? "active" : ""} onClick={() => { levelFilter = l; drawLog(); drawHead(); }}>{l}</button>)}
      </div>
      <button class="btn btn-sm" onClick={() => { paused = !paused; drawHead(); }}>{paused ? "Resume" : "Pause"}</button>
    </>,
    headHost,
  );
}

function drawLog(): void {
  const shown = lines.filter((l) => levelFilter === "all" || l.level === levelFilter);
  render(
    <>
      {shown.map((l) => (
        <div class="line">
          <span class="ts">{l.ts}</span>
          <span class={"lv-" + l.level}>{l.level.toUpperCase()}</span>
          <span class="src">{l.src}</span>
          <span>{l.msg}</span>
        </div>
      ))}
    </>,
    logHost,
  );
  logHost.scrollTop = 1e7;
}

function run(cmd: string): void {
  push("debug", "shell", `$ ${cmd}`);
  const [verb, arg] = cmd.split(/\s+/);
  if (verb === "restart" && arg) push("info", arg, "restart requested, draining connections…");
  else if (verb === "clear") lines.length = 0;
  else if (verb === "help") push("info", "shell", "commands: restart <service> · clear · help");
  else push("error", "shell", `unknown command: ${verb}`);
  drawLog();
}

function draw(): void {
  drawSide();
  drawHead();
  drawLog();
}

const prompt = (<input class="input" placeholder="type a command — try: help" />) as HTMLInputElement;
prompt.addEventListener("keydown", (e) => {
  if (e.key === "Enter" && prompt.value.trim()) { run(prompt.value.trim()); prompt.value = ""; }
});

const meter = (label: string, value: string, seed: number) => (
  <div class="meter">
    <div class="row-between small"><span class="faint">{label}</span><span class="strong">{value}</span></div>
    <div class="bars">{Array.from({ length: 32 }, (_, i) => <span style={{ height: `${20 + Math.abs(Math.sin(i * 0.7 + seed)) * 80}%` }}></span>)}</div>
  </div>
);

render(
  <div class="console">
    <div class="titlebar">
      <span class="accent strong">▲ orbit</span>
      <span class="faint">/</span><span>prod</span><span class="faint">/</span><span>logs</span>
      <div class="grow"></div>
      <span class="faint small">connected · 38ms</span><span class="dot dot-success"></span>
    </div>
    {sideHost}
    <main class="pane">
      {headHost}
      <div class="meters">{meter("req/s", "2,418", 1)}{meter("p95", "84ms", 2)}{meter("errors", "0.4%", 3)}</div>
      {logHost}
      <div class="prompt"><span class="accent">orbit ❯</span>{prompt}</div>
    </main>
  </div>,
  document.getElementById("root")!,
);
draw();

setInterval(() => {
  if (paused) return;
  const s = sample[seq++ % sample.length]!;
  push(s[0], s[1], s[2]);
  drawLog();
}, 1200);
