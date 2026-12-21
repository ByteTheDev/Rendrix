//! GPU backend for Canvas 2D.
//!
//! Each accelerated canvas owns one premultiplied texture that stays on the GPU: draws append
//! instances to a [`Recorder`], the recorder flushes them in as few passes as ordering allows, and
//! the renderer samples the same texture. Nothing is uploaded per frame except the instances and
//! the shape data they reference.
//!
//! All recorders of a session share one [`CanvasGpu`] (pipelines, glyph atlas, image cache, buffer
//! pool, open encoder). It is created from that session's device and dies with its canvas store.

use crate::canvas::{CompositeOp, Paint};
use crate::canvas_region::Region;
use crate::context::GpuContext;
use bytemuck::{Pod, Zeroable};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

const ATLAS: u32 = 1024;
/// Decoded images kept on the GPU for `drawImage`, least recently used evicted beyond this.
const IMAGE_BUDGET: u64 = 128 << 20;
/// A recorder flushes itself at this size, which keeps every buffer under the portable limits.
const MAX_INSTS: usize = 1 << 18;
const MAX_DATA: usize = 1 << 22;
/// Pipeline keys beside the fixed-function `CompositeOp` codes.
const CLEAR: u8 = 0xFF;
const SHADER_BLEND: u8 = 0xFE;

// Primitive kinds; `canvas2d.wgsl` has the same list.
pub(crate) const FILL: u32 = 0;
pub(crate) const ELLIPSE: u32 = 1;
const IMAGE: u32 = 2;
const IMAGE_PREMUL: u32 = 3;
const GLYPH_MASK: u32 = 4;
const GLYPH_COLOR: u32 = 5;
const SHAPE: u32 = 6;
const SHADOW: u32 = 7;
pub(crate) const CAPSULE: u32 = 8;
const SHADOW_PAINT: u32 = 0x100;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Default)]
struct Inst {
    /// Quad origin and edge vectors in device pixels.
    o: [f32; 2],
    u: [f32; 2],
    v: [f32; 2],
    src: [f32; 4],
    color: [u16; 4],
    /// Kind, flags and blend code; then paint, clip and shape offsets into the data buffer.
    m: [u32; 4],
}

const ATTRS: [wgpu::VertexAttribute; 6] = wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Float32x2, 3 => Float32x4, 4 => Unorm16x4, 5 => Uint32x4];

const CANVAS_USAGE: wgpu::TextureUsages = wgpu::TextureUsages::RENDER_ATTACHMENT
    .union(wgpu::TextureUsages::TEXTURE_BINDING)
    .union(wgpu::TextureUsages::COPY_SRC)
    .union(wgpu::TextureUsages::COPY_DST);
const SAMPLED_USAGE: wgpu::TextureUsages = wgpu::TextureUsages::TEXTURE_BINDING.union(wgpu::TextureUsages::COPY_DST);

/// A sampled source. Views are reference counted by wgpu, so a batch keeps its source alive even
/// after the atlas page or cache entry it came from has been replaced.
#[derive(Clone, Debug)]
pub struct Tex {
    id: u64,
    view: wgpu::TextureView,
}

/// Where a glyph sits in the canvas glyph atlas.
#[derive(Clone, Debug)]
pub struct GlyphSlot {
    tex: Tex,
    at: [u32; 2],
    pub w: u32,
    pub h: u32,
    pub left: i32,
    pub top: i32,
    pub is_color: bool,
}

struct ImageEntry {
    tex: Tex,
    bytes: u64,
    used: u64,
}

struct Buffers {
    insts: wgpu::Buffer,
    data: wgpu::Buffer,
    frame: wgpu::Buffer,
    bind: wgpu::BindGroup,
}

/// Work done by the canvas backend, cumulative for the session.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CanvasGpuStats {
    pub primitives: u64,
    pub draws: u64,
    pub passes: u64,
    pub submits: u64,
    pub readbacks: u64,
    /// Bytes of canvas, atlas and image textures currently alive.
    pub texture_bytes: u64,
    pub canvases: u32,
}

/// Default for [`CanvasGpu::min_area`].
pub const MIN_AREA: u32 = 128 * 128;

pub struct CanvasGpu {
    pub ctx: GpuContext,
    module: wgpu::ShaderModule,
    layout: wgpu::PipelineLayout,
    frame_layout: wgpu::BindGroupLayout,
    tex_layout: wgpu::BindGroupLayout,
    pipelines: HashMap<u8, wgpu::RenderPipeline>,
    blank: Tex,
    atlas: wgpu::Texture,
    atlas_tex: Tex,
    glyphs: HashMap<cosmic_text::CacheKey, GlyphSlot>,
    /// Atlas shelf cursor: x, y, shelf height.
    pen: [u32; 3],
    images: HashMap<u64, ImageEntry>,
    image_bytes: u64,
    clock: u64,
    next_id: u64,
    idle: Vec<Buffers>,
    busy: Vec<Buffers>,
    enc: Option<wgpu::CommandEncoder>,
    pub stats: CanvasGpuStats,
    /// Smallest canvas, in pixels, worth a texture and a render pass of its own.
    pub min_area: u32,
}

