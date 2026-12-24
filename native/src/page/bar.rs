//! the controls below a video, and the picture above its timeline
use super::{ACCENT, BACK, OPTIONS, PANEL, PLAY, RAISED, SOFT, TEXT, clock};
use crate::app::App;
use crate::gfx::{Canvas, Rect, font, icon};
use crate::player::Mode;
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap;

const STILL_EDGE: f32 = 2.0;
const STILL_WORDS: f32 = 24.0;
const PAUSE: &str = "\u{f8ae}";
const SPEAKER: &str = "\u{e767}";
const SILENT: &str = "\u{e74f}";
const TRACKS: &str = "\u{ed1e}";
const FULL: &str = "\u{e740}";
const SMALL: &str = "\u{e73f}";
const MINI: &str = "\u{ee49}";
const LARGER: &str = "\u{ee47}";
pub(super) const CLOSE: &str = "\u{e711}";
const BACK_10: &str = "\u{ed3c}";
const FORWARD_30: &str = "\u{ed3d}";
const UP: &str = "\u{e70e}";
const DOWN: &str = "\u{e70d}";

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

/// what else the controls have to offer now
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Extra {
    Nothing,
    /// an intro that can be skipped
    Intro,
    /// it is a tv channel: `back` and `forward` change it, and its name takes the place of the timeline
    Live,
}

/// what fits: the narrower the bar, the fewer
pub fn bar_places((width, height): (f32, f32), small: bool, extra: Extra) -> BarPlaces {
    let (intro, live) = (extra == Extra::Intro, extra == Extra::Live);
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
    let least = match (small, live) {
        (_, true) => 0.0,
        (true, _) => 340.0,
        (false, _) => 400.0,
    };
    let back = from_left(40.0, least);
    let forward = from_left(40.0, least);
    let intro = from_left(108.0, if intro { 560.0 } else { NEVER });
    // the small window has only the few that matter there
    let close = from_right(46.0, if small { 0.0 } else { NEVER });
    let full = from_right(50.0, if small { NEVER } else { 0.0 });
    let mini = from_right(42.0, 0.0);
    let options = from_right(42.0, if small || live { NEVER } else { 0.0 });
    let tracks = from_right(42.0, if small || live { NEVER } else { 0.0 });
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
    let live = player.mode == Mode::Live;
    let places = bar_places(area, app.mini, app.bar_extra());
    let gave_up = app.tuner.as_ref().is_some_and(|tuner| tuner.gave_up());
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
    sign(
        canvas,
        places.play,
        if player.paused || gave_up { PLAY } else { PAUSE },
        20,
    );
    if live {
        sign(canvas, places.back, DOWN, 18);
        sign(canvas, places.forward, UP, 18);
        super::live::on_the_bar(app, canvas, places.line);
    } else {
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
    }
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
    if !live {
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
    }
    sign(canvas, places.mini, if app.mini { LARGER } else { MINI }, 18);
    sign(canvas, places.close, CLOSE, 16);

    // the words name what the mouse is on, so nobody has to guess what a sign means
    let named = [
        (places.back, if live { "Channel down" } else { "Back 10 seconds" }),
        (places.forward, if live { "Channel up" } else { "Forward 10 seconds" }),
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
    let words = if app.dragging.is_none() && over(line) && !live {
        clock(player.duration * ((mouse.0 - line.x) / line.w) as f64)
    } else if let Some((_, name)) = named.iter().find(|(place, _)| over(*place)) {
        name.to_string()
    } else if live {
        super::live::until(app)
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
    use crate::page::BAR;

    const KINDS: [Extra; 3] = [Extra::Nothing, Extra::Intro, Extra::Live];

    #[test]
    fn controls_never_overlap_whatever_the_width() {
        for width in 240..2600 {
            for (small, extra) in [true, false]
                .into_iter()
                .flat_map(|small| KINDS.map(|extra| (small, extra)))
            {
                if !small && width < 350 {
                    continue; // the window doesn't get that narrow
                }
                let p = bar_places((width as f32, BAR), small, extra);
                let row = [
                    p.play, p.back, p.forward, p.intro, p.line, p.words, p.speaker, p.volume, p.tracks, p.options,
                    p.mini, p.full, p.close,
                ];
                let row: Vec<Rect> = row.into_iter().filter(|place| place.w > 0.0).collect();
                // the smallest window has no room for the name of a channel, only for changing it
                let least = if small && extra == Extra::Live { 0.0 } else { 60.0 };
                assert!(p.line.w >= least, "{width} {small} {extra:?}: {}", p.line.w);
                assert!(
                    row.windows(2).all(|two| two[0].right() <= two[1].x),
                    "{width} {small} {extra:?}"
                );
                assert!(row.last().unwrap().right() <= width as f32);
            }
        }
    }
}
