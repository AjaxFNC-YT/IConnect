use std::{ffi::CStr, ptr};

use anyhow::{Context as _, Result, bail};
use ffmpeg_sys_next::*;

use super::av;

#[cfg(target_os = "linux")]
const HARDWARE: &[AVHWDeviceType] = &[
    AVHWDeviceType::AV_HWDEVICE_TYPE_VAAPI,
    AVHWDeviceType::AV_HWDEVICE_TYPE_CUDA,
    AVHWDeviceType::AV_HWDEVICE_TYPE_VULKAN,
];
#[cfg(windows)]
const HARDWARE: &[AVHWDeviceType] = &[AVHWDeviceType::AV_HWDEVICE_TYPE_D3D11VA, AVHWDeviceType::AV_HWDEVICE_TYPE_CUDA];
#[cfg(not(any(target_os = "linux", windows)))]
const HARDWARE: &[AVHWDeviceType] = &[];

struct RawFrame(*mut AVFrame);

unsafe impl Send for RawFrame {}
unsafe impl Sync for RawFrame {}

impl RawFrame {
    fn new() -> Self {
        let frame = unsafe { av_frame_alloc() };
        assert!(!frame.is_null(), "out of memory");
        Self(frame)
    }
}

impl Drop for RawFrame {
    fn drop(&mut self) {
        unsafe { av_frame_free(&mut self.0) }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    Nv12,
    Yuv420,
}

pub struct Picture {
    frame: RawFrame,
    pub width: u32,
    pub height: u32,
    pub layout: Layout,
    pub full_range: bool,
}

pub struct Plane<'a> {
    pub data: &'a [u8],
    pub stride: usize,
    pub width: usize,
    pub height: usize,
}

impl Picture {
    fn new(frame: RawFrame) -> Result<Self> {
        let f = unsafe { &*frame.0 };
        let layout = match f.format {
            x if x == AVPixelFormat::AV_PIX_FMT_NV12 as i32 => Layout::Nv12,
            x if x == AVPixelFormat::AV_PIX_FMT_YUV420P as i32 || x == AVPixelFormat::AV_PIX_FMT_YUVJ420P as i32 => {
                Layout::Yuv420
            }
            other => bail!("the decoder produced an unexpected pixel format ({other})"),
        };
        let (width, height) = (f.width as u32, f.height as u32);
        if width == 0 || height == 0 || f.linesize[0] <= 0 {
            bail!("the decoder produced an empty picture");
        }
        let full_range = f.color_range == AVColorRange::AVCOL_RANGE_JPEG;
        Ok(Self { frame, width, height, layout, full_range })
    }

    pub fn crop(&mut self, screen: (u32, u32)) {
        const MOST_PADDING: u32 = 32;
        let (short, long) = (screen.0.min(screen.1), screen.0.max(screen.1));
        let (w, h) = if self.width > self.height { (long, short) } else { (short, long) };
        let padding = |have: u32, want: u32| want > 0 && (want..want + MOST_PADDING).contains(&have);
        if padding(self.width, w) && padding(self.height, h) {
            (self.width, self.height) = (w, h);
        }
    }

    pub fn planes(&self) -> Vec<Plane<'_>> {
        unsafe {
            let f = &*self.frame.0;
            let (w, h) = (self.width as usize, self.height as usize);
            let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
            let plane = |i: usize, bytes: usize, width: usize, height: usize| {
                let stride = f.linesize[i] as usize;
                let data = std::slice::from_raw_parts(f.data[i], stride * (height - 1) + bytes);
                Plane { data, stride, width, height }
            };
            match self.layout {
                Layout::Nv12 => vec![plane(0, w, w, h), plane(1, cw * 2, cw, ch)],
                Layout::Yuv420 => vec![plane(0, w, w, h), plane(1, cw, cw, ch), plane(2, cw, cw, ch)],
            }
        }
    }

    pub fn to_rgb(&self) -> Vec<u8> {
        let planes = self.planes();
        let (y0, ys, cs) = if self.full_range { (0.0, 1.0, 1.0) } else { (16.0, 255.0 / 219.0, 255.0 / 224.0) };
        let mut out = Vec::with_capacity((self.width * self.height * 3) as usize);
        for row in 0..self.height as usize {
            for col in 0..self.width as usize {
                let luma = planes[0].data[row * planes[0].stride + col] as f32;
                let at = (row / 2) * planes[1].stride;
                let (cb, cr) = match self.layout {
                    Layout::Nv12 => (planes[1].data[at + col / 2 * 2], planes[1].data[at + col / 2 * 2 + 1]),
                    Layout::Yuv420 => {
                        (planes[1].data[at + col / 2], planes[2].data[(row / 2) * planes[2].stride + col / 2])
                    }
                };
                let y = (luma - y0) * ys;
                let (cb, cr) = ((cb as f32 - 128.0) * cs, (cr as f32 - 128.0) * cs);
                for v in [y + 1.5748 * cr, y - 0.1873 * cb - 0.4681 * cr, y + 1.8556 * cb] {
                    out.push(v.round().clamp(0.0, 255.0) as u8);
                }
            }
        }
        out
    }
}

