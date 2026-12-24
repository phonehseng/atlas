//! clips and trailers: the card at the mouse, and the video on a title's page
use super::messages::View;
use super::{App, CLIP_TIMER, PEEK_TIMER, Peek};
use crate::page;
use crate::player::{Mode, Tracks};
use crate::trailers::{Trailer, Wish};
use std::time::{Duration, Instant};
use windows::Win32::UI::WindowsAndMessaging::*;

/// how long a picture says that there is no trailer
const NO_TRAILER: Duration = Duration::from_secs(3);
/// how long the mouse rests on a title before its preview opens: passing over it on the way elsewhere shouldn't
const PEEK_DELAY: u32 = 450;

impl App {
    /// after each drawing: is the mouse still on the open card, or resting on another title?
    pub fn follow_mouse(&mut self) {
        if let Some(peek) = &self.peek {
            if peek.card.holds(self.mouse.0, self.mouse.1) {
                return;
            }
            self.close_peek();
        }
        let title = self.hovered.map(|(title, _)| title);
        if title != self.waiting {
            self.waiting = title;
            unsafe {
                let _ = KillTimer(Some(self.window), PEEK_TIMER);
                if title.is_some() {
                    SetTimer(Some(self.window), PEEK_TIMER, PEEK_DELAY, None);
                }
            }
        }
    }

    pub fn open_peek(&mut self) {
        let _ = unsafe { KillTimer(Some(self.window), PEEK_TIMER) };
        let Some((title, from)) = self.hovered else { return };
        if self.scroll != self.scroll_to
            || self.is_sliding()
            || self.peek.is_some()
            || !self.settings.flag("previews", true)
        {
            self.waiting = None; // still scrolling: ask again once it rests
            return;
        }
        let card = page::card_place(from, self.canvas().area());
        self.peek = Some(Peek {
            title,
            from,
            card,
            since: Instant::now(),
        });
        self.dirty = true;
        let item = self.entry(title);
        if self.library.items[item].missing {
            self.ask_for_trailer(item);
        } else if self.there(item) {
            self.run(item, Mode::Clip, false);
        }
    }

    pub(super) fn close_peek(&mut self) {
        if self.peek.take().is_some() {
            self.stop();
            self.dirty = true;
        }
    }

    pub fn start_clip(&mut self) {
        let _ = unsafe { KillTimer(Some(self.window), CLIP_TIMER) };
        if self.library.items[self.current].missing {
            return if self.player.is_none() {
                self.ask_for_trailer(self.current)
            };
        }
        let there = self.there(self.current);
        if matches!(self.view, View::Title(_)) && self.player.is_none() && there {
            self.run(self.current, Mode::Clip, false);
        }
    }

    pub(super) fn ask_for_trailer(&mut self, index: usize) {
        let item = &self.library.items[index];
        // opening a title from its card asks again, while the first answer is still on its way
        if !self
            .seeking
            .as_ref()
            .is_some_and(|(id, _, none)| *id == item.id && !none)
        {
            self.seeking = Some((item.id.clone(), Instant::now(), false));
        }
        self.dirty = true;
        let language = crate::languages::short(&crate::player::language(&self.settings));
        let _ = self.trailers.send(Wish {
            id: item.id.clone(),
            kind: item.kind,
            language,
            again: false,
        });
    }

    /// what the picture of this title says while its preview isn't there yet, and whether it is still coming
    pub fn preview_words(&self, index: usize) -> Option<(&'static str, bool)> {
        let item = &self.library.items[index];
        if let Some(player) = self
            .player
            .as_ref()
            .filter(|player| player.item == index && player.mode == Mode::Clip)
        {
            return (!player.showing).then_some((
                if player.trailer {
                    "Loading trailer\u{2026}"
                } else {
                    "Loading preview\u{2026}"
                },
                true,
            ));
        }
        match self.seeking.as_ref().filter(|one| item.missing && one.0 == item.id)? {
            (_, _, false) => Some(("Loading trailer\u{2026}", true)),
            (_, since, true) => (since.elapsed() < NO_TRAILER).then_some(("No trailer found", false)),
        }
    }

    /// it took a moment to find, so somebody may be elsewhere by now
    pub(super) fn show_trailer(&mut self, id: &str, trailer: Option<&Trailer>) {
        let Some(trailer) = trailer else {
            if let Some(seeking) = self.seeking.as_mut().filter(|one| one.0 == id) {
                *seeking = (id.to_string(), Instant::now(), true);
                self.dirty = true;
            }
            return;
        };
        let title = match (&self.peek, &self.view) {
            (Some(peek), _) => peek.title,
            (None, View::Title(_)) => self.current,
            _ => return,
        };
        let item = &self.library.items[title];
        if self.player.is_some() || !item.missing || item.id != id || !self.has_player() {
            return;
        }
        if let Some(player) = &mut self.player {
            player.chosen = Tracks::default();
            player.play_trailer(title, trailer);
        }
        self.place_video();
    }

    pub(super) fn toggle_clip_sound(&mut self) {
        if let Some(player) = &mut self.player {
            player.toggle_clip_sound();
            self.clip_sound = player.clip_sound;
        }
        self.draw_bar();
    }
}
