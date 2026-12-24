//! the page and the few questions it asks. everything about films that are here already it asks jellyfin itself
use crate::app::Post;
use crate::asks::Asks;
use crate::discover;
use crate::door::{self, Doors};
use crate::follow;
use crate::get::{self, Order, Stage, Wanted};
use crate::gone::{self, Gone};
use crate::health;
use crate::helpers::Helpers;
use crate::http::plain;
use crate::languages;
use crate::library::{Item, Kind};
use crate::live::Live;
use crate::people::{People, Person};
use crate::programs::LIST;
use crate::scores;
use crate::weight;
use crate::words;
use serde_json::{Value, json};
use std::io::Read;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::mpsc::Sender;
use tiny_http::{Header, Method, Request, Response};

/// how many people can be answered at once. a slow site only holds up one of them
const HANDS: usize = 8;
/// a request is a few words, never more
const LONGEST: u64 = 16 * 1024;
/// seasons and episodes in one wish
const MOST_PARTS: usize = 200;

/// path, kind, content. part of the program, so there is nothing to install beside it
const FILES: [(&str, &str, &str); 8] = [
    ("/", "text/html; charset=utf-8", include_str!("../web/index.html")),
    (
        "/style.css",
        "text/css; charset=utf-8",
        include_str!("../web/style.css"),
    ),
    (
        "/app.js",
        "text/javascript; charset=utf-8",
        include_str!("../web/app.js"),
    ),
    (
        "/library.js",
        "text/javascript; charset=utf-8",
        include_str!("../web/library.js"),
    ),
    (
        "/player.js",
        "text/javascript; charset=utf-8",
        include_str!("../web/player.js"),
    ),
    (
        "/live.js",
        "text/javascript; charset=utf-8",
        include_str!("../web/live.js"),
    ),
    (
        "/hls.js",
        "text/javascript; charset=utf-8",
        include_str!("../web/hls.light.min.js"),
    ),
    ("/icon.svg", "image/svg+xml", include_str!("../web/icon.svg")),
];

struct Desk {
    people: Arc<People>,
    doors: Arc<Doors>,
    live: Arc<Live>,
    post: Post,
    orders: Mutex<Sender<Order>>,
    asks: Asks,
    /// since when watched films are deleted. not there: they aren't
    tidy: std::path::PathBuf,
    /// where a browser finds jellyfin: a port on the same machine, or a whole address
    jellyfin: String,
    /// other addresses of this machine, for a pc that is somewhere else
    away: Vec<String>,
}

pub fn serve(address: &str, post: Post, orders: Sender<Order>, asks: Asks, home: &std::path::Path) {
    let server = match tiny_http::Server::http(address) {
        Ok(server) => Arc::new(server),
        Err(why) => {
            crate::log::write(&format!("the page can't be served: {why}"));
            std::process::exit(1);
        }
    };
    let jellyfin = crate::setting("ATLAS_JELLYFIN", "http://jellyfin:8096");
    let people = Arc::new(People::new(jellyfin.clone(), &crate::setting("ATLAS_DECIDES", "")));
    let desk = Arc::new(Desk {
        doors: Doors::start(people.clone()),
        live: Live::new(people.clone(), home.join("tunarr"), &jellyfin),
        people,
        post,
        orders: Mutex::new(orders),
        asks,
        tidy: home.join("tidy"),
        jellyfin: crate::setting("ATLAS_JELLYFIN_PUBLIC", "8096"),
        away: crate::setting("ATLAS_AWAY", "")
            .split(',')
            .map(|place| place.trim().to_string())
            .filter(|place| !place.is_empty())
            .collect(),
    });
    let hands: Vec<_> = (0..HANDS)
        .map(|_| {
            let (server, desk) = (server.clone(), desk.clone());
            std::thread::spawn(move || {
                while let Ok(request) = server.recv() {
                    desk.answer(request);
                }
            })
        })
        .collect();
    for hand in hands {
        let _ = hand.join();
    }
}

fn header(name: &str, value: &str) -> Header {
    Header::from_bytes(name, value).expect("headers here are plain text")
}

