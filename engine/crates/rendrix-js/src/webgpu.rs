//! WebGPU for applications: `navigator.gpu` over the device the session is drawn with.
//!
//! Script holds numbers, never pointers. Each resource lives in this session's [`Gpu`] table and is
//! addressed by a handle carrying a session tag, a slot generation and a slot index, so a handle
//! that was destroyed, or that came from another session, resolves to nothing. Every call into
//! `wgpu` runs inside error scopes of its own: what they catch goes back to script, where
//! `prelude/webgpu.js` routes it to the application's error scopes.
//!
//! Errors returned as `Err("TypeError: …")` are thrown; validation errors are returned as values.

use crate::engine_trait::Val;
use crate::host::DomHost;
use rendrix_gfx::effects::{self, Effect, EffectProgram};
use rendrix_gfx::GpuContext;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::fmt::Debug;
use std::num::NonZeroU64;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

const INDEX_BITS: u32 = 20;
const GEN_BITS: u32 = 17;
/// Estimated bytes of live buffers and textures a session may hold before allocation fails with
/// `GPUOutOfMemoryError`. Applications change it with `rendrix.gfx.memoryBudget`.
const DEFAULT_BUDGET: u64 = 2 << 30;

enum Res {
    Device(Dev),
    Buffer(wgpu::Buffer),
    Texture { texture: wgpu::Texture, canvas: bool },
    View { view: wgpu::TextureView, parent: u64, canvas: bool },
    Sampler(wgpu::Sampler),
    BindGroupLayout(wgpu::BindGroupLayout),
    PipelineLayout(wgpu::PipelineLayout),
    BindGroup(wgpu::BindGroup),
    Shader(wgpu::ShaderModule),
    RenderPipeline(wgpu::RenderPipeline),
    ComputePipeline(wgpu::ComputePipeline),
    QuerySet(wgpu::QuerySet),
    CommandBuffer(wgpu::CommandBuffer),
    Bundle(wgpu::RenderBundle),
    /// `rendrix.gfx` objects; they belong to no `GPUDevice` (owner 0).
    Program(Arc<EffectProgram>),
    Effect(Arc<Effect>),
}

impl Res {
    fn kind(&self) -> &'static str {
        match self {
            Res::Device(_) => "device",
            Res::Buffer(_) => "buffer",
            Res::Texture { .. } => "texture",
            Res::View { .. } => "texture view",
            Res::Sampler(_) => "sampler",
            Res::BindGroupLayout(_) => "bind group layout",
            Res::PipelineLayout(_) => "pipeline layout",
            Res::BindGroup(_) => "bind group",
            Res::Shader(_) => "shader module",
            Res::RenderPipeline(_) => "render pipeline",
            Res::ComputePipeline(_) => "compute pipeline",
            Res::QuerySet(_) => "query set",
            Res::CommandBuffer(_) => "command buffer",
            Res::Bundle(_) => "render bundle",
            Res::Program(_) => "effect shader",
            Res::Effect(_) => "effect",
        }
    }
}

#[derive(Clone)]
struct Dev {
    ctx: GpuContext,
    features: wgpu::Features,
}

struct Slot {
    generation: u32,
    /// The `GPUDevice` that made it; resources of one device cannot be used with another.
    owner: u64,
    bytes: u64,
    res: Option<Res>,
}

/// A `<canvas>` configured for WebGPU.
struct Surface {
    dev: u64,
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
    view_formats: Vec<wgpu::TextureFormat>,
    opaque: bool,
    /// Texture handed out for the frame being drawn.
    current: Option<(u64, wgpu::Texture)>,
    /// What the page shows.
    shown: Option<wgpu::Texture>,
}

type Event = (u32, u64, bool);

/// Counters for DevTools and `rendrix.gfx.stats()`.
#[derive(Default, Clone, Copy)]
pub struct GpuStats {
    pub submits: u64,
    pub render_passes: u64,
    pub compute_passes: u64,
    pub draws: u64,
    pub dispatches: u64,
    pub pipelines: u64,
    pub validation_errors: u64,
}

/// The GPU objects one session created. Dropping it releases all of them.
pub struct Gpu {
    tag: u64,
    slots: Vec<Slot>,
    free: Vec<u32>,
    surfaces: HashMap<u32, Surface>,
    /// Completed `mapAsync` and `onSubmittedWorkDone` calls: token, buffer, success.
    events: Arc<Mutex<Vec<Event>>>,
    waiting: usize,
    bytes: u64,
    budget: u64,
    pub stats: GpuStats,
    /// The most recent failures, newest last.
    pub errors: Vec<String>,
}

impl Default for Gpu {
    fn default() -> Gpu {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Gpu {
            tag: NEXT.fetch_add(1, Ordering::Relaxed) & 0xffff,
            slots: Vec::new(),
            free: Vec::new(),
            surfaces: HashMap::new(),
            events: Arc::default(),
            waiting: 0,
            bytes: 0,
            budget: DEFAULT_BUDGET,
            stats: GpuStats::default(),
            errors: Vec::new(),
        }
    }
}

