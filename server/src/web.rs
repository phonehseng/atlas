//! the page and the few questions it asks. everything about films that are here already it asks jellyfin itself
use crate::app::Post;
use crate::discover;
use crate::get::{Order, Stage, Wanted};
use crate::http::plain;
use crate::library::{Item, Kind};
use crate::people::People;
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

/// path, kind, content. part of the program, so there is nothing to install beside it
const FILES: [(&str, &str, &str); 6] = [
    ("/", "text/html; charset=utf-8", include_str!("../web/index.html")),
    ("/style.css", "text/css; charset=utf-8", include_str!("../web/style.css")),
    ("/app.js", "text/javascript; charset=utf-8", include_str!("../web/app.js")),
    ("/player.js", "text/javascript; charset=utf-8", include_str!("../web/player.js")),
    ("/hls.js", "text/javascript; charset=utf-8", include_str!("../web/hls.light.min.js")),
    ("/icon.svg", "image/svg+xml", include_str!("../web/icon.svg")),
];

struct Desk {
    people: People,
    post: Post,
    orders: Mutex<Sender<Order>>,
    /// where a browser finds jellyfin: a port on the same machine, or a whole address
    jellyfin: String,
}

pub fn serve(address: &str, post: Post, orders: Sender<Order>) {
    let server = match tiny_http::Server::http(address) {
        Ok(server) => Arc::new(server),
        Err(why) => {
            crate::log::write(&format!("the page can't be served: {why}"));
            std::process::exit(1);
        }
    };
    let people = People::new(crate::setting("ATLAS_JELLYFIN", "http://jellyfin:8096"));
    let desk = Arc::new(Desk { people, post, orders: Mutex::new(orders), jellyfin: crate::setting("ATLAS_JELLYFIN_PUBLIC", "8096") });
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

impl Desk {
    fn answer(&self, mut request: Request) {
        let url = request.url().to_string();
        let (path, query) = url.split_once('?').unwrap_or((&url, ""));
        let (status, kind, body) = if let Some((_, kind, text)) = FILES.iter().find(|file| file.0 == path) {
            (200, *kind, text.to_string())
        } else if path == "/status" {
            // for a terminal on the nas itself
            match request.remote_addr().is_some_and(|from| from.ip().is_loopback()) {
                true => (200, "text/plain; charset=utf-8", self.status()),
                false => (403, "text/plain; charset=utf-8", String::new()),
            }
        } else if path == "/api/jellyfin" {
            (200, "application/json", json!({"address": self.jellyfin}).to_string())
        } else if path.starts_with("/api/") {
            let token = request.headers().iter().find(|one| one.field.equiv("X-Atlas-Token")).map(|one| one.value.to_string()).unwrap_or_default();
            if self.people.may(&token) {
                let (status, answer) = self.api(&mut request, path, query);
                (status, "application/json", answer.to_string())
            } else {
                (401, "application/json", "null".into())
            }
        } else {
            (404, "text/plain; charset=utf-8", String::new())
        };
        let mut response = Response::from_string(body).with_status_code(status);
        for (name, value) in [
            ("Content-Type", kind),
            ("Cache-Control", "no-cache"),
            ("X-Content-Type-Options", "nosniff"),
            ("Referrer-Policy", "no-referrer"),
            // pictures and films come from jellyfin and the catalogue. code only ever from here
            ("Content-Security-Policy", "default-src 'self'; img-src * data: blob:; media-src * blob:; connect-src *; worker-src 'self' blob:; frame-ancestors 'none'"),
        ] {
            response.add_header(header(name, value));
        }
        let _ = request.respond(response); // somebody who left already misses nothing
    }

    fn api(&self, request: &mut Request, path: &str, query: &str) -> (u16, Value) {
        let word = |name: &str| query.split('&').filter_map(|one| one.split_once('=')).find(|(key, _)| *key == name).map(|(_, value)| plain(value)).unwrap_or_default();
        let list = |items: Option<Vec<Item>>| match items {
            Some(items) => (200, items.iter().map(show).collect()),
            None => (502, Value::Null),
        };
        match (request.method(), path) {
            (Method::Get, "/api/discover") => {
                let genres: Vec<String> = word("genres").split(',').filter(|genre| !genre.is_empty()).take(6).map(str::to_string).collect();
                list(discover::more(word("step").parse().unwrap_or(0).min(400), &genres))
            }
            (Method::Get, "/api/search") => list(discover::search(&word("q"))),
            (Method::Get, "/api/about") => match discover::about(&word("id"), kind(&word("kind"))) {
                Some(item) => (200, show(&item)),
                None => (404, Value::Null),
            },
            (Method::Get, "/api/getting") => (200, self.post.getting().iter().map(row).collect()),
            (Method::Post, "/api/get" | "/api/cancel") => {
                let mut text = String::new();
                let read = request.as_reader().take(LONGEST).read_to_string(&mut text);
                let Some(wish) = read.ok().and_then(|_| serde_json::from_str::<Value>(&text).ok()) else { return (400, Value::Null) };
                let id = wish["id"].as_str().unwrap_or_default();
                let order = if path == "/api/cancel" {
                    Order::Cancel(id.into())
                } else {
                    // looked up here, so nobody can ask for something that doesn't exist
                    let Some(item) = discover::about(id, kind(wish["kind"].as_str().unwrap_or_default())) else { return (404, Value::Null) };
                    let size = wish["size"].as_i64().filter(|size| [720, 1080, 2160].contains(size)).unwrap_or(0);
                    crate::log::write(&format!("asked for: {} ({})", item.name, item.year));
                    Order::Get(item, wish["all"] == true, size)
                };
                match self.orders.lock().unwrap().send(order) {
                    Ok(()) => (200, Value::Bool(true)),
                    Err(_) => (500, Value::Null),
                }
            }
            _ => (404, Value::Null),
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
        words
    }
}

fn kind(word: &str) -> Kind {
    if word == "movie" { Kind::Movie } else { Kind::Series }
}

fn show(item: &Item) -> Value {
    json!({"id": item.id, "kind": if item.kind == Kind::Movie { "movie" } else { "series" }, "name": item.name, "year": item.year,
           "overview": item.overview, "genres": item.genres, "rating": item.rating, "minutes": (item.runtime / 60.0).round(),
           "seasons": item.seasons, "art": item.art})
}

fn row(one: &Wanted) -> Value {
    let share = if let Stage::Downloading(share, _) = one.stage { Some(share) } else { None };
    let mut row = show(&one.item);
    row["words"] = one.stage.words().into();
    row["share"] = share.into();
    row
}
