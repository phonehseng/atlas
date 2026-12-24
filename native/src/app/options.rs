//! the menus of the player: subtitles, sound, speed and sharpness, and what of it is remembered for next time
use super::{App, SPEEDS};
use crate::library::Kind;
use crate::menu::{Entry, Pick};
use crate::player::{JAPANESE, Player, SUBTITLE_SIZES, Tracks, is_subbed, language_in, wanted_track};
use crate::upscale::{self, Method};
use serde_json::Value;
use std::time::Instant;

impl App {
    /// what a choice of sound is remembered for: a whole show, or one film
    fn choice_name(&self, index: usize) -> String {
        let item = &self.library.items[index];
        if item.kind == Kind::Episode {
            item.series_id.clone()
        } else {
            item.id.clone()
        }
    }

    pub(super) fn chosen_tracks(&self, index: usize) -> Tracks {
        // subtitles are one choice for everything: who needs them needs them everywhere
        let subtitles = self.settings.map("subtitles");
        let name = subtitles.get("name").and_then(Value::as_str).unwrap_or_default();
        let on = subtitles.get("on").and_then(Value::as_bool);
        let sound = self
            .settings
            .map("sound")
            .get(&self.choice_name(index))
            .and_then(Value::as_str)
            .map(str::to_string);
        // on without a language yet: the player picks one
        let wish = on.filter(|on| !on || !name.is_empty());
        let mut subtitles = wish.map(|on| if on { name.to_string() } else { String::new() });
        // subbed anime needs them, also when they are off for the rest. by name, because the first ones in a file often
        // only translate signs and songs
        let japanese = sound.as_ref().is_none_or(|sound| language_in(sound) == JAPANESE);
        if self.is_anime(index) && is_subbed(&self.settings) && japanese && on != Some(true) {
            subtitles = Some(crate::player::language(&self.settings));
        }
        Tracks { subtitles, sound }
    }

    fn choose_track(&mut self, kind: &str, id: &str, name: &str) {
        let Some(player) = &mut self.player else { return };
        player.choose_track(kind, id);
        if kind == "sub" {
            player.chosen.subtitles = Some(name.to_string());
            let mut choice = self.settings.map("subtitles");
            choice.insert("on".into(), (!name.is_empty()).into());
            // turned off, the language is kept for when they come back on
            if !name.is_empty() {
                choice.insert("name".into(), name.into());
            }
            self.settings.set("subtitles", choice.into());
        } else {
            player.chosen.sound = Some(name.to_string());
            let mut all = self.settings.map("sound");
            all.insert(self.choice_name(self.current), name.into());
            self.settings.set("sound", all.into());
        }
    }

    /// subtitles off, or back on
    pub(super) fn toggle_subtitles(&mut self) {
        let Some(list) = self.player.as_ref().map(Player::tracks) else {
            return;
        };
        if list.iter().any(|(kind, .., shown)| kind == "sub" && *shown) {
            return self.choose_track("sub", "no", "");
        }
        let subtitles = self.settings.map("subtitles");
        let last = subtitles.get("name").and_then(Value::as_str).unwrap_or("English");
        let first = list
            .iter()
            .find(|(kind, ..)| kind == "sub")
            .map(|track| track.1.clone());
        let id = wanted_track(&list, "sub", last).or(first);
        if let Some((_, id, name, _)) = list
            .iter()
            .find(|track| track.0 == "sub" && Some(&track.1) == id.as_ref())
        {
            self.choose_track("sub", id, name);
        }
    }

