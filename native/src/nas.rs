//! atlas on a nas, for people who have one: what is there plays here, and what somebody wants is got there. without one
//! nothing in here runs. signing in happens on the nas's own page, so this program never sees a password
use crate::app::{Note, Post};
use crate::get::{Order, Wanted};
use crate::http::{self, Server};
use crate::library::Kind;
use crate::scan;
use serde_json::{Value, json};
use std::net::{IpAddr, SocketAddr, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

/// where atlas on a nas answers
const PORT: u16 = 8700;
/// how often it is asked while something is on its way, while somebody signs in, and otherwise
const BUSY: Duration = Duration::from_secs(4);
const SIGNING: Duration = Duration::from_secs(2);
const QUIET: Duration = Duration::from_secs(60);
/// jellyfin forgets a code after ten minutes
const CODE_LASTS: Duration = Duration::from_secs(600);
/// jellyfin needs a moment to notice a new file, so its list is read a few more times after something arrived
const SETTLES: Duration = Duration::from_secs(180);
const LOOK_AGAIN: Duration = Duration::from_secs(30);
/// a computer at home answers much faster than this
const KNOCK: Duration = Duration::from_millis(500);

/// what is needed to talk to it. only there while it can be reached
pub struct Link {
    pub atlas: Server,
    pub jellyfin: Server,
    pub user: String,
}

static LINK: RwLock<Option<Arc<Link>>> = RwLock::new(None);
static KNOWN: AtomicBool = AtomicBool::new(false);

pub fn link() -> Option<Arc<Link>> {
    LINK.read().unwrap().clone()
}

/// there is one, whether or not it can be reached now
pub fn known() -> bool {
    KNOWN.load(Ordering::Relaxed)
}

/// where a video there is played from: the file itself, unchanged
pub fn video(id: &str) -> Option<String> {
    link().map(|link| format!("{}/Videos/{id}/stream?static=true", link.jellyfin.address))
}

/// proves to the nas who is watching. it is sent with the request and is no part of an address, which would end up in
/// logs
pub fn header() -> Option<String> {
    link().map(|link| format!("Authorization: MediaBrowser Token=\"{}\"", link.jellyfin.token))
}

/// what is remembered of it. the sign-in is kept apart, encrypted
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Saved {
    pub name: String,
    /// jellyfin's own number, so the sign-in never goes to another machine that has the same address somewhere else
    pub server: String,
    /// where it was found, and where it is reached from elsewhere
    pub places: Vec<String>,
    pub user: String,
    pub person: String,
}

impl Saved {
    pub fn from_file(kept: &Value) -> Option<Self> {
        let text = |key: &str| kept[key].as_str().unwrap_or_default().to_string();
        let places: Vec<String> = kept["places"]
            .as_array()?
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect();
        let saved = Self {
            name: text("name"),
            server: text("server"),
            places,
            user: text("user"),
            person: text("person"),
        };
        (!saved.places.is_empty() && !saved.server.is_empty() && !saved.user.is_empty()).then_some(saved)
    }

    pub fn to_file(&self) -> Value {
        json!({"name": self.name, "server": self.server, "places": self.places, "user": self.user,
            "person": self.person})
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Step {
    #[default]
    Quiet,
    Searching,
    /// addresses and names
    Found(Vec<(String, String)>),
    /// somebody has to confirm this code on that page
    Code(String, String),
    Trouble(String),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    pub step: Step,
    /// its name, and who is signed in
    pub known: Option<(String, String)>,
    pub reachable: bool,
    /// this person gets and deletes things there without asking
    pub decides: bool,
}

pub enum Ask {
    Find,
    Connect(String),
    /// not now after all
    Stop,
    Leave,
    /// get, pick or cancel something there
    Order(Order),
    Delete(String),
    /// subtitles that lie beside the video
    Words(String),
}

/// subtitles beside a video: address, name and language
pub type Words = (String, String, String);

struct Signing {
    saved: Saved,
    server: Server,
    secret: String,
    until: Instant,
}

struct Worker {
    saved: Option<Saved>,
    token: String,
    signing: Option<Signing>,
    state: State,
    getting: Vec<Wanted>,
    /// until when the library there may still change
    settling: Option<Instant>,
    post: Post,
}

/// `notice`: whether to look for one by itself, so somebody who has a nas doesn't have to know about connecting it
pub fn start(saved: Option<Saved>, token: String, notice: bool, post: Post) -> Sender<Ask> {
    let (sender, asks) = channel();
    let saved = saved.filter(|_| !token.is_empty());
    KNOWN.store(saved.is_some(), Ordering::Relaxed);
    let state = State {
        known: saved.as_ref().map(|saved| (saved.name.clone(), saved.person.clone())),
        ..State::default()
    };
    std::thread::spawn(move || {
        if notice && saved.is_none() {
            post.send(Note::NasNearby(find().into_iter().next()));
        }
        Worker {
            saved,
            token,
            signing: None,
            state,
            getting: Vec::new(),
            settling: None,
            post,
        }
        .work(&asks)
    });
    sender
}

fn read(server: &Server, path: &str) -> Result<Value, String> {
    serde_json::from_slice(&server.get(path)?).map_err(|why| why.to_string())
}

/// "nas", "192.168.1.5:8700" or a whole address -> one that can be asked
fn address(typed: &str) -> Option<String> {
    let typed = typed.trim().trim_end_matches('/');
    let (scheme, rest) = typed.split_once("://").unwrap_or(("http", typed));
    let host = rest.split('/').next()?;
    if host.is_empty() || !matches!(scheme, "http" | "https") || rest.contains(char::is_whitespace) {
        return None;
    }
    let port = if host.contains(':') || scheme == "https" {
        String::new()
    } else {
        format!(":{PORT}")
    };
    Some(format!("{scheme}://{host}{port}"))
}

/// atlas says where jellyfin is: a whole address, or only the port on the same machine
fn beside(atlas: &str, said: &str) -> String {
    if said.contains("://") {
        return said.trim_end_matches('/').to_string();
    }
    let host = atlas
        .split_once("://")
        .map_or(atlas, |(_, rest)| rest)
        .split([':', '/'])
        .next()
        .unwrap_or_default();
    format!("http://{host}:{said}")
}

/// asks an address whether atlas is there: jellyfin's address, its name and number, and other addresses of the same nas
fn meet(place: &str) -> Result<(String, String, String, Vec<String>), String> {
    let about = read(&Server::public(place), "/api/jellyfin")?;
    let jellyfin = beside(place, about["address"].as_str().ok_or("this isn't atlas")?);
    let info = read(&Server::public(&jellyfin), "/System/Info/Public")?;
    let text = |key: &str| info[key].as_str().unwrap_or_default().to_string();
    let away = about["away"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter_map(address)
        .collect();
    Ok((jellyfin, text("ServerName"), text("Id"), away))
}

/// every computer in the same home network that answers where atlas would
fn find() -> Vec<(String, String)> {
    // nothing is sent: this only asks windows which of its addresses it would use
    let own = UdpSocket::bind("0.0.0.0:0")
        .and_then(|socket| socket.connect("192.0.2.1:9").and_then(|()| socket.local_addr()));
    let Ok(IpAddr::V4(own)) = own.map(|own| own.ip()) else {
        return Vec::new();
    };
    if !own.is_private() {
        return Vec::new();
    }
    let [a, b, c, _] = own.octets();
    let doors: Vec<_> = (1..=254u8)
        .map(|last| {
            std::thread::spawn(move || {
                let door = SocketAddr::from(([a, b, c, last], PORT));
                TcpStream::connect_timeout(&door, KNOCK)
                    .is_ok()
                    .then(|| format!("http://{door}"))
            })
        })
        .collect();
    let open = doors.into_iter().filter_map(|door| door.join().ok().flatten());
    open.filter_map(|place| meet(&place).ok().map(|(_, name, _, _)| (place, name)))
        .collect()
}

/// a name for this pc that says nothing about it: two pcs with the same one would sign each other out
fn device() -> String {
    let name = ["COMPUTERNAME", "USERNAME"]
        .map(|part| std::env::var(part).unwrap_or_default())
        .join("/");
    format!(
        "atlas-{:016x}",
        name.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64)
            .wrapping_mul(0x100_0000_01b3))
    )
}

impl Worker {
    fn work(mut self, asks: &Receiver<Ask>) {
        loop {
            if self.signing.is_some() {
                self.sign_in();
            }
            if self.saved.is_some() {
                self.look();
            }
            self.tell();
            let wait = match () {
                _ if self.signing.is_some() => SIGNING,
                _ if self.settling.is_some() => LOOK_AGAIN,
                _ if !self.getting.is_empty() => BUSY,
                _ => QUIET,
            };
            // without a nas there is nothing to look after
            let idle = self.saved.is_none() && self.signing.is_none();
            let ask = if idle {
                asks.recv().map_err(|_| RecvTimeoutError::Disconnected)
            } else {
                asks.recv_timeout(wait)
            };
            match ask {
                Ok(ask) => self.obey(ask),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }

    fn tell(&mut self) {
        self.state.known = self
            .saved
            .as_ref()
            .map(|saved| (saved.name.clone(), saved.person.clone()));
        self.state.reachable = link().is_some();
        self.post.send(Note::Nas(self.state.clone()));
    }

    fn obey(&mut self, ask: Ask) {
        match ask {
            Ask::Find => {
                self.state.step = Step::Searching;
                self.tell();
                self.state.step = match find() {
                    found if found.is_empty() => Step::Trouble(
                        "No NAS with Atlas on it answered. Is it on, and in the same network as this PC?".into(),
                    ),
                    found => Step::Found(found),
                };
            }
            Ask::Connect(typed) => {
                self.state.step = Step::Searching;
                self.tell();
                self.state.step = match self.begin(&typed) {
                    Ok(step) => step,
                    Err(why) => Step::Trouble(why),
                };
            }
            Ask::Stop => {
                self.signing = None;
                self.state.step = Step::Quiet;
            }
            Ask::Leave => self.leave(),
            Ask::Order(order) => {
                if let Err(why) = self.order(&order) {
                    crate::log::write(&format!("the nas didn't take that: {why}"));
                    let words = match order {
                        Order::Language(_) => {
                            "Your NAS didn't answer, so new downloads there keep the subtitles they had. Choose your \
                                language again in a moment."
                        }
                        _ => "Your NAS didn't answer, so nothing was asked for. Try again in a moment.",
                    };
                    self.post.send(Note::NasSays(String::new(), words.into()));
                }
            }
            Ask::Delete(id) => {
                let words = match self.delete(&id) {
                    Ok(true) => return self.settle(),
                    Ok(false) => {
                        "Atlas on the NAS doesn't know this one, so it can't be brought back once it is gone. Delete \
                            it on the NAS's own page."
                    }
                    Err(_) => "That didn't work. It is still there.",
                };
                self.post.send(Note::NasSays(id, words.into()));
            }
            Ask::Words(id) => {
                if let Some(list) = link()
                    .and_then(|link| words(&link, &id).ok())
                    .filter(|list| !list.is_empty())
                {
                    self.post.send(Note::NasWords(id, list));
                }
            }
        }
    }

    // ---------------------------------------------------------------- signing in
    fn begin(&mut self, typed: &str) -> Result<Step, String> {
        let place = address(typed).ok_or("This isn't an address. It looks like 192.168.1.20 or nas.")?;
        let (jellyfin, name, server, away) = meet(&place).map_err(|why| {
            crate::log::write(&format!("no atlas at that address: {why}"));
            "Atlas doesn't answer there. Check the address, and that the NAS is on.".to_string()
        })?;
        let asked = Server {
            address: jellyfin,
            device: device(),
            ..Server::default()
        };
        let code: Value = asked
            .greet("POST", "/QuickConnect/Initiate", None)
            .ok()
            .and_then(|answer| serde_json::from_slice(&answer).ok())
            .ok_or(
                "Jellyfin on the NAS doesn't allow this yet. Turn on Quick Connect in its dashboard, under General.",
            )?;
        let (Some(secret), Some(code)) = (code["Secret"].as_str(), code["Code"].as_str()) else {
            return Err("Jellyfin gave no code. Try again.".into());
        };
        let mut places = vec![place.clone()];
        places.extend(away.into_iter().filter(|other| *other != place));
        let page = format!("{place}/#/connect/{}", http::escape(code));
        self.signing = Some(Signing {
            saved: Saved {
                name,
                server,
                places,
                ..Saved::default()
            },
            server: asked,
            secret: secret.to_string(),
            until: Instant::now() + CODE_LASTS,
        });
        self.post.send(Note::NasPage(page.clone()));
        Ok(Step::Code(code.to_string(), page))
    }

    /// has somebody confirmed the code by now?
    fn sign_in(&mut self) {
        let Some(signing) = &self.signing else { return };
        let answer = signing.server.greet(
            "GET",
            &format!("/QuickConnect/Connect?secret={}", http::escape(&signing.secret)),
            None,
        );
        let confirmed = answer
            .ok()
            .and_then(|answer| serde_json::from_slice::<Value>(&answer).ok())
            .is_some_and(|answer| answer["Authenticated"] == true);
        if !confirmed {
            if Instant::now() > signing.until {
                self.signing = None;
                self.state.step = Step::Trouble("Nobody confirmed the code in time. Try again.".into());
            }
            return;
        }
        let signed: Option<Value> = signing
            .server
            .greet(
                "POST",
                "/Users/AuthenticateWithQuickConnect",
                Some(&json!({"Secret": signing.secret}).to_string()),
            )
            .ok()
            .and_then(|answer| serde_json::from_slice(&answer).ok());
        let mut saved = signing.saved.clone();
        self.signing = None;
        let text = |value: &Value| value.as_str().map(str::to_string);
        let Some((token, user)) = signed
            .as_ref()
            .and_then(|signed| Some((text(&signed["AccessToken"])?, text(&signed["User"]["Id"])?)))
        else {
            self.state.step = Step::Trouble("Jellyfin didn't finish signing in. Try again.".into());
            return;
        };
        saved.user = user;
        saved.person = signed
            .as_ref()
            .and_then(|signed| text(&signed["User"]["Name"]))
            .unwrap_or_default();
        crate::log::write("connected to a nas");
        self.state.step = Step::Quiet;
        self.token = token;
        self.saved = Some(saved);
        KNOWN.store(true, Ordering::Relaxed);
        self.reach();
        self.save();
    }

    fn save(&self) {
        self.post
            .send(Note::NasIs(self.saved.clone().map(|saved| (saved, self.token.clone()))));
    }

    fn leave(&mut self) {
        if let Some(link) = link() {
            let _ = link.jellyfin.call("POST", "/Sessions/Logout", None); // unreachable: it can be removed in jellyfin
        }
        self.forget();
        self.state = State::default();
    }

    fn forget(&mut self) {
        *LINK.write().unwrap() = None;
        KNOWN.store(false, Ordering::Relaxed);
        self.saved = None;
        self.token.clear();
        self.settling = None;
        self.set_getting(Vec::new());
        self.save();
    }

    // ---------------------------------------------------------------- staying in touch
    /// tries the address at home first, then the one for elsewhere
    fn reach(&mut self) {
        let Some(saved) = &mut self.saved else { return };
        for place in saved.places.clone() {
            let Ok((jellyfin, _, server, away)) = meet(&place) else {
                continue;
            };
            if server != saved.server {
                continue; // somebody else's, in another network
            }
            let new: Vec<String> = away.into_iter().filter(|other| !saved.places.contains(other)).collect();
            let learned = !new.is_empty();
            saved.places.extend(new);
            let link = Link {
                atlas: Server::public(&place),
                jellyfin: Server {
                    address: jellyfin,
                    token: self.token.clone(),
                    device: device(),
                    ..Server::default()
                },
                user: saved.user.clone(),
            };
            *LINK.write().unwrap() = Some(Arc::new(link));
            if learned {
                self.save();
            }
            self.post.send(Note::NasNew);
            return;
        }
    }

    fn look(&mut self) {
        if link().is_none() {
            self.reach();
        }
        let Some(link) = link() else { return };
        let answer = link
            .atlas
            .atlas(&self.token, "GET", "/api/getting", None)
            .and_then(|answer| serde_json::from_slice::<Value>(&answer).map_err(|why| why.to_string()));
        match answer {
            Ok(answer) => {
                self.state.decides = answer["decides"] == true;
                let mut list: Vec<Wanted> = answer["getting"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|row| Wanted::far(row, false))
                    .collect();
                if !self.state.decides {
                    list.extend(
                        answer["asks"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|row| Wanted::far(row, true)),
                    );
                }
                let arrived = self
                    .getting
                    .iter()
                    .any(|old| !list.iter().any(|one| one.item.id == old.item.id));
                self.set_getting(list);
                if arrived {
                    self.settle();
                }
            }
            Err(why) if why == format!("{}401", http::ANSWERED) => {
                crate::log::write("the nas doesn't know this pc any more");
                self.forget();
                self.state = State {
                    step: Step::Trouble("The NAS signed this PC out. Connect it again.".into()),
                    ..State::default()
                };
                return;
            }
            Err(_) => {
                *LINK.write().unwrap() = None;
                return;
            }
        }
        if let Some(until) = self.settling {
            self.post.send(Note::NasNew);
            self.settling = (Instant::now() < until).then_some(until);
        }
    }

    fn settle(&mut self) {
        self.settling = Some(Instant::now() + SETTLES);
    }

    fn set_getting(&mut self, list: Vec<Wanted>) {
        if !list.is_empty() || !self.getting.is_empty() {
            self.post.send(Note::NasGetting(list.clone()));
        }
        self.getting = list;
    }

    // ---------------------------------------------------------------- asking for things
    fn order(&self, order: &Order) -> Result<(), String> {
        let link = link().ok_or("it can't be reached")?;
        let (path, wish) = match order {
            Order::Get(item, all, size) => (
                "/api/get",
                json!({"id": item.id, "kind": kind(item.kind), "all": all, "size": size}),
            ),
            Order::Pick(item, parts, size) => (
                "/api/get",
                json!({"id": item.id, "kind": kind(item.kind), "parts": parts, "size": size}),
            ),
            Order::Cancel(id) => (
                if self.state.decides {
                    "/api/cancel"
                } else {
                    "/api/refuse"
                },
                json!({"id": id}),
            ),
            // everybody there gets these subtitles, so it takes somebody who may decide
            Order::Language(code) if self.state.decides => ("/api/language", json!({"code": code})),
            _ => return Ok(()),
        };
        link.atlas
            .atlas(&self.token, "POST", path, Some(&wish.to_string()))
            .map(|_| ())
    }

    /// false: the programs there don't know it, so nothing would keep a copy
    fn delete(&self, id: &str) -> Result<bool, String> {
        let link = link().ok_or("it can't be reached")?;
        let item = read(&link.jellyfin, &format!("/Items/{id}?userId={}", link.user))?;
        let film = item["Type"] == "Movie";
        let ids = &item["ProviderIds"];
        let number: i64 = ids[if film { "Tmdb" } else { "Tvdb" }]
            .as_str()
            .and_then(|number| number.parse().ok())
            .unwrap_or(0);
        let wish = json!({"name": item["Name"], "type": item["Type"], "imdb": ids["Imdb"].as_str().unwrap_or_default(),
            "number": number});
        let answer = link
            .atlas
            .atlas(&self.token, "POST", "/api/delete", Some(&wish.to_string()))?;
        Ok(answer.starts_with(b"true"))
    }
}

fn kind(kind: Kind) -> &'static str {
    if kind == Kind::Movie { "movie" } else { "series" }
}

/// the subtitles jellyfin has as files of their own. the ones inside the video come with it
pub fn words(link: &Link, id: &str) -> Result<Vec<Words>, String> {
    let item = read(
        &link.jellyfin,
        &format!("/Items/{id}?userId={}&fields=MediaSources", link.user),
    )?;
    let source = &item["MediaSources"][0];
    let streams = source["MediaStreams"].as_array().into_iter().flatten();
    let list = streams
        .filter(|one| one["Type"] == "Subtitle" && one["IsExternal"] == true && one["IsTextSubtitleStream"] != false)
        .filter_map(|one| {
            let ending = match one["Codec"].as_str()? {
                styled @ ("ass" | "ssa") => styled,
                _ => "srt",
            };
            let place = format!(
                "{}/Videos/{id}/{}/Subtitles/{}/0/Stream.{ending}",
                link.jellyfin.address,
                source["Id"].as_str()?,
                one["Index"].as_i64()?
            );
            let text = |key: &str| one[key].as_str().unwrap_or_default().to_string();
            Some((place, text("Title"), text("Language")))
        });
    Ok(list.collect())
}

/// a name from somewhere else, made safe as the name of a folder or file here
pub fn safe_name(name: &str) -> String {
    let clean: String = name
        .chars()
        .map(|letter| {
            if letter.is_control() || "<>:\"/\\|?*".contains(letter) {
                '_'
            } else {
                letter
            }
        })
        .collect();
    let clean = clean.trim().trim_end_matches(['.', ' ']);
    if clean.is_empty() { "_".into() } else { clean.into() }
}

/// where a video from the nas goes below the folder for kept ones, sorted the way it is there
pub fn kept_place(item: &Value, anime: bool) -> Option<std::path::PathBuf> {
    let path = item["Path"].as_str()?.replace('\\', "/");
    let file = std::path::Path::new(&path);
    let name = safe_name(&file.file_name()?.to_string_lossy());
    let film = item["Type"] == "Movie";
    let title = item[if film { "Name" } else { "SeriesName" }].as_str()?;
    let there = scan::title_folder(file)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    // its folder there knows more than the name, like the year. files that lie around loose have none
    let simple = crate::lookup::simple;
    let folder = if simple(&there).starts_with(&simple(title)) {
        safe_name(&there)
    } else {
        match item["ProductionYear"].as_i64().filter(|_| film) {
            Some(year) => safe_name(&format!("{title} ({year})")),
            None => safe_name(title),
        }
    };
    let shelf = std::path::PathBuf::from(if film {
        "Movies"
    } else if anime {
        "Anime"
    } else {
        "Shows"
    })
    .join(folder);
    Some(
        if film {
            shelf
        } else {
            shelf.join(format!("Season {:02}", item["ParentIndexNumber"].as_i64().unwrap_or(0)))
        }
        .join(name),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_people_type() {
        assert_eq!(address("nas").as_deref(), Some("http://nas:8700"));
        assert_eq!(
            address(" 192.168.1.5:9000/ ").as_deref(),
            Some("http://192.168.1.5:9000")
        );
        assert_eq!(address("http://nas:8700/#/movies").as_deref(), Some("http://nas:8700"));
        assert_eq!(address("https://tv.example").as_deref(), Some("https://tv.example"));
        assert!(address("").is_none() && address("file://x").is_none() && address("my nas").is_none());
        assert_eq!(beside("http://100.64.0.2:8700", "8096"), "http://100.64.0.2:8096");
        assert_eq!(beside("http://nas:8700", "https://tv.example/"), "https://tv.example");
    }

    #[test]
    fn is_remembered() {
        let saved = Saved {
            name: "Home".into(),
            server: "s".into(),
            places: vec!["http://nas:8700".into()],
            user: "u".into(),
            person: "Ann".into(),
        };
        assert_eq!(Saved::from_file(&saved.to_file()), Some(saved));
        assert_eq!(Saved::from_file(&Value::Null), None);
    }

    #[test]
    fn kept_videos_are_sorted_into_folders() {
        let place = |item: Value, anime: bool| kept_place(&item, anime).unwrap().display().to_string();
        let film =
            |path: &str| json!({"Type": "Movie", "Name": "Dune: Part Two", "ProductionYear": 2024, "Path": path});
        assert_eq!(
            place(
                film("/data/media/Movies/Dune - Part Two (2024) [tmdbid-1]/Dune.mkv"),
                false
            ),
            r"Movies\Dune - Part Two (2024) [tmdbid-1]\Dune.mkv"
        );
        assert_eq!(
            place(film("/data/media/Movies/dune2.mkv"), false),
            r"Movies\Dune_ Part Two (2024)\dune2.mkv"
        );
        let show = json!({"Type": "Episode", "SeriesName": "Grey's Anatomy", "ParentIndexNumber": 23,
            "Path": "/data/TVShows/Grey's Anatomy (2005)/Season 23/a: b?.mkv"});
        assert_eq!(
            place(show.clone(), false),
            r"Shows\Grey's Anatomy (2005)\Season 23\a_ b_.mkv"
        );
        assert!(place(show, true).starts_with("Anime"));
        // a name can't lead out of the folder
        assert_eq!(safe_name(".."), "_");
        assert_eq!(safe_name(r"..\..\x"), ".._.._x");
    }
}
