//! live tv: tunarr, a program of its own, makes channels out of films and shows, and this asks it which there are and
//! what is on. both versions of atlas use it, and the one on a nas also tells the other what it found
use crate::http::Server;
use crate::library;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

/// where tunarr is usually found: the port people give it beside other programs, and its own
pub const PORTS: [u16; 2] = [8706, 8000];
/// how far ahead the guide is read, in seconds
const AHEAD: f64 = 4.0 * 3600.0;
/// a guide that is this old says too little to be shown, so then there is no live tv until tunarr answers again
const LASTS: Duration = Duration::from_secs(3 * 3600);

#[derive(Clone, Debug, PartialEq)]
pub struct Channel {
    pub id: String,
    pub number: u32,
    pub name: String,
    pub programs: Vec<Program>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Program {
    pub title: String,
    /// the season, the episode and its own name, or the year of a film
    pub detail: String,
    /// milliseconds since 1970
    pub start: i64,
    pub stop: i64,
}

impl Channel {
    /// what is on at this moment, and what comes after it. between two programs there may be nothing with a name
    pub fn on_at(&self, now: i64) -> (Option<&Program>, Option<&Program>) {
        let on = self.programs.iter().find(|one| one.start <= now && now < one.stop);
        let next = self.programs.iter().find(|one| one.start > now);
        (on, next)
    }
}

impl Program {
    /// how much of it is over, from 0 to 1
    pub fn share(&self, now: i64) -> f32 {
        let length = (self.stop - self.start).max(1) as f32;
        ((now - self.start) as f32 / length).clamp(0.0, 1.0)
    }
}

/// the time as the guide counts it
pub fn now() -> i64 {
    (library::now() * 1000.0) as i64
}

/// the channels as they were heard of last. a moment without an answer doesn't take them away
#[derive(Default)]
pub struct Kept {
    channels: Vec<Channel>,
    heard: Option<Instant>,
}

impl Kept {
    /// None: there was no answer
    pub fn learn(&mut self, answer: Option<Vec<Channel>>, now: Instant) {
        if let Some(channels) = answer {
            self.channels = channels;
            self.heard = Some(now);
        } else if self.heard.is_some_and(|heard| now.duration_since(heard) > LASTS) {
            *self = Self::default();
        }
    }

