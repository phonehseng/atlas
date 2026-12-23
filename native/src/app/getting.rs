//! downloads as the pages see them: what is on its way, whether this pc or the nas gets it, and the programs that do
use super::messages::View;
use super::{App, WM_CLOSED};
use crate::discover::{Ask, Guide};
use crate::get::{Order, Stage, Wanted};
use crate::library::Kind;
use crate::{keep, nas, vpn};
use std::sync::atomic::Ordering;
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::*;

impl App {
    /// new things are got by the nas, so the programs on this pc don't matter
    pub fn checks_nas(&self) -> bool {
        nas::known() && !self.settings.flag("get_here", false)
    }

    pub(super) fn ask_nas(&self, ask: nas::Ask) {
        let _ = self.nas.send(ask);
    }

    /// with a nas, new things are got there unless the person wants them here. what is on its way already stays where
    /// it is
    pub(super) fn order(&self, order: Order) {
        let id = match &order {
            Order::Get(item, ..) | Order::Pick(item, ..) => &item.id,
            Order::Cancel(id) => id,
            _ => "",
        };
        let on_its_way = |list: &[Wanted]| list.iter().any(|one| one.item.id == id);
        let here = on_its_way(&self.getting) || !on_its_way(&self.nas_getting) && self.settings.flag("get_here", false);
        if nas::known() && !here {
            self.ask_nas(nas::Ask::Order(order));
        } else {
            let _ = self.orders.send(order);
        }
    }

    pub(super) fn is_anime(&self, index: usize) -> bool {
        let item = &self.library.items[index];
        item.anime
            || self
                .library
                .find(&item.series_id)
                .is_some_and(|show| self.library.items[show].anime)
    }

    /// can this be played now: is its file on the disk, or the nas within reach?
    pub(super) fn there(&self, index: usize) -> bool {
        let item = &self.library.items[index];
        if item.remote {
            nas::link().is_some()
        } else {
            std::path::Path::new(&item.path).exists()
        }
    }

    /// how much of a video is copied from the nas already, while that goes on
    pub fn being_kept(&self, index: usize) -> Option<&keep::One> {
        let id = self.library.on_nas(index)?;
        self.keeping.iter().find(|one| one.id == id)
    }

    /// how far a title is on its way here
    /// the resolution chosen last, which stays for the next title
    pub fn size(&self) -> i64 {
        self.settings.number("download_size", 0.0) as i64
    }

    pub fn wanted(&self, title: usize) -> Option<&Wanted> {
        // more of a show that is here is asked for under the name the catalogue has for it
        let other = self.guide(title).map(|guide| &guide.show.id);
        self.on_its_way()
            .find(|one| one.item.id == self.library.items[title].id || Some(&one.item.id) == other)
    }

    /// everything that is being got, by this pc or by the nas
    pub fn on_its_way(&self) -> impl Iterator<Item = &Wanted> {
        self.getting.iter().chain(&self.nas_getting)
    }

    /// every episode there is of this show, once that is known
    pub fn guide(&self, title: usize) -> Option<&Guide> {
        self.guide
            .as_deref()
            .filter(|guide| guide.of == self.library.items[title].id)
    }

    pub(super) fn read_guide(&self) {
        if let View::Title(title) = self.view
            && self.library.items[title].kind == Kind::Series
            && self.guide(title).is_none()
        {
            let _ = self.asks.send(Ask::Episodes(self.library.items[title].clone()));
        }
    }

    /// the names of what closing would interrupt. what only waits for its turn or for the vpn goes on next time anyway
    pub fn downloading(&self) -> Vec<String> {
        self.getting
            .iter()
            .filter(|one| one.stage.busy() && !matches!(one.stage, Stage::Vpn(..) | Stage::Starting))
            .map(|one| one.item.name.clone())
            .collect()
    }

    pub fn close_helpers(&self, finish: bool) {
        vpn::LEAVING.store(!finish, Ordering::Relaxed);
        if self.orders.send(Order::Close(finish)).is_err() {
            let _ = unsafe { PostMessageW(Some(self.window), WM_CLOSED, WPARAM(0), LPARAM(0)) };
        }
    }

    /// the window is back, so nothing closes behind its back
    pub fn stay(&mut self) {
        vpn::LEAVING.store(false, Ordering::Relaxed);
        let _ = self.orders.send(Order::Stay);
        self.dirty = true;
    }
}
