//! The wgpu renderer. One [`GpuContext`] (device and queue) is shared by
//! every window; each window has a [`Renderer`] (its surface) holding
//! [`Pipelines`] (shaders, glyph textures, instance buffers), which can also
//! draw into an offscreen texture for tests.

use std::rc::Rc;
use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use winit::window::Window;

use super::cells::{Frame, GlyphInstance, RectInstance};
use super::glyphs::{ATLAS_SIZE, GlyphKind, Upload};
use crate::theme::Rgba;

#[repr(C)]
#[derive(Pod, Zeroable, Clone, Copy)]
struct Globals {
    viewport: [f32; 2],
    _pad: [f32; 2],
}

/// A vertex buffer that grows to fit.
struct InstanceBuffer {
    buffer: wgpu::Buffer,
    capacity: u64,
    label: &'static str,
}

impl InstanceBuffer {
    fn new(device: &wgpu::Device, label: &'static str) -> InstanceBuffer {
        let capacity = 64 * 1024;
        InstanceBuffer { buffer: Self::alloc(device, label, capacity), capacity, label }
    }

    fn alloc(device: &wgpu::Device, label: &str, size: u64) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    fn write(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, bytes: &[u8]) {
        let needed = bytes.len() as u64;
        if needed > self.capacity {
            self.capacity = needed.next_power_of_two();
            self.buffer = Self::alloc(device, self.label, self.capacity);
        }
        if needed > 0 {
            queue.write_buffer(&self.buffer, 0, bytes);
        }
    }
}

/// The GPU device and queue, shared by all windows.
pub struct GpuContext {
    pub instance: wgpu::Instance,
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
}

impl GpuContext {
    /// Pick an adapter that can present to `window`, and return the context
    /// with that window's surface (a window gets only one surface).
    pub async fn new(window: Arc<Window>) -> (Rc<GpuContext>, wgpu::Surface<'static>) {
        // GL is the fallback where Vulkan isn't available (e.g. a VM); it
        // needs the display handle on Wayland.
        let mut desc = wgpu::InstanceDescriptor::new_with_display_handle(Box::new(window.clone()));
        desc.backends = wgpu::Backends::PRIMARY | wgpu::Backends::GL;
        let instance = wgpu::Instance::new(desc);
        let surface = instance.create_surface(window).expect("create surface");
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::LowPower,
                compatible_surface: Some(&surface),
                force_fallback_adapter: false,
                apply_limit_buckets: false,
            })
            .await
            .expect("no GPU adapter");
        log::info!("GPU adapter: {:?}", adapter.get_info());
        (Rc::new(Self::with_adapter(instance, adapter).await), surface)
    }

    /// A context with no window, for tests. `None` when there's no GPU.
    pub fn headless() -> Option<Rc<GpuContext>> {
        pollster::block_on(async {
            let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
            let adapter = instance
                .request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::LowPower,
                    compatible_surface: None,
                    force_fallback_adapter: false,
                    apply_limit_buckets: false,
                })
                .await
                .ok()?;
            Some(Rc::new(Self::with_adapter(instance, adapter).await))
        })
    }

    async fn with_adapter(instance: wgpu::Instance, adapter: wgpu::Adapter) -> GpuContext {
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("ridge"),
                required_limits: wgpu::Limits::downlevel_webgl2_defaults()
                    .using_resolution(adapter.limits()),
                ..wgpu::DeviceDescriptor::default()
            })
            .await
            .expect("request device");
        GpuContext { instance, adapter, device, queue }
    }
}

/// Shaders, glyph textures and instance buffers for one target format.
pub struct Pipelines {
    rect_pipeline: wgpu::RenderPipeline,
    glyph_pipeline: wgpu::RenderPipeline,
    globals: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    mask_texture: wgpu::Texture,
    colour_texture: wgpu::Texture,
    layout: wgpu::BindGroupLayout,
    preview_sampler: wgpu::Sampler,
    previews: std::collections::HashMap<u64, wgpu::BindGroup>,
    rects: InstanceBuffer,
    glyphs: InstanceBuffer,
}

