//! The GPU and CPU Canvas 2D rasters must agree. Every test draws the same scene on both and
//! compares pixels; without a GPU adapter the comparisons are skipped.

use rendrix_css::Color;
use rendrix_gfx::canvas::*;
use rendrix_gfx::GpuContext;

const W: u32 = 160;
const H: u32 = 120;

fn gpu_store() -> Option<CanvasStore> {
    let store = CanvasStore::default();
    match GpuContext::headless() {
        Ok(ctx) => drop(store.attach_gpu(ctx)),
        Err(e) => {
            eprintln!("skipped: {e}");
            return None;
        }
    }
    store.set_gpu_min_area(1);
    store.with_canvas(1, W, H, |c| c.backend() == "gpu").then_some(store)
}

/// Pixels whose premultiplied colour differs by more than `tol`.
fn diff(a: &[u8], b: &[u8], tol: i32) -> Vec<(usize, usize, [u8; 4], [u8; 4])> {
    let pre = |p: &[u8], k: usize| if k == 3 { p[3] as i32 } else { p[k] as i32 * p[3] as i32 / 255 };
    a.chunks_exact(4)
        .zip(b.chunks_exact(4))
        .enumerate()
        .filter(|(_, (p, q))| (0..4).any(|k| (pre(p, k) - pre(q, k)).abs() > tol))
        .map(|(i, (p, q))| (i % W as usize, i / W as usize, p.try_into().unwrap(), q.try_into().unwrap()))
        .collect()
}

/// Draw on both backends; at most `edge` pixels may land on the other side of an edge.
fn same(name: &str, tol: i32, edge: usize, draw: impl Fn(&mut Canvas2D)) {
    let Some(store) = gpu_store() else { return };
    let gpu = store.with_canvas(1, W, H, |c| {
        draw(c);
        c.get_data(0, 0, W, H)
    });
    let mut cpu = Canvas2D::new(W, H);
    draw(&mut cpu);
    let cpu = cpu.get_data(0, 0, W, H);
    assert!(cpu.iter().any(|v| *v != 0), "{name}: scene paints nothing");
    let d = diff(&cpu, &gpu, tol);
    assert!(d.len() <= edge, "{name}: {} pixels differ (x, y, cpu, gpu): {:?}", d.len(), &d[..d.len().min(8)]);
}

fn solid(r: u8, g: u8, b: u8, a: f32) -> Paint {
    Paint::Solid(Color::from_u8(r, g, b, a))
}

fn stops() -> Vec<(f32, Color)> {
    vec![(0.0, Color::from_u8(255, 40, 0, 1.0)), (0.4, Color::from_u8(0, 200, 90, 0.5)), (1.0, Color::from_u8(20, 30, 255, 1.0))]
}

fn backdrop(c: &mut Canvas2D) {
    c.set_fill(solid(240, 230, 120, 1.0));
    c.fill_rect(0.0, 0.0, 100.0, 120.0);
    c.set_fill(solid(30, 90, 200, 0.6));
    c.fill_rect(40.0, 30.0, 110.0, 60.0);
}

#[test]
fn rectangles_with_transforms() {
    same("axis-aligned", 1, 0, |c| {
        backdrop(c);
        for i in 0..20 {
            c.set_fill(solid(i * 12, 255 - i * 10, 80, 0.7));
            c.fill_rect(3.3 + i as f32 * 7.1, 5.5 + i as f32 * 3.7, 21.5, 14.49);
        }
        c.clear_rect(20.0, 20.0, 30.5, 10.5);
        c.set_stroke(solid(0, 0, 0, 0.5));
        c.set_line_width(5.0);
        c.stroke_rect(60.0, 20.0, 50.0, 40.0);
    });
    same("rotated", 1, 6, |c| {
        backdrop(c);
        c.transform([0.8, 0.5, -0.4, 0.9, 60.0, 10.0]);
        c.set_fill(solid(200, 10, 90, 0.8));
        c.fill_rect(3.0, 4.0, 60.0, 40.0);
        c.clear_rect(20.0, 20.0, 15.0, 15.0);
        c.set_stroke(solid(0, 0, 0, 1.0));
        c.stroke_rect(5.0, 5.0, 40.0, 30.0);
    });
}

#[test]
fn circles_and_ellipses() {
    // Both use analytic coverage. Interpolation can still round differently at an edge.
    same("circles", 1, 60, |c| {
        backdrop(c);
        c.set_line_width(6.0);
        for i in 0..6 {
            c.set_fill(solid(255, 40 * i, 10, 0.75));
            c.begin_path();
            c.arc(20.0 + 24.0 * i as f32, 40.0, 4.0 + 3.0 * i as f32, 0.0, std::f32::consts::TAU, false).unwrap();
            c.fill();
            c.set_stroke(solid(10, 40 * i, 250, 0.75));
            c.begin_path();
            c.arc(20.0 + 24.0 * i as f32, 85.0, 2.0 + 4.0 * i as f32, 0.0, std::f32::consts::TAU, false).unwrap();
            c.stroke();
        }
        c.begin_path();
        c.ellipse(80.0, 60.0, 50.0, 18.0, 0.6, 0.0, std::f32::consts::TAU, false).unwrap();
        c.fill();
    });
}

