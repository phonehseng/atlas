//! getting a title: starts the download programs, asks sonarr or radarr for it, follows it until it is in the library
//! and closes the programs again once nothing is left to do
mod asking;
mod following;
mod forgetting;
mod orders;
mod profiles;
mod running;
mod wanted;

// the window and the nas each use some of these
#[allow(unused_imports)]
pub use {
    asking::{holds, wait_for_episodes},
    orders::{Change, Order},
    profiles::usual,
    wanted::{Part, Stage, Wanted, parts},
};

use crate::app::{Note, Post};
use crate::gone::Gone;
use crate::health;
use crate::helpers::Helpers;
use crate::http::Server;
use crate::library::{Kind, now};
use asking::ask_for;
use following::{follow, is_searched};
use forgetting::forget_show;
use running::{broken, idle, trouble};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};
use wanted::{Why, from_file, to_file};

/// how often progress is looked at while something is going on
const LOOK: Duration = Duration::from_secs(4);
/// how long the programs stay open for somebody who looks into one
const VISIT: Duration = Duration::from_secs(1800);
/// a search that found nothing by then won't find anything now
const SEARCH: f64 = 180.0;
/// hours until the next search for something nobody had: soon at first, then twice a day. each one needs the vpn for a
/// while
const AGAIN: [f64; 4] = [1.0, 3.0, 6.0, 12.0];

fn again(tries: usize) -> f64 {
    let test = if cfg!(debug_assertions) {
        std::env::var("ATLAS_AGAIN")
            .ok()
            .and_then(|seconds| seconds.parse().ok())
    } else {
        None
    };
    test.unwrap_or(AGAIN[tries.min(AGAIN.len() - 1)] * 3600.0)
}

/// tests can't wait that long either
fn search_time() -> f64 {
    let test = if cfg!(debug_assertions) {
        std::env::var("ATLAS_SEARCH")
            .ok()
            .and_then(|seconds| seconds.parse().ok())
    } else {
        None
    };
    test.unwrap_or(SEARCH)
}

pub fn start(home: PathBuf, use_vpn: bool, post: Post) -> Sender<Order> {
    let (sender, orders) = channel();
    std::thread::spawn(move || Getter::new(&home, use_vpn, post).work(&orders));
    sender
}

struct Getter {
    file: PathBuf,
    home: PathBuf,
    use_vpn: bool,
    helpers: Option<Helpers>,
    wanted: Vec<Wanted>,
    /// deleted while the programs were closed, so they hear of it when they run
    gone: Vec<Gone>,
    post: Post,
    last_busy: Instant,
    /// sonarr's number for the search for new episodes that runs now
    looking: Option<i64>,
    /// nothing was downloaded, so there is nothing left to tidy up and the programs can close at once
    in_vain: bool,
    closing: bool,
    /// somebody looks into one of the programs until then
    visited: Option<Instant>,
    /// what bazarr should look for. empty: whatever it is set to
    language: String,
}

