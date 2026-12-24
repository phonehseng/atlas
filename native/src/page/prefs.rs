//! the pages behind the settings: each choice there is, in words a person uses, and one page that finds out what is
//! wrong
use super::bar::CLOSE;
use super::connecting::where_to;
use super::title::SIZES;
use super::{
    ACCENT, ADD, ALERT, BACK, DONE, EDGE, FAINT, FOLDER, GLOW_SETTING, PANEL, RAISED, ROUND, SEARCH, SOFT, TEXT, TOP,
    WARNING, button, column, mix, quiet_button,
};
use crate::app::{App, Do, View};
use crate::gfx::{Canvas, Rect, font, icon};
use crate::health::Fix;
use crate::languages::LANGUAGES;
use crate::nas;
use crate::player::{AS_MADE, DUBBED, SUBBED, SUBTITLE_SIZES, is_subbed};
use crate::upscale::{Method, Wish};
use serde_json::Value;

pub(super) const WORDS: u32 = 0xdcdce2;
/// the choices on these pages light up on their own
const GLOW_CHOICE: u64 = GLOW_SETTING + 1000;
/// the languages most films come with. one chosen in the player that isn't here is shown as well
const COMMON: [&str; 8] = [
    "English",
    "Spanish",
    "French",
    "German",
    "Italian",
    "Portuguese",
    "Japanese",
    "Korean",
];

pub(super) struct Pen {
    pub left: f32,
    pub wide: f32,
    pub y: f32,
    /// how many things with a light of their own there are so far
    lights: u64,
}

impl Pen {
    pub fn new(app: &App, canvas: &mut Canvas, area: (f32, f32), title: &str) -> Self {
        let (left, usable) = column(area.0);
        let y = TOP + 8.0 - app.scroll;
        canvas.text(title, Rect::new(left, y, usable, 34.0), font(24).bold(), TEXT);
        Self {
            left,
            wide: usable.min(640.0),
            y: y + 50.0,
            lights: 0,
        }
    }

    /// how high the page is
    pub fn end(self, app: &App) -> f32 {
        self.y + app.scroll + EDGE
    }

    fn light(&mut self, app: &mut App, place: Rect) -> f32 {
        self.lights += 1;
        app.glow(
            GLOW_CHOICE + self.lights,
            place.holds(app.mouse.0, app.mouse.1) && app.mouse.1 > TOP,
        )
    }

    fn heading(&mut self, canvas: &mut Canvas, words: &str) {
        self.y += 14.0;
        canvas.text(
            words,
            Rect::new(self.left, self.y, self.wide, 28.0),
            font(20).bold(),
            TEXT,
        );
        self.y += 38.0;
    }

    pub fn words(&mut self, canvas: &mut Canvas, words: &str, rgb: u32) {
        canvas.text(
            words,
            Rect::new(self.left, self.y, self.wide, 400.0),
            font(15).wrap(),
            rgb,
        );
        self.y += canvas.measure(words, font(15).wrap(), self.wide).1 + 16.0;
    }

    /// a row that leads somewhere
    fn row(&mut self, app: &mut App, canvas: &mut Canvas, name: &str, about: &str, action: Do) {
        let row = Rect::new(self.left, self.y, self.wide, 68.0);
        let glow = self.light(app, row);
        canvas.round(row, ROUND, mix(PANEL, RAISED, glow));
        canvas.text(
            name,
            Rect::new(row.x + 20.0, row.y + 13.0, row.w - 40.0, 22.0),
            font(15).bold(),
            TEXT,
        );
        canvas.text(
            about,
            Rect::new(row.x + 20.0, row.y + 35.0, row.w - 40.0, 20.0),
            font(13),
            SOFT,
        );
        app.zones.push((row, action));
        self.y += 78.0;
    }

    /// on or off, kept in the settings under `key`
    fn switch(
        &mut self,
        app: &mut App,
        canvas: &mut Canvas,
        (name, about): (&str, &str),
        key: &'static str,
        usual: bool,
    ) {
        let on = app.settings.flag(key, usual);
        let row = Rect::new(self.left, self.y, self.wide, 64.0);
        let glow = self.light(app, row);
        canvas.round(row, ROUND, mix(PANEL, RAISED, glow));
        canvas.text(
            name,
            Rect::new(row.x + 20.0, row.y + 11.0, row.w - 110.0, 22.0),
            font(15).bold(),
            TEXT,
        );
        canvas.text(
            about,
            Rect::new(row.x + 20.0, row.y + 33.0, row.w - 110.0, 20.0),
            font(13),
            SOFT,
        );
        let track = Rect::new(row.right() - 62.0, row.y + 21.0, 42.0, 22.0);
        canvas.round(track, 11.0, if on { ACCENT } else { FAINT });
        canvas.round(
            Rect::new(
                if on { track.right() - 19.0 } else { track.x + 3.0 },
                track.y + 3.0,
                16.0,
                16.0,
            ),
            8.0,
            if on { BACK } else { TEXT },
        );
        app.zones.push((row, Do::Choose(key, (!on).into())));
        self.y += 74.0;
    }

