import { render } from "rendrix/jsx-runtime";

const sections = ["Profile", "Notifications", "Appearance", "Plan & billing", "Security"];
let section = "Profile";
const prefs: Record<string, boolean> = { digest: true, mentions: true, product: false, sounds: true, compact: false, reduce: false };
let swatch = 0;
let density = "Comfortable";
let toast: string | null = null;

const navHost = (<nav class="stack-sm"></nav>) as HTMLElement;
const contentHost = (<div class="content-inner"></div>) as HTMLElement;
const toastHost = (<div class="saved"></div>) as HTMLElement;

function flash(msg: string): void {
  toast = msg;
  drawToast();
  setTimeout(() => { toast = null; drawToast(); }, 1800);
}

function drawToast(): void {
  render(toast ? <div class="toast"><span class="dot dot-success"></span>{toast}</div> : <></>, toastHost);
}

function Toggle(props: { k: string; title: string; desc: string }) {
  return (
    <div class="setting">
      <div class="setting-text"><span class="setting-title">{props.title}</span><span class="setting-desc">{props.desc}</span></div>
      <button class="switch" aria-checked={String(prefs[props.k])} onClick={() => { prefs[props.k] = !prefs[props.k]; draw(); flash("Preference saved"); }}><span></span></button>
    </div>
  );
}

function Heading(props: { title: string; desc: string }) {
  return <div class="section-title"><h2>{props.title}</h2><p class="muted">{props.desc}</p></div>;
}

function content() {
  return (
    <>
      <div class="stack-sm">
        <span class="eyebrow">Settings</span>
        <h1>{section}</h1>
      </div>

      <section class="card stack">
        <Heading title="Your profile" desc="This is how teammates see you across the workspace." />
        <div class="profile">
          <span class="avatar">EV</span>
          <div class="stack-sm">
            <div class="row"><button class="btn btn-sm">Upload photo</button><button class="btn btn-ghost btn-sm">Remove</button></div>
            <span class="tiny faint">PNG or JPG, at least 256 × 256.</span>
          </div>
        </div>
        <div class="grid-2">
          <label class="field"><span class="field-label">Full name</span><input class="input" value="Elena Vasquez" /></label>
          <label class="field"><span class="field-label">Display name</span><input class="input" value="elena" /></label>
        </div>
        <label class="field"><span class="field-label">Bio</span><textarea class="textarea">Product designer. Plants, film cameras, slow mornings.</textarea><span class="field-hint">Shown on your profile card. 140 characters max.</span></label>
        <div class="card-footer" style="margin-top: 0"><button class="btn btn-ghost">Cancel</button><button class="btn btn-primary" onClick={() => flash("Profile updated")}>Save changes</button></div>
      </section>

      <section class="card">
        <Heading title="Notifications" desc="Choose what reaches you, and how loudly." />
        <Toggle k="digest" title="Weekly digest" desc="A Monday summary of everything you follow." />
        <Toggle k="mentions" title="Mentions and replies" desc="Notify me when someone @mentions me." />
        <Toggle k="product" title="Product news" desc="Occasional notes about new features." />
        <Toggle k="sounds" title="Sounds" desc="Play a soft chime for direct messages." />
      </section>

      <section class="card stack">
        <Heading title="Appearance" desc="Accent and density apply to this device only." />
        <div class="setting" style="padding-top: 0">
          <div class="setting-text"><span class="setting-title">Accent</span><span class="setting-desc">Used for buttons, links and focus rings.</span></div>
          <div class="swatches">
            {["#4f7a5a", "#b5654a", "#5a6fa8", "#8a6aa8", "#2f2f2a"].map((c, i) => (
              <span class={["swatch", i === swatch ? "on" : ""]} style={{ background: c }} onClick={() => { swatch = i; draw(); }}></span>
            ))}
          </div>
        </div>
        <div class="setting">
          <div class="setting-text"><span class="setting-title">Density</span><span class="setting-desc">How much fits on screen.</span></div>
          <div class="seg">{["Compact", "Comfortable", "Roomy"].map((d) => <button class={d === density ? "active" : ""} onClick={() => { density = d; draw(); }}>{d}</button>)}</div>
        </div>
        <Toggle k="reduce" title="Reduce motion" desc="Tone down transitions and animated effects." />
      </section>

      <section class="card plan">
        <div class="stack-sm">
          <span class="eyebrow">Current plan</span>
          <div class="row" style="align-items: baseline"><span class="big">Studio</span><span class="muted">$18 / seat / month</span></div>
          <span class="small muted">6 of 10 seats used · renews 1 March</span>
          <div class="progress" style="width: 260px; margin-top: 6px"><span style="width: 60%"></span></div>
        </div>
        <div class="stack-sm"><button class="btn btn-primary">Upgrade</button><button class="btn btn-ghost btn-sm">Invoices</button></div>
      </section>

      <section class="card danger">
        <div class="row-between">
          <div class="setting-text"><span class="setting-title">Delete workspace</span><span class="setting-desc">Removes every project, file and member. This cannot be undone.</span></div>
          <button class="btn btn-danger">Delete…</button>
        </div>
      </section>
    </>
  );
}

function draw(): void {
  render(
    <>
      {sections.map((s) => <div class={["nav-item", s === section ? "active" : ""]} onClick={() => { section = s; draw(); }}>{s}</div>)}
    </>,
    navHost,
  );
  render(content(), contentHost);
}

render(
  <div class="settings">
    <aside class="sidebar">
      <div class="brand"><span class="brand-mark" style="border-radius: 50%"></span>Grove</div>
      <div class="input-group" style="margin-bottom: 12px"><span class="faint">⌕</span><input class="input" placeholder="Search settings" /></div>
      {navHost}
      <div class="grow"></div>
      <div class="callout small"><span>New: shared spaces are here. <a>Learn more</a></span></div>
    </aside>
    <main class="content">{contentHost}</main>
    {toastHost}
  </div>,
  document.getElementById("root")!,
);
draw();