/// what every answer says to the browser that gets it
fn dressed<R: Read>(mut response: Response<R>) -> Response<R> {
    for (name, value) in [
        ("Cache-Control", "no-cache"),
        ("X-Content-Type-Options", "nosniff"),
        ("Referrer-Policy", "no-referrer"),
        // pictures and films come from jellyfin and the catalogue, trailers from youtube. code only ever from here
        (
            "Content-Security-Policy",
            "default-src 'self'; img-src * data: blob:; media-src * blob:; connect-src *; worker-src 'self' blob:; \
                frame-src https://www.youtube-nocookie.com; frame-ancestors 'none'",
        ),
    ] {
        response.add_header(header(name, value));
    }
    response
}

impl Desk {
    fn answer(&self, mut request: Request) {
        let url = request.url().to_string();
        let (path, query) = url.split_once('?').unwrap_or((&url, ""));
        if Live::takes(path) {
            return self.live.answer(request, dressed);
        }
        let (status, kind, body) = if let Some((_, kind, text)) = FILES.iter().find(|file| file.0 == path) {
            (200, *kind, text.to_string())
        } else if path == "/status" {
            // for a terminal on the nas itself
            match request.remote_addr().is_some_and(|from| from.ip().is_loopback()) {
                true => (200, "text/plain; charset=utf-8", self.status()),
                false => (403, "text/plain; charset=utf-8", String::new()),
            }
        } else if path == "/api/jellyfin" {
            (
                200,
                "application/json",
                json!({"address": self.jellyfin, "away": self.away}).to_string(),
            )
        } else if path.starts_with("/api/") {
            let token = door::token(&request);
            match self.people.who(&token) {
                Some(person) => {
                    let (status, answer) = self.api(&mut request, path, query, &person, &token);
                    (status, "application/json", answer.to_string())
                }
                None => (401, "application/json", "null".into()),
            }
        } else {
            (404, "text/plain; charset=utf-8", String::new())
        };
        let response = Response::from_string(body)
            .with_status_code(status)
            .with_header(header("Content-Type", kind));
        let _ = request.respond(dressed(response)); // somebody who left already misses nothing
    }