    /// one of several, side by side and on as many lines as they need
    fn choices(&mut self, app: &mut App, canvas: &mut Canvas, list: Vec<(&str, bool, Do)>) {
        let mut x = self.left;
        for (name, chosen, action) in list {
            let width = canvas.measure(name, font(13).bold(), 300.0).0 + 30.0;
            if x > self.left && x + width > self.left + self.wide {
                x = self.left;
                self.y += 40.0;
            }
            let zone = Rect::new(x, self.y, width, 34.0);
            let glow = self.light(app, zone);
            // the chosen one is as light as the main button, so it can be told apart at a glance
            canvas.round(zone, 17.0, if chosen { 0xe9e9ee } else { mix(PANEL, RAISED, glow) });
            canvas.text(
                name,
                Rect::new(x + 15.0, self.y + 8.0, width, 20.0),
                font(13).bold(),
                if chosen { BACK } else { mix(SOFT, TEXT, glow) },
            );
            app.zones.push((zone, action));
            x += width + 6.0;
        }
        self.y += 50.0;
    }
}

/// what a person sets once and forgets
pub fn settings(app: &mut App, canvas: &mut Canvas, area: (f32, f32)) -> f32 {
    let mut pen = Pen::new(app, canvas, area, "Settings");
    for (name, about, view) in [
        (
            "Movies and shows",
            "The folders on this PC where Atlas looks for them.",
            View::Folders,
        ),
        (
            "Watching",
            "Subtitles, sound, picture, and what happens by itself.",
            View::Watching,
        ),
        (
            "Downloads",
            "How sharp they are, where they come from, and the VPN.",
            View::Downloads,
        ),
        ("Your NAS", "Connect to it, and choose where downloads go.", View::Nas),
        (
            "Live TV",
            "Your own TV channels, if you make some with Tunarr.",
            View::Tunarr,
        ),
        (
            "Save space",
            "Makes what you have watched smaller, or deletes it.",
            View::Space,
        ),
        (
            "Fix a problem",
            "Atlas checks everything and says what to do.",
            View::Fix,
        ),
    ] {
        pen.row(app, canvas, name, about, Do::Go(view));
    }
    pen.y += 6.0;
    canvas.text(
        &format!("Atlas {}", env!("CARGO_PKG_VERSION")),
        Rect::new(pen.left, pen.y, pen.wide, 20.0),
        font(13),
        FAINT,
    );
    pen.y += 20.0;
    pen.end(app)
}

