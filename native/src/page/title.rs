//! the page of one title: its video, what it is about, and getting it
use super::card::{facts, preview_state};
use super::episodes::{came_out, episodes, suggestions};
use super::home::episode_name;
use super::space::amount;
use super::{
    ACCENT, ADD, ALERT, BACK, BAR, FADE, GET, PANEL, PLAY, RAISED, SEARCH, SOFT, TEXT, TOP, button, clock, column, mix,
    quiet_button, video_place,
};
use crate::app::{App, Do, View};
use crate::discover::Guide;
use crate::get::Stage;
use crate::gfx::{Canvas, Font, Rect, font};
use crate::library::Kind;
use crate::player::Mode;
use crate::weight;

const BIN: &str = "\u{e74d}";
const GLOW_SIZE: u64 = 8 << 32;
/// lines of the picture, and what people call that
pub(super) const SIZES: [(i64, &str); 4] = [(0, "Auto"), (2160, "4K"), (1080, "1080p"), (720, "720p")];

pub(super) fn watch(app: &mut App, canvas: &mut Canvas, area: (f32, f32), title: usize) -> f32 {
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
pub(super) fn room(app: &App, title: usize, size: i64) -> String {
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
pub(super) fn missing(app: &App, title: usize, guide: &Guide, season: Option<i64>) -> f64 {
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