impl CanvasGpu {
    /// `None` when the device cannot run the raster (no fragment storage buffers) or cannot wait
    /// for a synchronous readback (browsers).
    pub fn new(ctx: GpuContext) -> Option<CanvasGpu> {
        if cfg!(target_arch = "wasm32") || ctx.device.limits().max_storage_buffers_per_shader_stage == 0 {
            return None;
        }
        let d = &ctx.device;
        let module = d.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("rendrix canvas2d"), source: wgpu::ShaderSource::Wgsl(include_str!("canvas2d.wgsl").into()) });
        let buf = |binding, visibility, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility,
            ty: wgpu::BindingType::Buffer { ty, has_dynamic_offset: false, min_binding_size: None },
            count: None,
        };
        let frame_layout = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("rendrix canvas2d frame"),
            entries: &[
                buf(0, wgpu::ShaderStages::VERTEX, wgpu::BufferBindingType::Uniform),
                buf(1, wgpu::ShaderStages::FRAGMENT, wgpu::BufferBindingType::Storage { read_only: true }),
            ],
        });
        let tex = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
            count: None,
        };
        let tex_layout = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("rendrix canvas2d textures"), entries: &[tex(0), tex(1)] });
        let layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("rendrix canvas2d"), bind_group_layouts: &[&frame_layout, &tex_layout], push_constant_ranges: &[] });
        let blank = make_texture(d, 1, 1, SAMPLED_USAGE, "rendrix canvas2d blank");
        let atlas = make_texture(d, ATLAS, ATLAS, SAMPLED_USAGE, "rendrix canvas2d glyph atlas");
        let blank = Tex { id: 1, view: blank.create_view(&Default::default()) };
        let atlas_tex = Tex { id: 2, view: atlas.create_view(&Default::default()) };
        Some(CanvasGpu {
            module,
            layout,
            frame_layout,
            tex_layout,
            pipelines: HashMap::new(),
            blank,
            atlas,
            atlas_tex,
            glyphs: HashMap::new(),
            pen: [0; 3],
            images: HashMap::new(),
            image_bytes: 0,
            clock: 0,
            next_id: 2,
            idle: Vec::new(),
            busy: Vec::new(),
            enc: None,
            stats: CanvasGpuStats { texture_bytes: (ATLAS * ATLAS * 4) as u64, ..Default::default() },
            min_area: MIN_AREA,
            ctx,
        })
    }

    fn id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    fn pipeline(&mut self, key: u8) -> wgpu::RenderPipeline {
        if let Some(p) = self.pipelines.get(&key) {
            return p.clone();
        }
        let blend = match key {
            CLEAR => component(wgpu::BlendFactor::Zero, wgpu::BlendFactor::Zero),
            SHADER_BLEND => wgpu::BlendState::REPLACE,
            _ => fixed_blend(key).unwrap_or(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
        };
        let p = self.ctx.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("rendrix canvas2d"),
            layout: Some(&self.layout),
            vertex: wgpu::VertexState {
                module: &self.module,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[wgpu::VertexBufferLayout { array_stride: std::mem::size_of::<Inst>() as u64, step_mode: wgpu::VertexStepMode::Instance, attributes: &ATTRS }],
            },
            fragment: Some(wgpu::FragmentState {
                module: &self.module,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState { format: wgpu::TextureFormat::Rgba8Unorm, blend: Some(blend), write_mask: wgpu::ColorWrites::ALL })],
            }),
            primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleStrip, ..Default::default() },
            depth_stencil: None,
            multisample: Default::default(),
            multiview: None,
            cache: None,
        });
        self.pipelines.insert(key, p.clone());
        p
    }

    fn buffers(&mut self, insts: u64, data: u64) -> Buffers {
        if let Some(i) = self.idle.iter().position(|b| b.insts.size() >= insts && b.data.size() >= data) {
            return self.idle.swap_remove(i);
        }
        // Nothing fits: replace an idle set rather than keep growing the pool.
        if self.idle.len() >= 4 {
            self.idle.swap_remove(0);
        }
        let d = &self.ctx.device;
        let make = |label, size: u64, usage| d.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size, usage: usage | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let insts = make("rendrix canvas2d instances", insts.next_power_of_two().max(1 << 14), wgpu::BufferUsages::VERTEX);
        let data = make("rendrix canvas2d data", data.next_power_of_two().max(1 << 12), wgpu::BufferUsages::STORAGE);
        let frame = make("rendrix canvas2d frame", 16, wgpu::BufferUsages::UNIFORM);
        let bind = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("rendrix canvas2d frame"),
            layout: &self.frame_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: frame.as_entire_binding() }, wgpu::BindGroupEntry { binding: 1, resource: data.as_entire_binding() }],
        });
        Buffers { insts, data, frame, bind }
    }

    /// Glyph placement in the atlas, rasterized through `raster` on a miss. A full atlas is
    /// replaced by a fresh page; batches already recorded keep the old one alive.
    pub fn glyph(&mut self, key: cosmic_text::CacheKey, raster: impl FnOnce() -> Option<crate::text::Raster>) -> Option<GlyphSlot> {
        if let Some(g) = self.glyphs.get(&key) {
            return Some(g.clone());
        }
        let r = raster()?;
        if r.width == 0 || r.height == 0 || r.width > ATLAS || r.height > ATLAS {
            return None;
        }
        if self.pen[0] + r.width > ATLAS {
            self.pen = [0, self.pen[1] + self.pen[2], 0];
        }
        if self.pen[1] + r.height > ATLAS {
            self.atlas = make_texture(&self.ctx.device, ATLAS, ATLAS, SAMPLED_USAGE, "rendrix canvas2d glyph atlas");
            self.atlas_tex = Tex { id: self.id(), view: self.atlas.create_view(&Default::default()) };
            self.glyphs.clear();
            self.pen = [0; 3];
        }
        let at = [self.pen[0], self.pen[1]];
        self.pen = [at[0] + r.width, at[1], self.pen[2].max(r.height)];
        write_rgba(&self.ctx.queue, &self.atlas, at, &r.rgba, r.width, r.height);
        let slot = GlyphSlot { tex: self.atlas_tex.clone(), at, w: r.width, h: r.height, left: r.left, top: r.top, is_color: r.is_color };
        self.glyphs.insert(key, slot.clone());
        Some(slot)
    }

    /// Straight-alpha image texture cached under `key`.
    pub fn image(&mut self, key: u64, w: u32, h: u32, rgba: &[u8]) -> Option<Tex> {
        self.clock += 1;
        if let Some(e) = self.images.get_mut(&key) {
            e.used = self.clock;
            return Some(e.tex.clone());
        }
        let bytes = w as u64 * h as u64 * 4;
        while self.image_bytes + bytes > IMAGE_BUDGET {
            let Some(old) = self.images.iter().min_by_key(|(_, e)| e.used).map(|(k, _)| *k) else { break };
            self.drop_image(old);
        }
        let tex = self.upload(w, h, rgba)?;
        self.image_bytes += bytes;
        self.stats.texture_bytes += bytes;
        self.images.insert(key, ImageEntry { tex: tex.clone(), bytes, used: self.clock });
        Some(tex)
    }

    /// One-off straight-alpha texture, freed with the last batch that samples it.
    pub fn upload(&mut self, w: u32, h: u32, rgba: &[u8]) -> Option<Tex> {
        let max = self.ctx.device.limits().max_texture_dimension_2d;
        if w == 0 || h == 0 || w > max || h > max || rgba.len() < w as usize * h as usize * 4 {
            return None;
        }
        let t = make_texture(&self.ctx.device, w, h, SAMPLED_USAGE, "rendrix canvas2d image");
        write_rgba(&self.ctx.queue, &t, [0, 0], rgba, w, h);
        Some(Tex { id: self.id(), view: t.create_view(&Default::default()) })
    }

    /// Image-cache key for a copy of a CPU canvas; image ids are small, so these never collide.
    pub fn snapshot_key(&mut self) -> u64 {
        1 << 63 | self.id()
    }

    /// Release a cached image (its element or URL is gone).
    pub fn drop_image(&mut self, key: u64) {
        if let Some(e) = self.images.remove(&key) {
            self.image_bytes -= e.bytes;
            self.stats.texture_bytes -= e.bytes;
        }
    }

    fn encoder(&mut self) -> wgpu::CommandEncoder {
        self.enc.take().unwrap_or_else(|| self.ctx.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("rendrix canvas2d") }))
    }

    /// Submit everything flushed so far.
    pub fn submit(&mut self) {
        if let Some(enc) = self.enc.take() {
            self.ctx.queue.submit(Some(enc.finish()));
            self.stats.submits += 1;
            self.idle.append(&mut self.busy);
        }
    }
}

