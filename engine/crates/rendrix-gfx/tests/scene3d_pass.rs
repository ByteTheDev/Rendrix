//! GPU tests for the forward 3D pass: instancing draw counts, shadow maps and PBR response.
//! They skip when no adapter is available, like the other renderer tests.

use rendrix_css::Color;
use rendrix_gfx::scene3d;
use rendrix_gfx::{DisplayList, GpuContext, Item, Renderer, Scene3DItem, TextSystem};

const W: u32 = 256;
const H: u32 = 256;

/// Each render gets its own scene id: the store is process-global and these tests run in
/// parallel threads.
fn scene_id() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1000);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

fn render(desc: &str, w: u32, h: u32) -> Option<(Vec<u8>, usize, usize)> {
    let ctx = GpuContext::headless().ok()?;
    let mut r = Renderer::new(ctx.device, ctx.queue, wgpu::TextureFormat::Rgba8Unorm);
    let id = scene_id();
    scene3d::upsert_scene(id, desc).expect("scene desc");
    let mut list = DisplayList::new(w as f32, h as f32, Color::from_u8(18, 18, 22, 1.0));
    list.push(Item::Scene3D(Scene3DItem { scene_id: id, rect: [0.0, 0.0, w as f32, h as f32] }));
    let mut text = TextSystem::new();
    let rgba = r.render_to_rgba(&list, &mut text, (w, h), 1.0);
    Some((rgba, r.last_3d_draws, r.last_3d_instances))
}

fn px(img: &[u8], w: u32, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * w + x) * 4) as usize;
    [img[i], img[i + 1], img[i + 2], img[i + 3]]
}

fn luma(p: [u8; 4]) -> f64 {
    0.2126 * p[0] as f64 + 0.7152 * p[1] as f64 + 0.0722 * p[2] as f64
}

fn region_mean(img: &[u8], w: u32, cx: u32, cy: u32, radius: u32) -> f64 {
    let mut sum = 0.0;
    let mut n = 0.0;
    for y in cy.saturating_sub(radius)..=(cy + radius).min(H - 1) {
        for x in cx.saturating_sub(radius)..=(cx + radius).min(W - 1) {
            sum += luma(px(img, w, x, y));
            n += 1.0;
        }
    }
    sum / n
}

/// A floor plane and a floating box; the camera looks down at both from +Z.
fn floor_and_box(light: &str, shadows: bool) -> String {
    format!(
        r#"{{
        "camera": {{ "fovY": 45, "near": 0.1, "far": 60, "position": [0, 3.2, 6], "lookAt": [0, 0.6, 0] }},
        "shadows": {shadows},
        "meshes": [
            {{ "geo": {{ "kind": "plane" }}, "material": {{ "color": [0.62, 0.62, 0.66, 1], "rough": 0.9 }},
               "transform": {{ "rotEulerDeg": [-90, 0, 0], "scale": [7, 7, 1] }} }},
            {{ "geo": {{ "kind": "box" }}, "material": {{ "color": [0.85, 0.25, 0.2, 1], "rough": 0.6 }},
               "transform": {{ "pos": [0, 1.35, 0], "rotEulerDeg": [0, 25, 0] }} }}
        ],
        "lights": [ {light} ]
    }}"#
    )
}

#[test]
fn instancing_draws_many_copies_in_one_call() {
    let mut instances = Vec::new();
    for i in 0..200 {
        let angle = i as f32 * 0.31;
        instances.push(format!(r#"{{ "pos": [{}, {}, 0], "rotEulerDeg": [0, 0, {}], "scale": [0.12, 0.12, 0.12] }}"#, (i % 20) as f32 * 0.3 - 3.0, (i / 20) as f32 * 0.3 - 1.5, angle));
    }
    let instanced = format!(
        r#"{{ "camera": {{ "position": [0, 0, 7] }},
             "meshes": [ {{ "geo": {{ "kind": "box" }}, "material": {{ "color": [0.9, 0.7, 0.3, 1] }}, "instances": [{}] }} ],
             "lights": [ {{ "kind": "dir", "dir": [0.3, -0.5, -0.8], "intensity": 1.0 }}, {{ "kind": "ambient", "intensity": 0.4 }} ] }}"#,
        instances.join(",")
    );
    let Some((img, draws, count)) = render(&instanced, W, H) else { eprintln!("no GPU adapter, skipping"); return };
    assert_eq!(draws, 1, "one geometry with 200 instances must be one draw call");
    assert_eq!(count, 200);

    // The same 200 copies as separate meshes: the draw count scales with the mesh count.
    let mut meshes = Vec::new();
    for (i, _) in instances.iter().enumerate() {
        meshes.push(format!(
            r#"{{ "geo": {{ "kind": "box" }}, "material": {{ "color": [0.9, 0.7, 0.3, 1] }},
                 "transform": {{ "pos": [{}, {}, 0], "rotEulerDeg": [0, 0, {}], "scale": [0.12, 0.12, 0.12] }} }}"#,
            (i % 20) as f32 * 0.3 - 3.0,
            (i / 20) as f32 * 0.3 - 1.5,
            i as f32 * 0.31
        ));
    }
    let separate = format!(
        r#"{{ "camera": {{ "position": [0, 0, 7] }},
             "meshes": [{}],
             "lights": [ {{ "kind": "dir", "dir": [0.3, -0.5, -0.8], "intensity": 1.0 }}, {{ "kind": "ambient", "intensity": 0.4 }} ] }}"#,
        meshes.join(",")
    );
    let Some((img2, draws2, count2)) = render(&separate, W, H) else { return };
    assert_eq!(draws2, 200, "separate meshes are 200 draw calls");
    assert_eq!(count2, 200);
    // Same geometry, same transforms, same picture: instancing changed the cost, not the output.
    let diff: f64 = img.chunks_exact(4).zip(img2.chunks_exact(4)).map(|(a, b)| (a[0] as f64 - b[0] as f64).abs()).sum::<f64>() / img.chunks_exact(4).count() as f64;
    assert!(diff < 3.0, "instanced and separate copies should render the same picture (mean |Δr| {diff})");
}

