//! Frames that reuse earlier work (cached layers, partial redraws) must look exactly like frames
//! drawn from nothing, and application shaders must stay inside their element.

use rendrix_css::{Color, FilterOp};
use rendrix_gfx::effects::{source, Effect, EffectProgram};
use rendrix_gfx::*;
use std::sync::Arc;

const SIZE: (u32, u32) = (200, 160);

struct Pair {
    reusing: Renderer,
    fresh: Renderer,
    text: TextSystem,
    ctx: GpuContext,
}

fn pair() -> Option<Pair> {
    let Ok(ctx) = GpuContext::headless() else {
        eprintln!("no GPU adapter, skipping");
        return None;
    };
    let make = || Renderer::new(ctx.device.clone(), ctx.queue.clone(), wgpu::TextureFormat::Rgba8Unorm);
    let (reusing, mut fresh) = (make(), make());
    fresh.set_reuse(false);
    Some(Pair { reusing, fresh, text: TextSystem::new(), ctx })
}

impl Pair {
    /// Draw with both renderers, insist on equal pixels, and return them.
    #[track_caller]
    fn draw(&mut self, l: &DisplayList) -> Vec<u8> {
        let a = self.reusing.render_to_rgba(l, &mut self.text, SIZE, 1.0);
        let b = self.fresh.render_to_rgba(l, &mut self.text, SIZE, 1.0);
        if let Some(i) = a.iter().zip(&b).position(|(a, b)| a != b) {
            let p = i / 4;
            panic!("pixel {},{}: reused {:?}, fresh {:?}", p % SIZE.0 as usize, p / SIZE.0 as usize, &a[p * 4..p * 4 + 4], &b[p * 4..p * 4 + 4]);
        }
        a
    }
}

fn list() -> DisplayList {
    DisplayList::new(SIZE.0 as f32, SIZE.1 as f32, Color::WHITE)
}

fn rect(x: f32, y: f32, w: f32, h: f32, c: Color) -> Item {
    Item::Rect(RectItem { rect: [x, y, w, h], radii: [3.0; 4], fill: Fill::Solid(c), border: None })
}

fn px(img: &[u8], x: u32, y: u32) -> [u8; 4] {
    let i = ((y * SIZE.0 + x) * 4) as usize;
    img[i..i + 4].try_into().unwrap()
}

fn near(a: [u8; 4], b: [u8; 4]) -> bool {
    a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 2)
}

/// A small deterministic generator, so a failure repeats.
struct Rng(u32);
impl Rng {
    fn next(&mut self, n: u32) -> u32 {
        self.0 = self.0.wrapping_mul(1664525).wrapping_add(1013904223);
        (self.0 >> 8) % n
    }
}

#[test]
fn partial_redraws_match_full_ones_whatever_changes() {
    let Some(mut p) = pair() else { return };
    let mut rng = Rng(7);
    let mut items: Vec<Item> = (0..40).map(|i| rect((i % 8) as f32 * 25.0, (i / 8) as f32 * 30.0, 30.0, 34.0, Color::rgba(0.02 * i as f32, 0.5, 1.0 - 0.02 * i as f32, if i % 3 == 0 { 0.5 } else { 1.0 }))).collect();
    items.push(Item::Shadow(ShadowItem { rect: [60.0, 60.0, 40.0, 30.0], radii: [6.0; 4], blur: 12.0, color: Color::rgba(0.0, 0.0, 0.0, 0.6), inset: false, hole: [0.0; 4] }));
    let mut partial = 0;
    for frame in 0..80 {
        let i = rng.next(items.len() as u32) as usize;
        let at = (rng.next(180) as f32 + 0.5, rng.next(140) as f32);
        match rng.next(6) {
            0 => drop(items.remove(i)),
            1 => items.insert(i, rect(at.0, at.1, 12.0, 9.0, Color::rgba(1.0, 0.0, 0.0, 0.7))),
            2 => items.insert(i, Item::Shadow(ShadowItem { rect: [at.0, at.1, 14.0, 10.0], radii: [2.0; 4], blur: 8.0, color: Color::rgba(0.0, 0.0, 1.0, 0.5), inset: false, hole: [0.0; 4] })),
            3 => {} // the same frame again
            _ => {
                if let Item::Rect(r) = &mut items[i] {
                    r.fill = Fill::Solid(Color::rgba(frame as f32 / 80.0, 0.3, 0.6, 0.8));
                }
            }
        }
        let mut l = list();
        l.push(Item::PushClip { rect: [4.0, 4.0, 190.0, 150.0], radius: 9.0 });
        l.push(Item::PushTransform([0.98, 0.06, -0.06, 0.98, 3.0, 0.0]));
        items.iter().for_each(|i| l.push(i.clone()));
        l.push(Item::PopTransform);
        l.push(Item::PopClip);
        p.draw(&l);
        let s = p.reusing.frame_stats();
        partial += (s.damaged_pixels < s.pixels) as u32;
    }
    assert!(partial > 40, "only {partial} of 80 frames were partial");
}

