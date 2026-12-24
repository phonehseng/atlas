//! one video at a time: a silent clip on a title's page, or the real thing. decides nothing on its own except when
//! the picture shrinks for the credits, when it comes back, and that a title is over only when its file is
use crate::credits;
use crate::languages::{self, LANGUAGES};
use crate::library::Library;
use crate::mpv::{Event, Mpv};
use crate::nas;
use crate::settings::Settings;
use crate::trailers::Trailer;
use crate::upscale::{State, Wish};
use std::time::{Duration, Instant};

/// a clip starts this far in: past the titles, too early to give the story away
const CLIP_AT: f64 = 0.15;
const CLIP_LENGTH: f64 = 75.0;
/// a clip is small, so its words are a little larger to be readable
const CLIP_WORDS: f64 = 1.3;
const SAVE_EVERY: Duration = Duration::from_secs(10);
/// the kinds of sound a receiver or soundbar can unpack itself
const FOR_RECEIVERS: &str = "ac3,eac3,dts,dts-hd,truehd";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Clip,
    Film,
    /// a tv channel: no title of the library, without a length and never finished
    Live,
}

impl Mode {
    /// is it remembered what was watched and how far? not of a clip, and a channel can't be gone on with
    pub fn is_remembered(self) -> bool {
        self == Self::Film
    }
}

/// a tv channel is nowhere in the library
const NO_ITEM: usize = usize::MAX;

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
    /// the person has a receiver that should get the sound as it is in the file
    to_receiver: bool,
    /// mpv leaves the sound as it is now
    untouched: bool,
    /// clips are silent, with words instead, until somebody turns their sound on
    pub clip_sound: bool,
    /// this clip is a trailer: all of it, from the internet
    pub trailer: bool,
    /// the subtitles mpv chose for a film by itself, while a clip shows others
    usual: Option<String>,
    /// the file is open, so subtitles can be added to it
    open: bool,
    /// subtitles beside the video that aren't added yet
    words: Vec<nas::Words>,
    /// they were added, and one of them may be the right one
    words_coming: bool,
    language: String,
    /// the codes of what anime should be spoken in, and everything else
    spoken: (String, String),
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
    /// the person wants the picture small during credits
    pub small_credits: bool,
    /// an intro is only skipped once by itself, so somebody can go back to hear it
    pub intro_skipped: bool,
    saved: Instant,
    /// it was looked at whether this video can be heard
    heard: bool,
}