fn component(src: wgpu::BlendFactor, dst: wgpu::BlendFactor) -> wgpu::BlendState {
    let c = wgpu::BlendComponent { src_factor: src, dst_factor: dst, operation: wgpu::BlendOperation::Add };
    wgpu::BlendState { color: c, alpha: c }
}

/// Modes that fixed-function blending expresses exactly on premultiplied colour.
fn fixed_blend(op: u8) -> Option<wgpu::BlendState> {
    use wgpu::BlendFactor as F;
    const fn code(op: CompositeOp) -> u8 {
        op as u8
    }
    const SOURCE_OVER: u8 = code(CompositeOp::SourceOver);
    const COPY: u8 = code(CompositeOp::Copy);
    const SOURCE_IN: u8 = code(CompositeOp::SourceIn);
    const SOURCE_OUT: u8 = code(CompositeOp::SourceOut);
    const SOURCE_ATOP: u8 = code(CompositeOp::SourceAtop);
    const DESTINATION_IN: u8 = code(CompositeOp::DestinationIn);
    const DESTINATION_OUT: u8 = code(CompositeOp::DestinationOut);
    const DESTINATION_ATOP: u8 = code(CompositeOp::DestinationAtop);
    const XOR: u8 = code(CompositeOp::Xor);
    const LIGHTER: u8 = code(CompositeOp::Lighter);
    const SCREEN: u8 = code(CompositeOp::Screen);
    const EXCLUSION: u8 = code(CompositeOp::Exclusion);
    Some(match op {
        SOURCE_OVER => component(F::One, F::OneMinusSrcAlpha),
        COPY => component(F::One, F::Zero),
        SOURCE_IN => component(F::DstAlpha, F::Zero),
        SOURCE_OUT => component(F::OneMinusDstAlpha, F::Zero),
        SOURCE_ATOP => component(F::DstAlpha, F::OneMinusSrcAlpha),
        DESTINATION_IN => component(F::Zero, F::SrcAlpha),
        DESTINATION_OUT => component(F::Zero, F::OneMinusSrcAlpha),
        DESTINATION_ATOP => component(F::OneMinusDstAlpha, F::SrcAlpha),
        XOR => component(F::OneMinusDstAlpha, F::OneMinusSrcAlpha),
        LIGHTER => component(F::One, F::One),
        SCREEN => component(F::One, F::OneMinusSrc),
        EXCLUSION => wgpu::BlendState { color: component(F::OneMinusDst, F::OneMinusSrc).color, alpha: component(F::One, F::OneMinusSrcAlpha).alpha },
        _ => return None,
    })
}

