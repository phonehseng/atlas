//! what the window shows: dark, quiet pages of pictures, and a watch page with the list beside the video
mod prefs;

use crate::app::{App, Do, View};
use crate::discover::Guide;
use crate::get::Stage;
use crate::gfx::{Canvas, Font, Rect, font, icon};
use crate::library::{self, Kind, Library, Shelf};
use crate::nas::{self, Step};
use crate::player::Mode;
use crate::tunnel;
use crate::weight;
use serde_json::Value;
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap;

pub const BACK: u32 = 0x0e0e11;
const PANEL: u32 = 0x1b1b20;
const RAISED: u32 = 0x2b2b32;
const TEXT: u32 = 0xf4f4f6;
const SOFT: u32 = 0xa2a2ad;
const FAINT: u32 = 0x5c5c67;
const ACCENT: u32 = 0xffb224;
const ALERT: u32 = 0xff8a7a;

const TOP: f32 = 76.0;
const EDGE: f32 = 36.0;
const WIDEST: f32 = 1560.0;
const GAP: f32 = 20.0;
const CELL: f32 = 236.0;
/// room under a picture for a title and one quieter line
const CAPTION: f32 = 54.0;
pub const BAR: f32 = 52.0;
/// the button in the corner of a clip
pub const SOUND: f32 = 38.0;
/// the most room a picture above the timeline takes
pub const STILL: (f32, f32) = (240.0, 135.0);
const STILL_EDGE: f32 = 2.0;
const STILL_WORDS: f32 = 24.0;
const ROUND: f32 = 10.0;
/// how high an episode or a title is in the list beside the video
const SIDE_ROW: f32 = 92.0;
/// seconds a picture takes to fade in, and a page
const FADE: f32 = 0.22;
/// seconds the line of something that loads takes to cross its picture
const SWEEP: f32 = 1.4;
/// how strong the picture of a title is that isn't on this pc
const FAINT_ART: f32 = 0.35;
const TURN: f32 = 0.16;
/// seconds a preview card takes to open
pub const GROW: f32 = 0.18;
/// room for the words on a preview card
const CARD_WORDS: f32 = 172.0;

// signs in windows' icon fonts
const PLAY: &str = "\u{f5b0}";
const PAUSE: &str = "\u{f8ae}";
const SEARCH: &str = "\u{e721}";
const SPEAKER: &str = "\u{e767}";
const SILENT: &str = "\u{e74f}";
const TRACKS: &str = "\u{ed1e}";
const FULL: &str = "\u{e740}";
const SMALL: &str = "\u{e73f}";
const GET: &str = "\u{e896}";
const ADD: &str = "\u{e710}";
const FOLDER: &str = "\u{e8b7}";
const DONE: &str = "\u{e73e}";
const BIN: &str = "\u{e74d}";
const WARNING: &str = "\u{e7ba}";
const MINI: &str = "\u{ee49}";
const LARGER: &str = "\u{ee47}";
const CLOSE: &str = "\u{e711}";
const BACK_10: &str = "\u{ed3c}";
const FORWARD_30: &str = "\u{ed3d}";
const OPTIONS: &str = "\u{e713}";
const BEFORE: &str = "\u{e72b}";

pub const TABS: [(&str, View); 4] = [
    ("Home", View::Home),
    ("Movies", View::Shelf(Shelf::Movies)),
    ("Shows", View::Shelf(Shelf::Shows)),
    ("Anime", View::Shelf(Shelf::Anime)),
];

/// what can light up under the mouse; the number of the thing itself is added
const GLOW_TAB: u64 = 1 << 32;
const GLOW_CELL: u64 = 2 << 32;
const GLOW_ROW: u64 = 3 << 32;
const GLOW_SEASON: u64 = 4 << 32;
const GLOW_BUTTON: u64 = 5 << 32;
const GLOW_SOURCE: u64 = 6 << 32;
const GLOW_SETTING: u64 = 7 << 32;
const GLOW_SIZE: u64 = 8 << 32;
const GLOW_EPISODE: u64 = 9 << 32;
/// lines of the picture, and what people call that
const SIZES: [(i64, &str); 4] = [(0, "Auto"), (2160, "4K"), (1080, "1080p"), (720, "720p")];

