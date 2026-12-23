//! the small window that stays above others: its place, moving it and pulling it larger
use super::App;
use crate::gfx::Rect;
use crate::player::Mode;
use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::Dwm::{
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DEFAULT, DWMWCP_ROUND, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromRect,
    MonitorFromWindow,
};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// the small window, in drawing units: its first width, how small it may get, and how near an edge pulls it larger
const MINI: f32 = 460.0;
const MINI_LEAST: f32 = 240.0;
const MINI_EDGE: f32 = 14.0;

impl App {
    /// minimizing while something plays keeps it in view; true when that happened
    pub fn minimize(&mut self) -> bool {
        let playing = self.player.as_ref().is_some_and(|p| p.mode == Mode::Film && !p.paused);
        if self.mini || !playing {
            if self.is_film() && !self.player.as_ref().is_some_and(|p| p.paused) {
                self.toggle_pause(); // nobody sees it now
            }
            return false;
        }
        self.set_mini(true);
        true
    }

    pub fn set_mini(&mut self, mini: bool) {
        if mini == self.mini || (mini && !self.is_film()) {
            return;
        }
        let round = if mini { DWMWCP_ROUND } else { DWMWCP_DEFAULT };
        if mini {
            self.was_full = self.full;
            self.set_full(false);
        }
        self.mini = mini;
        unsafe {
            let style = GetWindowLongPtrW(self.window, GWL_STYLE);
            let frame = (WS_OVERLAPPEDWINDOW.0 | WS_MAXIMIZE.0) as isize;
            let _ = DwmSetWindowAttribute(
                self.window,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &round as *const _ as *const _,
                4,
            );
            if mini {
                self.windowed.length = size_of::<WINDOWPLACEMENT>() as u32;
                let _ = GetWindowPlacement(self.window, &mut self.windowed);
                let place = self.mini_place();
                SetWindowLongPtrW(self.window, GWL_STYLE, style & !frame | WS_POPUP.0 as isize);
                let (w, h) = (place.right - place.left, place.bottom - place.top);
                let _ = SetWindowPos(
                    self.window,
                    Some(HWND_TOPMOST),
                    place.left,
                    place.top,
                    w,
                    h,
                    SWP_FRAMECHANGED | SWP_NOACTIVATE,
                );
            } else {
                let mut place = RECT::default();
                let _ = GetWindowRect(self.window, &mut place);
                self.settings.set(
                    "pip_bounds",
                    vec![
                        place.left,
                        place.top,
                        place.right - place.left,
                        place.bottom - place.top,
                    ]
                    .into(),
                );
                SetWindowLongPtrW(
                    self.window,
                    GWL_STYLE,
                    style & !(WS_POPUP.0 as isize) | WS_OVERLAPPEDWINDOW.0 as isize,
                );
                let _ = SetWindowPlacement(self.window, &self.windowed);
                let _ = SetWindowPos(
                    self.window,
                    Some(HWND_NOTOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE,
                );
            }
        }
        self.video = Rect::default();
        self.dirty = true;
        self.place_video();
        self.show_controls();
        if !mini && self.was_full && self.is_film() {
            self.set_full(true);
        }
    }

    /// where the small window was last time, or the bottom right corner of the screen
    fn mini_place(&self) -> RECT {
        let last: Vec<i32> = self
            .settings
            .list("pip_bounds")
            .iter()
            .filter_map(|n| n.as_i64())
            .map(|n| n as i32)
            .collect();
        if let [x, y, w, h] = last[..] {
            let place = RECT {
                left: x,
                top: y,
                right: x + w,
                bottom: y + h,
            };
            // that screen may be gone by now
            if w > 0 && h > 0 && !unsafe { MonitorFromRect(&place, MONITOR_DEFAULTTONULL) }.is_invalid() {
                return place;
            }
        }
        let mut screen = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let _ = unsafe { GetMonitorInfoW(MonitorFromWindow(self.window, MONITOR_DEFAULTTONEAREST), &mut screen) };
        let px = |units: f32| (units * self.canvas().scale) as i32;
        let (right, bottom) = (screen.rcWork.right - px(20.0), screen.rcWork.bottom - px(20.0));
        RECT {
            left: right - px(MINI),
            top: bottom - px(MINI * 9.0 / 16.0),
            right,
            bottom,
        }
    }

    pub fn grab(&mut self, x: i32, y: i32) {
        let (mut mouse, mut window) = (POINT { x, y }, RECT::default());
        unsafe {
            let _ = ClientToScreen(self.host, &mut mouse);
            let _ = GetWindowRect(self.window, &mut window);
            SetCapture(self.host);
        }
        self.grip = Some(Grip {
            mouse: (mouse.x, mouse.y),
            window,
            corner: self.corner(x, y),
            moved: false,
        });
    }

    /// the corner of the small window nearest to the mouse, when the mouse is at an edge
    pub fn corner(&self, x: i32, y: i32) -> Option<(bool, bool)> {
        let ((x, y), area) = (self.units(x, y), self.canvas().area());
        let edge = x < MINI_EDGE || y < MINI_EDGE || x > area.0 - MINI_EDGE || y > area.1 - MINI_EDGE;
        (self.mini && edge).then_some((x > area.0 / 2.0, y > area.1 / 2.0))
    }

    pub(super) fn pull(&mut self, x: i32, y: i32) {
        let mut mouse = POINT { x, y };
        let _ = unsafe { ClientToScreen(self.host, &mut mouse) };
        let least = (MINI_LEAST * self.canvas().scale) as i32;
        let Some(grip) = &mut self.grip else { return };
        let (dx, dy) = (mouse.x - grip.mouse.0, mouse.y - grip.mouse.1);
        if !grip.moved && dx.abs() + dy.abs() < 5 {
            return; // an unsteady click
        }
        grip.moved = true;
        let old = grip.window;
        let (w, h) = (old.right - old.left, old.bottom - old.top);
        let (left, top, w, h) = match grip.corner {
            None => (old.left + dx, old.top + dy, w, h),
            Some((right, bottom)) => {
                // the shape stays; the opposite corner stays where it is
                let wide = (if right { w + dx } else { w - dx }).max(least);
                let high = wide * h / w.max(1);
                (
                    if right { old.left } else { old.right - wide },
                    if bottom { old.top } else { old.bottom - high },
                    wide,
                    high,
                )
            }
        };
        let _ = unsafe { SetWindowPos(self.window, None, left, top, w, h, SWP_NOACTIVATE | SWP_NOZORDER) };
        self.video = Rect::default();
        self.dirty = true;
        self.place_video();
    }

    /// a click that didn't move the small window makes it large again
    pub fn let_go(&mut self) {
        let _ = unsafe { ReleaseCapture() };
        if self.grip.take().is_some_and(|grip| !grip.moved) {
            self.set_mini(false);
        }
    }
}

/// a hand on the small window: moving it, or pulling one of its corners
pub(super) struct Grip {
    pub(super) mouse: (i32, i32),
    pub(super) window: RECT,
    /// the corner being pulled: left or right, top or bottom
    pub(super) corner: Option<(bool, bool)>,
    pub(super) moved: bool,
}
