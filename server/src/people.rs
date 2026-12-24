//! who may use atlas: everyone with an account at jellyfin. atlas never sees a password, only the sign-in jellyfin gave
use crate::http::Server;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// asked again after this, so somebody who was removed is out soon
const GOOD: Duration = Duration::from_secs(300);
/// a stranger trying one after the other doesn't fill the memory
const MOST: usize = 500;

#[derive(Clone)]
pub struct Person {
    pub id: String,
    pub name: String,
    /// gets things without asking, and decides about what others ask for
    pub decides: bool,
    /// may watch live tv. jellyfin has a switch for it with each person, which is on unless somebody turns it off
    pub live: bool,
}

pub struct People {
    jellyfin: String,
    /// names that decide although they don't run jellyfin
    deciding: Vec<String>,
    known: Mutex<HashMap<String, (Person, Instant)>>,
}

impl People {
    pub fn new(jellyfin: String, deciding: &str) -> Self {
        let deciding = deciding
            .split(',')
            .map(|name| name.trim().to_lowercase())
            .filter(|name| !name.is_empty())
            .collect();
        Self {
            jellyfin,
            deciding,
            known: Mutex::default(),
        }
    }

    /// None: nobody jellyfin knows
    pub fn who(&self, token: &str) -> Option<Person> {
        // it goes into a header, so it has to look like one of jellyfin's
        if token.is_empty() || token.len() > 200 || !token.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return None;
        }
        if let Some((person, _)) = self
            .known
            .lock()
            .unwrap()
            .get(token)
            .filter(|(_, since)| since.elapsed() < GOOD)
        {
            return Some(person.clone());
        }
        let server = Server {
            address: self.jellyfin.clone(),
            token: token.into(),
            ..Server::default()
        };
        let me: Value = serde_json::from_slice(&server.get("/Users/Me").ok()?).ok()?;
        let name = me["Name"].as_str()?.to_string();
        let decides = me["Policy"]["IsAdministrator"] == true || self.deciding.contains(&name.to_lowercase());
        let may = |what: &str| me["Policy"][what] != false;
        let person = Person {
            id: me["Id"].as_str()?.into(),
            name,
            decides,
            live: may("EnableLiveTvAccess") && may("EnableMediaPlayback"),
        };
        let mut known = self.known.lock().unwrap();
        known.retain(|_, (_, since)| since.elapsed() < GOOD);
        if known.len() < MOST {
            known.insert(token.into(), (person.clone(), Instant::now()));
        }
        Some(person)
    }
}