fn star(c: &mut Canvas2D) {
    c.begin_path();
    for i in 0..5 {
        let a = i as f32 * 2.0 * std::f32::consts::TAU / 5.0;
        c.line_to(80.0 + 55.0 * a.sin(), 60.0 - 55.0 * a.cos());
    }
    c.close_path();
}

#[test]
fn paths_clips_and_gradients() {
    same("star", 1, 0, |c| {
        backdrop(c);
        star(c);
        c.set_fill(solid(200, 0, 50, 0.6));
        c.fill();
        c.set_line_width(4.0);
        c.set_stroke(solid(0, 0, 0, 0.5));
        c.stroke();
    });
    let gradients = [
        Paint::Linear(LinearGradient { x0: 10.0, y0: 5.0, x1: 140.0, y1: 90.0, stops: stops() }),
        Paint::Radial(RadialGradient { x0: 70.0, y0: 50.0, r0: 4.0, x1: 85.0, y1: 60.0, r1: 60.0, stops: stops() }),
        Paint::Conic(ConicGradient { x: 80.0, y: 60.0, start: 0.7, stops: stops() }),
    ];
    for (i, g) in gradients.iter().enumerate() {
        // A sharp seam (the conic wrap) may land one pixel over.
        same(&format!("gradient {i}"), 2, 40, |c| {
            backdrop(c);
            c.save();
            star(c);
            c.clip();
            c.begin_path();
            c.rect(20.0, 15.0, 120.0, 80.0);
            c.clip();
            c.transform([1.1, 0.1, 0.0, 0.9, -5.0, 3.0]);
            c.set_fill(g.clone());
            c.fill_rect(0.0, 0.0, 160.0, 120.0);
            c.restore();
            c.set_fill(g.clone());
            c.fill_rect(0.0, 100.0, 160.0, 20.0);
        });
    }
}

#[test]
fn strokes_with_every_cap_and_join() {
    for cap in [LineCap::Butt, LineCap::Round, LineCap::Square] {
        for join in [LineJoin::Miter, LineJoin::Round, LineJoin::Bevel] {
            // Single segments are analytic capsules on the GPU; allow its edge rounding.
            same(&format!("{cap:?} {join:?}"), 1, 8, |c| {
                c.set_line_cap(cap);
                c.set_line_join(join);
                c.set_line_width(9.0);
                c.set_stroke(solid(20, 160, 90, 0.7));
                c.begin_path();
                c.move_to(15.0, 100.0);
                c.line_to(50.0, 20.0);
                c.line_to(85.0, 95.0);
                c.line_to(90.0, 30.0);
                c.stroke();
                c.begin_path();
                c.move_to(110.0, 20.3);
                c.line_to(145.2, 90.0);
                c.stroke();
            });
        }
    }
}

#[test]
fn every_composite_mode() {
    let modes = [
        "source-over", "copy", "source-in", "source-out", "source-atop", "destination-in", "destination-out", "destination-atop", "xor", "lighter", "multiply",
        "screen", "overlay", "darken", "lighten", "color-dodge", "color-burn", "hard-light", "soft-light", "difference", "exclusion",
    ];
    for m in modes {
        same(m, 3, 0, |c| {
            backdrop(c);
            c.set_composite(CompositeOp::parse(m));
            // Overlapping draws: each must see the one before it.
            c.set_fill(solid(220, 60, 140, 0.8));
            c.fill_rect(10.0, 10.0, 80.0, 50.0);
            c.set_fill(solid(60, 220, 40, 0.5));
            c.fill_rect(60.0, 40.0, 80.0, 70.0);
            c.set_fill(solid(255, 255, 255, 1.0));
            c.fill_rect(120.0, 5.0, 30.0, 110.0);
        });
    }
}

#[test]
fn shadows() {
    for (blur, dx, dy) in [(0.0, 7.0, 5.0), (8.0, 0.0, 0.0), (11.0, -6.0, 9.0)] {
        same(&format!("shadow {blur}"), 2, 0, |c| {
            backdrop(c);
            c.set_shadow_color(Color::from_u8(10, 0, 60, 0.8));
            c.set_shadow_blur(blur);
            c.set_shadow_offset(dx, dy);
            c.set_fill(solid(250, 120, 20, 0.9));
            c.fill_rect(20.0, 20.0, 40.0, 30.0);
            c.transform([0.5, 0.0, 0.0, 0.5, 70.0, 40.0]);
            star(c);
            c.fill();
        });
    }
}

