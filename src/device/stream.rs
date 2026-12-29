use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    time::Duration,
};

use anyhow::Context;
use idevice::{
    core_device::{
        CallInfoBlob, DisplayServiceClient, build_screen_audio_offer, build_screen_video_offer,
        build_start_audio_parameters, build_start_video_parameters,
    },
    tcp::handle::UdpSocketHandle,
};
use tokio::time::{Instant, MissedTickBehavior, interval, timeout};

use super::{Link, Socket, Trouble};
use crate::media::{
    audio::{AudioDecoder, Player},
    hevc::{AccessUnit, Assembler, Output},
    rtp::{Feedback, Order, RtpPacket, Sequence, is_rtcp},
};

const FEATURES: u64 = 140;
const MAIN_DISPLAY: i64 = 1;

const KEEPALIVE: Duration = Duration::from_secs(1);
const KEYFRAME_SPACING: Duration = Duration::from_millis(700);
const QUIET: Duration = Duration::from_secs(5);
const PATIENCE: u32 = 3;

pub struct Stream {
    _display: DisplayServiceClient<Socket>,
    audio: UdpSocketHandle,
    audio_feedback: Option<Feedback>,
    video: UdpSocketHandle,
    video_feedback: Feedback,
}

pub struct Sink<'a> {
    pub video: &'a (dyn Fn(AccessUnit) + Send + Sync),
    pub decoder_lost: &'a AtomicBool,
    pub volume: &'a AtomicU32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    Silent,
    Disconnected,
}

impl Stream {
    pub async fn start(link: &Link) -> Result<Self, Trouble> {
        match timeout(Duration::from_secs(12), Self::negotiate(link)).await {
            Ok(result) => result,
            Err(_) => Err(anyhow::anyhow!("the iPhone didn't start its screen stream").into()),
        }
    }

    async fn negotiate(link: &Link) -> Result<Self, Trouble> {
        let mut display: DisplayServiceClient<Socket> = link.service().await?;
        let audio = link.adapter.bind_udp(0).await?;
        let video = link.adapter.bind_udp(0).await?;
        let (ours, theirs) = (link.adapter.host_ip().to_string(), link.adapter.peer_ip().to_string());
        let caller = CallInfoBlob {
            call_id: 0,
            client_version: 1,
            device_type: "Mac17,7".into(),
            framework_version: "2205.3.1".into(),
            os_version: "25F71".into(),
            device_name: None,
            audio_device_uid: None,
        };
        let session = uuid::Uuid::new_v4();
        let call = || uuid::Uuid::new_v4().to_string().to_uppercase();

        let offer = build_screen_audio_offer(&call(), &caller)?;
        let answer = display
            .start_media_stream(build_start_audio_parameters(
                &ours,
                audio.local_port(),
                &theirs,
                50000,
                offer,
                FEATURES,
                session,
            ))
            .await?;
        let audio_feedback = Feedback::from_answer(&answer);

        let ssrc = uuid::Uuid::new_v4().as_u128() as u32;
        let offer = build_screen_video_offer(&call(), &caller, ssrc)?;
        let answer = display
            .start_media_stream(build_start_video_parameters(
                &ours,
                video.local_port(),
                &theirs,
                50001,
                offer,
                FEATURES,
                MAIN_DISPLAY,
                session,
            ))
            .await?;
        let video_feedback = Feedback::from_answer(&answer).context("the iPhone's stream answer made no sense")?;
        Ok(Self { _display: display, audio, audio_feedback, video, video_feedback })
    }

    pub async fn stop_all(link: &Link) -> anyhow::Result<()> {
        let mut display: DisplayServiceClient<Socket> = link.service().await?;
        display.stop_media_stream().await?;
        Ok(())
    }

    pub async fn run(&self, sink: Sink<'_>) -> End {
        tokio::select! {
            end = self.run_video(&sink) => end,
            end = self.run_audio(sink.volume) => end,
        }
    }

    async fn run_video(&self, sink: &Sink<'_>) -> End {
        let mut assembler = Assembler::default();
        let mut tick = interval(Duration::from_millis(100));
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let start = Instant::now();
        let (mut last_keepalive, mut last_request, mut last_picture) = (start, start, start);
        let mut want_keyframe = true;
        let mut unanswered = 0;
        let send = async |packet| self.video.send_to(self.video_feedback.port, packet).await;
        if send(self.video_feedback.keepalive(&assembler.sequence)).await.is_err() {
            return End::Disconnected;
        }

        loop {
            tokio::select! {
                biased;
                datagram = self.video.recv() => {
                    let Ok(datagram) = datagram else { return End::Disconnected };
                    if is_rtcp(&datagram.data) {
                        continue;
                    }
                    let Some(packet) = RtpPacket::parse(&datagram.data) else { continue };
                    if sink.decoder_lost.swap(false, Ordering::Relaxed) {
                        assembler.resync();
                        want_keyframe = true;
                    }
                    match assembler.push(&packet) {
                        Output::None => {}
                        Output::Picture(picture) => {
                            want_keyframe &= !picture.keyframe;
                            last_picture = Instant::now();
                            unanswered = 0;
                            (sink.video)(picture);
                        }
                        Output::NeedKeyframe => want_keyframe = true,
                    }
                }
                _ = tick.tick() => {}
            }

            let now = Instant::now();
            let quiet = now - last_picture > QUIET;
            let spacing = if quiet { QUIET / 2 } else { KEYFRAME_SPACING };
            let packet = if (want_keyframe || quiet) && now - last_request > spacing {
                last_request = now;
                last_keepalive = now;
                if quiet {
                    unanswered += 1;
                    if unanswered > PATIENCE {
                        return End::Silent;
                    }
                }
                self.video_feedback.keyframe_request(&assembler.sequence)
            } else if now - last_keepalive > KEEPALIVE {
                last_keepalive = now;
                self.video_feedback.keepalive(&assembler.sequence)
            } else {
                continue;
            };
            if send(packet).await.is_err() {
                return End::Disconnected;
            }
        }
    }

