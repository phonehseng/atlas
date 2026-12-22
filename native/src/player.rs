//! one video at a time: a silent clip on a title's page, or the real thing. decides nothing on its own except when
//! the picture shrinks for the credits, when it comes back, and that a title is over only when its file is
use crate::credits;
use crate::library::Library;
use crate::mpv::{Event, Mpv};
use crate::settings::Settings;
use std::time::{Duration, Instant};

/// a clip starts this far in: past the titles, too early to give the story away
const CLIP_AT: f64 = 0.15;
const CLIP_LENGTH: f64 = 75.0;
const SAVE_EVERY: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Clip,
    Film,
}

/// what the window has to do after something happened in the video
#[derive(Debug, PartialEq)]
pub enum Then {
    Nothing,
    Shrink,
    Grow,
    Over,
    BrokeOff,
}

pub struct Player {
    mpv: Mpv,
    pub item: usize,
    pub mode: Mode,
    pub position: f64,
    pub duration: f64,
    pub paused: bool,
    pub showing: bool,
    pub volume: f64,
    credits: Option<credits::Window>,
    /// the picture is small because of the credits
    pub in_credits: bool,
    /// the person made it big again during these credits, so leave it
    leave_big: bool,
    saved: Instant,
}

impl Player {
    pub fn start(host: isize, settings: &Settings, on_event: impl Fn(Event) + Send + 'static) -> Result<Self, String> {
        let language = settings.text("sub_lang");
        let device = settings.text("audio_device");
        let volume = settings.number("base_volume", 80.0);
        let options: Vec<(&str, String)> = [
            ("wid", host.to_string()),
            ("vo", "gpu-next".into()),
            ("gpu-api", "d3d11".into()),
            ("hwdec", if settings.flag("hwdec", true) { "d3d11va,auto-safe" } else { "no" }.into()),
            ("keep-open", "yes".into()),
            ("idle", "yes".into()),
            ("force-window", "no".into()),
            ("osc", "no".into()),
            ("osd-level", "0".into()),
            ("ytdl", "no".into()),
            ("load-scripts", "no".into()),
            ("input-default-bindings", "no".into()),
            ("input-vo-keyboard", "no".into()),
            ("input-cursor", "no".into()),
            ("cursor-autohide", "no".into()),
            ("hr-seek", "yes".into()),
            // frames follow the screen's own rhythm; anything else shows as small stutters
            ("tscale", "oversample".into()),
            // other programs working hard shouldn't make the picture stutter
            ("priority", "abovenormal".into()),
            ("sub-auto", "fuzzy".into()),
            ("slang", if language.is_empty() { "eng,en".into() } else { format!("{language},eng,en") }),
            ("subs-with-matching-audio", "forced".into()),
            ("sub-font", "Segoe UI Semibold".into()),
            ("sub-font-size", "42".into()),
            // enough to ride out a busy disk without holding a film in memory
            ("demuxer-max-bytes", "150MiB".into()),
            ("demuxer-max-back-bytes", "50MiB".into()),
            ("audio-device", if device.is_empty() { "auto".into() } else { device }),
            ("volume", volume.to_string()),
            ("ao", if std::env::var_os("ATLAS_SILENT").is_some() { "null" } else { "" }.into()),
        ]
        .into_iter()
        .filter(|(_, value): &(&str, String)| !value.is_empty())
        .collect();
        Ok(Self {
            mpv: Mpv::start(&options, on_event)?,
            item: 0,
            mode: Mode::Clip,
            position: 0.0,
            duration: 0.0,
            paused: false,
            showing: false,
            volume,
            credits: None,
            in_credits: false,
            leave_big: false,
            saved: Instant::now(),
        })
    }