impl Getter {
    fn new(home: &Path, use_vpn: bool, post: Post) -> Self {
        let file = home.join("wanted.json");
        let kept: Value = std::fs::read(&file)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let wanted = kept.as_array().into_iter().flatten().filter_map(from_file).collect();
        let gone: Value = std::fs::read(home.join("gone.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let gone = gone.as_array().into_iter().flatten().map(Gone::from_file).collect();
        Self {
            file,
            home: home.to_path_buf(),
            use_vpn,
            helpers: None,
            wanted,
            gone,
            post,
            last_busy: Instant::now(),
            looking: None,
            in_vain: false,
            closing: false,
            visited: None,
            language: String::new(),
        }
    }

    fn work(&mut self, orders: &Receiver<Order>) {
        // the download programs may run all the time, and their searches wait for this
        if self.use_vpn {
            Helpers::open_searches();
        }
        // what a crash left on, or was still being downloaded when the pc was turned off
        if !self.wanted.is_empty() || self.home.join("started.json").exists() {
            self.helpers();
            if self.busy() {
                self.switch_on();
            }
            self.tell();
        }
        loop {
            // nothing on and nothing wanted: this thread sleeps until there is an order
            let on = self.helpers.as_ref().is_some_and(Helpers::any_ours);
            let next = self
                .wanted
                .iter()
                .filter_map(|one| {
                    if let Stage::Waiting(at, _) = one.stage {
                        Some(at)
                    } else {
                        None
                    }
                })
                .reduce(f64::min);
            let order = if on || self.busy() {
                orders.recv_timeout(LOOK)
            } else if let Some(next) = next {
                // looked at every few minutes, because a pc that sleeps doesn't count the time
                orders.recv_timeout(Duration::from_secs_f64((next - now()).clamp(0.0, 300.0)))
            } else {
                orders.recv().map_err(|_| RecvTimeoutError::Disconnected)
            };
            match order {
                Ok(order) => self.obey(order),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            self.try_again();
            self.notice_moving();
            if self.busy() {
                self.keep_protected();
                // cut short by closing: the programs may not be there, which says nothing about the titles
                if !crate::vpn::LEAVING.load(std::sync::atomic::Ordering::Relaxed) {
                    self.look();
                }
                self.last_busy = Instant::now();
            } else if self.still_looking()
                || self
                    .helpers
                    .as_ref()
                    .is_some_and(|helpers| helpers.any_ours() && helpers.downloading())
            {
                self.last_busy = Instant::now(); // something that was added in qbittorrent itself
                self.in_vain = false;
            }
            let on = self.helpers.as_ref().is_some_and(Helpers::any_ours);
            let visited = self.visited.is_some_and(|until| until > Instant::now());
            if !self.busy() && (self.closing || on && !visited && (self.in_vain || self.last_busy.elapsed() > idle())) {
                self.switch_off();
            }
        }
    }

    /// starts what has waited long enough
    fn try_again(&mut self) {
        if self.closing {
            return;
        }
        let mut due = false;
        for one in self
            .wanted
            .iter_mut()
            .filter(|one| matches!(one.stage, Stage::Waiting(at, _) if at <= now()))
        {
            one.stage = Stage::Starting;
            one.again = true;
            one.moved = now();
            due = true;
        }
        if due {
            self.tell();
            self.switch_on();
        }
    }

    /// something in the queue can start to move without atlas: a search took longer, or sonarr came across it by itself
    fn notice_moving(&mut self) {
        let waits = |one: &Wanted| matches!(one.stage, Stage::Waiting(..)) && one.number > 0;
        // closed programs don't fetch anything
        if self.closing || !self.wanted.iter().any(waits) || !self.helpers.as_ref().is_some_and(Helpers::awake) {
            return;
        }
        let mut moving = false;
        for film in [true, false] {
            if !self
                .wanted
                .iter()
                .any(|one| waits(one) && (one.item.kind == Kind::Movie) == film)
            {
                continue;
            }
            let Some(server) = self.server(film) else { continue };
            let queue = read(&server, "/api/v3/queue?pageSize=500").unwrap_or_default();
            let commands = read(&server, "/api/v3/command").unwrap_or_default();
            for one in self
                .wanted
                .iter_mut()
                .filter(|one| waits(one) && (one.item.kind == Kind::Movie) == film)
            {
                let comes = queue["records"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|record| record[owner(film)] == one.number);
                if comes || is_searched(&commands, film, one.number, &[]) {
                    one.stage = Stage::Searching(0, 0);
                    one.since = now();
                    one.moved = now();
                    moving = true;
                }
            }
        }
        if moving {
            self.tell();
        }
    }

    fn take(&mut self, id: &str) -> Option<Wanted> {
        self.wanted
            .iter()
            .position(|one| one.item.id == id)
            .map(|at| self.wanted.remove(at))
    }

    fn obey(&mut self, order: Order) {
        self.in_vain = false;
        match order {
            Order::Get(item, all, size) => {
                let (before, earlier) = match self.take(&item.id) {
                    Some(one) if !one.parts.is_empty() => (None, Some(Box::new(one))),
                    // the same once more, so what was there before the first time counts
                    Some(one) => (one.before, one.earlier),
                    None => (None, None),
                };
                self.wanted.push(Wanted {
                    item,
                    stage: Stage::Starting,
                    all,
                    parts: Vec::new(),
                    size,
                    number: 0,
                    since: now(),
                    moved: now(),
                    tries: 0,
                    again: false,
                    coming: Vec::new(),
                    before,
                    earlier,
                });
                self.tell();
                self.switch_on();
            }
            Order::Pick(item, mut parts, size) => {
                // another episode of a show that is on its way joins the ones before
                let (mut number, mut before, mut earlier) = (0, None, None);
                if let Some(one) = self.take(&item.id) {
                    parts.extend(
                        one.parts
                            .iter()
                            .filter(|part| !parts.contains(part))
                            .copied()
                            .collect::<Vec<_>>(),
                    );
                    (number, before, earlier) = (one.number, one.before, one.earlier);
                }
                self.wanted.push(Wanted {
                    item,
                    stage: Stage::Starting,
                    all: false,
                    parts,
                    size,
                    number,
                    since: now(),
                    moved: now(),
                    tries: 0,
                    again: true,
                    coming: Vec::new(),
                    before,
                    earlier,
                });
                self.tell();
                self.switch_on();
            }
            Order::Gone(gone) => {
                self.gone.push(gone);
                self.tell_gone();
            }
            Order::Cancel(id) => {
                if let Some(mut one) = self.take(&id) {
                    if let Some(mut earlier) = one.earlier.take() {
                        // picked before all of it was asked for, so only the rest is taken back
                        if earlier.number > 0 {
                            earlier.stage = Stage::Searching(0, 0);
                        }
                        (earlier.since, earlier.moved) = (now(), now());
                        self.wanted.push(*earlier);
                    }
                    // the programs take a moment, and nobody should have to wait for them to see that it worked
                    self.tell();
                    if let Err(why) = self.forget(&one) {
                        crate::log::write(&format!("could not cancel: {why}"));
                    }
                }
            }
            Order::WithoutVpn => {
                self.use_vpn = false;
                if let Some(helpers) = &mut self.helpers {
                    helpers.vpn = None;
                }
            }
            Order::VpnChanged => {
                self.use_vpn = true;
                if let Some(mut helpers) = self.helpers.take() {
                    helpers.stop();
                }
                if self.busy() {
                    self.switch_on();
                }
            }
            Order::OnlyWhenNeeded(change) => {
                let state = match change {
                    Some(on) => self.helpers().only_when_needed(on),
                    None => self.helpers().autostart(),
                };
                // they are running from before, and nobody needs them now
                if change == Some(true) && !self.busy() && !self.helpers().downloading() {
                    self.helpers().stop();
                }
                self.post.send(Note::Autostart(state));
            }
            Order::LookAlone(on) => {
                let state = self.helpers().look_alone(on);
                self.post.send(Note::Autostart(state));
            }
            Order::LookNow => {
                let words = self.look_now().unwrap_or_else(|why| why);
                self.last_busy = Instant::now();
                self.post.send(Note::NewEpisodes(words));
            }
            Order::Checkup(open) => {
                let list = self.check_up(open);
                self.last_busy = Instant::now();
                self.post.send(Note::Checkup(list));
            }
            Order::Restart => {
                let list = match self.helpers().restart() {
                    Ok(()) => health::programs(self.helpers()),
                    Err(why) => vec![broken(why)],
                };
                self.last_busy = Instant::now();
                self.post.send(Note::Checkup(list));
            }
            Order::Open(id) => {
                let answer = self.helpers().start().map_err(trouble).and_then(|()| {
                    let place = self.helpers().server(id).map(|server| server.address.clone());
                    place
                        .filter(|place| !place.is_empty())
                        .ok_or("This one isn't set up on this PC.".into())
                });
                if answer.is_ok() {
                    self.visited = Some(Instant::now() + VISIT);
                }
                self.last_busy = Instant::now();
                self.post.send(Note::Program(answer));
            }
            Order::Language(code) => {
                self.language = code;
                // closed programs hear of it when they are opened
                if self.helpers.as_ref().is_some_and(Helpers::awake) {
                    self.tell_language();
                }
            }
            Order::Sources(change) => {
                let (list, words) = self.sources(change).unwrap_or_else(|why| (Vec::new(), why));
                self.post.send(Note::Sources(list, words));
                self.last_busy = Instant::now();
            }
            Order::Close(finish) => {
                self.closing = true;
                if !finish {
                    self.switch_off();
                }
            }
            Order::Stay => self.closing = false,
        }
    }

    /// keeps the list for the next start, and shows it
    fn tell(&self) {
        let list: Vec<Value> = self.wanted.iter().map(to_file).collect();
        let _ = std::fs::write(&self.file, Value::from(list).to_string());
        self.post.send(Note::Getting(self.wanted.clone()));
    }

    fn look(&mut self) {
        let before: Vec<Stage> = self.wanted.iter().map(|one| one.stage.clone()).collect();
        let mut queues: HashMap<bool, Option<Vec<Value>>> = HashMap::new();
        for at in 0..self.wanted.len() {
            if !self.wanted[at].stage.busy() || matches!(self.wanted[at].stage, Stage::Vpn(..)) {
                continue;
            }
            let film = self.wanted[at].item.kind == Kind::Movie;
            let Some(server) = self.server(film) else { continue };
            if self.wanted[at].number == 0 || self.wanted[at].again {
                let sites = self.helpers().server("prowlarr").cloned();
                match ask_for(&server, sites.as_ref(), &mut self.wanted[at]) {
                    Ok(number) => {
                        self.wanted[at].number = number;
                        self.wanted[at].again = false;
                        self.wanted[at].stage = Stage::Searching(0, 0);
                        self.wanted[at].since = now();
                    }
                    Err(why) => {
                        crate::log::write(&format!("could not ask for {}: {why}", self.wanted[at].item.id));
                        self.wanted[at].wait(Why::NoAnswer);
                    }
                }
                continue;
            }
            let queue = queues.entry(film).or_insert_with(|| {
                read(&server, "/api/v3/queue?pageSize=500").ok()?["records"]
                    .as_array()
                    .cloned()
            });
            // no answer isn't an empty list: the program may only be starting
            if let Some(queue) = queue {
                follow(&server, &mut self.wanted[at], queue);
            }
        }
        let after: Vec<Stage> = self.wanted.iter().map(|one| one.stage.clone()).collect();
        if before != after {
            self.in_vain = !self.busy()
                && self.wanted.iter().any(|one| matches!(one.stage, Stage::Waiting(..)))
                && !after.contains(&Stage::Done);
            // what is in the library needs no line of its own any more
            self.wanted.retain(|one| one.stage != Stage::Done);
            self.tell();
        }
    }

    /// takes the download away again. what is already in the library stays
    fn forget(&mut self, one: &Wanted) -> Result<(), String> {
        if one.number == 0 {
            return Ok(());
        }
        let film = one.item.kind == Kind::Movie;
        let server = self.server(film).ok_or("not set up")?;
        if !film {
            return forget_show(&server, one);
        }
        for record in read(&server, "/api/v3/queue?pageSize=500")?["records"]
            .as_array()
            .into_iter()
            .flatten()
        {
            if record["movieId"] == one.number {
                server.call(
                    "DELETE",
                    &format!("/api/v3/queue/{}?removeFromClient=true&blocklist=false", record["id"]),
                    None,
                )?;
            }
        }
        let address = format!("/api/v3/movie/{}", one.number);
        if read(&server, &address)?["hasFile"] != true {
            server.call("DELETE", &format!("{address}?deleteFiles=false"), None)?;
        }
        Ok(())
    }
}

fn numbers<'a>(list: impl Iterator<Item = &'a Value>, key: &str) -> Vec<i64> {
    list.filter_map(|one| one[key].as_i64()).collect()
}

fn word(film: bool) -> &'static str {
    if film { "movie" } else { "series" }
}

fn owner(film: bool) -> &'static str {
    if film { "movieId" } else { "seriesId" }
}

