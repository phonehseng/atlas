//! what the shared parts report to: here it is only kept, for whoever asks next
use crate::autostart;
use crate::get::Wanted;
use crate::health::Check;
use crate::library::Item;
use crate::sources::Source;
use std::sync::{Arc, Mutex};

pub enum Note {
    NewEpisodes(String),
    Program(Result<String, String>),
    Checkup(Vec<Check>),
    Suggestions(Vec<Item>),
    More(Option<Vec<Item>>),
    Found(String, Option<Vec<Item>>),
    About(Box<Item>),
    Guide(Box<crate::discover::Guide>),
    Getting(Vec<Wanted>),
    Closed,
    Autostart(autostart::State),
    Sources(Vec<Source>, String),
}

#[derive(Clone, Default)]
pub struct Post {
    getting: Arc<Mutex<Vec<Wanted>>>,
}

impl Post {
    pub fn send(&self, note: Note) {
        if let Note::Getting(list) = note {
            *self.getting.lock().unwrap() = list;
        }
    }

    pub fn getting(&self) -> Vec<Wanted> {
        self.getting.lock().unwrap().clone()
    }
}
