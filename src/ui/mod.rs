pub mod keys;
pub mod layout;
pub mod panel;
pub mod render;
pub mod settings;

use std::{
    borrow::Cow,
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use winit::{
    application::ApplicationHandler,
    dpi::{LogicalSize, PhysicalSize},
    event::{ElementState, MouseButton, MouseScrollDelta, TouchPhase, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy},
    keyboard::{KeyCode, ModifiersState, PhysicalKey},
    window::{CursorIcon, Fullscreen, ResizeDirection, Window, WindowId, WindowLevel},
};

use crate::{
    config::Settings,
    device::{
        controls::Control,
        input::{Button, Clip, FINGERS, Gesture, Input},
    },
    media::{Still, decode_png, encode_png, video::Picture},
    session::{Options, Session, Status},
};
use layout::{Layout, Look};
use panel::{Action, Notice};
use render::{Frame, Surface};

const USUAL_ASPECT: f32 = 1179.0 / 2556.0;
const NOTCH: f32 = 0.075;
const POINTER: usize = 0;

pub fn run(software_decoding: bool, demo: Option<Vec<u8>>) -> Result<()> {
    let events = EventLoop::<Wake>::with_user_event().build().context("opening a connection to the desktop")?;
    let mut app = App {
        options: Some((software_decoding, demo)),
        proxy: events.create_proxy(),
        settings: Settings::load(),
        view: None,
        failure: None,
    };
    events.run_app(&mut app)?;
    app.failure.map_or(Ok(()), Err)
}

#[derive(Debug)]
struct Wake;

struct App {
    options: Option<(bool, Option<Vec<u8>>)>,
    proxy: EventLoopProxy<Wake>,
    settings: Settings,
    view: Option<View>,
    failure: Option<anyhow::Error>,
}

impl ApplicationHandler<Wake> for App {
    fn resumed(&mut self, events: &ActiveEventLoop) {
        let Some((software_decoding, demo)) = self.options.take() else { return };
        let proxy = self.proxy.clone();
        let options = Options {
            computer_id: self.settings.computer_id.clone(),
            software_decoding: software_decoding || self.settings.software_decoding,
            volume: volume(&self.settings),
            share_clipboard: self.settings.share_clipboard,
            demo,
        };
        let start = || {
            let session = Session::start(options, move || {
                let _ = proxy.send_event(Wake);
            })?;
            View::new(events, self.settings.clone(), session)
        };
        match start() {
            Ok(view) => self.view = Some(view),
            Err(error) => {
                self.failure = Some(error);
                events.exit();
            }
        }
    }

    fn user_event(&mut self, _: &ActiveEventLoop, _: Wake) {
        if let Some(view) = &mut self.view {
            view.news();
        }
    }

    fn window_event(&mut self, events: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        if let Some(view) = &mut self.view {
            view.event(events, event);
        }
    }

    fn about_to_wait(&mut self, events: &ActiveEventLoop) {
        let Some(view) = &mut self.view else { return };
        let now = Instant::now();
        if view.snap_at.is_some_and(|at| at <= now) {
            view.snap();
        }
        if view.repaint_at.is_some_and(|at| at <= now) {
            view.repaint_at = None;
            view.refresh_panels();
        }
        let next = [view.snap_at, view.repaint_at].into_iter().flatten().min();
        events.set_control_flow(next.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }

    fn exiting(&mut self, _: &ActiveEventLoop) {
        if let Some(view) = self.view.take() {
            view.settings.save();
        }
    }
}

struct View {
    window: Arc<Window>,
    surface: Surface,
    egui: egui::Context,
    egui_input: egui_winit::State,
    session: Session,
    settings: Settings,
    clipboard: Option<arboard::Clipboard>,

    status: Status,
    picture: Option<Picture>,
    fresh_picture: bool,
    look: Look,
    layout: Layout,
    length: f32,
    notice: Option<Notice>,
    settings_open: bool,

    panels: Vec<egui::ClippedPrimitive>,
    panels_stale: bool,
    repaint_at: Option<Instant>,
    snap_at: Option<Instant>,

    pointer: (f32, f32),
    pressing: bool,
    fingers: HashMap<u64, usize>,
    modifiers: ModifiersState,
}

impl View {
    fn new(events: &ActiveEventLoop, settings: Settings, session: Session) -> Result<Self> {
        let monitor = events.primary_monitor().or_else(|| events.available_monitors().next());
        let monitor_height = monitor.map_or(1080.0, |m| m.size().height as f32 / m.scale_factor() as f32);
        let height = settings.screen_height.unwrap_or(860.0).clamp(300.0, (monitor_height * 0.88).max(300.0));
        let mut look = Look {
            aspect: USUAL_ASPECT,
            orientation: Default::default(),
            toolbar: settings.toolbar,
            fullscreen: false,
            scale: 1.0,
        };
        let (w, h) = look.window_size(height);
        let attributes = |plain: bool| {
            Window::default_attributes()
                .with_title("IConnect")
                .with_inner_size(LogicalSize::new(w, h))
                .with_min_inner_size(LogicalSize::new(180.0, 220.0))
                .with_decorations(false)
                .with_transparent(!plain)
                .with_window_level(level(settings.always_on_top))
                .with_window_icon(icon())
        };
        let open = |plain: bool| {
            let window = events.create_window(platform(attributes(plain), plain)).context("opening the window")?;
            let window = Arc::new(window);
            anyhow::Ok((window.clone(), Surface::new(window, plain)?))
        };
        let (window, surface) = open(false).or_else(|error| {
            tracing::warn!("no see-through window ({error:#}), trying a plain one");
            open(true)
        })?;

        let egui = egui::Context::default();
        egui.set_visuals(egui::Visuals::dark());
        egui.options_mut(|o| o.zoom_with_keyboard = false);
        let egui_input = egui_winit::State::new(
            egui.clone(),
            egui::ViewportId::ROOT,
            &*window,
            Some(window.scale_factor() as f32),
            None,
            None,
        );

        look.scale = window.scale_factor() as f32;
        let size = window.inner_size();
        let layout = look.fit((size.width as f32, size.height as f32));
        window.request_redraw();
        Ok(Self {
            length: height * look.scale,
            window,
            surface,
            egui,
            egui_input,
            session,
            settings,
            clipboard: arboard::Clipboard::new().inspect_err(|e| tracing::warn!("no clipboard: {e}")).ok(),
            status: Status::Searching,
            picture: None,
            fresh_picture: false,
            look,
            layout,
            notice: None,
            settings_open: false,
            panels: Vec::new(),
            panels_stale: true,
            repaint_at: None,
            snap_at: None,
            pointer: (-1.0, -1.0),
            pressing: false,
            fingers: HashMap::new(),
            modifiers: ModifiersState::empty(),
        })
    }

    fn live(&self) -> bool {
        self.status == Status::Live
    }

    fn news(&mut self) {
        if let Some(picture) = self.session.take_picture() {
            let (short, long) = (picture.width.min(picture.height), picture.width.max(picture.height));
            let aspect = short as f32 / long as f32;
            self.picture = Some(picture);
            self.fresh_picture = true;
            if (aspect - self.look.aspect).abs() > 0.002 {
                self.look.aspect = aspect;
                self.reshape();
            }
            self.window.request_redraw();
        }
        let status = self.session.status();
        if status != self.status {
            if !matches!(status, Status::Live) {
                self.pressing = false;
                self.fingers.clear();
            }
            self.status = status;
            self.refresh_panels();
        }
        let orientation = self.session.orientation();
        if orientation != self.look.orientation {
            self.look.orientation = orientation;
            self.reshape();
        }
        if let Some(notice) = self.session.take_notice() {
            self.notify(notice);
        }
        if self.settings_open {
            self.refresh_panels();
        }
        if let Some(clip) = self.session.take_clipboard() {
            self.copy(clip);
        }
    }

    fn event(&mut self, events: &ActiveEventLoop, event: WindowEvent) {
        if !matches!(event, WindowEvent::KeyboardInput { .. } | WindowEvent::Ime(_) | WindowEvent::RedrawRequested) {
            let response = self.egui_input.on_window_event(&self.window, &event);
            if response.repaint {
                self.refresh_panels();
            }
        }
        match event {
            WindowEvent::CloseRequested => events.exit(),
            WindowEvent::RedrawRequested => self.draw(events),
            WindowEvent::Resized(size) => self.resized(size),
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                self.look.scale = scale_factor as f32;
                self.resized(self.window.inner_size());
            }
            WindowEvent::ModifiersChanged(modifiers) => self.modifiers = modifiers.state(),
            WindowEvent::KeyboardInput { event, is_synthetic: false, .. } if !event.repeat => {
                if let PhysicalKey::Code(code) = event.physical_key {
                    self.key(events, code, event.state == ElementState::Pressed);
                }
            }
            WindowEvent::Focused(false) => {
                self.session.send(Input::ReleaseKeys);
                self.release_pointer();
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.pointer = (position.x as f32, position.y as f32);
                if self.pressing {
                    self.session.send(Input::Move { finger: POINTER, at: self.layout.touch(self.pointer) });
                }
            }
            WindowEvent::MouseInput { state, button, .. } => self.mouse(state == ElementState::Pressed, button),
            WindowEvent::MouseWheel { delta, .. } => self.wheel(delta),
            WindowEvent::PinchGesture { delta, .. } if self.over_phone() => {
                self.session.send(Input::Pinch { at: self.layout.touch(self.pointer), by: delta as f32 });
            }
            WindowEvent::Touch(touch) => {
                let at = (touch.location.x as f32, touch.location.y as f32);
                self.touch(touch.id, touch.phase, at);
            }
            _ => {}
        }
    }

    fn over_phone(&self) -> bool {
        self.live() && !self.settings_open && self.layout.screen.contains(self.pointer)
    }

    fn mouse(&mut self, down: bool, button: MouseButton) {
        if !down {
            if button == MouseButton::Left {
                self.release_pointer();
            }
            return;
        }
        if self.over_phone() {
            let at = self.layout.touch(self.pointer);
            match button {
                MouseButton::Left => {
                    self.pressing = true;
                    self.session.send(Input::Down { finger: POINTER, at });
                }
                MouseButton::Right => self.session.send(Input::LongPress(at)),
                MouseButton::Middle => self.session.send(Input::Button(Button::Home)),
                MouseButton::Back => self.session.send(Input::Gesture(Gesture::Back)),
                _ => {}
            }
            return;
        }
        if button == MouseButton::Left && !self.look.fullscreen {
            if let Some(direction) = self.resize_corner() {
                let _ = self.window.drag_resize_window(direction);
            } else if self.layout.body.contains(self.pointer) && !self.egui.egui_wants_pointer_input() {
                let _ = self.window.drag_window();
            }
        }
    }

    fn resize_corner(&self) -> Option<ResizeDirection> {
        let (body, (x, y)) = (self.layout.body, self.pointer);
        if self.look.fullscreen || !body.contains(self.pointer) || self.over_phone() {
            return None;
        }
        let reach = 34.0 * self.look.scale;
        let (left, right) = (x < body.x + reach, x > body.x + body.w - reach);
        let (top, bottom) = (y < body.y + reach, y > body.y + body.h - reach);
        match (left, right, top, bottom) {
            (true, _, true, _) => Some(ResizeDirection::NorthWest),
            (true, _, _, true) => Some(ResizeDirection::SouthWest),
            (_, true, true, _) => Some(ResizeDirection::NorthEast),
            (_, true, _, true) => Some(ResizeDirection::SouthEast),
            _ => None,
        }
    }

    fn release_pointer(&mut self) {
        if std::mem::take(&mut self.pressing) {
            self.session.send(Input::Up { finger: POINTER });
        }
    }

    fn wheel(&mut self, delta: MouseScrollDelta) {
        if !self.over_phone() {
            return;
        }
        let at = self.layout.touch(self.pointer);
        let length = self.layout.screen.w.max(self.layout.screen.h);
        let (x, y) = match delta {
            MouseScrollDelta::LineDelta(x, y) => (x * NOTCH * length, y * NOTCH * length),
            MouseScrollDelta::PixelDelta(d) => (d.x as f32, d.y as f32),
        };
        let pace = self.settings.scroll_speed * if self.settings.reverse_scroll { -1.0 } else { 1.0 };
        if self.modifiers.control_key() {
            self.session.send(Input::Pinch { at, by: y / (NOTCH * length) * 0.2 });
        } else {
            self.session.send(Input::Scroll { at, by: self.layout.touch_delta((x * pace, y * pace)) });
        }
    }

    fn touch(&mut self, id: u64, phase: TouchPhase, position: (f32, f32)) {
        let at = self.layout.touch(position);
        match phase {
            TouchPhase::Started => {
                if !self.live() || self.settings_open || !self.layout.screen.contains(position) {
                    return;
                }
                let free = (0..FINGERS - 1).find(|f| !self.fingers.values().any(|used| used == f));
                if let Some(finger) = free {
                    self.fingers.insert(id, finger);
                    self.session.send(Input::Down { finger, at });
                }
            }
            TouchPhase::Moved => {
                if let Some(&finger) = self.fingers.get(&id) {
                    self.session.send(Input::Move { finger, at });
                }
            }
            TouchPhase::Ended | TouchPhase::Cancelled => {
                if let Some(finger) = self.fingers.remove(&id) {
                    self.session.send(Input::Up { finger });
                }
            }
        }
    }

    fn key(&mut self, events: &ActiveEventLoop, code: KeyCode, down: bool) {
        let plain = !self.modifiers.alt_key() && !self.modifiers.control_key() && !self.modifiers.super_key();
        let button = |button| Action::Phone(Input::Button(button));
        let gesture = |gesture| Action::Phone(Input::Gesture(gesture));
        let action = match code {
            KeyCode::F1 => button(Button::Home),
            KeyCode::F2 => gesture(Gesture::AppSwitcher),
            KeyCode::F3 => gesture(Gesture::ControlCenter),
            KeyCode::F4 => button(Button::Lock),
            KeyCode::F5 => Action::Retry,
            KeyCode::F6 => button(Button::Keyboard),
            KeyCode::F7 => gesture(Gesture::Search),
            KeyCode::F8 => gesture(Gesture::Notifications),
            KeyCode::F10 => Action::Control(Control::Rotate { clockwise: !self.look.orientation.is_landscape() }),
            KeyCode::F11 => Action::Fullscreen,
            KeyCode::F12 => Action::Screenshot,
            KeyCode::F9 => {
                if down && plain {
                    let toolbar = !self.settings.toolbar;
                    self.change_settings(Settings { toolbar, ..self.settings.clone() });
                }
                return;
            }
            KeyCode::Comma if down && self.modifiers.control_key() => return self.act(events, Action::Settings),
            KeyCode::Escape if down && self.settings_open => return self.act(events, Action::Settings),
            KeyCode::KeyV if down && self.modifiers.control_key() && !self.modifiers.alt_key() => {
                match self.clip() {
                    Some(clip) => self.session.send(Input::Paste(clip)),
                    None => self.send_key(code, down),
                }
                return;
            }
            _ => return self.send_key(code, down),
        };
        if down && plain {
            self.act(events, action);
        }
    }

    fn send_key(&self, code: KeyCode, down: bool) {
        if let Some(usage) = keys::usage(code, self.settings.control_is_command)
            && self.live()
            && (!down || !self.settings_open)
        {
            self.session.send(Input::Key { usage, down });
        }
    }

    fn clip(&mut self) -> Option<Clip> {
        if !self.settings.share_clipboard || !self.live() {
            return None;
        }
        let clipboard = self.clipboard.as_mut()?;
        if let Ok(text) = clipboard.get_text()
            && !text.is_empty()
        {
            return Some(Clip::Text(text));
        }
        let image = clipboard.get_image().ok()?;
        let png = encode_png(image.width as u32, image.height as u32, png::ColorType::Rgba, &image.bytes);
        png.ok().map(Clip::Png)
    }

    fn copy(&mut self, clip: Clip) {
        let Some(clipboard) = &mut self.clipboard else { return };
        let result = match clip {
            Clip::Text(text) => clipboard.set_text(text).map_err(anyhow::Error::from),
            Clip::Png(png) => decode_png(&png).and_then(|(width, height, pixels)| {
                let image =
                    arboard::ImageData { width: width as usize, height: height as usize, bytes: Cow::Owned(pixels) };
                Ok(clipboard.set_image(image)?)
            }),
        };
        match result {
            Ok(()) => self.notify("Copied from iPhone"),
            Err(error) => tracing::warn!("couldn't copy from the phone: {error:#}"),
        }
    }

    fn act(&mut self, events: &ActiveEventLoop, action: Action) {
        match action {
            Action::Phone(input) => self.session.send(input),
            Action::Control(control) => self.session.control(control),
            Action::Mute => self.change_settings(Settings { muted: !self.settings.muted, ..self.settings.clone() }),
            Action::Pin => {
                let always_on_top = !self.settings.always_on_top;
                self.change_settings(Settings { always_on_top, ..self.settings.clone() });
            }
            Action::Settings => {
                self.settings_open = !self.settings_open;
                if self.settings_open {
                    self.release_pointer();
                    self.session.send(Input::ReleaseKeys);
                    self.session.control(Control::Read);
                } else {
                    self.settings.save();
                }
            }
            Action::ForgetPhones => match crate::device::wifi::forget_all() {
                Ok(_) => self.notify("Forgotten. Connect by cable to use Wi-Fi again."),
                Err(error) => self.notify(format!("{error:#}")),
            },
            Action::Fullscreen => {
                self.look.fullscreen = !self.look.fullscreen;
                self.window.set_fullscreen(self.look.fullscreen.then_some(Fullscreen::Borderless(None)));
                self.resized(self.window.inner_size());
            }
            Action::Minimize => self.window.set_minimized(true),
            Action::Close => events.exit(),
            Action::Retry => self.session.restart(),
            Action::Pair => {
                if self.settings_open {
                    self.settings_open = false;
                    self.settings.save();
                }
                self.session.pair();
            }
            Action::Screenshot => match self.screenshot() {
                Ok(name) => self.notify(format!("Saved to {name}")),
                Err(error) => self.notify(format!("Couldn't save: {error:#}")),
            },
        }
        self.refresh_panels();
    }

    fn change_settings(&mut self, new: Settings) {
        let old = std::mem::replace(&mut self.settings, new);
        self.session.set_volume(volume(&self.settings));
        self.session.set_share_clipboard(self.settings.share_clipboard);
        if old.software_decoding != self.settings.software_decoding {
            self.session.set_software_decoding(self.settings.software_decoding);
        }
        if old.always_on_top != self.settings.always_on_top {
            self.window.set_window_level(level(self.settings.always_on_top));
        }
        if old.toolbar != self.settings.toolbar {
            self.look.toolbar = self.settings.toolbar;
            self.reshape();
        }
        self.refresh_panels();
    }

    fn screenshot(&mut self) -> Result<String> {
        let picture = self.picture.as_ref().context("there's no picture yet")?;
        let still = Still::new(picture, if picture.width > picture.height { 0 } else { self.layout.turns });
        let folder = dirs::picture_dir().or_else(dirs::home_dir).context("no Pictures folder")?.join("IConnect");
        std::fs::create_dir_all(&folder)?;
        let name = jiff::Zoned::now().strftime("iPhone %Y-%m-%d %H.%M.%S%.3f.png").to_string();
        std::fs::write(folder.join(&name), still.to_png()?)?;
        let folder = folder.file_name().unwrap_or_default().to_string_lossy().into_owned();
        Ok(format!("Pictures/{folder}"))
    }

    fn notify(&mut self, text: impl Into<String>) {
        self.notice = Some(Notice::new(text));
        self.refresh_panels();
    }

    fn refresh_panels(&mut self) {
        self.panels_stale = true;
        self.window.request_redraw();
    }

    fn resized(&mut self, size: PhysicalSize<u32>) {
        if size.width == 0 || size.height == 0 {
            return;
        }
        self.surface.resize(size.width, size.height);
        self.layout = self.look.fit((size.width as f32, size.height as f32));
        if !self.look.fullscreen {
            self.length = self.layout.screen.w.max(self.layout.screen.h);
            self.snap_at = Some(Instant::now() + Duration::from_millis(400));
        }
        self.refresh_panels();
    }

    fn reshape(&mut self) {
        let size = self.window.inner_size();
        if self.look.fullscreen || self.window.is_maximized() {
            return self.resized(size);
        }
        self.snap_at = None;
        let (w, h) = self.look.window_size(self.length);
        self.settings.screen_height = Some(self.length / self.look.scale);
        match self.window.request_inner_size(PhysicalSize::new(w as u32, h as u32)) {
            Some(size) => self.surface.resize(size.width, size.height),
            None => self.surface.resize(size.width, size.height),
        }
        let size = self.window.inner_size();
        self.layout = self.look.fit((size.width as f32, size.height as f32));
        self.refresh_panels();
    }

    fn snap(&mut self) {
        self.snap_at = None;
        let size = self.window.inner_size();
        let (w, h) = self.look.window_size(self.length);
        let off = (w - size.width as f32).abs().max((h - size.height as f32).abs());
        if off > 2.0 && !self.window.is_maximized() {
            self.reshape();
        }
        self.settings.screen_height = Some(self.length / self.look.scale);
    }

    fn draw(&mut self, events: &ActiveEventLoop) {
        if std::mem::take(&mut self.fresh_picture)
            && let Some(picture) = &self.picture
        {
            self.surface.painter.upload(picture);
        }
        if std::mem::take(&mut self.panels_stale) {
            self.run_panels(events);
        }
        let size = self.window.inner_size();
        let frame = Frame {
            size: [size.width, size.height],
            scale: self.look.scale,
            layout: &self.layout,
            show_video: self.picture.is_some() && !self.settings_open,
            brightness: if self.live() { 1.0 } else { 0.13 },
            opaque: self.look.fullscreen || !self.surface.see_through,
            panels: &self.panels,
        };
        match self.surface.draw(&frame, || self.window.pre_present_notify()) {
            None => {}
            Some(Duration::ZERO) => self.window.request_redraw(),
            Some(wait) => {
                let at = Instant::now() + wait;
                self.repaint_at = Some(self.repaint_at.map_or(at, |other| other.min(at)));
            }
        }
    }

    fn run_panels(&mut self, events: &ActiveEventLoop) {
        if self.notice.as_ref().is_some_and(|n| n.since.elapsed() > Notice::DURATION) {
            self.notice = None;
        }
        let input = self.egui_input.take_egui_input(&self.window);
        let phone = self.session.phone();
        let state = panel::State {
            status: &self.status,
            phone_name: phone.as_ref().map(|p| p.name.as_str()),
            muted: self.settings.muted,
            pinned: self.settings.always_on_top,
            fullscreen: self.look.fullscreen,
            notice: self.notice.as_ref(),
            settings_open: self.settings_open,
            landscape: self.look.orientation.is_landscape(),
        };
        let mut actions = Vec::new();
        let mut settings = self.settings.clone();
        let output = self.egui.run_ui(input, |ui| {
            actions.clear();
            if self.settings_open {
                let s = self.layout.screen;
                let scale = ui.ctx().pixels_per_point();
                let screen = egui::Rect::from_min_size(egui::pos2(s.x, s.y) / scale, egui::vec2(s.w, s.h) / scale);
                let info = settings::Info {
                    phone: phone.as_ref(),
                    appearance: self.session.appearance(),
                    live: self.status == Status::Live,
                };
                let corner = self.layout.screen_corner / scale;
                settings::show(ui, screen, corner, &mut settings, &info, &mut actions);
            }
            actions.extend(panel::show(ui, &self.layout, &state));
        });
        self.egui_input.handle_platform_output(&self.window, output.platform_output);
        self.surface.painter.update_textures(output.textures_delta);
        self.panels = self.egui.tessellate(output.shapes, output.pixels_per_point);
        if let Some(corner) = self.resize_corner() {
            self.window.set_cursor(CursorIcon::from(corner));
        }
        if let Some(root) = output.viewport_output.get(&egui::ViewportId::ROOT)
            && root.repaint_delay < Duration::from_secs(3600)
        {
            self.repaint_at = Some(Instant::now() + root.repaint_delay);
        }
        if settings != self.settings {
            self.change_settings(settings);
        }
        for action in actions {
            self.act(events, action);
        }
    }
}

fn volume(settings: &Settings) -> f32 {
    if settings.muted { 0.0 } else { settings.volume }
}

fn level(on_top: bool) -> WindowLevel {
    if on_top { WindowLevel::AlwaysOnTop } else { WindowLevel::Normal }
}

fn icon() -> Option<winit::window::Icon> {
    let (width, height, pixels) = decode_png(include_bytes!("../../assets/icon.png")).ok()?;
    winit::window::Icon::from_rgba(pixels, width, height).ok()
}

#[cfg(target_os = "linux")]
fn platform(attributes: winit::window::WindowAttributes, _plain: bool) -> winit::window::WindowAttributes {
    use winit::platform::{wayland::WindowAttributesExtWayland, x11::WindowAttributesExtX11};
    let attributes = WindowAttributesExtWayland::with_name(attributes, "iconnect", "iconnect");
    WindowAttributesExtX11::with_name(attributes, "iconnect", "iconnect")
}

#[cfg(windows)]
fn platform(attributes: winit::window::WindowAttributes, plain: bool) -> winit::window::WindowAttributes {
    use winit::platform::windows::WindowAttributesExtWindows;
    attributes.with_no_redirection_bitmap(!plain)
}
