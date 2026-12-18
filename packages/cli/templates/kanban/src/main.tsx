import { render } from "rendrix/jsx-runtime";

type Col = "Backlog" | "Doing" | "Review" | "Done";
interface Task { id: number; col: Col; title: string; label: string; who: string[]; due?: string; points: number }

const columns: { name: Col; tint: string }[] = [
  { name: "Backlog", tint: "#ffffff" },
  { name: "Doing", tint: "#ffd60a" },
  { name: "Review", tint: "#5ce1e6" },
  { name: "Done", tint: "#b8f2a0" },
];
const labels: Record<string, string> = { design: "#ff5c8a", eng: "#5ce1e6", copy: "#ffd60a", bug: "#ff9f1c", ops: "#c5b3ff" };

let tasks: Task[] = [
  { id: 1, col: "Backlog", title: "Pricing page hero: three bolder options", label: "design", who: ["MK"], points: 3 },
  { id: 2, col: "Backlog", title: "Write release notes for 2.0", label: "copy", who: ["AL"], due: "Fri", points: 1 },
  { id: 3, col: "Backlog", title: "Rate-limit the public export endpoint", label: "eng", who: ["JD", "SO"], points: 5 },
  { id: 4, col: "Doing", title: "Drag-to-reorder in the sidebar", label: "eng", who: ["SO"], due: "Thu", points: 5 },
  { id: 5, col: "Doing", title: "Empty states for every list", label: "design", who: ["MK", "AL"], points: 2 },
  { id: 6, col: "Review", title: "Crash when a project name has an emoji", label: "bug", who: ["JD"], due: "Today", points: 2 },
  { id: 7, col: "Review", title: "Nightly backup to cold storage", label: "ops", who: ["RB"], points: 3 },
  { id: 8, col: "Done", title: "Keyboard shortcuts cheat sheet", label: "copy", who: ["AL"], points: 1 },
  { id: 9, col: "Done", title: "Dark mode for charts", label: "design", who: ["MK"], points: 2 },
];
let filter: string | null = null;

const boardHost = (<div class="board"></div>) as HTMLElement;
const filterHost = (<div class="filters"></div>) as HTMLElement;

function move(t: Task, by: number): void {
  const i = columns.findIndex((c) => c.name === t.col);
  t.col = columns[Math.max(0, Math.min(columns.length - 1, i + by))]!.name;
  draw();
}

function TaskCard(props: { t: Task }) {
  const t = props.t;
  const last = t.col === "Done";
  return (
    <div class="card task card-interactive">
      <span class="label" style={{ background: labels[t.label]! }}>{t.label}</span>
      <h4>{t.title}</h4>
      <div class="meta-row">
        <div class="avatar-stack">{t.who.map((w) => <span class="avatar avatar-sm">{w}</span>)}</div>
        {t.due ? <span class={["badge", t.due === "Today" ? "badge-danger" : ""]}>{t.due}</span> : null}
        <span class="tiny faint mono">{t.points} pt</span>
        <div class="move row-sm">
          {t.col !== "Backlog" ? <button class="btn btn-sm btn-icon" title="Move left" onClick={() => move(t, -1)}>←</button> : null}
          {!last ? <button class="btn btn-sm btn-icon btn-primary" title="Move right" onClick={() => move(t, 1)}>→</button> : null}
        </div>
      </div>
    </div>
  );
}

function Column(props: { name: Col; tint: string }) {
  const items = tasks.filter((t) => t.col === props.name && (!filter || t.label === filter));
  const input = (<input class="input input-sm" placeholder="Add a card…" />) as HTMLInputElement;
  const add = () => {
    if (!input.value.trim()) return;
    tasks.push({ id: Date.now(), col: props.name, title: input.value.trim(), label: filter ?? "eng", who: ["ME"], points: 1 });
    draw();
  };
  input.addEventListener("keydown", (e) => { if (e.key === "Enter") add(); });
  return (
    <section class="column">
      <div class="column-head" style={{ "--col-tint": props.tint }}>
        <h3>{props.name}</h3>
        <span class="count">{items.length} · {items.reduce((a, t) => a + t.points, 0)} pt</span>
      </div>
      <div class="cards">
        {items.map((t) => <TaskCard t={t} />)}
        <div class="add">{input}<button class="btn btn-sm" onClick={add}>Add</button></div>
      </div>
    </section>
  );
}

function draw(): void {
  render(<>{columns.map((c) => <Column name={c.name} tint={c.tint} />)}</>, boardHost);
  render(
    <>
      <span class="eyebrow" style="margin-right: 4px">Filter</span>
      <button class={["btn", "btn-sm", filter === null ? "btn-primary" : ""]} onClick={() => { filter = null; draw(); }}>All</button>
      {Object.keys(labels).map((l) => (
        <button class={["btn", "btn-sm", filter === l ? "btn-primary" : ""]} onClick={() => { filter = filter === l ? null : l; draw(); }}>
          <span class="dot" style={{ background: labels[l]! }}></span>{l}
        </button>
      ))}
      <div class="grow"></div>
      <span class="small muted">{tasks.filter((t) => t.col === "Done").length} of {tasks.length} shipped</span>
      <div class="progress" style="width: 140px; height: 10px; border: 2px solid var(--border)"><span style={{ width: `${(tasks.filter((t) => t.col === "Done").length / tasks.length) * 100}%` }}></span></div>
    </>,
    filterHost,
  );
}

render(
  <div class="board-app">
    <header class="board-head">
      <div class="stack-sm">
        <span class="eyebrow">Sprint 14 · ends Friday</span>
        <h1>Launch board</h1>
      </div>
      <div class="row">
        <div class="avatar-stack">{["MK", "AL", "JD", "SO"].map((w) => <span class="avatar">{w}</span>)}</div>
        <button class="btn">Share</button>
        <button class="btn btn-primary">New sprint</button>
      </div>
    </header>
    {filterHost}
    {boardHost}
  </div>,
  document.getElementById("root")!,
);
draw();