#[test]
fn new_pixels_behind_the_same_image_are_damage() {
    let Some(mut p) = pair() else { return };
    let mut l = list();
    l.push(Item::Image(ImageItem { image: 3, rect: [20.0, 20.0, 16.0, 16.0], radii: [0.0; 4], uv: [0.0, 0.0, 1.0, 1.0] }));
    for i in 0..8u8 {
        let img = [i * 30, 0, 0, 255].repeat(16 * 16);
        p.reusing.upload_image_as(3, &img, 16, 16);
        p.fresh.upload_image_as(3, &img, 16, 16);
        assert!(near(px(&p.draw(&l), 28, 28), [i * 30, 0, 0, 255]));
    }
    assert!(p.reusing.frame_stats().damaged_pixels < 1000);
}

fn layered(opacity: f32, blur: f32, inner: Color, shift: f32) -> DisplayList {
    let mut l = list();
    l.push(rect(0.0, 0.0, 100.0, 160.0, Color::rgba(0.9, 0.9, 0.2, 1.0)));
    l.push(Item::PushTransform([1.0, 0.0, 0.0, 1.0, shift, 0.0]));
    let filter = if blur > 0.0 { vec![FilterOp::Blur(blur)] } else { vec![] };
    l.push(Item::PushLayer(LayerInfo { rect: [40.0, 40.0, 80.0, 60.0], opacity, filter, radius: 8.0, ..Default::default() }));
    l.push(rect(40.0, 40.0, 80.0, 60.0, inner));
    l.push(Item::PushLayer(LayerInfo { rect: [50.0, 50.0, 20.0, 20.0], opacity: 0.5, ..Default::default() }));
    l.push(rect(50.0, 50.0, 20.0, 20.0, Color::BLACK));
    l.push(Item::PopLayer);
    l.push(Item::Image(ImageItem { image: 5, rect: [90.0, 60.0, 16.0, 16.0], radii: [0.0; 4], uv: [0.0, 0.0, 1.0, 1.0] }));
    l.push(Item::PopLayer);
    l.push(Item::PopTransform);
    l
}

#[test]
fn unchanged_layers_are_composited_from_the_cache() {
    let Some(mut p) = pair() else { return };
    let red = Color::rgba(1.0, 0.0, 0.0, 1.0);
    // Fading and moving by whole pixels only touches the composite.
    for i in 0..10 {
        p.draw(&layered(0.1 * i as f32, 0.0, red, i as f32));
        let s = p.reusing.frame_stats();
        assert_eq!(s.layers_reused, usize::from(i >= 2), "frame {i}: {s:?}");
    }
    assert!(p.reusing.frame_stats().passes < p.fresh.frame_stats().passes);
    assert!(p.reusing.frame_stats().layer_cache_bytes > 0);
    // Blurred content keeps its first blur pass too; a new radius does not reuse the old one.
    for (i, blur) in [2.0, 2.0, 2.0, 2.0, 5.0, 5.0, 5.0].into_iter().enumerate() {
        p.draw(&layered(0.8, blur, red, 0.0));
        assert_eq!(p.reusing.frame_stats().layers_reused, usize::from([2, 3, 6].contains(&i)), "frame {i}");
    }
    // Different content, then a new image inside the cached layer.
    p.draw(&layered(0.8, 0.0, Color::rgba(0.0, 0.0, 1.0, 1.0), 0.0));
    for i in 0..6u8 {
        if i == 4 {
            let img = [0u8, 255, 0, 255].repeat(256);
            p.reusing.upload_image_as(5, &img, 16, 16);
            p.fresh.upload_image_as(5, &img, 16, 16);
        }
        let img = p.draw(&layered(1.0, 0.0, red, 0.0));
        assert_eq!(near(px(&img, 98, 68), [0, 255, 0, 255]), i >= 4, "frame {i}: {:?}", px(&img, 98, 68));
    }
    // Without the layer its texture goes back to the pool.
    p.draw(&list());
    assert_eq!(p.reusing.frame_stats().layer_cache_bytes, 0);
}