impl Player {
    pub fn start(host: isize, settings: &Settings, on_event: impl Fn(Event) + Send + 'static) -> Result<Self, String> {
        let language = language(settings);
        let volume = settings.number("base_volume", 80.0);
        let size = settings.number("sub_size", 1.0);
        let options: Vec<(&str, String)> = [
            ("wid", host.to_string()),
            ("vo", "gpu-next".into()),
            ("gpu-api", "d3d11".into()),
            ("hwdec", decoding(settings.flag("hwdec", true)).into()),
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
            ("slang", format!("{},eng,en", languages::codes(&language))),
            ("alang", spoken(settings, false)),
            ("subs-with-matching-audio", "forced".into()),
            ("sub-font", "Segoe UI Semibold".into()),
            ("sub-font-size", "42".into()),
            ("sub-scale", size.to_string()),
            // enough to ride out a busy disk without holding a film in memory
            ("demuxer-max-bytes", "150MiB".into()),
            ("demuxer-max-back-bytes", "50MiB".into()),
            // the sound follows windows, also when headphones come or go. atlas 1.x kept one device by its number, and
            // once that was gone nothing was heard and nothing said why
            ("audio-device", "auto".into()),
            ("volume", volume.to_string()),
            // what the player says about itself, for tests
            (
                "log-file",
                if cfg!(debug_assertions) {
                    std::env::var("ATLAS_MPV_LOG").unwrap_or_default()
                } else {
                    String::new()
                },
            ),
            (
                "ao",
                if std::env::var_os("ATLAS_SILENT").is_some() {
                    "null"
                } else {
                    ""
                }
                .into(),
            ),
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
            to_receiver: settings.flag("passthrough", false),
            untouched: false,
            clip_sound: false,
            trailer: false,
            usual: None,
            open: false,
            words: Vec::new(),
            words_coming: false,
            language: if language.is_empty() { "eng".into() } else { language },
            spoken: (spoken(settings, true), spoken(settings, false)),
            speed: 1.0,
            subtitle_size: size,
            subtitle_delay: 0.0,
            chosen: Tracks::default(),
            intro: None,
            credits: None,
            in_credits: false,
            leave_big: false,
            small_credits: true,
            intro_skipped: false,
            saved: Instant::now(),
            heard: false,
        })
    }

    pub fn play(&mut self, library: &Library, item: usize, mode: Mode, from_start: bool) {
        let same_file = self.showing && self.item == item && self.mode == Mode::Clip && mode == Mode::Film;
        let title = &library.items[item];
        let resume = if from_start {
            0.0
        } else {
            library.watched(item).position
        };
        // a title whose length isn't known yet starts its clip by share instead
        let start = if mode == Mode::Clip {
            title.runtime * CLIP_AT
        } else {
            (resume - 3.0).max(0.0)
        };
        self.item = item;
        self.mode = mode;
        self.credits = None;
        self.intro = None;
        self.in_credits = false;
        self.leave_big = false;
        self.intro_skipped = false;
        self.saved = Instant::now();
        let anime = title.anime
            || library
                .find(&title.series_id)
                .is_some_and(|show| library.items[show].anime);
        self.trailer = false;
        self.mpv.begin(mode == Mode::Film, anime);
        self.mpv
            .set("alang", if anime { &self.spoken.0 } else { &self.spoken.1 });
        let place = if title.remote {
            nas::video(&title.id).unwrap_or_default()
        } else {
            title.path.clone()
        };
        self.sound_or_words();
        if same_file {
            // the clip becomes the film: the file is open already, so it's only a jump
            self.position = start;
            self.mpv.command(&["seek", &start.to_string(), "absolute+exact"]);
            if let Some(usual) = self.usual.take() {
                self.choose_track("sub", &usual);
            }
            self.use_tracks();
        } else {
            self.beside(None);
            self.forget_words();
            // only the nas hears who is watching
            self.mpv.set(
                "http-header-fields",
                &if title.remote {
                    nas::header().unwrap_or_default()
                } else {
                    String::new()
                },
            );
            self.showing = false;
            self.heard = false;
            self.position = start;
            self.duration = title.runtime;
            // the last file's track numbers mean something else in this one
            self.mpv.set("sid", "auto");
            self.mpv.set("aid", "auto");
            self.set_subtitle_delay(0.0);
            let share = mode == Mode::Clip && title.runtime == 0.0;
            self.mpv.set(
                "start",
                &if share {
                    format!("{}%", CLIP_AT * 100.0)
                } else {
                    start.to_string()
                },
            );
            self.mpv.command(&["loadfile", &place]);
        }
        self.mpv.set("pause", "no");
        self.find_markers(library);
    }

    /// a trailer of something that isn't here
    pub fn play_trailer(&mut self, item: usize, trailer: &Trailer) {
        self.item = item;
        self.mode = Mode::Clip;
        self.trailer = true;
        self.credits = None;
        self.intro = None;
        self.showing = false;
        self.position = 0.0;
        self.duration = 0.0;
        self.mpv.begin(false, false);
        self.mpv.set("alang", &self.spoken.1);
        self.sound_or_words();
        self.beside(Some(trailer));
        self.forget_words();
        self.mpv.set("http-header-fields", "");
        self.mpv.set("sid", "auto");
        self.mpv.set("aid", "auto");
        self.mpv.set("start", "0");
        self.mpv.command(&["loadfile", &trailer.video]);
        self.mpv.set("pause", "no");
    }

    /// nothing plays until the stream of a tv channel comes
    pub fn wait_for_live(&mut self) {
        self.item = NO_ITEM;
        self.mode = Mode::Live;
        self.trailer = false;
        self.credits = None;
        self.intro = None;
        self.in_credits = false;
        self.showing = false;
        self.paused = false;
        self.position = 0.0;
        self.duration = 0.0;
        self.chosen = Tracks::default();
        self.forget_words();
        self.mpv.command(&["stop"]);
    }

    pub fn play_live(&mut self, address: &str) {
        self.wait_for_live();
        self.mpv.begin(true, false);
        self.mpv.set("alang", &self.spoken.1);
        self.sound_or_words();
        self.beside(None);
        self.mpv.set("http-header-fields", "");
        // whoever makes the channel has drawn the words into the picture
        self.mpv.set("sid", "no");
        self.mpv.set("aid", "auto");
        // not at a certain second: where the channel is now
        self.mpv.set("start", "none");
        self.mpv.command(&["loadfile", address]);
        self.mpv.set("pause", "no");
    }

    /// subtitles that lie beside this video on the nas
    pub fn add_words(&mut self, words: Vec<nas::Words>) {
        self.words = words;
        if !self.open {
            return; // they are added once it is
        }
        for (place, name, language) in std::mem::take(&mut self.words) {
            self.words_coming = true;
            self.mpv.command(&[
                "sub-add",
                &place,
                "auto",
                if name.is_empty() { "from your NAS" } else { &name },
                &language,
            ]);
        }
    }

    fn forget_words(&mut self) {
        self.open = false;
        self.words.clear();
        self.words_coming = false;
    }

    /// what belongs to the next video without being in its file. each video gets only its own
    fn beside(&self, trailer: Option<&Trailer>) {
        let sound = trailer
            .map(|trailer| trailer.sound.clone())
            .filter(|sound| !sound.is_empty());
        let words = trailer
            .and_then(|trailer| trailer.subtitles.as_ref())
            .map(|file| file.display().to_string());
        for (list, one) in [("audio-files", sound), ("sub-files", words)] {
            self.mpv.command(&["change-list", list, "clr", ""]);
            if let Some(one) = one {
                self.mpv.command(&["change-list", list, "append", &one]);
            }
        }
    }

    /// a clip that can't be heard shows what is said
    fn sound_or_words(&mut self) {
        self.pass_sound_on();
        let clip = self.mode == Mode::Clip;
        let silent = if clip { !self.clip_sound } else { self.muted };
        let wanted = self.chosen.subtitles.as_ref().is_some_and(|name| !name.is_empty());
        self.mpv.set("mute", if silent { "yes" } else { "no" });
        self.mpv
            .set("sub-visibility", if !clip || silent || wanted { "yes" } else { "no" });
        self.mpv.set(
            "sub-scale",
            &(self.subtitle_size * if clip { CLIP_WORDS } else { 1.0 }).to_string(),
        );
    }

    pub fn toggle_clip_sound(&mut self) {
        self.clip_sound = !self.clip_sound;
        self.sound_or_words();
    }

    /// is this the end of a video that waits there?
    pub fn at_end(&self) -> bool {
        self.paused && self.duration > 0.0 && self.position >= self.duration - 0.5
    }

    pub fn event(&mut self, library: &mut Library, event: Event) -> Then {
        if self.mode == Mode::Live {
            return self.live_event(event);
        }
        match event {
            Event::Showing => self.showing = true,
            Event::Loaded => {
                self.usual = self.mpv.get("sid");
                self.use_tracks();
                self.find_markers(library);
                self.open = true;
                let words = std::mem::take(&mut self.words);
                self.add_words(words);
            }
            // each file tells once, and the last one may be the one that is wanted
            Event::Tracks if self.words_coming => self.use_tracks(),
            Event::Tracks => {}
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
                    || self
                        .picture_length()
                        .is_some_and(|length| credits::finished(position, length));
                if whole {
                    self.position = self.duration.max(position); // seen to the end, whatever the file calls its length
                }
                self.save(library);
                return if whole { Then::Over } else { Then::BrokeOff };
            }
        }
        Then::Nothing
    }

    /// a channel only starts and stops, and none of it is kept
    fn live_event(&mut self, event: Event) -> Then {
        match event {
            Event::Showing => self.showing = true,
            Event::Paused(paused) => self.paused = paused,
            Event::Position(position) => self.position = position,
            // a channel has no end, so this is the stream that stopped
            Event::Failed | Event::End(_) => return Then::BrokeOff,
            Event::Loaded | Event::Tracks | Event::Duration(_) => {}
        }
        Then::Nothing
    }

    /// where the intro and the credits are: markers from the library, or chapters that say so
    pub fn find_markers(&mut self, library: &Library) {
        if self.mode != Mode::Film {
            return;
        }
        let count: usize = self
            .mpv
            .get("chapter-list/count")
            .and_then(|count| count.parse().ok())
            .unwrap_or(0);
        let start = |n: usize| {
            self.mpv
                .get(&format!("chapter-list/{n}/time"))
                .and_then(|time| time.parse::<f64>().ok())
        };
        let part = |names: &[&str]| {
            let named = |n: &usize| {
                self.mpv
                    .get(&format!("chapter-list/{n}/title"))
                    .is_some_and(|name| is_one_of(&name, names))
            };
            let n = (0..count).rev().find(named)?;
            Some((
                start(n)?,
                start(n + 1).filter(|_| n + 1 < count).unwrap_or(self.duration),
            ))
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
            if !self.trailer && position > self.duration * CLIP_AT + CLIP_LENGTH && !self.paused {
                self.mpv.set("pause", "yes");
            }
            return Then::Nothing;
        }
        if self.saved.elapsed() >= SAVE_EVERY && !self.paused {
            self.save(library);
            if !std::mem::replace(&mut self.heard, true) {
                let output = self.mpv.get("current-ao").unwrap_or_default();
                let track = self.mpv.get("aid").unwrap_or_default();
                let how = if self.at_receiver() { ", untouched" } else { "" };
                crate::log::write(&format!(
                    "sound track {track} through {}{how}",
                    if output.is_empty() { "nothing" } else { &output }
                ));
            }
        }
        let then = picture(
            self.credits.filter(|_| self.small_credits),
            before,
            position,
            self.in_credits,
            self.leave_big,
        );
        match then {
            Then::Shrink => self.in_credits = true,
            Then::Grow => self.in_credits = false,
            _ => {}
        }
        then
    }

    pub fn save(&mut self, library: &mut Library) {
        self.saved = Instant::now();
        if self.mode.is_remembered() && self.showing {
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
        let last = if self.duration > 0.0 {
            (self.duration - 1.0).max(0.0)
        } else {
            f64::MAX
        };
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
        self.pass_sound_on();
    }

    pub fn use_receiver(&mut self, on: bool) {
        self.to_receiver = on;
        self.pass_sound_on();
    }

    /// sound for a receiver can't be changed on the way, so it is unpacked here while it is muted or at another speed.
    /// a clip never is passed on: the receiver would switch over for every preview
    fn pass_sound_on(&mut self) {
        let untouched = self.to_receiver && self.mode == Mode::Film && !self.muted && self.speed == 1.0;
        if untouched == self.untouched {
            return;
        }
        self.untouched = untouched;
        self.mpv.set("audio-spdif", if untouched { FOR_RECEIVERS } else { "" });
        // mpv only looks at that when a track begins
        if let Some(track) = self.mpv.get("aid").filter(|track| track.parse::<i64>().is_ok()) {
            self.mpv.set("aid", "no");
            self.mpv.set("aid", &track);
        }
    }

    /// does a receiver get this sound as it is? then it also decides how loud it is. mpv unpacks the sound after all
    /// when nothing there can
    pub fn at_receiver(&self) -> bool {
        self.untouched
            && self
                .mpv
                .get("audio-out-params/format")
                .is_some_and(|format| format.starts_with("spdif-"))
    }

    pub fn set_speed(&mut self, speed: f64) {
        self.speed = speed;
        self.mpv.set("speed", &speed.to_string());
        self.pass_sound_on();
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

    /// from the next video on
    pub fn prefer_languages(&mut self, settings: &Settings) {
        self.language = language(settings);
        self.mpv
            .set("slang", &format!("{},eng,en", languages::codes(&self.language)));
        self.spoken = (spoken(settings, true), spoken(settings, false));
    }

    pub fn use_graphics_card(&self, on: bool) {
        self.mpv.set("hwdec", decoding(on));
    }

    pub fn choose_upscaling(&self, wish: Wish) {
        self.mpv.choose_upscaling(wish);
    }

    /// what the player itself says, for tests
    #[cfg(debug_assertions)]
    pub fn facts(&self) -> String {
        let names = [
            "time-pos",
            "duration",
            "height",
            "sub-visibility",
            "sub-text",
            "speed",
            "sid",
            "aid",
            "sub-scale",
            "sub-delay",
            "mute",
            "volume",
            "vf",
            "scale",
            "glsl-shaders",
            "current-ao",
            "audio-device",
            "audio-out-params/format",
        ];
        let facts = names.map(|name| {
            format!(
                "{name}={}",
                self.mpv
                    .get(name)
                    .unwrap_or_default()
                    .chars()
                    .take(60)
                    .collect::<String>()
            )
        });
        format!("player {}", facts.join(" | "))
    }

    /// how long the picture and the sound are by themselves, when the file says so. subtitles that go on after them
    /// make the whole file look longer
    fn picture_length(&self) -> Option<f64> {
        let count: usize = self.mpv.get("track-list/count")?.parse().ok()?;
        let get = |n: usize, key: &str| self.mpv.get(&format!("track-list/{n}/{key}"));
        let playing = |n: &usize| {
            get(*n, "selected").is_some_and(|on| on == "yes") && get(*n, "type").is_some_and(|kind| kind != "sub")
        };
        let lengths = (0..count)
            .filter(playing)
            .filter_map(|n| seconds(&get(n, "metadata/by-key/DURATION")?));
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
        // mpv leaves subtitles out when the sound is in a language the person knows, but nobody hears a clip
        if self.mode == Mode::Clip && self.chosen.subtitles.as_ref().is_none_or(|name| name.is_empty()) {
            // a trailer comes with the right ones or none
            let only = || list.iter().find(|track| track.0 == "sub").map(|track| track.1.clone());
            let words = if self.trailer {
                only()
            } else {
                spoken_words(&list, self.language.clone())
            }
            .unwrap_or("no".into());
            self.choose_track("sub", &words);
        }
    }

    /// (kind, id, name, chosen) of every sound and subtitle track
    pub fn tracks(&self) -> Vec<(String, String, String, bool)> {
        let count = self
            .mpv
            .get("track-list/count")
            .and_then(|n| n.parse().ok())
            .unwrap_or(0);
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
    time.split(':')
        .try_fold(0.0, |sum, part| Some(sum * 60.0 + part.parse::<f64>().ok()?))
}

/// chapter names people give the credits and the intro
const CREDITS: [&str; 7] = [
    "credits",
    "end credits",
    "closing credits",
    "ending",
    "ending credits",
    "outro",
    "ed",
];
const INTRO: [&str; 7] = [
    "intro",
    "opening",
    "op",
    "opening credits",
    "opening theme",
    "opening song",
    "title sequence",
];

fn is_one_of(chapter: &str, names: &[&str]) -> bool {
    names.contains(&chapter.trim().to_lowercase().as_str())
}

/// who unpacks the video: the graphics card, or the processor when that one gets it wrong
fn decoding(graphics_card: bool) -> &'static str {
    if graphics_card { "d3d11va,auto-safe" } else { "no" }
}

/// the track with this name, or else the fullest one in the same language; "no" when the person wanted none
pub fn wanted_track(list: &[(String, String, String, bool)], kind: &str, name: &str) -> Option<String> {
    if name.is_empty() {
        return Some("no".into());
    }
    let of_kind = || list.iter().filter(|track| track.0 == kind);
    // these only translate signs and songs, or the few lines in another language
    let partial = |name: &str| {
        ["sign", "song", "forced"]
            .iter()
            .any(|word| name.to_lowercase().contains(word))
    };
    let same_language = || of_kind().filter(|track| language_in(&track.2) == language_in(name));
    let found = of_kind()
        .find(|track| track.2 == name)
        .or_else(|| same_language().find(|track| !partial(&track.2)))
        .or_else(|| same_language().next());
    found.map(|track| track.1.clone())
}

/// the subtitles with everything that is said, in this language or else in english
fn spoken_words(list: &[(String, String, String, bool)], language: String) -> Option<String> {
    let of = |language: &str| {
        wanted_track(list, "sub", language).filter(|_| {
            list.iter()
                .any(|track| track.0 == "sub" && language_in(&track.2) == language)
        })
    };
    of(&language).or_else(|| of("English"))
}

/// does the picture change size between these two moments?
fn picture(credits: Option<credits::Window>, before: f64, now: f64, small: bool, leave_big: bool) -> Then {
    let Some(window) = credits else { return Then::Nothing };
    let past_scene = window.back_at.is_some_and(|back| now >= back - 1.0);
    if small {
        // also after jumping back to before the credits
        return if past_scene || now < window.shrink_at {
            Then::Grow
        } else {
            Then::Nothing
        };
    }
    // only when playback runs into the credits; jumping into them is a wish to see them
    let ran_into = before < window.shrink_at && now >= window.shrink_at && now - before < 3.0;
    if ran_into && !past_scene && !leave_big {
        Then::Shrink
    } else {
        Then::Nothing
    }
}

/// how large subtitles can be, and what each size is called
pub const SUBTITLE_SIZES: [(&str, f64); 4] = [("Small", 0.75), ("Normal", 1.0), ("Large", 1.35), ("Very large", 1.75)];

/// the one this person wants, in words
pub fn language(settings: &Settings) -> String {
    Some(settings.text("language"))
        .filter(|name| !languages::codes(name).is_empty())
        .unwrap_or(languages::USUAL.into())
}

/// what stands for the sound a film was made with
pub const AS_MADE: &str = "original";

/// how anime is heard: in japanese with subtitles, or in the person's own language
pub const SUBBED: &str = "subbed";
pub const DUBBED: &str = "dubbed";

/// without a choice for anime it is like everything else
pub fn is_subbed(settings: &Settings) -> bool {
    subbed(&settings.text("anime_sound"), &settings.text("sound_language"))
}

fn subbed(anime: &str, usual: &str) -> bool {
    match anime {
        SUBBED => true,
        DUBBED => false,
        _ => usual == AS_MADE || usual == JAPANESE,
    }
}

pub const JAPANESE: &str = "Japanese";

/// the codes of the language it should be spoken in; none leaves it as the film was made
fn spoken(settings: &Settings, anime: bool) -> String {
    let usual = settings.text("sound_language");
    let name = if anime && is_subbed(settings) {
        JAPANESE.into()
    } else if usual.is_empty() || anime && settings.text("anime_sound") == DUBBED {
        language(settings)
    } else {
        usual
    };
    languages::codes(&name)
}

fn language_name(code: &str) -> String {
    let known = LANGUAGES
        .iter()
        .find(|(codes, _)| codes.contains(&code))
        .map(|(_, name)| *name);
    known.unwrap_or(if code == "und" { "" } else { code }).to_string()
}

/// the language in the name of a track: "English SRT", "English [NF]" and "English (Full)" are all english
pub fn language_in(name: &str) -> &str {
    let named = LANGUAGES
        .iter()
        .filter_map(|(_, language)| Some((name.find(language)?, *language)));
    named
        .min()
        .map(|(_, language)| language)
        .unwrap_or(name.split(' ').next().unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: Option<credits::Window> = Some(credits::Window {
        shrink_at: 1268.0,
        back_at: Some(1393.0),
    });

    #[test]
    fn only_films_and_episodes_are_remembered() {
        assert!(Mode::Film.is_remembered());
        assert!(!Mode::Live.is_remembered());
        assert!(!Mode::Clip.is_remembered());
    }

    #[test]
    fn shrinks_when_playback_runs_into_the_credits() {
        assert_eq!(picture(WINDOW, 1267.8, 1268.05, false, false), Then::Shrink);
        assert_eq!(picture(WINDOW, 1200.0, 1200.2, false, false), Then::Nothing);
        assert_eq!(picture(None, 1267.8, 1268.05, false, false), Then::Nothing);
    }

    /// run it with ATLAS_SILENT=1, MARQUEE_HOME set to an empty folder and ATLAS_SOUND to a file with only dolby or dts
    /// in it
    #[test]
    #[ignore = "needs mpv and a sound file"]
    fn a_receiver_gets_the_sound_as_it_is() {
        let mut player = Player::start(0, &Settings::load(), |_| {}).unwrap();
        player.mode = Mode::Film;
        player
            .mpv
            .command(&["loadfile", &std::env::var("ATLAS_SOUND").unwrap()]);
        let becomes = |player: &Player, wanted: bool| {
            let sound = || player.mpv.get("audio-out-params/format").unwrap_or_default();
            let end = Instant::now() + Duration::from_secs(5);
            while (sound().is_empty() || player.at_receiver() != wanted) && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(20));
            }
            assert_eq!(player.at_receiver(), wanted, "it is {}", sound());
        };
        becomes(&player, false);
        player.use_receiver(true);
        becomes(&player, true);
        player.toggle_mute();
        becomes(&player, false);
        player.toggle_mute();
        becomes(&player, true);
        player.set_speed(1.5);
        becomes(&player, false);
        player.set_speed(1.0);
        becomes(&player, true);
        player.mode = Mode::Clip;
        player.sound_or_words();
        becomes(&player, false);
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
    fn anime_is_like_the_rest_until_somebody_chooses() {
        assert!(!subbed("", "") && !subbed("", "English"));
        assert!(subbed("", AS_MADE) && subbed("", JAPANESE));
        assert!(subbed(SUBBED, "English") && !subbed(DUBBED, AS_MADE));
        assert!(!languages::codes(JAPANESE).is_empty());
    }

    #[test]
    fn a_silent_clip_shows_all_that_is_said() {
        let track = |id: &str, name: &str| ("sub".to_string(), id.to_string(), name.to_string(), false);
        let list = [
            track("1", "English (Signs)"),
            track("2", "English (SDH)"),
            track("3", "French"),
        ];
        assert_eq!(spoken_words(&list, "English".into()).as_deref(), Some("2"));
        assert_eq!(spoken_words(&list, "French".into()).as_deref(), Some("3"));
        assert_eq!(spoken_words(&list, "German".into()).as_deref(), Some("2"));
        assert_eq!(spoken_words(&[track("1", "Korean")], "English".into()), None);
    }

    #[test]
    fn the_same_choice_is_found_in_an_episode_with_other_numbers() {
        let track = |kind: &str, id: &str, name: &str| (kind.to_string(), id.to_string(), name.to_string(), false);
        let list = [
            track("audio", "1", "Japanese"),
            track("sub", "1", "English (Signs)"),
            track("sub", "2", "English (Full)"),
            track("sub", "3", "French"),
        ];
        assert_eq!(wanted_track(&list, "sub", "English (Full)").as_deref(), Some("2"));
        assert_eq!(wanted_track(&list, "sub", "French (Forced)").as_deref(), Some("3"));
        assert_eq!(wanted_track(&list, "sub", "English (SDH)").as_deref(), Some("2")); // not the one with only signs
        assert_eq!(wanted_track(&list, "sub", "").as_deref(), Some("no"));
        assert_eq!(wanted_track(&list, "audio", "English"), None);
    }

    #[test]
    fn one_language_goes_by_many_names() {
        for name in [
            "English",
            "English SRT",
            "English [NF]",
            "English (SDH)",
            "Full English subtitles",
        ] {
            assert_eq!(language_in(name), "English");
        }
        assert_eq!(language_in("nld (Volledig)"), "nld");
        let track = |id: &str, name: &str| ("sub".to_string(), id.to_string(), name.to_string(), false);
        let list = [
            track("1", "English Signs/Songs [NF]"),
            track("2", "English [NF]"),
            track("3", "Dutch"),
        ];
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