type Fail = Option<(&'static str, String)>;
type Res1<T> = Result<T, String>;

/// Run `f` with its `wgpu` errors caught. A panic inside `wgpu` becomes an internal error, so an
/// application bug cannot take the process down.
fn scoped<T>(ctx: &GpuContext, f: impl FnOnce() -> T) -> (Option<T>, Fail) {
    for k in [wgpu::ErrorFilter::Internal, wgpu::ErrorFilter::OutOfMemory, wgpu::ErrorFilter::Validation] {
        ctx.device.push_error_scope(k);
    }
    let out = catch_unwind(AssertUnwindSafe(f));
    let mut fail = None;
    for _ in 0..3 {
        if let Some(e) = pollster::block_on(ctx.device.pop_error_scope()) {
            fail.get_or_insert(match e {
                wgpu::Error::OutOfMemory { .. } => ("out-of-memory", "not enough GPU memory".to_string()),
                wgpu::Error::Validation { description, .. } => ("validation", description),
                wgpu::Error::Internal { description, .. } => ("internal", description),
            });
        }
    }
    match out {
        Ok(v) => (Some(v), fail),
        Err(_) => (None, fail.or_else(|| Some(("internal", "the graphics driver interface rejected the call".to_string())))),
    }
}

impl Gpu {
    fn insert(&mut self, owner: u64, bytes: u64, res: Res) -> u64 {
        let i = match self.free.pop() {
            Some(i) => i,
            None if self.slots.len() < 1 << INDEX_BITS => {
                self.slots.push(Slot { generation: 0, owner: 0, bytes: 0, res: None });
                self.slots.len() as u32 - 1
            }
            None => return 0,
        };
        let s = &mut self.slots[i as usize];
        (s.owner, s.bytes, s.res) = (owner, bytes, Some(res));
        self.bytes += bytes;
        self.tag << (INDEX_BITS + GEN_BITS) | (s.generation as u64) << INDEX_BITS | i as u64
    }

    fn slot(&self, h: u64) -> Option<usize> {
        let i = (h & ((1 << INDEX_BITS) - 1)) as usize;
        let generation = (h >> INDEX_BITS & ((1 << GEN_BITS) - 1)) as u32;
        let s = self.slots.get(i)?;
        (h >> (INDEX_BITS + GEN_BITS) == self.tag && s.generation == generation && s.res.is_some()).then_some(i)
    }

    fn remove(&mut self, h: u64) -> Option<Res> {
        let i = self.slot(h)?;
        let s = &mut self.slots[i];
        let res = s.res.take();
        self.bytes -= std::mem::take(&mut s.bytes);
        // A slot whose generations ran out is retired, never reissued.
        s.generation += 1;
        if s.generation < 1 << GEN_BITS {
            self.free.push(i as u32);
        }
        res
    }

    fn get(&self, h: u64, owner: u64, what: &str) -> Res1<&Res> {
        let i = self.slot(h).ok_or_else(|| if h == 0 { format!("invalid {what}: its creation failed") } else { format!("invalid {what}: it was destroyed, or belongs to another session") })?;
        let s = &self.slots[i];
        if owner != 0 && s.owner != owner {
            return Err(format!("the {what} was created by a different GPUDevice"));
        }
        s.res.as_ref().ok_or_else(|| format!("invalid {what}"))
    }

    fn dev(&self, h: u64) -> Res1<Dev> {
        match self.get(h, 0, "device")? {
            Res::Device(d) => Ok(d.clone()),
            r => Err(format!("expected a device, found a {}", r.kind())),
        }
    }

    fn view(&self, h: u64, owner: u64) -> Res1<wgpu::TextureView> {
        match self.get(h, owner, "texture view")? {
            Res::View { view, parent, canvas } => {
                if *canvas && self.slot(*parent).is_none() {
                    return Err("the canvas texture has expired: call getCurrentTexture() every frame".to_string());
                }
                Ok(view.clone())
            }
            Res::Texture { texture, .. } => Ok(texture.create_view(&Default::default())),
            r => Err(format!("expected a texture view, found a {}", r.kind())),
        }
    }

    fn fail(&mut self, (kind, message): (&'static str, String)) -> [Val; 2] {
        self.stats.validation_errors += 1;
        if self.errors.len() == 32 {
            self.errors.remove(0);
        }
        self.errors.push(message.clone());
        [Val::Str(kind.to_string()), Val::Str(message)]
    }

    /// `[handle]`, or `[handle, kind, message]` when creation reported an error.
    fn made(&mut self, owner: u64, bytes: u64, res: Option<Res>, fail: Fail) -> Val {
        let bytes = if fail.is_some() { 0 } else { bytes };
        let h = res.map_or(0, |r| self.insert(owner, bytes, r));
        let mut out = vec![Val::Num(h as f64)];
        if let Some(f) = fail {
            out.extend(self.fail(f));
        }
        Val::List(out)
    }

    /// `null`, or `[kind, message]`.
    fn done(&mut self, fail: Fail) -> Val {
        match fail {
            Some(f) => Val::List(self.fail(f).to_vec()),
            None => Val::Null,
        }
    }

    /// Allocation that must fit the session's memory budget.
    fn over_budget(&self, bytes: u64) -> Fail {
        (self.bytes.saturating_add(bytes) > self.budget).then(|| ("out-of-memory", format!("allocating {bytes} bytes would exceed the session's GPU memory budget of {} bytes ({} in use)", self.budget, self.bytes)))
    }

    /// Live objects by kind, for DevTools.
    pub fn counts(&self) -> BTreeMap<&'static str, u32> {
        let mut out = BTreeMap::new();
        for r in self.slots.iter().filter_map(|s| s.res.as_ref()) {
            *out.entry(r.kind()).or_insert(0) += 1;
        }
        out
    }

    pub fn memory(&self) -> (u64, u64) {
        (self.bytes, self.budget)
    }

    pub fn surfaces(&self) -> impl Iterator<Item = u32> + '_ {
        self.surfaces.keys().copied()
    }

    /// Whether completions are outstanding.
    pub fn busy(&self) -> bool {
        self.waiting > 0
    }

    /// Completed operations since the last call: token and success.
    pub fn poll(&mut self, ctx: Option<&GpuContext>) -> Vec<(u32, bool)> {
        if self.waiting == 0 {
            return Vec::new();
        }
        if let Some(ctx) = ctx.filter(|c| c.health.lost().is_none()) {
            let _ = catch_unwind(AssertUnwindSafe(|| ctx.device.poll(wgpu::PollType::Poll)));
        }
        let done = std::mem::take(&mut *self.events.lock().unwrap_or_else(|e| e.into_inner()));
        self.waiting = self.waiting.saturating_sub(done.len());
        for (_, h, ok) in &done {
            // `wgpu` keeps a buffer whose mapping failed marked as mapped until it is unmapped.
            if let (false, Some(ctx), Ok(Res::Buffer(b))) = (ok, ctx, self.get(*h, 0, "buffer")) {
                scoped(ctx, || b.unmap());
            }
        }
        done.into_iter().map(|(t, _, ok)| (t, ok)).collect()
    }

    /// Forget every object, after the device they lived on was lost.
    pub fn reset(&mut self) {
        for i in 0..self.slots.len() {
            let s = &self.slots[i];
            if s.res.is_some() {
                let h = self.tag << (INDEX_BITS + GEN_BITS) | (s.generation as u64) << INDEX_BITS | i as u64;
                self.remove(h);
            }
        }
        self.surfaces.clear();
        self.events = Arc::default();
        self.waiting = 0;
    }

    /// End of the frame's script: show what was drawn into each canvas and expire its texture.
    pub fn present(&mut self, engine: &rendrix_core::Engine) {
        let mut expired = Vec::new();
        self.surfaces.retain(|n, s| {
            if !engine.doc.is_alive(*n) {
                expired.extend(s.current.take().map(|c| c.0));
                return false;
            }
            if let Some((h, texture)) = s.current.take() {
                expired.push(h);
                engine.canvases.present(*n, texture.create_view(&Default::default()), (texture.width(), texture.height()), s.opaque);
                s.shown = Some(texture);
            }
            true
        });
        for h in expired {
            self.remove(h);
        }
    }

    fn draw<'a>(&'a self, owner: u64, e: &mut impl Draw<'a>, op: usize, a: &[f64]) -> Res1<()> {
        let n = |i: usize| a[i] as u32;
        let buffer = |h: f64| match self.get(h as u64, owner, "buffer")? {
            Res::Buffer(b) => Ok(b),
            r => Err(format!("expected a buffer, found a {}", r.kind())),
        };
        match op {
            20 => match self.get(a[0] as u64, owner, "render pipeline")? {
                Res::RenderPipeline(p) => e.set_pipeline(p),
                r => return Err(format!("expected a render pipeline, found a {}", r.kind())),
            },
            21 => {
                let offsets: Vec<u32> = a[3..].iter().map(|v| *v as u32).collect();
                e.set_bind_group(n(0), self.bind_group(a[1], owner)?, &offsets);
            }
            22 => e.set_vertex_buffer(n(0), slice(buffer(a[1])?, a[2], a[3])?),
            23 => e.set_index_buffer(slice(buffer(a[0])?, a[2], a[3])?, if a[1] == 0.0 { wgpu::IndexFormat::Uint16 } else { wgpu::IndexFormat::Uint32 }),
            24 => e.draw(range(a[0], a[2]), range(a[1], a[3])),
            25 => e.draw_indexed(range(a[0], a[2]), a[3] as i32, range(a[1], a[4])),
            26 => e.draw_indirect(buffer(a[0])?, a[1] as u64),
            27 => e.draw_indexed_indirect(buffer(a[0])?, a[1] as u64),
            _ => return Err(format!("command {op} is not allowed here")),
        }
        Ok(())
    }

    fn bind_group(&self, h: f64, owner: u64) -> Res1<Option<&wgpu::BindGroup>> {
        if h < 0.0 {
            return Ok(None);
        }
        match self.get(h as u64, owner, "bind group")? {
            Res::BindGroup(g) => Ok(Some(g)),
            r => Err(format!("expected a bind group, found a {}", r.kind())),
        }
    }

    fn query_set(&self, h: u64, owner: u64) -> Res1<&wgpu::QuerySet> {
        match self.get(h, owner, "query set")? {
            Res::QuerySet(q) => Ok(q),
            r => Err(format!("expected a query set, found a {}", r.kind())),
        }
    }

    fn buffer(&self, h: u64, owner: u64) -> Res1<&wgpu::Buffer> {
        match self.get(h, owner, "buffer")? {
            Res::Buffer(b) => Ok(b),
            r => Err(format!("expected a buffer, found a {}", r.kind())),
        }
    }

    fn texture(&self, h: u64, owner: u64) -> Res1<&wgpu::Texture> {
        match self.get(h, owner, "texture")? {
            Res::Texture { texture, .. } => Ok(texture),
            r => Err(format!("expected a texture, found a {}", r.kind())),
        }
    }

    /// Replay a recorded command encoder.
    fn encode(&self, owner: u64, enc: &mut wgpu::CommandEncoder, words: &[f64], strings: &[Val], count: &mut GpuStats) -> Res1<()> {
        enum Pass {
            None,
            Render(wgpu::RenderPass<'static>),
            Compute(wgpu::ComputePass<'static>),
        }
        let text = |v: f64| strings.get(v as usize).and_then(|s| s.as_str()).unwrap_or("");
        let parse = |v: f64| serde_json::from_str::<Value>(text(v)).map_err(|e| e.to_string());
        let mut pass = Pass::None;
        for (op, a) in Commands(words) {
            match (&mut pass, op) {
                (_, 1) => pass = Pass::Render(self.render_pass(owner, enc, &parse(a[0])?)?),
                (_, 2) => {
                    let d = parse(a[0])?;
                    let writes = self.timestamps(&d, owner)?;
                    count.compute_passes += 1;
                    pass = Pass::Compute(
                        enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                            label: d["label"].as_str(),
                            timestamp_writes: writes.map(|(query_set, beginning_of_pass_write_index, end_of_pass_write_index)| wgpu::ComputePassTimestampWrites { query_set, beginning_of_pass_write_index, end_of_pass_write_index }),
                        })
                        .forget_lifetime(),
                    );
                }
                (_, 3) => pass = Pass::None,
                (Pass::None, 4) => {
                    let (src, dst) = (self.buffer(a[0] as u64, owner)?, self.buffer(a[2] as u64, owner)?);
                    let size = if a[4] < 0.0 { src.size().saturating_sub(a[1] as u64) } else { a[4] as u64 };
                    enc.copy_buffer_to_buffer(src, a[1] as u64, dst, a[3] as u64, size);
                }
                (Pass::None, 5..=7) => {
                    let d = parse(a[0])?;
                    let size = extent(&d["size"])?;
                    match op {
                        5 => enc.copy_buffer_to_texture(self.copy_buffer(&d["src"], owner)?, self.copy_texture(&d["dst"], owner)?, size),
                        6 => enc.copy_texture_to_buffer(self.copy_texture(&d["src"], owner)?, self.copy_buffer(&d["dst"], owner)?, size),
                        _ => enc.copy_texture_to_texture(self.copy_texture(&d["src"], owner)?, self.copy_texture(&d["dst"], owner)?, size),
                    }
                }
                (Pass::None, 8) => enc.clear_buffer(self.buffer(a[0] as u64, owner)?, a[1] as u64, (a[2] >= 0.0).then_some(a[2] as u64)),
                (Pass::None, 9) => enc.resolve_query_set(self.query_set(a[0] as u64, owner)?, range(a[2], a[1]), self.buffer(a[3] as u64, owner)?, a[4] as u64),
                (Pass::None, 10) => enc.push_debug_group(text(a[0])),
                (Pass::None, 11) => enc.pop_debug_group(),
                (Pass::None, 12) => enc.insert_debug_marker(text(a[0])),
                (Pass::Render(p), 10) => p.push_debug_group(text(a[0])),
                (Pass::Render(p), 11) => p.pop_debug_group(),
                (Pass::Render(p), 12) => p.insert_debug_marker(text(a[0])),
                (Pass::Render(p), 20..=27) => {
                    count.draws += (op >= 24) as u64;
                    self.draw(owner, p, op, a)?;
                }
                (Pass::Render(p), 28) => p.set_viewport(a[0] as f32, a[1] as f32, a[2] as f32, a[3] as f32, a[4] as f32, a[5] as f32),
                (Pass::Render(p), 29) => p.set_scissor_rect(a[0] as u32, a[1] as u32, a[2] as u32, a[3] as u32),
                (Pass::Render(p), 30) => p.set_blend_constant(wgpu::Color { r: a[0], g: a[1], b: a[2], a: a[3] }),
                (Pass::Render(p), 31) => p.set_stencil_reference(a[0] as u32),
                (Pass::Render(p), 32) => {
                    let bundles = a[1..]
                        .iter()
                        .map(|h| match self.get(*h as u64, owner, "render bundle")? {
                            Res::Bundle(b) => Ok(b),
                            r => Err(format!("expected a render bundle, found a {}", r.kind())),
                        })
                        .collect::<Res1<Vec<_>>>()?;
                    p.execute_bundles(bundles);
                }
                (Pass::Render(p), 33) => p.begin_occlusion_query(a[0] as u32),
                (Pass::Render(p), 34) => p.end_occlusion_query(),
                (Pass::Compute(p), 10) => p.push_debug_group(text(a[0])),
                (Pass::Compute(p), 11) => p.pop_debug_group(),
                (Pass::Compute(p), 12) => p.insert_debug_marker(text(a[0])),
                (Pass::Compute(p), 20) => match self.get(a[0] as u64, owner, "compute pipeline")? {
                    Res::ComputePipeline(c) => p.set_pipeline(c),
                    r => return Err(format!("expected a compute pipeline, found a {}", r.kind())),
                },
                (Pass::Compute(p), 21) => {
                    let offsets: Vec<u32> = a[3..].iter().map(|v| *v as u32).collect();
                    p.set_bind_group(a[0] as u32, self.bind_group(a[1], owner)?, &offsets);
                }
                (Pass::Compute(p), 35) => {
                    count.dispatches += 1;
                    p.dispatch_workgroups(a[0] as u32, a[1] as u32, a[2] as u32);
                }
                (Pass::Compute(p), 36) => {
                    count.dispatches += 1;
                    p.dispatch_workgroups_indirect(self.buffer(a[0] as u64, owner)?, a[1] as u64);
                }
                _ => return Err(format!("command {op} is not allowed here")),
            }
            count.render_passes += (op == 1) as u64;
        }
        Ok(())
    }

    fn timestamps(&self, d: &Value, owner: u64) -> Res1<Option<(&wgpu::QuerySet, Option<u32>, Option<u32>)>> {
        let t = &d["timestampWrites"];
        if t.is_null() {
            return Ok(None);
        }
        Ok(Some((self.query_set(handle(&t["querySet"]), owner)?, opt_u32(&t["beginningOfPassWriteIndex"]), opt_u32(&t["endOfPassWriteIndex"]))))
    }

    fn render_pass(&self, owner: u64, enc: &mut wgpu::CommandEncoder, d: &Value) -> Res1<wgpu::RenderPass<'static>> {
        fn ops<T>(load: &Value, store: &Value, clear: T) -> Res1<wgpu::Operations<T>> {
            Ok(wgpu::Operations {
                load: match load.as_str() {
                    Some("clear") => wgpu::LoadOp::Clear(clear),
                    Some("load") => wgpu::LoadOp::Load,
                    other => return Err(format!("invalid loadOp {other:?}")),
                },
                store: match store.as_str() {
                    Some("store") => wgpu::StoreOp::Store,
                    Some("discard") => wgpu::StoreOp::Discard,
                    other => return Err(format!("invalid storeOp {other:?}")),
                },
            })
        }
        struct Color {
            view: wgpu::TextureView,
            resolve: Option<wgpu::TextureView>,
            ops: wgpu::Operations<wgpu::Color>,
        }
        let mut colors = Vec::new();
        for c in list(&d["colorAttachments"]) {
            colors.push(if c.is_null() {
                None
            } else {
                if !c["depthSlice"].is_null() {
                    return Err("rendering into slices of 3D textures (depthSlice) is not supported".to_string());
                }
                Some(Color {
                    view: self.view(handle(&c["view"]), owner)?,
                    resolve: if c["resolveTarget"].is_null() { None } else { Some(self.view(handle(&c["resolveTarget"]), owner)?) },
                    ops: ops(&c["loadOp"], &c["storeOp"], color(&c["clearValue"]))?,
                })
            });
        }
        let z = &d["depthStencilAttachment"];
        let depth_view = if z.is_null() { None } else { Some(self.view(handle(&z["view"]), owner)?) };
        let depth = depth_view.as_ref().map(|view| {
            Ok::<_, String>(wgpu::RenderPassDepthStencilAttachment {
                view,
                depth_ops: if z["depthLoadOp"].is_null() { None } else { Some(ops(&z["depthLoadOp"], &z["depthStoreOp"], z["depthClearValue"].as_f64().unwrap_or(0.0) as f32)?) },
                stencil_ops: if z["stencilLoadOp"].is_null() { None } else { Some(ops(&z["stencilLoadOp"], &z["stencilStoreOp"], opt_u32(&z["stencilClearValue"]).unwrap_or(0))?) },
            })
        });
        let attachments: Vec<_> = colors.iter().map(|c| c.as_ref().map(|c| wgpu::RenderPassColorAttachment { view: &c.view, resolve_target: c.resolve.as_ref(), ops: c.ops })).collect();
        Ok(enc
            .begin_render_pass(&wgpu::RenderPassDescriptor {
                label: d["label"].as_str(),
                color_attachments: &attachments,
                depth_stencil_attachment: depth.transpose()?,
                timestamp_writes: self.timestamps(d, owner)?.map(|(query_set, beginning_of_pass_write_index, end_of_pass_write_index)| wgpu::RenderPassTimestampWrites { query_set, beginning_of_pass_write_index, end_of_pass_write_index }),
                occlusion_query_set: if d["occlusionQuerySet"].is_null() { None } else { Some(self.query_set(handle(&d["occlusionQuerySet"]), owner)?) },
            })
            .forget_lifetime())
    }

    fn copy_buffer(&self, d: &Value, owner: u64) -> Res1<wgpu::TexelCopyBufferInfo<'_>> {
        Ok(wgpu::TexelCopyBufferInfo { buffer: self.buffer(handle(&d["buffer"]), owner)?, layout: copy_layout(d) })
    }

    fn copy_texture(&self, d: &Value, owner: u64) -> Res1<wgpu::TexelCopyTextureInfo<'_>> {
        let o = &d["origin"];
        let at = |i: usize, k: &str| opt_u32(if o.is_array() { &o[i] } else { &o[k] }).unwrap_or(0);
        Ok(wgpu::TexelCopyTextureInfo {
            texture: self.texture(handle(&d["texture"]), owner)?,
            mip_level: opt_u32(&d["mipLevel"]).unwrap_or(0),
            origin: wgpu::Origin3d { x: at(0, "x"), y: at(1, "y"), z: at(2, "z") },
            aspect: aspect(&d["aspect"])?,
        })
    }

    /// A render bundle, its commands checked in a scratch render pass first: `wgpu`
    /// treats an invalid bundle as fatal, and an invalid pass as an ordinary validation error.
    fn bundle(&self, owner: u64, ctx: &GpuContext, d: &Value, words: &[f64]) -> Res1<(Option<wgpu::RenderBundle>, Fail)> {
        let colors = list(&d["colorFormats"]).iter().map(|f| if f.is_null() { Ok(None) } else { format(f).map(Some) }).collect::<Res1<Vec<_>>>()?;
        let depth = if d["depthStencilFormat"].is_null() { None } else { Some(format(&d["depthStencilFormat"])?) };
        let samples = opt_u32(&d["sampleCount"]).unwrap_or(1);
        let (z_ro, s_ro) = (d["depthReadOnly"].as_bool().unwrap_or(false), d["stencilReadOnly"].as_bool().unwrap_or(false));
        if colors.len() > 8 || (depth.is_none() && colors.iter().all(|c| c.is_none())) {
            return Err("a render bundle needs between one and eight colour formats, or a depth-stencil format".to_string());
        }
        let (check, fail) = scoped(ctx, || -> Res1<()> {
            let target = |f: wgpu::TextureFormat| {
                ctx.device
                    .create_texture(&wgpu::TextureDescriptor {
                        label: Some("rendrix bundle check"),
                        size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
                        mip_level_count: 1,
                        sample_count: samples,
                        dimension: wgpu::TextureDimension::D2,
                        format: f,
                        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                        view_formats: &[],
                    })
                    .create_view(&Default::default())
            };
            let views: Vec<_> = colors.iter().map(|c| c.map(target)).collect();
            let depth_view = depth.map(target);
            let mut enc = ctx.device.create_command_encoder(&Default::default());
            {
                let attachments: Vec<_> = views
                    .iter()
                    .map(|v| v.as_ref().map(|view| wgpu::RenderPassColorAttachment { view, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store } }))
                    .collect();
                let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: None,
                    color_attachments: &attachments,
                    depth_stencil_attachment: depth_view.as_ref().zip(depth).map(|(view, f)| wgpu::RenderPassDepthStencilAttachment {
                        view,
                        depth_ops: (f.has_depth_aspect() && !z_ro).then_some(wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store }),
                        stencil_ops: (f.has_stencil_aspect() && !s_ro).then_some(wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store }),
                    }),
                    timestamp_writes: None,
                    occlusion_query_set: None,
                });
                for (op, a) in Commands(words).filter(|c| c.0 >= 20) {
                    self.draw(owner, &mut pass, op, a)?;
                }
            }
            enc.finish();
            Ok(())
        });
        if let Some(r) = check {
            r?;
        }
        if fail.is_some() {
            return Ok((None, fail));
        }
        let (made, fail) = scoped(ctx, || -> Res1<wgpu::RenderBundle> {
            let mut enc = ctx.device.create_render_bundle_encoder(&wgpu::RenderBundleEncoderDescriptor {
                label: d["label"].as_str(),
                color_formats: &colors,
                depth_stencil: depth.map(|format| wgpu::RenderBundleDepthStencil { format, depth_read_only: z_ro || !format.has_depth_aspect(), stencil_read_only: s_ro || !format.has_stencil_aspect() }),
                sample_count: samples,
                multiview: None,
            });
            for (op, a) in Commands(words).filter(|c| c.0 >= 20) {
                self.draw(owner, &mut enc, op, a)?;
            }
            Ok(enc.finish(&wgpu::RenderBundleDescriptor { label: d["label"].as_str() }))
        });
        Ok((made.transpose()?, fail))
    }
}

