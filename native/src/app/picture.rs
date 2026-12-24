//! where the video, its controls and the picture above the timeline are, also full screen
use super::{App, HIDE_TIMER, SLIDE, Slide};
use crate::frames::{self, Spot};
use crate::gfx::Rect;
use crate::player::Mode;
use crate::{nas, page};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const CONTROLS_STAY: Duration = Duration::from_millis(2500);

impl App {
    fn target(&self) -> Option<Rect> {
        let player = self.player.as_ref()?;
        // a clip shows up with its first frame; a film may start black
        if player.mode == Mode::Clip && !player.showing {
            return None;
        }
        let area = self.canvas().area();
        let big = self.mini || self.full && !player.in_credits;
        if let Some(peek) = &self.peek {
            return (peek.since.elapsed().as_secs_f32() >= page::GROW).then(|| page::card_picture(peek.card));
        }
        Some(if big {
            Rect::new(0.0, 0.0, area.0, area.1)
        } else {
            page::video_place(area)
        })
    }

    pub fn place_video(&mut self) {
        let Some(target) = self.target() else {
            self.slide = None;
            self.video = Rect::default();
            let _ = unsafe { ShowWindow(self.host, SW_HIDE) };
            let _ = unsafe { ShowWindow(self.bar, SW_HIDE) };
            self.place_frame();
            return;
        };
        if target != self.video {
            // only the credits slide; going full screen or resizing the window is instant
            let slides = self.full && !self.mini && self.video.w > 0.0;
            self.slide = slides.then(|| Slide {
                from: self.current_place(),
                since: Instant::now(),
            });
            self.video = target;
        }
        self.move_video();
    }

    fn current_place(&self) -> Rect {
        match &self.slide {
            Some(slide) => {
                let t = (slide.since.elapsed().as_secs_f32() / SLIDE).min(1.0);
                slide.from.toward(self.video, 1.0 - (1.0 - t).powi(3))
            }
            None => self.video,
        }
    }

    pub(super) fn move_video(&mut self) {
        let place = self.current_place();
        // a clip lets the mouse through to the page behind it
        let _ = unsafe { EnableWindow(self.host, self.is_film()) };
        if self.live_words().is_some() {
            // the page says what is going on, in the same place
            let _ = unsafe { ShowWindow(self.host, SW_HIDE) };
        } else {
            set_place(self.host, HWND_BOTTOM, place, self.canvas().scale);
        }
        let over = self.bar_covers();
        // a clip only has the button for its sound
        let clip = self.player.as_ref().is_some_and(|p| p.mode == Mode::Clip);
        let shown = clip || self.is_film() && self.slide.is_none() && (!over || self.controls_until.is_some());
        if shown {
            set_place(self.bar, HWND_TOP, self.bar_place(), self.canvas().scale);
        } else {
            let _ = unsafe { ShowWindow(self.bar, SW_HIDE) };
        }
        self.place_frame();
    }

    /// are the controls on the picture instead of below it?
    fn bar_covers(&self) -> bool {
        self.mini || self.full && self.player.as_ref().is_some_and(|p| !p.in_credits)
    }

    fn bar_place(&self) -> Rect {
        let place = self.current_place();
        if !self.is_film() {
            return Rect::new(
                place.right() - page::SOUND,
                place.bottom() - page::SOUND,
                page::SOUND,
                page::SOUND,
            );
        }
        let y = if self.bar_covers() {
            place.bottom() - page::BAR
        } else {
            place.bottom()
        };
        Rect::new(place.x, y, place.w, page::BAR)
    }

    /// where on the timeline the mouse is, from 0 to 1, when a picture of that place should be shown
    fn pointed(&self) -> Option<f32> {
        // the small window has no room for it
        if self.mini || !self.is_film() || !unsafe { IsWindowVisible(self.bar) }.as_bool() {
            return None;
        }
        let line = self.bar_places().line;
        let over = line.w > 0.0 && line.holds(self.bar_mouse.0, self.bar_mouse.1) && !self.dragging_volume;
        self.dragging
            .or_else(|| over.then(|| (self.bar_mouse.0 - line.x) / line.w))
    }

