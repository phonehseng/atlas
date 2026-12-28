//! a film or an episode from its start to its end, and everything that changes how it plays
use super::messages::Note;
use super::{App, CLIP_TIMER, SPEEDS};
use crate::library::Kind;
use crate::mpv::Event;
use crate::nas;
use crate::player::{Mode, Player, Then};
use crate::taste::Taste;
use crate::trailers::Wish;
use std::time::{Duration, Instant};
use windows::Win32::UI::WindowsAndMessaging::*;

/// long enough to notice the button that skips an intro
const INTRO_STAY: Duration = Duration::from_secs(6);

impl App {
    pub(super) fn play(&mut self, index: usize, from_start: bool) {
        let _ = unsafe { KillTimer(Some(self.window), CLIP_TIMER) };
        self.notice.clear();
        if let Some(player) = &mut self.player {
            player.save(&mut self.library);
        }
        self.current = index;
        self.season = self.library.items[index].season;
        if self.library.items[index].kind == Kind::Episode && !self.library.has_credits(index) {
            self.keeper.segments(&self.library.items[index].id);
            // a file jellyfin on this pc never saw may be known on the nas
            if let Some(id) = self.library.on_nas(index) {
                self.keeper.segments(id);
            }
        }
        if !self.there(index) {
            self.stop();
            self.set_mini(false);
            self.set_full(false);
            self.notice = if self.library.items[index].remote {
                "Your NAS can't be reached now. What you keep on this PC still plays.".into()
            } else {
                "This video isn't on the disk any more.".into()
            };
            return;
        }
        let first = self.player.as_ref().is_none_or(|p| p.mode == Mode::Clip);
        self.run(index, Mode::Film, from_start);
        if first && !self.mini && self.player.is_some() && self.settings.flag("fullscreen_on_play", true) {
            self.set_full(true);
        }
        self.place_video();
        self.show_controls();
    }

    /// starts one when there is none. false: it can't
    pub(super) fn has_player(&mut self) -> bool {
        if self.player.is_none() {
            self.player_number += 1;
            let (post, number) = (self.post.clone(), self.player_number);
            match Player::start(self.host.0 as isize, &self.settings, move |event| {
                post.send(Note::Video(number, event))
            }) {
                Ok(mut player) => {
                    player.clip_sound = self.clip_sound;
                    self.player = Some(player);
                }
                Err(error) => {
                    crate::log::write(&error);
                    self.notice =
                        "Videos can't play because a part of Atlas is missing. Installing Atlas again fixes it.".into();
                    return false;
                }
            }
        }
        true
    }

    pub(super) fn run(&mut self, index: usize, mode: Mode, from_start: bool) {
        if !self.has_player() {
            return;
        }
        let chosen = self.chosen_tracks(index);
        if let Some(player) = &mut self.player {
            player.chosen = chosen;
            player.play(&self.library, index, mode, from_start);
        }
        if self.library.items[index].remote {
            self.ask_nas(nas::Ask::Words(self.library.items[index].id.clone()));
        }
        self.place_video();
    }

    pub fn stop(&mut self) {
        let _ = unsafe { KillTimer(Some(self.window), CLIP_TIMER) };
        self.tuner = None;
        if let Some(mut player) = self.player.take() {
            // a channel says nothing about what somebody likes
            if player.mode != Mode::Live {
                player.save(&mut self.library);
                self.taste = Taste::of(&self.library);
                (self.rows, self.offers) = (None, None);
            }
            if player.mode.is_remembered() {
                self.keeper.watched();
            }
            if player.mode != Mode::Clip {
                self.settings.set("base_volume", player.volume.into());
            }
        }
        self.controls_until = None;
        self.dragging = None;
        self.dragging_volume = false;
        self.place_video();
    }

    pub(super) fn click_video(&mut self) {
        if self.is_live() {
            self.toggle_live();
            return self.show_controls();
        }
        let missing = self.library.items[self.current].missing;
        let Some(player) = &mut self.player else {
            return if missing {
                self.ask_for_trailer(self.current)
            } else {
                self.play(self.current, false)
            };
        };
        match player.mode {
            // there is no film behind this clip yet
            Mode::Clip if missing => {
                if player.at_end() {
                    player.seek(0.0);
                }
                player.toggle_pause();
            }
            Mode::Clip => self.play(self.current, false),
            Mode::Film if player.in_credits => {
                player.keep_big();
                self.place_video();
            }
            Mode::Film | Mode::Live => player.toggle_pause(),
        }
        self.show_controls();
    }