    async fn run_audio(&self, volume: &AtomicU32) -> End {
        let mut sequence = Sequence::default();
        let mut tick = interval(KEEPALIVE);
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut output = Speaker::default();
        loop {
            tokio::select! {
                biased;
                datagram = self.audio.recv() => {
                    let Ok(datagram) = datagram else { return End::Disconnected };
                    if is_rtcp(&datagram.data) {
                        continue;
                    }
                    let Some(packet) = RtpPacket::parse(&datagram.data) else { continue };
                    let volume = f32::from_bits(volume.load(Ordering::Relaxed));
                    if sequence.observe(packet.sequence_number) != Order::Late && volume > 0.0 {
                        output.play(packet.payload, volume);
                    }
                }
                _ = tick.tick() => if let Some(feedback) = &self.audio_feedback
                    && self.audio.send_to(feedback.port, feedback.keepalive(&sequence)).await.is_err()
                {
                    return End::Disconnected;
                }
            }
        }
    }
}

#[derive(Default)]
struct Speaker {
    decoder: Option<AudioDecoder>,
    player: Option<Player>,
    samples: Vec<f32>,
    retry_at: Option<Instant>,
}

impl Speaker {
    fn play(&mut self, payload: &[u8], volume: f32) {
        if self.player.as_ref().is_some_and(Player::failed) {
            self.player = None;
        }
        if self.retry_at.is_some_and(|at| Instant::now() < at) {
            return;
        }
        if let Err(error) = self.try_play(payload, volume) {
            tracing::warn!("sound: {error:#}");
            *self = Self { retry_at: Some(Instant::now() + Duration::from_secs(5)), ..Self::default() };
        }
    }

    fn try_play(&mut self, payload: &[u8], volume: f32) -> anyhow::Result<()> {
        let decoder = match &mut self.decoder {
            Some(decoder) => decoder,
            none => none.insert(AudioDecoder::new()?),
        };
        self.samples.clear();
        if decoder.decode(payload, &mut self.samples).is_err() || self.samples.is_empty() {
            return Ok(());
        }
        let player = match &self.player {
            Some(player) => player,
            None => self.player.insert(Player::new()?),
        };
        self.samples.iter_mut().for_each(|s| *s *= volume * volume);
        player.push(&self.samples);
        Ok(())
    }
}

pub struct DecoderThread {
    units: std::sync::mpsc::Sender<AccessUnit>,
    pub lost: Arc<AtomicBool>,
    pub software: Arc<AtomicBool>,
}

impl DecoderThread {
    pub fn spawn(software: bool, show: impl Fn(crate::media::video::Picture) + Send + 'static) -> anyhow::Result<Self> {
        let (units, inbox) = std::sync::mpsc::channel::<AccessUnit>();
        let lost = Arc::new(AtomicBool::new(false));
        let flag = lost.clone();
        let software = Arc::new(AtomicBool::new(software));
        let wanted = software.clone();
        std::thread::Builder::new().name("decoder".into()).spawn(move || {
            let mut decoder = None;
            let (mut current, mut failures) = (false, 0);
            for unit in inbox {
                let software = wanted.load(Ordering::Relaxed) || failures >= 3;
                if software != current {
                    current = software;
                    decoder = None;
                }
                if decoder.is_none() {
                    if !unit.keyframe {
                        flag.store(true, Ordering::Relaxed);
                        continue;
                    }
                    match crate::media::video::Decoder::new(software) {
                        Ok(new) => decoder = Some(new),
                        Err(error) => {
                            tracing::error!("no video decoder: {error:#}");
                            return;
                        }
                    }
                }
                match decoder.as_mut().map(|d| d.decode(&unit.data)) {
                    Some(Ok(Some(picture))) => {
                        if failures < 3 {
                            failures = 0;
                        }
                        show(picture);
                    }
                    Some(Err(error)) => {
                        tracing::warn!("decoding failed: {error:#}");
                        failures += 1;
                        decoder = None;
                        flag.store(true, Ordering::Relaxed);
                    }
                    _ => {}
                }
            }
        })?;
        Ok(Self { units, lost, software })
    }

    pub fn push(&self, unit: AccessUnit) {
        let _ = self.units.send(unit);
    }
}