/// `wgpu` panics on ranges outside the buffer; here they are validation errors.
fn slice(b: &wgpu::Buffer, off: f64, size: f64) -> Res1<wgpu::BufferSlice<'_>> {
    let off = off as u64;
    let len = if size < 0.0 { b.size().saturating_sub(off) } else { size as u64 };
    if len == 0 || off.checked_add(len).is_none_or(|end| end > b.size()) {
        return Err(format!("buffer range {off}+{len} is empty or outside a buffer of {} bytes", b.size()));
    }
    Ok(b.slice(off..off + len))
}

/// The commands render passes and render bundles share.
trait Draw<'a> {
    fn set_pipeline(&mut self, p: &'a wgpu::RenderPipeline);
    fn set_bind_group(&mut self, i: u32, g: Option<&'a wgpu::BindGroup>, offsets: &[u32]);
    fn set_vertex_buffer(&mut self, slot: u32, b: wgpu::BufferSlice<'a>);
    fn set_index_buffer(&mut self, b: wgpu::BufferSlice<'a>, f: wgpu::IndexFormat);
    fn draw(&mut self, vertices: std::ops::Range<u32>, instances: std::ops::Range<u32>);
    fn draw_indexed(&mut self, indices: std::ops::Range<u32>, base: i32, instances: std::ops::Range<u32>);
    fn draw_indirect(&mut self, b: &'a wgpu::Buffer, at: u64);
    fn draw_indexed_indirect(&mut self, b: &'a wgpu::Buffer, at: u64);
}

macro_rules! draw_target {
    ($t:ident, $x:lifetime, $($l:lifetime),+) => {
        impl<$($l),+> Draw<'a> for wgpu::$t<$x> {
            fn set_pipeline(&mut self, p: &'a wgpu::RenderPipeline) {
                self.set_pipeline(p)
            }
            fn set_bind_group(&mut self, i: u32, g: Option<&'a wgpu::BindGroup>, offsets: &[u32]) {
                self.set_bind_group(i, g, offsets)
            }
            fn set_vertex_buffer(&mut self, slot: u32, b: wgpu::BufferSlice<'a>) {
                self.set_vertex_buffer(slot, b)
            }
            fn set_index_buffer(&mut self, b: wgpu::BufferSlice<'a>, f: wgpu::IndexFormat) {
                self.set_index_buffer(b, f)
            }
            fn draw(&mut self, vertices: std::ops::Range<u32>, instances: std::ops::Range<u32>) {
                self.draw(vertices, instances)
            }
            fn draw_indexed(&mut self, indices: std::ops::Range<u32>, base: i32, instances: std::ops::Range<u32>) {
                self.draw_indexed(indices, base, instances)
            }
            fn draw_indirect(&mut self, b: &'a wgpu::Buffer, at: u64) {
                self.draw_indirect(b, at)
            }
            fn draw_indexed_indirect(&mut self, b: &'a wgpu::Buffer, at: u64) {
                self.draw_indexed_indirect(b, at)
            }
        }
    };
}
draw_target!(RenderPass, 'b, 'a, 'b);
draw_target!(RenderBundleEncoder, 'a, 'a);

/// Fixed argument counts by opcode; `setBindGroup` (21) and `executeBundles` (32) carry their own.
struct Commands<'a>(&'a [f64]);

impl<'a> Iterator for Commands<'a> {
    type Item = (usize, &'a [f64]);

    fn next(&mut self) -> Option<Self::Item> {
        let (op, rest) = self.0.split_first()?;
        let n = match *op as usize {
            1 | 2 | 5..=7 | 10 | 12 | 20 | 31 | 33 => 1,
            26 | 27 | 36 => 2,
            8 | 35 => 3,
            22..=24 | 29 | 30 => 4,
            4 | 9 | 25 => 5,
            28 => 6,
            21 => 3 + *rest.get(2)? as usize,
            32 => 1 + *rest.first()? as usize,
            _ => 0,
        };
        let a = rest.get(..n)?;
        self.0 = &rest[n..];
        Some((*op as usize, a))
    }
}

fn range(count: f64, start: f64) -> std::ops::Range<u32> {
    start as u32..(start as u32).saturating_add(count as u32)
}

fn list(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], |a| a.as_slice())
}

fn handle(v: &Value) -> u64 {
    v.as_f64().unwrap_or(0.0) as u64
}

fn opt_u32(v: &Value) -> Option<u32> {
    v.as_f64().map(|n| n as u32)
}

fn opt_u64(v: &Value) -> Option<u64> {
    v.as_f64().map(|n| n as u64)
}

fn flag(v: &Value) -> bool {
    v.as_bool().unwrap_or(false)
}

fn copy_layout(d: &Value) -> wgpu::TexelCopyBufferLayout {
    wgpu::TexelCopyBufferLayout { offset: opt_u64(&d["offset"]).unwrap_or(0), bytes_per_row: opt_u32(&d["bytesPerRow"]), rows_per_image: opt_u32(&d["rowsPerImage"]) }
}

fn extent(v: &Value) -> Res1<wgpu::Extent3d> {
    let at = |i: usize, k: &str| opt_u32(if v.is_array() { &v[i] } else { &v[k] });
    Ok(wgpu::Extent3d { width: at(0, "width").ok_or("TypeError: a size needs a width")?, height: at(1, "height").unwrap_or(1), depth_or_array_layers: at(2, "depthOrArrayLayers").unwrap_or(1) })
}

fn color(v: &Value) -> wgpu::Color {
    let at = |i: usize, k: &str| (if v.is_array() { &v[i] } else { &v[k] }).as_f64().unwrap_or(0.0);
    wgpu::Color { r: at(0, "r"), g: at(1, "g"), b: at(2, "b"), a: at(3, "a") }
}

/// WebGPU spells enums in kebab case and `wgpu` in camel case; they agree once both are stripped.
fn plain(s: &str) -> String {
    s.chars().filter(|c| *c != '-' && *c != '_').map(|c| c.to_ascii_lowercase()).collect()
}

fn pick<T: Copy + Debug>(v: &Value, all: &[T], default: Option<T>, what: &str) -> Res1<T> {
    match v.as_str() {
        None => default.ok_or_else(|| format!("TypeError: {what} is required")),
        Some(s) => {
            let key = plain(s);
            all.iter().copied().find(|t| plain(&format!("{t:?}")) == key).ok_or_else(|| format!("TypeError: '{s}' is not a valid {what}"))
        }
    }
}

fn format(v: &Value) -> Res1<wgpu::TextureFormat> {
    use wgpu::TextureFormat::*;
    let s = v.as_str().ok_or("TypeError: a texture format is required")?;
    if let Some(rest) = s.strip_prefix("astc-") {
        let (block, channel) = rest.split_once('-').unwrap_or((rest, ""));
        use wgpu::{AstcBlock::*, AstcChannel::*};
        let channel = match channel {
            "unorm" => Unorm,
            "unorm-srgb" => UnormSrgb,
            _ => return Err(format!("TypeError: '{s}' is not a texture format")),
        };
        return [B4x4, B5x4, B5x5, B6x5, B6x6, B8x5, B8x6, B8x8, B10x5, B10x6, B10x8, B10x10, B12x10, B12x12]
            .into_iter()
            .find(|b| format!("{b:?}")[1..] == *block)
            .map(|block| Astc { block, channel })
            .ok_or_else(|| format!("TypeError: '{s}' is not a texture format"));
    }
    let all = [
        R8Unorm, R8Snorm, R8Uint, R8Sint, R16Uint, R16Sint, R16Float, Rg8Unorm, Rg8Snorm, Rg8Uint, Rg8Sint, R32Uint, R32Sint, R32Float, Rg16Uint, Rg16Sint, Rg16Float, Rgba8Unorm, Rgba8UnormSrgb, Rgba8Snorm,
        Rgba8Uint, Rgba8Sint, Bgra8Unorm, Bgra8UnormSrgb, Rgb9e5Ufloat, Rgb10a2Uint, Rgb10a2Unorm, Rg11b10Ufloat, Rg32Uint, Rg32Sint, Rg32Float, Rgba16Uint, Rgba16Sint, Rgba16Float, Rgba32Uint, Rgba32Sint,
        Rgba32Float, Stencil8, Depth16Unorm, Depth24Plus, Depth24PlusStencil8, Depth32Float, Depth32FloatStencil8, Bc1RgbaUnorm, Bc1RgbaUnormSrgb, Bc2RgbaUnorm, Bc2RgbaUnormSrgb, Bc3RgbaUnorm,
        Bc3RgbaUnormSrgb, Bc4RUnorm, Bc4RSnorm, Bc5RgUnorm, Bc5RgSnorm, Bc6hRgbUfloat, Bc6hRgbFloat, Bc7RgbaUnorm, Bc7RgbaUnormSrgb, Etc2Rgb8Unorm, Etc2Rgb8UnormSrgb, Etc2Rgb8A1Unorm, Etc2Rgb8A1UnormSrgb,
        Etc2Rgba8Unorm, Etc2Rgba8UnormSrgb, EacR11Unorm, EacR11Snorm, EacRg11Unorm, EacRg11Snorm,
    ];
    let f = pick(v, &all, None, "texture format")?;
    if s.contains("srgb") != s.contains("-srgb") || s.contains('_') || s != s.to_ascii_lowercase() {
        return Err(format!("TypeError: '{s}' is not a texture format"));
    }
    Ok(f)
}

/// Formats and features have to be requested with the device, even when the hardware has them.
fn enabled_format(v: &Value, dev: &Dev) -> Res1<wgpu::TextureFormat> {
    let f = format(v)?;
    let missing = f.required_features() - dev.features;
    if !missing.is_empty() {
        return Err(format!("TypeError: texture format {v} needs a feature the device was not created with"));
    }
    Ok(f)
}

fn aspect(v: &Value) -> Res1<wgpu::TextureAspect> {
    use wgpu::TextureAspect::*;
    pick(v, &[All, StencilOnly, DepthOnly], Some(All), "texture aspect")
}

fn view_dimension(v: &Value) -> Res1<Option<wgpu::TextureViewDimension>> {
    use wgpu::TextureViewDimension::*;
    Ok(match v.as_str() {
        None => None,
        Some("1d") => Some(D1),
        Some("2d") => Some(D2),
        Some("2d-array") => Some(D2Array),
        Some("cube") => Some(Cube),
        Some("cube-array") => Some(CubeArray),
        Some("3d") => Some(D3),
        Some(s) => return Err(format!("TypeError: '{s}' is not a texture view dimension")),
    })
}

fn compare(v: &Value) -> Res1<Option<wgpu::CompareFunction>> {
    use wgpu::CompareFunction::*;
    if v.is_null() {
        return Ok(None);
    }
    pick(v, &[Never, Less, Equal, LessEqual, Greater, NotEqual, GreaterEqual, Always], None, "compare function").map(Some)
}

/// WebGPU feature names and the `wgpu` features behind them.
const FEATURES: [(&str, wgpu::Features); 12] = [
    ("depth-clip-control", wgpu::Features::DEPTH_CLIP_CONTROL),
    ("depth32float-stencil8", wgpu::Features::DEPTH32FLOAT_STENCIL8),
    ("texture-compression-bc", wgpu::Features::TEXTURE_COMPRESSION_BC),
    ("texture-compression-etc2", wgpu::Features::TEXTURE_COMPRESSION_ETC2),
    ("texture-compression-astc", wgpu::Features::TEXTURE_COMPRESSION_ASTC),
    ("timestamp-query", wgpu::Features::TIMESTAMP_QUERY),
    ("indirect-first-instance", wgpu::Features::INDIRECT_FIRST_INSTANCE),
    ("shader-f16", wgpu::Features::SHADER_F16),
    ("rg11b10ufloat-renderable", wgpu::Features::RG11B10UFLOAT_RENDERABLE),
    ("bgra8unorm-storage", wgpu::Features::BGRA8UNORM_STORAGE),
    ("float32-filterable", wgpu::Features::FLOAT32_FILTERABLE),
    ("dual-source-blending", wgpu::Features::DUAL_SOURCE_BLENDING),
];

fn limits(l: &wgpu::Limits) -> Value {
    json!({
        "maxTextureDimension1D": l.max_texture_dimension_1d,
        "maxTextureDimension2D": l.max_texture_dimension_2d,
        "maxTextureDimension3D": l.max_texture_dimension_3d,
        "maxTextureArrayLayers": l.max_texture_array_layers,
        "maxBindGroups": l.max_bind_groups,
        "maxBindGroupsPlusVertexBuffers": l.max_bind_groups + l.max_vertex_buffers,
        "maxBindingsPerBindGroup": l.max_bindings_per_bind_group,
        "maxDynamicUniformBuffersPerPipelineLayout": l.max_dynamic_uniform_buffers_per_pipeline_layout,
        "maxDynamicStorageBuffersPerPipelineLayout": l.max_dynamic_storage_buffers_per_pipeline_layout,
        "maxSampledTexturesPerShaderStage": l.max_sampled_textures_per_shader_stage,
        "maxSamplersPerShaderStage": l.max_samplers_per_shader_stage,
        "maxStorageBuffersPerShaderStage": l.max_storage_buffers_per_shader_stage,
        "maxStorageTexturesPerShaderStage": l.max_storage_textures_per_shader_stage,
        "maxUniformBuffersPerShaderStage": l.max_uniform_buffers_per_shader_stage,
        "maxUniformBufferBindingSize": l.max_uniform_buffer_binding_size,
        "maxStorageBufferBindingSize": l.max_storage_buffer_binding_size,
        "minUniformBufferOffsetAlignment": l.min_uniform_buffer_offset_alignment,
        "minStorageBufferOffsetAlignment": l.min_storage_buffer_offset_alignment,
        "maxVertexBuffers": l.max_vertex_buffers,
        "maxBufferSize": l.max_buffer_size,
        "maxVertexAttributes": l.max_vertex_attributes,
        "maxVertexBufferArrayStride": l.max_vertex_buffer_array_stride,
        "maxInterStageShaderVariables": l.max_inter_stage_shader_components / 4,
        "maxColorAttachments": l.max_color_attachments,
        "maxColorAttachmentBytesPerSample": l.max_color_attachment_bytes_per_sample,
        "maxComputeWorkgroupStorageSize": l.max_compute_workgroup_storage_size,
        "maxComputeInvocationsPerWorkgroup": l.max_compute_invocations_per_workgroup,
        "maxComputeWorkgroupSizeX": l.max_compute_workgroup_size_x,
        "maxComputeWorkgroupSizeY": l.max_compute_workgroup_size_y,
        "maxComputeWorkgroupSizeZ": l.max_compute_workgroup_size_z,
        "maxComputeWorkgroupsPerDimension": l.max_compute_workgroups_per_dimension,
    })
}

/// Name, vendor, backend, features and limits of a context's adapter.
pub fn adapter_info(ctx: &GpuContext) -> Value {
    let i = ctx.adapter.get_info();
    let vendor = match i.vendor {
        0x1002 | 0x1022 => "amd",
        0x10de => "nvidia",
        0x8086 => "intel",
        0x106b => "apple",
        0x13b5 => "arm",
        0x5143 => "qualcomm",
        0x1010 => "img-tec",
        0x1414 => "microsoft",
        _ => "",
    };
    let have = ctx.device.features();
    json!({
        "vendor": vendor,
        "device": format!("{:#x}", i.device),
        "description": i.name,
        "driver": format!("{} {}", i.driver, i.driver_info).trim(),
        "backend": i.backend.to_str(),
        "type": format!("{:?}", i.device_type),
        "fallback": i.device_type == wgpu::DeviceType::Cpu,
        "features": FEATURES.iter().filter(|(_, f)| have.contains(*f)).map(|(n, _)| *n).collect::<Vec<_>>(),
        "limits": limits(&ctx.device.limits()),
        "defaults": limits(&wgpu::Limits::default()),
    })
}

fn texture_bytes(d: &wgpu::TextureDescriptor<'_>) -> u64 {
    let (bw, bh) = d.format.block_dimensions();
    let block = d.format.block_copy_size(None).unwrap_or(4) as u64;
    let mips: u64 = (0..d.mip_level_count.min(32))
        .map(|m| {
            let s = d.size.mip_level_size(m, d.dimension);
            s.width.div_ceil(bw) as u64 * s.height.div_ceil(bh) as u64 * s.depth_or_array_layers as u64
        })
        .fold(0, u64::saturating_add);
    mips.saturating_mul(block).saturating_mul(d.sample_count as u64)
}

struct Stage {
    module: wgpu::ShaderModule,
    entry: Option<String>,
    constants: Vec<(String, f64)>,
}

fn stage(gpu: &Gpu, d: &Value, owner: u64) -> Res1<Stage> {
    let module = match gpu.get(handle(&d["module"]), owner, "shader module")? {
        Res::Shader(m) => m.clone(),
        r => return Err(format!("expected a shader module, found a {}", r.kind())),
    };
    let constants = d["constants"].as_object().map(|o| o.iter().map(|(k, v)| (k.clone(), v.as_f64().unwrap_or(f64::from(flag(v))))).collect()).unwrap_or_default();
    Ok(Stage { module, entry: d["entryPoint"].as_str().map(str::to_string), constants })
}

fn layout_of(gpu: &Gpu, d: &Value, owner: u64) -> Res1<Option<wgpu::PipelineLayout>> {
    match &d["layout"] {
        Value::String(s) if s == "auto" => Ok(None),
        Value::Number(_) => match gpu.get(handle(&d["layout"]), owner, "pipeline layout")? {
            Res::PipelineLayout(l) => Ok(Some(l.clone())),
            r => Err(format!("expected a pipeline layout, found a {}", r.kind())),
        },
        _ => Err("TypeError: a pipeline needs a layout, or 'auto'".to_string()),
    }
}

fn render_pipeline(gpu: &Gpu, dev: &Dev, owner: u64, d: &Value) -> Res1<(Option<wgpu::RenderPipeline>, Fail)> {
    let layout = layout_of(gpu, d, owner)?;
    let vs = stage(gpu, &d["vertex"], owner)?;
    let mut attributes = Vec::new();
    for b in list(&d["vertex"]["buffers"]) {
        if b.is_null() {
            return Err("TypeError: empty vertex buffer slots are not supported".to_string());
        }
        let mut attrs = Vec::new();
        for a in list(&b["attributes"]) {
            attrs.push(wgpu::VertexAttribute { format: vertex_format(&a["format"])?, offset: opt_u64(&a["offset"]).unwrap_or(0), shader_location: opt_u32(&a["shaderLocation"]).ok_or("TypeError: shaderLocation is required")? });
        }
        use wgpu::VertexStepMode::*;
        attributes.push((opt_u64(&b["arrayStride"]).ok_or("TypeError: arrayStride is required")?, pick(&b["stepMode"], &[Vertex, Instance], Some(Vertex), "step mode")?, attrs));
    }
    let buffers: Vec<_> = attributes.iter().map(|(array_stride, step_mode, attributes)| wgpu::VertexBufferLayout { array_stride: *array_stride, step_mode: *step_mode, attributes }).collect();
    let p = &d["primitive"];
    let primitive = {
        use wgpu::{Face, FrontFace::*, IndexFormat::*, PrimitiveTopology::*};
        wgpu::PrimitiveState {
            topology: pick(&p["topology"], &[PointList, LineList, LineStrip, TriangleList, TriangleStrip], Some(TriangleList), "primitive topology")?,
            strip_index_format: if p["stripIndexFormat"].is_null() { None } else { Some(pick(&p["stripIndexFormat"], &[Uint16, Uint32], None, "index format")?) },
            front_face: pick(&p["frontFace"], &[Ccw, Cw], Some(Ccw), "front face")?,
            cull_mode: match p["cullMode"].as_str() {
                None | Some("none") => None,
                _ => Some(pick(&p["cullMode"], &[Face::Front, Face::Back], None, "cull mode")?),
            },
            unclipped_depth: flag(&p["unclippedDepth"]),
            ..Default::default()
        }
    };
    let z = &d["depthStencil"];
    let depth_stencil = if z.is_null() {
        None
    } else {
        let face = |v: &Value| -> Res1<wgpu::StencilFaceState> {
            use wgpu::StencilOperation::*;
            let op = |k: &str| pick(&v[k], &[Keep, Zero, Replace, Invert, IncrementClamp, DecrementClamp, IncrementWrap, DecrementWrap], Some(Keep), "stencil operation");
            Ok(wgpu::StencilFaceState { compare: compare(&v["compare"])?.unwrap_or(wgpu::CompareFunction::Always), fail_op: op("failOp")?, depth_fail_op: op("depthFailOp")?, pass_op: op("passOp")? })
        };
        Some(wgpu::DepthStencilState {
            format: enabled_format(&z["format"], dev)?,
            depth_write_enabled: flag(&z["depthWriteEnabled"]),
            depth_compare: compare(&z["depthCompare"])?.unwrap_or(wgpu::CompareFunction::Always),
            stencil: wgpu::StencilState { front: face(&z["stencilFront"])?, back: face(&z["stencilBack"])?, read_mask: opt_u32(&z["stencilReadMask"]).unwrap_or(!0), write_mask: opt_u32(&z["stencilWriteMask"]).unwrap_or(!0) },
            bias: wgpu::DepthBiasState { constant: z["depthBias"].as_f64().unwrap_or(0.0) as i32, slope_scale: z["depthBiasSlopeScale"].as_f64().unwrap_or(0.0) as f32, clamp: z["depthBiasClamp"].as_f64().unwrap_or(0.0) as f32 },
        })
    };
    let f = &d["fragment"];
    let fragment = if f.is_null() {
        None
    } else {
        let mut targets = Vec::new();
        for t in list(&f["targets"]) {
            targets.push(if t.is_null() {
                None
            } else {
                let b = &t["blend"];
                let component = |v: &Value| -> Res1<wgpu::BlendComponent> {
                    use wgpu::{BlendFactor::*, BlendOperation::*};
                    let all = [Zero, One, Src, OneMinusSrc, SrcAlpha, OneMinusSrcAlpha, Dst, OneMinusDst, DstAlpha, OneMinusDstAlpha, SrcAlphaSaturated, Constant, OneMinusConstant, Src1, OneMinusSrc1, Src1Alpha, OneMinusSrc1Alpha];
                    Ok(wgpu::BlendComponent {
                        src_factor: pick(&v["srcFactor"], &all, Some(One), "blend factor")?,
                        dst_factor: pick(&v["dstFactor"], &all, Some(Zero), "blend factor")?,
                        operation: pick(&v["operation"], &[Add, Subtract, ReverseSubtract, Min, Max], Some(Add), "blend operation")?,
                    })
                };
                Some(wgpu::ColorTargetState {
                    format: enabled_format(&t["format"], dev)?,
                    blend: if b.is_null() { None } else { Some(wgpu::BlendState { color: component(&b["color"])?, alpha: component(&b["alpha"])? }) },
                    write_mask: wgpu::ColorWrites::from_bits_truncate(opt_u32(&t["writeMask"]).unwrap_or(15)),
                })
            });
        }
        Some((stage(gpu, f, owner)?, targets))
    };
    let m = &d["multisample"];
    let consts = |s: &Stage| -> Vec<(String, f64)> { s.constants.clone() };
    let (vc, fc) = (consts(&vs), fragment.as_ref().map(|f| consts(&f.0)).unwrap_or_default());
    let (vc, fc): (Vec<_>, Vec<_>) = (vc.iter().map(|(k, v)| (k.as_str(), *v)).collect(), fc.iter().map(|(k, v)| (k.as_str(), *v)).collect());
    Ok(scoped(&dev.ctx, || {
        dev.ctx.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: d["label"].as_str(),
            layout: layout.as_ref(),
            vertex: wgpu::VertexState { module: &vs.module, entry_point: vs.entry.as_deref(), compilation_options: wgpu::PipelineCompilationOptions { constants: &vc, ..Default::default() }, buffers: &buffers },
            primitive,
            depth_stencil,
            multisample: wgpu::MultisampleState { count: opt_u32(&m["count"]).unwrap_or(1), mask: opt_u64(&m["mask"]).unwrap_or(!0), alpha_to_coverage_enabled: flag(&m["alphaToCoverageEnabled"]) },
            fragment: fragment.as_ref().map(|(s, targets)| wgpu::FragmentState { module: &s.module, entry_point: s.entry.as_deref(), compilation_options: wgpu::PipelineCompilationOptions { constants: &fc, ..Default::default() }, targets }),
            multiview: None,
            cache: None,
        })
    }))
}

fn vertex_format(v: &Value) -> Res1<wgpu::VertexFormat> {
    use wgpu::VertexFormat::*;
    pick(
        v,
        &[
            Uint8, Uint8x2, Uint8x4, Sint8, Sint8x2, Sint8x4, Unorm8, Unorm8x2, Unorm8x4, Snorm8, Snorm8x2, Snorm8x4, Uint16, Uint16x2, Uint16x4, Sint16, Sint16x2, Sint16x4, Unorm16, Unorm16x2, Unorm16x4, Snorm16,
            Snorm16x2, Snorm16x4, Float16, Float16x2, Float16x4, Float32, Float32x2, Float32x3, Float32x4, Uint32, Uint32x2, Uint32x3, Uint32x4, Sint32, Sint32x2, Sint32x3, Sint32x4, Unorm10_10_10_2, Unorm8x4Bgra,
        ],
        None,
        "vertex format",
    )
}

fn bind_group_layout(dev: &Dev, d: &Value) -> Res1<Vec<wgpu::BindGroupLayoutEntry>> {
    list(&d["entries"])
        .iter()
        .map(|e| {
            let (b, s, t, st) = (&e["buffer"], &e["sampler"], &e["texture"], &e["storageTexture"]);
            let ty = if !b.is_null() {
                wgpu::BindingType::Buffer {
                    ty: match b["type"].as_str() {
                        None | Some("uniform") => wgpu::BufferBindingType::Uniform,
                        Some("storage") => wgpu::BufferBindingType::Storage { read_only: false },
                        Some("read-only-storage") => wgpu::BufferBindingType::Storage { read_only: true },
                        Some(o) => return Err(format!("TypeError: '{o}' is not a buffer binding type")),
                    },
                    has_dynamic_offset: flag(&b["hasDynamicOffset"]),
                    min_binding_size: opt_u64(&b["minBindingSize"]).and_then(NonZeroU64::new),
                }
            } else if !s.is_null() {
                use wgpu::SamplerBindingType::*;
                wgpu::BindingType::Sampler(pick(&s["type"], &[Filtering, NonFiltering, Comparison], Some(Filtering), "sampler binding type")?)
            } else if !t.is_null() {
                wgpu::BindingType::Texture {
                    sample_type: match t["sampleType"].as_str() {
                        None | Some("float") => wgpu::TextureSampleType::Float { filterable: true },
                        Some("unfilterable-float") => wgpu::TextureSampleType::Float { filterable: false },
                        Some("depth") => wgpu::TextureSampleType::Depth,
                        Some("sint") => wgpu::TextureSampleType::Sint,
                        Some("uint") => wgpu::TextureSampleType::Uint,
                        Some(o) => return Err(format!("TypeError: '{o}' is not a texture sample type")),
                    },
                    view_dimension: view_dimension(&t["viewDimension"])?.unwrap_or(wgpu::TextureViewDimension::D2),
                    multisampled: flag(&t["multisampled"]),
                }
            } else if !st.is_null() {
                use wgpu::StorageTextureAccess::*;
                wgpu::BindingType::StorageTexture {
                    access: pick(&st["access"], &[WriteOnly, ReadOnly, ReadWrite], Some(WriteOnly), "storage texture access")?,
                    format: enabled_format(&st["format"], dev)?,
                    view_dimension: view_dimension(&st["viewDimension"])?.unwrap_or(wgpu::TextureViewDimension::D2),
                }
            } else {
                return Err("TypeError: a bind group layout entry needs buffer, sampler, texture or storageTexture (externalTexture is not supported)".to_string());
            };
            Ok(wgpu::BindGroupLayoutEntry { binding: opt_u32(&e["binding"]).ok_or("TypeError: binding is required")?, visibility: wgpu::ShaderStages::from_bits_truncate(opt_u32(&e["visibility"]).unwrap_or(0) & 7), ty, count: None })
        })
        .collect()
}

/// Compile WGSL: the module (possibly invalid), what went wrong, and every message with its place.
fn compile(ctx: &GpuContext, label: Option<&str>, code: &str) -> (Option<wgpu::ShaderModule>, Fail, Value) {
    let (m, fail) = scoped(ctx, || ctx.device.create_shader_module(wgpu::ShaderModuleDescriptor { label, source: wgpu::ShaderSource::Wgsl(code.into()) }));
    let info = m.as_ref().map(|m| pollster::block_on(m.get_compilation_info()).messages).unwrap_or_default();
    let messages = info
        .iter()
        .map(|m| {
            let l = m.location;
            json!({ "type": plain(&format!("{:?}", m.message_type)), "message": m.message, "lineNum": l.map_or(0, |l| l.line_number), "linePos": l.map_or(0, |l| l.line_position), "offset": l.map_or(0, |l| l.offset), "length": l.map_or(0, |l| l.length) })
        })
        .collect();
    (m, fail, messages)
}

/// Add compilation messages to what `Gpu::made` returned: `[handle, kind?, message?, messages]`.
fn with_messages(made: Val, messages: Value) -> Val {
    let Val::List(mut out) = made else { return made };
    out.resize(3, Val::Null);
    out.push(Val::Str(messages.to_string()));
    Val::List(out)
}

fn premultiply(px: &mut [u8]) {
    for p in px.chunks_exact_mut(4) {
        let a = p[3] as u32;
        p[..3].iter_mut().for_each(|c| *c = ((*c as u32 * a + 127) / 255) as u8);
    }
}

/// Views of the textures an effect samples, which must be plain filterable 2D textures.
fn effect_textures(gpu: &Gpu, handles: &[Val]) -> Res1<Vec<wgpu::TextureView>> {
    handles
        .iter()
        .map(|v| {
            let t = gpu.texture(v.as_f64().unwrap_or(0.0) as u64, 0).map_err(|e| format!("OperationError: {e}"))?;
            let filterable = matches!(t.format().sample_type(None, None), Some(wgpu::TextureSampleType::Float { filterable: true }));
            if !filterable || t.dimension() != wgpu::TextureDimension::D2 || t.sample_count() != 1 || !t.usage().contains(wgpu::TextureUsages::TEXTURE_BINDING) {
                return Err("TypeError: an effect samples single-sampled 2D textures with a filterable float format and TEXTURE_BINDING usage".to_string());
            }
            Ok(t.create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::D2), base_mip_level: 0, mip_level_count: Some(1), array_layer_count: Some(1), ..Default::default() }))
        })
        .collect()
}