pub fn folders(app: &mut App, canvas: &mut Canvas, area: (f32, f32)) -> f32 {
    let mut pen = Pen::new(app, canvas, area, "Movies and shows");
    pen.words(
        canvas,
        "Atlas shows every video in these folders, and notices new ones by itself. Names like \
        \u{201c}The Matrix (1999)\u{201d} are recognised best.",
        WORDS,
    );
    let list: Vec<String> = app
        .settings
        .list("library_folders")
        .iter()
        .filter_map(|one| one.as_str().map(str::to_string))
        .collect();
    for folder in &list {
        // its own name first: the beginning of a long path says little and looks the same for several
        let name = std::path::Path::new(folder)
            .file_name()
            .map_or(folder.clone(), |name| name.to_string_lossy().into_owned());
        let row = Rect::new(pen.left, pen.y, pen.wide, 64.0);
        canvas.round(row, ROUND, PANEL);
        canvas.text(
            FOLDER,
            Rect::new(row.x + 18.0, row.y + 23.0, 20.0, 20.0),
            icon(16),
            SOFT,
        );
        canvas.text(
            &name,
            Rect::new(row.x + 50.0, row.y + 11.0, row.w - 110.0, 22.0),
            font(15).bold(),
            TEXT,
        );
        canvas.text(
            folder,
            Rect::new(row.x + 50.0, row.y + 33.0, row.w - 110.0, 20.0),
            font(13),
            SOFT,
        );
        let zone = Rect::new(row.right() - 50.0, row.y + 13.0, 38.0, 38.0);
        let glow = pen.light(app, zone);
        canvas.round(zone, 19.0, mix(PANEL, RAISED, glow));
        canvas.text(
            CLOSE,
            Rect::new(zone.x + 12.0, zone.y + 12.0, 16.0, 16.0),
            icon(13),
            mix(SOFT, TEXT, glow),
        );
        app.zones.push((zone, Do::RemoveFolder(folder.clone())));
        pen.y += 74.0;
    }
    if !list.is_empty() {
        pen.words(
            canvas,
            "Removing a folder only takes it off this list. The videos in it stay.",
            SOFT,
        );
    }
    let width = button(app, canvas, pen.left, pen.y, ADD, "Add a folder", Do::Folder);
    quiet_button(
        app,
        canvas,
        pen.left + width + 8.0,
        pen.y,
        "Look for new videos now",
        Do::LookAgain,
    );
    pen.y += 62.0;
    if !app.notice.is_empty() {
        let words = app.notice.clone();
        pen.words(canvas, &words, TEXT);
    }
    if !app.settings.text("server").is_empty() {
        pen.words(
            canvas,
            "The folders of Jellyfin on this PC are used as well. Those are changed in Jellyfin.",
            SOFT,
        );
    }
    if nas::known() {
        pen.heading(canvas, "What you keep from your NAS");
        let chosen = app.settings.text("keep_folder");
        let words = if chosen.is_empty() {
            "Copies go to your Videos folder, or to the disk with the most room.".into()
        } else {
            format!("Copies go to {chosen}.")
        };
        pen.words(canvas, &words, WORDS);
        let width = button(
            app,
            canvas,
            pen.left,
            pen.y,
            FOLDER,
            "Choose another folder",
            Do::KeepFolder(true),
        );
        if !chosen.is_empty() {
            quiet_button(
                app,
                canvas,
                pen.left + width + 8.0,
                pen.y,
                "Let Atlas choose",
                Do::KeepFolder(false),
            );
        }
        pen.y += 62.0;
    }
    pen.end(app)
}

pub fn watching(app: &mut App, canvas: &mut Canvas, area: (f32, f32)) -> f32 {
    let mut pen = Pen::new(app, canvas, area, "Watching");
    for (name, about, key, usual) in [
        (
            "Fill the screen",
            "When a film or episode starts.",
            "fullscreen_on_play",
            true,
        ),
        (
            "Play the next episode",
            "By itself, when one ends.",
            "autoplay_next",
            true,
        ),
        (
            "Skip intros",
            "By itself. Otherwise there is a button for it.",
            "skip_intros",
            false,
        ),
        (
            "Small picture during credits",
            "It grows back for a scene after them.",
            "credits_mini",
            true,
        ),
        (
            "Moving previews",
            "Clips and trailers when you point at a title.",
            "previews",
            true,
        ),
    ] {
        pen.switch(app, canvas, (name, about), key, usual);
    }

    pen.heading(canvas, "Your language");
    pen.words(
        canvas,
        "For subtitles, what is spoken and trailers. New downloads get subtitles in it too.",
        SOFT,
    );
    let mine = crate::player::language(&app.settings);
    pen.choices(
        app,
        canvas,
        LANGUAGES
            .iter()
            .map(|(_, name)| (*name, mine == *name, Do::Choose("language", (*name).into())))
            .collect(),
    );

    pen.heading(canvas, "Subtitles");
    let subtitles = app.settings.map("subtitles");
    let on = subtitles.get("on").and_then(Value::as_bool);
    pen.choices(
        app,
        canvas,
        vec![
            ("When I need them", on.is_none(), Do::Subtitles(None)),
            ("Always", on == Some(true), Do::Subtitles(Some(mine))),
            ("Off", on == Some(false), Do::Subtitles(Some(String::new()))),
        ],
    );
    let size = app.settings.number("sub_size", 1.0);
    pen.choices(
        app,
        canvas,
        SUBTITLE_SIZES
            .iter()
            .map(|(name, one)| (*name, size == *one, Do::Choose("sub_size", (*one).into())))
            .collect(),
    );

    pen.heading(canvas, "Spoken language");
    pen.words(
        canvas,
        "For videos with more than one. What you choose in the player for a show still counts for that show.",
        SOFT,
    );
    let now = app.settings.text("sound_language");
    let mut list = vec![
        ("Yours", now.is_empty(), Do::Choose("sound_language", "".into())),
        (
            "As it was made",
            now == AS_MADE,
            Do::Choose("sound_language", AS_MADE.into()),
        ),
    ];
    list.extend(
        languages(&now)
            .into_iter()
            .map(|language| (language, language == now, Do::Choose("sound_language", language.into()))),
    );
    pen.choices(app, canvas, list);

    pen.heading(canvas, "Anime");
    pen.words(
        canvas,
        "Subbed is spoken in Japanese, with subtitles. Dubbed is spoken in your language, when the video has that.",
        SOFT,
    );
    let subbed = is_subbed(&app.settings);
    pen.choices(
        app,
        canvas,
        vec![
            ("Subbed", subbed, Do::Choose("anime_sound", SUBBED.into())),
            ("Dubbed", !subbed, Do::Choose("anime_sound", DUBBED.into())),
        ],
    );

    pen.heading(canvas, "Receiver or soundbar");
    pen.switch(
        app,
        canvas,
        (
            "Send it Dolby and DTS as they are",
            "For surround sound and Atmos. It then sets the volume, not Atlas.",
        ),
        "passthrough",
        false,
    );

    pen.heading(canvas, "Sharper picture");
    pen.words(
        canvas,
        "Makes videos look better on a screen that is sharper than they are. Automatic picks what your \
        PC keeps up with.",
        SOFT,
    );
    let wish = Wish::from_word(&app.settings.text("upscaling"));
    // the special methods need the right pc and are offered while a video plays, where that is known
    let list = Wish::ALL
        .into_iter()
        .filter(|(one, _)| *one == wish || matches!(one, Wish::Automatic | Wish::Always(Method::Plain)));
    let list = list.map(|(one, word)| {
        let name = match one {
            Wish::Automatic => "Automatic",
            Wish::Always(Method::Plain) => "Off",
            Wish::Always(method) => crate::app::method_name(method),
        };
        (name, one == wish, Do::Choose("upscaling", word.into()))
    });
    pen.choices(app, canvas, list.collect());

    pen.heading(canvas, "If the picture is black or broken");
    pen.switch(
        app,
        canvas,
        (
            "Use the graphics card for videos",
            "Turn this off if videos look wrong. It uses more power without it.",
        ),
        "hwdec",
        true,
    );
    quiet_button(
        app,
        canvas,
        pen.left - 16.0,
        pen.y,
        "Put everything on this page back",
        Do::UsualWatching,
    );
    pen.y += 44.0;
    pen.end(app)
}

