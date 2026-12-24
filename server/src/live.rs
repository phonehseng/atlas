//! live tv in the browser: which channels there are, and their streams passed on from tunarr. people can't reach tunarr
//! itself from everywhere, and it has no sign-in, so everything goes through here and only the channels do
use crate::door::{self, Keys, STAYS_OPEN};
use crate::http::Server;
use crate::people::{People, Person};
use crate::tunarr::{self, Kept};
use serde_json::{Value, json};
use std::io::{Cursor, Read};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, TryLockError};
use std::time::{Duration, Instant};
use tiny_http::{Method, Request, Response};

/// how long an answer of tunarr is good for, and how long to leave it alone when it wasn't found
const FRESH: Duration = Duration::from_secs(60);
const NOT_FOUND: Duration = Duration::from_secs(300);
/// questions answered at once. a player has one or two, so this is many people
const MOST: usize = 64;
/// a list of pieces is a few lines, and an address too
const LARGEST_LIST: u64 = 1024 * 1024;
const LONGEST_WISH: u64 = 1024;
/// what a player calls the beginning of a channel
const BEGINNING: &str = "live.m3u8";
const PLAYLIST: &str = "application/vnd.apple.mpegurl";

pub type Answer = Response<Box<dyn Read + Send>>;

pub struct Live {
    people: Arc<People>,
    /// the address somebody typed, empty when it should be found
    file: PathBuf,
    /// the machine jellyfin is on, where tunarr often is as well
    neighbour: String,
    /// for a player, which can't send a sign-in along with each piece. it is part of the address instead
    tickets: Keys,
    found: Mutex<Found>,
    /// held while tunarr is asked, so many people cause one question. since when: the last one
    asking: Mutex<Option<Instant>>,
}

#[derive(Default)]
struct Found {
    place: Option<String>,
    kept: Kept,
}

impl Live {
    pub fn new(people: Arc<People>, file: PathBuf, jellyfin: &str) -> Arc<Self> {
        let host = jellyfin.split_once("://").map_or(jellyfin, |(_, rest)| rest);
        Arc::new(Self {
            people,
            file,
            neighbour: host.split(['/', ':']).next().unwrap_or_default().to_string(),
            tickets: Mutex::default(),
            found: Mutex::default(),
            asking: Mutex::default(),
        })
    }

    /// is this question one for here?
    pub fn takes(path: &str) -> bool {
        path == "/api/live" || path == "/api/live/address" || path.starts_with("/live/")
    }

    /// answers on a thread of its own: a channel nobody was watching takes half a minute to begin, and a slow phone takes
    /// long to read a piece. the few that answer everything else must not wait for that
    pub fn answer(self: &Arc<Self>, mut request: Request, finish: fn(Answer) -> Answer) {
        static NOW: AtomicUsize = AtomicUsize::new(0);
        if NOW.fetch_add(1, Ordering::Relaxed) >= MOST {
            NOW.fetch_sub(1, Ordering::Relaxed);
            let _ = request.respond(finish(said(503, &Value::Null)));
            return;
        }
        let live = self.clone();
        std::thread::spawn(move || {
            let answer = live.reply(&mut request);
            let _ = request.respond(finish(answer)); // somebody who changed the channel misses nothing
            NOW.fetch_sub(1, Ordering::Relaxed);
        });
    }

    fn reply(&self, request: &mut Request) -> Answer {
        let url = request.url().to_string();
        let (path, query) = url.split_once('?').unwrap_or((&url, ""));
        if let Some(rest) = path.strip_prefix("/live/") {
            return match request.method() {
                Method::Get => self.pass(rest, query),
                _ => said(404, &Value::Null),
            };
        }
        let token = door::token(request);
        let Some(person) = self.people.who(&token) else {
            return said(401, &Value::Null);
        };
        match (request.method(), path) {
            (Method::Get, "/api/live") => said(200, &self.channels(&person, &token)),
            (Method::Get, "/api/live/address") if person.decides => said(200, &self.address()),
            (Method::Post, "/api/live/address") if person.decides => {
                let mut text = String::new();
                let read = request.as_reader().take(LONGEST_WISH).read_to_string(&mut text);
                let wish = read.ok().and_then(|_| serde_json::from_str::<Value>(&text).ok());
                match wish.as_ref().and_then(|wish| wish["address"].as_str()) {
                    Some(typed) => self.use_address(typed.trim()),
                    None => said(400, &Value::Null),
                }
            }
            (_, "/api/live/address") => said(403, &Value::Null),
            _ => said(404, &Value::Null),
        }
    }

