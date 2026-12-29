use std::time::Duration;

use anyhow::{Context, Result};
use egui_wgpu::{Renderer, RendererOptions, ScreenDescriptor};

use super::layout::{Layout, Rect};
use crate::media::video::{Layout as Planes, Picture};

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Scene {
    body: [f32; 4],
    screen: [f32; 4],
    corners: [f32; 2],
    video: [f32; 2],
    turns: u32,
    format: u32,
    full_range: u32,
    samples: u32,
    brightness: f32,
    scale: f32,
    backdrop: f32,
    unused: f32,
}

struct Video {
    textures: Vec<wgpu::Texture>,
    bind_group: wgpu::BindGroup,
    planes: Planes,
    width: u32,
    height: u32,
    full_range: bool,
}

pub struct Frame<'a> {
    pub size: [u32; 2],
    pub scale: f32,
    pub layout: &'a Layout,
    pub show_video: bool,
    pub brightness: f32,
    pub opaque: bool,
    pub panels: &'a [egui::ClippedPrimitive],
}

pub struct Painter {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    scene: wgpu::Buffer,
    blank: wgpu::BindGroup,
    video: Option<Video>,
    panels: Renderer,
}

impl Painter {
    pub fn new(device: wgpu::Device, queue: wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::include_wgsl!("phone.wgsl"));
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
            label: Some("phone"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                texture_entry(1),
                texture_entry(2),
                texture_entry(3),
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("phone"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("phone"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vertex"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fragment"),
                compilation_options: Default::default(),
                targets: &[Some(format.into())],
            }),
            multiview_mask: None,
            cache: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let scene = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("scene"),
            size: size_of::<Scene>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let empty = plane_texture(&device, 1, 1, wgpu::TextureFormat::R8Unorm);
        let blank = bind(&device, &layout, &scene, &sampler, &[&empty, &empty, &empty]);
        let panels = Renderer::new(&device, format, RendererOptions::default());
        Self { device, queue, pipeline, layout, sampler, scene, blank, video: None, panels }
    }

    pub fn upload(&mut self, picture: &Picture) {
        let fits = |v: &Video| (v.width, v.height, v.planes) == (picture.width, picture.height, picture.layout);
        let planes = picture.planes();
        if !self.video.as_ref().is_some_and(fits) {
            let formats: &[wgpu::TextureFormat] = match picture.layout {
                Planes::Nv12 => &[wgpu::TextureFormat::R8Unorm, wgpu::TextureFormat::Rg8Unorm],
                Planes::Yuv420 => &[wgpu::TextureFormat::R8Unorm; 3],
            };
            let textures: Vec<_> = planes
                .iter()
                .zip(formats)
                .map(|(p, format)| plane_texture(&self.device, p.width as u32, p.height as u32, *format))
                .collect();
            let views = [&textures[0], &textures[1], textures.get(2).unwrap_or(&textures[0])];
            let bind_group = bind(&self.device, &self.layout, &self.scene, &self.sampler, &views);
            self.video = Some(Video {
                textures,
                bind_group,
                planes: picture.layout,
                width: picture.width,
                height: picture.height,
                full_range: picture.full_range,
            });
        }
        let Some(video) = &mut self.video else { return };
        video.full_range = picture.full_range;
        for (texture, plane) in video.textures.iter().zip(&planes) {
            self.queue.write_texture(
                texture.as_image_copy(),
                plane.data,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(plane.stride as u32),
                    rows_per_image: None,
                },
                texture.size(),
            );
        }
    }

    pub fn update_textures(&mut self, mut delta: egui::TexturesDelta) {
        for (id, changes) in &delta.set {
            for change in changes {
                self.panels.update_texture(&self.device, &self.queue, *id, change);
            }
        }
        for id in &delta.free {
            self.panels.free_texture(id);
        }
        delta.clear();
    }

    pub fn draw(&mut self, target: &wgpu::TextureView, frame: &Frame<'_>) {
        let video = self.video.as_ref().filter(|_| frame.show_video);
        let layout = frame.layout;
        let box_of = |r: Rect| [r.x + r.w / 2.0, r.y + r.h / 2.0, r.w / 2.0, r.h / 2.0];
        let shrink = video.map_or(1.0, |v| v.width.max(v.height) as f32 / layout.screen.w.max(layout.screen.h));
        let scene = Scene {
            body: box_of(layout.body),
            screen: box_of(layout.screen),
            corners: [layout.body_corner, layout.screen_corner],
            video: video.map_or([1.0; 2], |v| [v.width as f32, v.height as f32]),
            turns: if video.is_some_and(|v| v.width > v.height) { 0 } else { layout.turns },
            format: video.map_or(0, |v| if v.planes == Planes::Nv12 { 1 } else { 2 }),
            full_range: video.is_some_and(|v| v.full_range) as u32,
            samples: (shrink.ceil() as u32).clamp(1, 4),
            brightness: frame.brightness,
            scale: frame.scale,
            backdrop: frame.opaque as u32 as f32,
            unused: 0.0,
        };
        self.queue.write_buffer(&self.scene, 0, bytemuck::bytes_of(&scene));

        let screen = ScreenDescriptor { size_in_pixels: frame.size, pixels_per_point: frame.scale };
        let mut encoder = self.device.create_command_encoder(&Default::default());
        let extra = self.panels.update_buffers(&self.device, &self.queue, &mut encoder, frame.panels, &screen);
        {
            let mut pass = encoder
                .begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("window"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: target,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    ..Default::default()
                })
                .forget_lifetime();
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, video.map_or(&self.blank, |v| &v.bind_group), &[]);
            pass.draw(0..3, 0..1);
            self.panels.render(&mut pass, frame.panels, &screen);
        }
        self.queue.submit(extra.into_iter().chain([encoder.finish()]));
    }
}

