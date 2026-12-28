//! the rows of the first page: when they are worked out, and how they slide sideways
use super::App;
use crate::page;
use crate::rows::{self, Row};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// turns of the wheel that follow each other this quickly belong together, and go on with what the first one moved
const ONE_GO: Duration = Duration::from_millis(350);

/// one row that slides, and where it was on the last picture
#[derive(Default)]
pub struct Strip {
    pub at: f32,
    to: f32,
    /// how far there is something to slide to
    pub deepest: f32,
    /// from one title to the next
    pub step: f32,
    /// how much of it is seen at once
    pub view: f32,
    /// where it is on the page. both are 0 while it is off the screen
    pub top: f32,
    pub bottom: f32,
}

impl Strip {
    fn is_there(&self) -> bool {
        self.bottom > self.top
    }

    /// is there more in this direction?
    fn has_more(&self, forward: bool) -> bool {
        if forward { self.to < self.deepest } else { self.to > 0.0 }
    }
}

/// what the wheel moved last: a row by its name, or the page
pub struct Turned {
    at: Instant,
    row: Option<String>,
}

impl App {
    /// worked out once, and again only when something was watched or the library changed
    pub fn rows(&mut self) -> Rc<Vec<Row>> {
        let (library, taste) = (&self.library, &self.taste);
        self.rows
            .get_or_insert_with(|| Rc::new(rows::build(library, taste)))
            .clone()
    }

    /// what isn't here and fits, in rows as well
    pub fn offers(&mut self) -> Rc<Vec<Row>> {
        let (library, taste, feed) = (&self.library, &self.taste, &self.feed);
        // too few came at first: there may be more by now
        if self.offers.as_ref().is_none_or(|rows| rows.is_empty()) {
            self.offers = Some(Rc::new(rows::offers(library, taste, feed)));
        }
        self.offers.clone().unwrap_or_default()
    }

    /// as many titles further as fit on the page
    pub(super) fn turn_row(&mut self, name: &str, forward: bool) {
        self.close_peek();
        let Some(strip) = self.strips.get_mut(name).filter(|strip| strip.step > 0.0) else {
            return;
        };
        let many = (strip.view / strip.step + 0.1).floor().max(1.0);
        let now = (strip.to / strip.step).round();
        let next = if forward { now + many } else { now - many };
        strip.to = (next * strip.step).clamp(0.0, strip.deepest);
    }

    /// the row that a turn of the wheel slides. none: it moves the page.
    /// a row that is at its end lets the page go on, but not in the middle of one go, and a page that moves already
    /// isn't stopped by the row that comes under the mouse
    pub(super) fn row_to_turn(&mut self, forward: bool) -> Option<String> {
        let more = |strip: &Strip| strip.has_more(forward);
        let before = self.turned.take().filter(|last| last.at.elapsed() < ONE_GO);
        if let Some(last) = before {
            if last
                .row
                .as_ref()
                .is_some_and(|name| !self.strips.get(name).is_some_and(more))
            {
                let row = last.row.clone();
                self.turned = Some(last); // keeps its time, so the page moves after a moment
                return row;
            }
            self.turned = Some(Turned {
                at: Instant::now(),
                row: last.row.clone(),
            });
            return last.row;
        }
        let row = self.row_under_mouse().filter(|name| more(&self.strips[name]));
        self.turned = Some(Turned {
            at: Instant::now(),
            row: row.clone(),
        });
        row
    }

    /// one title further for each notch
    pub(super) fn wheel_row(&mut self, name: &str, notches: f32) {
        self.close_peek();
        if let Some(strip) = self.strips.get_mut(name) {
            strip.to = (strip.to - notches * strip.step).clamp(0.0, strip.deepest);
        }
        self.dirty = true;
    }

    fn row_under_mouse(&self) -> Option<String> {
        let (x, y) = self.mouse;
        let under = |strip: &Strip| strip.is_there() && y >= strip.top.max(page::TOP) && y < strip.bottom;
        let found = self.strips.iter().find(|(_, strip)| x >= 0.0 && under(strip));
        found.map(|(name, _)| name.to_string())
    }

    pub(super) fn slide_row(&mut self, by: f32) {
        let Some(name) = self.row_at_hand() else { return };
        self.close_peek();
        if let Some(strip) = self.strips.get_mut(&name) {
            strip.to = (strip.to + by).clamp(0.0, strip.deepest);
        }
        self.dirty = true;
    }

    /// the row under the mouse, or the first one that is whole on the page for somebody who only uses the keys
    pub(super) fn row_at_hand(&self) -> Option<String> {
        let height = self.canvas().area().1;
        let mut there: Vec<_> = self
            .strips
            .iter()
            .filter(|(_, strip)| strip.is_there() && strip.deepest > 0.0)
            .collect();
        there.sort_by(|a, b| a.1.top.total_cmp(&b.1.top));
        let under = there
            .iter()
            .find(|(_, strip)| self.mouse.1 >= strip.top && self.mouse.1 < strip.bottom);
        let whole = |strip: &Strip| strip.top >= page::TOP && strip.bottom <= height;
        under
            .or_else(|| there.iter().find(|(_, strip)| whole(strip)))
            .map(|(name, _)| name.to_string())
    }

    /// true while a row still moves
    pub(super) fn is_sliding(&self) -> bool {
        self.strips.values().any(|strip| strip.at != strip.to)
    }

    pub(super) fn ease_rows(&mut self, step: f32) {
        for strip in self.strips.values_mut() {
            strip.to = strip.to.clamp(0.0, strip.deepest);
            let rest = strip.to - strip.at;
            if rest == 0.0 {
                continue;
            }
            strip.at = if rest.abs() < 0.5 {
                strip.to
            } else {
                strip.at + rest * (1.0 - (-step * 14.0).exp())
            };
            self.dirty = true;
        }
    }
}