impl Pipelines {
    pub fn new(ctx: &GpuContext, format: wgpu::TextureFormat) -> Pipelines {
        let device = &ctx.device;
        let shader = device.create_shader_module(wgpu::include_wgsl!("shader.wgsl"));
        let globals = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("globals"),
            size: std::mem::size_of::<Globals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let atlas_texture = |label, format| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d { width: ATLAS_SIZE, height: ATLAS_SIZE, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
        };
        let mask_texture = atlas_texture("glyph masks", wgpu::TextureFormat::R8Unorm);
        let colour_texture = atlas_texture("colour glyphs", wgpu::TextureFormat::Rgba8Unorm);
        // Glyphs sit on whole pixels, so nearest sampling keeps them crisp.
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("glyphs"),
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            ..wgpu::SamplerDescriptor::default()
        });

        let texture_entry = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("globals"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                texture_entry(1),
                texture_entry(2),
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let mask_view = mask_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let colour_view = colour_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("globals"),
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: globals.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&mask_view) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&colour_view) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::Sampler(&sampler) },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ridge"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });

        let pipeline = |label, vs, fs, attributes: &[wgpu::VertexAttribute], stride| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some(vs),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: stride,
                        step_mode: wgpu::VertexStepMode::Instance,
                        attributes,
                    })],
                },
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleStrip,
                    ..wgpu::PrimitiveState::default()
                },
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fs),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let rect_pipeline = pipeline(
            "rects",
            "rect_vs",
            "rect_fs",
            &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Float32x4, 3 => Uint32, 4 => Float32],
            std::mem::size_of::<RectInstance>() as u64,
        );
        let glyph_pipeline = pipeline(
            "glyphs",
            "glyph_vs",
            "glyph_fs",
            &wgpu::vertex_attr_array![
                0 => Float32x2, 1 => Float32x2, 2 => Float32x2, 3 => Float32x2,
                4 => Float32x4, 5 => Uint32
            ],
            std::mem::size_of::<GlyphInstance>() as u64,
        );

        Pipelines {
            rect_pipeline,
            glyph_pipeline,
            globals,
            layout,
            previews: Default::default(),
            preview_sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("inline images"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
            bind_group,
            mask_texture,
            colour_texture,
            rects: InstanceBuffer::new(device, "rect instances"),
            glyphs: InstanceBuffer::new(device, "glyph instances"),
        }
    }

    /// Copy newly rasterised glyphs into the atlas textures.
    pub fn upload(&mut self, ctx: &GpuContext, uploads: Vec<Upload>) {
        for up in uploads {
            let (texture, bytes_per_pixel) = match up.kind {
                GlyphKind::Mask => (&self.mask_texture, 1),
                GlyphKind::Colour => (&self.colour_texture, 4),
            };
            ctx.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x: up.rect.x, y: up.rect.y, z: 0 },
                    aspect: wgpu::TextureAspect::All,
                },
                &up.pixels,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(up.rect.w * bytes_per_pixel),
                    rows_per_image: Some(up.rect.h),
                },
                wgpu::Extent3d { width: up.rect.w, height: up.rect.h, depth_or_array_layers: 1 },
            );
        }
    }

    /// Reuse the colour glyph shader with a separate texture per visible
    /// image. Only upload when it first enters the viewport. Never evict
    /// text from the glyph atlas to fit a screenshot.
    fn prepare_images(&mut self, ctx: &GpuContext, layers: &[&Frame]) {
        use wgpu::util::DeviceExt;
        let rows = || layers.iter().flat_map(|layer| &layer.images);
        self.previews.retain(|id, _| rows().any(|row| row.bitmap.id == *id));
        for row in rows() {
            let bitmap = &row.bitmap;
            self.previews.entry(bitmap.id).or_insert_with(|| {
                let texture = ctx.device.create_texture_with_data(&ctx.queue, &wgpu::TextureDescriptor {
                    label: Some("inline image"),
                    size: wgpu::Extent3d { width: bitmap.width, height: bitmap.height, depth_or_array_layers: 1 },
                    mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[], texture_binding_view_dimension: None,
                }, Default::default(), &bitmap.rgba);
                let mask = self.mask_texture.create_view(&Default::default());
                let colour = texture.create_view(&Default::default());
                ctx.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("inline image"),
                    layout: &self.layout,
                    entries: &[
                        wgpu::BindGroupEntry { binding: 0, resource: self.globals.as_entire_binding() },
                        wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&mask) },
                        wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&colour) },
                        wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::Sampler(&self.preview_sampler) },
                    ],
                })
            });
        }
    }

    /// Record drawing `layers` over `clear` into `view`. Each layer draws its
    /// rects and then its glyphs, so a later layer (a dialog card) covers an
    /// earlier one's text.
    pub fn encode(
        &mut self,
        ctx: &GpuContext,
        encoder: &mut wgpu::CommandEncoder,
        view: &wgpu::TextureView,
        viewport: [f32; 2],
        layers: &[&Frame],
        clear: Rgba,
    ) {
        let globals = Globals { viewport, _pad: [0.0; 2] };
        ctx.queue.write_buffer(&self.globals, 0, bytemuck::bytes_of(&globals));
        let rects: Vec<RectInstance> = layers.iter().flat_map(|l| l.rects.iter().copied()).collect();
        self.prepare_images(ctx, layers);
        let mut glyphs: Vec<GlyphInstance> = layers.iter().flat_map(|l| l.glyphs.iter().copied()).collect();
        let mut image_at = glyphs.len() as u32;
        glyphs.extend(layers.iter().flat_map(|l| l.images.iter().map(|row| row.quad)));
        self.rects.write(&ctx.device, &ctx.queue, bytemuck::cast_slice(&rects));
        self.glyphs.write(&ctx.device, &ctx.queue, bytemuck::cast_slice(&glyphs));

        let [r, g, b, a] = clear.0;
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("frame"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color { r: r as f64, g: g as f64, b: b as f64, a: a as f64 }),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..wgpu::RenderPassDescriptor::default()
        });
        pass.set_bind_group(0, &self.bind_group, &[]);
        let (mut rect_at, mut glyph_at) = (0u32, 0u32);
        let whole = [0, 0, viewport[0] as u32, viewport[1] as u32];
        for layer in layers {
            let (nr, ng) = (layer.rects.len() as u32, layer.glyphs.len() as u32);
            let [x, y, w, h] = layer.clip.map_or(whole, |clip| scissor(clip, viewport));
            if w == 0 || h == 0 {
                // Clipped to nothing.
                rect_at += nr;
                glyph_at += ng;
                image_at += layer.images.len() as u32;
                continue;
            }
            pass.set_scissor_rect(x, y, w, h);
            if nr > 0 {
                pass.set_pipeline(&self.rect_pipeline);
                pass.set_vertex_buffer(0, self.rects.buffer.slice(..));
                pass.draw(0..4, rect_at..rect_at + nr);
            }
            if ng > 0 || !layer.images.is_empty() {
                pass.set_pipeline(&self.glyph_pipeline);
                pass.set_vertex_buffer(0, self.glyphs.buffer.slice(..));
            }
            if !layer.images.is_empty() {
                for rows in layer.images.chunk_by(|a, b| a.bitmap.id == b.bitmap.id) {
                    pass.set_bind_group(0, &self.previews[&rows[0].bitmap.id], &[]);
                    let end = image_at + rows.len() as u32;
                    pass.draw(0..4, image_at..end);
                    image_at = end;
                }
                pass.set_bind_group(0, &self.bind_group, &[]);
            }
            if ng > 0 {
                pass.draw(0..4, glyph_at..glyph_at + ng);
            }
            rect_at += nr;
            glyph_at += ng;
        }
    }
}