    // ---------------------------------------------------------------- the channels
    /// what there is for this person, and the ticket to play it with
    fn channels(&self, person: &Person, token: &str) -> Value {
        if person.live {
            self.look();
        }
        let channels = match person.live {
            true => tunarr::to_json(self.found.lock().unwrap().kept.channels()),
            false => json!([]),
        };
        let some = channels.as_array().is_some_and(|list| !list.is_empty());
        let ticket = if some { self.ticket(token) } else { None };
        json!({"channels": channels, "ticket": ticket})
    }

    /// asks tunarr again when the last answer is too old. where it is stays known until it stops answering there
    fn look(&self) {
        let known = !self.found.lock().unwrap().kept.channels().is_empty();
        let mut asked = match self.asking.try_lock() {
            Ok(asked) => asked,
            // somebody asks already, and what is known will do
            Err(TryLockError::WouldBlock) if known => return,
            Err(_) => self.asking.lock().unwrap(),
        };
        let place = self.found.lock().unwrap().place.clone();
        let good = if place.is_some() { FRESH } else { NOT_FOUND };
        if asked.is_some_and(|since| since.elapsed() < good) {
            return;
        }
        let ask = |place: &str| tunarr::channels(&Server::public(place));
        let mut answer = place.as_deref().and_then(|place| ask(place).ok());
        let place = match answer {
            Some(_) => place,
            // it may have moved
            None => tunarr::find(self.places()),
        };
        if let (None, Some(place)) = (&answer, &place) {
            answer = ask(place)
                .inspect_err(|why| crate::log::write(&format!("live tv: tunarr doesn't tell its channels: {why}")))
                .ok();
        }
        let mut found = self.found.lock().unwrap();
        if place != found.place {
            crate::log::write(match &place {
                Some(_) => "live tv: tunarr is there",
                None => "live tv: tunarr doesn't answer any more",
            });
        }
        found.place = place;
        found.kept.learn(answer, Instant::now());
        *asked = Some(Instant::now());
    }

    /// where to look for it: the address somebody typed, or beside atlas and jellyfin
    fn places(&self) -> Vec<String> {
        let typed = self.typed();
        if !typed.is_empty() {
            return tunarr::places(&typed);
        }
        let mut hosts = vec!["127.0.0.1", "tunarr", "host.docker.internal"];
        if !self.neighbour.is_empty() && !hosts.contains(&self.neighbour.as_str()) {
            hosts.push(&self.neighbour);
        }
        hosts.into_iter().flat_map(tunarr::places).collect()
    }

    fn typed(&self) -> String {
        std::fs::read_to_string(&self.file)
            .map(|text| text.trim().to_string())
            .unwrap_or_default()
    }

    // ---------------------------------------------------------------- the setting
    fn address(&self) -> Value {
        self.look();
        let found = self.found.lock().unwrap();
        json!({"address": self.typed(), "found": found.place, "channels": found.kept.channels().len()})
    }

    fn use_address(&self, typed: &str) -> Answer {
        if !typed.is_empty() && tunarr::places(typed).is_empty() {
            return said(400, &Value::Null);
        }
        let done = if typed.is_empty() {
            std::fs::remove_file(&self.file)
        } else {
            std::fs::write(&self.file, typed)
        };
        if done.is_err() && self.typed() != typed {
            return said(500, &Value::Null);
        }
        // what was found before belongs to the other address
        let mut asked = self.asking.lock().unwrap();
        *self.found.lock().unwrap() = Found::default();
        *asked = None;
        drop(asked);
        said(200, &self.address())
    }

    // ---------------------------------------------------------------- the streams
    /// the one this person has already, so looking at the guide all evening doesn't make hundreds
    fn ticket(&self, token: &str) -> Option<String> {
        let now = Instant::now();
        let mut tickets = self.tickets.lock().unwrap();
        let mine = tickets
            .iter_mut()
            .find(|(_, (whose, until))| whose == token && *until > now);
        if let Some((ticket, (_, until))) = mine {
            *until = now + STAYS_OPEN;
            return Some(ticket.clone());
        }
        drop(tickets);
        door::keep(&self.tickets, token, STAYS_OPEN)
    }

    /// asked for every piece, so somebody who was removed is out soon. it stays good for as long as somebody watches
    fn may(&self, ticket: &str) -> bool {
        let now = Instant::now();
        let token = self.tickets.lock().unwrap().get_mut(ticket).and_then(|(token, until)| {
            (*until > now).then(|| {
                *until = now + STAYS_OPEN;
                token.clone()
            })
        });
        token
            .and_then(|token| self.people.who(&token))
            .is_some_and(|person| person.live)
    }