#[test]
fn images_scale_flip_and_rotate() {
    let img: Vec<u8> = (0..16 * 16u32).flat_map(|i| [(i % 16 * 16) as u8, (i / 16 * 16) as u8, 128, if i % 5 == 0 { 100 } else { 255 }]).collect();
    same("images", 1, 12, |c| {
        backdrop(c);
        c.set_alpha(0.8);
        c.draw_image(&img, (16, 16), Some(1), [0.0, 0.0, 16.0, 16.0], [4.0, 4.0, 16.0, 16.0]);
        c.draw_image(&img, (16, 16), Some(1), [0.0, 0.0, 16.0, 16.0], [24.5, 4.25, 40.0, 24.0]);
        c.draw_image(&img, (16, 16), Some(1), [4.0, 4.0, 8.0, 8.0], [70.0, 4.0, 4.0, 4.0]);
        c.save();
        c.transform([-1.0, 0.0, 0.0, 1.0, 150.0, 0.0]);
        c.draw_image(&img, (16, 16), None, [0.0, 0.0, 16.0, 16.0], [5.0, 40.0, 48.0, 48.0]);
        c.restore();
        c.transform([0.7, 0.7, -0.7, 0.7, 50.3, 50.0]);
        c.draw_image(&img, (16, 16), Some(1), [0.0, 0.0, 16.0, 16.0], [0.0, 0.0, 41.0, 41.0]);
    });
}

#[test]
fn image_data_keeps_draw_order() {
    let px: Vec<u8> = (0..30 * 20u32).flat_map(|i| [(i % 255) as u8, 7, 200, 255]).collect();
    same("put_data", 1, 0, |c| {
        backdrop(c);
        c.put_data(&px, 30, 20, -5, 110);
        c.set_fill(solid(255, 0, 0, 0.5));
        c.fill_rect(0.0, 100.0, 20.0, 20.0);
        c.put_data(&px, 30, 20, 145, 50);
    });
}

fn mask(w: u32, h: u32) -> Vec<u8> {
    (0..w * h).flat_map(|i| [(i * 9 % 256) as u8; 4]).collect()
}

#[test]
fn glyph_shadows_match() {
    // Without atlas slots the GPU canvas draws only the (CPU-blurred) shadow; compare that alone.
    let Some(store) = gpu_store() else { return };
    let glyphs = [PlacedGlyph { dx: 40, dy: 40, w: 12, h: 14, rgba: mask(12, 14), ..Default::default() }];
    let draw = |c: &mut Canvas2D| {
        c.set_shadow_color(Color::from_u8(255, 0, 0, 1.0));
        c.set_shadow_blur(6.0);
        c.set_shadow_offset(40.0, 0.0);
        c.draw_glyphs(&glyphs, &solid(0, 0, 0, 1.0), 0.9);
        c.get_data(70, 0, 60, H)
    };
    let (a, b) = (draw(&mut Canvas2D::new(W, H)), store.with_canvas(1, W, H, draw));
    assert!(a.iter().any(|v| *v != 0));
    assert_eq!(diff(&a, &b, 1).len(), 0);
}

#[test]
fn canvas_sources_keep_the_state_they_were_drawn_in() {
    let Some(store) = gpu_store() else { return };
    let at = |n: u32, x: i32, y: i32| store.with_canvas(n, W, H, |c| c.get_data(x, y, 1, 1));
    let paint = |n: u32, p: Paint| {
        store.with_canvas(n, W, H, |c| {
            c.set_fill(p);
            c.fill_rect(0.0, 0.0, 200.0, 200.0);
        })
    };
    let whole = [0.0, 0.0, W as f32, H as f32];
    paint(2, solid(255, 0, 0, 1.0));
    store.with_canvas(1, W, H, |_| {});
    store.draw_canvas(2, 1, whole, [0.0, 0.0, 20.0, 20.0]);
    // The source changes before anything was flushed; the first draw keeps the old pixels.
    paint(2, solid(0, 255, 0, 1.0));
    store.draw_canvas(2, 1, whole, [30.0, 0.0, 20.0, 20.0]);
    assert_eq!(at(1, 5, 5), [255, 0, 0, 255]);
    assert_eq!(at(1, 35, 5), [0, 255, 0, 255]);
    // A canvas drawn onto itself reads the pixels from before the draw.
    store.draw_canvas(1, 1, [0.0, 0.0, 60.0, 20.0], [30.0, 0.0, 60.0, 20.0]);
    assert_eq!(at(1, 35, 5), [255, 0, 0, 255]);
    assert_eq!(at(1, 65, 5), [0, 255, 0, 255]);
}