    pub fn play(&mut self, library: &Library, item: usize, mode: Mode, from_start: bool) {
        let same_file = self.showing && self.item == item && self.mode == Mode::Clip && mode == Mode::Film;
        let title = &library.items[item];
        let resume = if from_start { 0.0 } else { library.watched(item).position };
        // a title whose length isn't known yet starts its clip by share instead
        let start = if mode == Mode::Clip { title.runtime * CLIP_AT } else { (resume - 3.0).max(0.0) };
        self.item = item;
        self.mode = mode;
        self.credits = None;
        self.in_credits = false;
        self.leave_big = false;
        self.saved = Instant::now();
        let anime = title.anime || library.find(&title.series_id).is_some_and(|show| library.items[show].anime);
        self.mpv.begin(mode == Mode::Film, anime);
        self.mpv.set("mute", if mode == Mode::Clip { "yes" } else { "no" });
        self.mpv.set("sub-visibility", if mode == Mode::Clip { "no" } else { "yes" });
        if same_file {
            // the clip becomes the film: the file is open already, so it's only a jump
            self.position = start;
            self.mpv.command(&["seek", &start.to_string(), "absolute+exact"]);
        } else {
            self.showing = false;
            self.position = start;
            self.duration = title.runtime;
            let share = mode == Mode::Clip && title.runtime == 0.0;
            self.mpv.set("start", &if share { format!("{}%", CLIP_AT * 100.0) } else { start.to_string() });
            self.mpv.command(&["loadfile", &title.path]);
        }
        self.mpv.set("pause", "no");
        self.credits = library.credits(item, self.duration);
    }

    pub fn event(&mut self, library: &mut Library, event: Event) -> Then {
        match event {
            Event::Showing => self.showing = true,
            Event::Duration(duration) => {
                self.duration = duration;
                self.find_credits(library);
            }
            Event::Paused(paused) => self.paused = paused,
            Event::Position(position) => return self.moved(library, position),
            Event::Failed => return Then::BrokeOff,
            Event::End(position) => {
                self.position = position;
                if self.mode == Mode::Clip {
                    return Then::Nothing;
                }
                self.save(library);
                let whole = credits::finished(position, self.duration);
                return if whole { Then::Over } else { Then::BrokeOff };
            }
        }
        Then::Nothing
    }

    /// a marker from the library, or a chapter that says it is the credits
    pub fn find_credits(&mut self, library: &Library) {
        self.credits = library.credits(self.item, self.duration).or_else(|| {
            if self.mode == Mode::Clip {
                return None;
            }
            let count: usize = self.mpv.get("chapter-list/count")?.parse().ok()?;
            let start = |n: usize| self.mpv.get(&format!("chapter-list/{n}/time")).and_then(|time| time.parse::<f64>().ok());
            let named = |n: &usize| self.mpv.get(&format!("chapter-list/{n}/title")).is_some_and(|name| is_credits(&name));
            let credits = (0..count).rev().find(named)?;
            credits::window(start(credits)?, start(credits + 1).filter(|_| credits + 1 < count).unwrap_or(self.duration), self.duration)
        });
    }

    fn moved(&mut self, library: &mut Library, position: f64) -> Then {
        if !self.showing {
            return Then::Nothing; // still the place in the previous file
        }
        let before = std::mem::replace(&mut self.position, position);
        if self.mode == Mode::Clip {
            if position > self.duration * CLIP_AT + CLIP_LENGTH && !self.paused {
                self.mpv.set("pause", "yes");
            }
            return Then::Nothing;
        }
        if self.saved.elapsed() >= SAVE_EVERY && !self.paused {
            self.save(library);
        }
        let then = picture(self.credits, before, position, self.in_credits, self.leave_big);
        match then {
            Then::Shrink => self.in_credits = true,
            Then::Grow => self.in_credits = false,
            _ => {}
        }
        then
    }

    pub fn save(&mut self, library: &mut Library) {
        self.saved = Instant::now();
        if self.mode == Mode::Film && self.showing {
            library.save_position(self.item, self.position, self.duration);
        }
    }

    pub fn keep_big(&mut self) {
        self.leave_big = self.in_credits || self.leave_big;
        self.in_credits = false;
    }

    pub fn toggle_pause(&mut self) {
        self.mpv.set("pause", if self.paused { "no" } else { "yes" });
    }

    pub fn seek(&mut self, seconds: f64) {
        let to = seconds.clamp(0.0, (self.duration - 1.0).max(0.0));
        self.position = to;
        self.mpv.command(&["seek", &to.to_string(), "absolute+exact"]);
    }

    pub fn set_volume(&mut self, volume: f64) {
        self.volume = volume.clamp(0.0, 100.0);
        self.mpv.set("volume", &self.volume.to_string());
    }