    pub fn channels(&self) -> &[Channel] {
        &self.channels
    }
}

/// every channel in the order of their numbers, with what is on in the next hours
pub fn channels(tunarr: &Server) -> Result<Vec<Channel>, String> {
    let read = |path: &str| -> Result<Value, String> {
        serde_json::from_slice(&tunarr.get(path)?).map_err(|why| why.to_string())
    };
    let now = library::now();
    let list = read("/api/channels")?;
    let guide = read(&format!(
        "/api/guide/channels?dateFrom={}&dateTo={}",
        library::date(now),
        library::date(now + AHEAD)
    ))?;
    Ok(sorted(&list, &guide))
}

/// where a channel is played from. everybody asks for it in the same way, so all who watch it share one stream
pub fn stream(id: &str) -> String {
    format!("/stream/channels/{id}.m3u8?streamMode=hls")
}

/// where tunarr may be when somebody typed this: "nas", "192.168.1.5:8000" or the address of its page
pub fn places(typed: &str) -> Vec<String> {
    let typed = typed.trim();
    let (scheme, rest) = typed.split_once("://").unwrap_or(("http", typed));
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let odd = |letter: char| letter.is_whitespace() || letter.is_control() || "@\\\"'<>".contains(letter);
    if host.is_empty() || !matches!(scheme, "http" | "https") || rest.contains(odd) {
        return Vec::new();
    }
    // an address in the newer form has colons inside its brackets
    let port = host.rsplit(']').next().is_some_and(|end| end.contains(':'));
    if port || scheme == "https" {
        return vec![format!("{scheme}://{host}")];
    }
    PORTS.iter().map(|port| format!("{scheme}://{host}:{port}")).collect()
}

/// the first of these where tunarr really answers. all are asked at once, so the ones that don't exist cost no time
pub fn find(places: Vec<String>) -> Option<String> {
    let asked: Vec<_> = places
        .into_iter()
        .map(|place| std::thread::spawn(move || is_there(&place).then_some(place)))
        .collect();
    let answers: Vec<_> = asked.into_iter().map(|one| one.join().ok().flatten()).collect();
    answers.into_iter().flatten().next()
}

/// other programs like port 8000 as well, but only tunarr gives its version by this name
fn is_there(place: &str) -> bool {
    Server::public(place)
        .get("/api/version")
        .ok()
        .and_then(|answer| serde_json::from_slice::<Value>(&answer).ok())
        .is_some_and(|answer| answer["tunarr"].is_string())
}

/// for atlas somewhere else
#[cfg_attr(windows, allow(dead_code))]
pub fn to_json(channels: &[Channel]) -> Value {
    let program =
        |one: &Program| json!({"title": one.title, "detail": one.detail, "start": one.start, "stop": one.stop});
    channels
        .iter()
        .map(|one| {
            json!({"id": one.id, "number": one.number, "name": one.name,
                "programs": one.programs.iter().map(program).collect::<Vec<_>>()})
        })
        .collect()
}

/// and back again
pub fn from_json(list: &Value) -> Vec<Channel> {
    let program = |one: &Value| {
        Some(Program {
            title: one["title"].as_str()?.to_string(),
            detail: one["detail"].as_str().unwrap_or_default().to_string(),
            start: one["start"].as_i64()?,
            stop: one["stop"].as_i64()?,
        })
    };
    let list = list.as_array().into_iter().flatten();
    list.filter_map(|one| {
        Some(Channel {
            id: one["id"].as_str()?.to_string(),
            number: one["number"].as_u64()? as u32,
            name: one["name"].as_str()?.to_string(),
            programs: one["programs"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(program)
                .collect(),
        })
    })
    .collect()
}

fn sorted(list: &Value, guide: &Value) -> Vec<Channel> {
    let mut channels: Vec<Channel> = list
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|one| {
            let id = one["id"].as_str().filter(|id| is_id(id))?;
            let programs = guide[id]["programs"].as_array().into_iter().flatten();
            Some(Channel {
                id: id.to_string(),
                number: one["number"].as_u64()? as u32,
                name: one["name"].as_str()?.to_string(),
                programs: programs.filter_map(program).collect(),
            })
        })
        .collect();
    channels.sort_by_key(|one| one.number);
    channels
}

/// it becomes a part of addresses, so nothing in it may mean something there
fn is_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|one| one.is_ascii_alphanumeric() || one == b'-')
}

/// None for breaks and commercials, which nobody looks up in a guide
fn program(entry: &Value) -> Option<Program> {
    let what = &entry["program"];
    let name = what["title"].as_str().filter(|_| entry["type"] != "filler")?;
    let (title, detail) = match what["show"]["title"].as_str() {
        Some(show) => {
            let place = match (what["season"]["index"].as_u64(), what["episodeNumber"].as_u64()) {
                (Some(season), Some(episode)) => format!("S{season} E{episode} \u{b7} "),
                _ => String::new(),
            };
            (show.to_string(), format!("{place}{name}"))
        }
        // tunarr knows no show for these, but they lie in the folder of one
        None if what["type"] == "other_video" => match show_folder(what["externalId"].as_str().unwrap_or_default()) {
            Some(show) => (show, name.to_string()),
            None => (name.to_string(), String::new()),
        },
        None => {
            // the names of films carry their year, which has a place of its own
            let year = what["year"].as_u64().map(|year| year.to_string()).unwrap_or_default();
            (name.trim_end_matches(&format!(" ({year})")).to_string(), year)
        }
    };
    Some(Program {
        title,
        detail,
        start: entry["start"].as_i64()?,
        stop: entry["stop"].as_i64()?,
    })
}