#[test]
fn mixed_backends_exchange_pixels() {
    let Some(store) = gpu_store() else { return };
    store.with_canvas(1, W, H, |_| {});
    store.set_gpu_min_area(128 * 128);
    let fill = |p: Paint| {
        store.with_canvas(3, 8, 8, |c| {
            assert_eq!(c.backend(), "cpu");
            c.set_fill(p);
            c.fill_rect(0.0, 0.0, 8.0, 8.0);
        })
    };
    let all = [0.0, 0.0, 8.0, 8.0];
    fill(solid(255, 0, 0, 1.0));
    store.draw_canvas(3, 1, all, [0.0, 0.0, 8.0, 8.0]);
    fill(solid(0, 0, 255, 1.0));
    store.draw_canvas(3, 1, all, [10.0, 0.0, 8.0, 8.0]);
    let px = store.with_canvas(1, W, H, |c| c.get_data(0, 0, 20, 1));
    assert_eq!(&px[..4], [255, 0, 0, 255]);
    assert_eq!(&px[44..48], [0, 0, 255, 255]);
    store.draw_canvas(1, 3, [0.0, 0.0, 8.0, 8.0], all);
    assert_eq!(store.with_canvas(3, 8, 8, |c| c.get_data(2, 2, 1, 1)), [255, 0, 0, 255]);
}

#[test]
fn backend_follows_size_and_readback() {
    let Some(store) = gpu_store() else { return };
    store.set_gpu_min_area(128 * 128);
    assert_eq!(store.with_canvas(9, 16, 16, |c| c.backend()), "cpu");
    assert_eq!(store.with_canvas(9, 256, 256, |c| c.backend()), "gpu", "resizing past the threshold accelerates");
    store.with_canvas(9, 256, 256, |c| {
        c.set_fill(solid(9, 8, 7, 1.0));
        c.fill_rect(0.0, 0.0, 256.0, 256.0);
        for _ in 0..4 {
            assert_eq!(c.get_data(3, 3, 1, 1), [9, 8, 7, 255]);
        }
        assert_eq!(c.backend(), "cpu", "repeated readback settles on the CPU");
        assert_eq!(c.get_data(200, 200, 1, 1), [9, 8, 7, 255], "pixels move along");
    });
    store.with_canvas(10, 256, 256, |c| {
        c.prefer_cpu();
        assert_eq!(c.backend(), "cpu");
        c.resize(300, 300);
        assert_eq!(c.backend(), "cpu", "the preference survives a resize");
    });
}

#[test]
fn textures_are_released_with_their_canvas() {
    let Some(store) = gpu_store() else { return };
    let before = store.gpu_stats().unwrap();
    for n in 20..30 {
        store.with_canvas(n, 256, 256, |c| c.fill_rect(0.0, 0.0, 9.0, 9.0));
    }
    let used = store.gpu_stats().unwrap();
    assert_eq!(used.canvases, before.canvases + 10);
    assert_eq!(used.texture_bytes, before.texture_bytes + 10 * 256 * 256 * 4);
    for n in 20..30 {
        store.remove(n);
    }
    let after = store.gpu_stats().unwrap();
    assert_eq!((after.canvases, after.texture_bytes), (before.canvases, before.texture_bytes));
}

#[test]
fn draws_batch_into_few_passes() {
    let Some(store) = gpu_store() else { return };
    store.submit();
    let before = store.gpu_stats().unwrap();
    store.with_canvas(1, W, H, |c| {
        for i in 0..10_000 {
            c.set_fill(solid(i as u8, 0, 0, 1.0));
            c.fill_rect((i % 150) as f32, (i % 110) as f32, 5.0, 5.0);
        }
    });
    store.submit();
    let s = store.gpu_stats().unwrap();
    assert_eq!(s.primitives - before.primitives, 10_000);
    assert_eq!((s.draws - before.draws, s.passes - before.passes, s.submits - before.submits), (1, 1, 1));
}

#[test]
fn a_new_device_moves_cpu_canvases_and_blanks_lost_ones() {
    let Some(store) = gpu_store() else { return };
    store.with_canvas(1, W, H, |c| c.fill_rect(0.0, 0.0, 9.0, 9.0));
    let Ok(ctx) = GpuContext::headless() else { return };
    assert_eq!(store.attach_gpu(ctx), vec![1]);
    assert_eq!(store.with_canvas(1, W, H, |c| c.get_data(1, 1, 1, 1)), [0; 4]);
    let cpu = CanvasStore::default();
    cpu.with_canvas(1, 200, 200, |c| c.fill_rect(0.0, 0.0, 9.0, 9.0));
    let Ok(ctx) = GpuContext::headless() else { return };
    assert!(cpu.attach_gpu(ctx).is_empty());
    cpu.with_canvas(1, 200, 200, |c| {
        assert_eq!(c.backend(), "gpu");
        assert_eq!(c.get_data(1, 1, 1, 1), [0, 0, 0, 255]);
    });
}