    /// `rest`: ticket/channel/what of it
    fn pass(&self, rest: &str, query: &str) -> Answer {
        let mut parts = rest.splitn(3, '/');
        let (Some(ticket), Some(channel), Some(what)) = (parts.next(), parts.next(), parts.next()) else {
            return said(404, &Value::Null);
        };
        if !self.may(ticket) {
            return said(403, &Value::Null);
        }
        let place = {
            let found = self.found.lock().unwrap();
            let known = found.kept.channels().iter().any(|one| one.id == channel);
            found.place.clone().filter(|_| known)
        };
        let (Some(place), Some(path)) = (place, inside(channel, what, query)) else {
            return said(404, &Value::Null);
        };
        let opened = match Server::public(&place).open(&path) {
            Ok(opened) if opened.status == 200 => opened,
            Ok(opened) => {
                crate::log::write(&format!("live tv: tunarr answered {}", opened.status));
                return said(502, &Value::Null);
            }
            Err(why) => {
                crate::log::write(&format!("live tv: the channel didn't come: {why}"));
                return said(502, &Value::Null);
            }
        };
        if opened.kind.to_lowercase().contains("mpegurl") {
            let mut text = String::new();
            let read = opened.body.take(LARGEST_LIST).read_to_string(&mut text);
            let list = read.ok().and_then(|_| through_here(&text, &path, ticket, channel));
            return match list {
                Some(list) => whole(200, PLAYLIST, list),
                None => {
                    crate::log::write("live tv: tunarr sent a list that leads somewhere else");
                    said(502, &Value::Null)
                }
            };
        }
        // never a page, whatever it says it is
        let kind = match opened.kind.split(';').next().unwrap_or_default() {
            kind if kind.starts_with("video/") || kind.starts_with("audio/") || kind == "text/vtt" => kind,
            _ => "application/octet-stream",
        };
        Response::new(200.into(), vec![kind_of(kind)], opened.body, opened.length, None)
            // the length is known, and a player shows with it how far it is
            .with_chunked_threshold(usize::MAX)
    }
}

/// where something of a channel is at tunarr. None: it isn't part of one
fn inside(channel: &str, what: &str, query: &str) -> Option<String> {
    if what == BEGINNING {
        return Some(tunarr::stream(channel));
    }
    let simple = |text: &str, more: &[u8]| {
        text.bytes()
            .all(|one| one.is_ascii_alphanumeric() || b"-_.".contains(&one) || more.contains(&one))
    };
    // no name begins with a dot, so nothing leads up, and an encoded one isn't simple
    let proper = what
        .split('/')
        .all(|part| !part.is_empty() && !part.starts_with('.') && simple(part, b""));
    if !proper || !simple(query, b"=&") {
        return None;
    }
    let query = if query.is_empty() {
        String::new()
    } else {
        format!("?{query}")
    };
    Some(format!("/stream/channels/{channel}/{what}{query}"))
}

/// the list with every address in it leading through here. `from`: where the list itself is at tunarr. None when one
/// belongs to something else than this channel
fn through_here(list: &str, from: &str, ticket: &str, channel: &str) -> Option<String> {
    let folder = from.split('?').next().and_then(|path| path.rsplit_once('/'))?.0;
    let ours = format!("/stream/channels/{channel}");
    let change = |address: &str| -> Option<String> {
        // tunarr may write its own name in front, which only means something at home
        let path = match address.split_once("://") {
            Some((_, rest)) => rest.find('/').map(|at| rest[at..].to_string())?,
            None if address.starts_with('/') => address.to_string(),
            None => format!("{folder}/{address}"),
        };
        let (path, query) = path.split_once('?').unwrap_or((&path, ""));
        let rest = path.strip_prefix(&ours)?;
        if rest == ".m3u8" {
            return Some(format!("/live/{ticket}/{channel}/{BEGINNING}"));
        }
        let what = rest.strip_prefix('/')?;
        inside(channel, what, query)?;
        let query = if query.is_empty() {
            String::new()
        } else {
            format!("?{query}")
        };
        Some(format!("/live/{ticket}/{channel}/{what}{query}"))
    };
    let mut out = String::with_capacity(list.len());
    for line in list.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if !line.starts_with('#') {
            out += &change(line)?;
        } else if let Some((before, (address, after))) = line
            .split_once("URI=\"")
            .and_then(|(before, rest)| Some((before, rest.split_once('"')?)))
        {
            out += &format!("{before}URI=\"{}\"{after}", change(address)?);
        } else {
            out += line;
        }
        out.push('\n');
    }
    Some(out)
}

fn kind_of(kind: &str) -> tiny_http::Header {
    tiny_http::Header::from_bytes("Content-Type", kind).unwrap_or_else(|()| kind_of("application/octet-stream"))
}

fn whole(status: u16, kind: &str, text: String) -> Answer {
    let length = text.len();
    Response::new(
        status.into(),
        vec![kind_of(kind)],
        Box::new(Cursor::new(text.into_bytes())),
        Some(length),
        None,
    )
}

