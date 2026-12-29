use std::time::{Duration, Instant};

use egui::{Color32, CornerRadius, FontId, Pos2, Sense, Shape, Stroke, StrokeKind, Vec2, pos2, vec2};

use super::layout::{Layout, Rect};
use crate::{
    device::{
        Need, OLDEST_IOS, Step,
        controls::Control,
        input::{Button, Gesture, Input},
        wifi::PAIRING_PORT,
    },
    session::Status,
};

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Phone(Input),
    Mute,
    Screenshot,
    Pin,
    Fullscreen,
    Minimize,
    Close,
    Retry,
    Pair,
    Control(Control),
    Settings,
    ForgetPhones,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Icon {
    Home,
    Switcher,
    ControlCenter,
    Lock,
    VolumeUp,
    VolumeDown,
    Sound,
    SoundOff,
    Keyboard,
    Camera,
    Rotate,
    Settings,
    Pin,
    Expand,
    Shrink,
    Minimize,
    Close,
}

pub struct State<'a> {
    pub status: &'a Status,
    pub phone_name: Option<&'a str>,
    pub muted: bool,
    pub pinned: bool,
    pub fullscreen: bool,
    pub notice: Option<&'a Notice>,
    pub settings_open: bool,
    pub landscape: bool,
}

pub struct Notice {
    pub text: String,
    pub since: Instant,
}

impl Notice {
    pub const DURATION: Duration = Duration::from_millis(2200);

    pub fn new(text: impl Into<String>) -> Self {
        Self { text: text.into(), since: Instant::now() }
    }
}

pub(super) const TEXT: Color32 = Color32::from_rgb(242, 242, 247);
pub(super) const FAINT: Color32 = Color32::from_rgb(160, 160, 170);
pub(super) const ACCENT: Color32 = Color32::from_rgb(10, 132, 255);
const BAR: Color32 = Color32::from_rgba_premultiplied(24, 24, 27, 240);

pub fn show(ui: &mut egui::Ui, layout: &Layout, state: &State<'_>) -> Vec<Action> {
    let mut actions = Vec::new();
    let scale = ui.ctx().pixels_per_point();
    let points = |r: Rect| egui::Rect::from_min_size(pos2(r.x / scale, r.y / scale), vec2(r.w / scale, r.h / scale));
    if let Some(rect) = layout.toolbar {
        toolbar(ui, points(rect), state, &mut actions);
    }
    let screen = points(layout.screen);
    if *state.status != Status::Live && !state.settings_open {
        message(ui, screen, state, &mut actions);
    }
    if let Some(notice) = state.notice {
        show_notice(ui, screen, notice);
    }
    actions
}

type Tool<'a> = (Icon, &'a str, Action, bool, bool);