    fn api(&self, request: &mut Request, path: &str, query: &str, person: &Person, token: &str) -> (u16, Value) {
        let word = |name: &str| {
            query
                .split('&')
                .filter_map(|one| one.split_once('='))
                .find(|(key, _)| *key == name)
                .map(|(_, value)| plain(value))
                .unwrap_or_default()
        };
        let list = |items: Option<Vec<Item>>| match items {
            Some(items) => (200, items.iter().map(show).collect()),
            None => (502, Value::Null),
        };
        match (request.method(), path) {
            (Method::Get, "/api/discover") => {
                let genres: Vec<String> = word("genres")
                    .split(',')
                    .filter(|genre| !genre.is_empty())
                    .take(6)
                    .map(str::to_string)
                    .collect();
                list(discover::more(word("step").parse().unwrap_or(0).min(400), &genres))
            }
            (Method::Get, "/api/search") => list(discover::search(&word("q"))),
            (Method::Get, "/api/about") => match discover::about(&word("id"), kind(&word("kind"))) {
                Some(item) => (200, show(&item)),
                None => (404, Value::Null),
            },
            (Method::Get, "/api/getting") => {
                let asks = self.asks.seen_by(if person.decides { None } else { Some(&person.id) });
                (
                    200,
                    json!({"decides": person.decides,
                        "getting": self.post.getting().iter().map(row).collect::<Vec<_>>(), "asks": asks}),
                )
            }
            (Method::Get, "/api/episodes") => match discover::episodes(&word("id")) {
                Some(list) => (200, list.into()),
                None => (502, Value::Null),
            },
            // what is here already is only known by its number, and whether it is drawn
            (Method::Get, "/api/scores") => (
                200,
                scores::of(&word("id"), kind(&word("kind")), word("drawn") == "true").into(),
            ),
            (Method::Get, "/api/trailers") => match discover::trailers(&word("id"), kind(&word("kind"))) {
                Ok(names) => (200, names.into()),
                Err(_) => (502, Value::Null),
            },
            (Method::Get, "/api/programs") if person.decides => (
                200,
                LIST.iter()
                    .map(|(id, name, about)| json!({"id": id, "name": name, "about": about}))
                    .collect(),
            ),
            (Method::Get, "/api/words") => {
                let (name, language) = (word("name"), word("language"));
                let proper = name.len() == 11
                    && name
                        .bytes()
                        .all(|one| one.is_ascii_alphanumeric() || b"-_".contains(&one))
                    && languages::is_known(&language);
                (200, Value::Bool(proper && words::has(&name, &language)))
            }
            // the page shows this under its settings, and atlas on a pc among its own checks
            (Method::Get, "/api/health") if person.decides => {
                let list = health::programs(&Helpers::find(std::path::Path::new(""), true));
                (
                    200,
                    list.iter()
                        .map(|one| json!({"name": one.name, "words": one.words, "good": one.good}))
                        .collect(),
                )
            }
            (Method::Get, "/api/coming") => self.sonarr(follow::coming),
            (Method::Get, "/api/follow") => self.sonarr(|sonarr| {
                follow::state(
                    sonarr,
                    follow::number(sonarr, word("tvdb").parse().unwrap_or(0), &word("imdb"))?,
                )
            }),
            (Method::Get, "/api/tidy") if person.decides => {
                let since = std::fs::read_to_string(&self.tidy)
                    .ok()
                    .and_then(|text| text.trim().parse::<f64>().ok());
                (200, json!({"since": since}))
            }
            (
                Method::Post,
                "/api/tidy" | "/api/delete" | "/api/language" | "/api/door" | "/api/follow" | "/api/get"
                | "/api/cancel" | "/api/allow" | "/api/refuse",
            ) => {
                let mut text = String::new();
                let read = request.as_reader().take(LONGEST).read_to_string(&mut text);
                let Some(wish) = read.ok().and_then(|_| serde_json::from_str::<Value>(&text).ok()) else {
                    return (400, Value::Null);
                };
                let id = wish["id"].as_str().unwrap_or_default();
                // others can take back what they asked for, and nothing else
                if path == "/api/refuse" {
                    self.asks.take(id, if person.decides { None } else { Some(&person.id) });
                    return (200, Value::Bool(true));
                }
                if path != "/api/get" && !person.decides {
                    return (403, Value::Null);
                }
                if path == "/api/tidy" {
                    // what was watched before this moment stays
                    let done = if wish["on"] == true {
                        std::fs::write(&self.tidy, crate::library::now().to_string())
                    } else {
                        std::fs::remove_file(&self.tidy)
                    };
                    return if done.is_ok() || !self.tidy.exists() {
                        (200, Value::Bool(true))
                    } else {
                        (500, Value::Null)
                    };
                }
                if path == "/api/door" {
                    return match self.doors.ticket(wish["program"].as_str().unwrap_or_default(), token) {
                        Some((port, ticket)) => (200, json!({"port": port, "ticket": ticket})),
                        None => (400, Value::Null),
                    };
                }
                if path == "/api/language" {
                    let code = wish["code"].as_str().unwrap_or_default();
                    let known = languages::is_known(code)
                        && self.orders.lock().unwrap().send(Order::Language(code.into())).is_ok();
                    return (if known { 200 } else { 400 }, Value::Bool(known));
                }
                if path == "/api/delete" {
                    return delete(&wish);
                }
                if path == "/api/follow" {
                    let (tvdb, imdb, on) = (
                        wish["tvdb"].as_i64().unwrap_or(0),
                        wish["imdb"].as_str().unwrap_or_default(),
                        wish["on"] == true,
                    );
                    return self.sonarr(|sonarr| {
                        follow::follow(sonarr, follow::number(sonarr, tvdb, imdb)?, on).map(|()| Value::Bool(true))
                    });
                }
                let order = if path == "/api/cancel" {
                    Order::Cancel(id.into())
                } else {
                    // an approval gets what was asked for, whatever the page says
                    let asked = if path == "/api/allow" {
                        self.asks.seen_by(None).into_iter().find(|one| one["id"] == id)
                    } else {
                        Some(wish.clone())
                    };
                    let Some(asked) = asked else { return (404, Value::Null) };
                    // looked up here, so nobody can ask for something that doesn't exist
                    let Some(item) = discover::about(id, kind(asked["kind"].as_str().unwrap_or_default())) else {
                        return (404, Value::Null);
                    };
                    let size = asked["size"]
                        .as_i64()
                        .filter(|size| [720, 1080, 2160].contains(size))
                        .unwrap_or(0);
                    let all = asked["all"] == true;
                    let parts: Vec<_> = get::parts(&asked["parts"])
                        .into_iter()
                        .filter(|(season, episode)| *season > 0 && *episode >= 0)
                        .take(MOST_PARTS)
                        .collect();
                    // who wants what is nobody else's business, so the log doesn't say
                    crate::log::write(if person.decides {
                        "something new is wanted"
                    } else {
                        "somebody asks for something"
                    });
                    if !person.decides {
                        let mut ask = show(&item);
                        ask["all"] = all.into();
                        ask["size"] = size.into();
                        ask["parts"] = json!(parts);
                        return if self.asks.add(ask, &person.id, &person.name) {
                            (200, "asked".into())
                        } else {
                            (429, Value::Null)
                        };
                    }
                    self.asks.take(id, None); // it is coming, so nobody has to decide about it any more
                    if item.kind == Kind::Series && !parts.is_empty() {
                        Order::Pick(item, parts, size)
                    } else {
                        Order::Get(item, all, size)
                    }
                };
                match self.orders.lock().unwrap().send(order) {
                    Ok(()) => (200, Value::Bool(true)),
                    Err(_) => (500, Value::Null),
                }
            }
            _ => (404, Value::Null),
        }
    }

