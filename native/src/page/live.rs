//! the tv channels: what is on now and what comes next, the list beside a channel that plays, and where they come from
use super::prefs::{Pen, WORDS};
use super::{ACCENT, ALERT, BAR, EDGE, PANEL, RAISED, ROUND, SOFT, TEXT, TOP, column, mix, quiet_button, video_place};
use crate::app::{App, Do};
use crate::gfx::{Canvas, Rect, font};
use crate::live::{From, time_of};
use crate::tunarr::{self, Channel};

const GLOW_CHANNEL: u64 = 11 << 32;
const ROW: f32 = 82.0;
/// beside the picture there is only room for what is on now
const SIDE_ROW: f32 = 66.0;
const LINE: u32 = 0x3a3a42;
const LIVE: u32 = 0xd8453b;
/// how wide the part of the line is that runs across while something loads, and how long it takes
const RUNNER: f32 = 90.0;
const RUNS: f32 = 1.4;

/// every channel there is, or the one that plays with the others beside it
pub(super) fn live(app: &mut App, canvas: &mut Canvas, area: (f32, f32)) -> f32 {
    if app.is_live() {
        return beside(app, canvas, area);
    }
    let (left, usable) = column(area.0);
    let mut y = TOP + 8.0 - app.scroll;
    if !app.notice.is_empty() {
        let notice = app.notice.clone();
        canvas.text(&notice, Rect::new(left, y, usable, 22.0), font(15).bold(), ALERT);
        y += 36.0;
    }
    if app.live.channels.is_empty() {
        let words = "There are no channels right now.";
        canvas.text(words, Rect::new(left, y, usable, 22.0), font(15), SOFT);
        return 0.0;
    }
    let now = tunarr::now();
    for channel in app.live.channels.clone() {
        let row = Rect::new(left, y, usable, ROW - 6.0);
        // the names line up, and what comes next goes first when there is little room
        let (name, on) = ((usable * 0.2).clamp(150.0, 260.0), usable * 0.42);
        press(app, canvas, row, &channel, false);
        number(canvas, &channel, row.x + 18.0, y + 27.0);
        canvas.text(
            &channel.name,
            Rect::new(row.x + 64.0, y + 27.0, name, 22.0),
            font(15).bold(),
            TEXT,
        );
        let x = row.x + 64.0 + name + 20.0;
        what_is_on(canvas, &channel, Rect::new(x, y + 9.0, on, ROW), now);
        if let (_, Some(next)) = channel.on_at(now) {
            let x = x + on + 32.0;
            let wide = row.right() - x - 16.0;
            canvas.text(&time_of(next.start), Rect::new(x, y + 17.0, wide, 20.0), font(13), SOFT);
            canvas.text(&next.title, Rect::new(x, y + 36.0, wide, 22.0), font(15), SOFT);
        }
        y += ROW;
    }
    y + app.scroll + EDGE
}

fn press(app: &mut App, canvas: &mut Canvas, row: Rect, channel: &Channel, here: bool) {
    let over = row.holds(app.mouse.0, app.mouse.1) && app.mouse.1 > TOP;
    let glow = app.glow(GLOW_CHANNEL + channel.number as u64, over);
    canvas.round(row, ROUND, if here { RAISED } else { mix(PANEL, RAISED, glow) });
    app.zones.push((row, Do::Channel(channel.id.clone())));
}

fn number(canvas: &mut Canvas, channel: &Channel, x: f32, y: f32) {
    let number = channel.number.to_string();
    canvas.text(&number, Rect::new(x, y, 44.0, 22.0), font(15).bold(), SOFT);
}

/// the title, what of it, and a line that shows how much of it is over
fn what_is_on(canvas: &mut Canvas, channel: &Channel, place: Rect, now: i64) {
    let (Some(on), _) = channel.on_at(now) else {
        let place = Rect::new(place.x, place.y + 18.0, place.w, 22.0);
        return canvas.text("Nothing listed", place, font(15), SOFT);
    };
    let line = |y: f32, h: f32| Rect::new(place.x, place.y + y, place.w, h);
    canvas.text(&on.title, line(2.0, 22.0), font(15), TEXT);
    canvas.text(&on.detail, line(24.0, 20.0), font(13), SOFT);
    share(canvas, line(49.0, 4.0), on.share(now));
}

