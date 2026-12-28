//! what the window shows: dark, quiet pages of pictures, and a watch page with the list beside the video
mod bar;
mod card;
mod connecting;
mod downloading;
mod episodes;
mod home;
mod live;
mod prefs;
mod space;
mod strip;
mod title;

use crate::app::{App, Do, View};
use crate::gfx::{Canvas, Rect, font, icon};
use crate::library::Shelf;
pub use bar::{BarPlaces, Extra, bar_places, draw_bar, draw_still, still_place};
use card::card;
pub use card::{card_picture, card_place};
use connecting::nas;
use downloading::{programs, sources, vpn};
use home::{films_of, grid, home};
use space::space;
use title::watch;

pub const BACK: u32 = 0x0e0e11;
const PANEL: u32 = 0x1b1b20;
const RAISED: u32 = 0x2b2b32;
const TEXT: u32 = 0xf4f4f6;
const SOFT: u32 = 0xa2a2ad;
const FAINT: u32 = 0x5c5c67;
const ACCENT: u32 = 0xffb224;
const ALERT: u32 = 0xff8a7a;
/// how far the header reaches
pub const TOP: f32 = 76.0;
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
const ROUND: f32 = 10.0;
/// seconds a picture takes to fade in, and a page
const FADE: f32 = 0.22;
/// how strong the picture of a title is that isn't on this pc
const FAINT_ART: f32 = 0.35;
const TURN: f32 = 0.16;
/// seconds a preview card takes to open
pub const GROW: f32 = 0.18;
// signs in windows' icon fonts
const PLAY: &str = "\u{f5b0}";
const SEARCH: &str = "\u{e721}";
const GET: &str = "\u{e896}";
const ADD: &str = "\u{e710}";
const FOLDER: &str = "\u{e8b7}";
const DONE: &str = "\u{e73e}";
const WARNING: &str = "\u{e7ba}";
const OPTIONS: &str = "\u{e713}";
const BEFORE: &str = "\u{e72b}";
/// the last one is only there while there are channels
pub const TABS: [(&str, View); 5] = [
    ("Home", View::Home),
    ("Movies", View::Shelf(Shelf::Movies)),
    ("Shows", View::Shelf(Shelf::Shows)),
    ("Anime", View::Shelf(Shelf::Anime)),
    ("Live TV", View::Live),
];
/// what can light up under the mouse; the number of the thing itself is added
const GLOW_TAB: u64 = 1 << 32;
const GLOW_BUTTON: u64 = 5 << 32;
const GLOW_SETTING: u64 = 7 << 32;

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

/// how wide the strip at each side of the window is that the arrows of a row are in. no title that is whole and no
/// preview reaches into it
fn side(width: f32) -> f32 {
    if column(width).0 > EDGE * 2.0 { 60.0 } else { EDGE }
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
    for strip in app.strips.values_mut() {
        (strip.top, strip.bottom) = (0.0, 0.0);
    }
    canvas.clear(BACK);
    if app.live_words().is_some() && (app.mini || app.full) {
        return live::starting(app, canvas, Rect::new(0.0, 0.0, area.0, area.1));
    }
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
        View::Live => live::live(app, canvas, area),
        View::Tunarr => live::source(app, canvas, area),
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
        if view == View::Live && app.live.channels.is_empty() {
            continue;
        }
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
