use std::{collections::VecDeque, time::Duration};

use anyhow::Result;
use idevice::core_device::{
    ButtonState, GENERAL_PASTEBOARD, IndigoHidClient, KeyboardUsage, MainKeyboardService, PasteboardServiceClient,
    TouchscreenContact, UniversalHidServiceClient,
};
use tokio::{
    sync::mpsc::UnboundedReceiver,
    time::{Instant, sleep, sleep_until},
};

use super::{Link, Socket};

pub type Point = (u16, u16);

pub const FINGERS: usize = 5;
const WHEEL_FINGER: usize = FINGERS - 1;

#[derive(Debug, Clone, PartialEq)]
pub enum Input {
    Down { finger: usize, at: Point },
    Move { finger: usize, at: Point },
    Up { finger: usize },
    LongPress(Point),
    Scroll { at: Point, by: (f32, f32) },
    Pinch { at: Point, by: f32 },
    Key { usage: u8, down: bool },
    ReleaseKeys,
    Button(Button),
    Gesture(Gesture),
    Paste(Clip),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Clip {
    Text(String),
    Png(Vec<u8>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Home,
    Lock,
    VolumeUp,
    VolumeDown,
    Mute,
    Siri,
    Keyboard,
    BrightnessUp,
    BrightnessDown,
}

impl Button {
    fn usage(self) -> (u64, u64) {
        match self {
            Self::Home => (0x40, 50),
            Self::Lock => (0x30, 120),
            Self::VolumeUp => (0xe9, 50),
            Self::VolumeDown => (0xea, 50),
            Self::Mute => (0xe2, 50),
            Self::Siri => (0xcf, 1000),
            Self::Keyboard => (0xb8, 50),
            Self::BrightnessUp => (0x6f, 50),
            Self::BrightnessDown => (0x70, 50),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gesture {
    AppSwitcher,
    ControlCenter,
    Notifications,
    Search,
    Back,
}

const KEY_V: u8 = 0x19;
const KEY_COMMAND: u8 = 0xe3;
const CONSUMER_PAGE: u64 = 0x0c;

struct Wheel {
    at: (f32, f32),
    anchor: Point,
    left: (f32, f32),
    moved: Instant,
    next: Instant,
}

struct Pinch {
    at: Point,
    spread: f32,
    left: f32,
    moved: Instant,
    next: Instant,
}

const PINCH_FINGERS: (usize, usize) = (2, 3);
const PINCH_BOUNDS: (f32, f32) = (1500.0, 11000.0);

const WHEEL_FRAME: Duration = Duration::from_millis(8);
const WHEEL_REST: Duration = Duration::from_millis(110);
const WHEEL_BOUNDS: (f32, f32) = (4000.0, 61500.0);
const WHEEL_STRIDE: f32 = 6000.0;

fn wheel_start(pointer: u16, by: f32) -> f32 {
    let at = (pointer as f32).clamp(WHEEL_BOUNDS.0, WHEEL_BOUNDS.1);
    let room = if by < 0.0 { at - WHEEL_BOUNDS.0 } else { WHEEL_BOUNDS.1 - at };
    if room < WHEEL_STRIDE * 2.0 { 32768.0 } else { at }
}

pub struct Hands<'a> {
    link: &'a Link,
    touch: UniversalHidServiceClient<Socket>,
    buttons: IndigoHidClient<Socket>,
    keyboard: Option<MainKeyboardService>,
    simple_keys: bool,
    clipboard: Option<PasteboardServiceClient<Socket>>,
    fingers: [Option<Point>; FINGERS],
    keys: Vec<u8>,
    wheel: Option<Wheel>,
    pinch: Option<Pinch>,
}

impl<'a> Hands<'a> {
    pub async fn new(link: &'a Link) -> Result<Self> {
        Ok(Self {
            link,
            touch: link.service().await?,
            buttons: link.service().await?,
            keyboard: None,
            simple_keys: false,
            clipboard: None,
            fingers: [None; FINGERS],
            keys: Vec::new(),
            wheel: None,
            pinch: None,
        })
    }

    pub async fn run(&mut self, inbox: &mut UnboundedReceiver<Input>) -> Result<()> {
        let mut queue = VecDeque::new();
        loop {
            if queue.is_empty() {
                let wheel = self.wheel.as_ref().map(|w| w.next);
                let next_wheel = wheel.or(self.pinch.as_ref().map(|p| p.next));
                tokio::select! {
                    input = inbox.recv() => match input {
                        Some(input) => queue.push_back(input),
                        None => return Ok(()),
                    },
                    _ = sleep_until(next_wheel.unwrap_or_else(Instant::now)), if next_wheel.is_some() => {
                        if wheel.is_some() { self.turn_wheel().await? } else { self.turn_pinch().await? }
                        continue;
                    }
                }
            }
            while let Ok(input) = inbox.try_recv() {
                enqueue(&mut queue, input);
            }
            if let Some(input) = queue.pop_front() {
                self.apply(input).await?;
            }
        }
    }

    async fn apply(&mut self, input: Input) -> Result<()> {
        match input {
            Input::Down { finger, at } if finger < WHEEL_FINGER => {
                self.lift_wheel().await?;
                self.fingers[finger] = Some(at);
                self.send_fingers(None).await
            }
            Input::Move { finger, at } if self.fingers.get(finger).is_some_and(Option::is_some) => {
                self.fingers[finger] = Some(at);
                self.send_fingers(None).await
            }
            Input::Up { finger } if finger < WHEEL_FINGER => self.lift(finger).await,
            Input::Down { .. } | Input::Move { .. } | Input::Up { .. } => Ok(()),
            Input::LongPress(at) => {
                self.lift_wheel().await?;
                self.fingers[0] = Some(at);
                self.send_fingers(None).await?;
                sleep(Duration::from_millis(650)).await;
                self.lift(0).await
            }
            Input::Scroll { at, by } => self.scroll(at, by).await,
            Input::Pinch { at, by } => self.start_pinch(at, by).await,
            Input::Key { usage, down } => self.key(usage, down).await,
            Input::ReleaseKeys => self.release_keys().await,
            Input::Button(button) => {
                let (usage, hold) = button.usage();
                self.press(usage, hold).await
            }
            Input::Gesture(gesture) => self.gesture(gesture).await,
            Input::Paste(clip) => self.paste(clip).await,
        }
    }

    async fn send_fingers(&mut self, lifted: Option<(usize, Point)>) -> Result<()> {
        let mut contacts: Vec<TouchscreenContact> = Vec::with_capacity(FINGERS);
        for (finger, at) in self.fingers.iter().enumerate() {
            if let Some((x, y)) = *at {
                contacts.push(TouchscreenContact { identity: finger as u8, touching: true, x, y });
            }
        }
        if let Some((finger, (x, y))) = lifted {
            contacts.push(TouchscreenContact { identity: finger as u8, touching: false, x, y });
        }
        self.touch.send_multitouch(&contacts, None).await?;
        Ok(())
    }

    async fn lift(&mut self, finger: usize) -> Result<()> {
        match self.fingers[finger].take() {
            Some(at) => self.send_fingers(Some((finger, at))).await,
            None => Ok(()),
        }
    }

    async fn scroll(&mut self, at: Point, by: (f32, f32)) -> Result<()> {
        if self.fingers[..WHEEL_FINGER].iter().any(Option::is_some) {
            return Ok(());
        }
        self.lift_pinch().await?;
        match &mut self.wheel {
            Some(wheel) => {
                wheel.left = (wheel.left.0 + by.0, wheel.left.1 + by.1);
                wheel.moved = Instant::now();
                wheel.next = wheel.next.min(wheel.moved + WHEEL_FRAME);
                Ok(())
            }
            None => self.touch_wheel(at, by).await,
        }
    }

    async fn touch_wheel(&mut self, anchor: Point, left: (f32, f32)) -> Result<()> {
        let at = (wheel_start(anchor.0, left.0), wheel_start(anchor.1, left.1));
        let now = Instant::now();
        self.fingers[WHEEL_FINGER] = Some((at.0 as u16, at.1 as u16));
        self.wheel = Some(Wheel { at, anchor, left, moved: now, next: now + WHEEL_FRAME });
        self.send_fingers(None).await
    }

    async fn turn_wheel(&mut self) -> Result<()> {
        let now = Instant::now();
        let Some(wheel) = &mut self.wheel else { return Ok(()) };
        let left = wheel.left;
        if left.0.abs() + left.1.abs() < 1.0 {
            if now - wheel.moved > WHEEL_REST {
                return self.lift_wheel().await;
            }
            wheel.next = now + WHEEL_FRAME * 2;
            return Ok(());
        }
        let ease = |left: f32| if left.abs() < 60.0 { left } else { (left * 0.35).clamp(-WHEEL_STRIDE, WHEEL_STRIDE) };
        let step = (ease(left.0), ease(left.1));
        let target = (wheel.at.0 + step.0, wheel.at.1 + step.1);
        let inside = |v: f32| (WHEEL_BOUNDS.0..=WHEEL_BOUNDS.1).contains(&v);
        if !inside(target.0) || !inside(target.1) {
            let anchor = wheel.anchor;
            sleep(Duration::from_millis(40)).await;
            self.lift_wheel().await?;
            return self.touch_wheel(anchor, left).await;
        }
        wheel.at = target;
        wheel.left = (left.0 - step.0, left.1 - step.1);
        wheel.moved = now;
        wheel.next = now + WHEEL_FRAME;
        self.fingers[WHEEL_FINGER] = Some((target.0 as u16, target.1 as u16));
        self.send_fingers(None).await
    }

    async fn lift_wheel(&mut self) -> Result<()> {
        if self.wheel.take().is_some() {
            self.lift(WHEEL_FINGER).await?;
        }
        self.lift_pinch().await
    }

    async fn start_pinch(&mut self, at: Point, by: f32) -> Result<()> {
        let now = Instant::now();
        if let Some(pinch) = &mut self.pinch {
            pinch.left += by;
            pinch.moved = now;
            return Ok(());
        }
        if self.fingers[..PINCH_FINGERS.0].iter().any(Option::is_some) {
            return Ok(());
        }
        self.lift_wheel().await?;
        let spread = if by > 0.0 { PINCH_BOUNDS.0 * 1.5 } else { PINCH_BOUNDS.1 * 0.9 };
        self.pinch = Some(Pinch { at, spread, left: by, moved: now, next: now + WHEEL_FRAME });
        self.place_pinch().await
    }

    async fn place_pinch(&mut self) -> Result<()> {
        if let Some(pinch) = &self.pinch {
            let y = (pinch.at.1 as f32).clamp(16000.0, 49500.0);
            self.fingers[PINCH_FINGERS.0] = Some((pinch.at.0, (y - pinch.spread) as u16));
            self.fingers[PINCH_FINGERS.1] = Some((pinch.at.0, (y + pinch.spread) as u16));
            self.send_fingers(None).await?;
        }
        Ok(())
    }

    async fn turn_pinch(&mut self) -> Result<()> {
        let now = Instant::now();
        let Some(pinch) = &mut self.pinch else { return Ok(()) };
        if pinch.left.abs() < 0.002 {
            if now - pinch.moved > WHEEL_REST {
                return self.lift_pinch().await;
            }
            pinch.next = now + WHEEL_FRAME * 2;
            return Ok(());
        }
        let step = if pinch.left.abs() < 0.02 { pinch.left } else { (pinch.left * 0.3).clamp(-0.12, 0.12) };
        let spread = pinch.spread * step.exp();
        pinch.left -= step;
        pinch.next = now + WHEEL_FRAME;
        if !(PINCH_BOUNDS.0..=PINCH_BOUNDS.1).contains(&spread) {
            let (at, left) = (pinch.at, pinch.left);
            self.lift_pinch().await?;
            return if left.abs() < 0.002 { Ok(()) } else { self.start_pinch(at, left).await };
        }
        pinch.spread = spread;
        pinch.moved = now;
        self.place_pinch().await
    }

    async fn lift_pinch(&mut self) -> Result<()> {
        if self.pinch.take().is_some() {
            self.lift(PINCH_FINGERS.0).await?;
            self.lift(PINCH_FINGERS.1).await?;
        }
        Ok(())
    }

    async fn press(&mut self, usage: u64, hold: u64) -> Result<()> {
        self.buttons.send_button(CONSUMER_PAGE, usage, ButtonState::Down).await?;
        sleep(Duration::from_millis(hold)).await;
        self.buttons.send_button(CONSUMER_PAGE, usage, ButtonState::Up).await?;
        Ok(())
    }

    async fn key(&mut self, usage: u8, down: bool) -> Result<()> {
        let held = self.keys.contains(&usage);
        if held == down {
            return Ok(());
        }
        if down {
            self.keys.push(usage);
        } else {
            self.keys.retain(|k| *k != usage);
        }
        if self.keyboard.is_none() && !self.simple_keys {
            match self.touch.create_main_keyboard().await {
                Ok(keyboard) => {
                    self.keyboard = Some(keyboard);
                    sleep(Duration::from_millis(150)).await;
                }
                Err(error) => {
                    tracing::warn!("no virtual keyboard ({error}), sending keys one by one");
                    self.simple_keys = true;
                    self.touch = self.link.service().await?;
                }
            }
        }
        match &mut self.keyboard {
            Some(keyboard) => {
                let pressed: Vec<_> = self.keys.iter().filter_map(|k| KeyboardUsage::new(*k as u16).ok()).collect();
                self.touch.set_main_keyboard_usages(keyboard, pressed).await?;
            }
            None => {
                let state = if down { ButtonState::Down } else { ButtonState::Up };
                self.buttons.send_keyboard(usage as u64, state).await?;
            }
        }
        Ok(())
    }

    async fn gesture(&mut self, gesture: Gesture) -> Result<()> {
        match gesture {
            Gesture::AppSwitcher => {
                let (home, _) = Button::Home.usage();
                self.press(home, 40).await?;
                sleep(Duration::from_millis(60)).await;
                self.press(home, 40).await
            }
            Gesture::ControlCenter => self.drag((60000, 250), (60000, 34000), 260).await,
            Gesture::Notifications => self.drag((16000, 250), (16000, 40000), 260).await,
            Gesture::Search => self.drag((32768, 22000), (32768, 40000), 220).await,
            Gesture::Back => self.drag((300, 32768), (46000, 32768), 220).await,
        }
    }

    async fn drag(&mut self, from: Point, to: Point, millis: u64) -> Result<()> {
        self.lift_wheel().await?;
        let steps = (millis / 10).max(1);
        for i in 0..=steps {
            let t = i as f32 / steps as f32;
            let between = |a: u16, b: u16| (a as f32 + (b as f32 - a as f32) * t) as u16;
            self.fingers[0] = Some((between(from.0, to.0), between(from.1, to.1)));
            self.send_fingers(None).await?;
            sleep(Duration::from_millis(10)).await;
        }
        self.lift(0).await
    }

    async fn paste(&mut self, clip: Clip) -> Result<()> {
        if self.clipboard.is_none() {
            self.clipboard = Some(self.link.service().await?);
        }
        if let Some(clipboard) = &mut self.clipboard {
            match &clip {
                Clip::Text(text) => clipboard.set_text(text, GENERAL_PASTEBOARD).await?,
                Clip::Png(png) => clipboard.set_image(png, "public.png", GENERAL_PASTEBOARD).await?,
            }
        }
        let held: Vec<u8> = self.keys.iter().copied().filter(|k| *k != KEY_V).collect();
        self.release_keys().await?;
        for (usage, down) in [(KEY_COMMAND, true), (KEY_V, true), (KEY_V, false), (KEY_COMMAND, false)] {
            self.key(usage, down).await?;
            sleep(Duration::from_millis(15)).await;
        }
        for usage in held {
            self.key(usage, true).await?;
        }
        Ok(())
    }

    async fn release_keys(&mut self) -> Result<()> {
        while let Some(&usage) = self.keys.last() {
            self.key(usage, false).await?;
        }
        Ok(())
    }

    pub async fn release(&mut self) -> Result<()> {
        self.lift_wheel().await?;
        for finger in 0..FINGERS {
            self.lift(finger).await?;
        }
        self.release_keys().await?;
        if let Some(mut keyboard) = self.keyboard.take() {
            let _ = self.touch.remove_main_keyboard(&mut keyboard).await;
        }
        Ok(())
    }
}

fn enqueue(queue: &mut VecDeque<Input>, input: Input) {
    match (queue.back_mut(), &input) {
        (Some(Input::Move { finger: a, at: old }), Input::Move { finger: b, at: new }) if a == b => *old = *new,
        (Some(Input::Scroll { by: old, .. }), Input::Scroll { by: new, .. }) => {
            old.0 += new.0;
            old.1 += new.1;
        }
        _ => queue.push_back(input),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_neighbouring_moves_of_one_finger_merge() {
        let mut queue = VecDeque::new();
        let step = |finger, x| Input::Move { finger, at: (x, 0) };
        for input in [
            Input::Down { finger: 0, at: (0, 0) },
            step(0, 1),
            step(0, 2),
            step(1, 3),
            step(0, 4),
            Input::Up { finger: 0 },
            step(0, 5),
        ] {
            enqueue(&mut queue, input);
        }
        let expected = [
            Input::Down { finger: 0, at: (0, 0) },
            step(0, 2),
            step(1, 3),
            step(0, 4),
            Input::Up { finger: 0 },
            step(0, 5),
        ];
        assert_eq!(queue, expected);
    }

    #[test]
    fn the_wheel_always_has_room_to_turn() {
        for pointer in (0..=u16::MAX).step_by(500) {
            for by in [-30_000.0, 30_000.0] {
                let end = wheel_start(pointer, by) + WHEEL_STRIDE * f32::signum(by);
                assert!((WHEEL_BOUNDS.0..=WHEEL_BOUNDS.1).contains(&end), "{pointer} {by}");
            }
        }
    }

    #[test]
    fn scrolling_adds_up() {
        let mut queue = VecDeque::new();
        for by in [(1.0, 2.0), (3.0, -5.0)] {
            enqueue(&mut queue, Input::Scroll { at: (9, 9), by });
        }
        assert_eq!(queue, [Input::Scroll { at: (9, 9), by: (4.0, -3.0) }]);
    }
}
