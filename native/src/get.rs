//! getting a title: starts the download programs, asks sonarr or radarr for it, follows it until it is in the library
//! and closes the programs again once nothing is left to do
use crate::app::{Note, Post};
use crate::discover;
use crate::gone::{self, Gone};
use crate::health::{self, Check, Fix};
use crate::helpers::{Helpers, Trouble};
use crate::http::Server;
use crate::languages;
use crate::library::{Item, Kind, now};
use crate::packs;
use crate::sources::{self, Source};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

/// how often progress is looked at while something is going on
const LOOK: Duration = Duration::from_secs(4);
/// a search through all seasons of a long show takes minutes. it is looked after this many times once it is cancelled
const SEARCH_ENDS: usize = 300;
/// subtitles and tidying up still happen after a download arrived
const IDLE: Duration = Duration::from_secs(300);
/// how long the programs stay open for somebody who looks into one
const VISIT: Duration = Duration::from_secs(1800);
/// a search that found nothing by then won't find anything now
const SEARCH: f64 = 180.0;
/// a download nobody shares doesn't keep the programs on forever
const STUCK: f64 = 1800.0;

/// hours until the next search for something nobody had: soon at first, then twice a day. each one needs the vpn for a
/// while
const AGAIN: [f64; 4] = [1.0, 3.0, 6.0, 12.0];
/// a copy that was given up on this many seconds ago may be shared again by now
const SECOND_CHANCE: f64 = 86_400.0;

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

/// an episode that came out longer ago than this many days isn't new
const NEW: f64 = 90.0;

/// why a page can't do its work now, as a sentence for the person
fn trouble(why: Trouble) -> String {
    match why {
        Trouble::Missing => "Atlas needs a few free programs first. Set them up under Settings, Downloads.".into(),
        Trouble::Vpn(name, _) if name == crate::vpn::PRIVATE => {
            "The VPN for downloads isn't connecting. Try again in a moment.".into()
        }
        Trouble::Vpn(name, _) if name == crate::vpn::NONE => {
            "Set up a VPN first, under Settings, Downloads. Then try again.".into()
        }
        Trouble::Vpn(name, _) => format!("Connect {name} first, then try again."),
        Trouble::Other(why) => why,
    }
}

fn broken(why: Trouble) -> Check {
    let (words, fix) = match why {
        Trouble::Missing => (
            "They aren't set up yet. Atlas plays what you have without them, and needs them to download.".into(),
            Fix::Programs,
        ),
        Trouble::Vpn(..) => (trouble(why), Fix::Vpn),
        Trouble::Other(why) => (why, Fix::Restart),
    };
    Check::bad("Download programs", words, fix)
}

/// the numbers of the episodes that came out on this day or later
fn newest(list: &Value, since: &str) -> Vec<i64> {
    let list = list.as_array().into_iter().flatten();
    list.filter(|one| one["airDateUtc"].as_str().is_some_and(|date| date >= since))
        .filter_map(|one| one["id"].as_i64())
        .collect()
}

/// tests can't wait that long
fn idle() -> Duration {
    let test = if cfg!(debug_assertions) {
        std::env::var("ATLAS_IDLE").ok()
    } else {
        None
    };
    test.and_then(|seconds| seconds.parse().ok())
        .map(Duration::from_secs)
        .unwrap_or(IDLE)
}