pub struct Decoder {
    ctx: *mut AVCodecContext,
    packet: *mut AVPacket,
    hardware: Option<AVPixelFormat>,
    pub name: String,
}

unsafe impl Send for Decoder {}

unsafe extern "C" fn pick_format(ctx: *mut AVCodecContext, formats: *const AVPixelFormat) -> AVPixelFormat {
    unsafe {
        let wanted = (*ctx).opaque as usize as i32;
        let mut p = formats;
        while *p != AVPixelFormat::AV_PIX_FMT_NONE {
            if *p as i32 == wanted {
                return *p;
            }
            p = p.add(1);
        }
        avcodec_default_get_format(ctx, formats)
    }
}

impl Decoder {
    pub fn new(software: bool) -> Result<Self> {
        if !software {
            for &kind in HARDWARE {
                match Self::open(Some(kind)) {
                    Ok(decoder) => return Ok(decoder),
                    Err(e) => tracing::debug!("{kind:?} decoding unavailable: {e:#}"),
                }
            }
            tracing::warn!("no GPU video decoder found; decoding on the CPU");
        }
        Self::open(None)
    }

    pub fn is_hardware(&self) -> bool {
        self.hardware.is_some()
    }

    fn open(kind: Option<AVHWDeviceType>) -> Result<Self> {
        unsafe {
            let codec = avcodec_find_decoder(AVCodecID::AV_CODEC_ID_HEVC);
            if codec.is_null() {
                bail!("this FFmpeg has no HEVC decoder");
            }
            let mut this = Self {
                ctx: avcodec_alloc_context3(codec),
                packet: av_packet_alloc(),
                hardware: None,
                name: "software".into(),
            };
            if this.ctx.is_null() || this.packet.is_null() {
                bail!("out of memory");
            }
            let ctx = &mut *this.ctx;
            ctx.flags |= AV_CODEC_FLAG_LOW_DELAY as i32;
            if let Some(kind) = kind {
                let format = Self::hardware_format(codec, kind).context("not built into FFmpeg")?;
                av(av_hwdevice_ctx_create(&mut ctx.hw_device_ctx, kind, ptr::null(), ptr::null_mut(), 0))?;
                ctx.opaque = format as i32 as usize as *mut _;
                ctx.get_format = Some(pick_format);
                ctx.thread_count = 1;
                this.hardware = Some(format);
                this.name = CStr::from_ptr(av_hwdevice_get_type_name(kind)).to_string_lossy().into_owned();
            } else {
                ctx.thread_type = FF_THREAD_SLICE;
                ctx.thread_count = std::thread::available_parallelism().map_or(4, |n| n.get().min(8)) as i32;
            }
            av(avcodec_open2(this.ctx, codec, ptr::null_mut()))?;
            Ok(this)
        }
    }

    unsafe fn hardware_format(codec: *const AVCodec, kind: AVHWDeviceType) -> Option<AVPixelFormat> {
        unsafe {
            (0..).map(|i| avcodec_get_hw_config(codec, i)).take_while(|c| !c.is_null()).find_map(|c| {
                let usable = (*c).methods & AV_CODEC_HW_CONFIG_METHOD_HW_DEVICE_CTX as i32 != 0;
                (usable && (*c).device_type == kind).then_some((*c).pix_fmt)
            })
        }
    }

    pub fn decode(&mut self, data: &[u8]) -> Result<Option<Picture>> {
        unsafe {
            av(av_new_packet(self.packet, data.len() as i32))?;
            ptr::copy_nonoverlapping(data.as_ptr(), (*self.packet).data, data.len());
            let sent = avcodec_send_packet(self.ctx, self.packet);
            av_packet_unref(self.packet);
            av(sent).context("decoding")?;

            let mut newest = None;
            loop {
                let frame = RawFrame::new();
                match avcodec_receive_frame(self.ctx, frame.0) {
                    0 => newest = Some(frame),
                    e if e == AVERROR(EAGAIN) || e == AVERROR_EOF => break,
                    e => {
                        av(e).context("decoding")?;
                    }
                }
            }
            let Some(frame) = newest else { return Ok(None) };
            if (*frame.0).decode_error_flags != 0 || (*frame.0).flags & AV_FRAME_FLAG_CORRUPT != 0 {
                bail!("the picture is damaged");
            }
            if self.hardware.is_some_and(|f| f as i32 == (*frame.0).format) {
                let copy = RawFrame::new();
                av(av_hwframe_transfer_data(copy.0, frame.0, 0)).context("reading back from the GPU")?;
                (*copy.0).color_range = (*frame.0).color_range;
                return Picture::new(copy).map(Some);
            }
            Picture::new(frame).map(Some)
        }
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        unsafe {
            av_packet_free(&mut self.packet);
            avcodec_free_context(&mut self.ctx);
        }
    }
}
