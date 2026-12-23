//! the list beside a title: its episodes, here or not yet, or films like it
use super::home::{caption, go_on, progress, thumbnail};
use super::title::missing;
use super::{ACCENT, BACK, DONE, EDGE, FADE, FAINT_ART, PANEL, RAISED, ROUND, SOFT, TEXT, length, mix, quiet_button};
use crate::app::{App, Do, View};
use crate::get::Stage;
use crate::gfx::{Canvas, Rect, font, icon};
use crate::{library, nas, weight};
use serde_json::Value;

/// how high an episode or a title is in the list beside the video
const SIDE_ROW: f32 = 92.0;
const GLOW_ROW: u64 = 3 << 32;
const GLOW_SEASON: u64 = 4 << 32;
const GLOW_EPISODE: u64 = 9 << 32;

pub(super) fn episodes(app: &mut App, canvas: &mut Canvas, list: Rect, series: usize) -> f32 {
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

pub(super) fn came_out(episode: &Value) -> bool {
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

pub(super) fn suggestions(app: &mut App, canvas: &mut Canvas, list: Rect, film: usize) -> f32 {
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