/// A layer's `clip` (x, y, w, h, physical px) as the scissor rect for a
/// target of `size`: out to every pixel it touches, never outside the target.
pub fn scissor(clip: [f32; 4], size: [f32; 2]) -> [u32; 4] {
    let [x, y, w, h] = clip;
    let (x0, y0) = (x.floor().clamp(0.0, size[0]), y.floor().clamp(0.0, size[1]));
    let (x1, y1) = ((x + w.max(0.0)).ceil().clamp(x0, size[0]), (y + h.max(0.0)).ceil().clamp(y0, size[1]));
    [x0 as u32, y0 as u32, (x1 - x0) as u32, (y1 - y0) as u32]
}

/// The texture format [`Pipelines::render_offscreen`] draws in.
pub const OFFSCREEN_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

impl Pipelines {
    /// Upload `uploads`, draw `layers` into a `size` texture (which must be
    /// [`OFFSCREEN_FORMAT`]) and read it back as tightly packed RGBA rows.
    /// For tests and snapshots; `None` if the GPU fails to map the buffer.
    pub fn render_offscreen(
        &mut self,
        ctx: &GpuContext,
        size: [u32; 2],
        layers: &[&Frame],
        uploads: Vec<Upload>,
        clear: Rgba,
    ) -> Option<Vec<u8>> {
        let [w, h] = size;
        let extent = wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 };
        self.upload(ctx, uploads);
        let target = ctx.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("offscreen"),
            size: extent,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: OFFSCREEN_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = target.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = ctx.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("offscreen") });
        self.encode(ctx, &mut encoder, &view, [w as f32, h as f32], layers, clear);
        // Buffer rows must be a multiple of 256 bytes; strip the padding after.
        let row = w * 4;
        let padded = row.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let readback = ctx.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("offscreen readback"),
            size: (padded * h) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            target.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(padded), rows_per_image: Some(h) },
            },
            extent,
        );
        ctx.queue.submit([encoder.finish()]);
        readback.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        ctx.device.poll(wgpu::PollType::wait_indefinitely()).ok()?;
        let data = readback.slice(..).get_mapped_range().ok()?;
        Some(data.chunks(padded as usize).flat_map(|r| r[..row as usize].iter().copied()).collect())
    }
}

