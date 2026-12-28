//! a row of titles that slides sideways, with a round arrow at each edge of the window while there is more that way
use super::home::{card_size, title_card};
use super::{BACK, CAPTION, EDGE, GAP, RAISED, SIDE, TEXT, column, mix};
use crate::app::{App, Do};
use crate::gfx::{Canvas, Rect, icon};
use std::hash::{DefaultHasher, Hash, Hasher};

const EARLIER: &str = "\u{e76b}";
const LATER: &str = "\u{e76c}";
/// how large an arrow is, how much it grows under the mouse, and how far it stays from the window's edge
const ARROW: f32 = 46.0;
const GROWS: f32 = 6.0;
const AWAY: f32 = 9.0;
const SIGN: u16 = 18;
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
    let edge = if left > SIDE { SIDE } else { EDGE };
    let view = area.0 - edge - left;
    let strip = app.strips.entry(name.to_string()).or_default();
    strip.deepest = (titles.len() as f32 * step - GAP - view).max(0.0);
    // rounding must not make a row slide by a hair
    if strip.deepest < 1.0 {
        strip.deepest = 0.0;
    }
    (strip.step, strip.view, strip.top, strip.bottom) = (step, view, top, top + height);
    let (at, deepest) = (strip.at.min(strip.deepest), strip.deepest);
    let mouse = app.mouse;
    // a title behind an arrow doesn't light up
    if at > 0.5 && mouse.0 < SIDE || at < deepest - 0.5 && mouse.0 >= area.0 - SIDE {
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
        (true, at < deepest - 0.5, LATER, area.0 - SIDE),
    ] {
        if there {
            arrow(app, canvas, Rect::new(x, top, SIDE, height), sign, name, forward);
        }
    }
    below
}

/// the whole edge of the row can be pressed, so it is easy to hit and no title behind it opens instead
fn arrow(app: &mut App, canvas: &mut Canvas, place: Rect, sign: &str, name: &str, forward: bool) {
    let mut row = DefaultHasher::new();
    (name, forward).hash(&mut row);
    // each arrow lights up by itself
    let glow = app.glow(GLOW_ARROW | row.finish() >> 32, place.holds(app.mouse.0, app.mouse.1));
    let size = ARROW + GROWS * glow;
    let middle = if forward {
        place.right() - AWAY - ARROW / 2.0
    } else {
        place.x + AWAY + ARROW / 2.0
    };
    let height = place.y + (place.h - CAPTION) / 2.0;
    let round = Rect::new(middle - size / 2.0, height - size / 2.0, size, size);
    canvas.shade(round, size / 2.0, 0.5);
    canvas.round(round, size / 2.0, mix(RAISED, 0xffffff, glow));
    let half = f32::from(SIGN) / 2.0;
    canvas.text(
        sign,
        Rect::new(middle - half, height - half, half * 2.0 + 4.0, half * 2.0 + 4.0),
        icon(SIGN),
        mix(TEXT, BACK, glow),
    );
    app.zones.push((place, Do::TurnRow(name.to_string(), forward)));
}