    /// something with the player's controls, also a tv channel, and not a clip
    pub(super) fn is_film(&self) -> bool {
        self.player.as_ref().is_some_and(|p| p.mode != Mode::Clip)
    }

    pub(super) fn video_event(&mut self, event: Event) {
        if self.is_live() {
            return self.live_event(event);
        }
        let Some(player) = &mut self.player else { return };
        let clip = player.mode == Mode::Clip;
        if matches!(event, Event::Showing) {
            self.seeking = None;
        }
        let only_moved = matches!(event, Event::Position(_));
        player.small_credits = self.settings.flag("credits_mini", true);
        let in_intro = player.intro_end().is_some();
        let then = player.event(&mut self.library, event);
        let intro_began = !in_intro && player.intro_end().is_some();
        // the page only changes with bigger events; the time is in the bar, which is drawn on its own
        self.dirty |= !only_moved || then != Then::Nothing;
        match then {
            Then::Nothing => {}
            Then::Shrink | Then::Grow => {}
            Then::Over => {
                let next = self
                    .library
                    .after(self.current)
                    .filter(|_| self.settings.flag("autoplay_next", true));
                match next {
                    Some(next) => self.play(next, false),
                    None => self.finish(""),
                }
            }
            // the picture behind it is good enough
            Then::BrokeOff if clip => {
                let item = &self.library.items[player.item];
                crate::log::write(&format!("the clip of {} couldn't be played", item.name));
                // now and then the site names a place that turns out to be closed
                self.seeking = player
                    .trailer
                    .then(|| (item.id.clone(), Instant::now(), self.found_again == item.id));
                if player.trailer && self.found_again != item.id {
                    self.found_again = item.id.clone();
                    let language = crate::languages::short(&crate::player::language(&self.settings));
                    let _ = self.trailers.send(Wish {
                        id: item.id.clone(),
                        kind: item.kind,
                        language,
                        again: true,
                    });
                }
                self.stop();
            }
            Then::BrokeOff => {
                crate::log::write("the video stopped before its end");
                self.finish("The video stopped before its end. Press Resume to try again.");
            }
        }
        self.place_video();
        let skips = intro_began && self.settings.flag("skip_intros", false);
        if skips
            && let Some(player) = self.player.as_mut().filter(|player| !player.intro_skipped)
            && let Some(end) = player.intro_end()
        {
            player.intro_skipped = true;
            player.seek(end);
        } else if intro_began && then == Then::Nothing {
            self.show_controls();
            self.controls_until = Some(Instant::now() + INTRO_STAY);
        }
        self.draw_bar();
    }

    pub(super) fn set_speed(&mut self, speed: f64) {
        if let Some(player) = &mut self.player {
            player.set_speed(speed);
        }
        self.show_controls();
    }

    /// one step slower or faster
    pub(super) fn change_speed(&mut self, faster: bool) {
        let Some(now) = self.player.as_ref().map(|p| p.speed) else {
            return;
        };
        let next = if faster {
            SPEEDS.iter().find(|s| **s > now)
        } else {
            SPEEDS.iter().rev().find(|s| **s < now)
        };
        self.set_speed(*next.unwrap_or(&now));
    }

    pub(super) fn skip(&mut self, by: f64) {
        if let Some(player) = &mut self.player {
            player.seek(player.position + by);
        }
        self.show_controls();
    }

    /// false when there is no intro now
    pub(super) fn skip_intro(&mut self) -> bool {
        let Some(player) = &mut self.player else { return false };
        let Some(end) = player.intro_end() else { return false };
        player.seek(end);
        self.show_controls();
        true
    }

    pub(super) fn toggle_mute(&mut self) {
        if let Some(player) = &mut self.player {
            player.toggle_mute();
        }
        self.show_controls();
    }

    pub(super) fn finish(&mut self, notice: &str) {
        self.was_full = false;
        self.stop();
        self.set_mini(false);
        self.set_full(false);
        self.notice = notice.into();
        self.dirty = true;
    }

    pub(super) fn toggle_pause(&mut self) {
        if self.is_live() {
            return self.toggle_live();
        }
        if let Some(player) = &mut self.player {
            player.toggle_pause();
        }
    }

    pub(super) fn change_volume(&mut self, by: f64) {
        if let Some(volume) = self.player.as_ref().map(|p| p.volume) {
            self.set_volume(volume + by);
        }
    }

    pub(super) fn set_volume(&mut self, volume: f64) {
        if let Some(player) = &mut self.player {
            player.set_volume(volume.round());
        }
        self.show_controls();
    }
}