#[test]
fn layers_that_change_every_frame_are_not_stored() {
    let Some(mut p) = pair() else { return };
    let mut most = 0;
    for i in 0..200 {
        let mut l = list();
        for k in 0..12 {
            l.push(Item::PushLayer(LayerInfo { rect: [k as f32 * 10.0, 10.0, 30.0, 30.0], opacity: 0.9, ..Default::default() }));
            l.push(rect(k as f32 * 10.0, 10.0, 30.0, 30.0, Color::rgba(i as f32 / 200.0, 0.0, 0.0, 1.0)));
            l.push(Item::PopLayer);
        }
        p.reusing.render_to_rgba(&l, &mut p.text, SIZE, 1.0);
        assert_eq!(p.reusing.frame_stats().layer_cache_bytes, 0);
        most = most.max(p.reusing.texture_bytes());
    }
    assert!(most < 40 << 20, "{most} bytes of textures");
}

fn effect(ctx: &GpuContext, code: &str, uniforms: &[f32], animate: bool, margin: f32) -> Arc<Effect> {
    let fields: Vec<_> = (0..uniforms.len()).map(|i| (format!("v{i}"), "f32".to_string())).collect();
    let src = source(code, &fields, &[]).unwrap();
    let module = ctx.device.create_shader_module(wgpu::ShaderModuleDescriptor { label: None, source: wgpu::ShaderSource::Wgsl(src.into()) });
    let bytes: Vec<u8> = uniforms.iter().flat_map(|v| v.to_ne_bytes()).collect();
    let program = EffectProgram::new(&ctx.device, module, bytes.len() as u32, 0);
    Arc::new(Effect::new(Arc::new(program), &ctx.queue, &bytes, vec![], animate, margin).unwrap())
}

fn with_effect(e: &Arc<Effect>, xf: [f32; 6], radius: f32) -> DisplayList {
    let mut l = list();
    l.push(Item::PushTransform(xf));
    l.push(Item::PushLayer(LayerInfo { rect: [40.0, 40.0, 80.0, 60.0], opacity: 1.0, radius, effect: Some(e.clone()), ..Default::default() }));
    l.push(rect(40.0, 40.0, 40.0, 60.0, Color::rgba(1.0, 0.0, 0.0, 1.0)));
    l.push(Item::PopLayer);
    l.push(Item::PopTransform);
    l
}

