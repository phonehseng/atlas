//! doors to the programs behind atlas. they have no sign-in of their own and can't be reached from the network, so
//! atlas stands in front of each: only somebody who is signed in here and decides gets through
use crate::helpers::Helpers;
use crate::people::People;
use crate::programs::LIST;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// from the click in the page until the browser is here
const TICKET: Duration = Duration::from_secs(60);
pub const STAYS_OPEN: Duration = Duration::from_secs(12 * 3600);
/// a slow stranger doesn't keep a place for long
const PATIENCE: Duration = Duration::from_secs(10);
/// some answers take the programs minutes, like a search
const QUIET: Duration = Duration::from_secs(600);
/// a page opens a few dozen at once
const MOST: usize = 96;
/// also of strangers, so the memory stays small
const MOST_KEYS: usize = 200;
const LONGEST_HEAD: usize = 32 * 1024;
const COOKIE: &str = "atlas-door";

/// a sign-in at jellyfin, and until when it counts here
pub type Keys = Mutex<HashMap<String, (String, Instant)>>;

pub struct Doors {
    people: Arc<People>,
    tickets: Keys,
    open: Keys,
}

/// a door for each program, in the order of their list. they come right after the page
fn first_port() -> u16 {
    crate::page_port() + 1
}

impl Doors {
    pub fn start(people: Arc<People>) -> Arc<Self> {
        let doors = Arc::new(Self {
            people,
            tickets: Mutex::default(),
            open: Mutex::default(),
        });
        for (n, (id, _, _)) in LIST.iter().enumerate() {
            let port = first_port() + n as u16;
            match TcpListener::bind(("0.0.0.0", port)) {
                Ok(listener) => {
                    let doors = doors.clone();
                    std::thread::spawn(move || doors.wait(&listener, id));
                }
                Err(why) => crate::log::write(&format!("no door to {id}: {why}")),
            }
        }
        doors
    }

    /// port and ticket for a program. the caller has made sure this person may
    pub fn ticket(&self, program: &str, token: &str) -> Option<(u16, String)> {
        let n = LIST.iter().position(|one| one.0 == program)?;
        Some((first_port() + n as u16, keep(&self.tickets, token, TICKET)?))
    }

    fn wait(self: Arc<Self>, listener: &TcpListener, id: &'static str) {
        static NOW: AtomicUsize = AtomicUsize::new(0);
        for visitor in listener.incoming().flatten() {
            if NOW.fetch_add(1, Ordering::Relaxed) >= MOST {
                NOW.fetch_sub(1, Ordering::Relaxed);
                continue;
            }
            let doors = self.clone();
            std::thread::spawn(move || {
                let _ = doors.meet(visitor, id); // somebody who left already misses nothing
                NOW.fetch_sub(1, Ordering::Relaxed);
            });
        }
    }

    fn meet(&self, mut visitor: TcpStream, id: &str) -> std::io::Result<()> {
        visitor.set_read_timeout(Some(PATIENCE))?;
        visitor.set_write_timeout(Some(QUIET))?;
        let Some((head, rest)) = read_head(&mut visitor) else {
            return Ok(());
        };
        let Some(head) = Head::from_text(&head) else {
            return say(
                &mut visitor,
                "400 Bad Request",
                "",
                "That wasn't a question a browser asks.",
            );
        };
        if let Some(ticket) = head.path.strip_prefix("/atlas-door?ticket=") {
            let token = self
                .tickets
                .lock()
                .unwrap()
                .remove(ticket)
                .filter(|(_, until)| *until > Instant::now())
                .map(|(token, _)| token);
            return match token.and_then(|token| keep(&self.open, &token, STAYS_OPEN)) {
                Some(key) => say(
                    &mut visitor,
                    "303 See Other",
                    &format!("Location: /\r\nSet-Cookie: {COOKIE}={key}; Path=/; HttpOnly; SameSite=Strict\r\n"),
                    "",
                ),
                None => say(
                    &mut visitor,
                    "401 Unauthorized",
                    "",
                    "This took too long. Open it again from Atlas, under Settings.",
                ),
            };
        }
        if !self.may(&head) {
            return say(
                &mut visitor,
                "401 Unauthorized",
                "",
                "Open this from Atlas, under Settings, Download programs.",
            );
        }
        if !head.from_itself() {
            return say(
                &mut visitor,
                "403 Forbidden",
                "",
                "Another page asked for this, so it wasn't done.",
            );
        }
        let helpers = Helpers::find(std::path::Path::new(""), true);
        let place = helpers.server(id).map(|server| {
            server
                .address
                .trim_start_matches("http://")
                .trim_end_matches('/')
                .to_string()
        });
        let program = place.as_ref().and_then(|place| {
            let mut found = place.to_socket_addrs().ok()?;
            found.find_map(|one| TcpStream::connect_timeout(&one, PATIENCE).ok())
        });
        let (Some(mut program), Some(place)) = (program, place) else {
            return say(
                &mut visitor,
                "502 Bad Gateway",
                "",
                "This program isn't running. It may be starting, so try again in a minute.",
            );
        };
        for side in [&visitor, &program] {
            side.set_read_timeout(Some(QUIET))?;
        }
        program.set_write_timeout(Some(QUIET))?;
        program.write_all(head.for_program(&place).as_bytes())?;
        program.write_all(&rest)?;
        let (mut from, mut to) = (visitor.try_clone()?, program.try_clone()?);
        let sending = std::thread::spawn(move || {
            let _ = std::io::copy(&mut from, &mut to);
        });
        let _ = std::io::copy(&mut program, &mut visitor);
        // the other half still waits for more to send
        let _ = visitor.shutdown(Shutdown::Both);
        let _ = program.shutdown(Shutdown::Both);
        let _ = sending.join();
        Ok(())
    }

