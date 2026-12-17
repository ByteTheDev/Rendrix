import { render } from "rendrix/jsx-runtime";

interface Note { id: number; book: string; title: string; body: string; quote?: string; edited: string; tags: string[] }

const books = ["Field notes", "Essays", "Reading", "Recipes"];
let notes: Note[] = [
  {
    id: 1, book: "Essays", title: "On slow software", edited: "Today, 09:12", tags: ["draft", "craft"],
    quote: "The best tools disappear into the work.",
    body: "Most of the software I love has one thing in common: it waits for me. It does not ping, nudge or celebrate. It opens instantly, remembers where I left off, and then gets out of the way.\n\nThat restraint is a design decision, and an expensive one. Every feature that is not built is a meeting someone had to win.",
  },
  { id: 2, book: "Field notes", title: "Harbour at dawn", edited: "Yesterday", tags: ["photo"], body: "Fog on the water until seven. Gulls arguing over the ferry ramp. Light came sideways through the cranes and turned everything copper for about four minutes." },
  { id: 3, book: "Reading", title: "The Overstory, part II", edited: "Mon", tags: ["book"], body: "Powers writes trees the way other novelists write weather: always present, slowly changing the mood of every scene." },
  { id: 4, book: "Essays", title: "Against dashboards", edited: "Sun", tags: ["draft"], body: "A dashboard is a promise that someone will look. Most are never opened twice." },
  { id: 5, book: "Recipes", title: "Brown butter miso pasta", edited: "12 Mar", tags: ["dinner"], body: "Brown 60g butter, whisk in a spoon of white miso and pasta water, toss with bucatini, finish with lemon and too much pepper." },
];
let book = "Essays";
let selected = 1;
let query = "";

const words = (s: string) => (s.trim() ? s.trim().split(/\s+/).length : 0);

const sidebar = (<aside class="sidebar"></aside>) as HTMLElement;
const listPane = (<section class="list-pane"></section>) as HTMLElement;
const editor = (<main class="editor"></main>) as HTMLElement;

function current(): Note | undefined {
  return notes.find((n) => n.id === selected);
}

function visible(): Note[] {
  const q = query.toLowerCase();
  return notes.filter((n) => (q ? (n.title + n.body).toLowerCase().includes(q) : n.book === book));
}

function drawSidebar(): void {
  render(
    <>
      <div class="brand"><span class="brand-mark"></span>Margin</div>
      <div class="sidebar-section eyebrow">Notebooks</div>
      {books.map((b) => (
        <div class={["nav-item", b === book && !query ? "active" : ""]} onClick={() => { book = b; query = ""; selected = visible()[0]?.id ?? 0; draw(); }}>
          {b}<span class="count">{notes.filter((n) => n.book === b).length}</span>
        </div>
      ))}
      <div class="sidebar-section eyebrow">Tags</div>
      <div class="row-sm wrap" style="padding: 0 8px">
        {[...new Set(notes.flatMap((n) => n.tags))].map((t) => <span class="tag">#{t}</span>)}
      </div>
      <div class="grow"></div>
      <p class="tiny faint" style="padding: 0 8px">{notes.length} notes · saved locally</p>
    </>,
    sidebar,
  );
}

function drawList(): void {
  const search = (<input class="input input-sm" placeholder="Search all notes" value={query} />) as HTMLInputElement;
  search.addEventListener("input", () => { query = search.value; drawList(); drawSidebar(); });
  render(
    <>
      <header>
        <div class="row-between">
          <h2 style="font-size: 30px">{query ? "Search" : book}</h2>
          <button class="btn btn-sm btn-primary" onClick={newNote}>New</button>
        </div>
        {search}
      </header>
      <div class="note-list">
        {visible().map((n) => (
          <div class={["note-card", n.id === selected ? "selected" : ""]} onClick={() => { selected = n.id; draw(); }}>
            <div class="row-between"><span class="eyebrow">{n.book}</span><span class="tiny faint">{n.edited}</span></div>
            <h4>{n.title || "Untitled"}</h4>
            <p class="clamp-2">{n.body.slice(0, 120)}</p>
          </div>
        ))}
        {visible().length === 0 ? <div class="empty"><div class="empty-mark"></div><p>Nothing here yet.</p></div> : null}
      </div>
    </>,
    listPane,
  );
}

function drawEditor(): void {
  const n = current();
  if (!n) {
    render(<div class="empty grow"><div class="empty-mark"></div><h3>No note selected</h3><p class="muted">Pick a note or start a new one.</p></div>, editor);
    return;
  }
  const title = (<input class="title-input" value={n.title} placeholder="Untitled" />) as HTMLInputElement;
  const body = (<textarea class="body-input" placeholder="Start writing…">{n.body}</textarea>) as HTMLTextAreaElement;
  const count = (<span>{words(n.body)} words</span>) as HTMLElement;
  title.addEventListener("input", () => { n.title = title.value; n.edited = "Just now"; drawList(); });
  body.addEventListener("input", () => { n.body = body.value; n.edited = "Just now"; count.textContent = `${words(n.body)} words`; drawList(); });
  render(
    <>
      <div class="editor-bar">
        <span class="faint small">{n.book}</span>
        <span class="faint small">/</span>
        <span class="small strong truncate">{n.title || "Untitled"}</span>
        <div class="grow"></div>
        {n.tags.map((t) => <span class="badge">{t}</span>)}
        <button class="btn btn-ghost btn-sm">Share</button>
        <button class="btn btn-sm" onClick={() => { notes = notes.filter((x) => x.id !== n.id); selected = visible()[0]?.id ?? 0; draw(); }}>Delete</button>
      </div>
      <div class="page">
        <div class="page-inner">
          <span class="eyebrow">{n.edited}</span>
          {title}
          {n.quote ? <blockquote class="pull">{n.quote}</blockquote> : null}
          {body}
        </div>
      </div>
      <div class="status">{count}<span>{n.body.length} characters</span><div class="grow"></div><span>Markdown</span></div>
    </>,
    editor,
  );
}

function newNote(): void {
  const id = Math.max(0, ...notes.map((n) => n.id)) + 1;
  notes = [{ id, book, title: "", body: "", edited: "Just now", tags: [] }, ...notes];
  query = "";
  selected = id;
  draw();
}

function draw(): void {
  drawSidebar();
  drawList();
  drawEditor();
}

render(<div class="notes">{sidebar}{listPane}{editor}</div>, document.getElementById("root")!);
draw();