fn make_texture(d: &wgpu::Device, w: u32, h: u32, usage: wgpu::TextureUsages, label: &str) -> wgpu::Texture {
    d.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage,
        view_formats: &[],
    })
}

fn write_rgba(q: &wgpu::Queue, t: &wgpu::Texture, at: [u32; 2], rgba: &[u8], w: u32, h: u32) {
    q.write_texture(
        texel(t, at),
        &rgba[..w as usize * h as usize * 4],
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 4), rows_per_image: Some(h) },
        extent(w, h),
    );
}

fn texel(texture: &wgpu::Texture, at: [u32; 2]) -> wgpu::TexelCopyTextureInfo<'_> {
    wgpu::TexelCopyTextureInfo { texture, mip_level: 0, origin: wgpu::Origin3d { x: at[0], y: at[1], z: 0 }, aspect: wgpu::TextureAspect::All }
}

fn extent(width: u32, height: u32) -> wgpu::Extent3d {
    wgpu::Extent3d { width, height, depth_or_array_layers: 1 }
}

fn copy_rect(enc: &mut wgpu::CommandEncoder, from: &wgpu::Texture, to: &wgpu::Texture, b: [i32; 4]) {
    let at = [b[0] as u32, b[1] as u32];
    enc.copy_texture_to_texture(texel(from, at), texel(to, at), extent((b[2] - b[0]) as u32, (b[3] - b[1]) as u32));
}

enum Cmd {
    /// `snap` is the box a canvas-reading batch covers; the canvas is copied there first.
    Draw { pipe: u8, tex: Option<Tex>, start: u32, end: u32, snap: Option<[i32; 4]> },
    Put { buf: wgpu::Buffer, stride: u32, at: [u32; 2], size: [u32; 2] },
}

/// How one draw mixes with the canvas, and where it is clipped.
pub(crate) struct Mix<'a> {
    pub op: CompositeOp,
    pub clear: bool,
    pub clip: Option<&'a Rc<Region>>,
}

/// Colour source of one draw.
pub(crate) struct Ink<'a> {
    pub paint: &'a Paint,
    pub alpha: f32,
    /// Device-to-user matrix, for gradients.
    pub inv: [f32; 6],
    /// Draw this shape as a shadow: its colour and whole-pixel offset.
    pub shadow: Option<([f32; 4], [i32; 2])>,
}

impl Ink<'_> {
    fn offset(&self) -> [i32; 2] {
        self.shadow.map_or([0, 0], |(_, d)| d)
    }
}

/// Commands and texture of one accelerated canvas.
pub(crate) struct Recorder {
    gpu: Rc<RefCell<CanvasGpu>>,
    size: [u32; 2],
    texture: wgpu::Texture,
    tex: Tex,
    /// Second copy, for blend modes that read the canvas and for drawing a canvas onto itself.
    copy: Option<(wgpu::Texture, Tex)>,
    insts: Vec<Inst>,
    data: Vec<u32>,
    cmds: Vec<Cmd>,
    clip_at: Option<(Rc<Region>, u32)>,
    paint_at: Option<(Paint, [f32; 6], u32)>,
    /// Synchronous reads so far; the store moves canvases that keep reading back to the CPU.
    pub readbacks: u32,
}

impl std::fmt::Debug for Recorder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Recorder").field("size", &self.size).field("pending", &self.insts.len()).finish()
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        // Recorders never drop while the shared state is borrowed.
        if let Ok(mut g) = self.gpu.try_borrow_mut() {
            g.stats.texture_bytes -= self.bytes() * (1 + self.copy.is_some() as u64);
            g.stats.canvases -= 1;
        }
    }
}