fn toolbar(ui: &mut egui::Ui, area: egui::Rect, state: &State<'_>, actions: &mut Vec<Action>) {
    let live = *state.status == Status::Live;
    let phone = |button| Action::Phone(Input::Button(button));
    let gesture = |gesture| Action::Phone(Input::Gesture(gesture));
    let turn = Action::Control(Control::Rotate { clockwise: !state.landscape });
    let sound =
        if state.muted { (Icon::SoundOff, "Hear the iPhone here") } else { (Icon::Sound, "Mute on this computer") };
    let size =
        if state.fullscreen { (Icon::Shrink, "Leave full screen (F11)") } else { (Icon::Expand, "Full screen (F11)") };
    let groups: [&[Tool<'_>]; 3] = [
        &[
            (Icon::Home, "Home (F1)", phone(Button::Home), true, false),
            (Icon::Switcher, "Open apps (F2)", gesture(Gesture::AppSwitcher), true, false),
            (Icon::ControlCenter, "Control Center (F3)", gesture(Gesture::ControlCenter), true, false),
            (Icon::Lock, "Lock or wake (F4)", phone(Button::Lock), true, false),
            (Icon::Rotate, "Turn the iPhone (F10)", turn, true, false),
        ],
        &[
            (Icon::VolumeUp, "Volume up", phone(Button::VolumeUp), true, false),
            (Icon::VolumeDown, "Volume down", phone(Button::VolumeDown), true, false),
            (sound.0, sound.1, Action::Mute, false, false),
            (Icon::Keyboard, "On-screen keyboard (F6)", phone(Button::Keyboard), true, false),
            (Icon::Camera, "Screenshot (F12)", Action::Screenshot, true, false),
        ],
        &[
            (Icon::Settings, "Settings (Ctrl+comma)", Action::Settings, false, state.settings_open),
            (Icon::Pin, "Keep on top", Action::Pin, false, state.pinned),
            (size.0, size.1, Action::Fullscreen, false, false),
            (Icon::Minimize, "Minimize", Action::Minimize, false, false),
            (Icon::Close, "Close", Action::Close, false, false),
        ],
    ];
    let count: usize = groups.iter().map(|g| g.len()).sum();
    let separators = (groups.len() - 1) as f32;
    let (margin, gap) = (5.0, 11.0);
    let height = ((area.height() - 2.0 * margin - separators * gap) / count as f32).min(area.width() - 2.0 * margin);
    let total = height * count as f32 + separators * gap + 2.0 * margin;
    let bar = egui::Rect::from_center_size(area.center(), vec2(area.width(), total));
    let painter = ui.painter().clone();
    painter.rect(bar, 14.0, BAR, Stroke::new(1.0, Color32::from_white_alpha(22)), StrokeKind::Inside);

    let mut y = bar.top() + margin;
    for (n, group) in groups.into_iter().enumerate() {
        if n > 0 {
            let line = y + gap / 2.0;
            painter.hline(bar.x_range().shrink(11.0), line, Stroke::new(1.0, Color32::from_white_alpha(26)));
            y += gap;
        }
        for (icon, label, action, needs_phone, on) in group {
            let cell =
                egui::Rect::from_min_size(pos2(bar.left() + margin, y), vec2(bar.width() - 2.0 * margin, height));
            y += height;
            let usable = live || !needs_phone;
            let sense = if usable { Sense::click() } else { Sense::hover() };
            let response = ui.interact(cell, ui.scope_id().with(*icon as u8), sense).on_hover_text(*label);
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, usable, *label));
            let hovered = usable && response.hovered();
            if *on {
                painter.rect_filled(cell.shrink(1.0), 9.0, ACCENT);
            } else if hovered {
                let red = matches!(icon, Icon::Close);
                let fill = if red { Color32::from_rgb(215, 50, 45) } else { Color32::from_white_alpha(28) };
                painter.rect_filled(cell.shrink(1.0), 9.0, fill);
            }
            let pressed = response.is_pointer_button_down_on();
            let color = match (usable, hovered || *on) {
                (false, _) => Color32::from_gray(80),
                (_, true) => Color32::WHITE,
                _ => Color32::from_gray(205),
            };
            let size = cell.size().min_elem().min(34.0) * if pressed { 0.5 } else { 0.56 };
            draw(&painter, *icon, egui::Rect::from_center_size(cell.center(), Vec2::splat(size)), color);
            if response.clicked() {
                actions.push(action.clone());
            }
        }
    }
}