    /// asked every time, so somebody who was removed is out soon
    fn may(&self, head: &Head) -> bool {
        let key = head.get("cookie").and_then(|all| {
            all.split(';')
                .find_map(|one| one.trim().strip_prefix(COOKIE)?.strip_prefix('='))
        });
        let token = key.and_then(|key| {
            self.open
                .lock()
                .unwrap()
                .get(key)
                .filter(|(_, until)| *until > Instant::now())
                .map(|(token, _)| token.clone())
        });
        token
            .and_then(|token| self.people.who(&token))
            .is_some_and(|person| person.decides)
    }
}

/// the sign-in a page sends along with its question
pub fn token(request: &tiny_http::Request) -> String {
    let sent = request.headers().iter().find(|one| one.field.equiv("X-Atlas-Token"));
    sent.map(|one| one.value.to_string()).unwrap_or_default()
}

/// a new key nobody can guess
pub fn keep(keys: &Keys, token: &str, long: Duration) -> Option<String> {
    let mut bytes = [0; 24];
    getrandom::fill(&mut bytes).ok()?;
    let key: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    let mut keys = keys.lock().unwrap();
    keys.retain(|_, (_, until)| *until > Instant::now());
    if keys.len() >= MOST_KEYS {
        return None;
    }
    keys.insert(key.clone(), (token.into(), Instant::now() + long));
    Some(key)
}

/// everything up to the empty line, and what came after it already
fn read_head(visitor: &mut TcpStream) -> Option<(String, Vec<u8>)> {
    let (mut all, mut some) = (Vec::new(), [0; 4096]);
    let since = Instant::now();
    loop {
        if let Some(end) = all.windows(4).position(|four| four == b"\r\n\r\n") {
            let rest = all.split_off(end + 4);
            all.truncate(end);
            return Some((String::from_utf8(all).ok()?, rest));
        }
        let read = visitor.read(&mut some).ok().filter(|read| *read > 0)?;
        all.extend_from_slice(&some[..read]);
        if all.len() > LONGEST_HEAD || since.elapsed() > PATIENCE {
            return None;
        }
    }
}

fn say(visitor: &mut TcpStream, status: &str, more: &str, words: &str) -> std::io::Result<()> {
    let head = "Content-Type: text/plain; charset=utf-8\r\nCache-Control: no-store\r\nReferrer-Policy: \
        no-referrer\r\nConnection: close\r\n";
    visitor.write_all(
        format!(
            "HTTP/1.1 {status}\r\n{head}{more}Content-Length: {}\r\n\r\n{words}",
            words.len()
        )
        .as_bytes(),
    )
}

struct Head {
    method: String,
    path: String,
    /// names in small letters
    lines: Vec<(String, String)>,
}

impl Head {
    fn from_text(text: &str) -> Option<Self> {
        let mut lines = text.split("\r\n");
        let mut first = lines.next()?.split(' ');
        let (method, path) = (first.next()?.to_string(), first.next()?.to_string());
        if !path.starts_with('/') || !first.next()?.starts_with("HTTP/1.") || first.next().is_some() {
            return None;
        }
        let lines: Option<Vec<_>> = lines
            .map(|line| {
                line.split_once(':')
                    .filter(|(name, _)| !name.is_empty() && !name.contains([' ', '\t']))
                    .map(|(name, value)| (name.to_lowercase(), value.trim().to_string()))
            })
            .collect();
        lines
            .filter(|lines| !lines.iter().any(|(_, value)| value.contains(['\r', '\n'])))
            .map(|lines| Self { method, path, lines })
    }

