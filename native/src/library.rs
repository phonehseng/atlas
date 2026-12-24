//! the library: films, shows and what was watched, kept in one local database so browsing and playing need no server
//! the tables are the ones atlas 1.x used, so nobody loses their history
use crate::credits;
use crate::lookup::simple;
use rusqlite::{Connection, params};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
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
    /// known, but not on this pc and not on the nas either
    pub missing: bool,
    /// on the nas and not on this pc
    pub remote: bool,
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
    /// its number in the catalogue everybody uses; empty when nobody told it
    pub imdb: String,
    /// the number of the film series it is part of, like all of harry potter
    pub set: String,
    pub runtime: f64,
    /// how long an episode of this show is, in seconds; 0 when the catalogue doesn't say
    pub each: f64,
    pub path: String,
    pub added: f64,
    /// the small picture in lists, and the large one behind the video
    pub art: String,
    pub wide_art: String,
}

impl Item {
    /// takes what isn't known here from the same title on the nas
    fn borrow(&mut self, there: &Item, copied: bool) {
        let unknown = self.overview.is_empty() && self.art.is_empty();
        if unknown && (copied || self.kind == Kind::Episode) && !there.name.is_empty() {
            (self.name, self.sort_name) = (there.name.clone(), there.sort_name.clone());
        }
        for (own, other) in [
            (&mut self.overview, &there.overview),
            (&mut self.art, &there.art),
            (&mut self.wide_art, &there.wide_art),
            (&mut self.age, &there.age),
            (&mut self.set, &there.set),
        ] {
            if own.is_empty() {
                own.clone_from(other);
            }
        }
        for (own, other) in [(&mut self.rating, there.rating), (&mut self.runtime, there.runtime)] {
            if *own == 0.0 {
                *own = other;
            }
        }
        if self.genres.is_empty() {
            self.genres.clone_from(&there.genres);
        }
        if self.year == 0 {
            self.year = there.year;
        }
    }

    /// the same film or show, going by its name and year
    pub fn is_same(&self, other: &Item) -> bool {
        let close = self.year == 0 || other.year == 0 || (self.year - other.year).abs() <= 1;
        close && self.kind == other.kind && self.plain_name() == other.plain_name()
    }