fn draw(painter: &egui::Painter, icon: Icon, rect: egui::Rect, color: Color32) {
    let unit = rect.width() / 24.0;
    let at = |x: f32, y: f32| rect.min + vec2(x, y) * unit;
    let stroke = Stroke::new((2.0 * unit).max(1.2), color);
    let line = |points: &[(f32, f32)]| {
        painter.add(Shape::line(points.iter().map(|(x, y)| at(*x, *y)).collect(), stroke));
    };
    let frame = |x0: f32, y0: f32, x1: f32, y1: f32, r: f32| {
        painter.rect_stroke(egui::Rect::from_min_max(at(x0, y0), at(x1, y1)), r * unit, stroke, StrokeKind::Middle);
    };
    let block = |x0: f32, y0: f32, x1: f32, y1: f32, r: f32| {
        painter.rect_filled(egui::Rect::from_min_max(at(x0, y0), at(x1, y1)), r * unit, color);
    };
    let arc = |cx: f32, cy: f32, r: f32, from: f32, to: f32| {
        let steps = 14;
        let points = (0..=steps).map(|i| {
            let angle = (from + (to - from) * i as f32 / steps as f32).to_radians();
            at(cx + r * angle.cos(), cy + r * angle.sin())
        });
        painter.add(Shape::line(points.collect(), stroke));
    };
    let speaker = |shift: f32| {
        let points = [(4.0, 9.0), (7.5, 9.0), (12.0, 5.0), (12.0, 19.0), (7.5, 15.0), (4.0, 15.0)];
        painter.add(Shape::closed_line(points.iter().map(|(x, y)| at(x + shift, *y)).collect(), stroke));
    };
    match icon {
        Icon::Home => {
            line(&[(3.0, 11.0), (12.0, 3.5), (21.0, 11.0)]);
            line(&[(5.5, 9.5), (5.5, 20.5), (18.5, 20.5), (18.5, 9.5)]);
        }
        Icon::Switcher => {
            frame(3.0, 7.0, 14.0, 21.0, 2.5);
            line(&[(8.0, 3.0), (18.5, 3.0), (20.5, 5.0), (20.5, 17.0)]);
        }
        Icon::ControlCenter => {
            frame(2.5, 4.0, 21.5, 11.0, 3.5);
            frame(2.5, 14.0, 21.5, 21.0, 3.5);
            painter.circle_filled(at(6.2, 7.5), 1.9 * unit, color);
            painter.circle_filled(at(17.8, 17.5), 1.9 * unit, color);
        }
        Icon::Lock => {
            arc(12.0, 13.0, 8.0, -55.0, 235.0);
            line(&[(12.0, 2.5), (12.0, 11.5)]);
        }
        Icon::VolumeUp | Icon::VolumeDown => {
            speaker(-1.5);
            line(&[(14.5, 12.0), (22.0, 12.0)]);
            if icon == Icon::VolumeUp {
                line(&[(18.25, 8.25), (18.25, 15.75)]);
            }
        }
        Icon::Sound => {
            speaker(-1.0);
            arc(11.5, 12.0, 4.0, -45.0, 45.0);
            arc(11.5, 12.0, 8.5, -45.0, 45.0);
        }
        Icon::SoundOff => {
            speaker(-1.0);
            line(&[(15.5, 9.0), (21.5, 15.0)]);
            line(&[(21.5, 9.0), (15.5, 15.0)]);
        }
        Icon::Keyboard => {
            frame(2.0, 5.0, 22.0, 19.0, 3.0);
            for x in [6.0, 10.0, 14.0, 18.0] {
                block(x - 1.0, 8.5, x + 1.0, 10.5, 0.5);
            }
            block(7.0, 13.8, 17.0, 15.6, 0.8);
        }
        Icon::Camera => {
            line(&[(8.0, 6.5), (9.5, 3.8), (14.5, 3.8), (16.0, 6.5)]);
            frame(2.0, 6.5, 22.0, 20.0, 3.0);
            painter.circle_stroke(at(12.0, 13.0), 3.6 * unit, stroke);
        }
        Icon::Rotate => {
            frame(3.0, 9.0, 13.0, 22.0, 2.2);
            arc(11.5, 12.5, 9.0, -92.0, -5.0);
            line(&[(17.5, 9.0), (20.6, 12.6), (23.2, 8.7)]);
        }
        Icon::Settings => {
            for (y, knob) in [(5.5, 15.5), (12.0, 8.0), (18.5, 14.0)] {
                line(&[(3.0, y), (knob - 2.6, y)]);
                line(&[(knob + 2.6, y), (21.0, y)]);
                painter.circle_stroke(at(knob, y), 2.6 * unit, stroke);
            }
        }
        Icon::Pin => {
            line(&[(8.0, 3.0), (16.0, 3.0)]);
            line(&[(9.5, 3.0), (9.5, 10.0), (6.0, 14.0), (18.0, 14.0), (14.5, 10.0), (14.5, 3.0)]);
            line(&[(12.0, 14.0), (12.0, 21.5)]);
        }
        Icon::Expand => {
            for (x, y, dx, dy) in
                [(3.5, 3.5, 5.5, 5.5), (20.5, 3.5, -5.5, 5.5), (3.5, 20.5, 5.5, -5.5), (20.5, 20.5, -5.5, -5.5)]
            {
                line(&[(x + dx, y), (x, y), (x, y + dy)]);
            }
        }
        Icon::Shrink => {
            for (x, y, dx, dy) in
                [(9.0, 9.0, -6.0, -6.0), (15.0, 9.0, 6.0, -6.0), (9.0, 15.0, -6.0, 6.0), (15.0, 15.0, 6.0, 6.0)]
            {
                line(&[(x + dx, y), (x, y), (x, y + dy)]);
            }
        }
        Icon::Minimize => line(&[(4.5, 12.0), (19.5, 12.0)]),
        Icon::Close => {
            line(&[(5.5, 5.5), (18.5, 18.5)]);
            line(&[(18.5, 5.5), (5.5, 18.5)]);
        }
    }
}

