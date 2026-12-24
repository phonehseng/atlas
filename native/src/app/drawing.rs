//! one frame after the other: what moves, and drawing the page and the controls
use super::{App, COVERED_TIMER, SLIDE};
use crate::page;
use std::time::Instant;
use windows::Win32::UI::WindowsAndMessaging::*;

impl App {
    /// eases something in while the mouse is on it and out again after
    pub fn glow(&mut self, key: u64, over: bool) -> f32 {
        let goal = if over { 1.0 } else { 0.0 };
        let now = self.glows.get(&key).copied().unwrap_or(0.0);
        let next = now + (goal - now) * (1.0 - (-self.frame * 14.0).exp());
        if (goal - next).abs() < 0.01 {
            if over {
                self.glows.insert(key, 1.0)
            } else {
                self.glows.remove(&key)
            };
            return goal;
        }
        self.glows.insert(key, next);
        self.moving = true;
        next
    }

    /// brings everything up to date; true while something still moves
    pub fn tick(&mut self) -> bool {
        self.saver
            .playing
            .store(self.player.is_some(), std::sync::atomic::Ordering::Relaxed);
        if !self.is_film()
            && let Some(library) = self.next_library.take()
        {
            self.adopt(*library);
        }
        // after a pause the first step is a normal frame, not a jump
        let step = self.last_tick.elapsed().as_secs_f32().min(1.0 / 30.0);
        self.last_tick = Instant::now();
        self.frame = step;
        self.scroll_to = self.scroll_to.clamp(0.0, self.deepest.max(0.0));
        let rest = self.scroll_to - self.scroll;
        if rest != 0.0 {
            self.scroll = if rest.abs() < 0.5 {
                self.scroll_to
            } else {
                self.scroll + rest * (1.0 - (-step * 16.0).exp())
            };
            self.dirty = true;
        }
        self.ease_rows(step);
        if let Some(slide) = &self.slide {
            if slide.since.elapsed().as_secs_f32() >= SLIDE {
                self.slide = None;
            }
            self.move_video();
            self.dirty = true;
        }
        if self.dirty {
            self.draw();
        }
        self.dirty || self.moving || self.slide.is_some() || self.scroll != self.scroll_to || self.is_sliding()
    }

    pub fn draw(&mut self) {
        let mut canvas = self.canvas.take().expect("only taken while drawing");
        self.dirty = false;
        self.moving = false;
        match canvas.begin() {
            Ok(fresh) => {
                if fresh {
                    self.art.forget();
                }
                self.hovered = None;
                page::draw(self, &mut canvas);
                let seen = canvas.end();
                if fresh {
                    crate::log::write(&format!("first picture {} ms after the start", crate::log::age()));
                }
                if !seen {
                    unsafe { SetTimer(Some(self.window), COVERED_TIMER, 200, None) };
                    self.moving = false; // nobody sees it move
                }
            }
            Err(error) => crate::log::write(&format!("drawing failed: {error}")),
        }
        self.canvas = Some(canvas);
        self.dirty |= self.moving;
        self.follow_mouse();
        if self.peek.is_some() && self.video.w == 0.0 {
            self.place_video(); // the card has grown enough for its clip
        }
    }

    /// windows says when a window is covered but not when it can be seen again, so this asks now and then
    pub fn maybe_uncovered(&mut self) {
        if self.canvas().visible() {
            let _ = unsafe { KillTimer(Some(self.window), COVERED_TIMER) };
            self.dirty = true;
            self.draw_bar();
        }
    }

    #[cfg(debug_assertions)]
    pub fn log_player(&self) {
        if let Some(player) = &self.player {
            crate::log::write(&player.facts());
        }
    }

    #[cfg(debug_assertions)]
    pub fn save_frame(&mut self) {
        for (canvas, name) in [
            (&mut self.canvas, "page.raw"),
            (&mut self.bar_canvas, "bar.raw"),
            (&mut self.frame_canvas, "still.raw"),
        ] {
            canvas.as_mut().expect("only taken while drawing").save_to = Some(self.settings.folder.join(name));
        }
        self.dirty = true;
        self.draw_bar();
    }

    pub fn draw_bar(&mut self) {
        self.place_frame();
        if !unsafe { IsWindowVisible(self.bar) }.as_bool() {
            return;
        }
        let mut canvas = self.bar_canvas.take().expect("only taken while drawing");
        self.bar_drawn = Instant::now();
        if canvas.begin().is_ok() {
            page::draw_bar(self, &mut canvas);
            canvas.end();
        }
        self.bar_canvas = Some(canvas);
    }
}
