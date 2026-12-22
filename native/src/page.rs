//! what the window shows: a plain white page of pictures and blue links, and a watch page with the list beside it
use crate::app::{App, Do, View};
use crate::gfx::{Canvas, Font, Rect, font};
use crate::library::{Kind, Library, Shelf};
use crate::player::Mode;

pub const WHITE: u32 = 0xffffff;
pub const INK: u32 = 0x111111;
const LINK: u32 = 0x0033cc;
const SOFT: u32 = 0x666666;
const LINE: u32 = 0xcccccc;
const PALE: u32 = 0xf2f2f2;
pub const RED: u32 = 0xcc0000;

const TOP: f32 = 64.0;
const EDGE: f32 = 28.0;
const WIDEST: f32 = 1320.0;
const GAP: f32 = 18.0;
const CELL: f32 = 214.0;
/// room under a picture for a title of two lines and one grey line
const CAPTION: f32 = 58.0;
pub const BAR: f32 = 40.0;
const FADE: f32 = 0.15;

pub const TABS: [(&str, View); 4] = [
    ("Home", View::Home),
    ("Movies", View::Shelf(Shelf::Movies)),
    ("Shows", View::Shelf(Shelf::Shows)),
    ("Anime", View::Shelf(Shelf::Anime)),
];

pub fn clock(seconds: f64) -> String {
    let s = seconds.max(0.0) as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

/// where everything sits sideways: (left edge, usable width)
fn column(width: f32) -> (f32, f32) {
    let usable = (width - EDGE * 2.0).min(WIDEST);
    ((width - usable) / 2.0, usable)
}

/// the picture's place on a watch page
pub fn video_place(area: (f32, f32)) -> Rect {
    let (left, usable) = column(area.0);
    let width = (usable * 0.64).min((area.1 - TOP - 230.0).max(200.0) * 16.0 / 9.0);
    Rect::new(left, TOP + 16.0, width.floor(), (width * 9.0 / 16.0).floor())
}

pub fn draw(app: &mut App, canvas: &mut Canvas) {
    let area = canvas.area();
    app.zones.clear();
    canvas.clear(WHITE);
    let height = match app.view.clone() {
        View::Home => home(app, canvas, area),
        View::Shelf(shelf) => {
            let list = app.library.shelf(shelf);
            grid(app, canvas, area, &list, "Nothing here yet.")
        }
        View::Search => {
            let list = app.library.search(&app.query);
            let nothing = format!("Nothing called \"{}\" in your library.", app.query);
            grid(app, canvas, area, &list, &nothing)
        }
        View::Title(title) => watch(app, canvas, area, title),
    };
    app.deepest = (height - area.1).max(0.0);
    header(app, canvas, area);
}

fn header(app: &mut App, canvas: &mut Canvas, area: (f32, f32)) {
    canvas.fill(Rect::new(0.0, 0.0, area.0, TOP), WHITE);
    canvas.fill(Rect::new(0.0, TOP - 1.0, area.0, 1.0), LINE);
    // whatever scrolled under the header can't be clicked
    app.zones.retain(|(rect, _)| rect.bottom() > TOP);
    let (left, usable) = column(area.0);
    canvas.text("Atlas", Rect::new(left, 17.0, 90.0, 34.0), font(26).bold(), INK);
    canvas.fill(Rect::new(left, 47.0, 66.0, 3.0), RED);
    app.zones.push((Rect::new(left, 10.0, 80.0, 44.0), Do::Go(View::Home)));
    let mut x = left + 104.0;
    for (name, view) in TABS {
        let here = app.view == view;
        let look = if here { font(15).bold() } else { font(15) };
        let width = canvas.measure(name, look, 200.0).0;
        let zone = Rect::new(x - 8.0, 12.0, width + 16.0, 40.0);
        link(app, canvas, name, Rect::new(x, 24.0, width + 2.0, 20.0), zone, look, if here { INK } else { LINK });
        app.zones.push((zone, Do::Go(view)));
        x += width + 26.0;
    }
    let wide = (left + usable - x - 10.0).clamp(140.0, 340.0);
    let field = Rect::new(left + usable - wide, 17.0, wide, 30.0);
    let typing = app.view == View::Search;
    canvas.outline(field, if typing { SOFT } else { LINE });
    let inside = Rect::new(field.x + 9.0, field.y + 6.0, field.w - 18.0, 19.0);
    if typing {
        canvas.text(&app.query.clone(), inside, font(15), INK);
        let end = canvas.measure(&app.query, font(15), 1000.0).0.min(inside.w);
        canvas.fill(Rect::new(inside.x + end + 1.0, inside.y, 1.0, 18.0), INK);
    } else {
        canvas.text("Type to search", inside, font(15), 0x8a8a8a);
    }
    app.zones.push((field, Do::Search));
}

/// blue text that is underlined under the mouse, like a link always was
fn link(app: &App, canvas: &mut Canvas, text: &str, rect: Rect, zone: Rect, look: Font, rgb: u32) {
    canvas.text(text, rect, look, rgb);
    if zone.holds(app.mouse.0, app.mouse.1) {
        let width = canvas.measure(text, look, rect.w).0.min(rect.w);
        canvas.fill(Rect::new(rect.x, rect.y + look.size as f32 + 2.0, width, 1.0), rgb);
    }
}

fn home(app: &mut App, canvas: &mut Canvas, area: (f32, f32)) -> f32 {
    let (_, usable) = column(area.0);
    let across = columns(usable);
    let mut y = TOP + 20.0 - app.scroll;
    if !app.loaded {
        return 0.0;
    }
    if app.library.items.is_empty() {
        let (left, usable) = column(area.0);
        canvas.text("There is nothing to watch yet.", Rect::new(left, y, usable, 30.0), font(20).bold(), INK);
        return 0.0;
    }
    let carry_on = app.library.carry_on(across);
    let recommended = app.taste.recommend(&app.library, across * 3);
    let newest = app.library.newest(across * 2);
    for (heading, list) in [("Continue watching", carry_on), ("Recommended for you", recommended), ("New in your library", newest)] {
        if !list.is_empty() {
            y = row_heading(canvas, area, y, heading);
            y = cells(app, canvas, area, y, &list) + 14.0;
        }
    }
    y + app.scroll + EDGE
}

fn row_heading(canvas: &mut Canvas, area: (f32, f32), y: f32, heading: &str) -> f32 {
    let (left, usable) = column(area.0);
    canvas.text(heading, Rect::new(left, y, usable, 24.0), font(18).bold(), INK);
    y + 32.0
}

fn grid(app: &mut App, canvas: &mut Canvas, area: (f32, f32), list: &[usize], nothing: &str) -> f32 {
    let y = TOP + 22.0 - app.scroll;
    if list.is_empty() && app.loaded {
        let (left, usable) = column(area.0);
        canvas.text(nothing, Rect::new(left, y, usable, 24.0), font(16), SOFT);
        return 0.0;
    }
    cells(app, canvas, area, y, list) + app.scroll + EDGE
}

fn columns(usable: f32) -> usize {
    (((usable + GAP) / (CELL + GAP)).floor() as usize).max(1)
}

fn cells(app: &mut App, canvas: &mut Canvas, area: (f32, f32), top: f32, list: &[usize]) -> f32 {
    let (left, usable) = column(area.0);
    let across = columns(usable);
    let width = ((usable - GAP * (across - 1) as f32) / across as f32).floor();
    let height = (width * 9.0 / 16.0).floor() + CAPTION + GAP;
    for (n, item) in list.iter().enumerate() {
        let x = left + (n % across) as f32 * (width + GAP);
        let y = top + (n / across) as f32 * height;
        if y + height > 0.0 && y < area.1 {
            cell(app, canvas, Rect::new(x, y, width, height - GAP), *item);
        }
    }
    top + list.len().div_ceil(across) as f32 * height
}

fn cell(app: &mut App, canvas: &mut Canvas, place: Rect, index: usize) {
    let picture = Rect::new(place.x, place.y, place.w, place.h - CAPTION);
    let item = &app.library.items[index];
    let (art, kind, runtime) = (item.art.clone(), item.kind, item.runtime);
    let (name, about) = caption(&app.library, index);
    thumbnail(app, canvas, picture, index, &art);
    if kind != Kind::Series && runtime > 0.0 {
        let text = clock(runtime);
        let width = canvas.measure(&text, font(12).bold(), 100.0).0 + 8.0;
        let tag = Rect::new(picture.right() - width - 4.0, picture.bottom() - 21.0, width, 17.0);
        canvas.fill(tag, INK);
        canvas.text(&text, Rect::new(tag.x + 4.0, tag.y + 2.0, width, 15.0), font(12).bold(), WHITE);
    }
    let look = font(14).bold().wrap();
    let lines = canvas.measure(&name, look, place.w).1.min(34.0);
    let over = place.holds(app.mouse.0, app.mouse.1);
    canvas.text(&name, Rect::new(place.x, picture.bottom() + 6.0, place.w, 34.0), look, if over { RED } else { LINK });
    canvas.text(&about, Rect::new(place.x, picture.bottom() + 8.0 + lines, place.w, 16.0), font(12), SOFT);
    app.zones.push((place, Do::Open(index)));
}

fn thumbnail(app: &mut App, canvas: &mut Canvas, picture: Rect, index: usize, art: &str) {
    canvas.fill(picture, PALE);
    if let Some(shown) = app.art.get(art, (CELL * 1.25 * canvas.scale) as u32) {
        let age = shown.since.elapsed().as_secs_f32();
        canvas.draw_picture(&shown.picture, picture, (age / FADE).min(1.0));
        app.moving |= age < FADE;
    }
    canvas.outline(picture, LINE);
    let watched = app.library.watched(index);
    let runtime = app.library.items[index].runtime;
    if watched.position > 0.0 && runtime > 0.0 {
        let done = Rect::new(picture.x, picture.bottom() - 4.0, picture.w, 4.0);
        canvas.fill(done, LINE);
        canvas.fill(Rect { w: done.w * (watched.position / runtime).min(1.0) as f32, ..done }, RED);
    }
}

fn episode_name(library: &Library, index: usize) -> String {
    let item = &library.items[index];
    format!("Season {}, episode {}: {}", item.season, item.episode, item.name)
}

/// the blue line and the grey line under a picture
fn caption(library: &Library, index: usize) -> (String, String) {
    let item = &library.items[index];
    match item.kind {
        Kind::Episode => (item.series_name.clone(), format!("S{} E{} · {}", item.season, item.episode, item.name)),
        Kind::Movie => (item.name.clone(), year(item.year)),
        Kind::Series => {
            let count = library.episodes(index).len();
            let count = format!("{count} episode{}", if count == 1 { "" } else { "s" });
            (item.name.clone(), if item.year > 0 { format!("{} · {count}", item.year) } else { count })
        }
    }
}

fn year(year: i64) -> String {
    if year > 0 { year.to_string() } else { String::new() }
}

fn button(app: &mut App, canvas: &mut Canvas, x: f32, y: f32, text: &str, action: Do) -> f32 {
    let width = canvas.measure(text, font(16).bold(), 400.0).0 + 52.0;
    let place = Rect::new(x, y, width, 38.0);
    let over = place.holds(app.mouse.0, app.mouse.1);
    canvas.round(place, 3.0, if over { 0xe00000 } else { RED });
    let (cx, cy) = (x + 17.0, y + 19.0);
    canvas.shape(&[(cx, cy - 7.0), (cx + 12.0, cy), (cx, cy + 7.0)], WHITE);
    canvas.text(text, Rect::new(x + 37.0, y + 10.0, width, 20.0), font(16).bold(), WHITE);
    app.zones.push((place, action));
    width
}

fn watch(app: &mut App, canvas: &mut Canvas, area: (f32, f32), title: usize) -> f32 {
    let video = video_place(area);
    let (left, usable) = column(area.0);
    let current = app.current;
    let film = app.player.as_ref().is_some_and(|p| p.mode == Mode::Film && p.item == current);

    // the picture itself is mpv's; until its first frame the artwork stands in
    let art = app.library.items[current].art.clone();
    canvas.fill(video, if film { 0 } else { PALE });
    if !film && let Some(shown) = app.art.get(&art, (CELL * 1.25 * canvas.scale) as u32) {
        canvas.draw_picture(&shown.picture, video, 1.0);
    }
    canvas.outline(video, LINE);
    app.zones.push((video, Do::Video));

    let mut y = video.bottom() + if film { BAR } else { 0.0 } + 16.0;
    let item = app.library.items[title].clone();
    canvas.text(&item.name, Rect::new(left, y, video.w, 30.0), font(24).bold(), INK);
    y += 32.0;
    let playing = &app.library.items[current];
    let mut facts = vec![year(item.year), item.age.clone()];
    if playing.runtime > 0.0 {
        facts.push(format!("{} min", (playing.runtime / 60.0).round()));
    }
    facts.extend(item.genres.iter().take(3).cloned());
    facts.retain(|fact| !fact.is_empty());
    canvas.text(&facts.join(" · "), Rect::new(left, y, video.w, 18.0), font(14), SOFT);
    y += 26.0;
    if playing.kind == Kind::Episode {
        let name = episode_name(&app.library, current);
        canvas.text(&name, Rect::new(left, y, video.w, 20.0), font(15).bold(), INK);
        y += 26.0;
    }
    if !app.notice.is_empty() {
        canvas.text(&app.notice.clone(), Rect::new(left, y, video.w, 20.0), font(15).bold(), RED);
        y += 26.0;
    }

    let next = app.library.after(current);
    let credits = app.player.as_ref().is_some_and(|p| p.in_credits);
    if let (true, Some(next)) = (credits, next) {
        let name = format!("Next: {}", episode_name(&app.library, next));
        canvas.text(&name, Rect::new(left, y + 2.0, video.w, 20.0), font(15), INK);
        y += 28.0;
        button(app, canvas, left, y, "Play it now", Do::Play(next, false));
        y += 52.0;
    } else if !film {
        let at = app.library.watched(current).position;
        let text = if at > 0.0 { format!("Resume at {}", clock(at)) } else { "Play".to_string() };
        let width = button(app, canvas, left, y, &text, Do::Play(current, false));
        if at > 0.0 {
            let again = Rect::new(left + width + 18.0, y + 11.0, 160.0, 18.0);
            let zone = Rect::new(again.x - 6.0, y, 150.0, 38.0);
            link(app, canvas, "Start from the beginning", again, zone, font(14), LINK);
            app.zones.push((zone, Do::Play(current, true)));
        }
        y += 52.0;
    }
    let about = &app.library.items[current].overview;
    let about = if about.is_empty() { item.overview.clone() } else { about.clone() };
    canvas.text(&about, Rect::new(left, y, video.w, (area.1 - y - 12.0).max(0.0)), font(14).wrap(), INK);

    let side = video.right() + 26.0;
    let list = Rect::new(side, TOP, left + usable - side, area.1 - TOP);
    let mut inner = 0.0;
    canvas_clip(app, canvas, list, |app, canvas| {
        inner = if item.kind == Kind::Series { episodes(app, canvas, list, title) } else { more_like_it(app, canvas, list, title) };
    });
    inner
}

/// draws a scrolling column; its links only count where they can be seen
fn canvas_clip(app: &mut App, canvas: &mut Canvas, rect: Rect, draw: impl FnOnce(&mut App, &mut Canvas)) {
    let before = app.zones.len();
    canvas.start_clip(rect);
    draw(app, canvas);
    canvas.stop_clip();
    for (zone, _) in &mut app.zones[before..] {
        let bottom = zone.bottom().min(rect.bottom());
        zone.y = zone.y.max(rect.y);
        zone.h = (bottom - zone.y).max(0.0);
    }
}

fn season_name(season: i64) -> String {
    if season == 0 { "Specials".into() } else { format!("Season {season}") }
}

fn episodes(app: &mut App, canvas: &mut Canvas, list: Rect, series: usize) -> f32 {
    let all = app.library.episodes(series).to_vec();
    let mut seasons: Vec<i64> = all.iter().map(|e| app.library.items[*e].season).collect();
    seasons.dedup();
    seasons.sort_by_key(|season| if *season == 0 { i64::MAX } else { *season });
    let mut y = list.y + 18.0 - app.scroll;
    let mut x = list.x;
    for season in seasons {
        let here = season == app.season;
        let look = if here { font(14).bold() } else { font(14) };
        let name = season_name(season);
        let width = canvas.measure(&name, look, 200.0).0;
        if x + width > list.right() && x > list.x {
            x = list.x;
            y += 26.0;
        }
        let zone = Rect::new(x - 5.0, y - 4.0, width + 10.0, 26.0);
        link(app, canvas, &name, Rect::new(x, y, width + 2.0, 18.0), zone, look, if here { INK } else { LINK });
        app.zones.push((zone, Do::Season(season)));
        x += width + 18.0;
    }
    y += 32.0;
    let shown: Vec<usize> = all.into_iter().filter(|e| app.library.items[*e].season == app.season).collect();
    for episode in shown {
        let item = &app.library.items[episode];
        let name = format!("{}. {}", item.episode, item.name);
        let watched = app.library.watched(episode);
        let mut about = clock(item.runtime);
        if watched.played {
            about.push_str(" · Watched");
        }
        y = side_row(app, canvas, list, y, episode, &name, &about, Do::Play(episode, false));
    }
    y + app.scroll + EDGE
}

fn more_like_it(app: &mut App, canvas: &mut Canvas, list: Rect, film: usize) -> f32 {
    let mut y = list.y + 18.0 - app.scroll;
    let related = app.taste.beside(&app.library, film, 20);
    if !related.is_empty() {
        canvas.text("Recommended", Rect::new(list.x, y, list.w, 20.0), font(15).bold(), INK);
        y += 30.0;
    }
    for other in related {
        let (name, about) = caption(&app.library, other);
        y = side_row(app, canvas, list, y, other, &name, &about, Do::Open(other));
    }
    y + app.scroll + EDGE
}

#[allow(clippy::too_many_arguments)]
fn side_row(app: &mut App, canvas: &mut Canvas, list: Rect, y: f32, index: usize, name: &str, about: &str, action: Do) -> f32 {
    const HEIGHT: f32 = 84.0;
    if y + HEIGHT < list.y || y > list.bottom() {
        return y + HEIGHT; // out of sight: nothing to draw, no picture to load
    }
    let row = Rect::new(list.x, y, list.w, HEIGHT);
    let over = row.holds(app.mouse.0, app.mouse.1);
    if index == app.current {
        canvas.fill(row, PALE);
    }
    let picture = Rect::new(row.x + 6.0, y + 6.0, 128.0, 72.0);
    let art = app.library.items[index].art.clone();
    thumbnail(app, canvas, picture, index, &art);
    let x = picture.right() + 12.0;
    let look = font(14).bold().wrap();
    let lines = canvas.measure(name, look, row.right() - x - 6.0).1.min(34.0);
    canvas.text(name, Rect::new(x, y + 8.0, row.right() - x - 6.0, 34.0), look, if over { RED } else { LINK });
    canvas.text(about, Rect::new(x, y + 12.0 + lines, row.right() - x - 6.0, 16.0), font(12), SOFT);
    app.zones.push((row, action));
    y + HEIGHT
}

/// the controls: play, where you are, sound, subtitles, full screen
pub struct BarPlaces {
    pub play: Rect,
    pub line: Rect,
    pub volume: Rect,
    pub tracks: Rect,
    pub full: Rect,
}

pub fn bar_places(area: (f32, f32)) -> BarPlaces {
    let (w, h) = area;
    let full = Rect::new(w - 44.0, 0.0, 44.0, h);
    let tracks = Rect::new(full.x - 86.0, 0.0, 86.0, h);
    let volume = Rect::new(tracks.x - 104.0, 0.0, 96.0, h);
    BarPlaces { play: Rect::new(0.0, 0.0, 46.0, h), line: Rect::new(56.0, 0.0, volume.x - 56.0 - 116.0, h), volume, tracks, full }
}

pub fn draw_bar(app: &App, canvas: &mut Canvas) {
    let Some(player) = &app.player else { return };
    let area = canvas.area();
    let middle = area.1 / 2.0;
    let places = bar_places(area);
    canvas.clear(PALE);
    canvas.fill(Rect::new(0.0, area.1 - 1.0, area.0, 1.0), LINE);
    let x = places.play.x + 17.0;
    if player.paused {
        canvas.shape(&[(x, middle - 8.0), (x + 14.0, middle), (x, middle + 8.0)], INK);
    } else {
        canvas.fill(Rect::new(x, middle - 8.0, 4.5, 16.0), INK);
        canvas.fill(Rect::new(x + 8.5, middle - 8.0, 4.5, 16.0), INK);
    }
    let line = places.line;
    let share = app.dragging.unwrap_or(if player.duration > 0.0 { (player.position / player.duration) as f32 } else { 0.0 }).clamp(0.0, 1.0);
    canvas.fill(Rect::new(line.x, middle - 3.0, line.w, 6.0), LINE);
    canvas.fill(Rect::new(line.x, middle - 3.0, line.w * share, 6.0), RED);
    canvas.fill(Rect::new(line.x + line.w * share - 3.0, middle - 8.0, 6.0, 16.0), INK);
    let time = format!("{} / {}", clock(player.duration * share as f64), clock(player.duration));
    canvas.text(&time, Rect::new(line.right() + 12.0, middle - 8.0, 108.0, 16.0), font(12), INK);
    // a wedge that fills up says volume without a word
    let v = places.volume;
    let level = (player.volume / 100.0) as f32;
    let (low, high, wide) = (middle + 7.0, middle - 7.0, v.w - 16.0);
    canvas.shape(&[(v.x + 8.0, low), (v.x + 8.0 + wide, low), (v.x + 8.0 + wide, high)], LINE);
    if level > 0.0 {
        canvas.shape(&[(v.x + 8.0, low), (v.x + 8.0 + wide * level, low), (v.x + 8.0 + wide * level, low - (low - high) * level)], INK);
    }
    canvas.text("Subtitles", Rect::new(places.tracks.x + 12.0, middle - 8.0, 70.0, 18.0), font(14), LINK);
    let f = Rect::new(places.full.x + 13.0, middle - 7.0, 18.0, 14.0);
    canvas.outline(f, INK);
    canvas.fill(Rect::new(f.x, f.y, f.w, 3.0), INK);
}