impl Recorder {
    pub fn new(gpu: Rc<RefCell<CanvasGpu>>, w: u32, h: u32) -> Recorder {
        let mut g = gpu.borrow_mut();
        let texture = make_texture(&g.ctx.device, w, h, CANVAS_USAGE, "rendrix canvas2d");
        let tex = Tex { id: g.id(), view: texture.create_view(&Default::default()) };
        g.stats.texture_bytes += w as u64 * h as u64 * 4;
        g.stats.canvases += 1;
        drop(g);
        Recorder { gpu, size: [w, h], texture, tex, copy: None, insts: Vec::new(), data: vec![0], cmds: Vec::new(), clip_at: None, paint_at: None, readbacks: 0 }
    }

    pub fn bytes(&self) -> u64 {
        self.size[0] as u64 * self.size[1] as u64 * 4
    }

    pub fn shared(&self) -> Rc<RefCell<CanvasGpu>> {
        self.gpu.clone()
    }

    pub fn view(&self) -> &wgpu::TextureView {
        &self.tex.view
    }

    /// The canvas texture itself, for `copyExternalImageToTexture`.
    pub fn texture(&self) -> &wgpu::Texture {
        &self.texture
    }

    fn region(&mut self, r: &Region) -> u32 {
        let at = self.data.len() as u32;
        self.data.extend(r.bounds.map(|v| v as u32));
        if r.is_rect() {
            self.data.push(0);
        } else {
            let rows = at + 5;
            let spans = rows + r.rows.len() as u32;
            self.data.push(rows);
            self.data.extend(r.rows.iter().map(|i| spans + i));
            self.data.extend(r.spans.iter().map(|s| s[0] as u32 | (s[1] as u32) << 16));
        }
        at
    }

    fn clip(&mut self, clip: Option<&Rc<Region>>) -> u32 {
        let Some(c) = clip else { return 0 };
        if let Some((_, at)) = self.clip_at.as_ref().filter(|(r, _)| Rc::ptr_eq(r, c)) {
            return *at;
        }
        let at = self.region(c);
        self.clip_at = Some((c.clone(), at));
        at
    }

    fn paint(&mut self, p: &Paint, inv: [f32; 6]) -> u32 {
        let (kind, args, stops) = match p {
            Paint::Solid(_) => return 0,
            Paint::Linear(g) => (1, [g.x0, g.y0, g.x1, g.y1, 0.0, 0.0], &g.stops),
            Paint::Radial(g) => (2, [g.x0, g.y0, g.r0, g.x1, g.y1, g.r1], &g.stops),
            Paint::Conic(g) => (3, [g.x, g.y, g.start, 0.0, 0.0, 0.0], &g.stops),
        };
        if let Some((_, _, at)) = self.paint_at.as_ref().filter(|(q, m, _)| *m == inv && q == p) {
            return *at;
        }
        let at = self.data.len() as u32;
        self.data.push(kind);
        self.data.push(stops.len() as u32);
        self.data.extend(inv.iter().chain(&args).map(|v| v.to_bits()));
        for (o, c) in stops {
            self.data.extend([*o, c.r, c.g, c.b, c.a].map(f32::to_bits));
        }
        self.paint_at = Some((p.clone(), inv, at));
        at
    }

    /// Append one quad. `bounds` is its device box, for culling and blend-order checks.
    fn push(&mut self, mut i: Inst, kind: u32, mix: &Mix, tex: Option<&Tex>, bounds: [i32; 4]) {
        let mut b = [bounds[0].max(0), bounds[1].max(0), bounds[2].min(self.size[0] as i32), bounds[3].min(self.size[1] as i32)];
        if let Some(c) = mix.clip {
            let c = c.bounds; // an empty region has empty bounds
            b = [b[0].max(c[0]), b[1].max(c[1]), b[2].min(c[2]), b[3].min(c[3])];
        }
        if b[0] >= b[2] || b[1] >= b[3] {
            return;
        }
        let fixed = mix.clear || fixed_blend(mix.op as u8).is_some();
        let pipe = match (mix.clear, fixed) {
            (true, _) => CLEAR,
            (_, true) => mix.op as u8,
            _ => SHADER_BLEND,
        };
        i.m[0] |= kind | if fixed { 0 } else { (mix.op as u32) << 16 };
        i.m[2] = self.clip(mix.clip);
        let at = self.insts.len() as u32;
        self.insts.push(i);
        if let Some(Cmd::Draw { pipe: p, tex: t, end, snap, .. }) = self.cmds.last_mut() {
            let same_tex = match (&*t, tex) {
                (Some(a), Some(b)) => a.id == b.id,
                _ => true,
            };
            // A draw that reads the canvas may join a batch only while it cannot see an earlier
            // draw of that batch.
            let apart = snap.is_none_or(|s| b[0] >= s[2] || b[2] <= s[0] || b[1] >= s[3] || b[3] <= s[1]);
            if *p == pipe && same_tex && apart {
                *end = at + 1;
                if t.is_none() {
                    *t = tex.cloned();
                }
                if let Some(s) = snap {
                    *s = [s[0].min(b[0]), s[1].min(b[1]), s[2].max(b[2]), s[3].max(b[3])];
                }
                return;
            }
        }
        self.cmds.push(Cmd::Draw { pipe, tex: tex.cloned(), start: at, end: at + 1, snap: (!fixed).then_some(b) });
    }