    fn sonarr(&self, ask: impl Fn(&crate::http::Server) -> Result<Value, String>) -> (u16, Value) {
        let helpers = Helpers::find(std::path::Path::new(""), true);
        match helpers
            .server("sonarr")
            .ok_or("sonarr isn't set up".to_string())
            .and_then(ask)
        {
            Ok(answer) => (200, answer),
            Err(why) => {
                crate::log::write(&format!("sonarr: {why}"));
                (502, Value::Null)
            }
        }
    }

    fn status(&self) -> String {
        let getting = self.post.getting();
        let mut words = String::from("Atlas is running.\n");
        if getting.is_empty() {
            words += "Nothing is being downloaded.\n";
        }
        for one in getting {
            words += &format!("  {} ({}): {}\n", one.item.name, one.item.year, one.stage.words());
        }
        for one in self.asks.seen_by(None) {
            words += &format!(
                "  {} would like {} ({})\n",
                one["who"].as_str().unwrap_or_default(),
                one["name"].as_str().unwrap_or_default(),
                one["year"]
            );
        }
        words
    }
}

/// true: radarr or sonarr has it, and deleted it unless this was only a question. false: they don't know it
fn delete(wish: &Value) -> (u16, Value) {
    let film = wish["type"] == "Movie";
    let part = wish["season"].as_i64().zip(wish["episode"].as_i64());
    if !film && part.is_none() && wish["type"] != "Series" {
        return (400, Value::Null);
    }
    let gone = Gone {
        film,
        imdb: wish["imdb"].as_str().unwrap_or_default().into(),
        number: wish["number"].as_i64().unwrap_or(0),
        part,
        ..Gone::default()
    };
    let helpers = Helpers::find(std::path::Path::new(""), true);
    let Some(server) = helpers.server(if film { "radarr" } else { "sonarr" }) else {
        return (200, Value::Bool(false));
    };
    let answer = if wish["ask"] == true {
        gone::known(server, &gone).map(|title| title.is_some())
    } else {
        crate::log::write("somebody deletes something");
        gone::remove(server, helpers.server("qbittorrent"), &gone, true)
    };
    match answer {
        Ok(known) => (200, Value::Bool(known)),
        Err(why) => {
            crate::log::write(&format!("could not delete: {why}"));
            (502, Value::Null)
        }
    }
}

fn kind(word: &str) -> Kind {
    if word == "movie" { Kind::Movie } else { Kind::Series }
}

fn show(item: &Item) -> Value {
    json!({"id": item.id, "kind": if item.kind == Kind::Movie { "movie" } else { "series" }, "name": item.name,
        "year": item.year,
           "overview": item.overview, "genres": item.genres, "rating": item.rating,
           "minutes": (item.runtime / 60.0).round(),
           "seasons": item.seasons, "art": item.art, "seconds": weight::length(item), "weights": weight::table(item)})
}

fn row(one: &Wanted) -> Value {
    let share = if let Stage::Downloading(share, ..) = one.stage {
        Some(share)
    } else {
        None
    };
    let mut row = show(&one.item);
    row["words"] = one.stage.words().into();
    row["share"] = share.into();
    row["all"] = one.all.into();
    row["size"] = one.size.into();
    row["parts"] = json!(one.parts);
    row
}