pub enum Order {
    /// a title, for a show whether to get all of it or only the first season, and how many lines the picture should
    /// have (0: what the other titles have)
    Get(Item, bool, i64),
    /// only these parts of a show, and the lines the picture should have
    Pick(Item, Vec<Part>, i64),
    /// deleted here, so the programs shouldn't fetch it again
    #[cfg_attr(not(windows), allow(dead_code))]
    Gone(Gone),
    /// changed their mind
    Cancel(String),
    /// this person downloads without a vpn
    WithoutVpn,
    /// whether the programs start with windows: Some to change it, None to only look
    OnlyWhenNeeded(Option<bool>),
    /// whether new episodes and films are looked for without being asked
    #[cfg_attr(not(windows), allow(dead_code))]
    LookAlone(bool),
    /// look for the newest episodes of every followed show, once
    #[cfg_attr(not(windows), allow(dead_code))]
    LookNow,
    /// whether the programs can do their work. true: opens them for that
    #[cfg_attr(not(windows), allow(dead_code))]
    Checkup(bool),
    /// closes the programs and opens them again
    #[cfg_attr(not(windows), allow(dead_code))]
    Restart,
    /// opens the page of one of the programs, for somebody who wants to look into it
    Open(&'static str),
    /// the short code of the language subtitles are looked for in
    Language(String),
    /// the sites downloads come from
    Sources(Change),
    /// the vpn was set up anew, so it is looked for again
    VpnChanged,
    /// the window is closing: say when the programs are closed too. true: finish the downloads first
    Close(bool),
    /// the window is wanted again after all
    Stay,
}

/// a season and one of its episodes. 0 as the episode: the whole season
pub type Part = (i64, i64);

pub enum Change {
    Show,
    Add(String),
    Remove(i64),
    Save(PathBuf),
    Load(PathBuf),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Stage {
    /// waits until the person connected the vpn with this name; true: they may also go without
    Vpn(String, bool),
    Starting,
    /// how many episodes were looked for already and how many there are; 0 of 0 until that is known, and for films
    Searching(usize, usize),
    /// how far, from 0 to 1, the seconds left when known, and the bytes of all of it
    Downloading(f32, Option<u64>, f64),
    Adding,
    /// nobody has it now, so it is looked for again at this time; and why it wasn't found
    Waiting(f64, Why),
    /// there is nothing on this pc to download with
    NotSetUp,
    Failed(String),
    /// atlas on a nas gets it: what it says about that, and how far it is
    Far(String, Option<f32>),
    Done,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Why {
    Nowhere,
    /// it was found, but nobody sends it
    NotShared,
    /// the sites or the programs didn't answer
    NoAnswer,
}

impl Stage {
    /// closing now would interrupt it
    pub fn busy(&self) -> bool {
        matches!(
            self,
            Self::Vpn(..) | Self::Starting | Self::Searching(..) | Self::Downloading(..) | Self::Adding | Self::Far(..)
        )
    }

    pub fn words(&self) -> String {
        match self {
            Self::Vpn(name, _) if name == crate::vpn::PRIVATE => {
                "The VPN for downloads isn't connecting. Atlas keeps trying.".into()
            }
            Self::Vpn(name, _) if name == crate::vpn::NONE => {
                "Set up a VPN first, so nobody can see what you download.".into()
            }
            Self::Vpn(name, _) => format!("Connect {name} and this starts by itself."),
            Self::Starting => "Getting ready\u{2026}".into(),
            Self::Searching(done, all) if *done > 0 => {
                format!("Looking for it. {done} of {all} episodes checked so far.")
            }
            Self::Searching(..) => "Looking for it\u{2026}".into(),
            Self::Downloading(share, left, size) => {
                let left = match left {
                    Some(seconds) if *seconds >= 5400 => format!(" · about {} hours left", (seconds + 1800) / 3600),
                    Some(seconds) if *seconds >= 90 => format!(" · about {} minutes left", (seconds + 30) / 60),
                    Some(_) => " · almost there".into(),
                    None => String::new(),
                };
                let of = if *size > 0.0 {
                    format!(" of {}", crate::weight::exact(*size))
                } else {
                    String::new()
                };
                format!("Downloading {}%{of}{left}", (share * 100.0) as i32)
            }
            Self::Adding => "Adding it to your library\u{2026}".into(),
            Self::Waiting(_, why) => match why {
                Why::Nowhere => "In the queue. Nobody has it yet, so Atlas keeps looking.",
                Why::NotShared => "In the queue. Nobody is sharing it right now, so Atlas keeps looking.",
                Why::NoAnswer => "In the queue. The download sites didn't answer, so Atlas tries again later.",
            }
            .into(),
            Self::NotSetUp => "Atlas needs a few free programs to download things.".into(),
            Self::Failed(why) => why.clone(),
            Self::Far(words, _) => words.clone(),
            Self::Done => "Ready to watch".into(),
        }
    }
}

/// what sonarr looked for before it was asked for more of a show, so a cancelled request leaves nothing behind
#[derive(Clone, Debug, Default, PartialEq)]
struct Before {
    /// it didn't know the show at all
    new: bool,
    monitored: bool,
    /// new seasons were wanted by themselves
    news: bool,
    /// how good its episodes should be; 0 when that isn't known
    profile: i64,
    seasons: Vec<i64>,
    episodes: Vec<i64>,
}

#[derive(Clone, Debug)]
pub struct Wanted {
    pub item: Item,
    pub stage: Stage,
    pub all: bool,
    /// only these, when there are any
    pub parts: Vec<Part>,
    /// the lines the picture should have; 0 leaves it to what the other titles have
    pub size: i64,
    /// its number in sonarr or radarr; 0 until it is asked for
    number: i64,
    since: f64,
    moved: f64,
    /// how often it was looked for without finding it
    tries: usize,
    /// it has a number already but is to be looked for once more
    again: bool,
    /// only for shows, and only once sonarr was asked
    before: Option<Before>,
    /// the picked parts that were on their way when all of the show was asked for
    earlier: Option<Box<Wanted>>,
}

impl Wanted {
    /// one that atlas on a nas is getting. asked: somebody else still has to allow it
    pub fn far(row: &Value, asked: bool) -> Option<Self> {
        let text = |key: &str| row[key].as_str().unwrap_or_default().to_string();
        let name = text("name");
        let item = Item {
            id: text("id"),
            imdb: text("id"),
            kind: if row["kind"] == "movie" {
                Kind::Movie
            } else {
                Kind::Series
            },
            missing: true,
            sort_name: name.to_lowercase(),
            name,
            year: row["year"].as_i64().unwrap_or(0),
            overview: text("overview"),
            rating: row["rating"].as_f64().unwrap_or(0.0),
            seasons: row["seasons"].as_i64().unwrap_or(0),
            art: text("art"),
            wide_art: text("art"),
            ..Item::default()
        };
        let words = if asked {
            "Asked for. Somebody has to allow it first.".into()
        } else {
            text("words")
        };
        (!item.id.is_empty()).then(|| Self {
            item,
            stage: Stage::Far(words, row["share"].as_f64().map(|share| share as f32)),
            all: row["all"] == true,
            parts: parts(&row["parts"]),
            size: row["size"].as_i64().unwrap_or(0),
            number: 0,
            since: now(),
            moved: now(),
            tries: 0,
            again: false,
            before: None,
            earlier: None,
        })
    }

    fn wait(&mut self, why: Why) {
        self.stage = Stage::Waiting(now() + again(self.tries), why);
        self.tries += 1;
    }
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

    /// the newest episodes that are missing, of every show somebody follows. the answer is a sentence for the person
    fn look_now(&mut self) -> Result<String, String> {
        self.helpers().start().map_err(trouble)?;
        let failed = |why: String| {
            crate::log::write(&format!("new episodes: {why}"));
            "That didn't work. Try again in a moment.".to_string()
        };
        let server = self.server(false).ok_or("Sonarr isn't set up on this PC yet.")?;
        let missing = "/api/v3/wanted/missing?page=1&pageSize=1000&monitored=true\
                       &sortKey=episodes.airDateUtc&sortDirection=descending";
        let list = read(&server, missing).map_err(failed)?;
        let new = newest(&list["records"], &crate::library::date(now() - NEW * 86400.0)[..10]);
        if new.is_empty() {
            return Ok("Nothing new is missing.".into());
        }
        let words = if new.len() == 1 {
            "Looking for 1 new episode.".into()
        } else {
            format!("Looking for {} new episodes.", new.len())
        };
        let answer = server
            .call(
                "POST",
                "/api/v3/command",
                Some(&json!({"name": "EpisodeSearch", "episodeIds": new}).to_string()),
            )
            .map_err(failed)?;
        self.looking = serde_json::from_slice::<Value>(&answer)
            .ok()
            .and_then(|one| one["id"].as_i64());
        Ok(words)
    }

    fn check_up(&mut self, open: bool) -> Vec<Check> {
        if open && let Err(why) = self.helpers().start() {
            return vec![broken(why)];
        }
        let helpers = self.helpers();
        if !helpers.complete() {
            return vec![broken(Trouble::Missing)];
        }
        if !helpers.awake() {
            return vec![Check::good(
                "Download programs",
                "Ready. They are closed until you get something.",
            )];
        }
        health::programs(helpers)
    }

    /// the programs stay open until sonarr is through with it
    fn still_looking(&mut self) -> bool {
        let Some(number) = self.looking else { return false };
        let runs = self
            .server(false)
            .and_then(|server| read(&server, &format!("/api/v3/command/{number}")).ok());
        if !runs.is_some_and(|one| one["status"] == "queued" || one["status"] == "started") {
            self.looking = None;
        }
        self.looking.is_some()
    }

    /// the list as it is after the change, and a sentence when there is something to say
    fn sources(&mut self, change: Change) -> Result<(Vec<Source>, String), String> {
        self.helpers().start().map_err(trouble)?;
        let server = self
            .helpers()
            .server("prowlarr")
            .cloned()
            .ok_or("Prowlarr isn't set up on this PC yet.")?;
        let failed = |why: String| {
            crate::log::write(&format!("sources: {why}"));
            "That didn't work. Try again in a moment.".to_string()
        };
        let words = match change {
            Change::Show => sources::first(&server).map(|()| String::new()),
            Change::Add(site) => sources::add(&server, &[(site, String::new())]).map(|failed| {
                failed
                    .first()
                    .map(|name| format!("{name} didn't answer. Try another one."))
                    .unwrap_or_default()
            }),
            Change::Remove(number) => sources::remove(&server, number).map(|()| String::new()),
            Change::Save(file) => {
                sources::save(&server, &file).map(|()| "Saved. Give the file to anyone who uses Atlas.".to_string())
            }
            Change::Load(file) => sources::load(&server, &file),
        };
        let words = words.unwrap_or_else(failed);
        Ok((sources::all(&server).map_err(failed)?, words))
    }

    fn busy(&self) -> bool {
        self.wanted.iter().any(|one| one.stage.busy())
    }

    fn helpers(&mut self) -> &mut Helpers {
        let (home, use_vpn) = (&self.home, self.use_vpn);
        // they may have been set up since
        self.helpers.take_if(|helpers| !helpers.complete());
        self.helpers.get_or_insert_with(|| Helpers::find(home, use_vpn))
    }

    fn switch_on(&mut self) {
        if let Err(why) = self.helpers().start() {
            if crate::vpn::LEAVING.load(std::sync::atomic::Ordering::Relaxed) {
                return; // it was only cut short, so the titles stay as they are for the next start
            }
            let stage = match why {
                Trouble::Missing => Stage::NotSetUp,
                Trouble::Vpn(name, choice) => Stage::Vpn(name, choice),
                Trouble::Other(why) => Stage::Failed(why),
            };
            let before: Vec<Stage> = self.wanted.iter().map(|one| one.stage.clone()).collect();
            for one in self.wanted.iter_mut().filter(|one| one.stage.busy()) {
                one.stage = stage.clone();
            }
            if self.wanted.iter().map(|one| &one.stage).ne(&before) {
                self.tell();
            }
        } else if let Some(server) = self.helpers().server("prowlarr").cloned()
            && let Err(why) = sources::first(&server)
        {
            crate::log::write(&format!("sources: {why}"));
        }
        self.tell_gone();
        self.tell_language();
        self.last_busy = Instant::now();
    }

    fn tell_language(&mut self) {
        let Some(bazarr) = self
            .helpers()
            .server("bazarr")
            .filter(|server| !server.key.is_empty())
            .cloned()
        else {
            return;
        };
        if !self.language.is_empty()
            && let Err(why) = languages::fetch(&bazarr, &self.language)
        {
            crate::log::write(&format!("bazarr looks for subtitles as before: {why}"));
        }
    }

    /// what can't be told now, because the programs are closed, is kept for the next time
    fn tell_gone(&mut self) {
        if self.gone.is_empty() {
            return;
        }
        let torrents = self.helpers().server("qbittorrent").cloned();
        let mut left = Vec::new();
        for gone in std::mem::take(&mut self.gone) {
            // nothing here downloads, so nothing comes back
            let Some(server) = self.server(gone.film) else { continue };
            if let Err(why) = gone::remove(&server, torrents.as_ref(), &gone, false) {
                crate::log::write(&format!("a deleted title isn't known to be gone yet: {why}"));
                left.push(gone);
            }
        }
        self.gone = left;
        let list: Vec<Value> = self.gone.iter().map(Gone::to_file).collect();
        let _ = std::fs::write(self.home.join("gone.json"), Value::from(list).to_string());
    }

    /// a vpn that dropped is connected again, or waited for, before anything goes on
    fn keep_protected(&mut self) {
        let waiting = self.wanted.iter().any(|one| matches!(one.stage, Stage::Vpn(..)));
        let down = self.helpers().unprotected();
        // one that can only be waited for is looked at, not started, until it is there
        let can_switch = self.helpers().vpn.as_ref().is_some_and(|vpn| vpn.switches());
        if down && (can_switch || !waiting) || !down && waiting {
            for one in self
                .wanted
                .iter_mut()
                .filter(|one| matches!(one.stage, Stage::Vpn(..)) && !down)
            {
                one.stage = Stage::Starting;
                one.since = now();
            }
            self.switch_on();
        }
    }

    fn switch_off(&mut self) {
        if let Some(helpers) = self.helpers.as_mut().filter(|helpers| helpers.any_ours()) {
            helpers.stop();
        }
        if self.closing {
            self.post.send(Note::Closed);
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
        let mut queues: HashMap<bool, Vec<Value>> = HashMap::new();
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
                let answer = read(&server, "/api/v3/queue?pageSize=500").unwrap_or_default();
                answer["records"].as_array().cloned().unwrap_or_default()
            });
            follow(&server, &mut self.wanted[at], queue);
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

    fn server(&mut self, film: bool) -> Option<Server> {
        self.helpers().server(if film { "radarr" } else { "sonarr" }).cloned()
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

fn as_it_is(server: &Server, number: i64) -> Result<Before, String> {
    let show = read(server, &format!("/api/v3/series/{number}"))?;
    let episodes = read(server, &format!("/api/v3/episode?seriesId={number}"))?;
    let on = |list: &Value, key: &str| {
        numbers(
            list.as_array()
                .into_iter()
                .flatten()
                .filter(|one| one["monitored"] == true),
            key,
        )
    };
    Ok(Before {
        new: false,
        monitored: show["monitored"] == true,
        news: show["monitorNewItems"] == "all",
        profile: show["qualityProfileId"].as_i64().unwrap_or(0),
        seasons: on(&show["seasons"], "seasonNumber"),
        episodes: on(&episodes, "id"),
    })
}

/// puts a show back to how it was before it was asked for, and ends what that started
fn forget_show(server: &Server, one: &Wanted) -> Result<(), String> {
    let number = one.number;
    // one from before atlas remembered this counts as new
    let before = one.before.clone().unwrap_or(Before {
        new: true,
        ..Before::default()
    });
    let address = format!("/api/v3/series/{number}");
    let mut show = read(server, &address)?;
    if before.new && show["statistics"]["episodeFileCount"].as_i64().unwrap_or(0) == 0 {
        for record in read(server, "/api/v3/queue?pageSize=1000")?["records"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|record| record["seriesId"] == number)
        {
            take_out(server, record)?;
        }
        return server
            .call("DELETE", &format!("{address}?deleteFiles=false"), None)
            .map(|_| ());
    }
    let episodes = read(server, &format!("/api/v3/episode?seriesId={number}"))?;
    let keep = still_wanted(&before, one.all, &show, &episodes, &crate::library::date(now()));
    let seasons: HashSet<i64> = episodes
        .as_array()
        .into_iter()
        .flatten()
        .filter(|episode| episode["id"].as_i64().is_some_and(|id| keep.contains(&id)))
        .filter_map(|episode| episode["seasonNumber"].as_i64())
        .collect();
    if one.all {
        show["monitorNewItems"] = if before.news { "all" } else { "none" }.into();
    }
    show["monitored"] = (before.monitored || !keep.is_empty()).into();
    if before.profile > 0 {
        show["qualityProfileId"] = before.profile.into();
    }
    for season in show["seasons"].as_array_mut().into_iter().flatten() {
        let place = season["seasonNumber"].as_i64().unwrap_or(0);
        season["monitored"] = (before.seasons.contains(&place) || seasons.contains(&place)).into();
    }
    server.call("PUT", &address, Some(&show.to_string()))?;
    // changing a season changes its episodes, so each of them is said again
    let (on, off): (Vec<i64>, Vec<i64>) = numbers(episodes.as_array().into_iter().flatten(), "id")
        .into_iter()
        .partition(|id| keep.contains(id));
    watch_episodes(server, &on, true)?;
    watch_episodes(server, &off, false)?;
    let searching = end_searches(server, number, &seasons)?;
    end_unwanted(server, number)?;
    if searching {
        // sonarr doesn't stop a search that has begun, and it may still find something
        let server = server.clone();
        std::thread::spawn(move || {
            for _ in 0..SEARCH_ENDS {
                std::thread::sleep(LOOK);
                let going = end_searches(&server, number, &seasons).unwrap_or(true);
                if let Err(why) = end_unwanted(&server, number) {
                    crate::log::write(&format!("a cancelled download may go on: {why}"));
                }
                if !going {
                    return;
                }
            }
        });
    }
    Ok(())
}

/// the episodes that are wanted without this request: those from before, and what is still to come of a followed show
fn still_wanted(before: &Before, all: bool, show: &Value, episodes: &Value, today: &str) -> HashSet<i64> {
    // whoever asks for all of it gets the new ones too, so only for the others it says that somebody follows it
    let followed = !all && show["monitorNewItems"] == "all";
    let to_come = |episode: &Value| {
        episode["monitored"] == true && episode["airDateUtc"].as_str().is_none_or(|date| date > today)
    };
    let coming = episodes
        .as_array()
        .into_iter()
        .flatten()
        .filter(|episode| followed && to_come(episode));
    numbers(coming, "id")
        .into_iter()
        .chain(before.episodes.iter().copied())
        .collect()
}

/// takes back the searches that didn't begin yet. true: one is going on
fn end_searches(server: &Server, number: i64, keep: &HashSet<i64>) -> Result<bool, String> {
    let mut going = false;
    for one in read(server, "/api/v3/command")?
        .as_array()
        .into_iter()
        .flatten()
        .filter(|one| one["body"]["seriesId"] == number)
    {
        let whole = one["name"] == "SeriesSearch";
        let season = one["name"] == "SeasonSearch"
            && one["body"]["seasonNumber"]
                .as_i64()
                .is_some_and(|season| !keep.contains(&season));
        if (whole || season) && one["status"] == "queued" {
            server.call("DELETE", &format!("/api/v3/command/{}", one["id"]), None)?;
        }
        going |= (whole || season) && one["status"] == "started";
    }
    Ok(going)
}

/// ends the downloads of a show that hold nothing anybody wants
fn end_unwanted(server: &Server, number: i64) -> Result<(), String> {
    let episodes = read(server, &format!("/api/v3/episode?seriesId={number}"))?;
    let wanted: HashSet<i64> = numbers(
        episodes
            .as_array()
            .into_iter()
            .flatten()
            .filter(|one| one["monitored"] == true),
        "id",
    )
    .into_iter()
    .collect();
    let queue = read(server, "/api/v3/queue?pageSize=1000")?;
    let mine: Vec<&Value> = queue["records"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|record| record["seriesId"] == number)
        .collect();
    for record in unwanted(&mine, &wanted) {
        take_out(server, record)?;
    }
    Ok(())
}

/// a season comes as one download with a line for each episode. it stays when one of them is wanted
fn unwanted<'a>(queue: &[&'a Value], wanted: &HashSet<i64>) -> Vec<&'a Value> {
    let is_wanted = |record: &Value| record["episodeId"].as_i64().is_some_and(|id| wanted.contains(&id));
    let stays: HashSet<&str> = queue
        .iter()
        .filter(|record| is_wanted(record))
        .filter_map(|record| record["downloadId"].as_str())
        .collect();
    let mut seen = HashSet::new();
    queue
        .iter()
        .copied()
        .filter(|record| !is_wanted(record))
        .filter(|record| match record["downloadId"].as_str() {
            // the first line takes the whole download with it
            Some(id) => !stays.contains(id) && seen.insert(id),
            None => true,
        })
        .collect()
}

fn take_out(server: &Server, record: &Value) -> Result<(), String> {
    server
        .call(
            "DELETE",
            &format!(
                "/api/v3/queue/{}?removeFromClient=true&blocklist=false&skipRedownload=true",
                record["id"]
            ),
            None,
        )
        .map(|_| ())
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

/// adds the title with the quality and folder the person's other titles have. returns its number
fn ask_for(server: &Server, sites: Option<&Server>, wanted: &mut Wanted) -> Result<i64, String> {
    let film = wanted.item.kind == Kind::Movie;
    let word = word(film);
    // sonarr goes by the tvdb number, but finds a show whose number the catalogue doesn't have by this one too
    let imdb = format!("imdb:{}", wanted.item.id);
    let term = if film {
        imdb
    } else {
        discover::tvdb(&wanted.item.id).map_or(imdb, |number| format!("tvdb:{number}"))
    };
    let found = read(server, &format!("/api/v3/{word}/lookup?term={term}"))?;
    let mut title = found.get(0).cloned().ok_or("it is not known there")?;
    let some = !wanted.parts.is_empty();
    let all = if some {
        "none"
    } else if film || wanted.all {
        "all"
    } else {
        "firstSeason"
    };
    if let Some(number) = title["id"].as_i64().filter(|number| *number > 0) {
        if let Err(why) = second_chance(server, film, number) {
            crate::log::write(&format!("copies given up on before stay left out: {why}"));
        }
        if !film && wanted.before.is_none() {
            // one that is being added right now says that all of it is wanted
            wait_for_episodes(server, number);
            wanted.before = Some(as_it_is(server, number)?);
        }
        if !film && !some {
            // one it already has only looks for what is asked for now
            watch_seasons(server, number, wanted.all)?;
        }
        // it is here already, and nobody asked for another resolution: searching would download it a second time
        if film && wanted.size == 0 && title["hasFile"] == true {
            return Ok(number);
        }
        change_size(server, word, number, wanted)?;
        if some {
            // it may have been added a moment ago, by following it
            wait_for_episodes(server, number);
            look_for_parts(server, sites, number, &wanted.parts)?;
            return Ok(number);
        }
        if !film && title["seriesType"] == "anime" {
            look_for_anime(server, sites, number)?;
            return Ok(number);
        }
        // a second search for the same would only make both slower
        if is_searched(&read(server, "/api/v3/command")?, film, number, &[]) {
            return Ok(number);
        }
        let command = if film {
            json!({"name": "MoviesSearch", "movieIds": [number]})
        } else {
            json!({"name": "SeriesSearch", "seriesId": number})
        };
        send(server, "/api/v3/command", &command)?;
        return Ok(number);
    }
    let others = read(server, &format!("/api/v3/{word}"))?;
    let profiles = read(server, "/api/v3/qualityprofile")?;
    let folders = read(server, "/api/v3/rootfolder")?;
    let (profile, folder) =
        usual(&others, &profiles, &folders, wanted.item.anime).ok_or("it has no folder or quality yet")?;
    // whoever has a nas and still gets something here wants it on this pc, not in a folder the nas shares
    let folder = if crate::nas::known() && is_shared(&folder) {
        own_folder(server, &folders, wanted.item.anime, film)?
    } else {
        folder
    };
    title["qualityProfileId"] = if wanted.size > 0 {
        sized(server, &profiles, profile, wanted.size)?
    } else {
        profile
    }
    .into();
    title["rootFolderPath"] = folder.into();
    title["monitored"] = true.into();
    if film {
        title["minimumAvailability"] = "released".into();
        title["addOptions"] = json!({"searchForMovie": true});
    } else {
        title["seasonFolder"] = true.into();
        title["seriesType"] = if wanted.item.anime { "anime" } else { "standard" }.into();
        title["addOptions"] = json!({"monitor": all, "searchForMissingEpisodes": !some && !wanted.item.anime});
        // whoever wants all of it also wants what is still to come
        title["monitorNewItems"] = if wanted.all { "all" } else { "none" }.into();
    }
    let number = send(server, &format!("/api/v3/{word}"), &title)?["id"]
        .as_i64()
        .ok_or("it was not added")?;
    wanted.before = Some(Before {
        new: true,
        ..Before::default()
    });
    if some {
        wait_for_episodes(server, number);
        look_for_parts(server, sites, number, &wanted.parts)?;
    } else if !film && wanted.item.anime {
        wait_for_episodes(server, number);
        look_for_anime(server, sites, number)?;
    }
    Ok(number)
}

/// everything of it that is wanted and not here
fn look_for_anime(server: &Server, sites: Option<&Server>, number: i64) -> Result<(), String> {
    let show = read(server, &format!("/api/v3/series/{number}"))?;
    let seasons = show["seasons"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|season| season["monitored"] == true)
        .filter_map(|season| season["seasonNumber"].as_i64());
    let parts: Vec<Part> = seasons.filter(|season| *season > 0).map(|season| (season, 0)).collect();
    look_for_seasons(server, sites, number, &parts)
}

/// what comes as a whole needs no other search, which for anime goes through the episodes one by one
fn look_for_seasons(server: &Server, sites: Option<&Server>, number: i64, parts: &[Part]) -> Result<(), String> {
    let episodes = picked(server, number, parts)?;
    let today = crate::library::date(now());
    let wanted: Vec<i64> = parts
        .iter()
        .map(|part| part.0)
        .filter(|season| {
            episodes.iter().any(|one| {
                one["seasonNumber"] == *season
                    && one["hasFile"] != true
                    && one["airDateUtc"].as_str().is_some_and(|date| date <= today.as_str())
            })
        })
        .collect();
    let anime = read(server, &format!("/api/v3/series/{number}"))?["seriesType"] == "anime";
    let coming = sites
        .filter(|_| anime && !wanted.is_empty())
        .map(|sites| packs::get(server, sites, number, &wanted))
        .unwrap_or_default();
    // a second search for the same would only make both slower
    let running = is_searched(&read(server, "/api/v3/command")?, false, number, &[]);
    for season in wanted.iter().filter(|season| !running && !coming.contains(season)) {
        send(
            server,
            "/api/v3/command",
            &json!({"name": "SeasonSearch", "seriesId": number, "seasonNumber": season}),
        )?;
    }
    Ok(())
}

/// a show is there at once, but its episodes only when sonarr has read about them and sorted out which are wanted
pub fn wait_for_episodes(server: &Server, number: i64) {
    for _ in 0..30 {
        std::thread::sleep(Duration::from_millis(500));
        let commands = read(server, "/api/v3/command").unwrap_or_default();
        let reading = commands.as_array().into_iter().flatten().any(|one| {
            one["name"] == "RefreshSeries" && ["queued", "started"].iter().any(|status| one["status"] == *status)
        });
        let there = read(server, &format!("/api/v3/episode?seriesId={number}"))
            .is_ok_and(|list| list.as_array().is_some_and(|list| !list.is_empty()));
        if there && !reading {
            return;
        }
    }
}

/// the episodes these parts stand for
fn picked(server: &Server, number: i64, parts: &[Part]) -> Result<Vec<Value>, String> {
    let episodes = read(server, &format!("/api/v3/episode?seriesId={number}"))?;
    Ok(episodes
        .as_array()
        .into_iter()
        .flatten()
        .filter(|episode| holds(parts, episode))
        .cloned()
        .collect())
}

pub fn holds(parts: &[Part], episode: &Value) -> bool {
    let place = |key: &str| episode[key].as_i64().unwrap_or(-1);
    parts
        .iter()
        .any(|(season, number)| *season == place("seasonNumber") && (*number == 0 || *number == place("episodeNumber")))
}

fn watch_episodes(server: &Server, episodes: &[i64], on: bool) -> Result<(), String> {
    if !episodes.is_empty() {
        server.call(
            "PUT",
            "/api/v3/episode/monitor",
            Some(&json!({"episodeIds": episodes, "monitored": on}).to_string()),
        )?;
    }
    Ok(())
}

/// wants these parts and looks for them now. everything else about the show stays as it is
fn look_for_parts(server: &Server, sites: Option<&Server>, number: i64, parts: &[Part]) -> Result<(), String> {
    let episodes = picked(server, number, parts)?;
    let missing: Vec<&Value> = episodes.iter().filter(|episode| episode["hasFile"] != true).collect();
    if episodes.is_empty() {
        return Err("there is no such episode".into());
    }
    let path = format!("/api/v3/series/{number}");
    let mut show = read(server, &path)?;
    if show["monitored"] != true {
        show["monitored"] = true.into();
        server.call("PUT", &path, Some(&show.to_string()))?;
    }
    let ids = |list: &[&Value]| {
        list.iter()
            .filter_map(|episode| episode["id"].as_i64())
            .collect::<Vec<_>>()
    };
    watch_episodes(server, &ids(&missing), true)?;
    // a season is often shared as one piece, which only a search for the season finds
    let (seasons, single): (Vec<Part>, Vec<Part>) = parts.iter().partition(|(_, episode)| *episode == 0);
    if !seasons.is_empty() {
        look_for_seasons(server, sites, number, &seasons)?;
    }
    let single: Vec<&Value> = missing
        .into_iter()
        .filter(|episode| holds(&single, episode) && !holds(&seasons, episode))
        .collect();
    if !single.is_empty() {
        send(
            server,
            "/api/v3/command",
            &json!({"name": "EpisodeSearch", "episodeIds": ids(&single)}),
        )?;
    }
    Ok(())
}

/// how much of what was picked is here: nothing, some, or everything that was shown already
fn arrived(episodes: &[Value], today: &str) -> (bool, bool) {
    let mut shown = episodes
        .iter()
        .filter(|episode| {
            episode["hasFile"] == true || episode["airDateUtc"].as_str().is_some_and(|date| date <= today)
        })
        .peekable();
    let any = episodes.iter().any(|episode| episode["hasFile"] == true);
    (
        any,
        shown.peek().is_some() && shown.all(|episode| episode["hasFile"] == true),
    )
}

/// programs that tidy up block each copy that didn't start within half an hour, and for good. after a few bad days
/// nothing is left to choose from, so the older entries of a title are taken off that list before it is looked for
fn second_chance(server: &Server, film: bool, number: i64) -> Result<(), String> {
    let path = if film {
        format!("/api/v3/blocklist/movie?movieId={number}")
    } else {
        format!("/api/v3/blocklist?pageSize=1000&seriesIds={number}")
    };
    let answer = read(server, &path)?;
    let list = if film { &answer } else { &answer["records"] };
    let before = crate::library::date(now() - SECOND_CHANCE);
    let old: Vec<i64> = list
        .as_array()
        .into_iter()
        .flatten()
        .filter(|one| one[owner(film)] == number && one["date"].as_str().is_some_and(|date| date < before.as_str()))
        .filter_map(|one| one["id"].as_i64())
        .collect();
    if old.is_empty() {
        return Ok(());
    }
    server.call(
        "DELETE",
        "/api/v3/blocklist/bulk",
        Some(&json!({"ids": old}).to_string()),
    )?;
    crate::log::write(&format!("{} copies given up on before may be tried again", old.len()));
    Ok(())
}

/// is it the sites that are out of reach, rather than the title?
fn sites_silent(server: &Server) -> bool {
    let health = read(server, "/api/v3/health").unwrap_or_default();
    health.as_array().into_iter().flatten().any(|one| {
        one["type"] == "error"
            && one["source"]
                .as_str()
                .is_some_and(|source| source.starts_with("Indexer"))
    })
}

/// switches on looking for the first season or for all of them, and leaves what was on already
fn watch_seasons(server: &Server, number: i64, all: bool) -> Result<(), String> {
    let mut show = read(server, &format!("/api/v3/series/{number}"))?;
    show["monitored"] = true.into();
    if all {
        show["monitorNewItems"] = "all".into();
    }
    let mut seasons = Vec::new();
    for season in show["seasons"].as_array_mut().into_iter().flatten() {
        let place = season["seasonNumber"].as_i64().unwrap_or(0);
        if place == 1 || all && place > 0 {
            season["monitored"] = true.into();
            seasons.push(place);
        }
    }
    server.call("PUT", &format!("/api/v3/series/{number}"), Some(&show.to_string()))?;
    let episodes = read(server, &format!("/api/v3/episode?seriesId={number}"))?;
    let wanted: Vec<i64> = episodes
        .as_array()
        .into_iter()
        .flatten()
        .filter(|episode| {
            episode["seasonNumber"]
                .as_i64()
                .is_some_and(|season| seasons.contains(&season))
        })
        .filter_map(|episode| episode["id"].as_i64())
        .collect();
    server.call(
        "PUT",
        "/api/v3/episode/monitor",
        Some(&json!({"episodeIds": wanted, "monitored": true}).to_string()),
    )?;
    Ok(())
}

/// what the choices of atlas are called in sonarr and radarr
const SIZED: &str = "Atlas ";

/// a title that is already known there gets the resolution that is asked for now
fn change_size(server: &Server, word: &str, number: i64, wanted: &Wanted) -> Result<(), String> {
    let path = format!("/api/v3/{word}/{number}");
    let mut title = read(server, &path)?;
    let profiles = read(server, "/api/v3/qualityprofile")?;
    let now = title["qualityProfileId"].as_i64().unwrap_or(0);
    let chosen = profiles
        .as_array()
        .into_iter()
        .flatten()
        .any(|one| one["id"] == now && is_sized(one));
    if wanted.size == 0 && !chosen {
        return Ok(()); // set by the person, or never changed
    }
    let others = read(server, &format!("/api/v3/{word}"))?;
    let folders = read(server, "/api/v3/rootfolder")?;
    let (usual, _) = usual(&others, &profiles, &folders, wanted.item.anime).ok_or("it has no folder or quality yet")?;
    let wish = if wanted.size > 0 {
        sized(server, &profiles, usual, wanted.size)?
    } else {
        usual
    };
    if wish != now {
        title["qualityProfileId"] = wish.into();
        server.call("PUT", &path, Some(&title.to_string()))?;
    }
    Ok(())
}

fn is_sized(profile: &Value) -> bool {
    profile["name"].as_str().is_some_and(|name| name.starts_with(SIZED))
}

/// the number of the profile for this resolution. it is made the first time somebody asks for it
fn sized(server: &Server, profiles: &Value, usual: i64, size: i64) -> Result<i64, String> {
    let name = format!("{SIZED}{size}p");
    let list = || profiles.as_array().into_iter().flatten();
    // the usual one knows what this person wants to avoid
    let mut made = match list()
        .find(|one| one["id"] == usual)
        .and_then(|one| up_to(one, size, &name))
    {
        Some(made) => made,
        None => up_to(&read(server, "/api/v3/qualityprofile/schema")?, size, &name)
            .ok_or("this resolution is not known there")?,
    };
    if let Some(old) = list().find(|one| one["name"] == name.as_str()) {
        let number = old["id"].as_i64().ok_or("the resolution has no number")?;
        // an earlier atlas took nothing but this resolution
        if ["items", "cutoff", "upgradeAllowed"]
            .iter()
            .any(|part| old[part] != made[part])
        {
            made["id"] = number.into();
            server.call(
                "PUT",
                &format!("/api/v3/qualityprofile/{number}"),
                Some(&made.to_string()),
            )?;
        }
        return Ok(number);
    }
    send(server, "/api/v3/qualityprofile", &made)?["id"]
        .as_i64()
        .ok_or("the resolution was not accepted".into())
}

/// a profile like this one, but for this resolution, or the best below it while nobody has that. None when it has
/// nothing for it. whether a better one replaces it later stays as it is in the usual profile. exact copies of discs
/// are left out, they are several times as large and look the same on nearly every screen
fn up_to(like: &Value, size: i64, name: &str) -> Option<Value> {
    /// anything smaller looks bad on every screen
    const LEAST: i64 = 720;
    fn fits(quality: &Value, size: i64) -> bool {
        let name = quality["name"].as_str().unwrap_or_default().to_lowercase();
        quality["resolution"]
            .as_i64()
            .is_some_and(|lines| (LEAST..=size).contains(&lines))
            && !["remux", "br-disk", "raw"].iter().any(|part| name.contains(part))
    }
    let mut made = like.clone();
    let mut best = None;
    for one in made["items"].as_array_mut()? {
        let group = one["items"].as_array().is_some_and(|inside| !inside.is_empty());
        let good = if group {
            one["items"]
                .as_array()?
                .iter()
                .all(|inside| fits(&inside["quality"], size))
        } else {
            fits(&one["quality"], size)
        };
        one["allowed"] = good.into();
        for inside in one["items"].as_array_mut().into_iter().flatten() {
            inside["allowed"] = good.into();
        }
        if good {
            // the list goes from worst to best
            let lines = if group {
                &one["items"][0]["quality"]["resolution"]
            } else {
                &one["quality"]["resolution"]
            };
            best = Some((
                lines == size,
                if group {
                    one["id"].clone()
                } else {
                    one["quality"]["id"].clone()
                },
            ));
        }
    }
    made["cutoff"] = best.filter(|(there, _)| *there)?.1;
    made["name"] = name.into();
    made.as_object_mut()?.remove("id");
    Some(made)
}

/// the quality and folder most titles of this kind have; for the very first title, a sensible one
pub fn usual(others: &Value, profiles: &Value, folders: &Value, anime: bool) -> Option<(i64, String)> {
    let list = |value: &Value| value.as_array().cloned().unwrap_or_default();
    let is_anime = |text: &Value| text.as_str().unwrap_or_default().to_lowercase().contains("anime");
    let alike: Vec<Value> = list(others)
        .into_iter()
        .filter(|one| {
            (one["seriesType"] == "anime" || is_anime(&one["rootFolderPath"]) || is_anime(&one["path"])) == anime
        })
        .collect();
    let mut counts: HashMap<i64, usize> = HashMap::new();
    let mut profiles = list(profiles);
    // one title in another resolution says nothing about the next
    let chosen: Vec<i64> = profiles
        .iter()
        .filter(|one| is_sized(one))
        .filter_map(|one| one["id"].as_i64())
        .collect();
    profiles.retain(|one| !is_sized(one));
    for id in alike
        .iter()
        .filter_map(|one| one["qualityProfileId"].as_i64())
        .filter(|id| !chosen.contains(id))
    {
        *counts.entry(id).or_default() += 1;
    }
    let most = counts
        .into_iter()
        .max_by_key(|(id, count)| (*count, -id))
        .map(|(id, _)| id);
    let named = |part: &str| {
        profiles
            .iter()
            .find(|one| one["name"].as_str().unwrap_or_default().contains(part))
    };
    let profile = most.or_else(|| named("1080p").or(profiles.first())?["id"].as_i64())?;
    let folders = list(folders);
    let folder = folders
        .iter()
        .find(|one| is_anime(&one["path"]) == anime)
        .or(folders.first())?["path"]
        .as_str()?;
    Some((profile, folder.to_string()))
}

fn is_shared(folder: &str) -> bool {
    folder.starts_with("\\\\")
}

/// a folder of the program that is on a disk of this pc. true: it is there already, false: it goes beside the others
fn on_disk(folders: &Value, anime: bool, film: bool) -> Option<(String, bool)> {
    let paths: Vec<&str> = folders
        .as_array()?
        .iter()
        .filter_map(|one| one["path"].as_str())
        .filter(|path| !is_shared(path))
        .collect();
    if let Some(path) = paths.iter().find(|path| path.to_lowercase().contains("anime") == anime) {
        return Some((path.to_string(), true));
    }
    let (above, _) = paths.first()?.trim_end_matches('\\').rsplit_once('\\')?;
    let name = match (anime, film) {
        (false, true) => "Movies",
        (false, false) => "TV Shows",
        (true, true) => "Anime Movies",
        (true, false) => "Anime",
    };
    Some((format!("{above}\\{name}"), false))
}

fn own_folder(server: &Server, folders: &Value, anime: bool, film: bool) -> Result<String, String> {
    let (folder, known) = on_disk(folders, anime, film).ok_or("there is no folder on this pc for it")?;
    if !known {
        std::fs::create_dir_all(&folder).map_err(|why| why.to_string())?;
        send(server, "/api/v3/rootfolder", &json!({"path": folder}))?;
    }
    Ok(folder)
}

/// where a title is on its way into the library
fn follow(server: &Server, wanted: &mut Wanted, queue: &[Value]) {
    let film = wanted.item.kind == Kind::Movie;
    let mine: Vec<&Value> = queue
        .iter()
        .filter(|record| record[owner(film)] == wanted.number)
        .collect();
    if !mine.is_empty() {
        let stage = progress(&mine);
        let share = |stage: &Stage| {
            if let Stage::Downloading(share, ..) = stage {
                *share
            } else {
                -1.0
            }
        };
        if share(&stage) != share(&wanted.stage) || stage == Stage::Adding {
            wanted.moved = now();
        }
        wanted.since = now();
        wanted.stage = stage;
        if now() - wanted.moved > STUCK {
            // out of the way, so the next search may take another copy
            for id in mine.iter().filter_map(|record| record["id"].as_i64()) {
                if let Err(why) = server.call(
                    "DELETE",
                    &format!("/api/v3/queue/{id}?removeFromClient=true&blocklist=true&skipRedownload=true"),
                    None,
                ) {
                    crate::log::write(&format!("a download that stands still stays: {why}"));
                }
            }
            wanted.wait(Why::NotShared);
        }
        return;
    }
    if !wanted.parts.is_empty() {
        let Ok(episodes) = picked(server, wanted.number, &wanted.parts) else {
            return;
        };
        if now() - wanted.since >= search_time() && still_searched(server, wanted, &episodes) {
            return;
        }
        let (any, every) = arrived(&episodes, &crate::library::date(now()));
        // some of a season may have come alone, and the rest of it is still looked for
        if every || any && now() - wanted.since >= search_time() {
            wanted.stage = Stage::Done;
        } else if now() - wanted.since >= search_time() {
            wanted.wait(if sites_silent(server) {
                Why::NoAnswer
            } else {
                Why::Nowhere
            });
        }
        return;
    }
    let Ok(known) = read(server, &format!("/api/v3/{}/{}", word(film), wanted.number)) else {
        return;
    };
    let here = known["hasFile"] == true || known["statistics"]["episodeFileCount"].as_i64().unwrap_or(0) > 0;
    // a show with some episodes may still be looking for the others
    let searching = now() - wanted.since < if here { 20.0 } else { search_time() };
    if !searching && !(film && here) {
        let episodes = if film {
            Value::Null
        } else {
            read(server, &format!("/api/v3/episode?seriesId={}", wanted.number)).unwrap_or_default()
        };
        let asked: Vec<Value> = episodes
            .as_array()
            .into_iter()
            .flatten()
            .filter(|one| one["monitored"] == true && one["hasFile"] != true)
            .cloned()
            .collect();
        if still_searched(server, wanted, &asked) {
            return;
        }
    }
    if here && (film || !searching) {
        wanted.stage = Stage::Done;
    } else if !searching {
        wanted.wait(if sites_silent(server) {
            Why::NoAnswer
        } else {
            Why::Nowhere
        });
    }
}

/// a long show takes hours, because its episodes are looked for one after the other. says how far that is
fn still_searched(server: &Server, wanted: &mut Wanted, episodes: &[Value]) -> bool {
    let film = wanted.item.kind == Kind::Movie;
    let ids: Vec<i64> = numbers(episodes.iter(), "id");
    let commands = read(server, "/api/v3/command").unwrap_or_default();
    if !is_searched(&commands, film, wanted.number, &ids) {
        return false;
    }
    let done = episodes
        .iter()
        .filter(|one| {
            one["lastSearchTime"]
                .as_str()
                .is_some_and(|at| at >= crate::library::date(wanted.since).as_str())
        })
        .count();
    wanted.stage = Stage::Searching(done, episodes.len());
    true
}

/// whether sonarr or radarr is looking for this title now, or is about to. `episodes`: a search that only names these
/// counts too
fn is_searched(commands: &Value, film: bool, number: i64, episodes: &[i64]) -> bool {
    let holds = |list: &Value, wanted: &[i64]| {
        list.as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_i64)
            .any(|id| wanted.contains(&id))
    };
    commands.as_array().into_iter().flatten().any(|one| {
        let body = &one["body"];
        one["name"].as_str().is_some_and(|name| name.ends_with("Search"))
            && (one["status"] == "queued" || one["status"] == "started")
            && if film {
                holds(&body["movieIds"], &[number])
            } else {
                body["seriesId"] == number || holds(&body["episodeIds"], episodes)
            }
    })
}

/// all of a title's downloads as one
fn progress(records: &[&Value]) -> Stage {
    // a whole season has a line for each episode, and each of them gives the size of all of it
    let mut counted = HashSet::new();
    let records: Vec<&Value> = records
        .iter()
        .copied()
        .filter(|record| record["downloadId"].as_str().is_none_or(|id| counted.insert(id)))
        .collect();
    let sum = |key: &str| records.iter().filter_map(|record| record[key].as_f64()).sum::<f64>();
    let (size, left) = (sum("size"), sum("sizeleft"));
    if size > 0.0 && left <= 0.0 {
        return Stage::Adding;
    }
    let time = records
        .iter()
        .filter_map(|record| seconds(record["timeleft"].as_str()?))
        .max();
    Stage::Downloading(if size > 0.0 { (1.0 - left / size) as f32 } else { 0.0 }, time, size)
}

/// "1.02:03:04" (days, hours, minutes, seconds)
fn seconds(text: &str) -> Option<u64> {
    let (days, clock) = text
        .split_once('.')
        .filter(|(days, _)| !days.contains(':'))
        .unwrap_or(("0", text));
    let mut total = days.parse::<u64>().ok()? * 24;
    for (n, part) in clock.split(':').enumerate() {
        let value = part.split('.').next()?.parse::<u64>().ok()?;
        total = if n == 0 { total + value } else { total * 60 + value };
    }
    Some(total)
}

fn to_file(one: &Wanted) -> Value {
    let next = if let Stage::Waiting(at, _) = one.stage {
        Some(at)
    } else {
        None
    };
    json!({
        "id": one.item.id,
        "film": one.item.kind == Kind::Movie,
        "name": one.item.name,
        "year": one.item.year,
        "anime": one.item.anime,
        "art": one.item.art,
        "overview": one.item.overview,
        "all": one.all,
        "parts": one.parts,
        "size": one.size,
        "number": one.number,
        "busy": one.stage.busy(),
        "tries": one.tries,
        "next": next,
        "before": one.before.as_ref().map(before_to_file),
        "earlier": one.earlier.as_deref().map(to_file),
    })
}

fn before_to_file(before: &Before) -> Value {
    json!({
        "new": before.new,
        "monitored": before.monitored,
        "news": before.news,
        "profile": before.profile,
        "seasons": before.seasons,
        "episodes": before.episodes,
    })
}

fn before_from_file(kept: &Value) -> Option<Before> {
    let list = |key: &str| {
        kept[key]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_i64)
            .collect()
    };
    kept.is_object().then(|| Before {
        new: kept["new"] == true,
        monitored: kept["monitored"] == true,
        news: kept["news"] == true,
        profile: kept["profile"].as_i64().unwrap_or(0),
        seasons: list("seasons"),
        episodes: list("episodes"),
    })
}

/// [[season, episode], ...]
pub fn parts(list: &Value) -> Vec<Part> {
    list.as_array()
        .into_iter()
        .flatten()
        .filter_map(|part| Some((part[0].as_i64()?, part[1].as_i64()?)))
        .collect()
}

fn from_file(kept: &Value) -> Option<Wanted> {
    let text = |key: &str| kept[key].as_str().unwrap_or_default().to_string();
    let name = text("name");
    let item = Item {
        id: text("id"),
        kind: if kept["film"] == true {
            Kind::Movie
        } else {
            Kind::Series
        },
        missing: true,
        anime: kept["anime"] == true,
        sort_name: name.to_lowercase(),
        name,
        year: kept["year"].as_i64().unwrap_or(0),
        overview: text("overview"),
        art: text("art"),
        wide_art: text("art"),
        ..Item::default()
    };
    let next = kept["next"].as_f64();
    // one that failed for another reason isn't tried again by itself
    ((kept["busy"] == true || next.is_some()) && !item.id.is_empty()).then(|| Wanted {
        item,
        stage: next.map_or(Stage::Starting, |at| Stage::Waiting(at, Why::Nowhere)),
        all: kept["all"] == true,
        parts: parts(&kept["parts"]),
        size: kept["size"].as_i64().unwrap_or(0),
        number: kept["number"].as_i64().unwrap_or(0),
        since: now(),
        moved: now(),
        tries: kept["tries"].as_u64().unwrap_or(0) as usize,
        again: false,
        before: before_from_file(&kept["before"]),
        earlier: from_file(&kept["earlier"]).map(Box::new),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_comes_to_this_pc_never_lands_in_a_shared_folder() {
        let folders = json!([{"path": "D:\\Media\\Anime Movies"}, {"path": "\\\\nas\\Media\\Movies"}]);
        assert_eq!(
            on_disk(&folders, false, true),
            Some(("D:\\Media\\Movies".into(), false))
        );
        assert_eq!(
            on_disk(&folders, true, true),
            Some(("D:\\Media\\Anime Movies".into(), true))
        );
        assert_eq!(on_disk(&json!([{"path": "\\\\nas\\Media\\Movies"}]), false, true), None);
    }

    #[test]
    fn a_picked_episode_is_only_that_one() {
        let missing = json!([{"id": 3, "airDateUtc": "2026-12-20T02:00:00Z"}, {"id": 2,
            "airDateUtc": "2026-09-24T02:00:00Z"}, {"id": 1, "airDateUtc": "2019-01-01T02:00:00Z"}, {"id": 4}]);
        assert_eq!(newest(&missing, "2026-09-24"), [3, 2]);
        let one = |season: i64, number: i64, here: bool, date: &str| {
            json!({"seasonNumber": season,
            "episodeNumber": number, "hasFile": here, "airDateUtc": date})
        };
        assert!(
            holds(&[(3, 5)], &one(3, 5, false, ""))
                && !holds(&[(3, 5)], &one(3, 6, false, ""))
                && !holds(&[(3, 5)], &one(5, 3, false, ""))
        );
        assert!(
            holds(&[(23, 0)], &one(23, 9, false, ""))
                && !holds(&[(23, 0)], &one(22, 9, false, ""))
                && !holds(&[], &one(1, 1, false, ""))
        );
        let season = [
            one(1, 1, true, "2026-01-01"),
            one(1, 2, false, "2026-01-08"),
            one(1, 3, false, "2027-01-01"),
        ];
        assert_eq!(arrived(&season, "2026-12-22"), (true, false));
        // what comes next year doesn't keep it waiting
        assert_eq!(
            arrived(&[season[0].clone(), season[2].clone()], "2026-12-22"),
            (true, true)
        );
        assert_eq!(arrived(&season[2..], "2026-12-22"), (false, false));
        assert_eq!(parts(&json!([[23, 0], [3, 5], ["x"]])), [(23, 0), (3, 5)]);
    }

    #[test]
    fn cancelling_leaves_what_was_wanted_before() {
        let episode = |id: i64, on: bool, date: &str| json!({"id": id, "monitored": on, "airDateUtc": date});
        let episodes = json!([
            episode(1, true, "2005-01-01"),
            episode(2, true, "2026-10-01"),
            episode(3, true, "2027-01-08")
        ]);
        let before = Before {
            episodes: vec![2],
            ..Before::default()
        };
        let kept = |all: bool, news: &str| {
            let mut kept: Vec<i64> =
                still_wanted(&before, all, &json!({"monitorNewItems": news}), &episodes, "2026-12-22")
                    .into_iter()
                    .collect();
            kept.sort();
            kept
        };
        assert_eq!(
            (kept(true, "all"), kept(false, "none"), kept(false, "all")),
            (vec![2], vec![2], vec![2, 3])
        );

        let line =
            |id: i64, episode: i64, download: &str| json!({"id": id, "episodeId": episode, "downloadId": download});
        let queue = [
            line(10, 1, "old season"),
            line(11, 4, "old season"),
            line(12, 2, "picked"),
            line(13, 5, "both"),
            line(14, 2, "both"),
        ];
        let gone: Vec<i64> = numbers(
            unwanted(&queue.iter().collect::<Vec<_>>(), &HashSet::from([2])).into_iter(),
            "id",
        );
        assert_eq!(gone, [10]);
    }

    #[test]
    fn a_restart_does_not_forget_what_cancelling_goes_back_to() {
        let mut one = from_file(&json!({"id": "tt1", "name": "Show", "busy": true, "all": true})).unwrap();
        assert!(one.before.is_none() && one.earlier.is_none());
        one.before = Some(Before {
            monitored: true,
            profile: 4,
            seasons: vec![23],
            episodes: vec![7, 8],
            ..Before::default()
        });
        one.earlier = from_file(&json!({"id": "tt1", "name": "Show", "busy": true, "parts": [[23, 0]], "number": 6}))
            .map(Box::new);
        let again = from_file(&to_file(&one)).unwrap();
        assert_eq!(again.before, one.before);
        assert_eq!(
            again.earlier.map(|one| (one.parts, one.number)),
            Some((vec![(23, 0)], 6))
        );
    }

    /// needs the programs of a nas, and asks for a show they don't have: ATLAS_TEST_SHOW=tt... cargo test real_cancel
    /// -- --ignored
    #[test]
    #[ignore]
    #[cfg(not(windows))]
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

    #[test]
    fn reads_the_time_left() {
        assert_eq!(seconds("00:12:30"), Some(750));
        assert_eq!(seconds("1.02:00:00"), Some(26 * 3600));
        assert_eq!(seconds("soon"), None);
    }

    #[test]
    fn what_waits_is_kept_and_what_failed_is_not() {
        let kept =
            json!({"id": "tt1", "film": true, "name": "Heat", "busy": false, "tries": 2, "next": 5000.0, "number": 7});
        let one = from_file(&kept).unwrap();
        assert_eq!(
            (one.stage.clone(), one.tries, one.number),
            (Stage::Waiting(5000.0, Why::Nowhere), 2, 7)
        );
        assert!(!one.stage.busy());
        assert_eq!(to_file(&one)["next"], 5000.0);
        assert!(from_file(&json!({"id": "tt1", "film": true, "name": "Heat", "busy": false})).is_none());
        assert_eq!((again(0), again(2), again(50)), (3600.0, 21_600.0, 43_200.0));
    }

    #[test]
    fn several_downloads_count_as_one() {
        let (a, b) = (
            json!({"size": 100, "sizeleft": 0}),
            json!({"size": 300, "sizeleft": 200, "timeleft": "00:02:00"}),
        );
        assert_eq!(progress(&[&a, &b]), Stage::Downloading(0.5, Some(120), 400.0));
        // two episodes of one season's download, beside another download
        let (pack, other) = (
            json!({"downloadId": "pack", "size": 100, "sizeleft": 50}),
            json!({"downloadId": "other", "size": 300, "sizeleft": 250}),
        );
        assert_eq!(progress(&[&pack, &pack, &other]), Stage::Downloading(0.25, None, 400.0));
        assert_eq!(progress(&[&a]), Stage::Adding);
    }

    #[test]
    fn makes_a_profile_for_a_resolution_and_the_best_below_it() {
        let quality = |id: i64, name: &str, size: i64| {
            json!({"quality": {"id": id, "name": name, "resolution": size},
            "items": [], "allowed": true})
        };
        let like = json!({"id": 10, "name": "Mine", "cutoff": 31, "upgradeAllowed": true, "minFormatScore": -5000,
            "items": [
            quality(4, "HDTV-720p", 720),
            {"id": 1001, "name": "1080p", "allowed": true, "items": [quality(3, "WEBDL-1080p", 1080), quality(7,
                "Bluray-1080p", 1080)]},
            quality(30, "Remux-1080p", 1080), quality(19, "Bluray-2160p", 2160), quality(31, "Remux-2160p", 2160)]});
        let made = up_to(&like, 1080, "Atlas 1080p").unwrap();
        let on: Vec<bool> = made["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|one| one["allowed"] == true)
            .collect();
        assert_eq!(on, [true, true, false, false, false]);
        assert!(
            made["cutoff"] == 1001
                && made["upgradeAllowed"] == true
                && made["minFormatScore"] == -5000
                && made["id"].is_null()
        );
        assert_eq!(up_to(&like, 2160, "x").unwrap()["cutoff"], 19);
        assert!(up_to(&like, 480, "x").is_none());
    }

    /// needs radarr and sonarr running, and leaves them as they were: cargo test real_profiles -- --ignored
    #[test]
    #[ignore]
    fn real_profiles() {
        let helpers = Helpers::find(&std::env::temp_dir(), true);
        for id in ["radarr", "sonarr"] {
            let server = helpers.server(id).unwrap();
            let before = read(server, "/api/v3/qualityprofile").unwrap();
            for size in [2160, 1080, 720] {
                let number = sized(server, &before, before[0]["id"].as_i64().unwrap(), size).unwrap();
                let made = read(server, &format!("/api/v3/qualityprofile/{number}")).unwrap();
                println!("{id} {} {number}", made["name"]);
                if !before.as_array().unwrap().iter().any(|one| one["id"] == number) {
                    server
                        .call("DELETE", &format!("/api/v3/qualityprofile/{number}"), None)
                        .unwrap();
                }
            }
        }
    }

    #[test]
    fn a_chosen_resolution_does_not_become_the_usual_one() {
        let others = json!([{"qualityProfileId": 9, "path": "D:\\TV\\A"}, {"qualityProfileId": 9, "path": "D:\\TV\\B"},
            {"qualityProfileId": 7, "path": "D:\\TV\\C"}]);
        let profiles = json!([{"id": 7, "name": "Mine"}, {"id": 9, "name": "Atlas 2160p"}]);
        assert_eq!(
            usual(&others, &profiles, &json!([{"path": "D:\\TV"}]), false),
            Some((7, "D:\\TV".into()))
        );
    }

    #[test]
    fn takes_the_quality_and_folder_most_titles_have() {
        let others = json!([{"qualityProfileId": 7, "path": "D:\\TV\\A"}, {"qualityProfileId": 7, "path": "D:\\TV\\B"},
                            {"qualityProfileId": 8, "path": "D:\\Anime\\C", "seriesType": "anime"}]);
        let profiles = json!([{"id": 1, "name": "Any"}, {"id": 4, "name": "HD-1080p"}]);
        let folders = json!([{"path": "D:\\TV"}, {"path": "D:\\Anime"}]);
        assert_eq!(usual(&others, &profiles, &folders, false), Some((7, "D:\\TV".into())));
        assert_eq!(usual(&others, &profiles, &folders, true), Some((8, "D:\\Anime".into())));
        assert_eq!(
            usual(&json!([]), &profiles, &folders, false),
            Some((4, "D:\\TV".into()))
        );
        assert_eq!(usual(&json!([]), &profiles, &json!([]), false), None);
    }

    #[test]
    fn a_long_search_is_noticed() {
        let commands = json!([
            {"name": "MissingEpisodeSearch", "status": "started", "body": {"seriesId": 22}},
            {"name": "EpisodeSearch", "status": "queued", "body": {"episodeIds": [5, 6]}},
            {"name": "SeriesSearch", "status": "completed", "body": {"seriesId": 30}},
            {"name": "RefreshSeries", "status": "started", "body": {"seriesId": 31}},
            {"name": "MoviesSearch", "status": "started", "body": {"movieIds": [7]}},
        ]);
        assert!(
            is_searched(&commands, false, 22, &[])
                && is_searched(&commands, false, 40, &[6])
                && is_searched(&commands, true, 7, &[])
        );
        assert!(
            !is_searched(&commands, false, 30, &[])
                && !is_searched(&commands, false, 31, &[])
                && !is_searched(&commands, true, 22, &[])
                && !is_searched(&commands, false, 7, &[8])
        );
        assert_eq!(
            Stage::Searching(19, 89).words(),
            "Looking for it. 19 of 89 episodes checked so far."
        );
        assert_eq!(Stage::Searching(0, 89).words(), "Looking for it\u{2026}");
    }
}