#[test]
fn effects_see_their_content_and_stay_in_their_box() {
    let Some(mut p) = pair() else { return };
    let flip = effect(&p.ctx, "fn effect(in: EffectInput) -> vec4f { return sampleContent(vec2f(1.0 - in.uv.x, in.uv.y)) + vec4f(0.0, 0.0, u.v0, u.v0) * step(0.5, in.uv.x) * 0.0; }", &[1.0], false, 0.0);
    let img = p.draw(&with_effect(&flip, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], 0.0));
    assert!(near(px(&img, 60, 70), [255, 255, 255, 255]), "{:?}", px(&img, 60, 70));
    assert!(near(px(&img, 100, 70), [255, 0, 0, 255]), "{:?}", px(&img, 100, 70));

    // Opaque everywhere, but painted only inside the box, its corners and its margin.
    let fill = effect(&p.ctx, "fn effect(in: EffectInput) -> vec4f { return vec4f(0.0, 0.0, 1.0, 1.0); }", &[], false, 0.0);
    let img = p.draw(&with_effect(&fill, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], 20.0));
    let blue = [0, 0, 255, 255];
    assert!(near(px(&img, 80, 70), blue) && near(px(&img, 41, 70), blue));
    for (x, y) in [(38, 70), (121, 70), (80, 38), (80, 101), (41, 41), (118, 98)] {
        assert_eq!(px(&img, x, y), [255; 4], "{x},{y}");
    }
    let wide = effect(&p.ctx, "fn effect(in: EffectInput) -> vec4f { return vec4f(0.0, 0.0, 1.0, 1.0); }", &[], false, 10.0);
    let img = p.draw(&with_effect(&wide, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], 0.0));
    assert!(near(px(&img, 32, 70), blue) && near(px(&img, 80, 108), blue));
    assert_eq!(px(&img, 28, 70), [255; 4]);

    // Rotated a quarter turn about (80, 70): local coordinates turn with the element.
    let left = effect(&p.ctx, "fn effect(in: EffectInput) -> vec4f { if (in.position.x < 40.0) { return vec4f(0.0, 0.0, 1.0, 1.0); } return vec4f(0.0); }", &[], false, 0.0);
    let img = p.draw(&with_effect(&left, [0.0, 1.0, -1.0, 0.0, 150.0, -10.0], 0.0));
    assert!(near(px(&img, 80, 50), blue), "{:?}", px(&img, 80, 50));
    assert_eq!(px(&img, 80, 90), [255; 4]);
}

#[test]
fn effects_follow_uniforms_and_time() {
    let Some(mut p) = pair() else { return };
    let e = effect(&p.ctx, "fn effect(in: EffectInput) -> vec4f { return vec4f(u.v0, in.time, 0.0, 1.0); }", &[0.2], true, 0.0);
    let l = with_effect(&e, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], 0.0);
    e.tick(10.0);
    assert!(near(px(&p.draw(&l), 80, 70), [51, 0, 0, 255]));
    e.tick(10.5);
    assert!(near(px(&p.draw(&l), 80, 70), [51, 128, 0, 255]));
    e.set_uniforms(&p.ctx.queue, &1.0f32.to_ne_bytes()).unwrap();
    assert!(near(px(&p.draw(&l), 80, 70), [255, 128, 0, 255]));
    assert!(e.set_uniforms(&p.ctx.queue, &[0; 3]).is_err());
}

#[test]
fn a_static_effect_inside_a_cached_layer_invalidates_it() {
    let Some(mut p) = pair() else { return };
    let e = effect(&p.ctx, "fn effect(in: EffectInput) -> vec4f { return vec4f(u.v0, 0.0, 0.0, 1.0); }", &[0.0], false, 0.0);
    let mut l = list();
    l.push(Item::PushLayer(LayerInfo { rect: [0.0, 0.0, 200.0, 160.0], opacity: 1.0, isolate: true, ..Default::default() }));
    with_effect(&e, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], 0.0).items.into_iter().for_each(|i| l.push(i));
    l.push(Item::PopLayer);
    for i in 0..6 {
        if i == 4 {
            e.set_uniforms(&p.ctx.queue, &1.0f32.to_ne_bytes()).unwrap();
        }
        let img = p.draw(&l);
        assert!(near(px(&img, 80, 70), [if i >= 4 { 255 } else { 0 }, 0, 0, 255]), "frame {i}");
    }
}

#[test]
fn frames_can_be_timed_on_the_gpu() {
    let Some(mut p) = pair() else { return };
    if !p.reusing.set_timing(true) {
        return;
    }
    for i in 0..5 {
        p.draw(&layered(0.5, 0.0, Color::rgba(1.0, i as f32 / 5.0, 0.0, 1.0), 0.0));
    }
    assert!(p.reusing.frame_stats().gpu_micros.is_some_and(|t| t >= 0.0));
    p.reusing.set_timing(false);
    p.draw(&list());
    assert!(p.reusing.frame_stats().gpu_micros.is_none());
}