/// Validation failures found here rather than by `wgpu`; `TypeError`s keep throwing.
fn soft<T>(r: Res1<(Option<T>, Fail)>) -> Res1<(Option<T>, Fail)> {
    match r {
        Err(e) if !e.starts_with("TypeError") => Ok((None, Some(("validation", e)))),
        r => r,
    }
}

/// Route a `gpu_*` op.
pub fn gpu_op(host: &DomHost, op: &str, args: &[Val]) -> Result<Val, String> {
    let num = |i: usize| args.get(i).and_then(|v| v.as_f64()).unwrap_or(0.0);
    let h = |i: usize| num(i) as u64;
    let bytes = |i: usize| args.get(i).and_then(|v| v.as_bytes()).unwrap_or(&[]);
    let desc = |i: usize| serde_json::from_str::<Value>(args.get(i).and_then(|v| v.as_str()).unwrap_or("null")).map_err(|e| format!("TypeError: {e}"));
    let ctx = || host.engine.borrow().gpu.clone();
    let words = |i: usize| -> Vec<f64> { bytes(i).chunks_exact(8).map(|b| f64::from_ne_bytes(b.try_into().unwrap())).collect() };
    let strings = |i: usize| match args.get(i) {
        Some(Val::List(l)) => l.as_slice(),
        _ => &[],
    };
    let mut gpu = host.gpu.borrow_mut();
    let gpu = &mut *gpu;
    let owner = h(0);
    match op {
        // The adapter, or null while the platform has no device yet.
        "gpu_adapter" => return Ok(ctx().map_or(Val::Null, |c| Val::Str(adapter_info(&c).to_string()))),
        "gpu_device" => {
            let ctx = ctx().ok_or("OperationError: no GPU device is available")?;
            let wanted = desc(0)?;
            let mut features = wgpu::Features::empty();
            for f in list(&wanted) {
                let known = FEATURES.iter().find(|(n, f2)| Some(*n) == f.as_str() && ctx.device.features().contains(*f2));
                features |= known.ok_or_else(|| format!("TypeError: the adapter does not support feature {f}"))?.1;
            }
            let h = gpu.insert(0, 0, Res::Device(Dev { ctx, features }));
            return Ok(Val::Num(h as f64));
        }
        "gpu_device_destroy" => {
            let owned: Vec<u64> = gpu.slots.iter().enumerate().filter(|(_, s)| s.res.is_some() && s.owner == owner).map(|(i, s)| gpu.tag << (INDEX_BITS + GEN_BITS) | (s.generation as u64) << INDEX_BITS | i as u64).collect();
            for h in owned {
                match gpu.remove(h) {
                    Some(Res::Buffer(b)) => b.destroy(),
                    Some(Res::Texture { texture, canvas: false }) => texture.destroy(),
                    _ => {}
                }
            }
            gpu.surfaces.retain(|_, s| s.dev != owner);
            gpu.remove(owner);
            return Ok(Val::Null);
        }
        // Script dropped its last reference.
        "gpu_drop" => {
            for w in words(0) {
                gpu.remove(w as u64);
            }
            return Ok(Val::Null);
        }
        "gpu_budget" => {
            if num(0) > 0.0 {
                gpu.budget = num(0) as u64;
            }
            return Ok(Val::Num(gpu.budget as f64));
        }
        "gpu_source" => return Ok(Val::Str(concat!(include_str!("prelude/webgpu.js"), include_str!("prelude/gfx.js")).to_string())),
        "gpu_ready" => return Ok(Val::Bool(host.engine.borrow().gpu.is_some())),
        "gpu_alive" => return Ok(Val::Bool(gpu.slot(owner).is_some())),
        "gpu_stats" => return Ok(Val::Str(stats_json(gpu, &host.engine.borrow()).to_string())),
        "gpu_canvas_unconfigure" => {
            let n = num(0) as u32;
            if let Some(Surface { current: Some((h, _)), .. }) = gpu.surfaces.remove(&n) {
                gpu.remove(h);
            }
            host.engine.borrow().canvases.unpresent(n);
            return Ok(Val::Null);
        }
        // Copy what a WebGPU canvas holds into its 2D bitmap, where `drawImage` and `toDataURL` read.
        "gpu_canvas_snapshot" => {
            let n = num(0) as u32;
            let e = host.engine.borrow();
            if let Some(s) = gpu.surfaces.get(&n) {
                let t = s.current.as_ref().map(|c| &c.1).or(s.shown.as_ref());
                if let (Some(t), Ok(dev)) = (t, gpu.dev(s.dev)) {
                    let px = rendrix_gfx::canvas_gpu::read_texture(&dev.ctx, t, s.opaque).ok_or("OperationError: this canvas format cannot be read back")?;
                    e.canvases.with_canvas(n, t.width(), t.height(), |c| {
                        c.prefer_cpu();
                        c.put_data(&px, t.width(), t.height(), 0, 0);
                    });
                }
            }
            return Ok(Val::Null);
        }
        // [handle, kind?, message?, compilation messages] from: code, [[uniform, type]…],
        // bytes of uniforms, [texture…], label
        "gfx_program" => {
            let ctx = ctx().ok_or("OperationError: no GPU device is available")?;
            let text = |i: usize| args.get(i).and_then(|v| v.as_str()).unwrap_or("");
            let bad = |e: serde_json::Error| format!("TypeError: {e}");
            let (fields, textures): (Vec<(String, String)>, Vec<String>) = (serde_json::from_str(text(1)).map_err(bad)?, serde_json::from_str(text(3)).map_err(bad)?);
            let code = effects::source(text(0), &fields, &textures).map_err(|e| format!("TypeError: {e}"))?;
            let (module, mut fail, messages) = compile(&ctx, Some(text(4)), &code);
            let mut program = None;
            if let (Some(m), None) = (module, &fail) {
                (program, fail) = scoped(&ctx, || EffectProgram::new(&ctx.device, m, num(2) as u32, textures.len()));
                gpu.stats.pipelines += fail.is_none() as u64;
            }
            let program = program.filter(|_| fail.is_none()).map(|p| Res::Program(Arc::new(p)));
            let made = gpu.made(0, 0, program, fail);
            return Ok(with_messages(made, messages));
        }
        // Straight RGBA pixels as a texture for effects: width, height, pixels, texture to reuse.
        "gfx_texture" => {
            let ctx = ctx().ok_or("OperationError: no GPU device is available")?;
            let (w, hgt, mut px) = (num(0) as u32, num(1) as u32, bytes(2).to_vec());
            if w == 0 || hgt == 0 || px.len() as u64 != w as u64 * hgt as u64 * 4 {
                return Err("TypeError: the texture source is empty".to_string());
            }
            premultiply(&mut px);
            let size = wgpu::Extent3d { width: w, height: hgt, depth_or_array_layers: 1 };
            let layout = wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 4), rows_per_image: Some(hgt) };
            if let Ok(Res::Texture { texture, .. }) = gpu.get(h(3), 0, "texture") {
                if texture.size() == size && texture.format() == wgpu::TextureFormat::Rgba8Unorm {
                    ctx.queue.write_texture(texture.as_image_copy(), &px, layout, size);
                    return Ok(Val::List(vec![Val::Num(num(3))]));
                }
            }
            if let fail @ Some(_) = gpu.over_budget(px.len() as u64) {
                return Ok(gpu.made(0, 0, None, fail));
            }
            let (t, fail) = scoped(&ctx, || {
                let t = ctx.device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("rendrix effect texture"),
                    size,
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                    view_formats: &[],
                });
                ctx.queue.write_texture(t.as_image_copy(), &px, layout, size);
                t
            });
            return Ok(gpu.made(0, px.len() as u64, t.map(|texture| Res::Texture { texture, canvas: false }), fail));
        }
        // program, element, uniforms, textures, animate, margin
        "gfx_effect" => {
            let ctx = ctx().ok_or("OperationError: no GPU device is available")?;
            let program = match gpu.get(h(0), 0, "effect shader").map_err(|e| format!("OperationError: {e}"))? {
                Res::Program(p) => p.clone(),
                r => return Err(format!("TypeError: expected an effect shader, found a {}", r.kind())),
            };
            let views = effect_textures(gpu, strings(3))?;
            let effect = Arc::new(Effect::new(program, &ctx.queue, bytes(2), views, matches!(args.get(4), Some(Val::Bool(true))), num(5) as f32).map_err(|e| format!("TypeError: {e}"))?);
            let node = num(1) as u32;
            let mut e = host.engine.borrow_mut();
            if !e.doc.is_alive(node) {
                return Err("InvalidStateError: the element is gone".to_string());
            }
            e.set_effect(node, Some(effect.clone()));
            return Ok(Val::Num(gpu.insert(0, 0, Res::Effect(effect)) as f64));
        }
        // effect, uniforms or null, textures or null
        "gfx_effect_set" => {
            let ctx = ctx().ok_or("OperationError: no GPU device is available")?;
            let effect = match gpu.get(h(0), 0, "effect").map_err(|e| format!("OperationError: {e}"))? {
                Res::Effect(e) => e.clone(),
                r => return Err(format!("TypeError: expected an effect, found a {}", r.kind())),
            };
            if let Some(b) = args.get(1).and_then(|v| v.as_bytes()) {
                effect.set_uniforms(&ctx.queue, b).map_err(|e| format!("TypeError: {e}"))?;
            }
            if let Some(Val::List(_)) = args.get(2) {
                effect.set_textures(effect_textures(gpu, strings(2))?).map_err(|e| format!("TypeError: {e}"))?;
            }
            host.engine.borrow_mut().doc.dirty.paint = true;
            return Ok(Val::Null);
        }
        // element, effect
        "gfx_detach" => {
            let (node, removed) = (num(0) as u32, gpu.remove(h(1)));
            let mut e = host.engine.borrow_mut();
            if let Some(Res::Effect(old)) = removed {
                if e.effect(node).is_some_and(|now| Arc::ptr_eq(now, &old)) {
                    e.set_effect(node, None);
                }
            }
            return Ok(Val::Null);
        }
        _ => {}
    }
    let dev = gpu.dev(owner).map_err(|e| format!("OperationError: {e}"))?;
    let device = &dev.ctx.device;
    match op {
        "gpu_buffer" => {
            let d = desc(1)?;
            let size = opt_u64(&d["size"]).ok_or("TypeError: a buffer needs a size")?;
            if let fail @ Some(_) = gpu.over_budget(size) {
                return Ok(gpu.made(owner, 0, None, fail));
            }
            let (b, fail) = scoped(&dev.ctx, || {
                device.create_buffer(&wgpu::BufferDescriptor { label: d["label"].as_str(), size, usage: wgpu::BufferUsages::from_bits_retain(opt_u32(&d["usage"]).unwrap_or(0)), mapped_at_creation: flag(&d["mappedAtCreation"]) })
            });
            // An invalid buffer has nothing to map; script keeps handle 0 for it.
            let b = if fail.is_some() { None } else { b };
            Ok(gpu.made(owner, size, b.map(Res::Buffer), fail))
        }
        "gpu_texture" => {
            let d = desc(1)?;
            let view_formats = list(&d["viewFormats"]).iter().map(|f| enabled_format(f, &dev)).collect::<Res1<Vec<_>>>()?;
            let t = wgpu::TextureDescriptor {
                label: d["label"].as_str(),
                size: extent(&d["size"])?,
                mip_level_count: opt_u32(&d["mipLevelCount"]).unwrap_or(1),
                sample_count: opt_u32(&d["sampleCount"]).unwrap_or(1),
                dimension: match d["dimension"].as_str() {
                    None | Some("2d") => wgpu::TextureDimension::D2,
                    Some("1d") => wgpu::TextureDimension::D1,
                    Some("3d") => wgpu::TextureDimension::D3,
                    Some(s) => return Err(format!("TypeError: '{s}' is not a texture dimension")),
                },
                format: enabled_format(&d["format"], &dev)?,
                usage: wgpu::TextureUsages::from_bits_retain(opt_u32(&d["usage"]).unwrap_or(0)),
                view_formats: view_formats.as_slice(),
            };
            let bytes = texture_bytes(&t);
            if let fail @ Some(_) = gpu.over_budget(bytes) {
                return Ok(gpu.made(owner, 0, None, fail));
            }
            let (texture, fail) = scoped(&dev.ctx, || device.create_texture(&t));
            Ok(gpu.made(owner, bytes, texture.map(|texture| Res::Texture { texture, canvas: false }), fail))
        }
        "gpu_view" => {
            let d = desc(2)?;
            let parent = h(1);
            let desc = wgpu::TextureViewDescriptor {
                label: d["label"].as_str(),
                format: if d["format"].is_null() { None } else { Some(enabled_format(&d["format"], &dev)?) },
                dimension: view_dimension(&d["dimension"])?,
                usage: opt_u32(&d["usage"]).filter(|u| *u != 0).map(wgpu::TextureUsages::from_bits_retain),
                aspect: aspect(&d["aspect"])?,
                base_mip_level: opt_u32(&d["baseMipLevel"]).unwrap_or(0),
                mip_level_count: opt_u32(&d["mipLevelCount"]),
                base_array_layer: opt_u32(&d["baseArrayLayer"]).unwrap_or(0),
                array_layer_count: opt_u32(&d["arrayLayerCount"]),
            };
            let (view, fail) = soft(match gpu.get(parent, owner, "texture") {
                Ok(Res::Texture { texture, canvas }) => {
                    let (v, f) = scoped(&dev.ctx, || texture.create_view(&desc));
                    Ok((v.map(|view| Res::View { view, parent, canvas: *canvas }), f))
                }
                Ok(r) => Err(format!("expected a texture, found a {}", r.kind())),
                Err(e) => Err(e),
            })?;
            Ok(gpu.made(owner, 0, view, fail))
        }
        "gpu_sampler" => {
            let d = desc(1)?;
            use wgpu::{AddressMode::*, FilterMode::*};
            let address = |k: &str| pick(&d[k], &[ClampToEdge, Repeat, MirrorRepeat], Some(ClampToEdge), "address mode");
            let filter = |k: &str| pick(&d[k], &[Nearest, Linear], Some(Nearest), "filter mode");
            let s = wgpu::SamplerDescriptor {
                label: d["label"].as_str(),
                address_mode_u: address("addressModeU")?,
                address_mode_v: address("addressModeV")?,
                address_mode_w: address("addressModeW")?,
                mag_filter: filter("magFilter")?,
                min_filter: filter("minFilter")?,
                mipmap_filter: filter("mipmapFilter")?,
                lod_min_clamp: d["lodMinClamp"].as_f64().unwrap_or(0.0) as f32,
                lod_max_clamp: d["lodMaxClamp"].as_f64().unwrap_or(32.0) as f32,
                compare: compare(&d["compare"])?,
                anisotropy_clamp: opt_u32(&d["maxAnisotropy"]).unwrap_or(1).min(16) as u16,
                border_color: None,
            };
            let (s, fail) = scoped(&dev.ctx, || device.create_sampler(&s));
            Ok(gpu.made(owner, 0, s.map(Res::Sampler), fail))
        }
        "gpu_bind_group_layout" => {
            let d = desc(1)?;
            let entries = bind_group_layout(&dev, &d)?;
            let (l, fail) = scoped(&dev.ctx, || device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: d["label"].as_str(), entries: &entries }));
            Ok(gpu.made(owner, 0, l.map(Res::BindGroupLayout), fail))
        }
        "gpu_pipeline_layout" => {
            let d = desc(1)?;
            let layouts = list(&d["bindGroupLayouts"])
                .iter()
                .map(|v| match gpu.get(handle(v), owner, "bind group layout")? {
                    Res::BindGroupLayout(l) => Ok(l.clone()),
                    r => Err(format!("expected a bind group layout, found a {}", r.kind())),
                })
                .collect::<Res1<Vec<_>>>();
            let (l, fail) = soft(layouts.map(|l| {
                let refs: Vec<_> = l.iter().collect();
                scoped(&dev.ctx, || device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: d["label"].as_str(), bind_group_layouts: &refs, push_constant_ranges: &[] }))
            }))?;
            Ok(gpu.made(owner, 0, l.map(Res::PipelineLayout), fail))
        }
        "gpu_bind_group" => {
            let d = desc(1)?;
            let made = (|| {
                let layout = match gpu.get(handle(&d["layout"]), owner, "bind group layout")? {
                    Res::BindGroupLayout(l) => l,
                    r => return Err(format!("expected a bind group layout, found a {}", r.kind())),
                };
                enum Bound<'a> {
                    Buffer(wgpu::BufferBinding<'a>),
                    Sampler(&'a wgpu::Sampler),
                    View(wgpu::TextureView),
                }
                let mut bound = Vec::new();
                for e in list(&d["entries"]) {
                    let r = &e["resource"];
                    let whole = !r["buffer"].is_null();
                    let id = handle(if whole { &r["buffer"] } else { r });
                    bound.push((
                        opt_u32(&e["binding"]).ok_or("TypeError: binding is required")?,
                        match gpu.get(id, owner, "binding resource")? {
                            Res::Buffer(buffer) => {
                                let size = opt_u64(&r["size"]).map(|s| NonZeroU64::new(s).ok_or("a buffer binding cannot be empty")).transpose()?;
                                Bound::Buffer(wgpu::BufferBinding { buffer, offset: opt_u64(&r["offset"]).unwrap_or(0), size })
                            }
                            Res::Sampler(s) => Bound::Sampler(s),
                            _ => Bound::View(gpu.view(id, owner)?),
                        },
                    ));
                }
                let entries: Vec<_> = bound
                    .iter()
                    .map(|(binding, b)| wgpu::BindGroupEntry {
                        binding: *binding,
                        resource: match b {
                            Bound::Buffer(b) => wgpu::BindingResource::Buffer(b.clone()),
                            Bound::Sampler(s) => wgpu::BindingResource::Sampler(s),
                            Bound::View(v) => wgpu::BindingResource::TextureView(v),
                        },
                    })
                    .collect();
                Ok(scoped(&dev.ctx, || device.create_bind_group(&wgpu::BindGroupDescriptor { label: d["label"].as_str(), layout, entries: &entries })))
            })();
            let (g, fail) = soft(made)?;
            Ok(gpu.made(owner, 0, g.map(Res::BindGroup), fail))
        }
        // [handle, kind?, message?, compilation messages]
        "gpu_shader" => {
            let code = args.get(1).and_then(|v| v.as_str()).unwrap_or("");
            let label = args.get(2).and_then(|v| v.as_str());
            let f16 = code.split(';').any(|s| s.trim_start().starts_with("enable") && s.contains("f16"));
            if f16 && !dev.features.contains(wgpu::Features::SHADER_F16) {
                return Ok(gpu.made(owner, 0, None, Some(("validation", "'enable f16' needs the shader-f16 feature".to_string()))));
            }
            let (m, fail, messages) = compile(&dev.ctx, label, code);
            let made = gpu.made(owner, 0, m.map(Res::Shader), fail);
            Ok(with_messages(made, messages))
        }
        "gpu_render_pipeline" => {
            let (p, fail) = soft(render_pipeline(gpu, &dev, owner, &desc(1)?))?;
            gpu.stats.pipelines += fail.is_none() as u64;
            Ok(gpu.made(owner, 0, p.map(Res::RenderPipeline), fail))
        }
        "gpu_compute_pipeline" => {
            let d = desc(1)?;
            let made = (|| {
                let layout = layout_of(gpu, &d, owner)?;
                let s = stage(gpu, &d["compute"], owner)?;
                let constants: Vec<_> = s.constants.iter().map(|(k, v)| (k.as_str(), *v)).collect();
                Ok(scoped(&dev.ctx, || {
                    device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                        label: d["label"].as_str(),
                        layout: layout.as_ref(),
                        module: &s.module,
                        entry_point: s.entry.as_deref(),
                        compilation_options: wgpu::PipelineCompilationOptions { constants: &constants, ..Default::default() },
                        cache: None,
                    })
                }))
            })();
            let (p, fail) = soft(made)?;
            gpu.stats.pipelines += fail.is_none() as u64;
            Ok(gpu.made(owner, 0, p.map(Res::ComputePipeline), fail))
        }
        "gpu_pipeline_bind_group_layout" => {
            let i = num(2) as u32;
            let (l, fail) = soft(match gpu.get(h(1), owner, "pipeline") {
                Ok(Res::RenderPipeline(p)) => Ok(scoped(&dev.ctx, || p.get_bind_group_layout(i))),
                Ok(Res::ComputePipeline(p)) => Ok(scoped(&dev.ctx, || p.get_bind_group_layout(i))),
                Ok(r) => Err(format!("expected a pipeline, found a {}", r.kind())),
                Err(e) => Err(e),
            })?;
            Ok(gpu.made(owner, 0, l.map(Res::BindGroupLayout), fail))
        }
        "gpu_query_set" => {
            let d = desc(1)?;
            let ty = match d["type"].as_str() {
                Some("occlusion") => wgpu::QueryType::Occlusion,
                Some("timestamp") if dev.features.contains(wgpu::Features::TIMESTAMP_QUERY) => wgpu::QueryType::Timestamp,
                Some("timestamp") => return Err("TypeError: timestamp queries need the timestamp-query feature".to_string()),
                _ => return Err("TypeError: a query set is of type 'occlusion' or 'timestamp'".to_string()),
            };
            let (q, fail) = scoped(&dev.ctx, || device.create_query_set(&wgpu::QuerySetDescriptor { label: d["label"].as_str(), ty, count: opt_u32(&d["count"]).unwrap_or(0) }));
            Ok(gpu.made(owner, 0, q.map(Res::QuerySet), fail))
        }
        "gpu_encode" => {
            let label = args.get(3).and_then(|v| v.as_str());
            let words = words(1);
            let mut count = GpuStats::default();
            let (made, fail) = scoped(&dev.ctx, || {
                let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label });
                gpu.encode(owner, &mut enc, &words, strings(2), &mut count).map(|()| enc.finish())
            });
            let (made, fail) = match made {
                Some(Err(e)) => (None, Some(("validation", e))),
                Some(Ok(b)) if fail.is_none() => (Some(b), None),
                _ => (None, fail),
            };
            let s = &mut gpu.stats;
            (s.render_passes, s.compute_passes, s.draws, s.dispatches) = (s.render_passes + count.render_passes, s.compute_passes + count.compute_passes, s.draws + count.draws, s.dispatches + count.dispatches);
            Ok(gpu.made(owner, 0, made.map(Res::CommandBuffer), fail))
        }
        "gpu_bundle" => {
            let (b, fail) = soft(gpu.bundle(owner, &dev.ctx, &desc(1)?, &words(2)))?;
            Ok(gpu.made(owner, 0, b.map(Res::Bundle), fail))
        }
        "gpu_submit" => {
            let handles = words(1);
            let mut buffers = Vec::new();
            for w in &handles {
                match gpu.get(*w as u64, owner, "command buffer") {
                    Ok(Res::CommandBuffer(_)) => {}
                    Ok(r) => return Ok(gpu.done(Some(("validation", format!("expected a command buffer, found a {}", r.kind()))))),
                    Err(e) => return Ok(gpu.done(Some(("validation", e)))),
                }
            }
            for w in handles {
                if let Some(Res::CommandBuffer(b)) = gpu.remove(w as u64) {
                    buffers.push(b);
                }
            }
            // Canvas draws issued before this point are visible to it.
            host.engine.borrow().canvases.submit();
            gpu.stats.submits += 1;
            let (_, fail) = scoped(&dev.ctx, || dev.ctx.queue.submit(buffers));
            Ok(gpu.done(fail))
        }
        "gpu_write_buffer" => {
            let fail = match gpu.buffer(h(1), owner) {
                Ok(b) => scoped(&dev.ctx, || dev.ctx.queue.write_buffer(b, h(2), bytes(3))).1,
                Err(e) => Some(("validation", e)),
            };
            Ok(gpu.done(fail))
        }
        "gpu_write_texture" => {
            let d = desc(1)?;
            let size = extent(&d["size"])?;
            let fail = match gpu.copy_texture(&d["dst"], owner) {
                Ok(t) => scoped(&dev.ctx, || dev.ctx.queue.write_texture(t, bytes(2), copy_layout(&d["layout"]), size)).1,
                Err(e) => Some(("validation", e)),
            };
            Ok(gpu.done(fail))
        }
        // Straight RGBA pixels into an 8-bit texture (`copyExternalImageToTexture`).
        "gpu_write_image" => {
            let d = desc(1)?;
            let size = extent(&d["size"])?;
            let mut px = bytes(2).to_vec();
            let fail = match gpu.copy_texture(&d["dst"], owner) {
                Ok(t) => {
                    let bgra = match t.texture.format() {
                        wgpu::TextureFormat::Rgba8Unorm | wgpu::TextureFormat::Rgba8UnormSrgb => false,
                        wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb => true,
                        f => return Err(format!("NotSupportedError: images can be copied to rgba8unorm and bgra8unorm textures, not {f:?}")),
                    };
                    if flag(&d["premultiplied"]) {
                        premultiply(&mut px);
                    }
                    if bgra {
                        px.chunks_exact_mut(4).for_each(|p| p.swap(0, 2));
                    }
                    let layout = wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(size.width * 4), rows_per_image: Some(size.height) };
                    scoped(&dev.ctx, || dev.ctx.queue.write_texture(t, &px, layout, size)).1
                }
                Err(e) => Some(("validation", e)),
            };
            Ok(gpu.done(fail))
        }
        "gpu_work_done" => {
            let (events, token) = (gpu.events.clone(), num(1) as u32);
            gpu.waiting += 1;
            dev.ctx.queue.on_submitted_work_done(move || events.lock().unwrap_or_else(|e| e.into_inner()).push((token, 0, true)));
            Ok(Val::Null)
        }
        // device, buffer, mode, offset, size, token
        "gpu_map" => {
            let (buffer, token) = (h(1), num(5) as u32);
            let (from, size) = (h(3), h(4));
            let fail = match gpu.buffer(buffer, owner) {
                Err(e) => Some(("validation", e)),
                Ok(b) if size == 0 || from.checked_add(size).is_none_or(|end| end > b.size()) => Some(("validation", format!("cannot map {size} bytes at {from} of a buffer of {} bytes", b.size()))),
                Ok(b) => {
                    let events = gpu.events.clone();
                    let mode = if num(2) == 1.0 { wgpu::MapMode::Read } else { wgpu::MapMode::Write };
                    let done = move |r: Result<(), wgpu::BufferAsyncError>| events.lock().unwrap_or_else(|e| e.into_inner()).push((token, buffer, r.is_ok()));
                    let (called, fail) = scoped(&dev.ctx, || b.map_async(mode, from..from + size, done));
                    gpu.waiting += called.is_some() as usize;
                    fail
                }
            };
            Ok(gpu.done(fail))
        }
        "gpu_mapped" => {
            let (from, size) = (h(2), h(3));
            let b = gpu.buffer(h(1), owner).map_err(|e| format!("OperationError: {e}"))?;
            if size == 0 || from + size > b.size() {
                return Err("OperationError: the range is empty or outside the buffer".to_string());
            }
            catch_unwind(AssertUnwindSafe(|| Val::Bytes(b.slice(from..from + size).get_mapped_range().to_vec()))).map_err(|_| "OperationError: the buffer is not mapped".to_string())
        }
        // device, buffer, [offset, bytes]…: write back what script wrote, then unmap.
        "gpu_unmap" => {
            let fail = match gpu.buffer(h(1), owner) {
                Ok(b) => {
                    let ranges = strings(2);
                    scoped(&dev.ctx, || {
                        for r in ranges.chunks_exact(2) {
                            let (from, data) = (r[0].as_f64().unwrap_or(0.0) as u64, r[1].as_bytes().unwrap_or(&[]));
                            if !data.is_empty() && from + data.len() as u64 <= b.size() {
                                b.slice(from..from + data.len() as u64).get_mapped_range_mut().copy_from_slice(data);
                            }
                        }
                        b.unmap();
                    })
                    .1
                }
                Err(_) => None,
            };
            Ok(gpu.done(fail))
        }
        "gpu_destroy" => {
            match gpu.slot(h(1)).and_then(|i| gpu.slots[i].res.as_ref()) {
                Some(Res::Buffer(b)) => b.destroy(),
                Some(Res::Texture { texture, .. }) => texture.destroy(),
                _ => return Ok(Val::Null),
            }
            // The object stays, so using it reports "destroyed"; its memory is given back.
            if let Some(i) = gpu.slot(h(1)) {
                gpu.bytes -= std::mem::take(&mut gpu.slots[i].bytes);
            }
            Ok(Val::Null)
        }
        "gpu_canvas_configure" => {
            let (n, d) = (num(1) as u32, desc(2)?);
            let f = enabled_format(&d["format"], &dev)?;
            if !matches!(f, wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Rgba8Unorm | wgpu::TextureFormat::Rgba16Float) {
                return Err("TypeError: a canvas context supports bgra8unorm, rgba8unorm and rgba16float".to_string());
            }
            let s = Surface {
                dev: owner,
                format: f,
                usage: wgpu::TextureUsages::from_bits_retain(opt_u32(&d["usage"]).unwrap_or(0x10)),
                view_formats: list(&d["viewFormats"]).iter().map(|f| enabled_format(f, &dev)).collect::<Res1<Vec<_>>>()?,
                opaque: d["alphaMode"].as_str() != Some("premultiplied"),
                current: None,
                shown: None,
            };
            if let Some(Surface { current: Some((h, _)), .. }) = gpu.surfaces.insert(n, s) {
                gpu.remove(h);
            }
            Ok(Val::Null)
        }
        // [handle, kind?, message?]: the texture that becomes the canvas's content after this task.
        "gpu_canvas_texture" => {
            let n = num(1) as u32;
            let mut e = host.engine.borrow_mut();
            if !e.doc.is_alive(n) {
                return Err("InvalidStateError: the canvas is gone".to_string());
            }
            let (w, hgt) = crate::canvas_ops::canvas_dims(&e, n);
            let s = gpu.surfaces.get_mut(&n).ok_or("InvalidStateError: the canvas context is not configured")?;
            let t = wgpu::TextureDescriptor {
                label: Some("canvas"),
                size: wgpu::Extent3d { width: w, height: hgt, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: s.format,
                usage: s.usage | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC,
                view_formats: &s.view_formats,
            };
            let (texture, fail) = scoped(&dev.ctx, || device.create_texture(&t));
            let texture = if fail.is_some() { None } else { texture };
            if let Some(texture) = texture.clone() {
                s.current = Some((0, texture));
            }
            // Swapped every frame, so it is counted but not held against the budget.
            let out = gpu.made(owner, 0, texture.map(|texture| Res::Texture { texture, canvas: true }), fail);
            if let (Val::List(l), Some(c)) = (&out, gpu.surfaces.get_mut(&n).and_then(|s| s.current.as_mut())) {
                c.0 = l[0].as_f64().unwrap_or(0.0) as u64;
            }
            e.canvases.mark_dirty(n);
            e.doc.dirty.paint = true;
            Ok(out)
        }
        _ => Err(format!("unknown native operation '{op}'")),
    }
}