/// "Avatar - The Last Airbender" from .../Avatar - The Last Airbender (2005 - 2008) [1080p]/Book One/1.mkv. only a
/// folder with something in brackets behind its name is surely one title and not a shelf like "anime"
fn show_folder(path: &str) -> Option<String> {
    let (folders, _) = path.rsplit_once(['/', '\\'])?;
    folders.split(['/', '\\']).find_map(|folder| {
        let (name, _) = folder.split_once(['(', '['])?;
        let name = name.trim();
        (!name.is_empty()).then(|| name.to_string())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn channel() -> Channel {
        let one = |title: &str, start, stop| Program {
            title: title.into(),
            detail: String::new(),
            start,
            stop,
        };
        Channel {
            id: "a".into(),
            number: 1,
            name: "Films".into(),
            programs: vec![one("Dune", 0, 100), one("Alien", 120, 200)],
        }
    }

    #[test]
    fn channels_come_in_order_with_what_is_on() {
        let list = json!([{"id": "b", "number": 3, "name": "Cartoons"}, {"id": "a", "number": 1, "name": "Films"},
            {"id": "../api", "number": 2, "name": "Not an id"}]);
        let guide = json!({
            "a": {"programs": [{"start": 0, "stop": 100, "program": {"title": "Dune (2021)", "year": 2021}}]},
            "b": {"programs": [
                {"start": 0, "stop": 50, "program": {"title": "Casa Bonita", "episodeNumber": 11,
                    "season": {"index": 7}, "show": {"title": "South Park"}}},
                {"type": "flex", "start": 50, "stop": 55},
                {"type": "filler", "start": 55, "stop": 60, "program": {"title": "Buy this"}},
                {"start": 60, "stop": 90, "program": {"title": "Pilot", "show": {"title": "Rick and Morty"}}}
            ]}
        });
        let channels = sorted(&list, &guide);
        assert_eq!(channels.iter().map(|one| one.number).collect::<Vec<_>>(), [1, 3]);
        let film = &channels[0].programs[0];
        assert_eq!((film.title.as_str(), film.detail.as_str()), ("Dune", "2021"));
        let (on, next) = channels[1].on_at(49);
        assert_eq!(on.unwrap().detail, "S7 E11 \u{b7} Casa Bonita");
        assert_eq!(next.unwrap().detail, "Pilot");
        // a break has no name, and what comes after it is still known
        let (on, next) = channels[1].on_at(57);
        assert!(on.is_none());
        assert_eq!(next.unwrap().title, "Rick and Morty");
        // the same after it went from one atlas to the other
        assert_eq!(from_json(&to_json(&channels)), channels);
    }

    #[test]
    fn a_channel_without_a_guide_is_still_a_channel() {
        let channels = sorted(&json!([{"id": "a", "number": 1, "name": "Films"}]), &json!({}));
        assert_eq!(channels[0].on_at(5), (None, None));
        assert!(sorted(&json!({"error": "no"}), &Value::Null).is_empty());
        assert!(from_json(&Value::Null).is_empty());
    }

    #[test]
    fn episodes_without_a_show_are_named_after_their_folder() {
        for (path, name) in [
            (
                "/media/anime/Avatar - The Last Airbender (2005 - 2008) [1080p]/Book One - Water/Avatar 09.mkv",
                Some("Avatar - The Last Airbender"),
            ),
            (r"D:\Shows\Cowboy Bebop (1998)\01.mkv", Some("Cowboy Bebop")),
            ("/media/anime/[Group] Some Show [1080p]/01.mkv", None),
            // the name of the file itself says nothing about a show
            ("/media/anime/01 (720p).mkv", None),
            ("", None),
        ] {
            assert_eq!(show_folder(path).as_deref(), name, "{path}");
        }
    }

    #[test]
    fn how_far_a_program_is() {
        let film = &channel().programs[1];
        assert_eq!((film.share(120), film.share(160), film.share(900)), (0.0, 0.5, 1.0));
    }

    #[test]
    fn a_hiccup_keeps_the_channels_and_a_long_silence_does_not() {
        let (mut kept, start) = (Kept::default(), Instant::now());
        kept.learn(None, start);
        assert!(kept.channels().is_empty());
        kept.learn(Some(vec![channel()]), start);
        kept.learn(None, start + Duration::from_secs(600));
        assert_eq!(kept.channels().len(), 1);
        kept.learn(None, start + LASTS + Duration::from_secs(1));
        assert!(kept.channels().is_empty());
        // somebody who deleted every channel has none
        kept.learn(Some(vec![channel()]), start);
        kept.learn(Some(Vec::new()), start);
        assert!(kept.channels().is_empty());
    }

    #[test]
    fn addresses_people_type() {
        assert_eq!(places(" nas "), ["http://nas:8706", "http://nas:8000"]);
        assert_eq!(places("192.168.1.5:9000/"), ["http://192.168.1.5:9000"]);
        assert_eq!(places("http://nas:8000/web/guide"), ["http://nas:8000"]);
        assert_eq!(places("https://tv.example"), ["https://tv.example"]);
        assert_eq!(places("[fd00::5]:8000"), ["http://[fd00::5]:8000"]);
        assert_eq!(places("[fd00::5]").len(), 2);
        for bad in ["", "file:///etc", "my nas", "a@b:80", "http://"] {
            assert!(places(bad).is_empty(), "{bad}");
        }
    }
}