    /// what the menu offers; it stays open until `picked`
    pub fn open_menu(&mut self, options: bool) -> Vec<Entry> {
        let Some(player) = &self.player else { return Vec::new() };
        self.menu_open = true;
        if options {
            return self.speed_and_sharpness(player);
        }
        let list = player.tracks();
        let of_kind = |wanted: &str| -> Vec<Entry> {
            let these = list.iter().filter(|(kind, ..)| kind == wanted);
            these
                .map(|(kind, id, name, used)| {
                    Entry::Choice(name.clone(), *used, Pick::Track(kind.clone(), id.clone(), name.clone()))
                })
                .collect()
        };
        let shown = list.iter().any(|(kind, .., used)| kind == "sub" && *used);
        let mut menu = vec![Entry::Choice(
            "No subtitles".into(),
            !shown,
            Pick::Track("sub".into(), "no".into(), String::new()),
        )];
        menu.extend(of_kind("sub"));
        menu.push(Entry::Choice(
            "Open a subtitle file\u{2026}".into(),
            false,
            Pick::SubtitleFile,
        ));
        if shown {
            let sizes = SUBTITLE_SIZES.iter().map(|(name, size)| {
                Entry::Choice((*name).into(), player.subtitle_size == *size, Pick::SubtitleSize(*size))
            });
            menu.push(Entry::More("Size".into(), sizes.collect()));
            let delay = player.subtitle_delay;
            let now = match delay {
                0.0 => "As in the file".into(),
                late if late > 0.0 => format!("Now {late} s later"),
                early => format!("Now {} s earlier", -early),
            };
            let by = |words: &str, by: f64| Entry::Choice(words.into(), false, Pick::SubtitleTiming(Some(by)));
            let mut timing = vec![Entry::Words(now), Entry::Line];
            timing.extend([
                by("1 s earlier", -1.0),
                by("0.25 s earlier", -0.25),
                by("0.25 s later", 0.25),
                by("1 s later", 1.0),
            ]);
            if delay != 0.0 {
                timing.extend([
                    Entry::Line,
                    Entry::Choice("Put it back".into(), false, Pick::SubtitleTiming(None)),
                ]);
            }
            menu.push(Entry::More("Timing".into(), timing));
        }
        let sound = of_kind("audio");
        if !sound.is_empty() {
            menu.extend([
                Entry::Line,
                Entry::Words(
                    if player.at_receiver() {
                        "Sound, straight to your receiver"
                    } else {
                        "Sound"
                    }
                    .into(),
                ),
            ]);
            menu.extend(sound);
        }
        menu
    }

    fn speed_and_sharpness(&self, player: &Player) -> Vec<Entry> {
        let mut menu = vec![Entry::Words("Speed".into())];
        menu.extend(SPEEDS.iter().map(|speed| {
            let name = if *speed == 1.0 {
                "Normal".to_string()
            } else {
                format!("{speed}\u{d7}")
            };
            Entry::Choice(name, player.speed == *speed, Pick::Speed(*speed))
        }));
        let (state, wish) = (
            player.upscaling(),
            upscale::Wish::from_word(&self.settings.text("upscaling")),
        );
        let now = match state.method {
            _ if !state.needed => "Upscaling: not needed, the video fills the screen".to_string(),
            None | Some(Method::Plain) => "Upscaling: off now".to_string(),
            Some(method) => format!("Upscaling: {} now", method_name(method)),
        };
        menu.extend([Entry::Line, Entry::Words(now)]);
        for (choice, _) in upscale::Wish::ALL {
            let words = match choice {
                upscale::Wish::Automatic => "Automatic".to_string(),
                upscale::Wish::Always(Method::Anime) if !state.anime4k => continue,
                upscale::Wish::Always(Method::Nvidia) if !state.nvidia => continue,
                upscale::Wish::Always(Method::Anime) => "Anime4K, for drawn pictures".into(),
                upscale::Wish::Always(Method::Plain) => "Off".into(),
                upscale::Wish::Always(method) => method_name(method).into(),
            };
            menu.push(Entry::Choice(words, wish == choice, Pick::Upscaling(choice)));
        }
        menu
    }

    /// the menu closed, with a choice or without
    pub fn picked(&mut self, pick: Option<Pick>) {
        self.menu_open = false;
        self.menu_closed = Instant::now();
        match pick {
            Some(Pick::Track(kind, id, name)) => self.choose_track(&kind, &id, &name),
            Some(Pick::SubtitleSize(size)) => {
                self.settings.set("sub_size", size.into());
                if let Some(player) = &mut self.player {
                    player.set_subtitle_size(size);
                }
            }
            Some(Pick::SubtitleTiming(by)) => self.move_subtitles(by),
            Some(Pick::Speed(speed)) => self.set_speed(speed),
            Some(Pick::Upscaling(wish)) => {
                self.settings.set("upscaling", wish.word().into());
                if let Some(player) = &self.player {
                    player.choose_upscaling(wish);
                }
            }
            Some(Pick::SubtitleFile) | None => {} // the window asks for the file first
        }
        self.show_controls();
    }

    pub fn add_subtitles(&mut self, file: &str) {
        if let Some(player) = &self.player {
            player.add_subtitles(file);
            let mut choice = self.settings.map("subtitles");
            choice.insert("on".into(), true.into());
            self.settings.set("subtitles", choice.into());
        }
    }

    pub(super) fn move_subtitles(&mut self, by: Option<f64>) {
        if let Some(player) = &mut self.player {
            player.set_subtitle_delay(by.map_or(0.0, |by| player.subtitle_delay + by));
        }
    }
}

pub fn method_name(method: Method) -> &'static str {
    match method {
        Method::Anime => "Anime4K",
        Method::Nvidia => "NVIDIA super resolution",
        Method::Best => "Sharp",
        Method::Plain => "Off",
    }
}
