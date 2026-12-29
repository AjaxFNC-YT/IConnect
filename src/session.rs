use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    time::Duration,
};

use anyhow::{Context, Result};
use idevice::{
    core_device::{DataInclusionPolicy, GENERAL_PASTEBOARD, PasteboardServiceClient},
    springboardservices::{InterfaceOrientation, SpringBoardServicesClient},
};
use parking_lot::Mutex;
use tokio::{
    sync::{Notify, mpsc, watch},
    time::{Instant, sleep, timeout},
};

use crate::{
    device::{
        self, Link, Need, Phone, Progress, Socket, Step, Trouble,
        controls::{self, Appearance, Control},
        input::{Clip, Hands, Input},
        stream::{DecoderThread, End, Sink, Stream},
    },
    media::video::Picture,
};

const STACK: usize = 16 << 20;

const GOODBYE: Duration = Duration::from_millis(1500);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Searching,
    Need(Need),
    Working(Step),
    Live,
    Paused,
    Retrying(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Orientation {
    #[default]
    Portrait,
    UpsideDown,
    LandscapeLeft,
    LandscapeRight,
}

impl From<InterfaceOrientation> for Orientation {
    fn from(from: InterfaceOrientation) -> Self {
        match from {
            InterfaceOrientation::PortraitUpsideDown => Self::UpsideDown,
            InterfaceOrientation::LandscapeLeft => Self::LandscapeLeft,
            InterfaceOrientation::LandscapeRight => Self::LandscapeRight,
            _ => Self::Portrait,
        }
    }
}

#[derive(Default)]
struct News {
    picture: Option<Picture>,
    status: Option<Status>,
    phone: Option<Phone>,
    orientation: Orientation,
    clipboard: Option<Clip>,
    appearance: Appearance,
    notice: Option<String>,
    pictures: u64,
}

struct Shared {
    news: Mutex<News>,
    volume: AtomicU32,
    share_clipboard: AtomicBool,
    sent_clip: Mutex<Option<Clip>>,
    restart: Notify,
    pair: AtomicBool,
    wake: Box<dyn Fn() + Send + Sync>,
}

impl Shared {
    fn update(&self, change: impl FnOnce(&mut News)) {
        change(&mut self.news.lock());
        (self.wake)();
    }

    fn status(&self, status: Status) {
        let mut news = self.news.lock();
        if news.status.as_ref() != Some(&status) {
            tracing::info!("{status:?}");
            news.status = Some(status);
            drop(news);
            (self.wake)();
        }
    }
}

pub struct Options {
    pub computer_id: String,
    pub software_decoding: bool,
    pub volume: f32,
    pub share_clipboard: bool,
    pub demo: Option<Vec<u8>>,
}

pub struct Session {
    shared: Arc<Shared>,
    input: mpsc::UnboundedSender<Input>,
    controls: mpsc::UnboundedSender<Control>,
    software: Arc<AtomicBool>,
    closing: watch::Sender<bool>,
    done: std::sync::mpsc::Receiver<()>,
}

impl Session {
    pub fn start(options: Options, wake: impl Fn() + Send + Sync + 'static) -> Result<Self> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_stack_size(STACK)
            .thread_name("phone")
            .enable_all()
            .build()
            .context("starting background threads")?;
        let shared = Arc::new(Shared {
            news: Mutex::default(),
            volume: AtomicU32::new(options.volume.to_bits()),
            share_clipboard: AtomicBool::new(options.share_clipboard),
            sent_clip: Mutex::default(),
            restart: Notify::new(),
            pair: AtomicBool::new(false),
            wake: Box::new(wake),
        });
        let decoder = DecoderThread::spawn(options.software_decoding, {
            let shared = shared.clone();
            move |mut picture| {
                shared.update(|news| {
                    if let Some(screen) = news.phone.as_ref().and_then(|p| p.screen) {
                        picture.crop(screen);
                    }
                    news.pictures += 1;
                    news.picture = Some(picture);
                });
            }
        })?;
        let software = decoder.software.clone();
        let (input, inbox) = mpsc::unbounded_channel();
        let (controls, requests) = mpsc::unbounded_channel();
        let (closing, closed) = watch::channel(false);
        if let Some(clip) = options.demo {
            let (finished, done) = std::sync::mpsc::channel();
            std::thread::Builder::new().name("demo".into()).spawn({
                let shared = shared.clone();
                move || {
                    crate::demo::play(&clip, &decoder, inbox, &closed, |status| shared.status(status));
                    let _ = finished.send(());
                }
            })?;
            return Ok(Self { shared, input, controls, software, closing, done });
        }
        let (finished, done) = std::sync::mpsc::channel();
        let keeper = Keeper { shared: shared.clone(), computer_id: options.computer_id, decoder, inbox, closed };
        std::thread::Builder::new().name("session".into()).stack_size(STACK).spawn(move || {
            runtime.block_on(keeper.run(requests));
            let _ = finished.send(());
            runtime.shutdown_background();
        })?;
        Ok(Self { shared, input, controls, software, closing, done })
    }

    pub fn send(&self, input: Input) {
        if let Input::Paste(clip) = &input {
            *self.shared.sent_clip.lock() = Some(clip.clone());
        }
        let _ = self.input.send(input);
    }

    pub fn take_picture(&self) -> Option<Picture> {
        self.shared.news.lock().picture.take()
    }

    pub fn status(&self) -> Status {
        self.shared.news.lock().status.clone().unwrap_or(Status::Searching)
    }

    pub fn phone(&self) -> Option<Phone> {
        self.shared.news.lock().phone.clone()
    }

    pub fn orientation(&self) -> Orientation {
        self.shared.news.lock().orientation
    }

    pub fn take_clipboard(&self) -> Option<Clip> {
        self.shared.news.lock().clipboard.take()
    }

    pub fn pictures(&self) -> u64 {
        self.shared.news.lock().pictures
    }

    pub fn set_volume(&self, volume: f32) {
        self.shared.volume.store(volume.to_bits(), Ordering::Relaxed);
    }

    pub fn set_software_decoding(&self, software: bool) {
        self.software.store(software, Ordering::Relaxed);
    }

    pub fn control(&self, control: Control) {
        let _ = self.controls.send(control);
    }

    pub fn appearance(&self) -> Appearance {
        self.shared.news.lock().appearance
    }

    pub fn take_notice(&self) -> Option<String> {
        self.shared.news.lock().notice.take()
    }

    pub fn set_share_clipboard(&self, share: bool) {
        self.shared.share_clipboard.store(share, Ordering::Relaxed);
    }

    pub fn pair(&self) {
        self.shared.pair.store(true, Ordering::Relaxed);
        self.shared.restart.notify_waiters();
    }

    pub fn restart(&self) {
        self.shared.restart.notify_waiters();
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.closing.send(true);
        let _ = self.done.recv_timeout(Duration::from_millis(700) + GOODBYE);
    }
}

struct Keeper {
    shared: Arc<Shared>,
    computer_id: String,
    decoder: DecoderThread,
    inbox: mpsc::UnboundedReceiver<Input>,
    closed: watch::Receiver<bool>,
}

async fn wait_closed(mut closed: watch::Receiver<bool>) {
    let _ = closed.wait_for(|closed| *closed).await;
}

impl Keeper {
    async fn run(mut self, mut requests: mpsc::UnboundedReceiver<Control>) {
        let closed = self.closed.clone();
        let mut failures = 0;
        loop {
            let shared = self.shared.clone();
            let connect = async {
                let report = |progress| {
                    shared.status(match progress {
                        Progress::Need(need) => Status::Need(need),
                        Progress::Step(step) => Status::Working(step),
                    })
                };
                if shared.pair.swap(false, Ordering::Relaxed) {
                    device::wifi::pair(&self.computer_id, &report).await?;
                    shared.status(Status::Searching);
                    shared.update(|news| news.notice = Some("Paired".into()));
                }
                device::connect(&self.computer_id, &report).await
            };
            let link = tokio::select! {
                link = connect => link,
                _ = shared.restart.notified() => continue,
                _ = wait_closed(closed.clone()) => return,
            };
            let pause = match link {
                Ok(link) => {
                    let started = Instant::now();
                    shared.update(|news| news.phone = Some(link.phone.clone()));
                    self.stay(&link, &mut requests).await;
                    if *closed.borrow() {
                        return;
                    }
                    if started.elapsed() > Duration::from_secs(30) {
                        failures = 0;
                    }
                    failures += 1;
                    shared.status(Status::Searching);
                    Duration::from_millis(300)
                }
                Err(Trouble::Need(need)) => {
                    failures = 0;
                    let declined = need == Need::TrustDeclined;
                    shared.status(Status::Need(need));
                    if declined {
                        tokio::select! {
                            _ = shared.restart.notified() => {}
                            _ = replugged() => {}
                            _ = wait_closed(closed.clone()) => return,
                        }
                    }
                    Duration::from_secs(1)
                }
                Err(Trouble::Failed(error)) => {
                    failures += 1;
                    tracing::warn!("connecting failed: {error:?}");
                    if failures > 1 {
                        shared.status(Status::Retrying(format!("{error:#}")));
                    }
                    Duration::from_secs(1)
                }
            };
            let pause = pause * (1 << failures.min(4)).max(1) as u32;
            tokio::select! {
                _ = sleep(pause.min(Duration::from_secs(10))) => {}
                _ = shared.restart.notified() => {}
                _ = wait_closed(closed.clone()) => return,
            }
        }
    }

    async fn stay(&mut self, link: &Link, requests: &mut mpsc::UnboundedReceiver<Control>) {
        let shared = self.shared.clone();
        let closed = self.closed.clone();
        tokio::select! {
            _ = self.mirror(link) => {}
            _ = watch_orientation(link, &shared) => {}
            _ = watch_clipboard(link, &shared) => {}
            _ = follow_controls(link, &shared, requests) => {}
            _ = shared.restart.notified() => {}
            _ = async {
                wait_closed(closed).await;
                sleep(Duration::from_millis(600)).await;
            } => {}
        }
        match timeout(GOODBYE, Stream::stop_all(link)).await {
            Ok(Ok(())) => tracing::info!("stopped sharing"),
            result => tracing::info!("couldn't tell the phone to stop sharing: {result:?}"),
        }
    }

    async fn mirror(&mut self, link: &Link) {
        let mut tries = 0u32;
        loop {
            if tries == 0 {
                self.shared.status(Status::Working(Step::Screen));
            }
            let stream = match Stream::start(link).await {
                Ok(stream) => stream,
                Err(trouble) => {
                    tries += 1;
                    tracing::warn!("no screen stream (try {tries}): {trouble}");
                    match trouble {
                        Trouble::Need(need) => self.shared.status(Status::Need(need)),
                        Trouble::Failed(_) if tries < 3 => {}
                        Trouble::Failed(_) if tries < 6 => self.shared.status(Status::Paused),
                        Trouble::Failed(_) => return,
                    }
                    sleep(Duration::from_secs(tries.min(5) as u64)).await;
                    continue;
                }
            };
            let end = self.show(link, &stream, &mut tries).await;
            match end {
                Some(End::Silent) => {
                    tries += 1;
                    if tries > 1 {
                        self.shared.status(Status::Paused);
                    }
                    sleep(Duration::from_secs((tries * 2).min(15) as u64)).await;
                }
                Some(End::Disconnected) | None => return,
            }
        }
    }

    async fn show(&mut self, link: &Link, stream: &Stream, tries: &mut u32) -> Option<End> {
        let live = AtomicBool::new(false);
        let video = |unit| {
            if !live.swap(true, Ordering::Relaxed) {
                self.shared.status(Status::Live);
            }
            self.decoder.push(unit);
        };
        let sink = Sink { video: &video, decoder_lost: &self.decoder.lost, volume: &self.shared.volume };
        while self.inbox.try_recv().is_ok() {}

        let inbox = &mut self.inbox;
        let closed = self.closed.clone();
        let hands = async {
            loop {
                let mut hands = match Hands::new(link).await {
                    Ok(hands) => hands,
                    Err(error) => {
                        tracing::warn!("no input yet: {error:#}");
                        sleep(Duration::from_secs(1)).await;
                        continue;
                    }
                };
                tokio::select! {
                    result = hands.run(inbox) => if let Err(error) = result {
                        tracing::warn!("input stopped: {error:#}");
                        sleep(Duration::from_millis(300)).await;
                    },
                    _ = wait_closed(closed.clone()) => {
                        let _ = timeout(Duration::from_millis(500), hands.release()).await;
                        return;
                    }
                }
            }
        };
        let end = tokio::select! {
            end = stream.run(sink) => Some(end),
            _ = hands => None,
        };
        if live.load(Ordering::Relaxed) {
            *tries = 0;
        }
        end
    }
}

async fn replugged() {
    let mut gone = false;
    loop {
        sleep(Duration::from_secs(1)).await;
        match device::usb::devices().await {
            Ok(devices) if devices.is_empty() => gone = true,
            Ok(_) if gone => return,
            _ => {}
        }
    }
}

async fn watch_orientation(link: &Link, shared: &Shared) {
    loop {
        let Ok(mut springboard) = link.service::<SpringBoardServicesClient>().await else {
            sleep(Duration::from_secs(5)).await;
            continue;
        };
        while let Ok(Ok(orientation)) = timeout(Duration::from_secs(5), springboard.get_interface_orientation()).await {
            let orientation = orientation.into();
            if shared.news.lock().orientation != orientation {
                shared.update(|news| news.orientation = orientation);
            }
            sleep(Duration::from_millis(400)).await;
        }
        sleep(Duration::from_secs(1)).await;
    }
}

async fn watch_clipboard(link: &Link, shared: &Shared) {
    loop {
        if let Err(error) = follow_clipboard(link, shared).await {
            tracing::debug!("clipboard: {error:#}");
        }
        sleep(Duration::from_secs(5)).await;
    }
}

async fn follow_clipboard(link: &Link, shared: &Shared) -> Result<()> {
    let mut clipboard: PasteboardServiceClient<Socket> = link.service().await?;
    clipboard.set_change_notifications(true, GENERAL_PASTEBOARD, Some(DataInclusionPolicy::AllResolved)).await?;
    let started = Instant::now();
    loop {
        let snapshot = clipboard.recv_push().await?;
        if started.elapsed() < Duration::from_secs(1) || !shared.share_clipboard.load(Ordering::Relaxed) {
            continue;
        }
        let clip = match (snapshot.text(), snapshot.image()) {
            (Some(text), _) if !text.is_empty() => Clip::Text(text),
            (_, Some(("public.png", png))) => Clip::Png(png),
            _ => continue,
        };
        if shared.sent_clip.lock().as_ref() != Some(&clip) {
            shared.update(|news| news.clipboard = Some(clip));
        }
    }
}

async fn follow_controls(link: &Link, shared: &Shared, requests: &mut mpsc::UnboundedReceiver<Control>) {
    while requests.try_recv().is_ok() {}
    while let Some(mut control) = requests.recv().await {
        while let (Control::TextSize(_), Ok(next)) = (control, requests.try_recv()) {
            control = next;
        }
        match timeout(Duration::from_secs(5), carry_out(link, shared, control)).await {
            Ok(Ok(())) => {}
            result => {
                tracing::warn!("{control:?} failed: {result:?}");
                if control != Control::Read {
                    shared.update(|news| news.notice = Some("The iPhone didn't accept that".into()));
                }
            }
        }
    }
    std::future::pending().await
}

async fn carry_out(link: &Link, shared: &Shared, control: Control) -> Result<()> {
    match control {
        Control::Rotate { clockwise } => {
            let before = shared.news.lock().orientation;
            let locked = controls::rotate(link, clockwise).await?;
            sleep(Duration::from_millis(1300)).await;
            let notice = if locked {
                "The iPhone's rotation lock is on"
            } else if shared.news.lock().orientation == before {
                "This app doesn't turn that way"
            } else {
                return Ok(());
            };
            shared.update(|news| news.notice = Some(notice.into()));
            return Ok(());
        }
        Control::Dark(dark) => controls::set_dark(link, dark).await?,
        Control::TextSize(size) => controls::set_text_size(link, size).await?,
        Control::Read => {}
    }
    let appearance = controls::read(link).await?;
    shared.update(|news| news.appearance = appearance);
    Ok(())
}
