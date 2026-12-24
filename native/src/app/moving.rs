//! going from page to page and back, and what a page needs when it opens
use super::messages::{Note, View};
use super::{App, CARET_TIMER, CLIP_TIMER};
use crate::discover::Ask;
use crate::get::{Change, Order};
use crate::library::Kind;
use crate::{tunnel, vpn};
use std::time::Instant;
use windows::Win32::UI::WindowsAndMessaging::*;

const CLIP_DELAY: u32 = 600;

impl App {
    pub(super) fn go(&mut self, view: View) {
        if view == self.view {
            self.scroll_to = 0.0;
            return;
        }
        if view == View::Search {
            self.query.clear();
        }
        self.leave_page();
        self.back.push((self.view.clone(), self.scroll));
        self.show(view, 0.0);
        match self.view {
            View::Sources => self.change_sources(Change::Show),
            View::Fix => self.check_up(Order::Checkup(false)),
            View::Folders => self.notice.clear(),
            View::Live => {
                let _ = self.lives.send(crate::live::Ask::Look);
            }
            View::Tunarr => {
                self.notice.clear();
                self.tunarr_address = self.settings.text("tunarr");
            }
            View::Vpn => {
                self.tunnel = tunnel::private_name();
                self.own_vpn = vpn::Vpn::own_program();
            }
            View::Programs => {
                self.new_episodes.clear();
                self.visiting.clear();
                let _ = self.orders.send(Order::OnlyWhenNeeded(None));
            }
            _ => {}
        }
    }

    pub fn can_go_back(&self) -> bool {
        !self.back.is_empty()
    }

    pub fn go_back(&mut self) {
        // from a channel to the guide, which is on the same page
        if self.is_live() {
            return self.finish("");
        }
        if let Some((view, scroll)) = self.back.pop() {
            self.leave_page();
            self.show(view, scroll);
            // somebody comes back from the page where it can be fixed
            if self.view == View::Fix {
                self.check_up(Order::Checkup(false));
            }
        }
    }

    pub(super) fn show(&mut self, view: View, scroll: f32) {
        if view != self.view {
            self.shown_since = Instant::now();
            self.glows.clear();
        }
        if let View::Title(title) = view
            && self.title_of(self.current) != title
        {
            self.current = self.entry(title);
            self.season = self.library.items[self.current].season;
        }
        self.view = view;
        self.sure = None;
        self.read_guide();
        self.scroll = scroll;
        self.scroll_to = scroll;
        self.dirty = true;
        self.show_caret();
        self.look_after_live();
    }

    /// starts the blinking anew, so the line is there right after a click or a letter
    pub(super) fn show_caret(&mut self) {
        self.caret = self.view == View::Search || self.types_address();
        self.dirty = true;
        let pace = unsafe { GetCaretBlinkTime() };
        // some people have told windows that nothing should blink
        if self.caret && pace != 0 && pace != u32::MAX {
            unsafe { SetTimer(Some(self.window), CARET_TIMER, pace, None) };
        } else {
            let _ = unsafe { KillTimer(Some(self.window), CARET_TIMER) };
        }
    }

    /// only while letters really go here
    pub fn blink(&mut self) {
        let typing = unsafe { GetForegroundWindow() } == self.window
            || cfg!(debug_assertions) && std::env::var_os("ATLAS_SILENT").is_some();
        let caret = typing && !self.caret;
        self.dirty |= caret != self.caret;
        self.caret = caret;
    }

    fn leave_page(&mut self) {
        self.peek = None;
        self.notice.clear();
        self.stop();
        self.set_full(false);
    }

    pub(super) fn open(&mut self, index: usize) {
        // an episode opens its show, with that episode ready to play
        let title = self.title_of(index);
        let current = if index == title { self.entry(title) } else { index };
        // a preview that is already playing carries on in its larger place
        let clip = self
            .peek
            .take()
            .and_then(|_| self.player.take())
            .filter(|player| player.item == current);
        self.go(View::Title(title));
        self.current = current;
        self.season = self.library.items[current].season;
        let item = &self.library.items[title];
        if item.missing {
            let _ = self.asks.send(Ask::About(item.id.clone(), item.kind));
        }
        if self.scores.0 != item.id {
            self.scores = (item.id.clone(), Vec::new());
            // on its own, so a slow site doesn't hold up a search
            let (item, post) = (item.clone(), self.post.clone());
            std::thread::spawn(move || post.send(Note::Scores(item.id.clone(), crate::discover::scores(&item))));
        }
        if clip.is_some() {
            self.player = clip;
            self.place_video();
        } else if self.settings.flag("previews", true) {
            unsafe { SetTimer(Some(self.window), CLIP_TIMER, CLIP_DELAY, None) };
        }
    }

    /// the film or show something belongs to
    fn title_of(&self, index: usize) -> usize {
        let Some(item) = self.library.items.get(index) else {
            return index;
        };
        if item.kind == Kind::Episode {
            self.library.find(&item.series_id).unwrap_or(index)
        } else {
            index
        }
    }

    /// what a title starts with: itself, or the episode of a show that is next
    pub fn entry(&self, title: usize) -> usize {
        if self.library.items[title].kind != Kind::Series {
            return title;
        }
        self.library
            .up_next(title)
            .or(self.library.episodes(title).first().copied())
            .unwrap_or(title)
    }
}