/// the common ones, and the one in use
fn languages(now: &str) -> Vec<&'static str> {
    LANGUAGES
        .iter()
        .map(|(_, name)| *name)
        .filter(|name| COMMON.contains(name) || *name == now)
        .collect()
}

/// a way into each of the programs, for somebody who wants to see or change something in one
pub fn doors(app: &mut App, canvas: &mut Canvas, (left, y, wide): (f32, f32, f32)) -> f32 {
    let mut pen = Pen {
        left,
        wide,
        y,
        lights: 0,
    };
    pen.heading(canvas, "Open one yourself");
    pen.words(
        canvas,
        "Atlas looks after these by itself. They open in your browser, and close again half an hour later.",
        SOFT,
    );
    if !app.visiting.is_empty() {
        let words = app.visiting.clone();
        pen.words(canvas, &words, TEXT);
    }
    for (id, name, about) in crate::programs::LIST {
        pen.row(app, canvas, name, about, Do::OpenProgram(id, name));
    }
    pen.row(
        app,
        canvas,
        "Jellyfin",
        "Shows your videos on TVs and phones. This one stays on.",
        Do::OpenJellyfin,
    );
    if nas::known() {
        pen.row(
            app,
            canvas,
            "The ones on your NAS",
            "Opens the page of your NAS. They are at the bottom of its settings.",
            Do::OpenNas,
        );
    }
    pen.y
}

pub fn downloads(app: &mut App, canvas: &mut Canvas, area: (f32, f32)) -> f32 {
    let mut pen = Pen::new(app, canvas, area, "Downloads");
    canvas.text(
        "How sharp they should be",
        Rect::new(pen.left, pen.y, pen.wide, 28.0),
        font(20).bold(),
        TEXT,
    );
    pen.y += 38.0;
    pen.words(
        canvas,
        "Sharper ones take more room: a film in 4K is often 20 to 60 GB, and one in 1080p 4 to 12 GB. If \
        yours can't be found, you get the best one below it.",
        WORDS,
    );
    let size = app.size();
    pen.choices(
        app,
        canvas,
        SIZES
            .iter()
            .map(|(one, name)| (*name, size == *one, Do::Size(*one)))
            .collect(),
    );
    if nas::known() {
        pen.y = where_to(app, canvas, (pen.left, pen.y, pen.wide)) + 8.0;
    }
    pen.heading(
        canvas,
        if nas::known() {
            "For downloads on this PC"
        } else {
            "How they get here"
        },
    );
    for (name, about, view) in [
        (
            "Where downloads come from",
            "The sites Atlas searches when you get something.",
            View::Sources,
        ),
        (
            "VPN",
            "Hides your downloads, and leaves the rest of your PC alone.",
            View::Vpn,
        ),
        (
            "Download programs",
            "When they run, whether they look for new episodes, and a way into each.",
            View::Programs,
        ),
    ] {
        pen.row(app, canvas, name, about, Do::Go(view));
    }
    pen.end(app)
}

