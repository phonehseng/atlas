//! what the mouse and the keys do
use super::messages::{Do, View};
use super::{App, WM_TRACKS};
use crate::discover::Ask;
use crate::gfx::Rect;
use crate::live::From;
use crate::{nas, page};
use std::time::Duration;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// the click that closes a menu also reaches the picture behind it, where it would pause
const AFTER_MENU: Duration = Duration::from_millis(250);
const SKIP: f64 = 10.0;
/// how far one notch of the wheel moves the page or a row
const NOTCH: f32 = 130.0;

impl App {
    pub(super) fn units(&self, x: i32, y: i32) -> (f32, f32) {
        let scale = self.canvas().scale;
        (x as f32 / scale, y as f32 / scale)
    }

    pub fn mouse_moved(&mut self, x: i32, y: i32) {
        self.mouse = self.units(x, y);
        self.dirty = true;
    }

    pub fn mouse_left(&mut self) {
        // the button on a clip is a window of its own, but still part of the card below it
        if !self.is_film() && mouse_is_over(self.bar) {
            return;
        }
        self.mouse = (-1.0, -1.0);
        self.dirty = true;
    }

    /// over the picture; windows also reports a move when only the picture moved, which isn't a hand on the mouse
    pub fn mouse_over_video(&mut self, x: i32, y: i32) {
        if self.grip.is_some() {
            return self.pull(x, y);
        }
        if (x, y) != self.last_mouse {
            self.last_mouse = (x, y);
            self.show_controls();
        }
    }

    pub fn under_mouse(&self) -> Option<&Do> {
        self.zones
            .iter()
            .rev()
            .find(|(zone, _)| zone.holds(self.mouse.0, self.mouse.1))
            .map(|(_, action)| action)
    }

    pub fn click(&mut self, x: i32, y: i32) {
        self.mouse = self.units(x, y);
        if let Some(action) = self.under_mouse().cloned() {
            self.act(action);
        }
    }

    pub fn click_host(&mut self, x: i32, y: i32) {
        if self.menu_closed.elapsed() < AFTER_MENU {
            return;
        }
        if self.mini {
            return self.grab(x, y);
        }
        self.click_video();
        self.dirty = true;
    }

    pub fn double_click_host(&mut self) {
        // the first click of the two paused it
        if self.is_film() && !self.mini {
            self.click_video();
            self.set_full(!self.full);
        }
    }

    pub fn wheel(&mut self, notches: f32) {
        if self.mini || self.full && self.player.as_ref().is_some_and(|p| !p.in_credits) {
            return self.change_volume(notches as f64 * 5.0);
        }
        match self.row_to_turn(notches < 0.0) {
            Some(row) => self.wheel_row(&row, notches),
            None => self.move_page(notches),
        }
    }

    /// up or down, whatever is under the mouse. also what the wheel does while shift is held
    pub fn move_page(&mut self, notches: f32) {
        self.close_peek();
        self.scroll_to = (self.scroll_to - notches * NOTCH).clamp(0.0, self.deepest);
        self.dirty = true;
    }

    /// the wheel turned sideways
    pub fn wheel_sideways(&mut self, notches: f32) {
        if !self.is_film() {
            self.slide_row(notches * NOTCH);
        }
    }

    /// over a film the wheel is the volume, with shift as well
    pub fn wheel_with_shift(&mut self, notches: f32) {
        if self.is_film() {
            self.wheel(notches)
        } else {
            self.move_page(notches)
        }
    }