    /// shows the picture for the place the mouse is on, and asks for it when it isn't there yet. until then the last
    /// one stays
    pub(super) fn place_frame(&mut self) {
        let share = self.pointed();
        let film = self
            .player
            .as_ref()
            .filter(|player| player.mode == Mode::Film && player.duration > 0.0)
            .map(|player| (player.item, player.duration));
        let (Some(share), Some((item, duration))) = (share, film) else {
            self.still_wish = None;
            let _ = unsafe { ShowWindow(self.frame_window, SW_HIDE) };
            return;
        };
        let scale = self.canvas().scale;
        let item = &self.library.items[item];
        let path = &if item.remote {
            nas::video(&item.id).unwrap_or_default()
        } else {
            item.path.clone()
        };
        let room = ((page::STILL.0 * scale) as u32, (page::STILL.1 * scale) as u32);
        let wish = Spot::new(path, share as f64, duration, room);
        if self.still.as_ref().is_some_and(|still| still.path != *path) {
            self.still = None;
        }
        if self.still_wish.as_ref() != Some(&wish) {
            let frames = self.frames.get_or_insert_with(|| frames::start(self.post.clone()));
            let _ = frames.send(wish.clone());
            self.still_wish = Some(wish);
        }
        let Some(still) = &self.still else {
            let _ = unsafe { ShowWindow(self.frame_window, SW_HIDE) };
            return;
        };
        let bar = self.bar_place();
        let line = self.bar_places().line;
        let place = page::still_place(
            bar,
            bar.x + line.x + line.w * share,
            (still.width as f32 / scale, still.height as f32 / scale),
        );
        set_place(self.frame_window, HWND_TOP, place, scale);
        self.draw_frame();
    }

    pub fn draw_frame(&mut self) {
        let (Some(share), Some(still)) = (self.pointed(), &self.still) else {
            return;
        };
        let time = self
            .player
            .as_ref()
            .map_or(0.0, |player| player.duration * share as f64);
        let mut canvas = self.frame_canvas.take().expect("only taken while drawing");
        if let Ok(fresh) = canvas.begin() {
            if fresh || self.still_picture.is_none() {
                self.still_picture = canvas.picture(&still.pixels, still.width, still.height).ok();
            }
            page::draw_still(&mut canvas, self.still_picture.as_ref(), time);
            canvas.end();
        }
        self.frame_canvas = Some(canvas);
    }

    pub fn set_full(&mut self, full: bool) {
        if full == self.full {
            return;
        }
        self.full = full;
        unsafe {
            let style = GetWindowLongPtrW(self.window, GWL_STYLE);
            let frame = WS_OVERLAPPEDWINDOW.0 as isize;
            if full {
                self.windowed.length = size_of::<WINDOWPLACEMENT>() as u32;
                let _ = GetWindowPlacement(self.window, &mut self.windowed);
                let mut screen = MONITORINFO {
                    cbSize: size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                let _ = GetMonitorInfoW(MonitorFromWindow(self.window, MONITOR_DEFAULTTONEAREST), &mut screen);
                let RECT {
                    left,
                    top,
                    right,
                    bottom,
                } = screen.rcMonitor;
                SetWindowLongPtrW(self.window, GWL_STYLE, style & !frame);
                let _ = SetWindowPos(
                    self.window,
                    Some(HWND_TOP),
                    left,
                    top,
                    right - left,
                    bottom - top,
                    SWP_FRAMECHANGED,
                );
            } else {
                SetWindowLongPtrW(self.window, GWL_STYLE, style | frame);
                let _ = SetWindowPlacement(self.window, &self.windowed);
                let _ = SetWindowPos(
                    self.window,
                    None,
                    0,
                    0,
                    0,
                    0,
                    SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER,
                );
            }
        }
        self.slide = None;
        self.video = Rect::default(); // so the picture jumps there instead of sliding
        self.dirty = true;
        self.place_video();
    }

    /// the size of the window changed
    pub fn resized(&mut self) {
        self.close_peek();
        self.dirty = true;
        if !self.full {
            self.video = Rect::default();
        }
        self.place_video();
    }

    pub fn show_controls(&mut self) {
        if self.is_film() {
            let hidden = self.controls_until.is_none();
            let until = Instant::now() + CONTROLS_STAY;
            self.controls_until = Some(self.controls_until.map_or(until, |before| before.max(until)));
            unsafe { SetTimer(Some(self.window), HIDE_TIMER, 300, None) };
            if hidden {
                self.move_video();
            }
            self.draw_bar();
        }
    }

    pub fn maybe_hide_controls(&mut self) {
        let waiting = self.player.as_ref().is_some_and(|p| p.paused)
            || self.dragging.is_some()
            || self.dragging_volume
            || self.live_words().is_some()
            || self.menu_open;
        if waiting || self.controls_until.is_some_and(|until| until > Instant::now()) {
            return;
        }
        let _ = unsafe { KillTimer(Some(self.window), HIDE_TIMER) };
        self.controls_until = None;
        if self.full && self.is_film() {
            self.move_video();
            unsafe { SetCursor(None) };
        }
    }

    pub fn hides_cursor(&self) -> bool {
        self.full
            && self.is_film()
            && self.controls_until.is_none()
            && self.player.as_ref().is_some_and(|p| !p.in_credits)
    }
}

fn set_place(window: HWND, order: HWND, place: Rect, scale: f32) {
    let px = |v: f32| (v * scale).round() as i32;
    let (x, y) = (px(place.x), px(place.y));
    let (w, h) = (px(place.right()) - x, px(place.bottom()) - y);
    let _ = unsafe { SetWindowPos(window, Some(order), x, y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW) };
}
