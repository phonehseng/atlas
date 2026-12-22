//! who may use atlas: everyone with an account at jellyfin. atlas never sees a password, only the sign-in jellyfin gave
use crate::http::Server;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// asked again after this, so somebody who was removed is out soon
const GOOD: Duration = Duration::from_secs(300);
/// a stranger trying one after the other doesn't fill the memory
const MOST: usize = 500;

pub struct People {
    jellyfin: String,
    known: Mutex<HashMap<String, Instant>>,
}

impl People {
    pub fn new(jellyfin: String) -> Self {
        Self { jellyfin, known: Mutex::default() }
    }

    pub fn may(&self, token: &str) -> bool {
        // it goes into a header, so it has to look like one of jellyfin's
        if token.is_empty() || token.len() > 200 || !token.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return false;
        }
        if self.known.lock().unwrap().get(token).is_some_and(|since| since.elapsed() < GOOD) {
            return true;
        }
        let server = Server { address: self.jellyfin.clone(), token: token.into(), ..Server::default() };
        let fine = server.get("/Users/Me").is_ok();
        let mut known = self.known.lock().unwrap();
        known.retain(|_, since| since.elapsed() < GOOD);
        if fine && known.len() < MOST {
            known.insert(token.into(), Instant::now());
        }
        fine
    }
}
