//! a row of titles that slides sideways, with an arrow at each end while the mouse is on it
use super::home::{across, card_size, title_card};
use super::{CAPTION, GAP, PANEL, RAISED, SOFT, TEXT, TOP, column, mix};
use crate::app::{App, Do};
use crate::gfx::{Canvas, Rect, icon};

const EARLIER: &str = "\u{e76b}";
const LATER: &str = "\u{e76c}";
/// how large an arrow is. it fits in the margin of the page, so it covers no title that is whole
const ARROW: f32 = 34.0;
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
    let fits = titles.len() <= across(usable);
    let place = Rect::new(left, top, usable, height);
    let strip = app.strips.entry(name.to_string()).or_default();
    // the last title ends where the page does
    strip.deepest = if fits {
        0.0
    } else {
        titles.len() as f32 * step - GAP - (across(usable) as f32 * step - GAP)
    };
    (strip.step, strip.place) = (step, place);
    let (at, deepest) = (strip.at.min(strip.deepest), strip.deepest);
    for (n, title) in titles.iter().enumerate() {
        let x = left + n as f32 * step - at;
        // also in the margins, which shows that the row goes on
        if x + width > 0.0 && x < area.0 {
            title_card(app, canvas, Rect::new(x, top, width, height), *title, piled);
        }
    }
    let on_it = app.mouse.1 >= top.max(TOP) && app.mouse.1 < place.bottom() && app.mouse.0 >= 0.0;
    let middle = top + (height - CAPTION - ARROW) / 2.0;
    for (forward, there, sign, x) in [
        (false, at > 0.5, EARLIER, left - ARROW - 1.0),
        (true, at < deepest - 0.5, LATER, left + usable + 1.0),
    ] {
        if on_it && there {
            arrow(app, canvas, Rect::new(x, middle, ARROW, ARROW), sign, name, forward);
        }
    }
    below
}

fn arrow(app: &mut App, canvas: &mut Canvas, place: Rect, sign: &str, name: &str, forward: bool) {
    let over = place.holds(app.mouse.0, app.mouse.1);
    if over {
        app.hovered = None; // the title below it opens no preview
    }
    let glow = app.glow(GLOW_ARROW + u64::from(forward), over);
    canvas.round(place, ARROW / 2.0, mix(PANEL, RAISED, glow));
    canvas.text(
        sign,
        Rect::new(place.x + 10.0, place.y + 10.0, 16.0, 16.0),
        icon(14),
        mix(SOFT, TEXT, glow),
    );
    app.zones.push((place, Do::TurnRow(name.to_string(), forward)));
}