pub fn clock(seconds: f64) -> String {
    let s = seconds.max(0.0) as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

fn length(seconds: f64) -> String {
    let minutes = (seconds / 60.0).round() as u64;
    if minutes >= 60 {
        format!("{} h {} min", minutes / 60, minutes % 60)
    } else {
        format!("{minutes} min")
    }
}

fn mix(from: u32, to: u32, share: f32) -> u32 {
    let part = |shift: u32| {
        let (a, b) = ((from >> shift & 0xff) as f32, (to >> shift & 0xff) as f32);
        ((a + (b - a) * share).round() as u32) << shift
    };
    part(16) | part(8) | part(0)
}

/// where everything sits sideways: (left edge, usable width)
fn column(width: f32) -> (f32, f32) {
    let usable = (width - EDGE * 2.0).min(WIDEST);
    (((width - usable) / 2.0).round(), usable)
}

/// the picture's place on a watch page
pub fn video_place(area: (f32, f32)) -> Rect {
    let (left, usable) = column(area.0);
    let width = (usable * 0.65).min((area.1 - TOP - 250.0).max(200.0) * 16.0 / 9.0);
    Rect::new(left, TOP + 4.0, width.floor(), (width * 9.0 / 16.0).floor())
}

pub fn draw(app: &mut App, canvas: &mut Canvas) {
    let area = canvas.area();
    app.zones.clear();
    canvas.clear(BACK);
    if app.mini {
        return; // the picture covers everything
    }
    let height = match app.view.clone() {
        View::Home => home(app, canvas, area),
        View::Shelf(shelf) => {
            let list = app.library.shelf(shelf);
            let list = app.library.folded(&list);
            grid(app, canvas, area, &list, "Nothing here yet.", true)
        }
        View::Search => {
            let mut list = if app.query.is_empty() {
                Vec::new()
            } else {
                app.library.search(&app.query)
            };
            let asked = app.found.0 == app.query;
            let beyond: Vec<usize> = app
                .found
                .1
                .iter()
                .copied()
                .filter(|title| asked && !list.contains(title))
                .collect();
            list.extend(beyond);
            let nothing = if app.query.is_empty() {
                "Type a title.".into()
            } else {
                if asked && app.offline {
                    "This title isn't on your PC, and the internet can't be reached to look for it.".into()
                } else if asked {
                    format!("Nothing is called \u{201c}{}\u{201d}.", app.query)
                } else {
                    "Searching\u{2026}".into()
                }
            };
            // somebody who types a name looks for one film, so here each stands for itself
            grid(app, canvas, area, &list, &nothing, false)
        }
        View::Title(title) => watch(app, canvas, area, title),
        View::Set(set) => films_of(app, canvas, area, &set),
        View::Sources => sources(app, canvas, area),
        View::Space => space(app, canvas, area),
        View::Programs => programs(app, canvas, area),
        View::Vpn => vpn(app, canvas, area),
        View::Nas => nas(app, canvas, area),
        View::Settings => prefs::settings(app, canvas, area),
        View::Folders => prefs::folders(app, canvas, area),
        View::Watching => prefs::watching(app, canvas, area),
        View::Downloads => prefs::downloads(app, canvas, area),
        View::Fix => prefs::fix(app, canvas, area),
    };
    app.deepest = (height - area.1).max(0.0);
    let age = app.shown_since.elapsed().as_secs_f32();
    if age < TURN {
        canvas.veil(Rect::new(0.0, 0.0, area.0, area.1), BACK, 1.0 - age / TURN);
        app.moving = true;
    }
    if app.peek.is_some() {
        app.hovered = None;
    }
    card(app, canvas);
    header(app, canvas, area);
}

/// a preview card opens around the title it belongs to, but always whole inside the window
pub fn card_place(from: Rect, area: (f32, f32)) -> Rect {
    let (left, usable) = column(area.0);
    let width = (from.w * 1.45).clamp(360.0, 480.0).min(usable);
    let height = (width * 9.0 / 16.0).floor() + CARD_WORDS;
    let x = from.x + (from.w - width) / 2.0;
    let y = from.y + (from.h - height) / 2.0;
    let lowest = (area.1 - height - 12.0).max(TOP);
    Rect::new(
        x.clamp(left - 12.0, left + usable - width + 12.0).round(),
        y.clamp(TOP, lowest).round(),
        width.floor(),
        height,
    )
}

pub fn card_picture(card: Rect) -> Rect {
    Rect {
        h: card.h - CARD_WORDS,
        ..card
    }
}

/// a preview takes a few seconds to come, and a picture that only stands there looks as if nothing happened
fn preview_state(app: &mut App, canvas: &mut Canvas, picture: Rect, index: usize) {
    let Some((words, coming)) = app.preview_words(index) else {
        return;
    };
    let wide = canvas.measure(words, font(13).bold(), 300.0).0;
    let pill = Rect::new(picture.x + 12.0, picture.bottom() - 40.0, wide + 24.0, 28.0);
    canvas.shade(pill, 14.0, 0.75);
    canvas.text(
        words,
        Rect::new(pill.x + 12.0, pill.y + 5.0, wide + 2.0, 18.0),
        font(13).bold(),
        TEXT,
    );
    if coming {
        // nobody knows how long it takes, so the line runs across instead of filling up
        let part = picture.w * 0.3;
        let at = app.shown_since.elapsed().as_secs_f32() / SWEEP % 1.0 * (picture.w + part) - part;
        let (from, to) = (at.max(0.0), (at + part).min(picture.w));
        canvas.fill(
            Rect::new(picture.x + from, picture.bottom() - 3.0, to - from, 3.0),
            ACCENT,
        );
    }
    app.moving = true;
}

/// is it worth watching? a clip, the facts, and what it's about
fn card(app: &mut App, canvas: &mut Canvas) {
    let Some(peek) = &app.peek else { return };
    let (title, goal) = (peek.title, peek.card);
    let age = (peek.since.elapsed().as_secs_f32() / GROW).min(1.0);
    let place = peek.from.toward(goal, 1.0 - (1.0 - age).powi(3));
    app.moving |= age < 1.0;
    for step in 1..=6 {
        let out = step as f32 * 4.0;
        let soft = Rect::new(
            place.x - out,
            place.y - out + 6.0,
            place.w + out * 2.0,
            place.h + out * 2.0,
        );
        canvas.shade(soft, ROUND + out, 0.10 * age);
    }
    canvas.round(place, ROUND, RAISED);
    // the clip has square corners, so the picture it replaces has them as well
    let picture = Rect {
        h: (place.w * 9.0 / 16.0).floor().min(place.h),
        ..place
    };
    canvas.fill(picture, PANEL);
    let art = app.library.items[title].art.clone();
    if let Some(shown) = app.art.get(&art, (goal.w * canvas.scale) as u32) {
        canvas.draw_picture(&shown.picture, picture, 0.0, 1.0);
    } else if let Some(shown) = app.art.get(&art, (peek_width(app) * canvas.scale) as u32) {
        canvas.draw_picture(&shown.picture, picture, 0.0, 1.0); // the smaller copy until the sharp one is here
    }
    app.zones.push((goal, Do::Open(title)));
    if age < 1.0 {
        return;
    }
    let clip = app.entry(title);
    preview_state(app, canvas, picture, clip);
    let item = &app.library.items[title];
    let (x, wide) = (goal.x + 16.0, goal.w - 32.0);
    let mut y = picture.bottom() + 13.0;
    let name = if item.kind == Kind::Episode {
        &item.series_name
    } else {
        &item.name
    };
    canvas.text(name, Rect::new(x, y, wide, 24.0), font(17).bold(), TEXT);
    y += 26.0;
    canvas.text(&facts(&app.library, title), Rect::new(x, y, wide, 18.0), font(13), SOFT);
    y += 25.0;
    let about = about(&app.library, title);
    let about = if about.is_empty() {
        "There is no description for this one."
    } else {
        about
    };
    canvas.text(
        about,
        Rect::new(x, y, wide, goal.bottom() - y - 12.0),
        font(14).wrap(),
        0xdcdce2,
    );
}

fn peek_width(app: &App) -> f32 {
    app.peek.as_ref().map(|peek| peek.from.w).unwrap_or(CELL)
}

/// what a title is about; an episode without words of its own borrows its show's
fn about(library: &Library, index: usize) -> &str {
    let item = &library.items[index];
    let show = library
        .find(&item.series_id)
        .map(|show| library.items[show].overview.as_str())
        .unwrap_or_default();
    if item.overview.is_empty() { show } else { &item.overview }
}

/// the short facts that help to decide: how good, how old, how long, for whom, what kind
fn facts(library: &Library, index: usize) -> String {
    let item = &library.items[index];
    let show = library
        .find(&item.series_id)
        .map(|show| &library.items[show])
        .unwrap_or(item);
    let mut facts = Vec::new();
    if show.rating > 0.0 {
        facts.push(format!("\u{2605} {:.1}", show.rating));
    }
    facts.push(year(show.year));
    match item.kind {
        Kind::Series => {
            let mut seasons: Vec<i64> = library
                .episodes(index)
                .iter()
                .map(|e| library.items[*e].season)
                .filter(|s| *s > 0)
                .collect();
            seasons.dedup();
            let count = if item.missing {
                item.seasons as usize
            } else {
                seasons.len()
            };
            if count > 0 {
                facts.push(format!("{count} season{}", if count == 1 { "" } else { "s" }));
            }
        }
        _ if item.runtime > 0.0 => facts.push(length(item.runtime)),
        _ => {}
    }
    facts.push(show.age.clone());
    if item.missing {
        facts.push(
            if nas::known() {
                "Not on your NAS yet"
            } else {
                "Not on this PC yet"
            }
            .into(),
        );
    } else if item.remote {
        facts.push("On your NAS".into());
    }
    facts.extend(show.genres.iter().take(3).cloned());
    facts.retain(|fact| !fact.is_empty());
    facts.join(" \u{b7} ")
}

fn header(app: &mut App, canvas: &mut Canvas, area: (f32, f32)) {
    canvas.fill(Rect::new(0.0, 0.0, area.0, TOP - 8.0), BACK);
    // pages slide under it softly instead of being cut off
    for step in 0..8 {
        canvas.veil(
            Rect::new(0.0, TOP - 8.0 + step as f32, area.0, 1.0),
            BACK,
            1.0 - step as f32 / 8.0,
        );
    }
    // whatever scrolled under the header can't be clicked
    app.zones.retain(|(rect, _)| rect.bottom() > TOP);
    let (left, usable) = column(area.0);
    // in the margin, so nothing moves when it comes and goes
    if app.can_go_back() {
        let arrow = Rect::new(left - 35.0, 18.0, 32.0, 36.0);
        let glow = app.glow(GLOW_TAB + TABS.len() as u64 + 2, arrow.holds(app.mouse.0, app.mouse.1));
        canvas.text(
            BEFORE,
            Rect::new(arrow.x + 8.0, arrow.y + 10.0, 20.0, 20.0),
            icon(16),
            mix(SOFT, TEXT, glow),
        );
        app.zones.push((arrow, Do::Back));
    }
    canvas.text("Atlas", Rect::new(left, 18.0, 100.0, 36.0), font(26).bold(), TEXT);
    app.zones
        .push((Rect::new(left - 3.0, 14.0, 87.0, 42.0), Do::Go(View::Home)));
    let mut x = left + 112.0;
    for (n, (name, view)) in TABS.into_iter().enumerate() {
        let here = app.view == view;
        let width = canvas.measure(name, font(15).bold(), 200.0).0;
        let zone = Rect::new(x - 12.0, 18.0, width + 24.0, 36.0);
        let glow = app.glow(GLOW_TAB + n as u64, zone.holds(app.mouse.0, app.mouse.1));
        canvas.text(
            name,
            Rect::new(x, 26.0, width + 2.0, 22.0),
            font(15).bold(),
            if here { TEXT } else { mix(SOFT, TEXT, glow) },
        );
        app.zones.push((zone, Do::Go(view)));
        x += width + 28.0;
    }
    let gear = Rect::new(left + usable - 32.0, 18.0, 40.0, 36.0);
    let glow = app.glow(GLOW_TAB + TABS.len() as u64, gear.holds(app.mouse.0, app.mouse.1));
    let rgb = if app.view == View::Settings {
        TEXT
    } else {
        mix(SOFT, TEXT, glow)
    };
    canvas.text(
        OPTIONS,
        Rect::new(gear.x + 14.0, gear.y + 9.0, 22.0, 22.0),
        icon(18),
        rgb,
    );
    app.zones.push((gear, Do::Go(View::Settings)));
    let end = gear.x - 6.0;
    let wide = (end - x - 10.0).clamp(150.0, 340.0);
    let field = Rect::new(end - wide, 18.0, wide, 36.0);
    let typing = app.view == View::Search;
    let glow = app.glow(GLOW_TAB + TABS.len() as u64 + 1, field.holds(app.mouse.0, app.mouse.1));
    canvas.round(field, 18.0, if typing { RAISED } else { mix(PANEL, RAISED, glow) });
    canvas.text(
        SEARCH,
        Rect::new(field.x + 14.0, field.y + 11.0, 18.0, 18.0),
        icon(14),
        SOFT,
    );
    let inside = Rect::new(field.x + 38.0, field.y + 7.0, field.w - 54.0, 22.0);
    if typing && !app.query.is_empty() {
        canvas.text(&app.query.clone(), inside, font(15), TEXT);
    } else {
        canvas.text("Search", inside, font(15), FAINT);
    }
    if typing && app.caret {
        let end = if app.query.is_empty() {
            -3.0
        } else {
            canvas.measure(&app.query, font(15), 1000.0).0.min(inside.w) + 2.0
        };
        canvas.fill(Rect::new(inside.x + end, inside.y + 2.0, 1.5, 18.0), TEXT);
    }
    app.zones.push((field, Do::Search));
}

fn home(app: &mut App, canvas: &mut Canvas, area: (f32, f32)) -> f32 {
    let (left, usable) = column(area.0);
    let across = columns(usable);
    let mut y = TOP + 6.0 - app.scroll;
    if !app.loaded {
        return 0.0;
    }
    if app.library.items.iter().all(|item| item.missing) {
        y = first_start(app, canvas, left, y, usable);
    }
    let carry_on = app.library.carry_on(across);
    // a series takes one place, so more is asked for than fits
    let few = |list: Vec<usize>, limit| app.library.folded(&list).into_iter().take(limit).collect::<Vec<_>>();
    let recommended = few(app.taste.recommend(&app.library, across * 6), across * 3);
    let newest = few(app.library.newest(across * 6), across * 2);
    let beyond = app.feed.clone();
    let coming: Vec<usize> = app
        .on_its_way()
        .filter_map(|one| app.library.find(&one.item.id))
        .collect();
    for (heading, list) in [
        ("Downloading", coming),
        ("Continue watching", carry_on),
        ("For you", recommended),
        ("New", newest),
        ("You might also like", beyond),
    ] {
        if !list.is_empty() {
            canvas.text(heading, Rect::new(left, y, usable, 30.0), font(20).bold(), TEXT);
            let folded = matches!(heading, "For you" | "New");
            y = cells(app, canvas, area, y + 40.0, &list, folded) + 16.0;
        }
    }
    y = go_on(app, canvas, Rect::new(left, y, usable, area.1));
    y + app.scroll + EDGE
}

/// the end of a list that never ends: gets the next titles while a few screens are left. `place` is where the list
/// stops, with the height of the page
fn go_on(app: &mut App, canvas: &mut Canvas, place: Rect) -> f32 {
    if place.y < place.h * 3.5 {
        app.want_more();
    }
    if app.fetching && place.y < place.h {
        canvas.text(
            "Finding more\u{2026}",
            Rect::new(place.x, place.y, place.w, 22.0),
            font(14),
            SOFT,
        );
    }
    place.y + 22.0
}

/// with a nas: whether new things are downloaded there or here
fn where_to(app: &mut App, canvas: &mut Canvas, (left, mut y, wide): (f32, f32, f32)) -> f32 {
    y += 6.0;
    canvas.text(
        "New downloads go to",
        Rect::new(left, y, wide, 28.0),
        font(20).bold(),
        TEXT,
    );
    y += 40.0;
    let here = app.settings.flag("get_here", false);
    for (n, (name, about, to_here)) in [
        ("Your NAS", "It downloads by itself, even while this PC is off.", false),
        (
            "This PC",
            "Plays without the NAS, for example on a laptop you take along.",
            true,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let row = Rect::new(left, y, wide, 64.0);
        let glow = app.glow(GLOW_SETTING + 300 + n as u64, row.holds(app.mouse.0, app.mouse.1));
        canvas.round(
            row,
            ROUND,
            if here == to_here {
                RAISED
            } else {
                mix(PANEL, RAISED, glow)
            },
        );
        canvas.text(
            name,
            Rect::new(left + 20.0, y + 11.0, wide - 80.0, 22.0),
            font(15).bold(),
            TEXT,
        );
        canvas.text(
            about,
            Rect::new(left + 20.0, y + 33.0, wide - 80.0, 20.0),
            font(13),
            SOFT,
        );
        if here == to_here {
            canvas.text(
                DONE,
                Rect::new(row.right() - 40.0, y + 23.0, 20.0, 20.0),
                icon(16),
                ACCENT,
            );
        }
        app.zones.push((row, Do::GetHere(to_here)));
        y += 74.0;
    }
    y
}

/// atlas on a nas: finding it, letting this pc in, and leaving it again
fn nas(app: &mut App, canvas: &mut Canvas, area: (f32, f32)) -> f32 {
    let (left, usable) = column(area.0);
    let wide = usable.min(640.0);
    let mut y = TOP + 8.0;
    canvas.text("Your NAS", Rect::new(left, y, usable, 34.0), font(24).bold(), TEXT);
    y += 42.0;
    let say = |canvas: &mut Canvas, y: &mut f32, words: &str, look: Font, rgb: u32| {
        canvas.text(words, Rect::new(left, *y, wide, 240.0), look, rgb);
        *y += canvas.measure(words, look, wide).1 + 18.0;
    };
    let state = app.nas_state.clone();
    if let Some((name, person)) = &state.known {
        let words = if state.reachable {
            format!("Connected to {name} as {person}. Everything on it plays here.")
        } else {
            format!(
                "Connected to {name} as {person}, but it can't be reached now. What you keep on this PC still plays, \
                    and the rest comes back with the NAS."
            )
        };
        say(canvas, &mut y, &words, font(15).wrap(), 0xdcdce2);
        say(
            canvas,
            &mut y,
            "Going somewhere with slow internet? Open a movie or a season and press Keep on this PC.",
            font(15).wrap(),
            SOFT,
        );
        y = where_to(app, canvas, (left, y, wide));
        y += 8.0;
        quiet_button(app, canvas, left - 16.0, y, "Disconnect", Do::NasLeave);
        return 0.0;
    }
    if let Step::Code(code, page) = &state.step {
        say(
            canvas,
            &mut y,
            "Your browser shows a page of the NAS now. Sign in there with your Jellyfin account, check that it shows \
                this code, and press Connect.",
            font(15).wrap(),
            0xdcdce2,
        );
        canvas.text(code, Rect::new(left, y, wide, 60.0), font(40).bold(), TEXT);
        y += 72.0;
        let width = button(
            app,
            canvas,
            left,
            y,
            SEARCH,
            "Open the page again",
            Do::NasPage(page.clone()),
        );
        quiet_button(app, canvas, left + width + 8.0, y, "Cancel", Do::NasStop);
        return 0.0;
    }
    say(
        canvas,
        &mut y,
        "If you have a NAS with Atlas on it, this PC can play everything there, and the NAS does the downloading. You \
            don't need one: without it, Atlas does all of that on this PC.",
        font(15).wrap(),
        0xdcdce2,
    );
    if state.step == Step::Searching {
        say(canvas, &mut y, "Looking for it\u{2026}", font(15).bold(), TEXT);
        return 0.0;
    }
    if let Step::Trouble(words) = &state.step {
        say(canvas, &mut y, words, font(15).wrap(), ALERT);
    }
    if let Step::Found(list) = &state.step {
        for (n, (place, name)) in list.iter().enumerate() {
            let row = Rect::new(left, y, wide, 64.0);
            let glow = app.glow(GLOW_SETTING + 200 + n as u64, row.holds(app.mouse.0, app.mouse.1));
            canvas.round(row, ROUND, mix(PANEL, RAISED, glow));
            canvas.text(
                name,
                Rect::new(left + 20.0, y + 11.0, wide - 40.0, 22.0),
                font(15).bold(),
                TEXT,
            );
            canvas.text(
                &format!("Connect to {place}"),
                Rect::new(left + 20.0, y + 33.0, wide - 40.0, 20.0),
                font(13),
                SOFT,
            );
            app.zones.push((row, Do::NasConnect(Some(place.clone()))));
            y += 74.0;
        }
    } else {
        button(app, canvas, left, y, SEARCH, "Find my NAS", Do::NasFind);
        y += 60.0;
    }
    canvas.text("Or type its address", Rect::new(left, y, wide, 20.0), font(13), SOFT);
    y += 26.0;
    let field = Rect::new(left, y, 340.0, 42.0);
    canvas.round(field, 21.0, RAISED);
    let inside = Rect::new(field.x + 18.0, field.y + 10.0, field.w - 36.0, 22.0);
    let typed = app.nas_address.clone();
    if typed.is_empty() {
        canvas.text("192.168.1.20", inside, font(15), FAINT);
    } else {
        canvas.text(&typed, inside, font(15), TEXT);
        quiet_button(app, canvas, field.right() + 8.0, y, "Connect", Do::NasConnect(None));
    }
    if app.caret {
        let end = if typed.is_empty() {
            -3.0
        } else {
            canvas.measure(&typed, font(15), 1000.0).0.min(inside.w) + 2.0
        };
        canvas.fill(Rect::new(inside.x + end, inside.y + 2.0, 1.5, 18.0), TEXT);
    }
    0.0
}

/// the vpn only downloads use: which one it is, and how to use another
fn vpn(app: &mut App, canvas: &mut Canvas, area: (f32, f32)) -> f32 {
    let (left, usable) = column(area.0);
    let wide = usable.min(640.0);
    let mut y = TOP + 8.0 - app.scroll;
    canvas.text("VPN", Rect::new(left, y, usable, 34.0), font(24).bold(), TEXT);
    y += 42.0;
    let now = app.tunnel.clone();
    let own = app.own_vpn.clone();
    let whole = app.settings.flag("vpn_whole_pc", false);
    let words = match &now {
        _ if whole => match &own {
            Some((name, true)) => format!(
                "Downloads go through {name}, which covers everything on this PC. Atlas \
                turns it on when it is off, and leaves it on."
            ),
            Some((name, false)) => format!(
                "Downloads go through {name}, which covers everything on this PC. Atlas \
                can't turn it on, so connect it before you get something."
            ),
            None => "Downloads wait for a VPN that covers everything on this PC, but there is none here now.".into(),
        },
        Some(name) => format!(
            "Downloads go through {name}. Everything else on this PC keeps its normal connection. \
            Atlas turns it on when you get something and off when it is done."
        ),
        None => "A VPN hides your downloads from your internet provider and from strangers. Choose the one you have. \
            Only downloads go through it, and the rest of your PC keeps its normal connection."
            .into(),
    };
    canvas.text(&words, Rect::new(left, y, wide, 200.0), font(15).wrap(), 0xdcdce2);
    y += canvas.measure(&words, font(15).wrap(), wide).1 + 20.0;
    if app.asking {
        canvas.text(
            "Setting it up and trying it out. This can take a minute\u{2026}",
            Rect::new(left, y, usable, 22.0),
            font(15).bold(),
            TEXT,
        );
        return 0.0;
    }
    if let Some(words) = &app.tunnel_words {
        canvas.text(words, Rect::new(left, y, wide, 60.0), font(15).wrap(), ALERT);
        y += canvas.measure(words, font(15).wrap(), wide).1 + 18.0;
    }
    if whole {
        if now.is_some() {
            button(app, canvas, left, y, DONE, "Only for downloads", Do::WholeVpn(false));
            y += 62.0;
        }
        canvas.text(
            "Only for downloads, with",
            Rect::new(left, y, usable, 26.0),
            font(17).bold(),
            TEXT,
        );
        y += 36.0;
    } else if now.is_some() {
        canvas.text(
            "Use another one",
            Rect::new(left, y, usable, 26.0),
            font(17).bold(),
            TEXT,
        );
        y += 36.0;
    }
    for (n, one) in tunnel::PROVIDERS.iter().enumerate() {
        let open = app.provider == Some(n);
        let row = Rect::new(left, y, wide, if open { 126.0 } else { 64.0 });
        let head = Rect { h: 64.0, ..row };
        let glow = app.glow(
            GLOW_SETTING + 100 + n as u64,
            head.holds(app.mouse.0, app.mouse.1) && app.mouse.1 > TOP,
        );
        canvas.round(row, ROUND, if open { PANEL } else { mix(PANEL, RAISED, glow) });
        canvas.text(
            one.name,
            Rect::new(left + 20.0, y + 11.0, wide - 40.0, 22.0),
            font(15).bold(),
            TEXT,
        );
        canvas.text(
            one.about,
            Rect::new(left + 20.0, y + 33.0, wide - 40.0, 20.0),
            font(13),
            SOFT,
        );
        app.zones.push((head, Do::Provider(n)));
        if open {
            let (at, line) = (left + 20.0, y + 70.0);
            if n == 0 {
                button(app, canvas, at, line, DONE, "Set up", Do::ProviderFile);
            } else if one.page.is_empty() {
                button(app, canvas, at, line, FOLDER, "Choose the file", Do::ProviderFile);
            } else {
                let width = button(app, canvas, at, line, GET, "1. Get the file", Do::ProviderPage);
                quiet_button(
                    app,
                    canvas,
                    at + width + 8.0,
                    line,
                    "2. Choose the file",
                    Do::ProviderFile,
                );
            }
        }
        y += row.h + 10.0;
    }
    if let Some((name, _)) = own.filter(|_| !whole) {
        canvas.text(
            "Or for the whole PC",
            Rect::new(left, y + 16.0, usable, 26.0),
            font(17).bold(),
            TEXT,
        );
        y += 52.0;
        let row = Rect::new(left, y, wide, 64.0);
        let glow = app.glow(
            GLOW_SETTING + 150,
            row.holds(app.mouse.0, app.mouse.1) && app.mouse.1 > TOP,
        );
        canvas.round(row, ROUND, mix(PANEL, RAISED, glow));
        canvas.text(
            &format!("Use {name} for everything"),
            Rect::new(left + 20.0, y + 11.0, wide - 40.0, 22.0),
            font(15).bold(),
            TEXT,
        );
        canvas.text(
            "It stays on, also for websites and games. Some of them can get slower.",
            Rect::new(left + 20.0, y + 33.0, wide - 40.0, 20.0),
            font(13),
            SOFT,
        );
        app.zones.push((row, Do::WholeVpn(true)));
        y += 74.0;
    }
    y + app.scroll + EDGE
}

/// the programs behind the downloads: one switch, and their names for whoever wants to know
fn programs(app: &mut App, canvas: &mut Canvas, area: (f32, f32)) -> f32 {
    let (left, usable) = column(area.0);
    let wide = usable.min(640.0);
    let mut y = TOP + 8.0 - app.scroll;
    canvas.text(
        "Download programs",
        Rect::new(left, y, usable, 34.0),
        font(24).bold(),
        TEXT,
    );
    y += 42.0;
    let state = app.autostart.clone();
    let names = state.names.join(", ");
    let (words, names, change) = match state.on {
        None => ("One moment\u{2026}", String::new(), None),
        Some(_) if names.is_empty() => (
            "Atlas uses a few free programs to find and download things. The setup installs them and connects them for \
                you.",
            String::new(),
            None,
        ),
        Some(false) => (
            "The programs that find and download things start with Windows and always run. Atlas can open them only \
                when you get something, \
             and close them when it is done. Your PC stays quicker, and other devices can't use them while they are \
             closed.",
            format!("Starts with Windows now: {names}"),
            Some(true),
        ),
        Some(true) => (
            "The programs that find and download things only run while Atlas needs them.",
            format!("No longer starts with Windows: {names}"),
            Some(false),
        ),
    };
    canvas.text(words, Rect::new(left, y, wide, 200.0), font(15).wrap(), 0xdcdce2);
    y += canvas.measure(words, font(15).wrap(), wide).1 + 18.0;
    canvas.text(&names, Rect::new(left, y, wide, 200.0), font(13).wrap(), SOFT);
    y += canvas.measure(&names, font(13).wrap(), wide).1 + 22.0;
    match change {
        _ if app.asking => canvas.text(
            "One moment\u{2026}",
            Rect::new(left, y + 10.0, usable, 22.0),
            font(15).bold(),
            TEXT,
        ),
        Some(true) => {
            button(app, canvas, left, y, DONE, "Only when needed", Do::OnlyWhenNeeded(true));
        }
        Some(false) => quiet_button(
            app,
            canvas,
            left - 16.0,
            y,
            "Start with Windows again",
            Do::OnlyWhenNeeded(false),
        ),
        None if state.on.is_some() => {
            button(app, canvas, left, y - 18.0, ADD, "Set up", Do::SetUp);
        }
        None => {}
    }
    canvas.text(
        &state.words,
        Rect::new(left, y + 58.0, wide, 60.0),
        font(15).wrap(),
        ALERT,
    );
    if state.on.is_none() || state.names.is_empty() {
        return 0.0;
    }
    y += if state.words.is_empty() { 74.0 } else { 122.0 };
    canvas.text("New episodes", Rect::new(left, y, usable, 28.0), font(20).bold(), TEXT);
    y += 34.0;
    let words = if state.looks {
        "While these programs run, they look for new episodes and films of everything you follow, and download them."
    } else {
        "New episodes and films are only looked for when you ask. What you get in Atlas still downloads."
    };
    canvas.text(words, Rect::new(left, y, wide, 200.0), font(15).wrap(), 0xdcdce2);
    y += canvas.measure(words, font(15).wrap(), wide).1 + 18.0;
    if state.looks {
        button(app, canvas, left, y, DONE, "Only when I ask", Do::LookAlone(false));
    } else {
        let width = button(app, canvas, left, y, ADD, "Look now", Do::LookNow);
        quiet_button(
            app,
            canvas,
            left + width + 8.0,
            y,
            "Look by themselves again",
            Do::LookAlone(true),
        );
    }
    let looked = app.new_episodes.clone();
    canvas.text(&looked, Rect::new(left, y + 54.0, wide, 44.0), font(15).wrap(), TEXT);
    prefs::doors(app, canvas, (left, y + 110.0, wide)) + app.scroll + EDGE
}

/// one switch, what it does, and what it did so far
fn space(app: &mut App, canvas: &mut Canvas, area: (f32, f32)) -> f32 {
    let (left, usable) = column(area.0);
    let on = app.settings.flag("save_space", false);
    let mut y = TOP + 8.0 - app.scroll;
    canvas.text("Save space", Rect::new(left, y, usable, 34.0), font(24).bold(), TEXT);
    y += 42.0;
    let wide = usable.min(640.0);
    let words = "Atlas can make films and episodes you have already watched smaller. They keep their size on screen, \
        sound and subtitles, \
                 and only change when the picture still looks the same.\n\nIt works while Atlas is open and nothing is \
                 playing. The originals go to the \
                 Recycle Bin, so you get the space once you empty it.";
    canvas.text(words, Rect::new(left, y, wide, 200.0), font(15).wrap(), 0xdcdce2);
    y += canvas.measure(words, font(15).wrap(), wide).1 + 22.0;
    if on {
        quiet_button(app, canvas, left - 16.0, y, "Turn off", Do::SaveSpace(false));
    } else {
        button(app, canvas, left, y, DONE, "Turn on", Do::SaveSpace(true));
    }
    y += 62.0;
    let state = app.space.clone();
    let now = match &state.current {
        _ if !state.trouble.is_empty() => state.trouble.clone(),
        _ if !on => String::new(),
        _ if state.preparing => "Getting ready\u{2026}".into(),
        Some((name, _)) => format!("Making {name} smaller"),
        None => "On. There is nothing to do right now.".into(),
    };
    canvas.text(
        &now,
        Rect::new(left, y, usable, 22.0),
        font(15).bold(),
        if state.trouble.is_empty() { TEXT } else { ALERT },
    );
    y += 32.0;
    if let Some((_, share)) = state.current.filter(|_| on) {
        let line = Rect::new(left, y, usable.min(420.0), 4.0);
        canvas.round(line, 2.0, RAISED);
        canvas.round(
            Rect {
                w: (line.w * share).max(4.0),
                ..line
            },
            2.0,
            ACCENT,
        );
        y += 22.0;
    }
    if state.done > 0 {
        let much = amount(state.saved);
        let videos = if state.done == 1 {
            "1 video".to_string()
        } else {
            format!("{} videos", state.done)
        };
        canvas.text(
            &format!("{much} saved so far, from {videos}"),
            Rect::new(left, y, usable, 22.0),
            font(15),
            SOFT,
        );
        y += 32.0;
    }
    y += 12.0;
    canvas.text(
        "Delete after watching",
        Rect::new(left, y, usable, 28.0),
        font(20).bold(),
        TEXT,
    );
    y += 34.0;
    let words = "Atlas deletes a film or episode a day after you finish it, and doesn't download it again. What you \
        watched before turning this on \
                 stays. Deleted videos go to the Recycle Bin, except ones too large for it, which are gone for good.";
    canvas.text(words, Rect::new(left, y, wide, 200.0), font(15).wrap(), 0xdcdce2);
    y += canvas.measure(words, font(15).wrap(), wide).1 + 18.0;
    if app.settings.flag("delete_watched", false) {
        quiet_button(app, canvas, left - 16.0, y, "Turn off", Do::DeleteWatched(false));
    } else {
        button(app, canvas, left, y, DONE, "Turn on", Do::DeleteWatched(true));
    }
    y + 60.0 + app.scroll + EDGE
}

/// "82 GB", with less detail the larger it is
fn amount(bytes: u64) -> String {
    let gigabytes = bytes as f64 / (1u64 << 30) as f64;
    if gigabytes >= 10.0 {
        format!("{gigabytes:.0} GB")
    } else if gigabytes >= 0.1 {
        format!("{gigabytes:.1} GB")
    } else {
        format!("{} MB", bytes >> 20)
    }
}

/// the sites downloads come from: a tick for the ones that are on, a click to change that
fn sources(app: &mut App, canvas: &mut Canvas, area: (f32, f32)) -> f32 {
    let (left, usable) = column(area.0);
    let mut y = TOP + 8.0 - app.scroll;
    canvas.text(
        "Where downloads come from",
        Rect::new(left, y, usable, 34.0),
        font(24).bold(),
        TEXT,
    );
    canvas.text(
        "Atlas looks for films and shows on the sites you turn on here.",
        Rect::new(left, y + 38.0, usable, 22.0),
        font(15),
        SOFT,
    );
    y += 76.0;
    let words = if app.asking && app.sources.is_empty() {
        "Getting the list\u{2026}".into()
    } else if app.asking {
        "One moment\u{2026}".into()
    } else {
        app.notice.clone()
    };
    if !words.is_empty() {
        canvas.text(
            &words,
            Rect::new(left, y, usable, 22.0),
            font(15).bold(),
            if app.asking { TEXT } else { ACCENT },
        );
    }
    y += 34.0;
    if app.sources.is_empty() {
        return 0.0;
    }
    let width = button(app, canvas, left, y, FOLDER, "Load a list", Do::SourcesFile(false));
    quiet_button(
        app,
        canvas,
        left + width + 8.0,
        y,
        "Save my list",
        Do::SourcesFile(true),
    );
    y += 66.0;
    let (on, off): (Vec<_>, Vec<_>) = app.sources.clone().into_iter().partition(|one| one.on.is_some());
    let across = ((usable + GAP) / (300.0 + GAP)).floor().max(1.0);
    let width = ((usable - GAP * (across - 1.0)) / across).floor();
    let mut number = 0;
    for (heading, list) in [("On", on), ("More sites", off)] {
        if list.is_empty() {
            continue;
        }
        canvas.text(heading, Rect::new(left, y, usable, 26.0), font(17).bold(), TEXT);
        y += 36.0;
        for (n, one) in list.iter().enumerate() {
            let column = n % across as usize;
            let place = Rect::new(
                left + column as f32 * (width + GAP),
                y + (n / across as usize) as f32 * 58.0,
                width,
                48.0,
            );
            let glow = app.glow(
                GLOW_SOURCE + number,
                place.holds(app.mouse.0, app.mouse.1) && app.mouse.1 > TOP,
            );
            number += 1;
            canvas.round(place, ROUND, mix(PANEL, RAISED, glow));
            canvas.text(
                if one.on.is_some() { DONE } else { ADD },
                Rect::new(place.x + 15.0, place.y + 16.0, 18.0, 18.0),
                icon(15),
                if one.on.is_some() { ACCENT } else { SOFT },
            );
            canvas.text(
                &one.name,
                Rect::new(place.x + 44.0, place.y + 13.0, width - 100.0, 22.0),
                font(15).bold(),
                TEXT,
            );
            let language = one.language.to_uppercase();
            if language != "EN" {
                canvas.text(
                    &language,
                    Rect::new(place.right() - 40.0, place.y + 15.0, 34.0, 18.0),
                    font(13),
                    SOFT,
                );
            }
            if !app.asking {
                app.zones.push((
                    place,
                    one.on
                        .map(Do::RemoveSource)
                        .unwrap_or_else(|| Do::AddSource(one.site.clone())),
                ));
            }
        }
        y += list.len().div_ceil(across as usize) as f32 * 58.0 + 18.0;
    }
    y + app.scroll + EDGE
}

/// nothing to watch yet: the one thing to set up
fn first_start(app: &mut App, canvas: &mut Canvas, left: f32, y: f32, usable: f32) -> f32 {
    let folders = app.settings.folders();
    let (heading, text) = match folders.last() {
        None => (
            "Where are your films and shows?",
            "Choose the folder they are in. Atlas finds the pictures and descriptions by itself.".to_string(),
        ),
        Some(_) if !app.looked => ("Looking for films and shows\u{2026}", String::new()),
        Some(folder) => (
            "No videos found",
            format!("There are no films or shows in {}.", folder.display()),
        ),
    };
    canvas.text(heading, Rect::new(left, y, usable, 34.0), font(24).bold(), TEXT);
    if text.is_empty() {
        return y + 60.0;
    }
    canvas.text(&text, Rect::new(left, y + 42.0, usable, 24.0), font(15), SOFT);
    button(app, canvas, left, y + 82.0, FOLDER, "Choose folder", Do::Folder);
    y + 164.0
}

/// all films of a series, under its name
fn films_of(app: &mut App, canvas: &mut Canvas, area: (f32, f32), set: &str) -> f32 {
    let (left, usable) = column(area.0);
    let films = app.library.set(set).to_vec();
    let y = TOP + 6.0 - app.scroll;
    canvas.text(
        &app.library.set_name(&films),
        Rect::new(left, y, usable, 34.0),
        font(24).bold(),
        TEXT,
    );
    cells(app, canvas, area, y + 48.0, &films, false) + app.scroll + EDGE
}

/// `folded` says that a film stands for its whole series
fn grid(app: &mut App, canvas: &mut Canvas, area: (f32, f32), list: &[usize], nothing: &str, folded: bool) -> f32 {
    let y = TOP + 8.0 - app.scroll;
    if list.is_empty() && app.loaded {
        let (left, usable) = column(area.0);
        canvas.text(nothing, Rect::new(left, y, usable, 26.0), font(16), SOFT);
        return 0.0;
    }
    cells(app, canvas, area, y, list, folded) + app.scroll + EDGE
}

fn columns(usable: f32) -> usize {
    (((usable + GAP) / (CELL + GAP)).floor() as usize).max(1)
}

fn cells(app: &mut App, canvas: &mut Canvas, area: (f32, f32), top: f32, list: &[usize], folded: bool) -> f32 {
    let (left, usable) = column(area.0);
    let across = columns(usable);
    let width = ((usable - GAP * (across - 1) as f32) / across as f32).floor();
    let height = (width * 9.0 / 16.0).floor() + CAPTION + GAP;
    for (n, item) in list.iter().enumerate() {
        let x = left + (n % across) as f32 * (width + GAP);
        let y = top + (n / across) as f32 * height;
        if y + height > 0.0 && y < area.1 {
            let place = Rect::new(x, y, width, height - GAP);
            let films = if folded {
                app.library.set(&app.library.items[*item].set).to_vec()
            } else {
                Vec::new()
            };
            if films.len() > 1 {
                pile(app, canvas, place, &films)
            } else {
                cell(app, canvas, place, *item)
            }
        }
    }
    top + list.len().div_ceil(across) as f32 * height
}

/// a series of films: looks like one with more behind it, and opens the list of them
fn pile(app: &mut App, canvas: &mut Canvas, place: Rect, films: &[usize]) {
    let over = place.y + place.h > TOP && app.mouse.1 > TOP && place.holds(app.mouse.0, app.mouse.1);
    let glow = app.glow(GLOW_CELL + films[0] as u64, over);
    let picture = Rect::new(place.x, place.y, place.w, place.h - CAPTION);
    for (step, rgb) in [(2.0, PANEL), (1.0, RAISED)] {
        let up = step * (4.0 + 2.0 * glow);
        canvas.round(
            Rect::new(
                picture.x + step * 9.0,
                picture.y - up,
                picture.w - step * 18.0,
                picture.h,
            ),
            ROUND,
            rgb,
        );
    }
    thumbnail(app, canvas, picture, films[0], ROUND, 1.0);
    let y = picture.bottom() + 9.0;
    canvas.text(
        &app.library.set_name(films),
        Rect::new(place.x, y, place.w, 20.0),
        font(14).bold(),
        TEXT,
    );
    canvas.text(
        &format!("{} movies", films.len()),
        Rect::new(place.x, y + 20.0, place.w, 18.0),
        font(13),
        mix(SOFT, TEXT, glow * 0.5),
    );
    app.zones
        .push((place, Do::Go(View::Set(app.library.items[films[0]].set.clone()))));
}

fn cell(app: &mut App, canvas: &mut Canvas, place: Rect, index: usize) {
    let over = place.y + place.h > TOP && app.mouse.1 > TOP && place.holds(app.mouse.0, app.mouse.1);
    if over {
        app.hovered = Some((index, place));
    }
    let glow = app.glow(GLOW_CELL + index as u64, over);
    let picture = Rect::new(place.x, place.y, place.w, place.h - CAPTION);
    let grow = 3.0 * glow;
    let larger = Rect::new(
        picture.x - grow,
        picture.y - grow,
        picture.w + grow * 2.0,
        picture.h + grow * 2.0,
    );
    let missing = app.library.items[index].missing;
    thumbnail(
        app,
        canvas,
        larger,
        index,
        ROUND,
        if missing { FAINT_ART + 0.45 * glow } else { 1.0 },
    );
    progress(app, canvas, larger, index);
    if missing {
        canvas.text(
            GET,
            Rect::new(picture.right() - 30.0, picture.bottom() - 30.0, 22.0, 22.0),
            icon(16),
            mix(SOFT, TEXT, glow),
        );
    }
    let (name, mut about) = caption(&app.library, index);
    if let Some(one) = app.wanted(index) {
        about = one.stage.words();
    }
    let y = picture.bottom() + 9.0;
    canvas.text(
        &name,
        Rect::new(place.x, y, place.w, 20.0),
        font(14).bold(),
        if missing { mix(SOFT, TEXT, glow) } else { TEXT },
    );
    canvas.text(
        &about,
        Rect::new(place.x, y + 20.0, place.w, 18.0),
        font(13),
        mix(SOFT, TEXT, glow * 0.5),
    );
    app.zones.push((place, Do::Open(index)));
}

fn thumbnail(app: &mut App, canvas: &mut Canvas, picture: Rect, index: usize, radius: f32, strength: f32) {
    canvas.round(picture, radius, PANEL);
    let art = app.library.items[index].art.clone();
    if let Some(shown) = app.art.get(&art, (picture.w * canvas.scale) as u32) {
        let age = shown.since.elapsed().as_secs_f32();
        canvas.draw_picture(&shown.picture, picture, radius, (age / FADE).min(1.0) * strength);
        app.moving |= age < FADE;
    }
}

/// a line along the bottom of a picture shows how much of the title was watched
fn progress(app: &App, canvas: &mut Canvas, picture: Rect, index: usize) {
    let watched = app.library.watched(index);
    let runtime = app.library.items[index].runtime;
    if watched.position > 0.0 && runtime > 0.0 {
        let done = Rect::new(picture.x + 10.0, picture.bottom() - 12.0, picture.w - 20.0, 4.0);
        canvas.round(done, 2.0, 0x4a4a52);
        canvas.round(
            Rect {
                w: (done.w * (watched.position / runtime).min(1.0) as f32).max(4.0),
                ..done
            },
            2.0,
            ACCENT,
        );
    }
}

fn episode_name(library: &Library, index: usize) -> String {
    let item = &library.items[index];
    format!("Season {}, episode {} · {}", item.season, item.episode, item.name)
}

/// the title and the quieter line under a picture
fn caption(library: &Library, index: usize) -> (String, String) {
    let item = &library.items[index];
    match item.kind {
        Kind::Episode => (
            item.series_name.clone(),
            format!("S{} E{} · {}", item.season, item.episode, item.name),
        ),
        Kind::Movie => {
            let facts = [
                year(item.year),
                if item.runtime > 0.0 {
                    length(item.runtime)
                } else {
                    String::new()
                },
            ];
            (
                item.name.clone(),
                facts
                    .into_iter()
                    .filter(|f| !f.is_empty())
                    .collect::<Vec<_>>()
                    .join(" · "),
            )
        }
        Kind::Series if item.missing => (item.name.clone(), year(item.year)),
        Kind::Series => {
            let count = library.episodes(index).len();
            let count = format!("{count} episode{}", if count == 1 { "" } else { "s" });
            (
                item.name.clone(),
                if item.year > 0 {
                    format!("{} · {count}", item.year)
                } else {
                    count
                },
            )
        }
    }
}

fn year(year: i64) -> String {
    if year > 0 { year.to_string() } else { String::new() }
}

/// the one thing to press on a page: a light pill, which nothing else looks like
fn button(app: &mut App, canvas: &mut Canvas, x: f32, y: f32, sign: &str, text: &str, action: Do) -> f32 {
    let width = canvas.measure(text, font(15).bold(), 400.0).0 + 64.0;
    let place = Rect::new(x, y, width, 42.0);
    let glow = app.glow(GLOW_BUTTON, place.holds(app.mouse.0, app.mouse.1));
    canvas.round(place, 21.0, mix(0xe9e9ee, 0xffffff, glow));
    canvas.text(sign, Rect::new(x + 21.0, y + 13.0, 20.0, 20.0), icon(16), BACK);
    canvas.text(text, Rect::new(x + 45.0, y + 10.0, width, 22.0), font(15).bold(), BACK);
    app.zones.push((place, action));
    width
}

/// the other thing one could press: only words
fn quiet_button(app: &mut App, canvas: &mut Canvas, x: f32, y: f32, text: &str, action: Do) {
    let wide = canvas.measure(text, font(15).bold(), 300.0).0;
    let zone = Rect::new(x, y, wide + 32.0, 42.0);
    let glow = app.glow(GLOW_BUTTON + 1, zone.holds(app.mouse.0, app.mouse.1));
    canvas.text(
        text,
        Rect::new(x + 16.0, y + 10.0, wide + 2.0, 22.0),
        font(15).bold(),
        mix(SOFT, TEXT, glow),
    );
    app.zones.push((zone, action));
}

fn watch(app: &mut App, canvas: &mut Canvas, area: (f32, f32), title: usize) -> f32 {
    let video = video_place(area);
    let (left, usable) = column(area.0);
    let current = app.current;
    let film = app
        .player
        .as_ref()
        .is_some_and(|p| p.mode == Mode::Film && p.item == current);

    // the picture itself is mpv's; until its first frame the artwork stands in
    canvas.fill(video, if film { 0 } else { PANEL });
    let art = app.library.items[current].wide_art.clone();
    if !film && let Some(shown) = app.art.get(&art, (video.w * canvas.scale) as u32) {
        let age = shown.since.elapsed().as_secs_f32();
        canvas.draw_picture(&shown.picture, video, 0.0, (age / FADE).min(1.0));
        app.moving |= age < FADE;
    }
    app.zones.push((video, Do::Video));
    if !film {
        preview_state(app, canvas, video, current);
    }

    let mut y = video.bottom() + if film { BAR } else { 0.0 } + 18.0;
    let item = app.library.items[title].clone();
    canvas.text(&item.name, Rect::new(left, y, video.w, 38.0), font(28).bold(), TEXT);
    y += 42.0;
    let mut line = facts(&app.library, title);
    for score in app
        .scores
        .1
        .iter()
        .filter(|_| app.scores.0 == app.library.items[title].id)
    {
        line += &format!(" \u{b7} {score}");
    }
    canvas.text(&line, Rect::new(left, y, video.w, 20.0), font(14), SOFT);
    y += 34.0;
    if !app.notice.is_empty() {
        canvas.text(
            &app.notice.clone(),
            Rect::new(left, y, video.w, 22.0),
            font(15).bold(),
            ALERT,
        );
        y += 32.0;
    }

    let next = app.library.after(current);
    let credits = app.player.as_ref().is_some_and(|p| p.in_credits);
    if let (true, Some(next)) = (credits, next) {
        button(app, canvas, left, y, PLAY, "Next episode", Do::Play(next, false));
        y += 60.0;
    } else if item.missing {
        y = get(app, canvas, (left, y, video.w), title);
    } else if let Some((bytes, bin, far)) = app
        .sure
        .as_ref()
        .filter(|sure| sure.title == title)
        .map(|sure| (sure.bytes, sure.bin, sure.far))
    {
        let stays = !far && app.library.on_nas(title).is_some();
        let words = if far {
            format!("Delete {} from your NAS?", item.name)
        } else if stays {
            format!("Remove {} from this PC?", item.name)
        } else if bin {
            format!("Move {} to the Recycle Bin?", item.name)
        } else {
            format!("Delete {} for good? It doesn't fit in the Recycle Bin.", item.name)
        };
        let all = if item.kind == Kind::Series {
            "This is every episode you have of it. "
        } else {
            ""
        };
        let more = if far {
            format!(
                "{}It is gone for everyone who uses the NAS, on every TV too.",
                if item.kind == Kind::Series {
                    "This is every episode there. "
                } else {
                    ""
                }
            )
        } else if stays {
            format!("It takes {} here. What is on your NAS stays there.", amount(bytes))
        } else {
            format!(
                "{all}It takes {}. Atlas won't download it again unless you ask for it.",
                amount(bytes)
            )
        };
        canvas.text(&words, Rect::new(left, y, video.w, 22.0), font(15).bold(), TEXT);
        canvas.text(&more, Rect::new(left, y + 24.0, video.w, 20.0), font(14), SOFT);
        let width = button(app, canvas, left, y + 56.0, BIN, "Delete", Do::ReallyDelete);
        quiet_button(app, canvas, left + width + 8.0, y + 56.0, "Keep it", Do::Keep);
        y += 116.0;
    } else if !film {
        let at = app.library.watched(current).position;
        let text = if at > 0.0 {
            format!("Resume from {}", clock(at))
        } else {
            "Play".to_string()
        };
        let mut x = left + button(app, canvas, left, y, PLAY, &text, Do::Play(current, false)) + 8.0;
        if at > 0.0 {
            quiet_button(app, canvas, x, y, "Start over", Do::Play(current, true));
            x += canvas.measure("Start over", font(15).bold(), 300.0).0 + 32.0;
        }
        let keeping = app.being_kept(current).cloned();
        if app.library.items[current].remote && keeping.as_ref().is_none_or(|one| !one.trouble.is_empty()) {
            quiet_button(app, canvas, x, y, "Keep on this PC", Do::KeepHere(current));
            x += canvas.measure("Keep on this PC", font(15).bold(), 300.0).0 + 32.0;
        }
        // on the nas only somebody who looks after it may
        let far = app.library.items[title].remote;
        if !far || app.nas_state.decides && app.nas_state.reachable {
            quiet_button(
                app,
                canvas,
                x,
                y,
                if !far && app.library.on_nas(title).is_some() {
                    "Remove from this PC"
                } else {
                    "Delete"
                },
                Do::Delete(title),
            );
        }
        y += 60.0;
        if let Some(one) = keeping {
            let words = if !one.trouble.is_empty() {
                one.trouble.clone()
            } else if one.share > 0.0 {
                format!("Copying to this PC, {:.0}%", one.share * 100.0)
            } else {
                "This is copied to this PC next.".into()
            };
            canvas.text(
                &words,
                Rect::new(left, y, video.w, 22.0),
                font(14).bold(),
                if one.trouble.is_empty() { TEXT } else { ALERT },
            );
            if one.trouble.is_empty() {
                let line = Rect::new(left, y + 28.0, video.w.min(420.0), 4.0);
                canvas.round(line, 2.0, RAISED);
                canvas.round(
                    Rect {
                        w: (line.w * one.share).max(4.0),
                        ..line
                    },
                    2.0,
                    ACCENT,
                );
                quiet_button(
                    app,
                    canvas,
                    line.right() + 4.0,
                    y + 8.0,
                    "Stop",
                    Do::DontKeep(vec![one.id.clone()]),
                );
            }
            y += 50.0;
        }
    }
    // what the show is about, then what this episode is about
    let wide = video.w.min(820.0);
    let mut words = |canvas: &mut Canvas, text: &str, look: Font, rgb: u32| {
        let room = area.1 - y - 12.0;
        if !text.is_empty() && room > 18.0 {
            canvas.text(text, Rect::new(left, y, wide, room), look, rgb);
            y += canvas.measure(text, look, wide).1.min(room) + 12.0;
        }
    };
    words(canvas, &item.overview, font(15).wrap(), 0xdcdce2);
    let playing = &app.library.items[current];
    if playing.kind == Kind::Episode {
        words(canvas, &episode_name(&app.library, current), font(15).bold(), TEXT);
        words(canvas, &playing.overview, font(14).wrap(), SOFT);
    }

    let side = video.right() + 28.0;
    let list = Rect::new(side, TOP, left + usable - side + 8.0, area.1 - TOP);
    canvas.start_clip(list);
    let before = app.zones.len();
    let inner = if item.kind == Kind::Series && (!item.missing || app.guide(title).is_some()) {
        episodes(app, canvas, list, title)
    } else {
        suggestions(app, canvas, list, title)
    };
    canvas.stop_clip();
    // links in a scrolling list only count where they can be seen
    for (zone, _) in &mut app.zones[before..] {
        let bottom = zone.bottom().min(list.bottom());
        zone.y = zone.y.max(list.y);
        zone.h = (bottom - zone.y).max(0.0);
    }
    inner
}

/// the way to a title that isn't here: getting it, or how far that is
fn get(app: &mut App, canvas: &mut Canvas, (left, y, wide): (f32, f32, f32), title: usize) -> f32 {
    let item = &app.library.items[title];
    let seasons = if item.kind == Kind::Series { item.seasons } else { 0 };
    let stage = app.wanted(title).map(|one| one.stage.clone());
    let mut y = y;
    if let Some(stage) = stage {
        canvas.text(
            &stage.words(),
            Rect::new(left, y, wide, 22.0),
            font(15).bold(),
            if stage.busy() || matches!(stage, Stage::Waiting(..)) {
                TEXT
            } else {
                ALERT
            },
        );
        y += 32.0;
        if let Stage::Waiting(at, _) = stage {
            let hours = ((at - crate::library::now()) / 3600.0).round();
            let next = if hours < 1.0 {
                "within the hour".into()
            } else if hours < 2.0 {
                "in about an hour".into()
            } else {
                format!("in about {hours} hours")
            };
            let size = app.wanted(title).map_or(0, |one| one.size);
            let hint = if size > 0 {
                " Another resolution may be easier to find."
            } else {
                ""
            };
            canvas.text(
                &format!("Looks again {next}, while Atlas is open.{hint}"),
                Rect::new(left, y - 6.0, wide, 20.0),
                font(13),
                SOFT,
            );
            let width = button(app, canvas, left, y + 24.0, SEARCH, "Look now", Do::Again(title));
            quiet_button(
                app,
                canvas,
                left + width + 8.0,
                y + 24.0,
                "Stop looking",
                Do::Cancel(title),
            );
            return sizes(app, canvas, (left, y + 82.0, wide), title, size);
        }
        if stage.busy() {
            let line = Rect::new(left, y, wide.min(420.0), 4.0);
            let share = if let Stage::Downloading(share, ..) | Stage::Far(_, Some(share)) = stage {
                share
            } else {
                0.0
            };
            canvas.round(line, 2.0, RAISED);
            canvas.round(
                Rect {
                    w: (line.w * share).max(4.0),
                    ..line
                },
                2.0,
                ACCENT,
            );
            quiet_button(app, canvas, left - 16.0, y + 12.0, "Cancel", Do::Cancel(title));
            if let Stage::Vpn(name, true) = &stage {
                let mut at = left + 70.0;
                if name == crate::vpn::NONE {
                    quiet_button(app, canvas, at, y + 12.0, "Set up a VPN", Do::Go(View::Vpn));
                    at += 126.0;
                }
                quiet_button(app, canvas, at, y + 12.0, "Continue without a VPN", Do::WithoutVpn);
            }
            return y + 64.0;
        }
        if stage == Stage::NotSetUp {
            let width = button(app, canvas, left, y, ADD, "Set up", Do::SetUp);
            quiet_button(app, canvas, left + width + 8.0, y, "Try again", Do::Again(title));
            return y + 62.0;
        }
    }
    if seasons > 1 {
        // before its episodes are known there is only the first one to choose
        let season = if app.guide(title).is_some() {
            app.season.max(1)
        } else {
            1
        };
        let action = if season == 1 {
            Do::Get(title, false)
        } else {
            Do::Pick(season, 0)
        };
        let width = button(app, canvas, left, y, GET, &format!("Get season {season}"), action);
        quiet_button(
            app,
            canvas,
            left + width + 8.0,
            y,
            &format!("Get all {seasons} seasons"),
            Do::Get(title, true),
        );
    } else {
        button(app, canvas, left, y, GET, "Get", Do::Get(title, true));
    }
    sizes(app, canvas, (left, y + 58.0, wide), title, app.size())
}

/// how sharp the download should be. the choice stays for the next title
fn sizes(app: &mut App, canvas: &mut Canvas, (left, y, wide): (f32, f32, f32), title: usize, chosen: i64) -> f32 {
    let mut x = left;
    for (size, name) in SIZES {
        let here = size == chosen;
        let width = canvas.measure(name, font(13).bold(), 100.0).0 + 26.0;
        let zone = Rect::new(x, y, width, 30.0);
        let glow = app.glow(GLOW_SIZE + size as u64, zone.holds(app.mouse.0, app.mouse.1));
        canvas.round(zone, 15.0, if here { RAISED } else { mix(BACK, PANEL, glow) });
        canvas.text(
            name,
            Rect::new(x + 13.0, y + 6.0, width, 20.0),
            font(13).bold(),
            if here { TEXT } else { mix(SOFT, TEXT, glow) },
        );
        app.zones.push((zone, Do::Size(size)));
        x += width + 6.0;
    }
    let words = room(app, title, chosen);
    if words.is_empty() {
        return y + 48.0;
    }
    let mut below = y + 40.0;
    for line in words.lines() {
        canvas.text(line, Rect::new(left, below, wide, 20.0), font(13), SOFT);
        below += 20.0;
    }
    below + 14.0
}

/// how large it will be: a film, or the season that is chosen and the whole show, each on its own line
fn room(app: &App, title: usize, size: i64) -> String {
    let item = &app.library.items[title];
    if item.kind == Kind::Movie {
        let words = weight::words(item, size, item.runtime);
        return if words.is_empty() {
            words
        } else {
            format!(
                "{} long, which takes {words}, depending on the copy.",
                weight::lasts(item.runtime)
            )
        };
    }
    let Some(guide) = app.guide(title) else {
        return String::new();
    };
    let season = app.season.max(1);
    let (all, some) = (
        missing(app, title, guide, None),
        missing(app, title, guide, Some(season)),
    );
    if some <= 0.0 {
        return String::new();
    }
    let line = |what: &str, seconds: f64| {
        format!(
            "{what} is {} long and takes {}.",
            weight::lasts(seconds),
            weight::words(&guide.show, size, seconds)
        )
    };
    let one = line(&format!("Season {season}"), some);
    if all == some {
        one
    } else {
        format!("{one}\n{}", line("All of it", all))
    }
}

/// how many seconds the episodes last that are out and not here, of one season or of all
fn missing(app: &App, title: usize, guide: &Guide, season: Option<i64>) -> f64 {
    let here: Vec<(i64, i64)> = app
        .library
        .episodes(title)
        .iter()
        .map(|one| (app.library.items[*one].season, app.library.items[*one].episode))
        .collect();
    let out = guide.episodes.iter().filter(|one| came_out(one));
    let usual = weight::length(&guide.show);
    let parts = out.filter_map(|one| {
        Some((
            (one["season"].as_i64()?, one["episode"].as_i64()?),
            one["long"].as_f64().filter(|long| *long > 0.0).unwrap_or(usual),
        ))
    });
    parts
        .filter(|(place, _)| season.is_none_or(|season| place.0 == season) && !here.contains(place))
        .map(|(_, long)| long)
        .sum()
}

fn episodes(app: &mut App, canvas: &mut Canvas, list: Rect, series: usize) -> f32 {
    let all = app.library.episodes(series).to_vec();
    let mut seasons: Vec<i64> = all.iter().map(|e| app.library.items[*e].season).collect();
    seasons.extend(
        app.guide(series)
            .into_iter()
            .flat_map(|guide| &guide.episodes)
            .filter_map(|one| one["season"].as_i64()),
    );
    seasons.sort_by_key(|season| if *season == 0 { i64::MAX } else { *season });
    seasons.dedup();
    if app.library.items[series].missing && !seasons.contains(&app.season) {
        app.season = seasons.first().copied().unwrap_or(1);
    }
    let mut y = list.y + 4.0 - app.scroll;
    let mut x = list.x;
    if seasons.len() > 1 {
        for season in seasons {
            let here = season == app.season;
            let name = if season == 0 {
                "Specials".to_string()
            } else {
                format!("Season {season}")
            };
            let width = canvas.measure(&name, font(13).bold(), 200.0).0 + 26.0;
            if x + width > list.right() && x > list.x {
                x = list.x;
                y += 40.0;
            }
            let zone = Rect::new(x, y, width, 32.0);
            let glow = app.glow(GLOW_SEASON + season as u64, zone.holds(app.mouse.0, app.mouse.1));
            canvas.round(zone, 16.0, if here { TEXT } else { mix(PANEL, RAISED, glow) });
            canvas.text(
                &name,
                Rect::new(x + 13.0, y + 7.0, width, 20.0),
                font(13).bold(),
                if here { BACK } else { TEXT },
            );
            app.zones.push((zone, Do::Season(season)));
            x += width + 8.0;
        }
        y += 44.0;
    }
    // the ones on this pc and the ones that could be had, in the order they belong
    let mut rows: Vec<(i64, Row)> = all
        .into_iter()
        .filter(|e| app.library.items[*e].season == app.season)
        .map(|e| (app.library.items[e].episode, Row::Here(e)))
        .collect();
    let here: Vec<i64> = rows.iter().map(|(number, _)| *number).collect();
    let others = app
        .guide(series)
        .into_iter()
        .flat_map(|guide| &guide.episodes)
        .filter(|one| one["season"] == app.season);
    rows.extend(
        others
            .filter_map(|one| Some((one["episode"].as_i64()?, one)))
            .filter(|(number, _)| !here.contains(number))
            .map(|(number, one)| (number, Row::Away(one.clone()))),
    );
    rows.sort_by_key(|(number, _)| *number);
    if !app.library.items[series].missing {
        let away = rows
            .iter()
            .any(|(_, row)| matches!(row, Row::Away(one) if came_out(one)));
        y = more_of_it(app, canvas, (list.x, y, list.w), series, away);
        y = keep_season(app, canvas, (list.x, y), &rows);
    }
    for (number, row) in rows {
        match row {
            Row::Here(episode) => {
                let item = &app.library.items[episode];
                let (name, mut about) = (format!("{number}. {}", item.name), length(item.runtime));
                // with a nas it matters which ones play without it
                if nas::known() && !item.remote {
                    about += " \u{b7} On this PC";
                }
                if let Some(one) = app.being_kept(episode) {
                    about = if !one.trouble.is_empty() {
                        one.trouble.clone()
                    } else if one.share > 0.0 {
                        format!("Copying to this PC, {:.0}%", one.share * 100.0)
                    } else {
                        "Copied to this PC soon".into()
                    };
                }
                let watched = app.library.watched(episode).played;
                y = side_row(
                    app,
                    canvas,
                    list,
                    y,
                    episode,
                    &name,
                    &about,
                    watched,
                    Do::Play(episode, false),
                );
            }
            Row::Away(one) => y = away_row(app, canvas, list, y, series, number, &one),
        }
    }
    y + app.scroll + EDGE
}

/// an episode in the list: one on this pc, or what the catalogue says about one that isn't
enum Row {
    Here(usize),
    Away(Value),
}

/// copies the rest of this season from the nas, or stops that
fn keep_season(app: &mut App, canvas: &mut Canvas, (x, y): (f32, f32), rows: &[(i64, Row)]) -> f32 {
    let far: Vec<usize> = rows
        .iter()
        .filter_map(|(_, row)| if let Row::Here(one) = row { Some(*one) } else { None })
        .filter(|one| app.library.items[*one].remote)
        .collect();
    if far.is_empty() {
        return y;
    }
    let coming: Vec<String> = far
        .iter()
        .filter_map(|one| app.being_kept(*one))
        .filter(|one| one.trouble.is_empty())
        .map(|one| one.id.clone())
        .collect();
    let season = app.season;
    if coming.is_empty() {
        let name = if season == 0 {
            "Keep the specials on this PC".to_string()
        } else {
            format!("Keep season {season} on this PC")
        };
        quiet_button(app, canvas, x - 8.0, y - 6.0, &name, Do::KeepSeason(season));
    } else {
        let count = if coming.len() == 1 {
            "Stop copying 1 episode".to_string()
        } else {
            format!("Stop copying {} episodes", coming.len())
        };
        quiet_button(app, canvas, x - 8.0, y - 6.0, &count, Do::DontKeep(coming));
    }
    y + 42.0
}

fn came_out(episode: &Value) -> bool {
    episode["at"]
        .as_str()
        .is_some_and(|date| !date.is_empty() && *date <= *library::date(library::now()))
}

/// above the episodes of a show that is here in part: the rest of this season, or how far that is
fn more_of_it(app: &mut App, canvas: &mut Canvas, (x, y, wide): (f32, f32, f32), series: usize, away: bool) -> f32 {
    let season = app.season;
    let Some(stage) = app
        .wanted(series)
        .map(|one| one.stage.clone())
        .filter(|stage| *stage != Stage::Done)
    else {
        if !away {
            return y;
        }
        let size = app
            .guide(series)
            .map(|guide| weight::words(&guide.show, app.size(), missing(app, series, guide, Some(season))))
            .filter(|words| !words.is_empty());
        let size = size.map(|words| format!(" ({words})")).unwrap_or_default();
        quiet_button(
            app,
            canvas,
            x - 8.0,
            y - 6.0,
            &format!("Get the rest of season {season}{size}"),
            Do::Pick(season, 0),
        );
        return y + 42.0;
    };
    let look = font(14).bold().wrap();
    let words = stage.words();
    let high = canvas.measure(&words, look, wide - 24.0).1;
    canvas.text(&words, Rect::new(x + 8.0, y, wide - 24.0, high + 2.0), look, TEXT);
    let y = y + high + 2.0;
    match stage {
        Stage::NotSetUp => quiet_button(app, canvas, x - 8.0, y, "Set up", Do::SetUp),
        Stage::Failed(_) => quiet_button(app, canvas, x - 8.0, y, "Try again", Do::Again(series)),
        Stage::Vpn(name, true) if name == crate::vpn::NONE => {
            quiet_button(app, canvas, x - 8.0, y, "Set up a VPN", Do::Go(View::Vpn));
            quiet_button(app, canvas, x + 118.0, y, "Go without", Do::WithoutVpn);
        }
        Stage::Vpn(_, true) => quiet_button(app, canvas, x - 8.0, y, "Continue without a VPN", Do::WithoutVpn),
        _ => quiet_button(
            app,
            canvas,
            x - 8.0,
            y,
            if stage.busy() { "Cancel" } else { "Stop looking" },
            Do::Cancel(series),
        ),
    }
    y + 46.0
}

/// an episode that isn't on this pc: faint, with a button of its own, so nothing is downloaded by a stray click
fn away_row(app: &mut App, canvas: &mut Canvas, list: Rect, y: f32, series: usize, number: i64, one: &Value) -> f32 {
    if y + SIDE_ROW < list.y || y > list.bottom() {
        return y + SIDE_ROW;
    }
    let row = Rect::new(list.x, y, list.w - 8.0, SIDE_ROW - 4.0);
    let picture = Rect::new(row.x + 8.0, y + 8.0, 128.0, 72.0);
    canvas.round(picture, 7.0, PANEL);
    if let Some(shown) = app.art.get(
        one["art"].as_str().unwrap_or_default(),
        (picture.w * canvas.scale) as u32,
    ) {
        let age = shown.since.elapsed().as_secs_f32();
        canvas.draw_picture(&shown.picture, picture, 7.0, (age / FADE).min(1.0) * FAINT_ART);
        app.moving |= age < FADE;
    }
    let season = app.season;
    let coming = app.wanted(series).is_some_and(|one| {
        let first = one.parts.is_empty() && season == 1;
        one.stage != Stage::Done
            && (one.all || first || one.parts.contains(&(season, 0)) || one.parts.contains(&(season, number)))
    });
    let ready = came_out(one) && !coming;
    let x = picture.right() + 14.0;
    let wide = row.right() - x - if ready { 76.0 } else { 10.0 };
    let name = format!("{number}. {}", one["name"].as_str().unwrap_or_default());
    let about = if coming {
        "On its way".into()
    } else if ready {
        String::new()
    } else {
        match one["at"].as_str().and_then(|date| date.get(..10)) {
            Some(date) => format!("Comes out {date}"),
            None => "Not out yet".into(),
        }
    };
    let look = font(14).bold().wrap();
    let lines = canvas.measure(&name, look, wide).1.min(39.0);
    let top = y + (row.h - lines - if about.is_empty() { 0.0 } else { 21.0 }) / 2.0;
    canvas.text(&name, Rect::new(x, top, wide, 39.0), look, SOFT);
    canvas.text(&about, Rect::new(x, top + lines + 2.0, wide, 18.0), font(13), SOFT);
    if ready {
        let zone = Rect::new(row.right() - 66.0, y + (row.h - 32.0) / 2.0, 58.0, 32.0);
        let over = app.mouse.1 > list.y && zone.holds(app.mouse.0, app.mouse.1);
        let glow = app.glow(GLOW_EPISODE + ((season as u64) << 16) + number as u64, over);
        canvas.round(zone, 16.0, mix(PANEL, RAISED, glow));
        let inside = canvas.measure("Get", font(13).bold(), 58.0).0;
        canvas.text(
            "Get",
            Rect::new(zone.x + (zone.w - inside) / 2.0, zone.y + 7.0, inside + 2.0, 20.0),
            font(13).bold(),
            TEXT,
        );
        app.zones.push((zone, Do::Pick(season, number)));
    }
    y + SIDE_ROW
}

fn suggestions(app: &mut App, canvas: &mut Canvas, list: Rect, film: usize) -> f32 {
    let mut y = list.y + 4.0 - app.scroll;
    for other in app.beside(film) {
        let (name, about) = caption(&app.library, other);
        y = side_row(app, canvas, list, y, other, &name, &about, false, Do::Open(other));
    }
    y = go_on(app, canvas, Rect::new(list.x + 8.0, y, list.w, list.bottom()));
    y + app.scroll + EDGE
}

#[allow(clippy::too_many_arguments)]
fn side_row(
    app: &mut App,
    canvas: &mut Canvas,
    list: Rect,
    y: f32,
    index: usize,
    name: &str,
    about: &str,
    watched: bool,
    action: Do,
) -> f32 {
    if y + SIDE_ROW < list.y || y > list.bottom() {
        return y + SIDE_ROW; // out of sight: nothing to draw, no picture to load
    }
    let row = Rect::new(list.x, y, list.w - 8.0, SIDE_ROW - 4.0);
    let over = app.mouse.1 > list.y && row.holds(app.mouse.0, app.mouse.1);
    let glow = app.glow(GLOW_ROW + index as u64, over);
    let here = index == app.current;
    if here || glow > 0.0 {
        canvas.round(
            row,
            ROUND,
            if here {
                mix(PANEL, RAISED, glow)
            } else {
                mix(BACK, PANEL, glow)
            },
        );
    }
    let picture = Rect::new(row.x + 8.0, y + 8.0, 128.0, 72.0);
    let strength = if app.library.items[index].missing {
        FAINT_ART + 0.45 * glow
    } else {
        1.0
    };
    thumbnail(app, canvas, picture, index, 7.0, strength);
    progress(app, canvas, picture, index);
    let x = picture.right() + 14.0;
    let wide = row.right() - x - 10.0;
    let look = font(14).bold().wrap();
    let lines = canvas.measure(name, look, wide).1.min(39.0);
    let top = y + (row.h - lines - 21.0) / 2.0;
    canvas.text(name, Rect::new(x, top, wide, 39.0), look, TEXT);
    let mut about_x = x;
    if watched {
        canvas.text(DONE, Rect::new(x, top + lines + 5.0, 16.0, 16.0), icon(12), ACCENT);
        about_x += 18.0;
    }
    canvas.text(about, Rect::new(about_x, top + lines + 2.0, wide, 18.0), font(13), SOFT);
    app.zones.push((row, action));
    y + SIDE_ROW
}

/// the controls. one that has no room is empty and lies outside the bar
#[derive(Default)]
pub struct BarPlaces {
    pub play: Rect,
    pub back: Rect,
    pub forward: Rect,
    pub intro: Rect,
    pub line: Rect,
    /// where you are, how long it is and its resolution, or the name of what the mouse is on
    pub words: Rect,
    pub speaker: Rect,
    pub volume: Rect,
    pub tracks: Rect,
    pub options: Rect,
    pub mini: Rect,
    pub full: Rect,
    pub close: Rect,
}

/// what fits: the narrower the bar, the fewer. `intro`: there is one to skip now
pub fn bar_places((width, height): (f32, f32), small: bool, intro: bool) -> BarPlaces {
    let (mut left, mut right) = (0.0, width);
    let mut from_left = |wide: f32, least: f32| {
        if width < least {
            return Rect::new(-1.0, 0.0, 0.0, 0.0);
        }
        left += wide;
        Rect::new(left - wide, 0.0, wide, height)
    };
    let mut from_right = |wide: f32, least: f32| {
        if width < least {
            return Rect::new(-1.0, 0.0, 0.0, 0.0);
        }
        right -= wide;
        Rect::new(right, 0.0, wide, height)
    };
    const NEVER: f32 = f32::MAX;
    // the button takes its room from the ones that matter least
    let taken = if intro { 108.0 } else { 0.0 };
    let play = from_left(50.0, 0.0);
    let back = from_left(40.0, if small { 340.0 } else { 400.0 });
    let forward = from_left(40.0, if small { 340.0 } else { 400.0 });
    let intro = from_left(108.0, if intro { 560.0 } else { NEVER });
    // the small window has only the few that matter there
    let close = from_right(46.0, if small { 0.0 } else { NEVER });
    let full = from_right(50.0, if small { NEVER } else { 0.0 });
    let mini = from_right(42.0, 0.0);
    let options = from_right(42.0, if small { NEVER } else { 0.0 });
    let tracks = from_right(42.0, if small { NEVER } else { 0.0 });
    let volume = from_right(80.0, if small { NEVER } else { 700.0 + taken });
    let speaker = from_right(34.0, if small { NEVER } else { 460.0 });
    // the resolution only gets room where the timeline stays long enough
    let words = from_right(
        if width < 740.0 + taken {
            150.0
        } else if width < 860.0 + taken {
            195.0
        } else {
            250.0
        },
        if small { NEVER } else { 580.0 + taken },
    );
    let line = Rect::new(left + 12.0, 0.0, (right - left - 28.0).max(0.0), height);
    BarPlaces {
        play,
        back,
        forward,
        intro,
        line,
        words,
        speaker,
        volume,
        tracks,
        options,
        mini,
        full,
        close,
    }
}

/// where the picture above the timeline goes: over the mouse, but never past the ends of the controls
pub fn still_place(bar: Rect, x: f32, picture: (f32, f32)) -> Rect {
    let (w, h) = (picture.0 + STILL_EDGE * 2.0, picture.1 + STILL_EDGE + STILL_WORDS);
    let left = (x - w / 2.0).min(bar.right() - w - 8.0).max(bar.x + 8.0);
    Rect::new(left, bar.y - h - 6.0, w, h)
}

pub fn draw_still(canvas: &mut Canvas, picture: Option<&ID2D1Bitmap>, time: f64) {
    let (w, h) = canvas.area();
    canvas.clear(PANEL);
    if let Some(picture) = picture {
        canvas.draw_picture(
            picture,
            Rect::new(
                STILL_EDGE,
                STILL_EDGE,
                w - STILL_EDGE * 2.0,
                h - STILL_EDGE - STILL_WORDS,
            ),
            0.0,
            1.0,
        );
    }
    let words = clock(time);
    let wide = canvas.measure(&words, font(13).bold(), w).0;
    canvas.text(
        &words,
        Rect::new(((w - wide) / 2.0).round(), h - STILL_WORDS + 3.0, wide + 2.0, 20.0),
        font(13).bold(),
        TEXT,
    );
}

pub fn draw_bar(app: &App, canvas: &mut Canvas) {
    let Some(player) = &app.player else { return };
    let area = canvas.area();
    let middle = area.1 / 2.0;
    if player.mode == Mode::Clip {
        canvas.clear(if app.bar_mouse.0 >= 0.0 { RAISED } else { BACK });
        let sign = if player.clip_sound { SPEAKER } else { SILENT };
        return canvas.text(
            sign,
            Rect::new(area.0 / 2.0 - 8.0, middle - 8.0, 20.0, 20.0),
            icon(16),
            TEXT,
        );
    }
    let intro = player.intro_end().is_some();
    let places = bar_places(area, app.mini, intro);
    let mouse = app.bar_mouse;
    let over = |place: Rect| place.w > 0.0 && place.holds(mouse.0, mouse.1);
    canvas.clear(BACK);
    let sign = |canvas: &mut Canvas, place: Rect, text: &str, size: u16| {
        if place.w > 0.0 {
            let half = size as f32 / 2.0;
            let rgb = if over(place) { ACCENT } else { TEXT };
            canvas.text(
                text,
                Rect::new(
                    place.x + (place.w / 2.0 - half).round(),
                    middle - half,
                    size as f32 + 4.0,
                    size as f32 + 4.0,
                ),
                icon(size),
                rgb,
            );
        }
    };
    sign(canvas, places.play, if player.paused { PLAY } else { PAUSE }, 20);
    sign(canvas, places.back, BACK_10, 20);
    // windows has no sign for ten seconds forward: this is the arrow of its 30 above the number of the other one
    let forward = places.forward;
    let seam = (middle - 1.0).round();
    canvas.start_clip(Rect { h: seam, ..forward });
    sign(canvas, forward, FORWARD_30, 20);
    canvas.stop_clip();
    canvas.start_clip(Rect {
        y: seam,
        h: area.1 - seam,
        ..forward
    });
    sign(canvas, forward, BACK_10, 20);
    canvas.stop_clip();
    if places.intro.w > 0.0 {
        let pill = Rect::new(places.intro.x + 6.0, middle - 14.0, places.intro.w - 10.0, 28.0);
        canvas.round(pill, 14.0, if over(places.intro) { ACCENT } else { TEXT });
        canvas.text(
            "Skip intro",
            Rect::new(pill.x + 16.0, middle - 9.0, pill.w - 18.0, 20.0),
            font(13).bold(),
            BACK,
        );
    }

    let line = places.line;
    let share = app
        .dragging
        .unwrap_or(if player.duration > 0.0 {
            (player.position / player.duration) as f32
        } else {
            0.0
        })
        .clamp(0.0, 1.0);
    canvas.round(Rect::new(line.x, middle - 2.0, line.w, 4.0), 2.0, 0x3a3a42);
    canvas.round(
        Rect::new(line.x, middle - 2.0, (line.w * share).max(4.0), 4.0),
        2.0,
        ACCENT,
    );
    canvas.round(
        Rect::new(line.x + line.w * share - 7.0, middle - 7.0, 14.0, 14.0),
        7.0,
        TEXT,
    );
    sign(canvas, places.mini, if app.mini { LARGER } else { MINI }, 18);
    sign(canvas, places.close, CLOSE, 16);

    // the words name what the mouse is on, so nobody has to guess what a sign means
    let named = [
        (places.back, "Back 10 seconds"),
        (places.forward, "Forward 10 seconds"),
        (places.speaker, if player.muted { "Sound on" } else { "Sound off" }),
        (
            places.volume,
            if over(places.volume) && player.at_receiver() {
                "Your receiver sets this"
            } else {
                "Volume"
            },
        ),
        (places.tracks, "Subtitles and sound"),
        (places.options, "Speed and sharpness"),
        (places.mini, "Small window"),
        (places.full, if app.full { "Leave full screen" } else { "Full screen" }),
    ];
    let words = if app.dragging.is_none() && over(line) {
        clock(player.duration * ((mouse.0 - line.x) / line.w) as f64)
    } else if let Some((_, name)) = named.iter().find(|(place, _)| over(*place)) {
        name.to_string()
    } else if !player.showing {
        "Loading\u{2026}".into()
    } else {
        let speed = if player.speed == 1.0 {
            String::new()
        } else {
            format!(" \u{b7} {}\u{d7}", player.speed)
        };
        let mut told = format!(
            "{} / {}{speed}",
            clock(player.duration * share as f64),
            clock(player.duration)
        );
        // as much about the picture as fits
        for whole in [true, false] {
            let Some(resolution) = player.upscaling().resolution(whole) else {
                break;
            };
            let longer = format!("{told} \u{b7} {resolution}");
            if canvas.measure(&longer, font(13), 1000.0).0 <= places.words.w - 4.0 {
                told = longer;
                break;
            }
        }
        told
    };
    canvas.text(
        &words,
        Rect::new(places.words.x + 2.0, middle - 9.0, places.words.w - 4.0, 20.0),
        font(13),
        SOFT,
    );

    let volume = places.volume;
    sign(
        canvas,
        places.speaker,
        if player.volume > 0.0 && !player.muted {
            SPEAKER
        } else {
            SILENT
        },
        16,
    );
    if volume.w > 0.0 {
        let level = if player.muted {
            0.0
        } else {
            (player.volume / 100.0) as f32
        };
        canvas.round(
            Rect::new(volume.x + 4.0, middle - 2.0, volume.w - 12.0, 4.0),
            2.0,
            0x3a3a42,
        );
        canvas.round(
            Rect::new(volume.x + 4.0, middle - 2.0, ((volume.w - 12.0) * level).max(4.0), 4.0),
            2.0,
            TEXT,
        );
    }
    sign(canvas, places.tracks, TRACKS, 18);
    sign(canvas, places.options, OPTIONS, 17);
    sign(canvas, places.full, if app.full { SMALL } else { FULL }, 18);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controls_never_overlap_whatever_the_width() {
        for width in 240..2600 {
            for (small, intro) in [(true, false), (true, true), (false, false), (false, true)] {
                if !small && width < 350 {
                    continue; // the window doesn't get that narrow
                }
                let p = bar_places((width as f32, BAR), small, intro);
                let row = [
                    p.play, p.back, p.forward, p.intro, p.line, p.words, p.speaker, p.volume, p.tracks, p.options,
                    p.mini, p.full, p.close,
                ];
                let row: Vec<Rect> = row.into_iter().filter(|place| place.w > 0.0).collect();
                assert!(p.line.w >= 60.0, "{width} {small} {intro}: {}", p.line.w);
                assert!(
                    row.windows(2).all(|two| two[0].right() <= two[1].x),
                    "{width} {small} {intro}"
                );
                assert!(row.last().unwrap().right() <= width as f32);
            }
        }
    }
}