/// One window's surface and pipelines.
pub struct Renderer {
    ctx: Rc<GpuContext>,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    pipelines: Pipelines,
}

impl Renderer {
    /// A renderer for another window on an existing context.
    pub fn new(ctx: Rc<GpuContext>, window: Arc<Window>) -> Renderer {
        let size = window.inner_size();
        let surface = ctx.instance.create_surface(window).expect("create surface");
        Self::with_surface(ctx, surface, size.width, size.height)
    }

    /// A renderer for the surface [`GpuContext::new`] returned.
    pub fn with_surface(ctx: Rc<GpuContext>, surface: wgpu::Surface<'static>, width: u32, height: u32) -> Renderer {
        let caps = surface.get_capabilities(&ctx.adapter);
        // Non-sRGB on purpose: colours are sRGB values blended as such.
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| f.remove_srgb_suffix() == *f)
            .unwrap_or(caps.formats[0]);
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: width.max(1),
            height: height.max(1),
            present_mode: wgpu::PresentMode::Fifo,
            desired_maximum_frame_latency: 2,
            alpha_mode: caps.alpha_modes[0],
            view_formats: vec![],
            color_space: wgpu::SurfaceColorSpace::Srgb,
        };
        surface.configure(&ctx.device, &config);
        let pipelines = Pipelines::new(&ctx, format);
        Renderer { ctx, surface, config, pipelines }
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        self.config.width = width.max(1);
        self.config.height = height.max(1);
        self.surface.configure(&self.ctx.device, &self.config);
    }

    /// Upload new glyphs, draw `layers` over `clear`, and present. Returns
    /// whether a frame was presented.
    pub fn render(&mut self, layers: &[&Frame], uploads: Vec<Upload>, clear: Rgba) -> bool {
        self.pipelines.upload(&self.ctx, uploads);
        let surface_texture = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t) | wgpu::CurrentSurfaceTexture::Suboptimal(t) => t,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                self.surface.configure(&self.ctx.device, &self.config);
                return false;
            },
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => return false,
            other => {
                log::warn!("surface texture unavailable: {other:?}");
                return false;
            },
        };
        let view = surface_texture.texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder =
            self.ctx.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("frame") });
        let viewport = [self.config.width as f32, self.config.height as f32];
        self.pipelines.encode(&self.ctx, &mut encoder, &view, viewport, layers, clear);
        self.ctx.queue.submit([encoder.finish()]);
        self.ctx.queue.present(surface_texture);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::cells::RectShape;

    const W: u32 = 64;
    const H: u32 = 32;

    /// Draw `rects` into a W×H RGBA texture and read it back.
    fn draw_offscreen(rects: Vec<RectInstance>, clear: Rgba) -> Option<Vec<[u8; 4]>> {
        draw_frames(&[&Frame { rects, ..Frame::default() }], clear, W, H)
    }

    fn draw_layers(a: Vec<RectInstance>, b: Vec<RectInstance>) -> Option<Vec<[u8; 4]>> {
        let (fa, fb) = (Frame { rects: a, ..Frame::default() }, Frame { rects: b, ..Frame::default() });
        draw_frames(&[&fa, &fb], BLACK, W, H)
    }

    fn draw_frames(layers: &[&Frame], clear: Rgba, w: u32, h: u32) -> Option<Vec<[u8; 4]>> {
        let ctx = GpuContext::headless()?;
        let mut pipelines = Pipelines::new(&ctx, OFFSCREEN_FORMAT);
        let bytes = pipelines.render_offscreen(&ctx, [w, h], layers, Vec::new(), clear).expect("offscreen render");
        assert_eq!(bytes.len(), (w * h * 4) as usize);
        Some(bytes.chunks(4).map(|p| [p[0], p[1], p[2], p[3]]).collect())
    }

    #[test]
    fn inline_image_respects_alpha_clipping_and_overlays() {
        use crate::images::Bitmap;
        use crate::render::cells::ImageRow;
        let bitmap = Arc::new(Bitmap {
            id: 1, width: 1, height: 2,
            rgba: vec![255, 0, 0, 255, 0, 255, 0, 0],
        });
        let images = (0..2).map(|i| ImageRow {
            bitmap: bitmap.clone(),
            quad: GlyphInstance {
                pos: [0., 16. * i as f32], size: [64., 16.],
                uv_pos: [0., 0.5 * i as f32], uv_size: [1., 0.5],
                colour: [1.; 4], kind: 1, _pad: [0; 3],
            },
        }).collect();
        let preview = Frame { images, clip: Some([0., 0., 48., 32.]), ..Frame::default() };
        let mut dialog = shaped(RectShape::Plain, 0.);
        dialog.size = [8., 32.];
        let overlay = Frame { rects: vec![dialog], ..Frame::default() };
        let Some(img) = draw_frames(&[&preview, &overlay], BLACK, W, H) else { return };
        let at = |x: usize, y: usize| img[y * W as usize + x];
        assert_eq!(at(4, 3), [255; 4], "dialog covers the image");
        assert_eq!(at(12, 3), [255, 0, 0, 255]);
        assert_eq!(at(12, 29), [0, 0, 0, 255], "transparent pixels");
        assert_eq!(at(52, 3), [0, 0, 0, 255], "outside the pane");
    }

    #[test]
    fn offscreen_handles_widths_that_need_row_padding() {
        // 70 px × 4 bytes = 280, not a multiple of wgpu's 256-byte rows.
        let (w, h) = (70, 3);
        let mut right = shaped(RectShape::Plain, 0.0);
        right.pos = [60.0, 0.0];
        right.size = [10.0, 3.0];
        let Some(img) = draw_frames(&[&Frame { rects: vec![right], ..Frame::default() }], BLACK, w, h) else {
            return;
        };
        let at = |x: u32, y: u32| img[(y * w + x) as usize][0];
        assert_eq!((at(59, 2), at(60, 2), at(69, 2)), (0, 255, 255));
        assert_eq!((at(0, 1), at(65, 1)), (0, 255), "rows don't drift");
    }

    fn shaped(shape: RectShape, radius: f32) -> RectInstance {
        RectInstance {
            pos: [0.0, 0.0],
            size: [W as f32, H as f32],
            colour: [1.0, 1.0, 1.0, 1.0],
            shape: shape as u32,
            radius,
            _pad: [0; 2],
        }
    }

    const BLACK: Rgba = Rgba([0.0, 0.0, 0.0, 1.0]);

    fn px(img: &[[u8; 4]], x: u32, y: u32) -> u8 {
        img[(y * W + x) as usize][0]
    }

    #[test]
    fn rounded_top_corner_is_transparent() {
        let Some(img) = draw_offscreen(vec![shaped(RectShape::RoundedTop, 10.0)], BLACK) else {
            eprintln!("note: no GPU adapter; skipping");
            return;
        };
        assert_eq!(px(&img, 0, 0), 0, "top-left corner shows the clear colour");
        assert_eq!(px(&img, W - 1, 0), 0, "top-right corner too");
        assert_eq!(px(&img, W / 2, H / 2), 255, "centre is filled");
        assert_eq!(px(&img, 0, H - 1), 255, "bottom corners stay square");
    }

    #[test]
    fn tab_glow_stays_in_the_tab_and_fades_before_the_terminal() {
        let glow = shaped(RectShape::TabGlow, 10.0);
        let Some(img) = draw_offscreen(vec![glow], BLACK) else { return };
        assert_eq!(px(&img, 0, 0), 0);
        assert_eq!(px(&img, W - 1, 0), 0);
        for x in [W / 4, 3 * W / 4] {
            let mid = px(&img, x, H / 2);
            assert!(px(&img, x, 2) > mid && mid > 0);
            assert_eq!(px(&img, x, H - 1), 0);
        }
    }

    #[test]
    fn flare_is_filled_outside_its_quarter_circle() {
        let mut flare = shaped(RectShape::FlareLeft, 16.0);
        flare.size = [16.0, 16.0];
        let Some(img) = draw_offscreen(vec![flare], BLACK) else { return };
        assert_eq!(px(&img, 1, 1), 0, "inside the circle: empty");
        assert_eq!(px(&img, 15, 15), 255, "far corner: filled");
    }

    #[test]
    fn layers_draw_in_order() {
        // A white rect in layer 0, a black one over it in layer 1.
        let Some(ctx) = GpuContext::headless() else { return };
        drop(ctx);
        let mut white = shaped(RectShape::Plain, 0.0);
        white.size = [W as f32, H as f32];
        let mut black = white;
        black.colour = [0.0, 0.0, 0.0, 1.0];
        let img = draw_layers(vec![white], vec![black]).unwrap();
        assert_eq!(px(&img, 5, 5), 0);
    }

    #[test]
    fn a_clipped_layer_draws_only_inside_its_clip() {
        // Whole pixels, out to every pixel the clip touches, never outside the target.
        assert_eq!(scissor([10.4, 5.6, 20.0, 10.0], [64.0, 32.0]), [10, 5, 21, 11]);
        assert_eq!(scissor([-5.0, -5.0, 100.0, 100.0], [64.0, 32.0]), [0, 0, 64, 32]);
        assert_eq!(scissor([70.0, 0.0, 10.0, 10.0], [64.0, 32.0])[2], 0, "nothing of it inside");
        assert_eq!(scissor([0.0, 10.0, 10.0, -4.0], [64.0, 32.0])[3], 0);
        // A rect over the whole target, in a layer clipped to its left half,
        // over a layer that is not clipped.
        let Some(ctx) = GpuContext::headless() else { return };
        drop(ctx);
        let white = shaped(RectShape::Plain, 0.0);
        let clipped = Frame { rects: vec![white], clip: Some([0.0, 0.0, W as f32 / 2.0, H as f32]), ..Frame::default() };
        let mut grey = white;
        grey.size = [W as f32, 4.0];
        grey.colour = [0.5, 0.5, 0.5, 1.0];
        let under = Frame { rects: vec![grey], ..Frame::default() };
        let img = draw_frames(&[&under, &clipped], BLACK, W, H).unwrap();
        assert_eq!((px(&img, 1, 10), px(&img, W / 2 - 1, 10)), (255, 255), "inside the clip");
        assert_eq!((px(&img, W / 2, 10), px(&img, W - 1, 10)), (0, 0), "outside it");
        assert!(px(&img, W - 1, 1) > 0 && px(&img, W - 1, 1) < 255, "a layer without a clip draws everywhere");
    }
}
