//! a row of titles that slides sideways, with an arrow at each edge of the window while the mouse is on it
use super::home::{card_size, title_card};
use super::{BACK, CAPTION, GAP, SOFT, TEXT, TOP, column, mix, side};
use crate::app::{App, Do};
use crate::gfx::{Canvas, Rect, icon};

const EARLIER: &str = "\u{e76b}";
const LATER: &str = "\u{e76c}";
/// how large the sign on an arrow is
const SIGN: u16 = 22;
const GLOW_ARROW: u64 = 9 << 32;

/// draws the row and says where the next thing on the page begins
pub(super) fn strip(
    app: &mut App,
    canvas: &mut Canvas,
    area: (f32, f32),
    top: f32,
    name: &str,
    titles: &[usize],
    piled: bool,
) -> f32 {
    let (left, usable) = column(area.0);
    let (width, height) = card_size(usable);
    let (step, below) = (width + GAP, top + height + GAP);
    if below < 0.0 || top > area.1 {
        return below;
    }
    // it begins where the page does, but goes on to the edge of the window
    let edge = side(area.0);
    let view = area.0 - edge - left;
    let strip = app.strips.entry(name.to_string()).or_default();
    strip.deepest = (titles.len() as f32 * step - GAP - view).max(0.0);
    // rounding must not make a row slide by a hair
    if strip.deepest < 1.0 {
        strip.deepest = 0.0;
    }
    (strip.step, strip.view, strip.top, strip.bottom) = (step, view, top, top + height);
    let (at, deepest) = (strip.at.min(strip.deepest), strip.deepest);
    let on_it = app.mouse.1 >= top.max(TOP) && app.mouse.1 < top + height && app.mouse.0 >= 0.0;
    let mouse = app.mouse;
    // a title behind an arrow doesn't light up
    if at > 0.5 && mouse.0 < edge || at < deepest - 0.5 && mouse.0 >= area.0 - edge {
        app.mouse = (-1.0, -1.0);
    }
    for (n, title) in titles.iter().enumerate() {
        let x = left + n as f32 * step - at;
        // also in the margins, which shows that the row goes on
        if x + width > 0.0 && x < area.0 {
            title_card(app, canvas, Rect::new(x, top, width, height), *title, piled);
        }
    }
    app.mouse = mouse;
    for (forward, there, sign, x) in [
        (false, at > 0.5, EARLIER, 0.0),
        (true, at < deepest - 0.5, LATER, area.0 - edge),
    ] {
        if on_it && there {
            arrow(app, canvas, Rect::new(x, top, edge, height), sign, name, forward);
        }
    }
    below
}

/// as tall as the row, so it is easy to hit and no title behind it opens instead
fn arrow(app: &mut App, canvas: &mut Canvas, place: Rect, sign: &str, name: &str, forward: bool) {
    let over = place.holds(app.mouse.0, app.mouse.1);
    let glow = app.glow(GLOW_ARROW + u64::from(forward), over);
    let picture = Rect {
        h: place.h - CAPTION,
        ..place
    };
    canvas.veil(picture, BACK, 0.6 + 0.25 * glow);
    canvas.text(
        sign,
        Rect::new(
            place.x + (place.w - f32::from(SIGN)) / 2.0,
            picture.y + (picture.h - f32::from(SIGN)) / 2.0,
            f32::from(SIGN) + 4.0,
            f32::from(SIGN) + 4.0,
        ),
        icon(SIGN),
        mix(SOFT, TEXT, glow),
    );
    app.zones.push((place, Do::TurnRow(name.to_string(), forward)));
}
