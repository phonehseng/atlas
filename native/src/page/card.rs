//! the preview that opens at the mouse, and what is told about a title in one line
use super::home::year;
use super::{ACCENT, CELL, GROW, PANEL, RAISED, ROUND, SOFT, TEXT, TOP, column, length, side};
use crate::app::{App, Do};
use crate::gfx::{Canvas, Rect, font};
use crate::library::{Kind, Library};
use crate::nas;

/// seconds the line of something that loads takes to cross its picture
const SWEEP: f32 = 1.4;
/// room for the words on a preview card
const CARD_WORDS: f32 = 172.0;

/// a preview card opens around the title it belongs to, but always whole inside the window and beside the arrows of a
/// row, which it would cover otherwise
pub fn card_place(from: Rect, area: (f32, f32)) -> Rect {
    let (usable, edge) = (column(area.0).1, side(area.0));
    let width = (from.w * 1.45).clamp(360.0, 480.0).min(usable);
    let height = (width * 9.0 / 16.0).floor() + CARD_WORDS;
    let x = from.x + (from.w - width) / 2.0;
    let y = from.y + (from.h - height) / 2.0;
    let lowest = (area.1 - height - 12.0).max(TOP);
    Rect::new(
        x.clamp(edge, area.0 - edge - width).round(),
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
pub(super) fn preview_state(app: &mut App, canvas: &mut Canvas, picture: Rect, index: usize) {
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
pub(super) fn card(app: &mut App, canvas: &mut Canvas) {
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
pub(super) fn about(library: &Library, index: usize) -> &str {
    let item = &library.items[index];
    let show = library
        .find(&item.series_id)
        .map(|show| library.items[show].overview.as_str())
        .unwrap_or_default();
    if item.overview.is_empty() { show } else { &item.overview }
}

/// the short facts that help to decide: how good, how old, how long, for whom, what kind
pub(super) fn facts(library: &Library, index: usize) -> String {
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
