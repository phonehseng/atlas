//! what other threads found out: a new library, pictures, answers of the nas and more titles for a page that goes on
use super::messages::{Note, View};
use super::{App, WM_CLOSED, open_page};
use crate::discover::Ask;
use crate::get::Order;
use crate::library::Library;
use crate::taste::Taste;
use crate::tunnel;
use serde_json::Value;
use std::collections::HashSet;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::*;

/// the genres a page that goes on takes turns with
const FEED_GENRES: usize = 6;
/// after this many answers without anything new there is nothing left to show
const ENOUGH: usize = 20;
/// how long to leave a site alone that can't be reached
const TRY_AGAIN: Duration = Duration::from_secs(15);

impl App {
    /// takes the notes other threads left
    pub fn read_notes(&mut self) {
        while let Ok(note) = self.notes.try_recv() {
            match note {
                Note::Library(library) => {
                    self.next_library = Some(library);
                }
                Note::Looked => {
                    self.looked = true;
                    // a newer list that waits to be shown brings this along
                    if self.next_library.is_none() {
                        self.tidy();
                    }
                    self.dirty = true;
                }
                Note::Frame(frame) => {
                    self.still = Some(frame);
                    self.still_picture = None;
                    self.place_frame();
                }
                Note::Suggestions(items) => {
                    let titles = self.library.add_missing(items);
                    self.feed_with(titles);
                }
                Note::More(items) => {
                    self.fetching = false;
                    self.dirty = true;
                    let Some(items) = items else {
                        self.unreachable = Some(Instant::now());
                        continue;
                    };
                    self.steps += 1;
                    let before = self.feed.len();
                    let titles = self.library.add_missing(items);
                    self.feed_with(titles);
                    self.in_vain = if self.feed.len() > before { 0 } else { self.in_vain + 1 };
                }
                Note::Found(query, items) => {
                    self.offline = items.is_none();
                    self.found = (query, self.library.add_missing(items.unwrap_or_default()));
                    self.dirty = true;
                }
                Note::Live(state) => self.live_news(state),
                Note::Nas(state) => {
                    if (state.reachable, state.known.is_some())
                        != (self.nas_state.reachable, self.nas_state.known.is_some())
                    {
                        let _ = self.lives.send(crate::live::Ask::Look);
                    }
                    if state.reachable && !self.nas_state.reachable {
                        self.art.retry();
                    }
                    self.dirty |= state != self.nas_state;
                    self.nas_state = state;
                }
                Note::NasIs(saved) => {
                    let (about, token) =
                        saved.map_or((Value::Null, String::new()), |(saved, token)| (saved.to_file(), token));
                    if about.is_null() {
                        self.keeper.forget_nas();
                        // the copies of it that are complete stay
                        let ids: Vec<String> = self.keeping.iter().map(|one| one.id.clone()).collect();
                        self.keeping = self.keep.drop_out(&ids);
                    }
                    self.settings.set("nas", about);
                    self.settings.set_secret("nas_token", &token);
                    self.dirty = true;
                }
                Note::NasNew => self.keeper.look(),
                Note::NasNearby(found) => {
                    if found.is_none() {
                        self.settings.set("nas_looked", crate::library::now().into());
                    }
                    self.nas_nearby = found;
                    self.dirty = true;
                }
                Note::NasGetting(list) => {
                    self.library
                        .add_missing(list.iter().map(|one| one.item.clone()).collect());
                    self.nas_getting = list;
                    self.dirty = true;
                }
                Note::NasSays(id, words) => {
                    if let Some(item) = self.library.find(&id) {
                        self.open(item);
                    }
                    self.notice = words;
                    self.dirty = true;
                }
                Note::NasPage(page) => open_page(&page),
                Note::NasWords(id, words) => {
                    if let Some(player) = self
                        .player
                        .as_mut()
                        .filter(|player| self.library.items.get(player.item).is_some_and(|item| item.id == id))
                    {
                        player.add_words(words);
                    }
                }
                Note::Keeping(list) => {
                    self.keeping = list;
                    self.dirty = true;
                }
                Note::Kept { root: folder, path, id } => {
                    self.library.remember_kept(&path, &id);
                    let mut folders = self.settings.folders();
                    if !folders.iter().any(|known| folder.starts_with(known)) {
                        folders.push(folder);
                        let list: Vec<Value> = folders
                            .iter()
                            .map(|folder| folder.display().to_string().into())
                            .collect();
                        self.settings.set("library_folders", list.into());
                        self.keeper.use_folders(folders);
                    }
                    self.keeper.look();
                }
                Note::Getting(list) => {
                    // one that is no longer on its way has usually arrived
                    if self
                        .getting
                        .iter()
                        .any(|old| !list.iter().any(|one| one.item.id == old.item.id))
                    {
                        self.keeper.look();
                    }
                    self.library
                        .add_missing(list.iter().map(|one| one.item.clone()).collect());
                    self.getting = list;
                    self.dirty = true;
                }
                Note::Deleted(trouble) => {
                    let left = trouble.and_then(|file| {
                        self.library
                            .items
                            .iter()
                            .position(|item| std::path::Path::new(&item.path) == file)
                    });
                    if let Some(item) = left {
                        self.open(item);
                        self.notice = "This couldn't be deleted. Another program may be using it.".into();
                    }
                    self.keeper.look();
                    self.dirty = true;
                }
                Note::Space(state) => {
                    self.space = state;
                    self.dirty = true;
                }
                Note::Tunnel(why) => {
                    self.asking = false;
                    self.dirty = true;
                    if why.is_none() {
                        self.provider = None;
                        self.use_whole_vpn(false);
                        let _ = self.orders.send(Order::VpnChanged);
                    }
                    self.tunnel_words = why;
                    self.tunnel = tunnel::private_name();
                }
                Note::Autostart(state) => {
                    self.asking = false;
                    self.autostart = state;
                    self.dirty = true;
                }
                Note::Checkup(list) => {
                    self.checks.extend(list);
                    self.checking = self.checking.saturating_sub(1);
                    self.dirty = true;
                }
                Note::NewEpisodes(words) => {
                    self.new_episodes = words;
                    self.dirty = true;
                }
                Note::Program(answer) => {
                    self.visiting = match answer {
                        Ok(place) => {
                            open_page(&place);
                            String::new()
                        }
                        Err(why) => why,
                    };
                    self.dirty = true;
                }
                Note::Sources(list, words) => {
                    self.asking = false;
                    if !list.is_empty() {
                        self.sources = list;
                    }
                    if self.view == View::Sources {
                        self.notice = words;
                    }
                    self.dirty = true;
                }
                Note::Closed => {
                    let _ = unsafe { PostMessageW(Some(self.window), WM_CLOSED, WPARAM(0), LPARAM(0)) };
                }
                Note::About(item) => {
                    self.library.describe(*item);
                    self.dirty = true;
                }
                Note::Scores(id, words) => {
                    if self.scores.0 == id {
                        self.scores.1 = words;
                        self.dirty = true;
                    }
                }
                Note::Trailer(id, trailer) => self.show_trailer(&id, trailer.as_ref()),
                Note::Guide(guide) => {
                    self.guide = Some(guide);
                    self.dirty = true;
                }
                Note::Segments(id, data) => {
                    self.library.learn_segments(&id, &data);
                    if let Some(player) = &mut self.player {
                        player.find_markers(&self.library);
                    }
                }
                Note::Art(pixels) => {
                    let picture = pixels
                        .size
                        .and_then(|(w, h, bytes)| self.canvas().picture(&bytes, w, h).ok());
                    self.art.arrived(pixels.key, picture);
                    self.dirty = true;
                }
                Note::Video(number, event) if number == self.player_number => self.video_event(event),
                Note::Video(..) => {}
            }
        }
    }

