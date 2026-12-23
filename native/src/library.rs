//! the library: films, shows and what was watched, kept in one local database so browsing and playing need no server
//! the tables are the ones atlas 1.x used, so nobody loses their history
use crate::credits;
use crate::lookup::simple;
use rusqlite::{Connection, params};
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Movie,
    Series,
    Episode,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shelf {
    Movies,
    Shows,
    Anime,
}

#[derive(Clone, Debug, Default)]
pub struct Item {
    pub id: String,
    pub kind: Kind,
    pub anime: bool,
    /// known, but not on this pc
    pub missing: bool,
    /// how many seasons there are, for a show that is missing
    pub seasons: i64,
    pub name: String,
    pub sort_name: String,
    pub series_id: String,
    pub series_name: String,
    pub season: i64,
    pub episode: i64,
    pub year: i64,
    pub overview: String,
    pub genres: Vec<String>,
    pub age: String,
    /// what others thought of it, out of ten; 0 when nobody said
    pub rating: f64,
    pub runtime: f64,
    pub path: String,
    pub added: f64,
    /// the small picture in lists, and the large one behind the video
    pub art: String,
    pub wide_art: String,
}

impl Item {
    /// the same film or show, going by its name and year
    pub fn is_same(&self, other: &Item) -> bool {
        let close = self.year == 0 || other.year == 0 || (self.year - other.year).abs() <= 1;
        close && self.kind == other.kind && simple(&self.name) == simple(&other.name)
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Watched {
    pub played: bool,
    pub position: f64,
    pub last_played: f64,
    pub play_count: i64,
}

#[derive(Default)]
pub struct Library {
    db: Option<Connection>,
    pub items: Vec<Item>,
    by_id: HashMap<String, usize>,
    episodes: HashMap<String, Vec<usize>>,
    watched: HashMap<String, Watched>,
    outros: HashMap<String, (f64, f64)>,
    intros: HashMap<String, (f64, f64)>,
}

const TABLES: &str = "
CREATE TABLE IF NOT EXISTS items (id TEXT PRIMARY KEY, type TEXT, source TEXT, series_id TEXT, season_id TEXT, path TEXT, data TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS items_path ON items(path);
CREATE TABLE IF NOT EXISTS userdata (id TEXT PRIMARY KEY, played INTEGER DEFAULT 0, position REAL DEFAULT 0, favorite INTEGER DEFAULT 0,
    last_played REAL DEFAULT 0, play_count INTEGER DEFAULT 0, changed REAL DEFAULT 0, dirty INTEGER DEFAULT 0, remote TEXT);
CREATE TABLE IF NOT EXISTS segments (id TEXT PRIMARY KEY, data TEXT, fetched REAL);";

pub fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or_default()
}

pub fn date(seconds: f64) -> String {
    let all = seconds as i64;
    let (days, rest) = (all.div_euclid(86_400), all.rem_euclid(86_400));
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (day, month) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z", rest / 3600, rest / 60 % 60, rest % 60)
}

impl Library {
    pub fn open(folder: &Path) -> rusqlite::Result<Self> {
        let db = Connection::open(folder.join("catalog.db"))?;
        db.busy_timeout(std::time::Duration::from_secs(3))?;
        db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;")?;
        db.execute_batch(TABLES)?;
        let mut library = Self::default();
        {
            let mut rows = db.prepare("SELECT data FROM items WHERE type IN ('Movie','Series','Episode')")?;
            for data in rows.query_map([], |row| row.get::<_, String>(0))? {
                if let Some(item) = parse(&data?) {
                    library.items.push(item);
                }
            }
            let mut rows = db.prepare("SELECT id, played, position, last_played, play_count FROM userdata")?;
            for row in rows.query_map([], |row| {
                let watched = Watched {
                    played: row.get::<_, i64>(1)? != 0,
                    position: row.get(2)?,
                    last_played: row.get(3)?,
                    play_count: row.get(4)?,
                };
                Ok((row.get::<_, String>(0)?, watched))
            })? {
                let (id, watched) = row?;
                library.watched.insert(id, watched);
            }
            let mut rows = db.prepare("SELECT id, data FROM segments")?;
            for row in rows.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)))? {
                let (id, data) = row?;
                library.learn_segments(&id, data.as_deref().unwrap_or_default());
            }
        }
        library.db = Some(db);
        library.index();
        Ok(library)
    }

    #[cfg(test)]
    pub fn with(items: Vec<Item>) -> Self {
        let mut library = Self { items, ..Self::default() };
        library.index();
        library
    }

    fn index(&mut self) {
        self.items.sort_by(|a, b| a.sort_name.cmp(&b.sort_name));
        self.by_id = self.items.iter().enumerate().map(|(i, item)| (item.id.clone(), i)).collect();
        self.episodes.clear();
        for (i, item) in self.items.iter().enumerate() {
            if item.kind == Kind::Episode {
                self.episodes.entry(item.series_id.clone()).or_default().push(i);
            }
        }
        for list in self.episodes.values_mut() {
            list.sort_by_key(|i| (self.items[*i].season, self.items[*i].episode));
        }
    }

    /// a newer copy takes over what was watched since it was read
    pub fn keep_watched(&mut self, before: &Self) {
        for (id, watched) in &before.watched {
            if self.watched.get(id).is_none_or(|here| here.last_played < watched.last_played) && self.by_id.contains_key(id) {
                self.watched.insert(id.clone(), *watched);
            }
        }
    }

    /// the same title in this copy: by its id, or by its file when it got another one
    pub fn same(&self, item: &Item) -> Option<usize> {
        let file = |other: &Item| !item.path.is_empty() && other.path.eq_ignore_ascii_case(&item.path);
        self.find(&item.id).or_else(|| self.items.iter().position(file)).or_else(|| self.owned(item))
    }

    /// this film or show on this pc, whatever its id is there
    fn owned(&self, item: &Item) -> Option<usize> {
        self.items.iter().position(|other| !other.missing && other.is_same(item))
    }

    /// takes in titles that may not be on this pc and says where each one is now. they are added at the end and never
    /// removed, so places other parts remember stay right
    pub fn add_missing(&mut self, items: Vec<Item>) -> Vec<usize> {
        let mut places = Vec::new();
        for item in items {
            let known = self.owned(&item).or_else(|| self.find(&item.id));
            let place = known.unwrap_or_else(|| {
                self.by_id.insert(item.id.clone(), self.items.len());
                self.items.push(item);
                self.items.len() - 1
            });
            if !places.contains(&place) {
                places.push(place);
            }
        }
        places
    }

    /// more is known about a missing title now
    pub fn describe(&mut self, item: Item) {
        if let Some(place) = self.find(&item.id).filter(|place| self.items[*place].missing) {
            self.items[place] = item;
        }
    }

    /// what a server said about an episode's intro and credits
    pub fn learn_segments(&mut self, id: &str, data: &str) {
        if let Some(outro) = segment(data, "Outro") {
            self.outros.insert(id.to_string(), outro);
        }
        if let Some(intro) = segment(data, "Intro") {
            self.intros.insert(id.to_string(), intro);
        }
    }

    pub fn has_credits(&self, index: usize) -> bool {
        self.outros.contains_key(&self.items[index].id)
    }

    pub fn find(&self, id: &str) -> Option<usize> {
        self.by_id.get(id).copied()
    }

    pub fn watched(&self, index: usize) -> Watched {
        self.watched.get(&self.items[index].id).copied().unwrap_or_default()
    }

    pub fn episodes(&self, series: usize) -> &[usize] {
        self.episodes.get(&self.items[series].id).map(Vec::as_slice).unwrap_or_default()
    }

    /// the credits of a film or episode, when a marker for them can be trusted
    pub fn credits(&self, index: usize, duration: f64) -> Option<credits::Window> {
        let (start, end) = *self.outros.get(&self.items[index].id)?;
        credits::window(start, end, duration)
    }

    pub fn intro(&self, index: usize, duration: f64) -> Option<(f64, f64)> {
        let (start, end) = *self.intros.get(&self.items[index].id)?;
        credits::intro(start, end, duration)
    }

    pub fn shelf(&self, shelf: Shelf) -> Vec<usize> {
        self.pick(|item| match shelf {
            Shelf::Movies => item.kind == Kind::Movie,
            Shelf::Shows => item.kind == Kind::Series && !item.anime,
            Shelf::Anime => item.kind == Kind::Series && item.anime,
        })
    }

    /// only what is on this pc
    fn pick(&self, want: impl Fn(&Item) -> bool) -> Vec<usize> {
        (0..self.items.len()).filter(|i| !self.items[*i].missing && want(&self.items[*i])).collect()
    }

    pub fn search(&self, query: &str) -> Vec<usize> {
        let words: Vec<String> = query.to_lowercase().split_whitespace().map(str::to_string).collect();
        self.pick(|item| {
            let name = item.name.to_lowercase();
            item.kind != Kind::Episode && words.iter().all(|word| name.contains(word.as_str()))
        })
    }

    pub fn newest(&self, limit: usize) -> Vec<usize> {
        // a show counts as new when its newest episode is
        let mut dated: Vec<(f64, usize)> = self
            .pick(|item| item.kind != Kind::Episode)
            .into_iter()
            .map(|i| (self.episodes(i).iter().map(|e| self.items[*e].added).fold(self.items[i].added, f64::max), i))
            .collect();
        dated.sort_by(|a, b| b.0.total_cmp(&a.0));
        dated.into_iter().take(limit).map(|(_, i)| i).collect()
    }

    /// what to carry on with: half-watched titles and the next episode of shows, last watched first, one per show
    pub fn carry_on(&self, limit: usize) -> Vec<usize> {
        let mut found: Vec<(f64, usize)> = Vec::new();
        for (i, item) in self.items.iter().enumerate() {
            match item.kind {
                _ if item.missing => {}
                Kind::Movie => {
                    let watched = self.watched(i);
                    if watched.position > 0.0 && !watched.played {
                        found.push((watched.last_played, i));
                    }
                }
                Kind::Series => {
                    let last = self.episodes(i).iter().map(|e| self.watched(*e).last_played).fold(0.0, f64::max);
                    if last > 0.0
                        && let Some(next) = self.up_next(i)
                    {
                        found.push((last, next));
                    }
                }
                Kind::Episode => {}
            }
        }
        found.sort_by(|a, b| b.0.total_cmp(&a.0));
        found.into_iter().take(limit).map(|(_, i)| i).collect()
    }

    /// the episode of a show to play now: the one left half-way, else the first unwatched after the last one watched
    pub fn up_next(&self, series: usize) -> Option<usize> {
        let regular: Vec<usize> = self.episodes(series).iter().copied().filter(|e| self.items[*e].season > 0).collect();
        let list = if regular.is_empty() { self.episodes(series).to_vec() } else { regular };
        let seen = |e: &usize| self.watched(*e).last_played;
        let last = (0..list.len()).filter(|k| seen(&list[*k]) > 0.0).max_by(|a, b| seen(&list[*a]).total_cmp(&seen(&list[*b])));
        let Some(last) = last else { return list.first().copied() };
        if !self.watched(list[last]).played {
            return Some(list[last]);
        }
        list[last + 1..].iter().copied().find(|e| !self.watched(*e).played)
    }

    /// the episode after this one, in order; specials only follow specials
    pub fn after(&self, episode: usize) -> Option<usize> {
        let item = &self.items[episode];
        if item.kind != Kind::Episode {
            return None;
        }
        let list = self.episodes.get(&item.series_id)?;
        let place = list.iter().position(|e| *e == episode)?;
        list[place + 1..].iter().copied().find(|e| (self.items[*e].season == 0) == (item.season == 0))
    }

    /// remembers where playback is; past nine tenths it counts as watched
    pub fn save_position(&mut self, index: usize, seconds: f64, duration: f64) {
        let id = self.items[index].id.clone();
        let mut watched = self.watched(index);
        let length = if duration > 0.0 { duration } else { self.items[index].runtime };
        if length > 0.0 && seconds >= length * 0.9 {
            watched.play_count += i64::from(!watched.played);
            watched.played = true;
            watched.position = 0.0;
        } else {
            watched.position = if seconds >= 5.0 { seconds } else { 0.0 };
            // a rewatch is under way: carry on offers it again
            watched.played = watched.played && watched.position == 0.0;
        }
        watched.last_played = now();
        self.watched.insert(id.clone(), watched);
        let unknown_length = self.items[index].runtime <= 0.0 && duration > 0.0;
        if unknown_length {
            self.items[index].runtime = duration;
        }
        let Some(db) = &self.db else { return };
        let saved = db.execute(
            "INSERT INTO userdata (id, played, position, last_played, play_count, changed, dirty) VALUES (?1, ?2, ?3, ?4, ?5, ?4, 1)
             ON CONFLICT(id) DO UPDATE SET played=?2, position=?3, last_played=?4, play_count=?5, changed=?4, dirty=1",
            params![id, watched.played as i64, watched.position, watched.last_played, watched.play_count],
        );
        if let Err(error) = saved {
            crate::log::write(&format!("position not saved: {error}"));
        }
        if unknown_length {
            let _ = db.execute("UPDATE items SET data = json_set(data, '$.runtime', ?2) WHERE id = ?1", params![self.items[index].id, duration]);
        }
    }
}