    /// Set colour, paint and shadow placement; returns the box the quad ends up in.
    fn ink(&mut self, ink: &Ink, i: &mut Inst, b: [i32; 4]) -> [i32; 4] {
        let mut c = match ink.paint {
            Paint::Solid(c) => [c.r, c.g, c.b, c.a],
            _ => [1.0; 4],
        };
        i.m[1] = self.paint(ink.paint, ink.inv);
        let d = ink.offset();
        if let Some((s, _)) = ink.shadow {
            c = [s[0], s[1], s[2], s[3] * c[3]];
            i.src[2] = d[0] as f32;
            i.src[3] = d[1] as f32;
            i.o = [i.o[0] + d[0] as f32, i.o[1] + d[1] as f32];
            i.m[0] |= SHADOW_PAINT;
        }
        c[3] *= ink.alpha;
        i.color = unorm(c);
        [b[0] + d[0], b[1] + d[1], b[2] + d[0], b[3] + d[1]]
    }

    /// Fill a pixel region.
    pub fn fill_region(&mut self, r: &Region, ink: &Ink, mix: &Mix) {
        if r.is_empty() {
            return;
        }
        let mut i = quad_of(r.bounds);
        let kind = if r.is_rect() {
            FILL
        } else {
            i.m[3] = self.region(r);
            SHAPE
        };
        let b = self.ink(ink, &mut i, r.bounds);
        self.push(i, kind, mix, None, b);
        self.limit();
    }

    /// Fill a parallelogram, ellipse or capsule described by its quad (origin and edges).
    pub fn fill_quad(&mut self, kind: u32, quad: [[f32; 2]; 3], src: [f32; 2], ink: &Ink, mix: &Mix) {
        let mut i = Inst { o: quad[0], u: quad[1], v: quad[2], src: [src[0], src[1], 0.0, 0.0], ..Default::default() };
        let b = self.ink(ink, &mut i, quad_bounds(quad));
        self.push(i, kind, mix, None, b);
        self.limit();
    }

    /// Box-blurred shadow of a region. `within` is the box the CPU raster blurs in.
    pub fn shadow_region(&mut self, r: &Region, radius: i32, within: [i32; 4], ink: &Ink, mix: &Mix) {
        if r.is_empty() {
            return;
        }
        let region = self.region(r);
        let shape = self.data.len() as u32;
        self.data.extend(within.map(|v| v as u32));
        self.data.push(region);
        let b = [(r.bounds[0] - radius).max(within[0]), (r.bounds[1] - radius).max(within[1]), (r.bounds[2] + radius).min(within[2]), (r.bounds[3] + radius).min(within[3])];
        let mut i = quad_of(b);
        i.src[0] = radius as f32;
        i.m[3] = shape;
        let b = self.ink(ink, &mut i, b);
        self.push(i, SHADOW, mix, None, b);
        self.limit();
    }

    /// Draw `src` (a rectangle of `tex` in texels) into a device quad.
    pub fn image(&mut self, tex: &Tex, premul: bool, src: [f32; 4], quad: [[f32; 2]; 3], tint: [f32; 4], mix: &Mix) {
        let i = Inst { o: quad[0], u: quad[1], v: quad[2], src, color: unorm(tint), ..Default::default() };
        self.push(i, if premul { IMAGE_PREMUL } else { IMAGE }, mix, Some(tex), quad_bounds(quad));
        self.limit();
    }

    pub fn glyph(&mut self, g: &GlyphSlot, x: i32, y: i32, ink: &Ink, mix: &Mix) {
        let d = ink.offset();
        let b = [x + d[0], y + d[1], x + d[0] + g.w as i32, y + d[1] + g.h as i32];
        let mut i = quad_of(b);
        i.src = [g.at[0] as f32, g.at[1] as f32, g.w as f32, g.h as f32];
        let mut c = [1.0; 4];
        let mut kind = GLYPH_MASK;
        if let Some((s, _)) = ink.shadow {
            c = [s[0], s[1], s[2], s[3] * ink.paint.alpha()];
        } else if g.is_color {
            kind = GLYPH_COLOR;
        } else if let Paint::Solid(p) = ink.paint {
            c = [p.r, p.g, p.b, p.a];
        } else {
            i.m[1] = self.paint(ink.paint, ink.inv);
        }
        c[3] *= ink.alpha;
        i.color = unorm(c);
        self.push(i, kind, mix, Some(&g.tex), b);
        self.limit();
    }

