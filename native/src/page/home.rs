//! the first page and every other one that shows titles side by side
use super::strip::strip;
use super::{
    ACCENT, CAPTION, CELL, EDGE, FADE, FAINT_ART, FOLDER, GAP, GET, PANEL, RAISED, ROUND, SOFT, TEXT, TOP, button,
    column, length, mix, quiet_button,
};
use crate::app::{App, Do, View};
use crate::gfx::{Canvas, Rect, font, icon};
use crate::library::{Kind, Library};
use crate::rows::CONTINUE;
use std::collections::HashSet;

const GLOW_CELL: u64 = 2 << 32;
/// an arrow to the right
const GO: &str = "\u{e72a}";

pub(super) fn home(app: &mut App, canvas: &mut Canvas, area: (f32, f32)) -> f32 {
    let (left, usable) = column(area.0);
    let mut y = TOP + 6.0 - app.scroll;
    if !app.loaded {
        return 0.0;
    }
    y = nearby(app, canvas, left, y, usable);
    if app.library.items.iter().all(|item| item.missing) {
        y = first_start(app, canvas, left, y, usable);
    }
    let coming: Vec<usize> = app
        .on_its_way()
        .filter_map(|one| app.library.find(&one.item.id))
        .collect();
    if !coming.is_empty() {
        y = heading(canvas, left, y, usable, "Downloading");
        y = strip(app, canvas, area, y, "Downloading", &coming, false) + 16.0;
    }
    // what somebody is in the middle of, what they could get, what is here, and then more to get
    let (here, offers) = (app.rows(), app.offers());
    let going = usize::from(here.first().is_some_and(|row| row.name == CONTINUE));
    let first = offers.len().min(1);
    for row in here[..going]
        .iter()
        .chain(&offers[..first])
        .chain(&here[going..])
        .chain(&offers[first..])
    {
        y = heading(canvas, left, y, usable, &row.name);
        y = strip(app, canvas, area, y, &row.name, &row.titles, row.piled) + 16.0;
    }
    let offered: HashSet<usize> = offers.iter().flat_map(|row| row.titles.iter().copied()).collect();
    let beyond: Vec<usize> = app
        .feed
        .iter()
        .copied()
        .filter(|title| !offered.contains(title))
        .collect();
    if !beyond.is_empty() {
        y = heading(canvas, left, y, usable, "More to get");
        y = cells(app, canvas, area, y, &beyond, false) + 16.0;
    }
    y = go_on(app, canvas, Rect::new(left, y, usable, area.1));
    y + app.scroll + EDGE
}

/// a nas at home that this pc isn't connected to. until it is, everything on it looks like something to get
fn nearby(app: &mut App, canvas: &mut Canvas, left: f32, y: f32, usable: f32) -> f32 {
    let Some((place, name)) = app.nas_nearby.clone().filter(|_| app.nas_state.known.is_none()) else {
        return y;
    };
    let panel = Rect::new(left, y, usable, 132.0);
    canvas.round(panel, ROUND, PANEL);
    canvas.text(
        &format!("{name} is in your network"),
        Rect::new(left + 24.0, y + 16.0, usable - 48.0, 26.0),
        font(17).bold(),
        TEXT,
    );
    canvas.text(
        "This PC isn't connected to it, so Atlas doesn't know what you have there.",
        Rect::new(left + 24.0, y + 43.0, usable - 48.0, 22.0),
        font(14),
        SOFT,
    );
    let wide = button(app, canvas, left + 24.0, y + 76.0, GO, "Connect", Do::NasTake(place));
    quiet_button(app, canvas, left + 32.0 + wide, y + 76.0, "Not now", Do::NasNotNow);
    panel.bottom() + 24.0
}

fn heading(canvas: &mut Canvas, left: f32, y: f32, usable: f32, text: &str) -> f32 {
    canvas.text(text, Rect::new(left, y, usable, 30.0), font(20).bold(), TEXT);
    y + 40.0
}

/// the end of a list that never ends: gets the next titles while a few screens are left. `place` is where the list
/// stops, with the height of the page
pub(super) fn go_on(app: &mut App, canvas: &mut Canvas, place: Rect) -> f32 {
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
pub(super) fn films_of(app: &mut App, canvas: &mut Canvas, area: (f32, f32), set: &str) -> f32 {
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
pub(super) fn grid(
    app: &mut App,
    canvas: &mut Canvas,
    area: (f32, f32),
    list: &[usize],
    nothing: &str,
    folded: bool,
) -> f32 {
    let y = TOP + 8.0 - app.scroll;
    if list.is_empty() && app.loaded {
        let (left, usable) = column(area.0);
        canvas.text(nothing, Rect::new(left, y, usable, 26.0), font(16), SOFT);
        return 0.0;
    }
    cells(app, canvas, area, y, list, folded) + app.scroll + EDGE
}

/// how many titles fit side by side
pub(super) fn across(usable: f32) -> usize {
    (((usable + GAP) / (CELL + GAP)).floor() as usize).max(1)
}

/// width and height of a title with the words under it, so that they fill the page from edge to edge
pub(super) fn card_size(usable: f32) -> (f32, f32) {
    let across = across(usable);
    let width = ((usable - GAP * (across - 1) as f32) / across as f32).floor();
    (width, (width * 9.0 / 16.0).floor() + CAPTION)
}

fn cells(app: &mut App, canvas: &mut Canvas, area: (f32, f32), top: f32, list: &[usize], folded: bool) -> f32 {
    let (left, usable) = column(area.0);
    let across = across(usable);
    let (width, card) = card_size(usable);
    let height = card + GAP;
    for (n, item) in list.iter().enumerate() {
        let x = left + (n % across) as f32 * (width + GAP);
        let y = top + (n / across) as f32 * height;
        if y + height > 0.0 && y < area.1 {
            title_card(app, canvas, Rect::new(x, y, width, card), *item, folded);
        }
    }
    top + list.len().div_ceil(across) as f32 * height
}

/// `folded` says that a film stands for its whole series
pub(super) fn title_card(app: &mut App, canvas: &mut Canvas, place: Rect, item: usize, folded: bool) {
    let films = if folded {
        app.library.set(&app.library.items[item].set).to_vec()
    } else {
        Vec::new()
    };
    if films.len() > 1 {
        pile(app, canvas, place, &films)
    } else {
        cell(app, canvas, place, item)
    }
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

pub(super) fn thumbnail(app: &mut App, canvas: &mut Canvas, picture: Rect, index: usize, radius: f32, strength: f32) {
    canvas.round(picture, radius, PANEL);
    let art = app.library.items[index].art.clone();
    if let Some(shown) = app.art.get(&art, (picture.w * canvas.scale) as u32) {
        let age = shown.since.elapsed().as_secs_f32();
        canvas.draw_picture(&shown.picture, picture, radius, (age / FADE).min(1.0) * strength);
        app.moving |= age < FADE;
    }
}

/// a line along the bottom of a picture shows how much of the title was watched
pub(super) fn progress(app: &App, canvas: &mut Canvas, picture: Rect, index: usize) {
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

pub(super) fn episode_name(library: &Library, index: usize) -> String {
    let item = &library.items[index];
    format!("Season {}, episode {} · {}", item.season, item.episode, item.name)
}

/// the title and the quieter line under a picture
pub(super) fn caption(library: &Library, index: usize) -> (String, String) {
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

pub(super) fn year(year: i64) -> String {
    if year > 0 { year.to_string() } else { String::new() }
}