pub fn fix(app: &mut App, canvas: &mut Canvas, area: (f32, f32)) -> f32 {
    let mut pen = Pen::new(app, canvas, area, "Fix a problem");
    let list = app.checks.clone();
    let bad = list.iter().filter(|one| !one.good).count();
    let words = match bad {
        _ if app.checking > 0 => "Looking at everything\u{2026}",
        0 => "Everything works.",
        1 => "One thing needs you.",
        _ => "A few things need you.",
    };
    canvas.text(
        words,
        Rect::new(pen.left, pen.y, pen.wide, 26.0),
        font(17).bold(),
        if bad > 0 && app.checking == 0 { ALERT } else { TEXT },
    );
    pen.y += 40.0;
    // the buttons are at the bottom, but this is where people look
    if !app.notice.is_empty() {
        let words = app.notice.clone();
        pen.words(canvas, &words, TEXT);
    }
    // what is wrong comes first
    for one in list
        .iter()
        .filter(|one| !one.good)
        .chain(list.iter().filter(|one| one.good))
    {
        let help = match one.fix {
            Fix::Nothing => None,
            Fix::Folders => Some(("Choose folder", Do::Go(View::Folders))),
            Fix::Space => Some(("Save space", Do::Go(View::Space))),
            Fix::Programs => Some(("Set up", Do::SetUp)),
            Fix::Vpn => Some(("Open VPN", Do::Go(View::Vpn))),
            Fix::Sources => Some(("Open sites", Do::Go(View::Sources))),
            Fix::Nas => Some(("Open NAS", Do::Go(View::Nas))),
            Fix::Restart => Some(("Restart", Do::RestartPrograms)),
        };
        let help = help.map(|(name, action)| (name, action, canvas.measure(name, font(13).bold(), 200.0).0 + 30.0));
        let room = pen.wide - 50.0 - help.as_ref().map_or(20.0, |help| help.2 + 32.0);
        let words = canvas.measure(&one.words, font(13).wrap(), room).1;
        let row = Rect::new(pen.left, pen.y, pen.wide, 46.0 + words);
        canvas.round(row, ROUND, PANEL);
        canvas.text(
            if one.good { DONE } else { WARNING },
            Rect::new(row.x + 18.0, row.y + 14.0, 20.0, 20.0),
            icon(16),
            if one.good { SOFT } else { ALERT },
        );
        canvas.text(
            &one.name,
            Rect::new(row.x + 50.0, row.y + 11.0, room, 22.0),
            font(15).bold(),
            TEXT,
        );
        canvas.text(
            &one.words,
            Rect::new(row.x + 50.0, row.y + 33.0, room, words + 4.0),
            font(13).wrap(),
            SOFT,
        );
        if let Some((name, action, width)) = help {
            let zone = Rect::new(row.right() - width - 16.0, row.y + (row.h - 34.0) / 2.0, width, 34.0);
            let glow = pen.light(app, zone);
            canvas.round(zone, 17.0, mix(RAISED, FAINT, glow));
            canvas.text(
                name,
                Rect::new(zone.x + 15.0, zone.y + 8.0, width, 20.0),
                font(13).bold(),
                TEXT,
            );
            if app.checking == 0 {
                app.zones.push((zone, action));
            }
        }
        pen.y += row.h + 10.0;
    }
    pen.y += 8.0;
    if app.checking == 0 {
        button(app, canvas, pen.left, pen.y, SEARCH, "Check again", Do::CheckUp(false));
        pen.y += 62.0;
        if !app.checks_nas() {
            pen.row(
                app,
                canvas,
                "Test downloading",
                "Opens the download programs and tries everything, without getting anything.",
                Do::CheckUp(true),
            );
            pen.row(
                app,
                canvas,
                "Restart the download programs",
                "Closes them and opens them again. This helps when something is stuck.",
                Do::RestartPrograms,
            );
        }
        pen.row(
            app,
            canvas,
            "Look up pictures and descriptions again",
            "Helps when titles have none.",
            Do::FreshPictures,
        );
        pen.row(
            app,
            canvas,
            "Save a report",
            "A text file on your desktop, for somebody who helps you.",
            Do::Report,
        );
    }
    pen.end(app)
}