fn share(canvas: &mut Canvas, line: Rect, share: f32) {
    canvas.round(line, 2.0, LINE);
    let done = (line.w * share).max(4.0);
    canvas.round(Rect { w: done, ..line }, 2.0, ACCENT);
}

/// in the window: the picture with its channel below, and the others to choose from
fn beside(app: &mut App, canvas: &mut Canvas, area: (f32, f32)) -> f32 {
    let video = video_place(area);
    let (left, usable) = column(area.0);
    if app.live_words().is_some() {
        starting(app, canvas, video);
    } else {
        canvas.fill(video, 0);
    }
    app.zones.push((video, Do::Video));
    let now = tunarr::now();
    let playing = app
        .tuner
        .as_ref()
        .map(|tuner| tuner.channel.clone())
        .unwrap_or_default();
    let mut y = video.bottom() + BAR + 18.0;
    if let Some(channel) = app.live.channel(&playing).cloned() {
        let mut say = |canvas: &mut Canvas, words: &str, look, rgb, high: f32| {
            canvas.text(words, Rect::new(left, y, video.w, 38.0), look, rgb);
            y += high;
        };
        let (on, next) = channel.on_at(now);
        say(canvas, &channel.name, font(28).bold(), TEXT, 46.0);
        if let Some(on) = on {
            say(canvas, &on.title, font(15).bold(), TEXT, 22.0);
            say(canvas, &on.detail, font(14), SOFT, 30.0);
        }
        if let Some(next) = next {
            let words = format!("{}  {}", time_of(next.start), next.title);
            say(canvas, &words, font(14), SOFT, 24.0);
        }
    }

    let side = video.right() + 28.0;
    let list = Rect::new(side, TOP, left + usable - side, area.1 - TOP);
    canvas.start_clip(list);
    let mut y = list.y + 4.0 - app.scroll;
    for channel in app.live.channels.clone() {
        let row = Rect::new(list.x, y, list.w, SIDE_ROW - 6.0);
        press(app, canvas, row, &channel, channel.id == playing);
        number(canvas, &channel, row.x + 14.0, y + 19.0);
        let words = Rect::new(row.x + 50.0, y + 10.0, row.w - 62.0, 22.0);
        canvas.text(&channel.name, words, font(15).bold(), TEXT);
        let title = channel.on_at(now).0.map_or("Nothing listed", |on| &on.title);
        canvas.text(title, Rect { y: y + 31.0, ..words }, font(13), SOFT);
        y += SIDE_ROW;
    }
    canvas.stop_clip();
    y + app.scroll + EDGE
}

/// in the place of the picture while there is none: which channel it is, and that it is on its way
pub(super) fn starting(app: &mut App, canvas: &mut Canvas, place: Rect) {
    let Some(words) = app.live_words() else { return };
    canvas.fill(place, 0);
    let size = if place.w < 700.0 { 15 } else { 20 };
    let look = font(size).bold().wrap();
    let room = (place.w - 48.0).min(560.0);
    let (wide, high) = canvas.measure(&words, look, room);
    let middle = place.y + place.h / 2.0;
    canvas.text(
        &words,
        Rect::new(
            place.x + (place.w - wide) / 2.0,
            middle - high / 2.0 - 8.0,
            wide + 2.0,
            high + 4.0,
        ),
        look,
        TEXT,
    );
    if app.tuner.as_ref().is_some_and(|tuner| tuner.gave_up()) {
        app.zones.push((place, Do::Video)); // tries again
        return;
    }
    // nobody knows how long it takes, so the line runs across instead of filling up
    let track = Rect::new(
        place.x + (place.w - 220.0) / 2.0,
        middle + high / 2.0 + 10.0,
        220.0,
        4.0,
    );
    let at = (app.shown_since.elapsed().as_secs_f32() / RUNS).fract();
    canvas.round(track, 2.0, LINE);
    canvas.start_clip(track);
    let x = track.x - RUNNER + (track.w + RUNNER) * at;
    canvas.round(Rect::new(x, track.y, RUNNER, 4.0), 2.0, ACCENT);
    canvas.stop_clip();
    app.moving = true;
}