fn plane_texture(device: &wgpu::Device, width: u32, height: u32, format: wgpu::TextureFormat) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("video"),
        size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    })
}

fn bind(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    scene: &wgpu::Buffer,
    sampler: &wgpu::Sampler,
    planes: &[&wgpu::Texture; 3],
) -> wgpu::BindGroup {
    let views = planes.map(|p| p.create_view(&Default::default()));
    let mut entries = vec![
        wgpu::BindGroupEntry { binding: 0, resource: scene.as_entire_binding() },
        wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::Sampler(sampler) },
    ];
    for (i, view) in views.iter().enumerate() {
        entries
            .push(wgpu::BindGroupEntry { binding: i as u32 + 1, resource: wgpu::BindingResource::TextureView(view) });
    }
    device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("video"), layout, entries: &entries })
}

pub struct Surface {
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    pub painter: Painter,
    pub see_through: bool,
}

impl Surface {
    pub fn new(window: std::sync::Arc<winit::window::Window>, plain: bool) -> Result<Self> {
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        if cfg!(windows) && !plain {
            descriptor.backends = wgpu::Backends::DX12;
            descriptor.backend_options.dx12.presentation_system = wgpu::Dx12SwapchainKind::DxgiFromVisual;
        }
        let descriptor = descriptor.with_env();
        let instance = wgpu::Instance::new(descriptor);
        let size = window.inner_size();
        let surface = instance.create_surface(window).context("creating the drawing surface")?;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::None,
            compatible_surface: Some(&surface),
            ..Default::default()
        }))
        .context("no usable graphics card or driver found")?;
        tracing::info!("drawing with {} ({})", adapter.get_info().name, adapter.get_info().backend);
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_limits: wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits()),
            ..Default::default()
        }))?;

        let offered = surface.get_capabilities(&adapter);
        let format = *offered
            .formats
            .iter()
            .find(|f| matches!(f, wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Rgba8Unorm))
            .or(offered.formats.first())
            .context("the graphics driver can't draw to this window")?;
        use wgpu::{CompositeAlphaMode as Alpha, PresentMode as Present};
        let wanted: &[Alpha] =
            if plain { &[Alpha::Opaque] } else { &[Alpha::PreMultiplied, Alpha::Inherit, Alpha::Opaque] };
        let alpha_mode = *wanted.iter().find(|m| offered.alpha_modes.contains(m)).unwrap_or(&Alpha::Auto);
        let present_mode =
            if offered.present_modes.contains(&Present::Mailbox) { Present::Mailbox } else { Present::AutoVsync };
        let mut config = surface
            .get_default_config(&adapter, size.width.max(1), size.height.max(1))
            .context("the graphics driver can't draw to this window")?;
        config.format = format;
        config.alpha_mode = alpha_mode;
        config.present_mode = present_mode;
        config.desired_maximum_frame_latency = 1;
        let errors = device.push_error_scope(wgpu::ErrorFilter::Validation);
        surface.configure(&device, &config);
        if let Some(error) = pollster::block_on(errors.pop()) {
            anyhow::bail!("the graphics driver refused to draw to this window: {error}");
        }
        tracing::info!("window: {}x{}, {alpha_mode:?}, {present_mode:?}, {format:?}", config.width, config.height);
        let see_through = matches!(alpha_mode, Alpha::PreMultiplied | Alpha::Inherit);
        Ok(Self { surface, config, painter: Painter::new(device, queue, format), see_through })
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        let most = self.painter.device.limits().max_texture_dimension_2d;
        let (width, height) = (width.clamp(1, most), height.clamp(1, most));
        if (width, height) != (self.config.width, self.config.height) {
            (self.config.width, self.config.height) = (width, height);
            self.surface.configure(&self.painter.device, &self.config);
        }
    }

    pub fn draw(&mut self, frame: &Frame<'_>, before_present: impl FnOnce()) -> Option<Duration> {
        use wgpu::CurrentSurfaceTexture as Current;
        let (texture, suboptimal) = match self.surface.get_current_texture() {
            Current::Success(texture) => (texture, false),
            Current::Suboptimal(texture) => (texture, true),
            Current::Outdated | Current::Lost => {
                self.surface.configure(&self.painter.device, &self.config);
                return Some(Duration::ZERO);
            }
            Current::Timeout | Current::Occluded | Current::Validation => return Some(Duration::from_millis(100)),
        };
        self.painter.draw(&texture.texture.create_view(&Default::default()), frame);
        before_present();
        self.painter.queue.present(texture);
        if suboptimal {
            self.surface.configure(&self.painter.device, &self.config);
        }
        None
    }
}