pub fn read(server: &Server, path: &str) -> Result<Value, String> {
    serde_json::from_slice(&server.get(path)?).map_err(|e| e.to_string())
}

fn send(server: &Server, path: &str, value: &Value) -> Result<Value, String> {
    serde_json::from_slice(&server.call("POST", path, Some(&value.to_string()))?).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::get::forgetting::as_it_is;
    use crate::library::Item;

    /// needs the programs of a nas, and asks for a show they don't have: ATLAS_TEST_SHOW=tt... cargo test real_cancel
    /// -- --ignored
    #[test]
    #[ignore]
    fn real_cancel() {
        let home = std::env::temp_dir().join("atlas-real-cancel");
        std::fs::create_dir_all(&home).unwrap();
        let item = Item {
            id: std::env::var("ATLAS_TEST_SHOW").unwrap(),
            kind: Kind::Series,
            ..Item::default()
        };
        let mut getter = Getter::new(&home, false, Post::default());
        let server = getter.server(false).unwrap();
        let known = || {
            read(&server, "/api/v3/series")
                .unwrap()
                .as_array()
                .unwrap()
                .iter()
                .find(|show| show["imdbId"] == item.id.as_str())
                .cloned()
        };
        assert!(known().is_none(), "sonarr has this one already");
        getter.obey(Order::Pick(item.clone(), vec![(1, 1)], 0));
        getter.look();
        let number = known().unwrap()["id"].as_i64().unwrap();
        let picked = as_it_is(&server, number).unwrap();
        assert_eq!(picked.episodes.len(), 1);
        getter.obey(Order::Get(item.clone(), true, 2160));
        getter.look();
        assert!(as_it_is(&server, number).unwrap().episodes.len() > 1);
        getter.obey(Order::Cancel(item.id.clone()));
        let after = as_it_is(&server, number).unwrap();
        println!("before {picked:?}, after {after:?}");
        assert_eq!(
            (after.episodes, after.news, after.profile),
            (picked.episodes, picked.news, picked.profile)
        );
        assert_eq!(getter.wanted[0].parts, [(1, 1)]);
        getter.obey(Order::Cancel(item.id.clone()));
        assert!(known().is_none() && getter.wanted.is_empty());
        let _ = std::fs::remove_dir_all(home);
    }
}