    /// adds what isn't in the feed yet to its end, best fit first
    fn feed_with(&mut self, titles: Vec<usize>) {
        let known: HashSet<usize> = self.feed.iter().copied().collect();
        let new = titles.into_iter().filter(|title| !known.contains(title)).collect();
        self.feed.extend(self.taste.beyond(&self.library, new));
        self.dirty = true;
    }

    /// called while the end of the feed is near; asks for more unless that is underway or pointless
    pub fn want_more(&mut self) {
        let wait = self.unreachable.is_some_and(|since| since.elapsed() < TRY_AGAIN);
        if self.fetching || wait || self.in_vain >= ENOUGH || !self.loaded {
            return;
        }
        self.fetching = self
            .asks
            .send(Ask::More(self.steps, self.taste.favourites(FEED_GENRES)))
            .is_ok();
    }

    /// what goes with a title, then everything else worth getting
    pub fn beside(&mut self, title: usize) -> Vec<usize> {
        if self.beside.as_ref().is_none_or(|(of, _)| *of != title) {
            self.beside = Some((title, self.taste.beside(&self.library, title, 20)));
        }
        let mut list = self.beside.as_ref().map(|(_, list)| list.clone()).unwrap_or_default();
        let near: HashSet<usize> = list.iter().copied().chain([title]).collect();
        list.extend(self.feed.iter().copied().filter(|other| !near.contains(other)));
        list
    }

    /// a newer copy of the library takes over; everything the window remembers by place has to be found again in it
    pub(super) fn adopt(&mut self, mut library: Library) {
        self.close_peek();
        library.keep_watched(&self.library);
        library.add_missing(self.library.items.iter().filter(|item| item.missing).cloned().collect());
        self.beside = None;
        self.feed = self
            .feed
            .iter()
            .filter_map(|index| library.same(&self.library.items[*index]))
            .filter(|index| library.items[*index].missing)
            .collect();
        self.found.1 = self
            .found
            .1
            .iter()
            .filter_map(|index| library.same(&self.library.items[*index]))
            .collect();
        let place = |index: usize| self.library.items.get(index).and_then(|item| library.same(item));
        let view = |view: &View| match view {
            View::Title(title) => place(*title).map(View::Title),
            other => Some(other.clone()),
        };
        let back = self
            .back
            .iter()
            .filter_map(|(old, scroll)| Some((view(old)?, *scroll)))
            .collect();
        let here = view(&self.view);
        let current = place(self.current);
        self.back = back;
        self.library = library;
        self.taste = Taste::of(&self.library);
        (self.rows, self.offers) = (None, None);
        self.loaded = true;
        self.save_space(false);
        if self.looked {
            self.tidy();
        }
        if !self.asked {
            self.asked = true;
            let _ = self.asks.send(Ask::Suggest(self.taste.favourites(3)));
        }
        self.glows.clear();
        self.waiting = None;
        self.dirty = true;
        self.current = current.unwrap_or(0);
        match (&mut self.player, current) {
            (Some(player), Some(current)) => player.item = current,
            (Some(_), None) => self.stop(),
            _ => {}
        }
        self.view = here.unwrap_or(View::Home);
        if let View::Title(title) = self.view
            && current.is_none()
        {
            self.current = self.entry(title);
        }
        // one that just arrived has another id now
        self.read_guide();
    }

    pub fn use_folder(&mut self, folder: String) {
        let mut folders = self.settings.list("library_folders");
        if !folders.iter().any(|known| known == folder.as_str()) {
            folders.push(folder.into());
        }
        self.settings.set("library_folders", folders.into());
        self.looked = false;
        self.dirty = true;
        self.keeper.use_folders(self.settings.folders());
    }
}