fn parse(data: &str) -> Option<Item> {
    let value: Value = serde_json::from_str(data).ok()?;
    let text = |key: &str| value[key].as_str().unwrap_or_default().to_string();
    let kind = match value["type"].as_str()? {
        "Movie" => Kind::Movie,
        "Series" => Kind::Series,
        "Episode" => Kind::Episode,
        _ => return None,
    };
    let first = |keys: [&str; 3]| keys.iter().map(|key| text(key)).find(|url| !url.is_empty()).unwrap_or_default();
    let (art, wide_art) = (first(["thumb", "backdrop", "poster"]), first(["backdrop", "thumb", "poster"]));
    Some(Item {
        id: text("id"),
        kind,
        anime: value["library"] == "anime",
        name: text("name"),
        sort_name: text("sort_name").to_lowercase(),
        series_id: text("series_id"),
        series_name: text("series_name"),
        season: value["season_no"].as_i64().unwrap_or(0),
        episode: value["episode_no"].as_i64().unwrap_or(0),
        year: value["year"].as_i64().unwrap_or(0),
        overview: text("overview"),
        genres: value["genres"].as_array().into_iter().flatten().filter_map(Value::as_str).flat_map(genres).collect(),
        age: text("age"),
        rating: value["rating"].as_f64().unwrap_or(0.0),
        runtime: value["runtime"].as_f64().unwrap_or(0.0),
        path: text("path"),
        added: value["added"].as_f64().unwrap_or(0.0),
        art,
        wide_art,
        ..Item::default()
    })
}

