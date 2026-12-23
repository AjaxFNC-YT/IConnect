use std::{collections::VecDeque, ptr, sync::Arc};

use anyhow::{Context as _, Result, bail};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use ffmpeg_sys_next::*;
use parking_lot::Mutex;

use super::av;

pub const SAMPLE_RATE: u32 = 48_000;

const STREAM_CONFIG: [u8; 4] = [0xf8, 0xe6, 0x50, 0x00];

pub struct AudioDecoder {
    ctx: *mut AVCodecContext,
    packet: *mut AVPacket,
    frame: *mut AVFrame,
}

unsafe impl Send for AudioDecoder {}

impl AudioDecoder {
    pub fn new() -> Result<Self> {
        unsafe {
            let codec = avcodec_find_decoder(AVCodecID::AV_CODEC_ID_AAC);
            if codec.is_null() {
                bail!("this FFmpeg has no AAC decoder");
            }
            let this = Self { ctx: avcodec_alloc_context3(codec), packet: av_packet_alloc(), frame: av_frame_alloc() };
            if this.ctx.is_null() || this.packet.is_null() || this.frame.is_null() {
                bail!("out of memory");
            }
            let ctx = &mut *this.ctx;
            ctx.extradata = av_mallocz(STREAM_CONFIG.len() + AV_INPUT_BUFFER_PADDING_SIZE as usize).cast();
            if ctx.extradata.is_null() {
                bail!("out of memory");
            }
            ptr::copy_nonoverlapping(STREAM_CONFIG.as_ptr(), ctx.extradata, STREAM_CONFIG.len());
            ctx.extradata_size = STREAM_CONFIG.len() as i32;
            ctx.sample_rate = SAMPLE_RATE as i32;
            av_channel_layout_default(&mut ctx.ch_layout, 2);
            av(avcodec_open2(this.ctx, codec, ptr::null_mut())).context("opening the AAC-ELD decoder")?;
            Ok(this)
        }
    }

    pub fn decode(&mut self, data: &[u8], out: &mut Vec<f32>) -> Result<()> {
        if data.len() <= 4 {
            return Ok(());
        }
        unsafe {
            av(av_new_packet(self.packet, data.len() as i32))?;
            ptr::copy_nonoverlapping(data.as_ptr(), (*self.packet).data, data.len());
            let sent = avcodec_send_packet(self.ctx, self.packet);
            av_packet_unref(self.packet);
            av(sent).context("decoding sound")?;
            while avcodec_receive_frame(self.ctx, self.frame) == 0 {
                let f = &*self.frame;
                if f.format != AVSampleFormat::AV_SAMPLE_FMT_FLTP as i32 {
                    bail!("unexpected sample format {}", f.format);
                }
                let samples = f.nb_samples as usize;
                let left = std::slice::from_raw_parts(f.data[0].cast::<f32>(), samples);
                let right = if f.ch_layout.nb_channels > 1 {
                    std::slice::from_raw_parts(f.data[1].cast::<f32>(), samples)
                } else {
                    left
                };
                out.extend(left.iter().zip(right).flat_map(|(l, r)| [*l, *r]));
            }
        }
        Ok(())
    }
}

impl Drop for AudioDecoder {
    fn drop(&mut self) {
        unsafe {
            av_frame_free(&mut self.frame);
            av_packet_free(&mut self.packet);
            avcodec_free_context(&mut self.ctx);
        }
    }
}

#[derive(Default)]
struct Jitter {
    samples: VecDeque<f32>,
    playing: bool,
}

const CUSHION: usize = SAMPLE_RATE as usize * 2 * 30 / 1000;
const LIMIT: usize = SAMPLE_RATE as usize * 2 * 120 / 1000;

impl Jitter {
    fn push(&mut self, samples: &[f32]) {
        self.samples.extend(samples);
        if self.samples.len() > LIMIT {
            let excess = (self.samples.len() - CUSHION) & !1;
            self.samples.drain(..excess);
        }
        self.playing |= self.samples.len() >= CUSHION;
    }

    fn next(&mut self) -> [f32; 2] {
        if !self.playing {
            return [0.0; 2];
        }
        match (self.samples.pop_front(), self.samples.pop_front()) {
            (Some(l), Some(r)) => [l, r],
            _ => {
                self.playing = false;
                [0.0; 2]
            }
        }
    }
}

pub struct Player {
    buffer: Arc<Mutex<Jitter>>,
    failed: Arc<std::sync::atomic::AtomicBool>,
    _stream: cpal::Stream,
}

impl Player {
    pub fn new() -> Result<Self> {
        let device = cpal::default_host().default_output_device().context("no sound output found")?;
        let config = device.default_output_config().context("reading the sound output's settings")?;
        let channels = config.channels() as usize;
        let rate = config.sample_rate();
        let buffer = Arc::new(Mutex::new(Jitter::default()));
        let failed = Arc::new(std::sync::atomic::AtomicBool::new(false));

        let source = buffer.clone();
        let flag = failed.clone();
        let step = SAMPLE_RATE as f64 / rate as f64;
        let (mut a, mut b, mut phase) = ([0f32; 2], [0f32; 2], 1.0f64);
        let stream_config =
            cpal::StreamConfig { channels: channels as u16, sample_rate: rate, buffer_size: cpal::BufferSize::Default };
        let stream = device.build_output_stream(
            stream_config,
            move |out: &mut [f32], _: &_| {
                let mut buffer = source.lock();
                for frame in out.chunks_mut(channels) {
                    while phase >= 1.0 {
                        a = b;
                        b = buffer.next();
                        phase -= 1.0;
                    }
                    let at = phase as f32;
                    let mix = |i: usize| a[i] + (b[i] - a[i]) * at;
                    phase += step;
                    match frame {
                        [mono] => *mono = (mix(0) + mix(1)) / 2.0,
                        [l, r, rest @ ..] => {
                            (*l, *r) = (mix(0), mix(1));
                            rest.fill(0.0);
                        }
                        [] => {}
                    }
                }
            },
            move |e| {
                tracing::warn!("sound output stopped: {e}");
                flag.store(true, std::sync::atomic::Ordering::Relaxed);
            },
            None,
        )?;
        stream.play()?;
        Ok(Self { buffer, failed, _stream: stream })
    }

    pub fn push(&self, samples: &[f32]) {
        self.buffer.lock().push(samples);
    }

    pub fn failed(&self) -> bool {
        self.failed.load(std::sync::atomic::Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decoder_opens_with_apples_settings() {
        AudioDecoder::new().unwrap();
    }

    #[test]
    fn playback_waits_for_a_cushion_and_never_falls_far_behind() {
        let mut j = Jitter::default();
        j.push(&[0.5; 960]);
        assert_eq!(j.next(), [0.0; 2]);
        j.push(&vec![0.5; CUSHION]);
        assert_eq!(j.next(), [0.5; 2]);
        j.push(&vec![0.25; LIMIT * 2]);
        assert!(j.samples.len() <= CUSHION + 1);
        while j.playing {
            j.next();
        }
        j.push(&[0.5; 2]);
        assert_eq!(j.next(), [0.0; 2]);
    }
}