fn describe(status: &Status, phone: Option<&str>) -> (String, String, bool) {
    let phone = phone.unwrap_or("your iPhone");
    let (title, body, busy): (&str, String, bool) = match status {
        Status::Live => return Default::default(),
        Status::Searching => ("Looking for your iPhone", String::new(), true),
        Status::Working(step) => match step {
            Step::Tunnel => ("Connecting", format!("Opening a secure connection to {phone}."), true),
            Step::DownloadImage => (
                "One-time setup",
                "Downloading Apple's developer tools for the phone (about 20 MB). Later starts skip this.".into(),
                true,
            ),
            Step::InstallImage => {
                ("Getting the iPhone ready", "Needed after each restart of the phone. Keep it unlocked.".into(), true)
            }
            Step::Screen => ("Starting the screen", String::new(), true),
        },
        Status::Need(need) => match need {
            Need::PlugIn => (
                "Plug in your iPhone",
                "Or connect over Wi-Fi, with both on the same network. That takes a one-time pairing, unless it was connected by cable before."
                    .into(),
                true,
            ),
            Need::PickComputer => (
                "Pick this computer on your iPhone",
                format!(
                    "On the same Wi-Fi, open Settings > Privacy & Security > Developer Mode and tap {:?} under Other Devices.\n\nIf nothing happens, a firewall on this computer may be blocking port {PAIRING_PORT} (TCP).",
                    crate::config::computer_name()
                ),
                true,
            ),
            Need::TypeCode(code) => {
                let (left, right) = code.split_at_checked(3).unwrap_or((code, ""));
                return (format!("{left} {right}"), "Type this code on your iPhone.".into(), false);
            }
            Need::UsbService if cfg!(windows) => (
                "Apple Devices is missing",
                "Install Apple Devices from the Microsoft Store (or iTunes) and open it once. Windows needs it to talk to iPhones by cable."
                    .into(),
                false,
            ),
            Need::UsbService => (
                "usbmuxd isn't running",
                "Linux needs it to talk to iPhones by cable. Install the usbmuxd package, then plug the phone in again.".into(),
                false,
            ),
            Need::Unlock => ("Unlock your iPhone", "Enter the passcode on the phone. This continues by itself.".into(), true),
            Need::Trust => {
                ("Tap Trust on your iPhone", "Then enter the passcode there. You only do this once.".into(), true)
            }
            Need::TrustDeclined => (
                "The iPhone said no",
                "Don't Trust was tapped on the phone. Ask again, and tap Trust this time.".into(),
                false,
            ),
            Need::DeveloperMode => (
                "Turn on Developer Mode",
                "On the iPhone, open Settings > Privacy & Security > Developer Mode, switch it on and let the phone restart. You only do this once."
                    .into(),
                true,
            ),
            Need::NewerIos(version) => (
                "This iPhone needs an update",
                format!("It runs iOS {version}. Showing the screen takes iOS {OLDEST_IOS} or newer."),
                false,
            ),
            Need::EndCall => {
                ("The iPhone is on a call", "iOS doesn't share the screen during calls. It returns afterwards.".into(), true)
            }
        },
        Status::Paused => {
            ("The screen is off", "Press Lock in the toolbar, or wake the phone, to carry on.".into(), true)
        }
        Status::Retrying(reason) => ("Couldn't connect", format!("Trying again. The reason was: {reason}"), true),
    };
    (title.into(), body, busy)
}