fn said(status: u16, words: &Value) -> Answer {
    whole(status, "application/json", words.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "cd99ebf8-ae3b-4505-8845-798fc230a08b";

    #[test]
    fn a_player_only_gets_to_the_channel() {
        assert_eq!(
            inside(ID, BEGINNING, "whatever=1"),
            Some(format!("/stream/channels/{ID}.m3u8?streamMode=hls"))
        );
        assert_eq!(
            inside(ID, "hls/data000001.ts", ""),
            Some(format!("/stream/channels/{ID}/hls/data000001.ts"))
        );
        for bad in [
            "",
            "/",
            "..",
            "../../../api/channels",
            "hls/../../x",
            "hls//x",
            "%2e%2e/x",
            "hls/%2e%2e",
            "hls\\..\\x",
            "http://elsewhere/x",
            "hls/a b",
            "hls/x#y",
            ".m3u8",
        ] {
            assert_eq!(inside(ID, bad, ""), None, "{bad}");
        }
        assert_eq!(inside(ID, "hls/x.ts", "a=http://elsewhere"), None);
        assert_eq!(inside(ID, "hls/x.ts", "a=1&b=%0d%0a"), None);
    }

    #[test]
    fn addresses_in_a_list_lead_through_here() {
        let from = tunarr::stream(ID);
        let list = format!(
            "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=9011200,CODECS=\"avc1.640028,mp4a.40.2\"\n\
             /stream/channels/{ID}/hls/stream.m3u8\n"
        );
        let changed = through_here(&list, &from, "T", ID).unwrap();
        assert_eq!(changed.lines().last().unwrap(), format!("/live/T/{ID}/hls/stream.m3u8"));
        assert!(changed.contains("CODECS=\"avc1.640028,mp4a.40.2\""));

        // each way to write an address, and one inside a tag
        let from = format!("/stream/channels/{ID}/hls/stream.m3u8");
        let list = format!(
            "#EXTM3U\r\n#EXT-X-MAP:URI=\"init.mp4\",BYTERANGE=\"1@0\"\r\n#EXTINF:4.0,\r\ndata1.ts\r\n\
             http://tunarr:8000/stream/channels/{ID}/hls/data2.ts?a=1\r\n/stream/channels/{ID}.m3u8?streamMode=hls"
        );
        assert_eq!(
            through_here(&list, &from, "T", ID).unwrap(),
            format!(
                "#EXTM3U\n#EXT-X-MAP:URI=\"/live/T/{ID}/hls/init.mp4\",BYTERANGE=\"1@0\"\n#EXTINF:4.0,\n\
                 /live/T/{ID}/hls/data1.ts\n/live/T/{ID}/hls/data2.ts?a=1\n/live/T/{ID}/live.m3u8\n"
            )
        );
    }

    #[test]
    fn a_list_that_leads_elsewhere_is_refused() {
        let from = format!("/stream/channels/{ID}/hls/stream.m3u8");
        for bad in [
            "/api/channels",
            "../../../../api/channels",
            "http://elsewhere/x.ts",
            "/stream/channels/another/hls/x.ts",
            "#EXT-X-KEY:METHOD=AES-128,URI=\"/api/system/settings\"",
        ] {
            assert_eq!(
                through_here(&format!("#EXTM3U\n{bad}\n"), &from, "T", ID),
                None,
                "{bad}"
            );
        }
    }

    #[test]
    fn a_ticket_is_one_for_each_person_and_nothing_goes_without() {
        let people = Arc::new(People::new("http://127.0.0.1:9".into(), ""));
        let live = Live::new(
            people,
            std::env::temp_dir().join("atlas-no-such-file"),
            "http://nas:8096",
        );
        let first = live.ticket("ann").unwrap();
        assert_eq!(live.ticket("ann").as_ref(), Some(&first));
        assert_ne!(live.ticket("ben").as_ref(), Some(&first));
        let status = |path: &str| live.pass(path, "").status_code().0;
        assert_eq!(status(&format!("guess/{ID}/{BEGINNING}")), 403);
        // jellyfin doesn't know her any more
        assert_eq!(status(&format!("{first}/{ID}/{BEGINNING}")), 403);
        assert_eq!((status(""), status(&first)), (404, 404));
    }

    #[test]
    fn looks_beside_atlas_and_jellyfin_unless_it_was_told() {
        let file = std::env::temp_dir().join(format!("atlas-live-{}", std::process::id()));
        let people = Arc::new(People::new(String::new(), ""));
        let live = Live::new(people, file.clone(), "http://192.168.1.5:8096");
        assert!(live.places().contains(&"http://192.168.1.5:8706".to_string()));
        assert!(live.places().contains(&"http://127.0.0.1:8000".to_string()));
        std::fs::write(&file, "nas:9000\n").unwrap();
        assert_eq!(live.places(), ["http://nas:9000"]);
        let _ = std::fs::remove_file(file);
    }
}
