//! making watched videos smaller or deleting them
use super::{ACCENT, ALERT, DONE, EDGE, RAISED, SOFT, TEXT, TOP, button, column, quiet_button};
use crate::app::{App, Do};
use crate::gfx::{Canvas, Rect, font};

/// one switch, what it does, and what it did so far
pub(super) fn space(app: &mut App, canvas: &mut Canvas, area: (f32, f32)) -> f32 {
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
pub(super) fn amount(bytes: u64) -> String {
    let gigabytes = bytes as f64 / (1u64 << 30) as f64;
    if gigabytes >= 10.0 {
        format!("{gigabytes:.0} GB")
    } else if gigabytes >= 0.1 {
        format!("{gigabytes:.1} GB")
    } else {
        format!("{} MB", bytes >> 20)
    }
}