fn message(ui: &mut egui::Ui, screen: egui::Rect, state: &State<'_>, actions: &mut Vec<Action>) {
    let (title, body, busy) = describe(state.status, state.phone_name);
    let zoom = (screen.width().min(screen.height()) / 340.0).clamp(0.55, 1.25);
    let width = (screen.width() - 44.0 * zoom).min(340.0 * zoom);
    let painter = ui.painter().clone();
    let text = |text: String, size: f32, color| {
        let mut job = egui::text::LayoutJob::simple(text, FontId::proportional(size * zoom), color, width);
        job.halign = egui::Align::Center;
        painter.layout_job(job)
    };
    let code = matches!(state.status, Status::Need(Need::TypeCode(_)));
    let title = text(title, if code { 44.0 } else { 21.0 }, TEXT);
    let body = text(body, 14.0, FAINT);
    let button = match state.status {
        Status::Need(Need::PlugIn | Need::UsbService) => Some(("Connect without a cable", Action::Pair)),
        Status::Need(Need::PickComputer | Need::TypeCode(_)) => Some(("Cancel", Action::Retry)),
        Status::Need(Need::TrustDeclined) | Status::Retrying(_) => Some(("Try again", Action::Retry)),
        _ => None,
    };
    let (spinner, gap) = (26.0 * zoom, 12.0 * zoom);
    let height = title.size().y
        + gap
        + body.size().y
        + if busy { spinner + 2.0 * gap } else { 0.0 }
        + if button.is_some() { 36.0 * zoom + 2.0 * gap } else { 0.0 };
    let middle = screen.center().x;
    let mut y = screen.center().y - height / 2.0;
    if busy {
        spin(ui, pos2(middle, y + spinner / 2.0), spinner / 2.0);
        y += spinner + 2.0 * gap;
    }
    let title_height = title.size().y;
    painter.galley(pos2(middle, y), title, TEXT);
    y += title_height + gap;
    let body_height = body.size().y;
    painter.galley(pos2(middle, y), body, FAINT);
    y += body_height + 2.0 * gap;
    if let Some((label, action)) = button {
        let font = FontId::proportional(14.0 * zoom);
        let label = painter.layout_no_wrap(label.into(), font, Color32::WHITE);
        let size = vec2((label.size().x + 36.0 * zoom).max(130.0 * zoom), 36.0 * zoom);
        let rect = egui::Rect::from_center_size(pos2(middle, y + 18.0 * zoom), size);
        let response = ui.interact(rect, ui.scope_id().with("retry"), Sense::click());
        let fill = if response.hovered() { Color32::from_rgb(60, 156, 255) } else { ACCENT };
        painter.rect_filled(rect, CornerRadius::same((18.0 * zoom) as u8), fill);
        painter.galley(rect.center() - label.size() / 2.0, label, Color32::WHITE);
        if response.clicked() {
            actions.push(action);
        }
    }
}

fn spin(ui: &egui::Ui, centre: Pos2, radius: f32) {
    let step = (ui.input(|i| i.time) * 12.0) as i32;
    for i in 0..8 {
        let angle = i as f32 / 8.0 * std::f32::consts::TAU;
        let direction = vec2(angle.sin(), -angle.cos());
        let age = (step - i).rem_euclid(8) as f32 / 8.0;
        let color = Color32::from_white_alpha((230.0 * (1.0 - age * 0.85)) as u8);
        let ends = [centre + direction * radius * 0.5, centre + direction * radius];
        ui.painter().line_segment(ends, Stroke::new(radius * 0.17, color));
    }
    ui.ctx().request_repaint_after(Duration::from_millis(83));
}

fn show_notice(ui: &egui::Ui, screen: egui::Rect, notice: &Notice) {
    let age = notice.since.elapsed();
    let Some(left) = Notice::DURATION.checked_sub(age) else { return };
    let fade = (left.as_secs_f32() / 0.25).min(1.0);
    let painter = ui.painter();
    let color = TEXT.gamma_multiply(fade);
    let galley = painter.layout(notice.text.clone(), FontId::proportional(13.5), color, screen.width() - 60.0);
    let size = galley.size() + vec2(28.0, 16.0);
    let rect = egui::Rect::from_center_size(pos2(screen.center().x, screen.bottom() - 46.0 - size.y / 2.0), size);
    painter.rect_filled(rect, size.y.min(36.0) / 2.0, BAR.gamma_multiply(fade));
    painter.galley(rect.min + vec2(14.0, 8.0), galley, color);
    let next =
        if left > Duration::from_millis(250) { left - Duration::from_millis(250) } else { Duration::from_millis(16) };
    ui.ctx().request_repaint_after(next);
}
