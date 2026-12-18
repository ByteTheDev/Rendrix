import { render } from "rendrix/jsx-runtime";

interface Message { from: "me" | "them"; text: string; time: string; file?: string }
interface Convo { id: number; name: string; initials: string; tint: string; status: string; unread: number; messages: Message[] }

const convos: Convo[] = [
  {
    id: 1, name: "Priya Raman", initials: "PR", tint: "#ffd166", status: "Designing the onboarding flow", unread: 0,
    messages: [
      { from: "them", text: "Morning! I pushed the new onboarding screens", time: "09:02" },
      { from: "them", text: "The second step still feels heavy. Could we split it?", time: "09:02", file: "onboarding-v4.fig" },
      { from: "me", text: "Looking now. Agree on step two, the plan picker is doing too much", time: "09:10" },
      { from: "me", text: "What if pricing moves to the very end, after they've seen the app?", time: "09:11" },
      { from: "them", text: "Ooh, yes. Trial first, plan later. I'll mock it before lunch", time: "09:14" },
    ],
  },
  { id: 2, name: "Studio crew", initials: "SC", tint: "#7bdff2", status: "Mara: friday pizza??", unread: 4, messages: [{ from: "them", text: "friday pizza??", time: "08:40" }] },
  { id: 3, name: "Jonah Weiss", initials: "JW", tint: "#b388ff", status: "Sent the invoice", unread: 0, messages: [{ from: "them", text: "Sent the invoice, thanks again!", time: "Tue" }] },
  { id: 4, name: "Ama Mensah", initials: "AM", tint: "#95e06c", status: "Voice memo · 0:42", unread: 1, messages: [{ from: "them", text: "Voice memo · 0:42", time: "Mon" }] },
  { id: 5, name: "Leo Duarte", initials: "LD", tint: "#ff9f80", status: "haha perfect", unread: 0, messages: [{ from: "them", text: "haha perfect", time: "Sun" }] },
];

let activeId = 1;
let typing = false;
const active = () => convos.find((c) => c.id === activeId)!;
const now = () => { const d = new Date(); return `${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}`; };

const inbox = (<aside class="inbox"></aside>) as HTMLElement;
const thread = (<main class="thread"></main>) as HTMLElement;
const details = (<aside class="details"></aside>) as HTMLElement;

function Avatar(props: { c: Convo; cls?: string }) {
  return <span class={["avatar", props.cls ?? ""]} style={{ background: props.c.tint, color: "#1d1a16" }}>{props.c.initials}</span>;
}

function drawInbox(): void {
  render(
    <>
      <header>
        <div class="row-between"><h2>Messages</h2><button class="btn btn-primary btn-sm">New</button></div>
        <div class="input-group"><span class="faint">⌕</span><input class="input" placeholder="Search people and messages" /></div>
      </header>
      <div class="convos">
        {convos.map((c) => (
          <div class={["convo", c.id === activeId ? "active" : ""]} onClick={() => { activeId = c.id; c.unread = 0; draw(); }}>
            <Avatar c={c} />
            <div class="stack-sm" style="gap: 1px; min-width: 0">
              <span class="strong truncate">{c.name}</span>
              <span class="small muted truncate">{c.messages[c.messages.length - 1]!.text}</span>
            </div>
            <div class="stack-sm" style="align-items: flex-end; gap: 4px">
              <span class="tiny faint">{c.messages[c.messages.length - 1]!.time}</span>
              {c.unread ? <span class="unread">{c.unread}</span> : <span style="height: 20px"></span>}
            </div>
          </div>
        ))}
      </div>
    </>,
    inbox,
  );
}

function drawThread(): void {
  const c = active();
  const field = (<input class="input" placeholder={`Message ${c.name.split(" ")[0]}…`} />) as HTMLInputElement;
  const send = () => {
    const text = field.value.trim();
    if (!text) return;
    c.messages.push({ from: "me", text, time: now() });
    field.value = "";
    typing = true;
    draw();
    setTimeout(() => {
      typing = false;
      c.messages.push({ from: "them", text: "Love it, let's do that 🙌", time: now() });
      draw();
    }, 1400);
  };
  field.addEventListener("keydown", (e) => { if (e.key === "Enter") send(); });
  const list = (
    <div class="messages">
      <span class="day badge">Today</span>
      {c.messages.map((m) => (
        <div class={["msg", m.from === "me" ? "me" : ""]}>
          <div class="bubble">
            {m.text}
            {m.file ? (
              <div class="attachment"><span class="thumb"></span><div class="stack-sm" style="gap: 0"><span class="small strong">{m.file}</span><span class="tiny faint">Figma · 4 frames</span></div></div>
            ) : null}
          </div>
          <span class="time">{m.time}</span>
        </div>
      ))}
      {typing ? <div class="msg"><div class="bubble typing"><i></i><i></i><i></i></div></div> : null}
    </div>
  ) as HTMLElement;
  render(
    <>
      <div class="thread-head">
        <Avatar c={c} />
        <div class="stack-sm grow" style="gap: 0">
          <span class="strong">{c.name}</span>
          <span class="small faint row-sm"><span class="dot dot-success"></span>Active now</span>
        </div>
        <button class="btn btn-sm">Call</button>
        <button class="btn btn-ghost btn-icon btn-sm">···</button>
      </div>
      {list}
      <div class="composer">
        <button class="btn btn-ghost btn-icon btn-sm">＋</button>
        {field}
        <button class="btn btn-primary" onClick={send}>Send</button>
      </div>
    </>,
    thread,
  );
  list.scrollTop = 1e6;
  field.focus();
}

function drawDetails(): void {
  const c = active();
  render(
    <>
      <div class="stack" style="align-items: center; text-align: center">
        <Avatar c={c} cls="avatar-xl" />
        <div class="stack-sm" style="gap: 2px; align-items: center"><h3>{c.name}</h3><span class="small muted">{c.status}</span></div>
      </div>
      <div class="stack-sm">
        <span class="eyebrow">Shared</span>
        <div class="shared">
          {["#ffd166", "#7bdff2", "#b388ff", "#95e06c", "#ff9f80", "#f6c6ea"].map((t) => <span style={{ background: t }}></span>)}
        </div>
      </div>
      <div class="stack-sm">
        <span class="eyebrow">Settings</span>
        <div class="setting" style="padding: 8px 0"><span class="small">Notifications</span><button class="switch" aria-checked="true"><span></span></button></div>
        <div class="setting" style="padding: 8px 0"><span class="small">Pin to top</span><button class="switch"><span></span></button></div>
      </div>
    </>,
    details,
  );
}

function draw(): void {
  drawInbox();
  drawThread();
  drawDetails();
}

render(<div class="chat">{inbox}{thread}{details}</div>, document.getElementById("root")!);
draw();
