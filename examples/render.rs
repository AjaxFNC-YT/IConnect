use std::path::PathBuf;

use anyhow::{Context, Result};
use iconnect::{
    config::Settings,
    device::{Need, Phone, Step, controls::Appearance},
    media::{encode_png, hevc::split_annex_b, video::Decoder},
    session::{Orientation, Status},
    ui::{
        layout::Look,
        panel::{self, Notice, State},
        render::{Frame, Painter},
        settings,
    },
};

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1).map(PathBuf::from);
    let folder = args.next().context("where to? give a folder")?;
    std::fs::create_dir_all(&folder)?;
    let picture = args.next().map(|clip| first_picture(&std::fs::read(clip)?)).transpose()?;

    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let format = wgpu::TextureFormat::Rgba8Unorm;

    let mut choices = Settings::default();
    let phone =
        Phone { udid: String::new(), name: "Demo iPhone".into(), ios: "27.2".into(), wireless: false, screen: None };
    let upright = Orientation::Portrait;
    let states = [
        ("live", Status::Live, upright, false, 780.0),
        ("landscape", Status::Live, Orientation::LandscapeRight, false, 780.0),
        ("fullscreen", Status::Live, upright, true, 780.0),
        ("small", Status::Live, upright, false, 420.0),
        ("settings", Status::Live, upright, false, 780.0),
        ("settings-sideways", Status::Live, Orientation::LandscapeRight, false, 780.0),
        ("searching", Status::Searching, upright, false, 780.0),
        ("plug-in", Status::Need(Need::PlugIn), upright, false, 780.0),
        ("pick", Status::Need(Need::PickComputer), upright, false, 780.0),
        ("code", Status::Need(Need::TypeCode("482913".into())), upright, false, 780.0),
        ("trust", Status::Need(Need::Trust), upright, false, 780.0),
        ("developer", Status::Need(Need::DeveloperMode), upright, false, 780.0),
        ("declined", Status::Need(Need::TrustDeclined), upright, false, 780.0),
        ("download", Status::Working(Step::DownloadImage), upright, false, 420.0),
        ("retrying", Status::Retrying("the iPhone stopped answering".into()), Orientation::LandscapeLeft, false, 780.0),
    ];
    for (name, status, orientation, fullscreen, length) in states {
        let mut painter = Painter::new(device.clone(), queue.clone(), format);
        let scale = 1.5;
        let look = Look { aspect: 1179.0 / 2556.0, orientation, toolbar: true, fullscreen, scale };
        let (w, h) = if fullscreen { (1920.0, 1080.0) } else { look.window_size(length * scale) };
        let layout = look.fit((w, h));
        if let Some(picture) = &picture {
            painter.upload(picture);
        }
        let egui = egui::Context::default();
        let input = || egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(w, h) / scale)),
            viewports: [(
                egui::ViewportId::ROOT,
                egui::ViewportInfo { native_pixels_per_point: Some(scale), ..Default::default() },
            )]
            .into_iter()
            .collect(),
            ..Default::default()
        };
        let notice = Notice::new("Copied from iPhone");
        let state = State {
            status: &status,
            phone_name: Some("Demo iPhone"),
            muted: false,
            pinned: name == "small",
            fullscreen,
            notice: (name == "small").then_some(&notice),
            settings_open: name.starts_with("settings"),
            landscape: orientation.is_landscape(),
        };
        for _ in 0..2 {
            let output = egui.run_ui(input(), |ui| {
                if state.settings_open {
                    let s = layout.screen;
                    let screen = egui::Rect::from_min_size(egui::pos2(s.x, s.y) / scale, egui::vec2(s.w, s.h) / scale);
                    let info = settings::Info {
                        phone: Some(&phone),
                        appearance: Appearance { dark: Some(true), text_size: Some(3) },
                        live: true,
                    };
                    let corner = layout.screen_corner / scale;
                    settings::show(ui, screen, corner, &mut choices, &info, &mut Vec::new());
                }
                panel::show(ui, &layout, &state);
            });
            painter.update_textures(output.textures_delta);
            let panels = egui.tessellate(output.shapes, output.pixels_per_point);
            let size = [w as u32, h as u32];
            let frame = Frame {
                size,
                scale,
                layout: &layout,
                show_video: picture.is_some() && !state.settings_open,
                brightness: if status == Status::Live { 1.0 } else { 0.13 },
                opaque: fullscreen,
                panels: &panels,
            };
            let pixels = read_back(&mut painter, &frame, format)?;
            std::fs::write(
                folder.join(format!("{name}.png")),
                encode_png(size[0], size[1], png::ColorType::Rgba, &pixels)?,
            )?;
        }
        println!("{name}: {w}x{h}");
    }
    Ok(())
}

fn first_picture(clip: &[u8]) -> Result<iconnect::media::video::Picture> {
    let mut decoder = Decoder::new(true)?;
    let mut unit = Vec::new();
    for nal in split_annex_b(clip) {
        unit.extend_from_slice(&[0, 0, 0, 1]);
        unit.extend_from_slice(nal);
        if (nal[0] >> 1) & 0x3f <= 31 {
            if let Some(picture) = decoder.decode(&unit)? {
                return Ok(picture);
            }
            unit.clear();
        }
    }
    anyhow::bail!("no picture in the clip")
}

fn read_back(painter: &mut Painter, frame: &Frame<'_>, format: wgpu::TextureFormat) -> Result<Vec<u8>> {
    let [width, height] = frame.size;
    let target = painter.device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    painter.draw(&target.create_view(&Default::default()), frame);
    let stride = (width * 4).next_multiple_of(256);
    let buffer = painter.device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: (stride * height) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = painter.device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        target.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(stride), rows_per_image: None },
        },
        target.size(),
    );
    painter.queue.submit([encoder.finish()]);
    buffer.slice(..).map_async(wgpu::MapMode::Read, |_| {});
    painter.device.poll(wgpu::PollType::wait_indefinitely())?;
    let data = buffer.slice(..).get_mapped_range()?;
    Ok(data.chunks(stride as usize).flat_map(|row| &row[..(width * 4) as usize]).copied().collect())
}