    /// its name without a year in brackets, which some put behind it
    fn plain_name(&self) -> String {
        let year = |end: &str| {
            end.strip_suffix(')')
                .is_some_and(|year| year.len() == 4 && year.bytes().all(|b| b.is_ascii_digit()))
        };
        simple(
            self.name
                .rsplit_once(" (")
                .filter(|(_, end)| year(end))
                .map_or(self.name.as_str(), |(name, _)| name),
        )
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
    /// the films of each series of films, in the order they came out
    sets: HashMap<String, Vec<usize>>,
    /// what is here and on the nas too: its id here, and the one it has there
    twins: HashMap<String, String>,
    /// the files that were copied from the nas, in small letters, and what each is there
    kept: HashMap<String, String>,
    watched: HashMap<String, Watched>,
    outros: HashMap<String, (f64, f64)>,
    intros: HashMap<String, (f64, f64)>,
}

pub const TABLES: &str = "
CREATE TABLE IF NOT EXISTS items (
    id TEXT PRIMARY KEY, type TEXT, source TEXT, series_id TEXT, season_id TEXT, path TEXT, data TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS items_path ON items(path);
CREATE TABLE IF NOT EXISTS userdata (
    id TEXT PRIMARY KEY, played INTEGER DEFAULT 0, position REAL DEFAULT 0, favorite INTEGER DEFAULT 0,
    last_played REAL DEFAULT 0, play_count INTEGER DEFAULT 0, changed REAL DEFAULT 0, dirty INTEGER DEFAULT 0,
    remote TEXT);
CREATE TABLE IF NOT EXISTS segments (id TEXT PRIMARY KEY, data TEXT, fetched REAL);
CREATE TABLE IF NOT EXISTS kept (path TEXT PRIMARY KEY, id TEXT NOT NULL);";

/// one spelling for a path on windows, where big and small letters are the same
fn plain_path(path: &str) -> String {
    path.replace('/', "\\").to_lowercase()
}

pub fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or_default()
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
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        rest / 60 % 60,
        rest % 60
    )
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
            let mut rows = db.prepare("SELECT path, id FROM kept")?;
            library.kept = rows
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            let mut rows = db.prepare("SELECT id, data FROM segments")?;
            for row in rows.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
            })? {
                let (id, data) = row?;
                library.learn_segments(&id, data.as_deref().unwrap_or_default());
            }
        }
        library.db = Some(db);
        library.join();
        library.index();
        Ok(library)
    }

    #[cfg(test)]
    pub fn with(items: Vec<Item>) -> Self {
        let mut library = Self {
            items,
            ..Self::default()
        };
        library.join();
        library.index();
        library
    }

    #[cfg(test)]
    pub fn with_watched(items: Vec<Item>, watched: Vec<(String, Watched)>) -> Self {
        Self {
            watched: watched.into_iter().collect(),
            ..Self::with(items)
        }
    }

    /// a film can be on a disk of this pc while the server here plays it from a shared folder, after somebody moved the
    /// films there and kept the old ones. that is one film: what the server knows of it stays, and it plays from the
    /// disk
    fn join_shared(&mut self) {
        let shared = |item: &Item| item.kind == Kind::Movie && !item.remote && item.path.starts_with("\\\\");
        // its folder and file keep their names in a move, even when each side found another title for it
        let file = |item: &Item| {
            plain_path(&item.path)
                .rsplit('\\')
                .take(2)
                .collect::<Vec<_>>()
                .join("\\")
        };
        let mut on_disk: Vec<Item> = self
            .items
            .iter()
            .filter(|item| item.kind == Kind::Movie && !item.remote && !item.path.is_empty() && !shared(item))
            .cloned()
            .collect();
        let mut gone = HashSet::new();
        for item in self.items.iter_mut().filter(|item| shared(item)) {
            let alike = on_disk
                .iter()
                .position(|own| file(own) == file(item))
                .or_else(|| on_disk.iter().position(|own| own.is_same(item)));
            let Some(own) = alike.map(|n| on_disk.swap_remove(n)) else {
                continue;
            };
            if let Some(here) = self.watched.get(&own.id).copied()
                && self
                    .watched
                    .get(&item.id)
                    .is_none_or(|there| there.last_played < here.last_played)
            {
                self.watched.insert(item.id.clone(), here);
            }
            item.borrow(&own, false);
            item.path = own.path;
            gone.insert(own.id);
        }
        self.items.retain(|item| !gone.contains(&item.id));
    }

    /// what is on this pc and on the nas is one title, played from here, and what was watched of it counts for both.
    /// a show can be here in part: the rest of its episodes join it from the nas
    fn join(&mut self) {
        self.join_shared();
        let mut shows: HashMap<String, (String, String)> = HashMap::new();
        // a copy is known by its file, whatever each side thinks its title is
        let there: HashMap<&str, &Item> = self
            .items
            .iter()
            .filter(|item| item.remote)
            .map(|item| (item.id.as_str(), item))
            .collect();
        for item in self.items.iter().filter(|item| !item.remote && !item.path.is_empty()) {
            let Some(twin) = self
                .kept
                .get(&plain_path(&item.path))
                .and_then(|id| there.get(id.as_str()))
            else {
                continue;
            };
            self.twins.insert(item.id.clone(), twin.id.clone());
            if item.kind == Kind::Episode {
                self.twins.insert(item.series_id.clone(), twin.series_id.clone());
                shows.insert(
                    twin.series_id.clone(),
                    (item.series_id.clone(), item.series_name.clone()),
                );
            }
        }
        let known: HashSet<String> = self
            .twins
            .iter()
            .flat_map(|(own, there)| [own.clone(), there.clone()])
            .collect();
        let mut here: HashMap<(bool, String), Vec<usize>> = HashMap::new();
        for (n, item) in self
            .items
            .iter()
            .enumerate()
            .filter(|(_, item)| !item.remote && item.kind != Kind::Episode && !known.contains(&item.id))
        {
            here.entry((item.kind == Kind::Movie, item.plain_name()))
                .or_default()
                .push(n);
        }
        for item in self
            .items
            .iter()
            .filter(|item| item.remote && item.kind != Kind::Episode && !known.contains(&item.id))
        {
            let alike = here.get(&(item.kind == Kind::Movie, item.plain_name()));
            let Some(own) = alike
                .into_iter()
                .flatten()
                .map(|n| &self.items[*n])
                .find(|own| own.is_same(item))
            else {
                continue;
            };
            self.twins.insert(own.id.clone(), item.id.clone());
            if item.kind == Kind::Series {
                shows.insert(item.id.clone(), (own.id.clone(), own.name.clone()));
            }
        }
        let place = |item: &Item| (item.series_id.clone(), item.season, item.episode);
        let own: HashMap<_, String> = self
            .items
            .iter()
            .filter(|item| !item.remote && item.kind == Kind::Episode)
            .map(|item| (place(item), item.id.clone()))
            .collect();
        for item in self
            .items
            .iter_mut()
            .filter(|item| item.remote && item.kind == Kind::Episode)
        {
            if let Some((id, name)) = shows.get(&item.series_id) {
                (item.series_id, item.series_name) = (id.clone(), name.clone());
                if let Some(id) = own.get(&place(item)) {
                    self.twins.insert(id.clone(), item.id.clone());
                }
            }
        }
        let double: HashSet<&String> = self.twins.values().collect();
        let there: HashMap<String, Item> = self
            .items
            .iter()
            .filter(|item| double.contains(&item.id))
            .map(|item| (item.id.clone(), item.clone()))
            .collect();
        for item in self.items.iter_mut().filter(|item| !item.remote) {
            if let Some(twin) = self.twins.get(&item.id).and_then(|id| there.get(id)) {
                item.borrow(twin, self.kept.contains_key(&plain_path(&item.path)));
            }
        }
        self.items.retain(|item| !double.contains(&item.id));
        self.drop_empty_shows();
        for (id, twin) in &self.twins {
            // whichever was watched last knows best
            if let Some(there) = self.watched.get(twin).copied()
                && self
                    .watched
                    .get(id)
                    .is_none_or(|here| here.last_played < there.last_played)
            {
                self.watched.insert(id.clone(), there);
            }
        }
    }

    /// a show without an episode is only a folder somebody left behind. one that is missing says so and stays, because
    /// it can be got
    fn drop_empty_shows(&mut self) {
        let filled: HashSet<String> = self
            .items
            .iter()
            .filter(|item| item.kind == Kind::Episode)
            .map(|item| item.series_id.clone())
            .collect();
        self.items
            .retain(|item| item.kind != Kind::Series || item.missing || filled.contains(&item.id));
    }

    /// a file that was copied from the nas, and its id there
    pub fn remember_kept(&mut self, path: &Path, id: &str) {
        let path = plain_path(&path.to_string_lossy());
        if let Some(db) = &self.db
            && let Err(why) = db.execute(
                "INSERT OR REPLACE INTO kept (path, id) VALUES (?1, ?2)",
                [path.as_str(), id],
            )
        {
            crate::log::write(&format!("where a copy came from wasn't written down: {why}"));
        }
        self.kept.insert(path, id.to_string());
    }

    /// its id on the nas, when it is there
    pub fn on_nas(&self, index: usize) -> Option<&str> {
        let item = &self.items[index];
        if item.remote {
            Some(&item.id)
        } else {
            self.twins.get(&item.id).map(String::as_str)
        }
    }

    /// the parts of an episode, which only a server knows. for a file it never saw, the one on the nas does
    fn part<'a>(&self, parts: &'a HashMap<String, (f64, f64)>, index: usize) -> Option<&'a (f64, f64)> {
        parts
            .get(&self.items[index].id)
            .or_else(|| parts.get(self.on_nas(index)?))
    }

    fn index(&mut self) {
        self.items.sort_by(|a, b| a.sort_name.cmp(&b.sort_name));
        self.by_id = self
            .items
            .iter()
            .enumerate()
            .map(|(i, item)| (item.id.clone(), i))
            .collect();
        self.episodes.clear();
        self.sets.clear();
        for (i, item) in self.items.iter().enumerate() {
            if item.kind == Kind::Movie && !item.missing && !item.set.is_empty() {
                self.sets.entry(item.set.clone()).or_default().push(i);
            }
            if item.kind == Kind::Episode {
                self.episodes.entry(item.series_id.clone()).or_default().push(i);
            }
        }
        for list in self.sets.values_mut() {
            list.sort_by_key(|i| self.items[*i].year);
        }
        for list in self.episodes.values_mut() {
            list.sort_by_key(|i| (self.items[*i].season, self.items[*i].episode));
        }
    }

    /// a newer copy takes over what was watched since it was read
    pub fn keep_watched(&mut self, before: &Self) {
        for (id, watched) in &before.watched {
            if self
                .watched
                .get(id)
                .is_none_or(|here| here.last_played < watched.last_played)
                && self.by_id.contains_key(id)
            {
                self.watched.insert(id.clone(), *watched);
            }
        }
    }

    /// the same title in this copy: by its id, or by its file when it got another one
    pub fn same(&self, item: &Item) -> Option<usize> {
        let file = |other: &Item| !item.path.is_empty() && other.path.eq_ignore_ascii_case(&item.path);
        self.find(&item.id)
            .or_else(|| self.items.iter().position(file))
            .or_else(|| self.owned(item))
    }

    /// this film or show on this pc, whatever its id is there
    fn owned(&self, item: &Item) -> Option<usize> {
        self.items
            .iter()
            .position(|other| !other.missing && other.is_same(item))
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
        self.part(&self.outros, index).is_some()
    }

    pub fn find(&self, id: &str) -> Option<usize> {
        self.by_id.get(id).copied()
    }

    pub fn watched(&self, index: usize) -> Watched {
        self.watched.get(&self.items[index].id).copied().unwrap_or_default()
    }

    pub fn episodes(&self, series: usize) -> &[usize] {
        self.episodes
            .get(&self.items[series].id)
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    /// the credits of a film or episode, when a marker for them can be trusted
    pub fn credits(&self, index: usize, duration: f64) -> Option<credits::Window> {
        let (start, end) = *self.part(&self.outros, index)?;
        credits::window(start, end, duration)
    }

    pub fn intro(&self, index: usize, duration: f64) -> Option<(f64, f64)> {
        let (start, end) = *self.part(&self.intros, index)?;
        credits::intro(start, end, duration)
    }

    pub fn shelf(&self, shelf: Shelf) -> Vec<usize> {
        self.pick(|item| match shelf {
            Shelf::Movies => item.kind == Kind::Movie,
            Shelf::Shows => item.kind == Kind::Series && !item.anime,
            Shelf::Anime => item.kind == Kind::Series && item.anime,
        })
    }

    /// the films of a series, in the order they came out
    pub fn set(&self, set: &str) -> &[usize] {
        self.sets.get(set).map(Vec::as_slice).unwrap_or_default()
    }

    /// a list where the films of one series are a single entry: the first of them, at the place of whichever came first
    pub fn folded(&self, list: &[usize]) -> Vec<usize> {
        let mut met = HashSet::new();
        list.iter()
            .map(|title| match self.set(&self.items[*title].set) {
                [first, _, ..] => *first,
                _ => *title,
            })
            .filter(|entry| met.insert(*entry))
            .collect()
    }

    /// what the names of the films have in common, as nobody else says what a series is called
    pub fn set_name(&self, films: &[usize]) -> String {
        let bare = |word: &str| word.trim_end_matches([':', ',', '-']).to_string();
        let names: Vec<Vec<&str>> = films
            .iter()
            .map(|film| self.items[*film].name.split_whitespace().collect())
            .collect();
        let Some(first) = names.first() else {
            return String::new();
        };
        let same = |at: usize| {
            names
                .iter()
                .all(|name| name.get(at).is_some_and(|word| bare(word) == bare(first[at])))
        };
        let mut shared: Vec<&str> = (0..first.len())
            .take_while(|at| same(*at))
            .map(|at| first[at])
            .collect();
        while shared.last().is_some_and(|word| {
            ["", "&", "a", "and", "of", "part", "the"].contains(&bare(word).to_lowercase().as_str())
        }) {
            shared.pop();
        }
        if shared.is_empty() {
            self.items[films[0]].name.clone()
        } else {
            bare(&shared.join(" "))
        }
    }

    /// only what can be watched now
    fn pick(&self, want: impl Fn(&Item) -> bool) -> Vec<usize> {
        (0..self.items.len())
            .filter(|i| !self.items[*i].missing && want(&self.items[*i]))
            .collect()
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
            .map(|i| {
                (
                    self.episodes(i)
                        .iter()
                        .map(|e| self.items[*e].added)
                        .fold(self.items[i].added, f64::max),
                    i,
                )
            })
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
                    let last = self
                        .episodes(i)
                        .iter()
                        .map(|e| self.watched(*e).last_played)
                        .fold(0.0, f64::max);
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

    /// nothing of this film or show is left to see
    pub fn is_seen(&self, title: usize) -> bool {
        if self.items[title].kind == Kind::Movie {
            return self.watched(title).played;
        }
        self.episodes(title).iter().all(|e| self.watched(*e).played) || self.up_next(title).is_none()
    }

    /// when this film, or an episode of this show, was last watched to its end
    pub fn finished(&self, title: usize) -> Option<f64> {
        let own = [title];
        let parts = if self.items[title].kind == Kind::Movie {
            &own
        } else {
            self.episodes(title)
        };
        parts
            .iter()
            .map(|part| self.watched(*part))
            .filter(|watched| watched.played && watched.last_played > 0.0)
            .map(|watched| watched.last_played)
            .reduce(f64::max)
    }

    /// the episode of a show to play now: the one left half-way, else the first unwatched after the last one watched
    pub fn up_next(&self, series: usize) -> Option<usize> {
        let regular: Vec<usize> = self
            .episodes(series)
            .iter()
            .copied()
            .filter(|e| self.items[*e].season > 0)
            .collect();
        let list = if regular.is_empty() {
            self.episodes(series).to_vec()
        } else {
            regular
        };
        let seen = |e: &usize| self.watched(*e).last_played;
        let last = (0..list.len())
            .filter(|k| seen(&list[*k]) > 0.0)
            .max_by(|a, b| seen(&list[*a]).total_cmp(&seen(&list[*b])));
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
        list[place + 1..]
            .iter()
            .copied()
            .find(|e| (self.items[*e].season == 0) == (item.season == 0))
    }

    /// remembers where playback is; past nine tenths it counts as watched
    pub fn save_position(&mut self, index: usize, seconds: f64, duration: f64) {
        let id = self.items[index].id.clone();
        let mut watched = self.watched(index);
        let length = if duration > 0.0 {
            duration
        } else {
            self.items[index].runtime
        };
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
        for id in [Some(&id), self.twins.get(&id)].into_iter().flatten() {
            let saved = db.execute(
                "INSERT INTO userdata (id, played, position, last_played, play_count, changed, dirty) VALUES (?1, ?2, \
                    ?3, ?4, ?5, ?4, 1)
                 ON CONFLICT(id) DO UPDATE SET played=?2, position=?3, last_played=?4, play_count=?5, changed=?4, \
                     dirty=1",
                params![
                    id,
                    watched.played as i64,
                    watched.position,
                    watched.last_played,
                    watched.play_count
                ],
            );
            if let Err(error) = saved {
                crate::log::write(&format!("position not saved: {error}"));
            }
        }
        if unknown_length {
            let _ = db.execute(
                "UPDATE items SET data = json_set(data, '$.runtime', ?2) WHERE id = ?1",
                params![self.items[index].id, duration],
            );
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
    let first = |keys: [&str; 3]| {
        keys.iter()
            .map(|key| text(key))
            .find(|url| !url.is_empty())
            .unwrap_or_default()
    };
    let (art, wide_art) = (
        first(["thumb", "backdrop", "poster"]),
        first(["backdrop", "thumb", "poster"]),
    );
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
        genres: value["genres"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .flat_map(genres)
            .collect(),
        age: text("age"),
        imdb: value["provider"]["Imdb"].as_str().unwrap_or_default().to_string(),
        set: value["provider"]["TmdbCollection"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
        rating: value["rating"].as_f64().unwrap_or(0.0),
        runtime: value["runtime"].as_f64().unwrap_or(0.0),
        path: text("path"),
        remote: value["source"] == "nas",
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
        library.items.push(Item {
            id: "s".into(),
            kind: Kind::Series,
            name: "Show".into(),
            ..Item::default()
        });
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
    fn what_is_here_and_on_the_nas_is_one_title() {
        let item = |id: &str, kind, name: &str, year, remote| Item {
            id: id.into(),
            kind,
            name: name.into(),
            year,
            remote,
            ..Item::default()
        };
        let episode = |id: &str, show: &str, number, remote| Item {
            series_id: show.into(),
            season: 1,
            episode: number,
            ..item(id, Kind::Episode, id, 0, remote)
        };
        let library = Library::with(vec![
            item("a", Kind::Movie, "Dune", 2021, false),
            item("far-a", Kind::Movie, "Dune (2021)", 2021, true),
            item("far-old", Kind::Movie, "Dune", 1984, true),
            item("s", Kind::Series, "Show", 0, false),
            item("far-s", Kind::Series, "Show", 2020, true),
            episode("s1", "s", 1, false),
            episode("far-s1", "far-s", 1, true),
            episode("far-s2", "far-s", 2, true),
        ]);
        let mut names: Vec<&str> = library.items.iter().map(|item| item.id.as_str()).collect();
        names.sort();
        assert_eq!(names, ["a", "far-old", "far-s2", "s", "s1"]);
        let show = library.find("s").unwrap();
        assert_eq!(
            library
                .episodes(show)
                .iter()
                .map(|one| library.items[*one].id.as_str())
                .collect::<Vec<_>>(),
            ["s1", "far-s2"]
        );
        assert_eq!(library.on_nas(library.find("s1").unwrap()), Some("far-s1"));
        assert_eq!(library.on_nas(library.find("far-old").unwrap()), Some("far-old"));
    }

    #[test]
    fn a_show_without_an_episode_is_nowhere_until_it_has_one() {
        let show = |id: &str, missing| Item {
            id: id.into(),
            kind: Kind::Series,
            name: "JoJo".into(),
            missing,
            ..Item::default()
        };
        let mut library = Library::with(vec![show("left", false)]);
        assert!(library.items.is_empty());
        // on its way, it is listed as the one that isn't here yet and not taken for the empty folder
        assert_eq!(library.add_missing(vec![show("tt1", true)]), [0]);
        assert!(library.items[0].missing && library.shelf(Shelf::Shows).is_empty());
        // its first episode is here, and the rest is still coming
        let first = Item {
            id: "e1".into(),
            kind: Kind::Episode,
            series_id: "left".into(),
            season: 1,
            episode: 1,
            ..Item::default()
        };
        let library = Library::with(vec![show("left", false), first]);
        assert_eq!(library.shelf(Shelf::Shows).len(), 1);
        assert_eq!(library.search("jojo").len(), 1);
    }

    #[test]
    fn films_of_one_series_are_one_entry() {
        let film = |name: &str, year, set: &str| Item {
            id: name.into(),
            name: name.into(),
            sort_name: name.to_lowercase(),
            year,
            set: set.into(),
            ..Item::default()
        };
        let library = Library::with(vec![
            film("Harry Potter and the Chamber of Secrets", 2002, "1"),
            film("Harry Potter and the Philosopher's Stone", 2001, "1"),
            film("Dune", 2021, "2"),
            film("Dune: Part Two", 2024, "2"),
            film("Heat", 1995, ""),
            film("Alone", 1996, ""),
            film("Spider-Man: Brand New Day", 2026, "3"),
            film("Percy Jackson & the Olympians: The Lightning Thief", 2010, "4"),
            film("Percy Jackson: Sea of Monsters", 2013, "4"),
        ]);
        let names = |list: &[usize]| {
            list.iter()
                .map(|film| library.items[*film].name.clone())
                .collect::<Vec<_>>()
        };
        let folded = library.folded(&library.shelf(Shelf::Movies));
        assert_eq!(
            names(&folded),
            [
                "Alone",
                "Dune",
                "Harry Potter and the Philosopher's Stone",
                "Heat",
                "Percy Jackson & the Olympians: The Lightning Thief",
                "Spider-Man: Brand New Day"
            ]
        );
        let called = |set: &str| library.set_name(library.set(set));
        assert_eq!(
            [called("1"), called("2"), called("4")],
            ["Harry Potter", "Dune", "Percy Jackson"]
        );
        assert!(library.set("").is_empty());
    }

    #[test]
    fn a_film_in_a_shared_folder_and_on_a_disk_is_one() {
        let film = |id: &str, name: &str, path: &str, remote| Item {
            id: id.into(),
            name: name.into(),
            year: 2001,
            path: path.into(),
            remote,
            ..Item::default()
        };
        let library = Library::with(vec![
            film(
                "own",
                "The Sorcerer's Stone",
                "D:\\Movies\\Stone (2001)\\Stone (2001).mkv",
                false,
            ),
            film(
                "server",
                "The Philosopher's Stone",
                "\\\\nas\\Media\\Movies\\Stone (2001)\\Stone (2001).mkv",
                false,
            ),
            film("far", "The Philosopher's Stone", "", true),
            film("other", "Heat", "\\\\nas\\Media\\Movies\\Heat\\Heat.mkv", false),
        ]);
        let seen: Vec<_> = library
            .items
            .iter()
            .map(|item| (item.id.as_str(), item.path.as_str()))
            .collect();
        assert_eq!(seen.len(), 2);
        assert!(seen.contains(&("server", "D:\\Movies\\Stone (2001)\\Stone (2001).mkv")));
        assert!(seen.contains(&("other", "\\\\nas\\Media\\Movies\\Heat\\Heat.mkv")));
        assert_eq!(library.on_nas(library.find("server").unwrap()), Some("far"));
    }

    #[test]
    fn a_copy_is_known_by_its_file() {
        let item = |id: &str, kind, name: &str, path: &str, remote| Item {
            id: id.into(),
            kind,
            name: name.into(),
            path: path.into(),
            remote,
            ..Item::default()
        };
        let mut library = Library {
            items: vec![
                item("a", Kind::Movie, "Far Away Film", "D:\\Atlas\\Movies\\Film.mkv", false),
                item("far-a", Kind::Movie, "Minuscule 2", "", true),
            ],
            ..Library::default()
        };
        library.remember_kept(Path::new("d:/atlas/movies/film.mkv"), "far-a");
        library.join();
        library.index();
        assert_eq!(library.items.len(), 1);
        assert_eq!(library.on_nas(0), Some("far-a"));
        assert_eq!(
            (library.items[0].name.as_str(), library.items[0].remote),
            ("Minuscule 2", false)
        );
    }

    #[test]
    fn a_missing_title_is_only_missing_until_it_is_here() {
        let film = |id: &str, name: &str, year, missing| Item {
            id: id.into(),
            name: name.into(),
            year,
            missing,
            ..Item::default()
        };
        let mut library = Library::with(vec![film("a", "Dune: Part Two", 2024, false)]);
        let wanted = || {
            vec![
                film("tt1", "Dune - Part Two", 2024, true),
                film("tt2", "Heat", 1995, true),
            ]
        };
        assert_eq!(library.add_missing(wanted()), vec![0, 1]);
        assert_eq!(library.add_missing(wanted()), vec![0, 1]);
        assert_eq!(library.shelf(Shelf::Movies), vec![0]);
        let later = Library::with(vec![film("b", "Heat", 1995, false)]);
        assert_eq!(later.same(&library.items[1]), Some(0));
    }
}