    /// (kind, id, name, chosen) of every sound and subtitle track
    pub fn tracks(&self) -> Vec<(String, String, String, bool)> {
        let count = self.mpv.get("track-list/count").and_then(|n| n.parse().ok()).unwrap_or(0);
        let mut list = Vec::new();
        for n in 0..count {
            let get = |key: &str| self.mpv.get(&format!("track-list/{n}/{key}")).unwrap_or_default();
            let kind = get("type");
            if kind != "audio" && kind != "sub" {
                continue;
            }
            let (language, title) = (language_name(&get("lang")), get("title"));
            let name = match (language.is_empty(), title.is_empty()) {
                (false, false) if title.to_lowercase().contains(&language.to_lowercase()) => title,
                (false, false) => format!("{language} ({title})"),
                (false, true) => language,
                (true, false) => title,
                (true, true) => format!("Track {}", get("id")),
            };
            list.push((kind, get("id"), name, get("selected") == "yes"));
        }
        list
    }

    pub fn choose_track(&self, kind: &str, id: &str) {
        self.mpv.set(if kind == "audio" { "aid" } else { "sid" }, id);
    }
}

/// chapter names people give the credits
fn is_credits(chapter: &str) -> bool {
    let name = chapter.trim().to_lowercase();
    ["credits", "end credits", "closing credits", "ending", "ending credits", "outro", "ed"].contains(&name.as_str())
}

/// does the picture change size between these two moments?
fn picture(credits: Option<credits::Window>, before: f64, now: f64, small: bool, leave_big: bool) -> Then {
    let Some(window) = credits else { return Then::Nothing };
    let past_scene = window.back_at.is_some_and(|back| now >= back - 1.0);
    if small {
        // also after jumping back to before the credits
        return if past_scene || now < window.shrink_at { Then::Grow } else { Then::Nothing };
    }
    // only when playback runs into the credits; jumping into them is a wish to see them
    let ran_into = before < window.shrink_at && now >= window.shrink_at && now - before < 3.0;
    if ran_into && !past_scene && !leave_big { Then::Shrink } else { Then::Nothing }
}

fn language_name(code: &str) -> String {
    match code {
        "en" | "eng" => "English",
        "ja" | "jpn" => "Japanese",
        "es" | "spa" => "Spanish",
        "fr" | "fre" | "fra" => "French",
        "de" | "ger" | "deu" => "German",
        "it" | "ita" => "Italian",
        "pt" | "por" => "Portuguese",
        "ko" | "kor" => "Korean",
        "zh" | "chi" | "zho" => "Chinese",
        "ru" | "rus" => "Russian",
        "ar" | "ara" => "Arabic",
        "hi" | "hin" => "Hindi",
        "vi" | "vie" => "Vietnamese",
        "th" | "tha" => "Thai",
        "my" | "bur" | "mya" => "Burmese",
        "und" => "",
        other => other,
    }
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    const CREDITS: Option<credits::Window> = Some(credits::Window { shrink_at: 1268.0, back_at: Some(1393.0) });

    #[test]
    fn shrinks_when_playback_runs_into_the_credits() {
        assert_eq!(picture(CREDITS, 1267.8, 1268.05, false, false), Then::Shrink);
        assert_eq!(picture(CREDITS, 1200.0, 1200.2, false, false), Then::Nothing);
        assert_eq!(picture(None, 1267.8, 1268.05, false, false), Then::Nothing);
    }

    #[test]
    fn jumping_into_the_credits_keeps_the_picture_big() {
        assert_eq!(picture(CREDITS, 900.0, 1300.0, false, false), Then::Nothing);
    }

    #[test]
    fn comes_back_for_the_scene_after_the_credits_and_after_a_jump_back() {
        assert_eq!(picture(CREDITS, 1391.9, 1392.1, true, false), Then::Grow);
        assert_eq!(picture(CREDITS, 1300.0, 1100.0, true, false), Then::Grow);
        assert_eq!(picture(CREDITS, 1392.2, 1392.4, false, false), Then::Nothing);
    }

    #[test]
    fn stays_big_when_the_person_wants_it_big() {
        assert_eq!(picture(CREDITS, 1267.8, 1268.05, false, true), Then::Nothing);
    }
}
