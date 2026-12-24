//! watching a tv channel: starting it, flipping to the next, and starting it again when it stops. it is no title of the
//! library, so nothing is remembered of it
use super::messages::{Do, View};
use super::{App, LIVE_TIMER};
use crate::live::{self, Ask};
use crate::mpv::Event;
use crate::player::{Mode, Then};
use crate::tuner::Tuner;
use std::time::{Duration, Instant};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// how often a channel is looked after, and how often the guide moves on while somebody only reads it
const LOOK_AFTER: u32 = 200;
const GUIDE_MOVES: u32 = 15_000;
/// the picture is there, but what is on changes
const BAR_MOVES: Duration = Duration::from_secs(5);

impl App {
    pub fn is_live(&self) -> bool {
        self.player.as_ref().is_some_and(|p| p.mode == Mode::Live)
    }

    /// what stands where the picture will be, while there is none yet or it went away
    pub fn live_words(&self) -> Option<String> {
        let tuner = self.tuner.as_ref().filter(|tuner| self.is_live() && !tuner.plays())?;
        let name = self
            .live
            .channel(&tuner.channel)
            .map_or("This channel", |one| &one.name);
        Some(tuner.words(name))
    }

    /// one from the guide
    pub(super) fn watch_channel(&mut self, id: &str) {
        self.notice.clear();
        let first = !self.is_live();
        if !self.has_player() {
            return;
        }
        self.tune(Tuner::new(id, Instant::now()));
        self.look_after_live();
        if first && !self.mini && self.settings.flag("fullscreen_on_play", true) {
            self.set_full(true);
        }
    }

    /// to the channel so many places further
    pub(super) fn flip(&mut self, by: isize) {
        let Some(tuner) = self.tuner.as_ref().filter(|_| self.is_live()) else {
            return;
        };
        let to = live::further(&self.live.channels, &tuner.channel, by).map(|one| one.id.clone());
        if let Some(to) = to.filter(|to| *to != tuner.channel) {
            self.tune(Tuner::passing(&to, Instant::now()));
        }
        self.show_controls();
    }

    fn tune(&mut self, tuner: Tuner) {
        self.tuner = Some(tuner);
        if let Some(player) = &mut self.player {
            player.wait_for_live();
        }
        self.dirty = true;
        self.place_video();
        self.show_controls();
    }

    /// the timer: runs often while a channel is on, and now and then while the guide is open
    pub fn look_after_live(&mut self) {
        if self.is_live() {
            unsafe { SetTimer(Some(self.window), LIVE_TIMER, LOOK_AFTER, None) };
        } else if self.view == View::Live {
            unsafe { SetTimer(Some(self.window), LIVE_TIMER, GUIDE_MOVES, None) };
            self.dirty = true;
            return;
        } else {
            let _ = unsafe { KillTimer(Some(self.window), LIVE_TIMER) };
            return;
        }
        let now = Instant::now();
        let before = self.live_words();
        let Some(tuner) = &mut self.tuner else { return };
        if tuner.tick(now) {
            let address = self.live.stream(&tuner.channel);
            match (&mut self.player, address) {
                (Some(player), Some(address)) => player.play_live(&address),
                _ => tuner.failed(now),
            }
        }
        self.live_changed(before);
        if self.bar_drawn.elapsed() > BAR_MOVES {
            self.dirty |= !self.full && !self.mini;
            self.draw_bar();
        }
    }

    /// `before`: what stood in the place of the picture
    fn live_changed(&mut self, before: Option<String>) {
        let words = self.live_words();
        if words == before {
            return;
        }
        if words.is_some() && before.is_none() {
            // the ticket may be too old, or the channel gone
            let _ = self.lives.send(Ask::Look);
            if let Some(player) = &mut self.player {
                player.wait_for_live();
            }
        }
        self.dirty = true;
        self.place_video();
        self.show_controls();
    }

    pub(super) fn live_event(&mut self, event: Event) {
        let now = Instant::now();
        let before = self.live_words();
        let (Some(player), Some(tuner)) = (&mut self.player, &mut self.tuner) else {
            return;
        };
        let showing = matches!(event, Event::Showing);
        let failed = player.event(&mut self.library, event) == Then::BrokeOff;
        if failed {
            tuner.failed(now);
        } else if showing {
            tuner.showing(now);
        } else {
            tuner.moved(player.position, now);
        }
        // without a picture there is nothing to pause
        if tuner.plays() {
            tuner.paused(player.paused, now);
        }
        self.live_changed(before);
    }

    /// play and pause. after a long pause, or when it had given up, it begins with what is on now
    pub(super) fn toggle_live(&mut self) {
        let now = Instant::now();
        let Some(tuner) = &self.tuner else { return };
        if tuner.starts_anew(now) {
            let tuner = Tuner::new(&tuner.channel, now);
            let _ = self.lives.send(Ask::Look);
            return self.tune(tuner);
        }
        if tuner.plays()
            && let Some(player) = &mut self.player
        {
            player.toggle_pause();
        }
    }

    /// true: the key means something else here than with a film, or nothing
    pub(super) fn live_key(&mut self, key: VIRTUAL_KEY) -> bool {
        match key {
            VK_UP | VK_PRIOR | VK_MEDIA_NEXT_TRACK => self.flip(1),
            VK_DOWN | VK_NEXT | VK_MEDIA_PREV_TRACK => self.flip(-1),
            // skipping, subtitles, speed and the next episode
            VK_LEFT | VK_RIGHT | VK_J | VK_L | VK_C | VK_G | VK_H | VK_N | VK_S | VK_RETURN | VK_OEM_4 | VK_OEM_6 => {
                self.show_controls()
            }
            _ => return false,
        }
        true
    }

    /// what somebody typed as the address of tunarr
    pub(super) fn use_tunarr(&mut self) {
        let typed = self.tunarr_address.trim().to_string();
        if !typed.is_empty() && crate::tunarr::places(&typed).is_empty() {
            self.notice = "That isn't an address. One looks like 192.168.1.20:8000.".into();
            return;
        }
        self.notice.clear();
        self.settings.set("tunarr", typed.as_str().into());
        self.live.looking = !typed.is_empty();
        self.tunarr_address = typed.clone();
        let _ = self.lives.send(Ask::Use(typed));
    }

    pub(super) fn live_news(&mut self, state: live::State) {
        self.live = state;
        self.dirty = true;
        self.draw_bar();
    }

    /// what the address field on this page does with what is in it
    pub(super) fn send_address(&mut self) {
        match self.view {
            View::Nas if !self.nas_address.is_empty() => self.act(Do::NasConnect(None)),
            View::Tunarr => self.act(Do::UseTunarr),
            _ => {}
        }
    }
}
