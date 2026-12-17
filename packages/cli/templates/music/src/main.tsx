import { render } from "rendrix/jsx-runtime";

interface Track { title: string; artist: string; album: string; secs: number; cover: string }

const albums = [
  { title: "Afterglow Index", artist: "Lumen Drive", cover: "cover-a", year: 2026 },
  { title: "Tidewater", artist: "Harbor Static", cover: "cover-b", year: 2025 },
  { title: "Low Sun Variations", artist: "Mira Okafor", cover: "cover-c", year: 2026 },
  { title: "Checkerboard Hymns", artist: "The Quiet Grid", cover: "cover-d", year: 2024 },
  { title: "Blue Hour Systems", artist: "Lumen Drive", cover: "cover-e", year: 2023 },
  { title: "Spore Pop", artist: "Fennel & Fig", cover: "cover-f", year: 2026 },
];

const tracks: Track[] = [
  { title: "Signal Flare", artist: "Lumen Drive", album: "Afterglow Index", secs: 214, cover: "cover-a" },
  { title: "Glasshouse", artist: "Lumen Drive", album: "Afterglow Index", secs: 187, cover: "cover-a" },
  { title: "Night Bus to Nowhere", artist: "Lumen Drive", album: "Afterglow Index", secs: 251, cover: "cover-a" },
  { title: "Neon Moth", artist: "Lumen Drive", album: "Afterglow Index", secs: 198, cover: "cover-a" },
  { title: "Afterglow", artist: "Lumen Drive", album: "Afterglow Index", secs: 302, cover: "cover-a" },
];

let current = 0;
let playing = true;
let position = 71;

const mmss = (s: number) => `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, "0")}`;

const trackList = (<div class="tracks"></div>) as HTMLElement;
const transport = (<footer class="transport"></footer>) as HTMLElement;

function Eq() {
  return <span class="eq"><i></i><i></i><i></i></span>;
}

function drawTracks(): void {
  render(
    <>
      {tracks.map((t, i) => (
        <div class={["track", i === current ? "playing" : ""]} onClick={() => { current = i; position = 0; playing = true; draw(); }}>
          <span class="n">{i === current && playing ? <Eq /> : String(i + 1)}</span>
          <div class="stack-sm" style="gap: 2px">
            <span class="t-title strong">{t.title}</span>
            <span class="small muted">{t.artist}</span>
          </div>
          <span class="small muted truncate">{t.album}</span>
          <span class="num small faint" style="text-align: right">{mmss(t.secs)}</span>
        </div>
      ))}
    </>,
    trackList,
  );
}

function drawTransport(): void {
  const t = tracks[current]!;
  const pct = (position / t.secs) * 100;
  render(
    <>
      <div class="row">
        <div class={["cover", t.cover]}></div>
        <div class="stack-sm grow" style="gap: 2px">
          <span class="strong truncate">{t.title}</span>
          <span class="small muted">{t.artist}</span>
        </div>
        <button class="btn btn-ghost btn-icon btn-sm" title="Like">♡</button>
      </div>
      <div class="controls">
        <div class="row">
          <button class="btn btn-ghost btn-icon btn-sm" onClick={() => step(-1)}>⏮</button>
          <button class="play" onClick={() => { playing = !playing; draw(); }}>{playing ? "❚❚" : "▶"}</button>
          <button class="btn btn-ghost btn-icon btn-sm" onClick={() => step(1)}>⏭</button>
        </div>
        <div class="scrub">
          <span style="text-align: right">{mmss(position)}</span>
          <div class="progress"><span style={{ width: `${pct}%` }}></span></div>
          <span>{mmss(t.secs)}</span>
        </div>
      </div>
      <div class="row" style="justify-content: flex-end">
        <span class="small faint">Volume</span>
        <div class="progress" style="width: 96px"><span style="width: 70%"></span></div>
      </div>
    </>,
    transport,
  );
}

function step(by: number): void {
  current = (current + by + tracks.length) % tracks.length;
  position = 0;
  draw();
}

function draw(): void {
  drawTracks();
  drawTransport();
}

setInterval(() => {
  if (!playing) return;
  position += 1;
  if (position >= tracks[current]!.secs) step(1);
  else drawTransport();
}, 1000);

const nav = ["Listen now", "Browse", "Radio"];
render(
  <div class="player">
    <aside class="sidebar">
      <div class="brand"><span class="brand-mark" style="border-radius: 50%"></span>Afterhours</div>
      {nav.map((n, i) => <div class={["nav-item", i === 0 ? "active" : ""]}>{n}</div>)}
      <div class="sidebar-section eyebrow">Your playlists</div>
      {albums.slice(0, 4).map((a) => (
        <div class="nav-item"><span class={["cover", a.cover]} style="width: 20px; height: 20px; border-radius: 4px; box-shadow: none"></span>{a.title}</div>
      ))}
    </aside>
    <main class="main">
      <section class="hero">
        <div class="cover cover-a"></div>
        <div class="stack">
          <span class="eyebrow">Album · 2026</span>
          <h1>Afterglow Index</h1>
          <p class="muted">Lumen Drive · 5 songs, 19 min</p>
          <div class="row" style="margin-top: 8px">
            <button class="btn btn-primary btn-lg" onClick={() => { playing = true; draw(); }}>Play</button>
            <button class="btn btn-lg">Shuffle</button>
            <button class="btn btn-ghost btn-icon">···</button>
          </div>
        </div>
      </section>
      {trackList}
      <section class="stack">
        <div class="row-between"><h2>New for you</h2><button class="btn btn-ghost btn-sm">See all</button></div>
        <div class="shelf">
          {albums.map((a) => (
            <div class="album">
              <div class={["cover", a.cover]}></div>
              <span class="strong small truncate">{a.title}</span>
              <span class="tiny muted">{a.artist} · {a.year}</span>
            </div>
          ))}
        </div>
      </section>
    </main>
    {transport}
  </div>,
  document.getElementById("root")!,
);
draw();