    /// Replace the rectangle `at`/`size` with straight-alpha pixels taken from `from` in a
    /// `stride`-wide buffer, in draw order.
    pub fn put(&mut self, rgba: &[u8], stride: u32, from: [u32; 2], at: [u32; 2], size: [u32; 2]) {
        let row = (size[0] * 4).div_ceil(256) * 256;
        let buf = self.gpu.borrow().ctx.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rendrix putImageData"),
            size: row as u64 * size[1] as u64,
            usage: wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: true,
        });
        {
            let mut m = buf.slice(..).get_mapped_range_mut();
            for y in 0..size[1] {
                let s = ((from[1] + y) as usize * stride as usize + from[0] as usize) * 4;
                let d = y as usize * row as usize;
                let n = size[0] as usize * 4;
                for (o, p) in m[d..d + n].chunks_exact_mut(4).zip(rgba[s..s + n].chunks_exact(4)) {
                    let a = p[3] as u32;
                    for k in 0..3 {
                        o[k] = ((p[k] as u32 * a + 127) / 255) as u8;
                    }
                    o[3] = p[3];
                }
            }
        }
        buf.unmap();
        self.cmds.push(Cmd::Put { buf, stride: row, at, size });
    }

    fn limit(&mut self) {
        if self.insts.len() >= MAX_INSTS || self.data.len() >= MAX_DATA {
            self.flush();
        }
    }

    fn copy_tex(&mut self, g: &mut CanvasGpu) -> (wgpu::Texture, Tex) {
        if self.copy.is_none() {
            let t = make_texture(&g.ctx.device, self.size[0], self.size[1], SAMPLED_USAGE, "rendrix canvas2d copy");
            let tex = Tex { id: g.id(), view: t.create_view(&Default::default()) };
            g.stats.texture_bytes += self.bytes();
            self.copy = Some((t, tex));
        }
        self.copy.clone().unwrap()
    }

    /// Record all pending work into the session's open canvas encoder.
    pub fn flush(&mut self) {
        if self.cmds.is_empty() {
            return;
        }
        let shared = self.gpu.clone();
        let g = &mut *shared.borrow_mut();
        let bufs = g.buffers((self.insts.len() * std::mem::size_of::<Inst>()) as u64, (self.data.len() * 4) as u64);
        let q = &g.ctx.queue;
        if !self.insts.is_empty() {
            q.write_buffer(&bufs.insts, 0, bytemuck::cast_slice(&self.insts));
        }
        q.write_buffer(&bufs.data, 0, bytemuck::cast_slice(&self.data));
        q.write_buffer(&bufs.frame, 0, bytemuck::cast_slice(&[self.size[0] as f32, self.size[1] as f32, 0.0, 0.0]));
        g.stats.primitives += self.insts.len() as u64;
        let mut enc = g.encoder();
        let mut pass: Option<wgpu::RenderPass<'static>> = None;
        let mut bound: Option<(u64, bool)> = None;
        let mut current = None;
        for cmd in std::mem::take(&mut self.cmds) {
            match cmd {
                Cmd::Put { buf, stride, at, size } => {
                    drop(pass.take());
                    let layout = wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(stride), rows_per_image: Some(size[1]) };
                    enc.copy_buffer_to_texture(wgpu::TexelCopyBufferInfo { buffer: &buf, layout }, texel(&self.texture, at), extent(size[0], size[1]));
                }
                Cmd::Draw { pipe, tex, start, end, snap } => {
                    let mut dst = g.blank.view.clone();
                    if let Some(b) = snap {
                        drop(pass.take());
                        let (t, copy) = self.copy_tex(g);
                        copy_rect(&mut enc, &self.texture, &t, b);
                        dst = copy.view;
                    }
                    if pass.is_none() {
                        let mut p = enc
                            .begin_render_pass(&wgpu::RenderPassDescriptor {
                                label: Some("rendrix canvas2d"),
                                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                                    view: &self.tex.view,
                                    resolve_target: None,
                                    ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
                                })],
                                depth_stencil_attachment: None,
                                timestamp_writes: None,
                                occlusion_query_set: None,
                            })
                            .forget_lifetime();
                        p.set_bind_group(0, &bufs.bind, &[]);
                        p.set_vertex_buffer(0, bufs.insts.slice(..));
                        (bound, current) = (None, None);
                        g.stats.passes += 1;
                        pass = Some(p);
                    }
                    let p = pass.as_mut().unwrap();
                    if current != Some(pipe) {
                        p.set_pipeline(&g.pipeline(pipe));
                        current = Some(pipe);
                    }
                    let tex = tex.unwrap_or_else(|| g.blank.clone());
                    if bound != Some((tex.id, snap.is_some())) {
                        let bind = g.ctx.device.create_bind_group(&wgpu::BindGroupDescriptor {
                            label: Some("rendrix canvas2d textures"),
                            layout: &g.tex_layout,
                            entries: &[
                                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&tex.view) },
                                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&dst) },
                            ],
                        });
                        p.set_bind_group(1, &bind, &[]);
                        bound = Some((tex.id, snap.is_some()));
                    }
                    p.draw(0..4, start..end);
                    g.stats.draws += 1;
                }
            }
        }
        drop(pass);
        g.enc = Some(enc);
        g.busy.push(bufs);
        self.insts.clear();
        self.data.truncate(1);
        self.clip_at = None;
        self.paint_at = None;
    }

    /// This canvas as a `drawImage` source. Flush first.
    pub fn source(&self) -> Tex {
        self.tex.clone()
    }

    /// A snapshot of this canvas, for drawing it onto itself.
    pub fn self_source(&mut self) -> Tex {
        self.flush();
        let shared = self.gpu.clone();
        let g = &mut *shared.borrow_mut();
        let (t, tex) = self.copy_tex(g);
        let mut enc = g.encoder();
        copy_rect(&mut enc, &self.texture, &t, [0, 0, self.size[0] as i32, self.size[1] as i32]);
        g.enc = Some(enc);
        tex
    }

    /// Straight-alpha pixels of an in-bounds rectangle. Flushes, submits and waits for the GPU.
    pub fn read(&mut self, at: [u32; 2], size: [u32; 2]) -> Vec<u8> {
        self.flush();
        self.readbacks += 1;
        let g = &mut *self.gpu.borrow_mut();
        g.stats.readbacks += 1;
        let mut enc = g.encoder();
        let buf = copy_out(&g.ctx.device, &mut enc, &self.texture, at, size);
        g.enc = Some(enc);
        g.submit();
        // A lost device cannot be read; the pixels are gone, so they come back transparent.
        let mut out = map_rows(&g.ctx, &buf, size).unwrap_or_else(|| vec![0; (size[0] * size[1] * 4) as usize]);
        unpremultiply(&mut out);
        out
    }
}

