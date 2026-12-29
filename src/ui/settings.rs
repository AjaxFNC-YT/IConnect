use egui::{Align, Color32, CornerRadius, Frame, Layout, Margin, RichText, Sense, Stroke, UiBuilder, Vec2, vec2};

use super::panel::{ACCENT, Action, FAINT, TEXT};
use crate::{
    config::Settings,
    device::{
        Phone,
        controls::{Appearance, Control, TEXT_SIZES},
    },
};

pub struct Info<'a> {
    pub phone: Option<&'a Phone>,
    pub appearance: Appearance,
    pub live: bool,
}

const CARD: Color32 = Color32::from_rgb(36, 36, 40);
const WIDTH: f32 = 380.0;

pub fn show(
    ui: &mut egui::Ui,
    screen: egui::Rect,
    corner: f32,
    settings: &mut Settings,
    info: &Info<'_>,
    actions: &mut Vec<Action>,
) {
    let inset = vec2(16.0, 14.0 + corner * 0.35);
    let space = screen.shrink2(inset);
    let area = egui::Rect::from_center_size(space.center(), vec2(space.width().min(WIDTH), space.height()));
    ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
        style(ui);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Settings").size(20.0).color(TEXT));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button(RichText::new("Done").color(Color32::WHITE)).clicked() {
                    actions.push(Action::Settings);
                }
            });
        });
        ui.add_space(6.0);
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            sections(ui, settings, info, actions);
        });
    });
}

fn sections(ui: &mut egui::Ui, settings: &mut Settings, info: &Info<'_>, actions: &mut Vec<Action>) {
    card(ui, "iPhone", |ui| {
        ui.add_enabled_ui(info.live, |ui| {
            row(ui, "Turn", |ui| {
                for (label, clockwise) in [("Right", true), ("Left", false)] {
                    if ui.button(label).clicked() {
                        actions.push(Action::Control(Control::Rotate { clockwise }));
                    }
                }
            });
            row(ui, "Appearance", |ui| {
                for (label, dark) in [("Dark", true), ("Light", false)] {
                    let on = info.appearance.dark == Some(dark);
                    if ui.add(egui::Button::new(label).selected(on)).clicked() && !on {
                        actions.push(Action::Control(Control::Dark(dark)));
                    }
                }
            });
            if let Some(mut size) = info.appearance.text_size {
                row(ui, "Text size", |ui| {
                    let slider = egui::Slider::new(&mut size, 0..=TEXT_SIZES.len() - 1).show_value(false);
                    if ui.add(slider).changed() {
                        actions.push(Action::Control(Control::TextSize(size)));
                    }
                });
            }
        });
    });
    card(ui, "Sound", |ui| {
        let mut on = !settings.muted;
        row(ui, "Play on this computer", |ui| switch(ui, &mut on));
        settings.muted = !on;
        ui.add_enabled_ui(on, |ui| {
            row(ui, "Volume", |ui| ui.add(egui::Slider::new(&mut settings.volume, 0.0..=1.0).show_value(false)));
        });
    });
    card(ui, "Mouse and keyboard", |ui| {
        row(ui, "Scroll speed", |ui| {
            ui.add(egui::Slider::new(&mut settings.scroll_speed, 0.25..=3.0).logarithmic(true).show_value(false))
        });
        row(ui, "Reverse scrolling", |ui| switch(ui, &mut settings.reverse_scroll));
        row(ui, "Ctrl works as Command", |ui| switch(ui, &mut settings.control_is_command));
        row(ui, "Share the clipboard", |ui| switch(ui, &mut settings.share_clipboard));
    });
    card(ui, "Window", |ui| {
        row(ui, "Keep on top", |ui| switch(ui, &mut settings.always_on_top));
        row(ui, "Toolbar (F9)", |ui| switch(ui, &mut settings.toolbar));
        let mut hardware = !settings.software_decoding;
        row(ui, "Decode on the graphics card", |ui| switch(ui, &mut hardware));
        settings.software_decoding = !hardware;
    });
    card(ui, "Connection", |ui| {
        let state = match info.phone {
            Some(phone) => {
                format!("{}, iOS {}, {}", phone.name, phone.ios, if phone.wireless { "Wi-Fi" } else { "USB" })
            }
            None => "No iPhone yet".into(),
        };
        ui.label(RichText::new(state).color(TEXT));
        ui.horizontal(|ui| {
            if ui.button("Reconnect (F5)").clicked() {
                actions.push(Action::Retry);
            }
            if ui.button("Pair over Wi-Fi").clicked() {
                actions.push(Action::Pair);
            }
        });
        ui.horizontal(|ui| {
            let forget = ui.button("Forget Wi-Fi phones");
            if forget.on_hover_text("They have to be paired or connected by cable again").clicked() {
                actions.push(Action::ForgetPhones);
            }
        });
    });
    ui.vertical_centered(|ui| {
        let version = concat!("IConnect ", env!("CARGO_PKG_VERSION"));
        ui.label(RichText::new(version).size(12.0).color(FAINT));
    });
}

fn style(ui: &mut egui::Ui) {
    let style = ui.style_mut();
    for font in style.text_styles.values_mut() {
        font.size = 14.0;
    }
    style.spacing.item_spacing = vec2(8.0, 9.0);
    style.spacing.button_padding = vec2(11.0, 5.0);
    style.spacing.slider_width = 130.0;
    style.interaction.selectable_labels = false;
    let visuals = &mut style.visuals;
    visuals.slider_trailing_fill = true;
    visuals.selection.bg_fill = ACCENT;
    visuals.selection.stroke = Stroke::new(1.0, Color32::WHITE);
    let states = &mut visuals.widgets;
    for (state, fill) in [(&mut states.inactive, 62), (&mut states.hovered, 78), (&mut states.active, 92)] {
        state.corner_radius = CornerRadius::same(9);
        state.bg_fill = Color32::from_gray(fill);
        state.weak_bg_fill = Color32::from_gray(fill);
        state.bg_stroke = Stroke::NONE;
        state.expansion = 0.0;
        state.fg_stroke.color = TEXT;
    }
}

fn card(ui: &mut egui::Ui, title: &str, contents: impl FnOnce(&mut egui::Ui)) {
    ui.label(RichText::new(title).size(12.5).color(FAINT));
    Frame::new().fill(CARD).corner_radius(12.0).inner_margin(Margin::symmetric(12, 10)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        contents(ui);
    });
    ui.add_space(6.0);
}

fn row<R>(ui: &mut egui::Ui, label: &str, control: impl FnOnce(&mut egui::Ui) -> R) {
    let size = vec2(ui.available_width(), 26.0);
    ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
        ui.label(RichText::new(label).color(TEXT));
        ui.with_layout(Layout::right_to_left(Align::Center), control);
    });
}

fn switch(ui: &mut egui::Ui, on: &mut bool) {
    let (rect, mut response) = ui.allocate_exact_size(Vec2::new(40.0, 24.0), Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, ui.is_enabled(), *on, ""));
    let slide = ui.ctx().animate_bool_responsive(response.id, *on);
    let radius = rect.height() / 2.0;
    let fill = Color32::from_gray(80).lerp_to_gamma(Color32::from_rgb(48, 209, 88), slide);
    ui.painter().rect_filled(rect, radius, fill);
    let x = egui::lerp(rect.left() + radius..=rect.right() - radius, slide);
    ui.painter().circle_filled(egui::pos2(x, rect.center().y), radius - 2.5, Color32::WHITE);
}
