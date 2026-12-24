//! connecting to a nas, and choosing whether downloads go there
use super::{
    ACCENT, ALERT, DONE, FAINT, GLOW_SETTING, PANEL, RAISED, ROUND, SEARCH, SOFT, TEXT, TOP, button, column, mix,
    quiet_button,
};
use crate::app::{App, Do};
use crate::gfx::{Canvas, Font, Rect, font, icon};
use crate::nas::Step;

/// with a nas: whether new things are downloaded there or here
pub(super) fn where_to(app: &mut App, canvas: &mut Canvas, (left, mut y, wide): (f32, f32, f32)) -> f32 {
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
pub(super) fn nas(app: &mut App, canvas: &mut Canvas, area: (f32, f32)) -> f32 {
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
    let typed = app.nas_address.clone();
    let field = address_field(app, canvas, (left, y), &typed, "192.168.1.20");
    if !typed.is_empty() {
        quiet_button(app, canvas, field.right() + 8.0, y, "Connect", Do::NasConnect(None));
    }
    0.0
}

/// where somebody types an address. letters go there while the page is open. `like`: what one looks like
pub(super) fn address_field(app: &App, canvas: &mut Canvas, (x, y): (f32, f32), typed: &str, like: &str) -> Rect {
    let field = Rect::new(x, y, 340.0, 42.0);
    canvas.round(field, 21.0, RAISED);
    let inside = Rect::new(field.x + 18.0, field.y + 10.0, field.w - 36.0, 22.0);
    if typed.is_empty() {
        canvas.text(like, inside, font(15), FAINT);
    } else {
        canvas.text(typed, inside, font(15), TEXT);
    }
    if app.caret {
        let end = if typed.is_empty() {
            -3.0
        } else {
            canvas.measure(typed, font(15), 1000.0).0.min(inside.w) + 2.0
        };
        canvas.fill(Rect::new(inside.x + end, inside.y + 2.0, 1.5, 18.0), TEXT);
    }
    field
}
