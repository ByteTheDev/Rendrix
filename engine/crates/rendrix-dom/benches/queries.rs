use criterion::{criterion_group, criterion_main, Criterion};
use rendrix_dom::Document;

fn queries(c: &mut Criterion) {
    let mut html = String::from("<main>");
    for i in 0..1000 {
        html.push_str(&format!(
            "<div class=item id=i{i}><span>{i}</span><span>Label</span><span>Tag</span><button>Open</button></div>"
        ));
    }
    html.push_str("</main>");
    let mut doc = Document::parse(&html);
    let root = doc.root();
    c.bench_function("dom/snapshot", |b| b.iter(|| doc.depth_first(root)));
    c.bench_function("dom/id_middle", |b| {
        b.iter(|| doc.get_element_by_id("i500"))
    });
    c.bench_function("dom/first", |b| {
        b.iter(|| doc.query_selector(root, ".item").unwrap())
    });
    c.bench_function("dom/all", |b| {
        b.iter(|| doc.query_selector_all(root, ".item").unwrap())
    });

    let buttons = doc.get_elements_by_tag_name(root, "button");
    doc.take_dirty();
    for (name, update) in [
        (
            "hover",
            Document::set_hover_chain as fn(&mut Document, Option<rendrix_dom::NodeId>),
        ),
        ("active", Document::set_active_chain),
        ("focus", Document::set_focus),
    ] {
        let mut i = 0;
        c.bench_function(&format!("interaction/{name}"), |b| {
            b.iter(|| {
                i = (i + 1) % buttons.len();
                update(&mut doc, Some(buttons[i]));
                doc.take_dirty()
            })
        });
    }
}

criterion_group!(benches, queries);
criterion_main!(benches);