/// Queue a copy of `size` pixels (four bytes each) into a new readable buffer.
fn copy_out(d: &wgpu::Device, enc: &mut wgpu::CommandEncoder, t: &wgpu::Texture, at: [u32; 2], size: [u32; 2]) -> wgpu::Buffer {
    let row = (size[0] * 4).div_ceil(256) * 256;
    let buf = d.create_buffer(&wgpu::BufferDescriptor {
        label: Some("rendrix canvas readback"),
        size: row as u64 * size[1] as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let layout = wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(size[1]) };
    enc.copy_texture_to_buffer(texel(t, at), wgpu::TexelCopyBufferInfo { buffer: &buf, layout }, extent(size[0], size[1]));
    buf
}

/// Wait for a submitted [`copy_out`] and return its rows tightly packed.
fn map_rows(ctx: &GpuContext, buf: &wgpu::Buffer, size: [u32; 2]) -> Option<Vec<u8>> {
    if ctx.health.lost().is_some() {
        return None;
    }
    let (tx, rx) = std::sync::mpsc::channel();
    buf.slice(..).map_async(wgpu::MapMode::Read, move |r| {
        let _ = tx.send(r.is_ok());
    });
    let _ = ctx.device.poll(wgpu::PollType::Wait);
    if rx.try_recv() != Ok(true) {
        return None;
    }
    let n = size[0] as usize * 4;
    let m = buf.slice(..).get_mapped_range();
    Some(m.chunks_exact(n.div_ceil(256) * 256).flat_map(|row| &row[..n]).copied().collect())
}

fn unpremultiply(px: &mut [u8]) {
    for p in px.chunks_exact_mut(4).filter(|p| p[3] < 255) {
        let a = p[3] as u32;
        for c in &mut p[..3] {
            *c = if a == 0 { 0 } else { ((*c as u32 * 255 + a / 2) / a).min(255) as u8 };
        }
    }
}

/// Straight-alpha RGBA of a whole 8-bit colour texture. Waits for the GPU; `None` for formats of
/// another size.
pub fn read_texture(ctx: &GpuContext, t: &wgpu::Texture, opaque: bool) -> Option<Vec<u8>> {
    let bgra = match t.format() {
        wgpu::TextureFormat::Rgba8Unorm => false,
        wgpu::TextureFormat::Bgra8Unorm => true,
        _ => return None,
    };
    let size = [t.width(), t.height()];
    let mut enc = ctx.device.create_command_encoder(&Default::default());
    let buf = copy_out(&ctx.device, &mut enc, t, [0; 2], size);
    ctx.queue.submit([enc.finish()]);
    let mut out = map_rows(ctx, &buf, size)?;
    for p in out.chunks_exact_mut(4) {
        if bgra {
            p.swap(0, 2);
        }
        if opaque {
            p[3] = 255;
        }
    }
    unpremultiply(&mut out);
    Some(out)
}

fn unorm(c: [f32; 4]) -> [u16; 4] {
    c.map(|v| (v.clamp(0.0, 1.0) * 65535.0 + 0.5) as u16)
}

fn quad_of(b: [i32; 4]) -> Inst {
    Inst { o: [b[0] as f32, b[1] as f32], u: [(b[2] - b[0]) as f32, 0.0], v: [0.0, (b[3] - b[1]) as f32], ..Default::default() }
}

fn quad_bounds([o, u, v]: [[f32; 2]; 3]) -> [i32; 4] {
    let axis = |k: usize| {
        let (lo, hi) = (o[k] + u[k].min(0.0) + v[k].min(0.0), o[k] + u[k].max(0.0) + v[k].max(0.0));
        (lo.floor() as i32, hi.ceil() as i32)
    };
    let ((x0, x1), (y0, y1)) = (axis(0), axis(1));
    [x0, y0, x1, y1]
}
