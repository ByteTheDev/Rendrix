//! `rendrix-runtime bench`: measures the frame pipeline on a synthetic list UI.
//!
//! Every number is wall-clock on this machine and this build; run it with `--release`. The scenarios
//! separate the CPU stages (style, layout, paint list) from GPU submission so regressions are attributable.

use crate::bundle::AppBundle;
use crate::headless::Headless;
use crate::session::last_script_run_nanos;
use rendrix_gfx::text::{last_font_db_cache_hit, last_font_db_load_nanos};
use std::time::{Duration, Instant};

fn bundle(items: usize) -> AppBundle {
    let html = r#"<html><head><style>
      body{margin:0;background:#101010;color:#ddd;font:14px "Segoe UI",sans-serif}
      #list{padding:8px;display:flex;flex-direction:column;gap:4px}
      .item{display:flex;align-items:center;gap:12px;padding:6px 10px;background:#1a1a1a;border:1px solid #262626;border-radius:6px;transition:background-color 150ms}
      .item.hot{background:#24402a}
      .idx{width:36px;color:#888;font-size:12px}
      .label{flex:1}
      .tag{padding:2px 8px;border-radius:10px;background:#2b2b2b;font-size:11px}
      .item button{padding:4px 10px;border:0;border-radius:4px;background:#e5e5e5}
    </style></head><body><div id=list></div><script type=module src=main.js></script></body></html>"#;
    let js = format!(
        "const list = document.getElementById('list'); const frag = document.createDocumentFragment();
         for (let i = 0; i < {items}; i++) {{ const d = document.createElement('div'); d.className = 'item'; d.id = 'i' + i;
           d.innerHTML = '<span class=idx>' + i + '</span><span class=label>Item number ' + i + ' with some descriptive text</span><span class=tag>tag ' + (i % 7) + '</span><button>Open</button>'; frag.appendChild(d); }}
         list.appendChild(frag);"
    );
    let mut b = AppBundle::from_json(r#"{"format":"rendrix-app/1","name":"bench","html":"","width":1000,"height":700}"#).unwrap();
    b.html = html.to_string();
    b.modules.insert("main.js".into(), js);
    b
}

fn median(v: &mut [f64]) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[v.len() / 2]
}

struct Sample {
    name: &'static str,
    total_ms: f64,
    style_ms: f64,
    layout_ms: f64,
    /// Box generation (patch/rebuild) inside the layout column.
    box_ms: f64,
    /// Taffy sync + solve inside the layout column.
    taffy_ms: f64,
    /// The Taffy column split: box→Taffy sync, Taffy's own solve, geometry collect.
    sync_ms: f64,
    solve_ms: f64,
    collect_ms: f64,
    paint_ms: f64,
    gpu_ms: f64,
    /// M0: median newly shaped paragraphs per frame (`TextSystem::shape_count` delta).
    shapes: f64,
    /// M0: median engine restyles per frame (`EngineStats::restyles` delta).
    restyles: f64,
    /// M0: median engine layouts per frame (`EngineStats::layouts` delta).
    layouts_n: f64,
}

/// One-time cold-start breakdown. These are distinct metrics so a quiet-machine run can say *where*
/// the startup time went; they are deliberately separate from the per-scenario `Sample` table so the
/// existing bench output format is unchanged (this section is additive). A single observation is not
/// a publishable number — see the re-measurement note in PERFORMANCE_AUDIT.md.
#[derive(Debug, Default)]
struct StartupBreakdown {
    setup_ms: f64,
    font_db_ms: f64,
    font_db_cache_hit: bool,
    js_dom_ms: f64,
    other_setup_ms: f64,
    first_frame_ms: f64,
    first_restyle_ms: f64,
    first_box_build_ms: f64,
    first_taffy_ms: f64,
    first_shape_ms: f64,
    first_prewarm_ms: f64,
    first_paint_ms: f64,
    first_gpu_submit_ms: f64,
    first_frame_shapes: usize,
    first_frame_rewraps: usize,
    first_cache_hits: usize,
    first_cache_len: usize,
}

impl StartupBreakdown {
    fn print(&self) {
        println!("\nStartup breakdown (single observation — re-run on a quiet machine before publishing):");
        println!("  setup total              {:8.2} ms", self.setup_ms);
        println!("    font DB load           {:8.2} ms  ({})", self.font_db_ms, if self.font_db_cache_hit { "cache hit" } else { "full scan" });
        println!("      (loads on a background thread; overlaps JS eval and the rest of setup)");
        println!("    JS DOM construction    {:8.2} ms", self.js_dom_ms);
        println!("    other setup            {:8.2} ms  (DOM parse, JS engine init, GPU init)", self.other_setup_ms);
        println!("  first frame (CPU)        {:8.2} ms", self.first_frame_ms);
        println!("    first restyle          {:8.2} ms", self.first_restyle_ms);
        println!("    first box build        {:8.2} ms", self.first_box_build_ms);
        println!("    first Taffy layout     {:8.2} ms", self.first_taffy_ms);
        println!("    first text shaping     {:8.2} ms  ({} paragraphs)", self.first_shape_ms, self.first_frame_shapes);
        println!("    template rewraps       {:8}  (paragraphs built by clone+rewrap, no rustybuzz)", self.first_frame_rewraps);
        println!("    first prewarm          {:8.2} ms  (parallel shaping between box build and layout; 0 when skipped)", self.first_prewarm_ms);
        println!("    text cache on frame 1  {:8} hits, {} entries", self.first_cache_hits, self.first_cache_len);
        println!("    first paint (display)  {:8.2} ms", self.first_paint_ms);
        println!("  first GPU submit         {:8.2} ms  (render + device poll)", self.first_gpu_submit_ms);
        println!("  (text shaping overlaps layout + display paint; do not sum the indented rows)");
    }
}

pub fn run(items: usize, iterations: usize) -> Result<(), String> {
    let t0 = Instant::now();
    let mut h = Headless::new(&bundle(items), (1000, 700), 1.0)?;
    let startup = t0.elapsed();
    let first = Instant::now();
    h.session.frame();
    let first_frame = first.elapsed();
    // Snapshot the first update's phase timings before any later frame can overwrite them, plus
    // the first GPU submit of the freshly built display list. These feed only the breakdown below.
    let fs = h.session.engine.borrow().stats.clone();
    let shapes_first = h.session.engine.borrow().text_system().shape_count;
    let rewraps_first = h.session.engine.borrow().text_system().rewrap_count;
    let cache_first = h.session.engine.borrow().text_system().cache_hits;
    let cache_len_first = h.session.engine.borrow().text_system().cache_len();
    let gpu_first = h.render_timed();
    h.settle(Duration::from_secs(1));
    let nodes = h.session.engine.borrow().doc.node_count();
    println!("Rendrix pipeline benchmark: {items} list items, {nodes} DOM nodes, 1000x700 @1x on {}", h.adapter);
    println!("startup (runtime + JS builds the DOM + first frame): {:.1} ms ({:.1} ms of it the first frame)\n", startup.as_secs_f64() * 1000.0, first_frame.as_secs_f64() * 1000.0);

    let setup = startup.as_secs_f64() * 1000.0;
    let font_db = last_font_db_load_nanos() as f64 / 1e6;
    let js_dom = last_script_run_nanos() as f64 / 1e6;
    StartupBreakdown {
        setup_ms: setup,
        font_db_ms: font_db,
        font_db_cache_hit: last_font_db_cache_hit(),
        js_dom_ms: js_dom,
        other_setup_ms: (setup - font_db - js_dom).max(0.0),
        first_frame_ms: first_frame.as_secs_f64() * 1000.0,
        first_restyle_ms: fs.first_style_micros as f64 / 1000.0,
        first_box_build_ms: fs.first_box_build_micros as f64 / 1000.0,
        first_taffy_ms: fs.first_taffy_layout_micros as f64 / 1000.0,
        first_shape_ms: fs.first_text_shape_micros as f64 / 1000.0,
        first_prewarm_ms: fs.first_prewarm_micros as f64 / 1000.0,
        first_paint_ms: fs.first_paint_micros as f64 / 1000.0,
        first_gpu_submit_ms: gpu_first.as_secs_f64() * 1000.0,
        first_frame_shapes: shapes_first,
        first_frame_rewraps: rewraps_first,
        first_cache_hits: cache_first,
        first_cache_len: cache_len_first,
    }
    .print();

    let mut results: Vec<Sample> = Vec::new();
    let mut measure = |h: &mut Headless, name: &'static str, mut mutate: Box<dyn FnMut(&mut Headless, usize)>| {
        let (mut total, mut style, mut layout, mut paint, mut gpu) = (vec![], vec![], vec![], vec![], vec![]);
        let (mut box_ms, mut taffy_ms, mut sync_ms, mut solve_ms, mut collect_ms) =
            (vec![], vec![], vec![], vec![], vec![]);
        // M0 counters: per-frame deltas of shaping work and pipeline counters.
        let (mut shapes, mut restyles, mut layouts_n) = (vec![], vec![], vec![]);
        // Let the previous scenario's transitions finish first, so each scenario measures only
        // its own work (a 150 ms `transition` left running by the class toggles otherwise adds
        // ~30 animating units to every frame of the next scenario).
        h.settle(Duration::from_secs(1));
        // Warm up caches (glyph atlas, paragraph cache) before measuring.
        for i in 0..3 {
            mutate(h, i);
            h.session.frame();
            h.render_timed();
        }
        let mut prev_shapes = h.session.engine.borrow().text_system().shape_count;
        let mut prev_stats = h.session.engine.borrow().stats.clone();
        for i in 0..iterations {
            mutate(h, i + 3);
            let t = Instant::now();
            h.session.frame();
            let cpu = t.elapsed().as_secs_f64() * 1000.0;
            let st = h.session.engine.borrow().stats.clone();
            let cur_shapes = h.session.engine.borrow().text_system().shape_count;
            let g = h.render_timed().as_secs_f64() * 1000.0;
            total.push(cpu + g);
            style.push(st.last_style_micros as f64 / 1000.0);
            layout.push(st.last_layout_micros as f64 / 1000.0);
            box_ms.push(st.last_box_build_micros as f64 / 1000.0);
            taffy_ms.push(st.last_taffy_layout_micros as f64 / 1000.0);
            sync_ms.push(st.last_taffy_sync_micros as f64 / 1000.0);
            solve_ms.push(st.last_taffy_solve_micros as f64 / 1000.0);
            collect_ms.push(st.last_taffy_collect_micros as f64 / 1000.0);
            paint.push(st.last_paint_micros as f64 / 1000.0);
            gpu.push(g);
            shapes.push((cur_shapes - prev_shapes) as f64);
            restyles.push((st.restyles - prev_stats.restyles) as f64);
            layouts_n.push((st.layouts - prev_stats.layouts) as f64);
            prev_shapes = cur_shapes;
            prev_stats = st;
        }
        results.push(Sample {
            name,
            total_ms: median(&mut total),
            style_ms: median(&mut style),
            layout_ms: median(&mut layout),
            box_ms: median(&mut box_ms),
            taffy_ms: median(&mut taffy_ms),
            sync_ms: median(&mut sync_ms),
            solve_ms: median(&mut solve_ms),
            collect_ms: median(&mut collect_ms),
            paint_ms: median(&mut paint),
            gpu_ms: median(&mut gpu),
            shapes: median(&mut shapes),
            restyles: median(&mut restyles),
            layouts_n: median(&mut layouts_n),
        });
    };

    measure(&mut h, "idle frame (nothing changed)", Box::new(|_, _| {}));
    measure(
        &mut h,
        "toggle a class on 1 item",
        Box::new(move |h, i| {
            let id = h.session.engine.borrow().doc.get_element_by_id(&format!("i{}", (i * 37) % items)).unwrap();
            h.session.engine.borrow_mut().doc.toggle_class(id, "hot", None);
        }),
    );
    measure(
        &mut h,
        "change text of 1 item",
        Box::new(move |h, i| {
            let mut e = h.session.engine.borrow_mut();
            let id = e.doc.get_element_by_id(&format!("i{}", (i * 53) % items)).unwrap();
            let label = e.doc.query_selector(id, ".label").unwrap().unwrap();
            e.doc.set_text_content(label, &format!("Updated {i}"));
        }),
    );
    measure(
        &mut h,
        "hover change (pointer moves between items)",
        Box::new(|h, i| {
            h.session.pointer_move(500.0, 30.0 + (i % 12) as f32 * 34.0);
        }),
    );
    measure(
        &mut h,
        "scroll by one wheel notch",
        Box::new(|h, i| {
            h.session.wheel(500.0, 300.0, 0.0, if i % 2 == 0 { 48.0 } else { -48.0 });
        }),
    );
    measure(
        &mut h,
        "add + remove 10 items",
        Box::new(|h, i| {
            let mut e = h.session.engine.borrow_mut();
            let list = e.doc.get_element_by_id("list").unwrap();
            for k in 0..10 {
                let d = e.doc.create_element("div");
                e.doc.set_attr(d, "class", "item");
                e.doc.set_inner_html(d, &format!("<span class=idx>{k}</span><span class=label>added {i}</span>"));
                e.doc.append_child(list, d).unwrap();
            }
            let kids: Vec<_> = e.doc.children(list).collect();
            for k in kids.iter().rev().take(10) {
                let _ = e.doc.remove_child(list, *k);
            }
        }),
    );
    measure(
        &mut h,
        "viewport resize (full restyle + relayout)",
        Box::new(|h, i| {
            h.session.resize(1000.0 - (i % 2) as f32 * 40.0, 700.0, 1.0);
        }),
    );
    measure(
        &mut h,
        "JS handler: classList.toggle via script",
        Box::new(move |h, i| {
            let _ = h.session.js.eval(&format!("document.getElementById('i{}').classList.toggle('hot')", (i * 11) % items));
        }),
    );

    println!(
        "{:<40} {:>8} {:>7} {:>7} {:>6} {:>6} {:>6} {:>6} {:>6} {:>7} {:>7} {:>6} {:>7} {:>7}",
        "scenario (median of N)", "total ms", "style", "layout", "box", "taffy", "sync", "solve", "collect", "paint", "GPU", "shapes", "restyles", "layouts"
    );
    for r in &results {
        println!(
            "{:<40} {:>8.2} {:>7.2} {:>7.2} {:>6.2} {:>6.2} {:>6.2} {:>6.2} {:>6.2} {:>7.2} {:>7.2} {:>6.1} {:>7.1} {:>7.1}",
            r.name, r.total_ms, r.style_ms, r.layout_ms, r.box_ms, r.taffy_ms, r.sync_ms, r.solve_ms, r.collect_ms,
            r.paint_ms, r.gpu_ms, r.shapes, r.restyles, r.layouts_n
        );
    }
    // `box`+`taffy` = `layout`; `sync`+`solve`+`collect` = `taffy` (sync is the box→Taffy
    // conversion, solve is Taffy's own compute, collect is re-reading geometry into the map).
    println!("layout = box + taffy; taffy = sync + solve + collect");
    // Machine-readable copy of the table above, so A/B runs can be compared by parsing rather
    // than by eyeballing fixed-width columns.
    println!("csv,name,total_ms,style_ms,layout_ms,box_ms,taffy_ms,sync_ms,solve_ms,collect_ms,paint_ms,gpu_ms,shapes,restyles,layouts");
    for r in &results {
        println!(
            "csv,{},{:.3},{:.3},{:.3},{:.3},{:.3},{:.3},{:.3},{:.3},{:.3},{:.3},{:.0},{:.0},{:.0}",
            r.name, r.total_ms, r.style_ms, r.layout_ms, r.box_ms, r.taffy_ms, r.sync_ms, r.solve_ms, r.collect_ms,
            r.paint_ms, r.gpu_ms, r.shapes, r.restyles, r.layouts_n
        );
    }
    println!("csv,startup_total_ms,{:.3}", startup.as_secs_f64() * 1000.0);
    println!("csv,first_frame_ms,{:.3}", first_frame.as_secs_f64() * 1000.0);
    let e = h.session.engine.borrow();
    let list = e.display_list();
    println!("\nlast display list: {} items; GPU batches {}, instances {}", list.items.len(), h.render_stats().1, h.render_stats().0);
    println!("budget for 60 FPS = 16.7 ms, 120 FPS = 8.3 ms (CPU + GPU submission, excluding vsync wait)");
    Ok(())
}
