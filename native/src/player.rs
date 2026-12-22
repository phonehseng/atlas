//! one video at a time: a silent clip on a title's page, or the real thing. decides nothing on its own except when
//! the picture shrinks for the credits, when it comes back, and that a title is over only when its file is
use crate::credits;
use crate::library::Library;
use crate::mpv::{Event, Mpv};
use crate::settings::Settings;
use crate::upscale::{State, Wish};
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

/// the tracks a person chose, by name because each file numbers them its own way.
/// None: nothing was chosen. an empty name: no subtitles
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tracks {
    pub subtitles: Option<String>,
    pub sound: Option<String>,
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
    pub muted: bool,
    pub speed: f64,
    /// the size of the subtitles, 1 for normal, and how many seconds later than written they show
    pub subtitle_size: f64,
    pub subtitle_delay: f64,
    pub chosen: Tracks,
    intro: Option<(f64, f64)>,
    credits: Option<credits::Window>,
    /// the picture is small because of the credits
    pub in_credits: bool,
    /// the person made it big again during these credits, so leave it
    leave_big: bool,
    saved: Instant,
    /// it was looked at whether this video can be heard
    heard: bool,
}

impl Player {
    pub fn start(host: isize, settings: &Settings, on_event: impl Fn(Event) + Send + 'static) -> Result<Self, String> {
        let language = settings.text("sub_lang");
        let volume = settings.number("base_volume", 80.0);
        let size = settings.number("sub_size", 1.0);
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
            ("sub-scale", size.to_string()),
            // enough to ride out a busy disk without holding a film in memory
            ("demuxer-max-bytes", "150MiB".into()),
            ("demuxer-max-back-bytes", "50MiB".into()),
            // the sound follows windows, also when headphones come or go. atlas 1.x kept one device by its number, and once
            // that was gone nothing was heard and nothing said why
            ("audio-device", "auto".into()),
            ("volume", volume.to_string()),
            ("ao", if std::env::var_os("ATLAS_SILENT").is_some() { "null" } else { "" }.into()),
        ]
        .into_iter()
        .filter(|(_, value): &(&str, String)| !value.is_empty())
        .collect();
        let mpv = Mpv::start(&options, on_event)?;
        mpv.choose_upscaling(Wish::from_word(&settings.text("upscaling")));
        Ok(Self {
            mpv,
            item: 0,
            mode: Mode::Clip,
            position: 0.0,
            duration: 0.0,
            paused: false,
            showing: false,
            volume,
            muted: false,
            speed: 1.0,
            subtitle_size: size,
            subtitle_delay: 0.0,
            chosen: Tracks::default(),
            intro: None,
            credits: None,
            in_credits: false,
            leave_big: false,
            saved: Instant::now(),
            heard: false,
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
        self.intro = None;
        self.in_credits = false;
        self.leave_big = false;
        self.saved = Instant::now();
        let anime = title.anime || library.find(&title.series_id).is_some_and(|show| library.items[show].anime);
        self.mpv.begin(mode == Mode::Film, anime);
        self.mpv.set("mute", if mode == Mode::Clip || self.muted { "yes" } else { "no" });
        self.mpv.set("sub-visibility", if mode == Mode::Clip { "no" } else { "yes" });
        if same_file {
            // the clip becomes the film: the file is open already, so it's only a jump
            self.position = start;
            self.mpv.command(&["seek", &start.to_string(), "absolute+exact"]);
        } else {
            self.showing = false;
            self.heard = false;
            self.position = start;
            self.duration = title.runtime;
            // the last file's track numbers mean something else in this one
            self.mpv.set("sid", "auto");
            self.mpv.set("aid", "auto");
            self.set_subtitle_delay(0.0);
            let share = mode == Mode::Clip && title.runtime == 0.0;
            self.mpv.set("start", &if share { format!("{}%", CLIP_AT * 100.0) } else { start.to_string() });
            self.mpv.command(&["loadfile", &title.path]);
        }
        self.mpv.set("pause", "no");
        self.find_markers(library);
    }

    pub fn event(&mut self, library: &mut Library, event: Event) -> Then {
        match event {
            Event::Showing => self.showing = true,
            Event::Loaded => {
                self.use_tracks();
                self.find_markers(library);
            }
            Event::Duration(duration) => {
                self.duration = duration;
                self.find_markers(library);
            }
            Event::Paused(paused) => self.paused = paused,
            Event::Position(position) => return self.moved(library, position),
            Event::Failed => return Then::BrokeOff,
            Event::End(position) => {
                self.position = position;
                if self.mode == Mode::Clip {
                    return Then::Nothing;
                }
                let whole = credits::finished(position, self.duration)
                    || self.picture_length().is_some_and(|length| credits::finished(position, length));
                if whole {
                    self.position = self.duration.max(position); // seen to the end, whatever the file calls its length
                }
                self.save(library);
                return if whole { Then::Over } else { Then::BrokeOff };
            }
        }
        Then::Nothing
    }

    /// where the intro and the credits are: markers from the library, or chapters that say so
    pub fn find_markers(&mut self, library: &Library) {
        if self.mode == Mode::Clip {
            return;
        }
        let count: usize = self.mpv.get("chapter-list/count").and_then(|count| count.parse().ok()).unwrap_or(0);
        let start = |n: usize| self.mpv.get(&format!("chapter-list/{n}/time")).and_then(|time| time.parse::<f64>().ok());
        let part = |names: &[&str]| {
            let named = |n: &usize| self.mpv.get(&format!("chapter-list/{n}/title")).is_some_and(|name| is_one_of(&name, names));
            let n = (0..count).rev().find(named)?;
            Some((start(n)?, start(n + 1).filter(|_| n + 1 < count).unwrap_or(self.duration)))
        };
        self.credits = library
            .credits(self.item, self.duration)
            .or_else(|| part(&CREDITS).and_then(|(start, end)| credits::window(start, end, self.duration)));
        self.intro = library
            .intro(self.item, self.duration)
            .or_else(|| part(&INTRO).and_then(|(start, end)| credits::intro(start, end, self.duration)));
    }

    /// where the intro ends, while it plays
    pub fn intro_end(&self) -> Option<f64> {
        let (start, end) = self.intro.filter(|_| self.mode == Mode::Film && self.showing)?;
        // the last moments aren't worth a button that is gone before it is reached
        (self.position >= start && self.position < end - 3.0).then_some(end)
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
            if !std::mem::replace(&mut self.heard, true) {
                let output = self.mpv.get("current-ao").unwrap_or_default();
                let track = self.mpv.get("aid").unwrap_or_default();
                crate::log::write(&format!("sound track {track} through {}", if output.is_empty() { "nothing" } else { &output }));
            }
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
        // until the length is known only the start is
        let last = if self.duration > 0.0 { (self.duration - 1.0).max(0.0) } else { f64::MAX };
        let to = seconds.clamp(0.0, last);
        self.position = to;
        self.mpv.command(&["seek", &to.to_string(), "absolute+exact"]);
    }

    pub fn set_volume(&mut self, volume: f64) {
        self.volume = volume.clamp(0.0, 100.0);
        self.mpv.set("volume", &self.volume.to_string());
        if self.muted {
            self.toggle_mute();
        }
    }

    pub fn toggle_mute(&mut self) {
        self.muted = !self.muted;
        self.mpv.set("mute", if self.muted { "yes" } else { "no" });
    }

    pub fn set_speed(&mut self, speed: f64) {
        self.speed = speed;
        self.mpv.set("speed", &speed.to_string());
    }

    pub fn set_subtitle_size(&mut self, size: f64) {
        self.subtitle_size = size;
        self.mpv.set("sub-scale", &size.to_string());
    }

    pub fn set_subtitle_delay(&mut self, seconds: f64) {
        self.subtitle_delay = seconds;
        self.mpv.set("sub-delay", &seconds.to_string());
    }

    /// shows the subtitles in this file from now on
    pub fn add_subtitles(&self, file: &str) {
        self.mpv.command(&["sub-add", file, "select"]);
    }

    pub fn upscaling(&self) -> State {
        self.mpv.upscaling()
    }

    pub fn choose_upscaling(&self, wish: Wish) {
        self.mpv.choose_upscaling(wish);
    }

    /// what the player itself says, for tests
    #[cfg(debug_assertions)]
    pub fn facts(&self) -> String {
        let names = ["time-pos", "speed", "sid", "aid", "sub-scale", "sub-delay", "mute", "volume", "vf", "scale", "glsl-shaders", "current-ao", "audio-device"];
        let facts = names.map(|name| format!("{name}={}", self.mpv.get(name).unwrap_or_default().chars().take(60).collect::<String>()));
        format!("player {}", facts.join(" | "))
    }

    /// how long the picture and the sound are by themselves, when the file says so. subtitles that go on after them make
    /// the whole file look longer
    fn picture_length(&self) -> Option<f64> {
        let count: usize = self.mpv.get("track-list/count")?.parse().ok()?;
        let get = |n: usize, key: &str| self.mpv.get(&format!("track-list/{n}/{key}"));
        let playing = |n: &usize| get(*n, "selected").is_some_and(|on| on == "yes") && get(*n, "type").is_some_and(|kind| kind != "sub");
        let lengths = (0..count).filter(playing).filter_map(|n| seconds(&get(n, "metadata/by-key/DURATION")?));
        lengths.reduce(f64::max).filter(|length| *length > 0.0)
    }

    /// what was chosen for this film or show before
    fn use_tracks(&self) {
        let list = self.tracks();
        for (kind, wish) in [("sub", &self.chosen.subtitles), ("audio", &self.chosen.sound)] {
            if let Some(id) = wish.as_ref().and_then(|name| wanted_track(&list, kind, name)) {
                self.choose_track(kind, &id);
            }
        }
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

/// "00:23:41.500000000" in seconds
fn seconds(time: &str) -> Option<f64> {
    time.split(':').try_fold(0.0, |sum, part| Some(sum * 60.0 + part.parse::<f64>().ok()?))
}

/// chapter names people give the credits and the intro
const CREDITS: [&str; 7] = ["credits", "end credits", "closing credits", "ending", "ending credits", "outro", "ed"];
const INTRO: [&str; 7] = ["intro", "opening", "op", "opening credits", "opening theme", "opening song", "title sequence"];

fn is_one_of(chapter: &str, names: &[&str]) -> bool {
    names.contains(&chapter.trim().to_lowercase().as_str())
}

/// the track with this name, or else the fullest one in the same language; "no" when the person wanted none
pub fn wanted_track(list: &[(String, String, String, bool)], kind: &str, name: &str) -> Option<String> {
    if name.is_empty() {
        return Some("no".into());
    }
    let of_kind = || list.iter().filter(|track| track.0 == kind);
    // these only translate signs and songs, or the few lines in another language
    let partial = |name: &str| ["sign", "song", "forced"].iter().any(|word| name.to_lowercase().contains(word));
    let same_language = || of_kind().filter(|track| language_in(&track.2) == language_in(name));
    let found = of_kind().find(|track| track.2 == name).or_else(|| same_language().find(|track| !partial(&track.2))).or_else(|| same_language().next());
    found.map(|track| track.1.clone())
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

/// the codes files use for a language, and its name
const LANGUAGES: [(&[&str], &str); 15] = [
    (&["en", "eng"], "English"),
    (&["ja", "jpn"], "Japanese"),
    (&["es", "spa"], "Spanish"),
    (&["fr", "fre", "fra"], "French"),
    (&["de", "ger", "deu"], "German"),
    (&["it", "ita"], "Italian"),
    (&["pt", "por"], "Portuguese"),
    (&["ko", "kor"], "Korean"),
    (&["zh", "chi", "zho"], "Chinese"),
    (&["ru", "rus"], "Russian"),
    (&["ar", "ara"], "Arabic"),
    (&["hi", "hin"], "Hindi"),
    (&["vi", "vie"], "Vietnamese"),
    (&["th", "tha"], "Thai"),
    (&["my", "bur", "mya"], "Burmese"),
];

fn language_name(code: &str) -> String {
    let known = LANGUAGES.iter().find(|(codes, _)| codes.contains(&code)).map(|(_, name)| *name);
    known.unwrap_or(if code == "und" { "" } else { code }).to_string()
}

/// the language in the name of a track: "English SRT", "English [NF]" and "English (Full)" are all english
fn language_in(name: &str) -> &str {
    let named = LANGUAGES.iter().filter_map(|(_, language)| Some((name.find(language)?, *language)));
    named.min().map(|(_, language)| language).unwrap_or(name.split(' ').next().unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: Option<credits::Window> = Some(credits::Window { shrink_at: 1268.0, back_at: Some(1393.0) });

    #[test]
    fn shrinks_when_playback_runs_into_the_credits() {
        assert_eq!(picture(WINDOW, 1267.8, 1268.05, false, false), Then::Shrink);
        assert_eq!(picture(WINDOW, 1200.0, 1200.2, false, false), Then::Nothing);
        assert_eq!(picture(None, 1267.8, 1268.05, false, false), Then::Nothing);
    }

    #[test]
    fn jumping_into_the_credits_keeps_the_picture_big() {
        assert_eq!(picture(WINDOW, 900.0, 1300.0, false, false), Then::Nothing);
    }

    #[test]
    fn comes_back_for_the_scene_after_the_credits_and_after_a_jump_back() {
        assert_eq!(picture(WINDOW, 1391.9, 1392.1, true, false), Then::Grow);
        assert_eq!(picture(WINDOW, 1300.0, 1100.0, true, false), Then::Grow);
        assert_eq!(picture(WINDOW, 1392.2, 1392.4, false, false), Then::Nothing);
    }

    #[test]
    fn the_same_choice_is_found_in_an_episode_with_other_numbers() {
        let track = |kind: &str, id: &str, name: &str| (kind.to_string(), id.to_string(), name.to_string(), false);
        let list = [track("audio", "1", "Japanese"), track("sub", "1", "English (Signs)"), track("sub", "2", "English (Full)"), track("sub", "3", "French")];
        assert_eq!(wanted_track(&list, "sub", "English (Full)").as_deref(), Some("2"));
        assert_eq!(wanted_track(&list, "sub", "French (Forced)").as_deref(), Some("3"));
        assert_eq!(wanted_track(&list, "sub", "English (SDH)").as_deref(), Some("2")); // not the one with only signs
        assert_eq!(wanted_track(&list, "sub", "").as_deref(), Some("no"));
        assert_eq!(wanted_track(&list, "audio", "English"), None);
    }

    #[test]
    fn one_language_goes_by_many_names() {
        for name in ["English", "English SRT", "English [NF]", "English (SDH)", "Full English subtitles"] {
            assert_eq!(language_in(name), "English");
        }
        assert_eq!(language_in("nld (Volledig)"), "nld");
        let track = |id: &str, name: &str| ("sub".to_string(), id.to_string(), name.to_string(), false);
        let list = [track("1", "English Signs/Songs [NF]"), track("2", "English [NF]"), track("3", "Dutch")];
        assert_eq!(wanted_track(&list, "sub", "English SRT").as_deref(), Some("2"));
    }

    #[test]
    fn reads_the_length_of_a_track() {
        assert_eq!(seconds("00:23:41.500000000"), Some(1421.5));
        assert_eq!(seconds("unknown"), None);
    }

    #[test]
    fn stays_big_when_the_person_wants_it_big() {
        assert_eq!(picture(WINDOW, 1267.8, 1268.05, false, true), Then::Nothing);
    }
}