    pub fn press_bar(&mut self, x: i32, y: i32) {
        if !self.is_film() {
            return self.toggle_clip_sound();
        }
        let (x, y) = self.units(x, y);
        let places = self.bar_places();
        self.show_controls();
        if places.play.holds(x, y) {
            self.toggle_pause();
        } else if self.is_live() && (places.back.holds(x, y) || places.forward.holds(x, y)) {
            self.flip(if places.back.holds(x, y) { -1 } else { 1 });
        } else if places.back.holds(x, y) {
            self.skip(-SKIP);
        } else if places.forward.holds(x, y) {
            self.skip(SKIP);
        } else if places.intro.holds(x, y) {
            self.skip_intro();
        } else if places.speaker.holds(x, y) {
            self.toggle_mute();
        } else if places.close.holds(x, y) {
            self.finish("");
            let _ = unsafe { ShowWindow(self.window, SW_MINIMIZE) };
        } else if places.mini.holds(x, y) {
            self.set_mini(!self.mini);
        } else if places.full.holds(x, y) {
            self.set_full(!self.full);
        } else if places.tracks.holds(x, y) || places.options.holds(x, y) {
            let options = places.options.holds(x, y) as usize;
            let _ = unsafe { PostMessageW(Some(self.window), WM_TRACKS, WPARAM(options), LPARAM(0)) };
        } else if places.volume.holds(x, y) {
            unsafe { SetCapture(self.bar) };
            self.dragging_volume = true;
            self.drag_volume(x);
        } else if !self.is_live() && x >= places.line.x - 8.0 && x <= places.line.right() + 8.0 {
            unsafe { SetCapture(self.bar) };
            self.drag_bar(x, places.line);
        }
        self.draw_bar();
    }

    pub(super) fn bar_places(&self) -> page::BarPlaces {
        let area = self.bar_canvas.as_ref().expect("only taken while drawing").area();
        page::bar_places(area, self.mini, self.bar_extra())
    }

    pub fn bar_extra(&self) -> page::Extra {
        if self.is_live() {
            page::Extra::Live
        } else if self.player.as_ref().is_some_and(|p| p.intro_end().is_some()) {
            page::Extra::Intro
        } else {
            page::Extra::Nothing
        }
    }

    /// is the mouse on one of the player's controls?
    pub fn over_control(&self) -> bool {
        if !self.is_film() {
            return true;
        }
        let mut p = self.bar_places();
        if self.is_live() {
            p.line = Rect::default(); // only words
        }
        let all = [
            p.play, p.back, p.forward, p.intro, p.line, p.speaker, p.volume, p.tracks, p.options, p.mini, p.full,
            p.close,
        ];
        all.iter()
            .any(|place| place.w > 0.0 && place.holds(self.bar_mouse.0, self.bar_mouse.1))
    }

    fn drag_volume(&mut self, x: f32) {
        let place = self.bar_places().volume;
        self.set_volume(((x - place.x - 4.0) / (place.w - 12.0)) as f64 * 100.0);
    }

    fn drag_bar(&mut self, x: f32, line: Rect) {
        self.dragging = Some(((x - line.x) / line.w).clamp(0.0, 1.0));
    }

    pub fn move_on_bar(&mut self, x: i32, y: i32) {
        self.bar_mouse = self.units(x, y);
        if !self.is_film() {
            return self.draw_bar();
        }
        if self.dragging.is_some() {
            self.drag_bar(self.bar_mouse.0, self.bar_places().line);
        } else if self.dragging_volume {
            self.drag_volume(self.bar_mouse.0);
        }
        self.show_controls();
    }

    pub fn mouse_left_bar(&mut self) {
        self.bar_mouse = (-1.0, -1.0);
        self.draw_bar();
        if !self.is_film() && !mouse_is_over(self.window) {
            self.mouse_left();
        }
    }

    /// another program took the mouse in the middle of a drag, so its end never comes
    pub fn lost_mouse(&mut self) {
        self.dragging = None;
        self.dragging_volume = false;
        self.draw_bar();
    }

    pub fn release_bar(&mut self) {
        let _ = unsafe { ReleaseCapture() };
        self.dragging_volume = false;
        if let (Some(share), Some(player)) = (self.dragging.take(), &mut self.player) {
            player.seek(share as f64 * player.duration);
        }
        self.draw_bar();
    }

