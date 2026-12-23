//! what friends asked for and nobody approved yet. kept in a file, so a restart forgets nothing
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Mutex;

/// one person can't bury everyone else's wishes
const MOST: usize = 20;

pub struct Asks {
    file: PathBuf,
    list: Mutex<Vec<Value>>,
}

impl Asks {
    pub fn open(file: PathBuf) -> Self {
        let kept = std::fs::read(&file)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Vec<Value>>(&bytes).ok())
            .unwrap_or_default();
        Self {
            file,
            list: Mutex::new(kept),
        }
    }

    /// false: this person has too many waiting already
    pub fn add(&self, mut wish: Value, person: &str, name: &str) -> bool {
        let mut list = self.list.lock().unwrap();
        // asking again only changes what was asked
        list.retain(|one| !(one["id"] == wish["id"] && one["person"] == person));
        if list.iter().filter(|one| one["person"] == person).count() >= MOST {
            return false;
        }
        wish["person"] = person.into();
        wish["who"] = name.into();
        list.push(wish);
        self.keep(&list);
        true
    }

    /// everything, or only what this person asked for
    pub fn seen_by(&self, person: Option<&str>) -> Vec<Value> {
        self.list
            .lock()
            .unwrap()
            .iter()
            .filter(|one| person.is_none_or(|person| one["person"] == person))
            .cloned()
            .collect()
    }

    /// takes a title off the list, for everyone or for one person, and gives back what was asked for
    pub fn take(&self, id: &str, person: Option<&str>) -> Option<Value> {
        let mut list = self.list.lock().unwrap();
        let mine = |one: &Value| one["id"] == id && person.is_none_or(|person| one["person"] == person);
        let found = list.iter().find(|one| mine(one)).cloned();
        list.retain(|one| !mine(one));
        self.keep(&list);
        found
    }

    fn keep(&self, list: &[Value]) {
        // written beside it and swapped, so a power cut can't leave half a list
        let part = self.file.with_extension("tmp");
        if let Err(why) =
            std::fs::write(&part, json!(list).to_string()).and_then(|()| std::fs::rename(&part, &self.file))
        {
            crate::log::write(&format!("the wishes can't be kept: {why}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everyone_only_reaches_their_own() {
        let file = std::env::temp_dir().join(format!("atlas-asks-{}.json", std::process::id()));
        let asks = Asks::open(file.clone());
        for person in ["ann", "ben"] {
            assert!(asks.add(json!({"id": "tt1"}), person, person));
        }
        assert!(asks.add(json!({"id": "tt1", "size": 720}), "ann", "ann"));
        assert_eq!((asks.seen_by(None).len(), asks.seen_by(Some("ann")).len()), (2, 1));
        assert!(asks.take("tt1", Some("cat")).is_none());
        assert_eq!(asks.take("tt1", Some("ben")).unwrap()["who"], "ben");
        // still there after a restart, and an approval settles it for everybody
        let asks = Asks::open(file.clone());
        assert_eq!(asks.take("tt1", None).unwrap()["size"], 720);
        assert!(asks.seen_by(None).is_empty());
        for n in 0..MOST {
            assert!(asks.add(json!({"id": n}), "ann", "ann"));
        }
        assert!(!asks.add(json!({"id": "one more"}), "ann", "ann") && asks.add(json!({"id": "x"}), "ben", "ben"));
        let _ = std::fs::remove_file(file);
    }
}