/// in the controls, where a film has its timeline
pub(super) fn on_the_bar(app: &App, canvas: &mut Canvas, place: Rect) {
    let Some(channel) = app.tuner.as_ref().and_then(|tuner| app.live.channel(&tuner.channel)) else {
        return;
    };
    let middle = place.h / 2.0;
    let mut x = place.x;
    if place.w > 150.0 {
        let mark = Rect::new(x, middle - 10.0, 44.0, 20.0);
        canvas.round(mark, 5.0, LIVE);
        canvas.text(
            "LIVE",
            Rect::new(x + 8.0, middle - 9.0, 40.0, 20.0),
            font(13).bold(),
            TEXT,
        );
        x += 56.0;
    }
    let name = format!("{}  {}", channel.number, channel.name);
    let wide = canvas.measure(&name, font(15).bold(), 1000.0).0;
    let room = place.right() - x;
    canvas.text(&name, Rect::new(x, middle - 11.0, room, 22.0), font(15).bold(), TEXT);
    let rest = room - wide - 16.0;
    if let (Some(on), _) = channel.on_at(tunarr::now())
        && rest > 60.0
    {
        let about = if on.detail.is_empty() {
            on.title.clone()
        } else {
            format!("{} \u{b7} {}", on.title, on.detail)
        };
        canvas.text(
            &about,
            Rect::new(x + wide + 16.0, middle - 10.0, rest, 20.0),
            font(14),
            SOFT,
        );
    }
}

/// when what is on now ends
pub(super) fn until(app: &App) -> String {
    let channel = app.tuner.as_ref().and_then(|tuner| app.live.channel(&tuner.channel));
    let on = channel.and_then(|channel| channel.on_at(tunarr::now()).0);
    on.map(|on| format!("Until {}", time_of(on.stop))).unwrap_or_default()
}

/// where tunarr is. with a nas that has channels there is nothing to say here
pub(super) fn source(app: &mut App, canvas: &mut Canvas, area: (f32, f32)) -> f32 {
    let mut pen = Pen::new(app, canvas, area, "Live TV");
    pen.words(
        canvas,
        "Your own TV channels, made from your videos by a program called Tunarr. If you have it, the channels show up \
            here under Live TV. If you don't, you don't need this.",
        WORDS,
    );
    let many = |count: usize| {
        if count == 1 {
            "1 channel".to_string()
        } else {
            format!("{count} channels")
        }
    };
    let count = app.live.channels.len();
    if let From::Nas(_) = app.live.from {
        let nas = app.nas_state.known.as_ref().map_or("Your NAS", |(name, _)| name);
        let words = format!(
            "{nas} has {}. They play here too, and there is nothing to set up.",
            many(count)
        );
        pen.words(canvas, &words, SOFT);
        return pen.end(app);
    }
    canvas.text(
        "Address of Tunarr",
        Rect::new(pen.left, pen.y, pen.wide, 20.0),
        font(13),
        SOFT,
    );
    pen.y += 26.0;
    let typed = app.tunarr_address.clone();
    let field = super::connecting::address_field(app, canvas, (pen.left, pen.y), &typed, "192.168.1.20:8000");
    let saved = app.settings.text("tunarr");
    if typed.trim() != saved {
        quiet_button(app, canvas, field.right() + 8.0, pen.y, "Save", Do::UseTunarr);
    }
    pen.y += 58.0;
    let (words, rgb) = if !app.notice.is_empty() {
        (app.notice.clone(), ALERT)
    } else if app.live.looking {
        ("Looking for it\u{2026}".into(), SOFT)
    } else if saved.is_empty() {
        (String::new(), SOFT)
    } else if matches!(app.live.from, From::Tunarr(_)) {
        (format!("Tunarr was found, with {}.", many(count)), SOFT)
    } else {
        (
            "Tunarr doesn't answer at this address. Is it on, and is the address right?".into(),
            ALERT,
        )
    };
    pen.words(canvas, &words, rgb);
    pen.end(app)
}