    /// letters go into the address of the nas, or of tunarr
    pub fn types_address(&self) -> bool {
        self.view == View::Tunarr && !matches!(self.live.from, From::Nas(_))
            || self.view == View::Nas
                && self.nas_state.known.is_none()
                && !matches!(self.nas_state.step, nas::Step::Code(..) | nas::Step::Searching)
    }

    fn address(&mut self) -> &mut String {
        if self.view == View::Tunarr {
            &mut self.tunarr_address
        } else {
            &mut self.nas_address
        }
    }

    pub fn typed(&mut self, letter: char) {
        if self.is_film() || letter.is_control() || (letter == ' ' && self.view != View::Search) {
            return; // these are the player's keys then
        }
        if self.types_address() {
            self.address().push(letter);
            self.show_caret();
            return;
        }
        if self.view != View::Search {
            self.go(View::Search);
        }
        self.query.push(letter);
        let _ = self.asks.send(Ask::Search(self.query.clone()));
        self.show(View::Search, 0.0);
    }

    pub fn key(&mut self, key: VIRTUAL_KEY) {
        let film = self.is_film();
        if self.is_live() && self.live_key(key) {
            self.dirty = true;
            return;
        }
        match key {
            VK_ESCAPE if self.mini => self.set_mini(false),
            VK_P if film => self.set_mini(!self.mini),
            VK_ESCAPE if self.full => self.set_full(false),
            VK_ESCAPE | VK_BROWSER_BACK => self.go_back(),
            VK_BACK if self.view == View::Search && !self.query.is_empty() => {
                self.query.pop();
                let _ = self.asks.send(Ask::Search(self.query.clone()));
                self.show(View::Search, 0.0);
            }
            // also when it is empty, so holding the key down to clear it doesn't leave the page
            VK_BACK if self.types_address() => {
                self.address().pop();
            }
            VK_RETURN if self.types_address() => self.send_address(),
            VK_BACK if !film => self.go_back(),
            VK_SPACE if film => {
                self.toggle_pause();
                self.show_controls();
            }
            VK_MEDIA_PLAY_PAUSE if film => self.toggle_pause(),
            VK_SPACE | VK_RETURN if matches!(self.view, View::Title(_)) && !film => self.click_video(),
            VK_LEFT | VK_J if film => self.skip(-SKIP),
            VK_RIGHT | VK_L if film => self.skip(SKIP),
            VK_K if film => {
                self.toggle_pause();
                self.show_controls();
            }
            VK_M if film => self.toggle_mute(),
            VK_C if film => self.toggle_subtitles(),
            VK_G if film => self.move_subtitles(Some(-0.25)),
            VK_H if film => self.move_subtitles(Some(0.25)),
            VK_OEM_4 if film => self.change_speed(false),
            VK_OEM_6 if film => self.change_speed(true),
            VK_S | VK_RETURN if film => {
                self.skip_intro();
            }
            VK_UP if film => self.change_volume(5.0),
            VK_DOWN if film => self.change_volume(-5.0),
            VK_F if film && !self.mini => self.set_full(!self.full),
            VK_N | VK_MEDIA_NEXT_TRACK if film => {
                if let Some(next) = self.library.after(self.current) {
                    self.play(next, false);
                }
            }
            VK_F11 if !self.mini => self.set_full(!self.full),
            VK_LEFT | VK_RIGHT if self.view == View::Home => {
                if let Some(row) = self.row_at_hand() {
                    self.turn_row(&row, key == VK_RIGHT);
                }
            }
            VK_UP => self.move_page(1.0),
            VK_DOWN => self.move_page(-1.0),
            VK_PRIOR => self.move_page(5.0),
            VK_NEXT => self.move_page(-5.0),
            _ => {}
        }
        self.dirty = true;
    }
}

fn mouse_is_over(window: HWND) -> bool {
    let mut at = POINT::default();
    unsafe { GetCursorPos(&mut at) }.is_ok() && unsafe { WindowFromPoint(at) } == window
}