/// one word for one thing: databases write genres differently, and some put two together
fn genres(genre: &str) -> Vec<String> {
    genre
        .split(" & ")
        .map(|one| match one {
            "Science Fiction" | "Science-Fiction" => "Sci-Fi".to_string(),
            other => other.to_string(),
        })
        .collect()
}

/// the last part of this kind
fn segment(data: &str, kind: &str) -> Option<(f64, f64)> {
    let list: Value = serde_json::from_str(data).ok()?;
    let last = list.as_array()?.iter().rev().find(|segment| segment["type"] == kind)?;
    Some((last["start"].as_f64()?, last["end"].as_f64().unwrap_or(0.0)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn show() -> Library {
        let mut library = Library::default();
        library.items.push(Item { id: "s".into(), kind: Kind::Series, name: "Show".into(), ..Item::default() });
        for (season, episode) in [(0, 1), (1, 1), (1, 2), (2, 1)] {
            library.items.push(Item {
                id: format!("{season}-{episode}"),
                kind: Kind::Episode,
                series_id: "s".into(),
                season,
                episode,
                runtime: 1000.0,
                ..Item::default()
            });
        }
        library.index();
        library
    }

    fn id(library: &Library, index: Option<usize>) -> Option<&str> {
        index.map(|i| library.items[i].id.as_str())
    }

    #[test]
    fn next_episode_crosses_seasons_and_skips_specials() {
        let library = show();
        assert_eq!(id(&library, library.after(library.find("1-2").unwrap())), Some("2-1"));
        assert_eq!(id(&library, library.after(library.find("0-1").unwrap())), None);
        assert_eq!(id(&library, library.after(library.find("2-1").unwrap())), None);
    }

    #[test]
    fn up_next_starts_at_the_first_regular_episode_and_follows_what_was_watched() {
        let mut library = show();
        let series = library.find("s").unwrap();
        assert_eq!(id(&library, library.up_next(series)), Some("1-1"));
        library.save_position(library.find("1-1").unwrap(), 400.0, 1000.0);
        assert_eq!(id(&library, library.up_next(series)), Some("1-1"));
        library.save_position(library.find("1-1").unwrap(), 950.0, 1000.0);
        assert_eq!(id(&library, library.up_next(series)), Some("1-2"));
        assert_eq!(id(&library, library.carry_on(5).first().copied()), Some("1-2"));
    }

    #[test]
    fn a_missing_title_is_only_missing_until_it_is_here() {
        let film = |id: &str, name: &str, year, missing| Item { id: id.into(), name: name.into(), year, missing, ..Item::default() };
        let mut library = Library::with(vec![film("a", "Dune: Part Two", 2024, false)]);
        let wanted = || vec![film("tt1", "Dune - Part Two", 2024, true), film("tt2", "Heat", 1995, true)];
        assert_eq!(library.add_missing(wanted()), vec![0, 1]);
        assert_eq!(library.add_missing(wanted()), vec![0, 1]);
        assert_eq!(library.shelf(Shelf::Movies), vec![0]);
        let later = Library::with(vec![film("b", "Heat", 1995, false)]);
        assert_eq!(later.same(&library.items[1]), Some(0));
    }
}
