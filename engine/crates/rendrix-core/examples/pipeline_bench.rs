//! CPU pipeline benchmark over large documents: style, box build, layout and display list.
//!
//! `cargo run --release -p rendrix-core --example pipeline_bench -- [--nodes 1000,10000] [--only NAME]
//! [--csv FILE] [--digest]`
//!
//! It only uses engine API that exists in v0.6.7, so the same file builds against older
//! revisions for an A/B run. `RENDRIX_THREADS` picks the worker count where the engine has one.
//! `--digest` prints a hash of the display list each scenario ends on: equal hashes mean two
//! builds (or two worker counts) painted the same thing.

use rendrix_core::{Engine, MapAssets};
use rendrix_dom::Document;
use std::fmt::Write as _;
use std::hash::{Hash, Hasher};
use std::time::Instant;

const CSS: &str = r#"
:root{--bg:#101014;--fg:#ddd;--muted:#888;--card:#1a1a1f;--line:#2a2a30;--accent:#4c8bf5;--gap:8px}
.light{--bg:#fafafa;--fg:#222;--muted:#666;--card:#fff;--line:#ddd;--accent:#2b6be0}
*{box-sizing:border-box}
body{margin:0;background:var(--bg);color:var(--fg);font:14px sans-serif}
h2{margin:0;font-size:15px;font-weight:600}
p{margin:0;line-height:1.4}
button{padding:4px 10px;border:0;border-radius:4px;background:var(--accent);color:#fff}
#list{padding:var(--gap);display:flex;flex-direction:column;gap:4px}
.item{display:flex;align-items:center;gap:12px;padding:6px 10px;background:var(--card);border:1px solid var(--line);border-radius:6px}
.item.hot{background:#24402a}
.item:hover{border-color:var(--accent)}
.idx{width:36px;color:var(--muted);font-size:12px}
.label{flex:1}
.tag{padding:2px 8px;border-radius:10px;background:var(--line);font-size:11px}
#grid{display:grid;grid-template-columns:repeat(4,1fr);gap:var(--gap);padding:var(--gap)}
.card{display:flex;flex-direction:column;gap:6px;padding:10px;background:var(--card);border:1px solid var(--line);border-radius:8px}
.card header{display:flex;justify-content:space-between;align-items:center}
.card .meta{color:var(--muted);font-size:12px}
.card .row{display:flex;gap:6px}
.card .row > span{flex:1;padding:2px 6px;background:var(--line);border-radius:4px}
.card footer{display:flex;gap:6px;justify-content:flex-end}
.nest{padding:1px;border-left:1px solid var(--line)}
.nest .leaf{color:var(--muted)}
.anim{animation:spin 2s linear infinite;width:40px;height:20px;background:var(--accent)}
@keyframes spin{from{transform:rotate(0deg);opacity:1}to{transform:rotate(360deg);opacity:.4}}
"#;

fn page(body: &str) -> Document {
    // Rules an app ships but this page does not match: real sheets are mostly these.
    let mut unused = String::new();
    for i in 0..300 {
        let _ = write!(unused, ".u{i} .v{i}:hover,.u{i}>.w{i}{{color:rgb({},{},{});padding:{}px}}", i % 256, (i * 7) % 256, (i * 13) % 256, i % 9);
    }
    Document::parse(&format!("<html><head><style>{CSS}{unused}</style></head><body>{body}</body></html>"))
}

/// A flat list; 9 nodes per item.
fn list(nodes: usize) -> Document {
    let mut b = String::from("<div id=list>");
    for i in 0..nodes / 9 {
        let _ = write!(b, "<div class=item id=i{i}><span class=idx>{i}</span><span class=label>Item number {i} with some descriptive text</span><span class=tag>tag {}</span><button>Open</button></div>", i % 7);
    }
    page(&(b + "</div>"))
}

/// Independent components in a grid; 24 nodes per card.
fn cards(nodes: usize) -> Document {
    let mut b = String::from("<div id=grid>");
    for i in 0..nodes / 24 {
        let _ = write!(
            b,
            "<section class=card id=i{i}><header><h2>Card {i}</h2><span class=meta>#{i}</span></header><p class=label>Body copy for card {i}, long enough to wrap.</p>\
             <div class=row><span>a {i}</span><span>b {i}</span><span>c {i}</span></div><footer><button>Edit</button><button>Share</button><button>Delete</button></footer></section>"
        );
    }
    page(&(b + "</div>"))
}

/// Columns of nested components, each 100 levels deep.
fn deep(nodes: usize) -> Document {
    let mut b = String::from("<div id=list>");
    for i in 0..(nodes / 201).max(1) {
        let _ = write!(b, "<div class=item id=i{i}>");
        for _ in 0..100 {
            b.push_str("<div class=nest>");
        }
        let _ = write!(b, "<span class=label>leaf {i}</span>");
        for d in 0..100 {
            let _ = write!(b, "</div>{}", if d % 2 == 0 { "<i></i>" } else { "" });
        }
        b.push_str("</div>");
    }
    page(&(b + "</div>"))
}

fn animated(count: usize) -> Document {
    let mut b = String::from("<div id=grid>");
    for i in 0..count {
        let _ = write!(b, "<div id=i{i} class=anim style=\"animation-delay:-{}ms\"></div>", (i * 37) % 2000);
    }
    page(&(b + "</div>"))
}

fn engine(doc: Document) -> Engine {
    let mut e = Engine::with_document(doc, Box::new(MapAssets::default()));
    e.set_viewport(1000.0, 700.0, 1.0);
    e
}

fn digest(e: &Engine) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let l = e.display_list();
    format!("{:?}{:?}", l.background, l.items).hash(&mut h);
    h.finish()
}

struct Row {
    name: String,
    total: Vec<f64>,
    style: Vec<f64>,
    boxes: Vec<f64>,
    taffy: Vec<f64>,
    paint: Vec<f64>,
}

fn pct(v: &[f64], p: f64) -> f64 {
    let mut v = v.to_vec();
    v.sort_by(f64::total_cmp);
    v[(((v.len() - 1) as f64) * p).round() as usize]
}

struct Args {
    nodes: Vec<usize>,
    only: Option<String>,
    csv: Option<String>,
    digest: bool,
}

fn args() -> Args {
    let mut a = Args { nodes: vec![1_000, 10_000, 50_000, 100_000], only: None, csv: None, digest: false };
    let mut it = std::env::args().skip(1);
    while let Some(k) = it.next() {
        match k.as_str() {
            "--nodes" => a.nodes = it.next().expect("--nodes N,N").split(',').map(|n| n.parse().expect("a node count")).collect(),
            "--only" => a.only = it.next(),
            "--csv" => a.csv = it.next(),
            "--digest" => a.digest = true,
            _ => panic!("unknown argument {k}"),
        }
    }
    a
}

fn main() {
    // Deep trees recurse further than the 1 MB a Windows main thread has.
    std::thread::Builder::new().stack_size(256 << 20).spawn(bench).expect("bench thread").join().expect("bench");
}

fn bench() {
    let args = args();
    let mut rows: Vec<Row> = Vec::new();
    let mut run = |name: String, e: &mut Engine, n: usize, step: &mut dyn FnMut(&mut Engine, usize)| {
        if args.only.as_ref().is_some_and(|o| !name.contains(o.as_str())) {
            return;
        }
        let mut r = Row { name, total: vec![], style: vec![], boxes: vec![], taffy: vec![], paint: vec![] };
        let mut now = e.now;
        for i in 0..n + 3 {
            step(e, i);
            now += 0.016;
            let t = Instant::now();
            e.update(now);
            let total = t.elapsed().as_secs_f64() * 1e3;
            if i < 3 {
                continue;
            }
            let ms = |us: u64| us as f64 / 1e3;
            r.total.push(total);
            r.style.push(ms(e.stats.last_style_micros));
            r.boxes.push(ms(e.stats.last_box_build_micros));
            r.taffy.push(ms(e.stats.last_taffy_layout_micros));
            r.paint.push(ms(e.stats.last_paint_micros));
        }
        println!(
            "{:<34} n={:<4} median {:>8.3}  p95 {:>8.3}  p99 {:>8.3}  | style {:>8.3} box {:>7.3} taffy {:>8.3} paint {:>7.3}{}",
            r.name, r.total.len(), pct(&r.total, 0.5), pct(&r.total, 0.95), pct(&r.total, 0.99),
            pct(&r.style, 0.5), pct(&r.boxes, 0.5), pct(&r.taffy, 0.5), pct(&r.paint, 0.5),
            if args.digest { format!("  {:016x}", digest(e)) } else { String::new() }
        );
        rows.push(r);
    };

    let shapes: [(&str, fn(usize) -> Document); 3] = [("list", list), ("cards", cards), ("deep", deep)];
    for &nodes in &args.nodes {
        for (shape, make) in shapes {
            let label = |s: &str| format!("{shape}/{nodes}/{s}");
            if args.only.as_ref().is_some_and(|o| !["first", "theme", "class", "text", "resize", "scroll"].iter().any(|s| label(s).contains(o.as_str()))) {
                continue;
            }
            let n = if nodes >= 50_000 { 20 } else { 60 };
            // A fresh engine per sample: construction and teardown are not timed.
            let firsts = if nodes >= 50_000 { 3 } else { 7 };
            if args.only.as_ref().is_none_or(|o| label("first").contains(o.as_str())) {
                let mut t = Vec::new();
                let (mut st, mut bx, mut tf, mut pt) = (vec![], vec![], vec![], vec![]);
                for _ in 0..firsts {
                    let mut e = engine(make(nodes));
                    let s = Instant::now();
                    e.update(0.0);
                    t.push(s.elapsed().as_secs_f64() * 1e3);
                    st.push(e.stats.last_style_micros as f64 / 1e3);
                    bx.push(e.stats.last_box_build_micros as f64 / 1e3);
                    tf.push(e.stats.last_taffy_layout_micros as f64 / 1e3);
                    pt.push(e.stats.last_paint_micros as f64 / 1e3);
                }
                println!("{:<34} n={:<4} median {:>8.3}  max {:>8.3}  | style {:>8.3} box {:>7.3} taffy {:>8.3} paint {:>7.3}", label("first"), firsts, pct(&t, 0.5), pct(&t, 1.0), pct(&st, 0.5), pct(&bx, 0.5), pct(&tf, 0.5), pct(&pt, 0.5));
            }
            let mut e = engine(make(nodes));
            e.update(0.0);
            let items = (0..).take_while(|i| e.doc.get_element_by_id(&format!("i{i}")).is_some()).count();
            let nth = move |e: &Engine, i: usize| e.doc.get_element_by_id(&format!("i{}", (i * 37) % items)).unwrap();
            run(label("theme"), &mut e, n, &mut |e, _| {
                let b = e.doc.body().unwrap();
                e.doc.toggle_class(b, "light", None);
            });
            run(label("class"), &mut e, n, &mut |e, i| {
                let id = nth(e, i);
                e.doc.toggle_class(id, "hot", None);
            });
            run(label("text"), &mut e, n, &mut |e, i| {
                let id = nth(e, i);
                let l = e.doc.query_selector(id, ".label").unwrap().unwrap();
                e.doc.set_text_content(l, &format!("Updated {i}"));
            });
            run(label("resize"), &mut e, n, &mut |e, i| e.set_viewport(1000.0 - (i % 2) as f32 * 40.0, 700.0, 1.0));
            run(label("scroll"), &mut e, n, &mut |e, i| {
                let html = e.doc.document_element().unwrap();
                e.set_scroll(html, 0.0, (i * 48) as f32);
            });
        }
    }
    for count in [100, 500, 2000] {
        let mut e = engine(animated(count));
        e.update(0.0);
        run(format!("animated/{count}"), &mut e, 60, &mut |_, _| {});
    }

    if let Some(path) = &args.csv {
        let mut out = String::from("scenario,samples,median_ms,p95_ms,p99_ms,style_ms,box_ms,taffy_ms,paint_ms\n");
        for r in &rows {
            let _ = writeln!(out, "{},{},{:.4},{:.4},{:.4},{:.4},{:.4},{:.4},{:.4}", r.name, r.total.len(), pct(&r.total, 0.5), pct(&r.total, 0.95), pct(&r.total, 0.99), pct(&r.style, 0.5), pct(&r.boxes, 0.5), pct(&r.taffy, 0.5), pct(&r.paint, 0.5));
        }
        std::fs::write(path, out).expect("write csv");
    }
}
