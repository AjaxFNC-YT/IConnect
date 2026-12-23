use crate::{device::input::Point, session::Orientation};

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn contains(&self, (x, y): (f32, f32)) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.w && y < self.y + self.h
    }

    fn inset(&self, by: f32) -> Self {
        Self { x: self.x + by, y: self.y + by, w: self.w - 2.0 * by, h: self.h - 2.0 * by }
    }
}

const BEZEL: f32 = 0.032;
const CORNER: f32 = 0.14;
const TOOLBAR: f32 = 46.0;
const GAP: f32 = 8.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    pub aspect: f32,
    pub orientation: Orientation,
    pub toolbar: bool,
    pub fullscreen: bool,
    pub scale: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Layout {
    pub body: Rect,
    pub screen: Rect,
    pub toolbar: Option<Rect>,
    pub body_corner: f32,
    pub screen_corner: f32,
    pub turns: u32,
}

impl Orientation {
    pub fn turns(self) -> u32 {
        match self {
            Self::Portrait => 0,
            Self::LandscapeLeft => 1,
            Self::UpsideDown => 2,
            Self::LandscapeRight => 3,
        }
    }

    pub fn is_landscape(self) -> bool {
        self.turns() % 2 == 1
    }
}

impl Look {
    fn screen_aspect(&self) -> f32 {
        if self.orientation.is_landscape() { 1.0 / self.aspect } else { self.aspect }
    }

    fn toolbar_width(&self) -> f32 {
        if self.toolbar { (TOOLBAR + GAP) * self.scale } else { 0.0 }
    }

    pub fn window_size(&self, length: f32) -> (f32, f32) {
        let aspect = self.screen_aspect();
        let (w, h) = if aspect > 1.0 { (length, length / aspect) } else { (length * aspect, length) };
        let bezel = 2.0 * BEZEL * w.min(h);
        ((w + bezel + self.toolbar_width()).round(), (h + bezel).round())
    }

    pub fn fit(&self, (width, height): (f32, f32)) -> Layout {
        let aspect = self.screen_aspect();
        let bezel = if self.fullscreen { 0.0 } else { BEZEL };
        let free = (width - self.toolbar_width()).max(1.0);
        let short = aspect.min(1.0);
        let (body_w, body_h) = (aspect + 2.0 * bezel * short, 1.0 + 2.0 * bezel * short);
        let screen_h = (free / body_w).min(height / body_h).max(1.0);
        let (w, h) = (body_w * screen_h, body_h * screen_h);
        let body = Rect { x: ((free - w) / 2.0).max(0.0).floor(), y: ((height - h) / 2.0).max(0.0).floor(), w, h };
        let edge = bezel * short * screen_h;
        let screen = body.inset(edge);
        let corner = if self.fullscreen { 0.0 } else { CORNER * short * screen_h };
        let toolbar = self.toolbar.then(|| {
            let x = if self.fullscreen { width - TOOLBAR * self.scale } else { body.x + body.w + GAP * self.scale };
            Rect { x, y: body.y, w: TOOLBAR * self.scale, h: body.h }
        });
        Layout {
            body,
            screen,
            toolbar,
            body_corner: if self.fullscreen { 0.0 } else { corner + edge },
            screen_corner: corner,
            turns: self.orientation.turns(),
        }
    }
}

impl Layout {
    pub fn touch(&self, (x, y): (f32, f32)) -> Point {
        let u = ((x - self.screen.x) / self.screen.w).clamp(0.0, 1.0);
        let v = ((y - self.screen.y) / self.screen.h).clamp(0.0, 1.0);
        let (x, y) = match self.turns {
            0 => (u, v),
            1 => (v, 1.0 - u),
            2 => (1.0 - u, 1.0 - v),
            _ => (1.0 - v, u),
        };
        ((x * 65535.0).round() as u16, (y * 65535.0).round() as u16)
    }

    pub fn touch_delta(&self, (dx, dy): (f32, f32)) -> (f32, f32) {
        let (u, v) = (dx / self.screen.w * 65535.0, dy / self.screen.h * 65535.0);
        match self.turns {
            0 => (u, v),
            1 => (v, -u),
            2 => (-u, -v),
            _ => (-v, u),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn look(orientation: Orientation) -> Look {
        Look { aspect: 1179.0 / 2556.0, orientation, toolbar: true, fullscreen: false, scale: 1.5 }
    }

    #[test]
    fn a_window_made_for_the_phone_fits_it_exactly() {
        for orientation in [Orientation::Portrait, Orientation::LandscapeLeft] {
            let look = look(orientation);
            let size = look.window_size(1000.0);
            let layout = look.fit(size);
            let longer = layout.screen.w.max(layout.screen.h);
            assert!((longer - 1000.0).abs() < 2.0, "{longer}");
            let toolbar = layout.toolbar.unwrap();
            assert!((toolbar.x + toolbar.w - size.0).abs() < 3.0);
        }
    }

    #[test]
    fn nothing_ever_leaves_the_window() {
        for orientation in [Orientation::Portrait, Orientation::LandscapeRight] {
            for size in [(300.0, 300.0), (3000.0, 400.0), (400.0, 3000.0), (90.0, 90.0)] {
                for fullscreen in [false, true] {
                    let layout = Look { fullscreen, ..look(orientation) }.fit(size);
                    let body = layout.body;
                    assert!(body.x >= 0.0 && body.y >= 0.0, "{size:?} {body:?}");
                    assert!(body.x + body.w <= size.0 + 1.0 && body.y + body.h <= size.1 + 1.0, "{size:?} {body:?}");
                }
            }
        }
    }

    #[test]
    fn touches_follow_the_picture_when_the_phone_turns() {
        for (orientation, u, v) in [
            (Orientation::Portrait, 0.0, 0.0),
            (Orientation::LandscapeLeft, 1.0, 0.0),
            (Orientation::UpsideDown, 1.0, 1.0),
            (Orientation::LandscapeRight, 0.0, 1.0),
        ] {
            let look = look(orientation);
            let layout = look.fit(look.window_size(1000.0));
            let s = layout.screen;
            assert_eq!(layout.touch((s.x + u * s.w, s.y + v * s.h)), (0, 0), "{orientation:?}");
            let far = layout.touch((s.x + (1.0 - u) * s.w, s.y + (1.0 - v) * s.h));
            assert_eq!(far, (65535, 65535), "{orientation:?}");
        }
    }

    #[test]
    fn deltas_agree_with_positions() {
        for orientation in [Orientation::Portrait, Orientation::LandscapeLeft, Orientation::LandscapeRight] {
            let look = look(orientation);
            let layout = look.fit(look.window_size(1000.0));
            let middle = (layout.screen.x + layout.screen.w / 2.0, layout.screen.y + layout.screen.h / 2.0);
            let (a, b) = (layout.touch(middle), layout.touch((middle.0 + 10.0, middle.1 + 20.0)));
            let by = layout.touch_delta((10.0, 20.0));
            assert!((b.0 as f32 - a.0 as f32 - by.0).abs() < 2.0 && (b.1 as f32 - a.1 as f32 - by.1).abs() < 2.0);
        }
    }
}