/// Everything DevTools and `rendrix.gfx.stats()` report about a session's GPU use.
pub fn stats_json(gpu: &Gpu, engine: &rendrix_core::Engine) -> Value {
    let s = gpu.stats;
    let canvases: Vec<Value> = engine
        .canvases
        .backends()
        .into_iter()
        .filter(|c| !gpu.surfaces.contains_key(&c.0))
        .map(|(node, width, height, backend)| json!({ "node": node, "width": width, "height": height, "backend": backend }))
        .chain(gpu.surfaces.iter().map(|(n, s)| json!({ "node": n, "backend": "webgpu", "width": s.shown.as_ref().map_or(0, |t| t.width()), "height": s.shown.as_ref().map_or(0, |t| t.height()) })))
        .collect();
    let c = engine.canvases.gpu_stats().unwrap_or_default();
    json!({
        "memory": { "bytes": gpu.bytes, "budget": gpu.budget },
        "resources": gpu.counts(),
        "webgpu": { "submits": s.submits, "renderPasses": s.render_passes, "computePasses": s.compute_passes, "draws": s.draws, "dispatches": s.dispatches, "pipelines": s.pipelines, "errors": s.validation_errors },
        "canvas2d": { "primitives": c.primitives, "draws": c.draws, "passes": c.passes, "submits": c.submits, "readbacks": c.readbacks, "textureBytes": c.texture_bytes, "accelerated": c.canvases },
        "canvases": canvases,
        "errors": gpu.errors,
    })
}