    fn get(&self, name: &str) -> Option<&str> {
        self.lines
            .iter()
            .find(|line| line.0 == name)
            .map(|line| line.1.as_str())
    }

    /// a page from somewhere else can make a browser ask, but the browser says so
    fn from_itself(&self) -> bool {
        self.get("origin").is_none_or(|origin| {
            origin
                .split_once("://")
                .is_some_and(|(_, place)| Some(place) == self.get("host"))
        })
    }

    /// the same question the way the program expects it: from beside it, and nothing about who asks. one for each
    /// connection, so every single one was looked at
    fn for_program(&self, place: &str) -> String {
        let live = self.get("upgrade").is_some();
        let mut text = format!(
            "{} {} HTTP/1.1\r\nHost: {place}\r\nConnection: {}\r\n",
            self.method,
            self.path,
            if live { "Upgrade" } else { "close" }
        );
        let hidden = |name: &str| {
            [
                "host",
                "connection",
                "keep-alive",
                "proxy-connection",
                "cookie",
                "origin",
                "referer",
                "forwarded",
                "x-real-ip",
            ]
            .contains(&name)
                || name.starts_with("x-forwarded-")
        };
        for (name, value) in self.lines.iter().filter(|line| !hidden(&line.0)) {
            text += &format!("{name}: {value}\r\n");
        }
        text + "\r\n"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn head(more: &str) -> Option<Head> {
        Head::from_text(&format!("GET /series?a=1 HTTP/1.1\r\nHost: nas:8701{more}"))
    }

    #[test]
    fn programs_hear_nothing_about_who_asks() {
        let text = head(
            "\r\nCookie: atlas-door=secret; other=1\r\nReferer: http://nas:8700/\r\nX-Forwarded-For: \
            1.2.3.4\r\nAccept: */*\r\nConnection: keep-alive",
        )
        .unwrap()
        .for_program("sonarr:8989");
        assert_eq!(
            text,
            "GET /series?a=1 HTTP/1.1\r\nHost: sonarr:8989\r\nConnection: close\r\naccept: */*\r\n\r\n"
        );
        assert!(
            head("\r\nUpgrade: websocket\r\nConnection: Upgrade")
                .unwrap()
                .for_program("a")
                .contains("Connection: Upgrade\r\nupgrade: websocket")
        );
    }

    #[test]
    fn other_pages_cant_ask_through_the_browser() {
        assert!(head("").unwrap().from_itself());
        assert!(head("\r\nOrigin: http://nas:8701").unwrap().from_itself());
        for other in ["http://nas:8096", "http://bad.example", "null"] {
            assert!(!head(&format!("\r\nOrigin: {other}")).unwrap().from_itself(), "{other}");
        }
    }

    #[test]
    fn only_proper_questions_are_understood() {
        assert!(head("\r\nBad Name: x").is_none() && head("\r\n folded").is_none() && head("\r\nA: b\nC: d").is_none());
        assert!(Head::from_text("GET http://elsewhere/ HTTP/1.1").is_none() && Head::from_text("nonsense").is_none());
    }

    #[test]
    fn a_stranger_stays_outside_and_a_ticket_works_once() {
        let doors = Arc::new(Doors {
            people: Arc::new(People::new("http://127.0.0.1:9".into(), "")),
            tickets: Mutex::default(),
            open: Mutex::default(),
        });
        let ask = |path: &str, more: &str| {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let mut visitor = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            visitor
                .write_all(format!("GET {path} HTTP/1.1\r\nHost: nas\r\n{more}\r\n").as_bytes())
                .unwrap();
            doors.meet(listener.accept().unwrap().0, "sonarr").unwrap();
            let mut answer = String::new();
            let _ = visitor.read_to_string(&mut answer);
            answer
        };
        assert!(ask("/", "").starts_with("HTTP/1.1 401"));
        assert!(ask("/", "Cookie: atlas-door=guess\r\n").starts_with("HTTP/1.1 401"));
        let (port, ticket) = doors.ticket("radarr", "somebody").unwrap();
        assert_eq!(port, 8702);
        let first = ask(&format!("/atlas-door?ticket={ticket}"), "");
        assert!(first.starts_with("HTTP/1.1 303") && first.contains("HttpOnly; SameSite=Strict"));
        assert!(ask(&format!("/atlas-door?ticket={ticket}"), "").starts_with("HTTP/1.1 401"));
        // jellyfin doesn't know them, so the cookie alone opens nothing
        let cookie = first.split("Set-Cookie: ").nth(1).unwrap().split(';').next().unwrap();
        assert!(ask("/", &format!("Cookie: {cookie}\r\n")).starts_with("HTTP/1.1 401"));
        assert!(doors.ticket("jellyfin", "somebody").is_none());
    }
}