#[test]
fn a_directional_shadow_exists_and_moves_with_the_light() {
    let overhead = r#"{ "kind": "dir", "dir": [0.15, -1, 0.1], "intensity": 1.0 }"#;
    let Some((lit_img, _, _)) = render(&floor_and_box(overhead, false), W, H) else {
        eprintln!("no GPU adapter, skipping");
        return;
    };
    let Some((shadow_img, _, _)) = render(&floor_and_box(overhead, true), W, H) else { return };

    // The box centre projects to (128, 94) and the floor beneath it to (128, 153); the
    // near-vertical light puts the shadow a few pixels right of that.
    let under_lit = region_mean(&lit_img, W, 134, 156, 5);
    let under_shadow = region_mean(&shadow_img, W, 134, 156, 5);
    let far_lit = region_mean(&lit_img, W, 40, 195, 6);
    let far_shadow = region_mean(&shadow_img, W, 40, 195, 6);
    assert!(under_shadow < under_lit * 0.82, "no shadow under the box: lit {under_lit:.1}, shadowed {under_shadow:.1}");
    assert!((far_shadow - far_lit).abs() < 6.0, "the floor away from the box must not darken: {far_lit:.1} → {far_shadow:.1}");

    // Swing the light to the side: the same floor point is no longer in shadow.
    let sideways = r#"{ "kind": "dir", "dir": [0.95, -0.35, 0.1], "intensity": 1.0 }"#;
    let Some((moved_img, _, _)) = render(&floor_and_box(sideways, true), W, H) else { return };
    let under_moved = region_mean(&moved_img, W, 134, 156, 5);
    assert!(
        under_moved > under_shadow + 8.0,
        "moving the light must move the shadow: under-box {under_shadow:.1} → {under_moved:.1}"
    );
}

#[test]
fn a_point_light_casts_a_cube_shadow() {
    let point = r#"{ "kind": "point", "pos": [0.1, 4.5, 0.2], "color": [1, 1, 1], "intensity": 1.4, "range": 30.0 },
                  { "kind": "dir", "dir": [0.2, -1, 0.1], "intensity": 0.0 },
                  { "kind": "ambient", "color": [0.5, 0.5, 0.55], "intensity": 0.2 }"#;
    let Some((lit_img, _, _)) = render(&floor_and_box(point, false), W, H) else {
        eprintln!("no GPU adapter, skipping");
        return;
    };
    let Some((shadow_img, _, _)) = render(&floor_and_box(point, true), W, H) else { return };
    let under_lit = region_mean(&lit_img, W, 133, 156, 5);
    let under_shadow = region_mean(&shadow_img, W, 133, 156, 5);
    assert!(under_shadow < under_lit * 0.9, "a point light must darken the floor under the box: {under_lit:.1} → {under_shadow:.1}");
}

#[test]
fn metal_is_shaded_by_the_environment_instead_of_reading_black() {
    let sphere = |metal: f32, rough: f32| {
        format!(
            r#"{{ "camera": {{ "position": [0, 0, 3] }},
                 "meshes": [ {{ "geo": {{ "kind": "sphere" }}, "material": {{ "color": [0.95, 0.72, 0.35, 1], "metal": {metal}, "rough": {rough} }} }} ],
                 "lights": [ {{ "kind": "dir", "dir": [0.4, -0.8, -0.45], "intensity": 1.6 }},
                             {{ "kind": "ambient", "color": [0.55, 0.55, 0.6], "intensity": 0.55 }} ] }}"#
        )
    };
    let Some((metal_img, _, _)) = render(&sphere(1.0, 0.2), W, H) else {
        eprintln!("no GPU adapter, skipping");
        return;
    };
    // The sphere fills the middle of the frame. A metal with an environment term is bright and
    // tinted; the old Lambert path left it near black. Judge the sphere as a whole: the specular
    // highlight itself is close to white by design.
    let (mut r, mut g, mut b, mut n) = (0f64, 0f64, 0f64, 0f64);
    for y in 100..158 {
        for x in 100..158 {
            let p = px(&metal_img, W, x, y);
            if luma(p) < 25.0 {
                continue;
            }
            r += p[0] as f64;
            g += p[1] as f64;
            b += p[2] as f64;
            n += 1.0;
        }
    }
    assert!(n > 200.0, "the metal sphere is barely visible");
    let (r, g, b) = (r / n, g / n, b / n);
    assert!((r + g + b) / 3.0 > 40.0, "metal reads black: mean {:?}", (r, g, b));
    assert!(r > b + 5.0 && g > b, "metal should be tinted by its base colour: mean {:?}", (r, g, b));

    // Rougher metal spreads the highlight: the peak is dimmer than a mirror-like surface's.
    let Some((smooth_img, _, _)) = render(&sphere(1.0, 0.06), W, H) else { return };
    let Some((rough_img, _, _)) = render(&sphere(1.0, 0.95), W, H) else { return };
    let peak = |img: &[u8]| {
        img.chunks_exact(4)
            .map(|p| luma([p[0], p[1], p[2], 255]))
            .fold(0.0f64, f64::max)
    };
    assert!(peak(&smooth_img) > peak(&rough_img) * 1.15, "a rough surface must have a wider dimmer highlight: smooth {:.1}, rough {:.1}", peak(&smooth_img), peak(&rough_img));
}
