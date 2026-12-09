//! 3D forward-pass benchmark: one instanced mesh versus the same copies as separate meshes.
//!
//! Both scenes hold 1000 identical boxes at the same transforms and the same lights, so the only
//! difference is how the geometry reaches the GPU. The draw count each scene records is printed
//! next to its timing, because that is the number instancing exists to reduce.

use criterion::{criterion_group, criterion_main, Criterion};
use rendrix_css::Color;
use rendrix_gfx::scene3d;
use rendrix_gfx::{DisplayList, GpuContext, Item, Renderer, Scene3DItem, TextSystem};

const COUNT: usize = 1000;

fn transforms() -> Vec<(f32, f32, f32)> {
    (0..COUNT)
        .map(|i| {
            let col = (i % 40) as f32 - 20.0;
            let row = (i / 40) as f32 - 12.0;
            (col * 0.22, row * 0.22, i as f32 * 0.17)
        })
        .collect()
}

fn instanced_desc() -> String {
    let instances: Vec<String> = transforms()
        .iter()
        .map(|(x, y, r)| format!(r#"{{"pos": [{x}, {y}, 0], "rotEulerDeg": [25, 40, {r}], "scale": 0.08}}"#))
        .collect();
    format!(
        r#"{{"camera": {{"position": [0, 0, 14]}},
             "meshes": [{{"geo": {{"kind": "box"}}, "material": {{"color": [0.8, 0.65, 0.35, 1], "metal": 0.3, "rough": 0.4}}, "instances": [{}]}}],
             "lights": [{{"kind": "dir", "dir": [0.35, -0.6, -0.7], "intensity": 1.2}}, {{"kind": "ambient", "intensity": 0.45}}]}}"#,
        instances.join(",")
    )
}

fn separate_desc() -> String {
    let meshes: Vec<String> = transforms()
        .iter()
        .map(|(x, y, r)| {
            format!(
                r#"{{"geo": {{"kind": "box"}}, "material": {{"color": [0.8, 0.65, 0.35, 1], "metal": 0.3, "rough": 0.4}},
                    "transform": {{"pos": [{x}, {y}, 0], "rotEulerDeg": [25, 40, {r}], "scale": 0.08}}}}"#
            )
        })
        .collect();
    format!(
        r#"{{"camera": {{"position": [0, 0, 14]}},
             "meshes": [{}],
             "lights": [{{"kind": "dir", "dir": [0.35, -0.6, -0.7], "intensity": 1.2}}, {{"kind": "ambient", "intensity": 0.45}}]}}"#,
        meshes.join(",")
    )
}

fn run(c: &mut Criterion) {
    let Ok(ctx) = GpuContext::headless() else {
        eprintln!("no GPU adapter, skipping the 3D benchmark");
        return;
    };
    let mut r = Renderer::new(ctx.device, ctx.queue, wgpu::TextureFormat::Rgba8Unorm);
    let mut text = TextSystem::new();
    let (w, h) = (512u32, 512u32);
    let mut frame = |scene_id: u64, desc: &str| {
        scene3d::upsert_scene(scene_id, desc).expect("scene");
        let mut list = DisplayList::new(w as f32, h as f32, Color::from_u8(10, 12, 16, 1.0));
        list.push(Item::Scene3D(Scene3DItem { scene_id, rect: [0.0, 0.0, w as f32, h as f32] }));
        let _ = r.render_to_rgba(&list, &mut text, (w, h), 1.0);
        (r.last_3d_draws, r.last_3d_instances)
    };

    // Warm both paths once so the pipelines and buffers are resident before timing.
    let (id_draws, id_instances) = frame(11, &instanced_desc());
    let (sp_draws, sp_instances) = frame(12, &separate_desc());
    eprintln!("instanced: {id_draws} draw calls for {id_instances} instances of one box");
    eprintln!("separate:  {sp_draws} draw calls for {sp_instances} meshes");

    let instanced = instanced_desc();
    let separate = separate_desc();
    let mut group = c.benchmark_group("scene3d");
    group.sample_size(30);
    group.bench_function(format!("{COUNT} boxes instanced ({id_draws} draw, {id_instances} instances)"), |b| {
        b.iter(|| frame(11, &instanced))
    });
    group.bench_function(format!("{COUNT} boxes separate ({sp_draws} draws, {sp_instances} instances)"), |b| {
        b.iter(|| frame(12, &separate))
    });
    group.finish();
}

criterion_group!(benches, run);
criterion_main!(benches);
