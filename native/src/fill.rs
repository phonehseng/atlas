//! keeps the library up to date by itself, on a thread of its own: reads the folders, asks for descriptions and
//! pictures, stays in step with jellyfin when there is one, and sleeps until a folder changes
use crate::app::{Note, Post};
use crate::http::Server;
use crate::library::{Library, now};
use crate::scan::{self, Found};
use crate::{jellyfin, lookup, nas};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForMultipleObjects};
use windows::core::HSTRING;

/// files arrive in bursts, and a big one is still being written when it appears
const SETTLE: Duration = Duration::from_secs(4);
/// while something couldn't be reached
const AGAIN: u32 = 20 * 60 * 1000;
/// even when every folder is watched: a watch that breaks says nothing, and looking takes a moment
const ANYWAY: u32 = 30 * 60 * 1000;
/// when a folder isn't watched
const SOON: u32 = 60 * 1000;
/// a title nobody knew may be known later
const ASK_AGAIN: f64 = 14.0 * 86_400.0;
/// windows waits for 64 things at once
const MOST_FOLDERS: usize = 60;

pub const EMPTY_SHOWS: &str = "DELETE FROM items WHERE type = 'Series' AND id NOT IN
    (SELECT series_id FROM items WHERE type = 'Episode' AND series_id IS NOT NULL)";

#[derive(Default)]
struct Wishes {
    folders: Vec<PathBuf>,
    folders_changed: bool,
    /// something was added, whether or not a watch noticed
    look: bool,
    /// folders somebody took off the list, with the titles in them
    left: Vec<PathBuf>,
    /// every title is looked up again
    fresh: bool,
    /// what is on the nas has no place here any more
    forget_nas: bool,
    segments: Vec<String>,
}

/// the window's side of it
#[derive(Clone)]
pub struct Keeper {
    wishes: Arc<Mutex<Wishes>>,
    wake: isize,
}

impl Keeper {
    pub fn start(home: PathBuf, folders: Vec<PathBuf>, server: Server, user: String, post: Post) -> Self {
        let event = unsafe { CreateEventW(None, false, false, None) }.unwrap_or_default();
        let wishes = Arc::new(Mutex::new(Wishes {
            folders,
            ..Wishes::default()
        }));
        let keeper = Self {
            wishes: wishes.clone(),
            wake: event.0 as isize,
        };
        let wake = keeper.wake;
        std::thread::spawn(move || {
            let library = Library::open(&home).unwrap_or_else(|error| {
                crate::log::write(&format!("the library didn't open: {error}"));
                Library::default()
            });
            post.send(Note::Library(Box::new(library)));
            match Connection::open(home.join("catalog.db")) {
                Ok(db) => {
                    let _ = db.busy_timeout(Duration::from_secs(5));
                    Worker {
                        home,
                        db,
                        server,
                        user,
                        post,
                        wishes,
                        wake,
                    }
                    .run();
                }
                Err(error) => crate::log::write(&format!("the library can't be filled: {error}")),
            }
        });
        keeper
    }

    fn poke(&self) {
        let _ = unsafe { SetEvent(HANDLE(self.wake as *mut _)) };
    }

    /// something was watched, which a server may want to know
    pub fn watched(&self) {
        self.poke();
    }

    /// the videos stay, and only their titles go
    pub fn leave_folder(&self, folder: PathBuf, rest: Vec<PathBuf>) {
        self.wishes.lock().unwrap().left.push(folder);
        self.use_folders(rest);
    }

    /// pictures and descriptions once more, for titles that have none
    pub fn look_up_again(&self) {
        self.wishes.lock().unwrap().fresh = true;
        self.look();
    }

    pub fn use_folders(&self, folders: Vec<PathBuf>) {
        let mut wishes = self.wishes.lock().unwrap();
        wishes.folders = folders;
        wishes.folders_changed = true;
        drop(wishes);
        self.poke();
    }

    /// something new is in the folders
    pub fn look(&self) {
        self.wishes.lock().unwrap().look = true;
        self.poke();
    }

    pub fn forget_nas(&self) {
        let mut wishes = self.wishes.lock().unwrap();
        wishes.forget_nas = true;
        wishes.look = true;
        drop(wishes);
        self.poke();
    }

    /// asks for the credits of an episode
    pub fn segments(&self, id: &str) {
        self.wishes.lock().unwrap().segments.push(id.to_string());
        self.poke();
    }
}

struct Worker {
    home: PathBuf,
    db: Connection,
    server: Server,
    user: String,
    post: Post,
    wishes: Arc<Mutex<Wishes>>,
    wake: isize,
}

impl Worker {
    fn has_server(&self) -> bool {
        !self.server.address.is_empty() && !self.server.token.is_empty() && !self.user.is_empty()
    }

    fn run(self) {
        loop {
            // first, because the titles that are known say which folders are used
            if let Err(error) = self.leave_folders() {
                crate::log::write(&format!("a folder wasn't left: {error}"));
            }
            let folders = self.folders();
            // watching starts before looking, so nothing falls between
            let watches: Vec<HANDLE> = folders
                .iter()
                .take(MOST_FOLDERS)
                .filter_map(|folder| {
                    let names = FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME;
                    unsafe { FindFirstChangeNotificationW(&HSTRING::from(folder.as_path()), true, names) }.ok()
                })
                .collect();
            let complete = self.everything(&folders);
            self.post.send(Note::Looked);
            let watched = !folders.is_empty() && watches.len() == folders.len().min(MOST_FOLDERS);
            if !watched {
                crate::log::write(&format!("{} of {} folders are watched", watches.len(), folders.len()));
            }
            self.wait(
                &watches,
                if !watched {
                    SOON
                } else if complete {
                    ANYWAY
                } else {
                    AGAIN
                },
            );
            for watch in watches {
                let _ = unsafe { FindCloseChangeNotification(watch) };
            }
        }
    }

    /// returns when the folders should be read again; smaller wishes are granted on the way
    fn wait(&self, watches: &[HANDLE], patience: u32) {
        let handles: Vec<HANDLE> = [HANDLE(self.wake as *mut _)]
            .into_iter()
            .chain(watches.iter().copied())
            .collect();
        while unsafe { WaitForMultipleObjects(&handles, false, patience) } == WAIT_OBJECT_0 {
            let (segments, folders_changed, look) = {
                let mut wishes = self.wishes.lock().unwrap();
                (
                    std::mem::take(&mut wishes.segments),
                    std::mem::take(&mut wishes.folders_changed),
                    std::mem::take(&mut wishes.look),
                )
            };
            if look {
                break; // after the pause below, for a file that is only just there
            }
            if folders_changed {
                return;
            }
            for id in segments.into_iter().filter(|id| !id.starts_with("local:")) {
                let there: Option<String> = self
                    .db
                    .query_row("SELECT source FROM items WHERE id = ?1", [&id], |row| row.get(0))
                    .optional()
                    .ok()
                    .flatten();
                let data = match there.as_deref() {
                    Some(jellyfin::NAS) => {
                        nas::link().and_then(|link| jellyfin::segments(&self.db, &link.jellyfin, &id).ok())
                    }
                    _ if self.has_server() => jellyfin::segments(&self.db, &self.server, &id).ok(),
                    _ => None,
                };
                if let Some(data) = data {
                    self.post.send(Note::Segments(id, data));
                }
            }
            self.push();
        }
        std::thread::sleep(SETTLE);
    }

    /// tells the servers what was watched. one that can't be reached hears of it later, because it stays marked
    fn push(&self) {
        if self.has_server() {
            let _ = jellyfin::push(&self.db, &self.server, &self.user, jellyfin::HERE);
        }
        if let Some(link) = nas::link() {
            let _ = jellyfin::push(&self.db, &link.jellyfin, &link.user, jellyfin::NAS);
        }
    }

    /// true when nothing is left to ask for later
    fn everything(&self, folders: &[PathBuf]) -> bool {
        let failed = |what: &str, error: String| crate::log::write(&format!("{what}: {error}"));
        match self.scan(folders) {
            Ok(true) => self.reload(),
            Ok(false) => {}
            Err(error) => failed("the folders weren't read", error.to_string()),
        }
        let mut complete = true;
        if std::mem::take(&mut self.wishes.lock().unwrap().forget_nas) {
            if let Err(error) = self.db.execute("DELETE FROM items WHERE source = ?1", [jellyfin::NAS]) {
                failed("the nas wasn't forgotten", error.to_string());
            }
            self.reload();
        }
        if let Some(link) = nas::link() {
            match jellyfin::pull(&self.db, &link.jellyfin, &link.user, jellyfin::NAS) {
                Ok(true) => self.reload(),
                Ok(false) => {}
                Err(error) => {
                    failed("the nas didn't tell what it has", error);
                    complete = false;
                }
            }
        }
        if self.has_server() {
            match jellyfin::pull(&self.db, &self.server, &self.user, jellyfin::HERE) {
                Ok(true) => {
                    // the server notices a minute later than atlas what was added or deleted, and the folders are right
                    if let Err(error) = self.scan(folders) {
                        failed("the folders weren't read again", error.to_string());
                    }
                    self.reload();
                }
                Ok(false) => {}
                Err(_) => complete = false, // usually just not running, which is fine
            }
        }
        self.push();
        match self.describe() {
            Ok(()) => {}
            Err(error) => {
                failed("descriptions wait for later", error);
                complete = false;
            }
        }
        complete
    }

    fn reload(&self) {
        match Library::open(&self.home) {
            Ok(library) => self.post.send(Note::Library(Box::new(library))),
            Err(error) => crate::log::write(&format!("the library didn't open again: {error}")),
        }
    }

    fn leave_folders(&self) -> rusqlite::Result<()> {
        let (left, kept, fresh) = {
            let mut wishes = self.wishes.lock().unwrap();
            (
                std::mem::take(&mut wishes.left),
                wishes.folders.clone(),
                std::mem::take(&mut wishes.fresh),
            )
        };
        if fresh {
            self.db.execute(
                "UPDATE items SET data = json_remove(data, '$.asked', '$.found') WHERE source = 'local'",
                [],
            )?;
        }
        if left.is_empty() {
            return Ok(());
        }
        // what a server told about comes from its own list of folders, and stays
        let rows: Vec<(String, String)> = {
            let mut ask = self
                .db
                .prepare("SELECT id, path FROM items WHERE source = 'local' AND path IS NOT NULL")?;
            ask.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?
        };
        let work = self.db.unchecked_transaction()?;
        for (id, _) in rows.iter().filter(|(_, path)| is_left(Path::new(path), &left, &kept)) {
            work.execute("DELETE FROM items WHERE id = ?1", [id])?; // what was watched stays, in case it returns
        }
        work.execute(EMPTY_SHOWS, [])?;
        work.commit()?;
        self.reload();
        Ok(())
    }

    /// the folders the person chose, and the ones a server's library is in
    fn folders(&self) -> Vec<PathBuf> {
        let mut folders = self.wishes.lock().unwrap().folders.clone();
        let titles = self.titles().unwrap_or_else(|error| {
            crate::log::write(&format!("the folders aren't known: {error}"));
            Vec::new()
        });
        for (title, path) in titles {
            if let Some(root) = library_folder(&title, Path::new(&path))
                && !folders.iter().any(|known| root.starts_with(known))
            {
                folders.push(root.to_path_buf());
            }
        }
        folders.retain(|folder| folder.is_dir());
        folders
    }

    /// the film's or show's name with each file
    fn titles(&self) -> rusqlite::Result<Vec<(String, String)>> {
        let mut ask = self.db.prepare(
            "SELECT coalesce(json_extract(data, '$.series_name'), json_extract(data, '$.name'), ''), path FROM items
             WHERE type IN ('Movie','Episode') AND path IS NOT NULL",
        )?;
        let rows = ask.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        rows.collect()
    }

    /// (id, type, path) of everything with a file
    fn files(&self) -> rusqlite::Result<Vec<(String, String, String)>> {
        let mut ask = self
            .db
            .prepare("SELECT id, type, path FROM items WHERE type IN ('Movie','Episode') AND path IS NOT NULL")?;
        let rows = ask.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
        rows.collect()
    }

    fn scan(&self, folders: &[PathBuf]) -> rusqlite::Result<bool> {
        let mut found = scan::walk(folders);
        found.sort_by(|a, b| b.size.cmp(&a.size)); // of two copies the better one comes first
        let known = self.files()?;
        let there: HashSet<String> = found.iter().map(|one| one.path.to_lowercase()).collect();
        let known_paths: HashSet<String> = known.iter().map(|(_, _, path)| path.to_lowercase()).collect();
        // gone means the folder is there and the file isn't; an unplugged disk hides its titles from nobody
        let gone: Vec<&(String, String, String)> = known
            .iter()
            .filter(|(_, _, path)| !there.contains(&path.to_lowercase()))
            .filter(|(_, _, path)| {
                folders.iter().any(|folder| Path::new(path).starts_with(folder)) && !Path::new(path).exists()
            })
            .collect();
        let gone_ids: HashSet<&str> = gone.iter().map(|(id, _, _)| id.as_str()).collect();
        let mut shows: HashMap<String, String> = HashMap::new(); // a show's folder -> its id
        {
            let mut ask = self.db.prepare(
                "SELECT series_id, path FROM items WHERE type = 'Episode' AND series_id IS \
                NOT NULL AND path IS NOT NULL",
            )?;
            for row in ask.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))? {
                let (series, path) = row?;
                shows.insert(
                    scan::title_folder(Path::new(&path))
                        .display()
                        .to_string()
                        .to_lowercase(),
                    series,
                );
            }
        }
        let work = self.db.unchecked_transaction()?;
        let mut changed = false;
        let mut replaced: HashSet<String> = HashSet::new();
        for one in found
            .iter()
            .filter(|one| !known_paths.contains(&one.path.to_lowercase()))
        {
            if let Some(id) = add(&work, one, &mut shows, &gone_ids)? {
                replaced.insert(id);
                changed = true;
            }
        }
        for (id, _, _) in gone.iter().filter(|(id, _, _)| !replaced.contains(id)) {
            work.execute("DELETE FROM items WHERE id = ?1", [id])?; // what was watched stays, in case it returns
            changed = true;
        }
        if changed {
            work.execute(EMPTY_SHOWS, [])?;
        }
        work.commit()?;
        Ok(changed)
    }

    /// asks for descriptions of what the folders brought; the window shows them as they come
    fn describe(&self) -> Result<(), String> {
        let rows: Vec<Value> = {
            let mut ask = self
                .db
                .prepare("SELECT data FROM items WHERE source = 'local'")
                .map_err(|e| e.to_string())?;
            let rows = ask
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(|e| e.to_string())?;
            rows.filter_map(|data| serde_json::from_str::<Value>(&data.ok()?).ok())
                .collect()
        };
        let open = |row: &&Value| row["found"] != true && now() - row["asked"].as_f64().unwrap_or(0.0) > ASK_AGAIN;
        let mut shown = std::time::Instant::now();
        let mut fresh = false;
        let mut tell = |fresh: &mut bool, last: bool| {
            if *fresh && (last || shown.elapsed() > Duration::from_secs(3)) {
                self.reload();
                *fresh = false;
                shown = std::time::Instant::now();
            }
        };
        let id_of = |row: &Value, key: &str| row["provider"][key].as_str().unwrap_or_default().to_string();
        for film in rows.iter().filter(|row| row["type"] == "Movie").filter(open) {
            let title = film["name"].as_str().unwrap_or_default();
            let about = lookup::film(title, film["year"].as_i64().unwrap_or(0), &id_of(film, "Imdb"))?;
            self.save(film, about.as_ref(), true);
            fresh = true;
            tell(&mut fresh, false);
        }
        let mut shows: HashMap<String, Vec<&Value>> = HashMap::new();
        for episode in rows.iter().filter(|row| row["type"] == "Episode").filter(open) {
            shows
                .entry(episode["series_id"].as_str().unwrap_or_default().to_string())
                .or_default()
                .push(episode);
        }
        for (id, episodes) in shows {
            let show: Option<String> = self
                .db
                .query_row("SELECT data FROM items WHERE id = ?1", [&id], |row| row.get(0))
                .optional()
                .map_err(|e| e.to_string())?;
            let Some(show) = show.and_then(|data| serde_json::from_str::<Value>(&data).ok()) else {
                continue;
            };
            let title = show["name"].as_str().unwrap_or_default();
            let answer = lookup::show(title, show["year"].as_i64().unwrap_or(0), &id_of(&show, "Tvdb"))?;
            if show["source"] == "local" {
                self.save(&show, answer.as_ref().map(|answer| &answer.about), true);
            }
            for episode in episodes {
                let place = (
                    episode["season_no"].as_i64().unwrap_or(0),
                    episode["episode_no"].as_i64().unwrap_or(0),
                );
                // the file's own name for an episode is kept; numbering differs between databases, names don't lie
                let name = episode["name"]
                    .as_str()
                    .filter(|name| !name.starts_with("Episode "))
                    .unwrap_or_default();
                self.save(
                    episode,
                    answer.as_ref().and_then(|answer| answer.episode(name, place)),
                    name.is_empty(),
                );
            }
            let rename = "UPDATE items SET data = json_set(data, '$.series_name',
                (SELECT json_extract(data, '$.name') FROM items WHERE id = ?1)) WHERE series_id = ?1";
            self.db.execute(rename, [&id]).map_err(|e| e.to_string())?;
            fresh = true;
            tell(&mut fresh, false);
        }
        tell(&mut fresh, true);
        Ok(())
    }

    fn save(&self, row: &Value, about: Option<&lookup::About>, rename: bool) {
        let mut row = row.clone();
        row["asked"] = now().into();
        if let Some(about) = about {
            row["found"] = true.into();
            if rename && !about.name.is_empty() {
                row["name"] = about.name.clone().into();
                row["sort_name"] = sort_name(&about.name).into();
            }
            if about.year > 0 {
                row["year"] = about.year.into();
            }
            row["overview"] = about.overview.clone().into();
            row["genres"] = about.genres.clone().into();
            row["rating"] = about.rating.into();
            row["runtime"] = about.runtime.into();
            row["poster"] = about.poster.clone().into();
            row["backdrop"] = about.backdrop.clone().into();
            if row["type"] == "Episode" {
                row["thumb"] = about.poster.clone().into();
            }
        }
        if let Err(error) = self.db.execute(
            "UPDATE items SET data = ?2 WHERE id = ?1",
            params![row["id"].as_str(), row.to_string()],
        ) {
            crate::log::write(&format!("a description wasn't saved: {error}"));
        }
    }
}

/// in a folder that was taken off the list, and in none that is still on it
fn is_left(file: &Path, left: &[PathBuf], kept: &[PathBuf]) -> bool {
    left.iter().any(|folder| file.starts_with(folder)) && !kept.iter().any(|folder| file.starts_with(folder))
}

/// the folder a library is in, from one of its files. a title usually has a folder of its own there; when the folder
/// isn't named after the title, the files lie in the library's folder itself
fn library_folder<'a>(title: &str, file: &'a Path) -> Option<&'a Path> {
    let folder = scan::title_folder(file);
    let name = lookup::simple(&folder.file_name()?.to_string_lossy());
    let title = lookup::simple(title);
    let root = if !title.is_empty() && name.starts_with(&title) {
        folder.parent()?
    } else {
        folder
    };
    root.parent().map(|_| root) // never a whole drive
}

/// the names stay the same when a file is renamed or replaced by a better one, so what was watched stays with it
fn local_id(kind: &str, title: &str, year: i64) -> String {
    let year = if year > 0 { format!("-{year}") } else { String::new() };
    format!("local:{kind}:{}{year}", lookup::simple(title))
}

/// puts a file into the library; the id of its entry when that changed something
fn add(
    db: &Connection,
    one: &Found,
    shows: &mut HashMap<String, String>,
    gone: &HashSet<&str>,
) -> rusqlite::Result<Option<String>> {
    let shelf = |usual: &str| {
        if one.anime {
            "anime".to_string()
        } else {
            usual.to_string()
        }
    };
    let provider = json!({"Tvdb": one.tvdb, "Tmdb": one.tmdb, "Imdb": one.imdb});
    let entry = |id: &str, kind: &str, name: &str| {
        json!({"id": id, "type": kind, "source": "local",
            "library": shelf(if kind == "Movie" { "movies" } else { "shows" }), "name": name,
               "sort_name": sort_name(name), "year": one.year, "path": one.path, "added": one.added,
               "provider": provider})
    };
    let put = |row: &Value| {
        db.execute(
            "INSERT OR REPLACE INTO items (id, type, source, series_id, season_id, path, data) VALUES (?1, ?2, \
                'local', ?3, NULL, ?4, ?5)",
            params![
                row["id"].as_str(),
                row["type"].as_str(),
                row["series_id"].as_str(),
                row["path"].as_str(),
                row.to_string()
            ],
        )
    };
    let Some((season, number)) = one.episode else {
        let id = local_id("movie", &one.title, one.year);
        return replace_or(db, one, &id, gone, || put(&entry(&id, "Movie", &one.title)).map(|_| ()));
    };
    let folder = scan::title_folder(Path::new(&one.path))
        .display()
        .to_string()
        .to_lowercase();
    let series = match shows.get(&folder).filter(|id| !id.starts_with("local:")) {
        Some(id) => id.clone(),
        None => {
            let id = local_id("series", &one.title, one.year);
            let exists: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM items WHERE id = ?1)", [&id], |row| {
                row.get(0)
            })?;
            if !exists {
                let mut row = entry(&id, "Series", &one.title);
                row["path"] = Value::Null;
                put(&row)?;
            }
            shows.insert(folder, id.clone());
            id
        }
    };
    let same: Option<String> = db
        .query_row(
            "SELECT id FROM items WHERE type = 'Episode' AND series_id = ?1 AND json_extract(data, '$.season_no') = ?2
             AND json_extract(data, '$.episode_no') = ?3",
            params![series, season, number],
            |row| row.get(0),
        )
        .optional()?;
    let id = same.unwrap_or_else(|| {
        format!(
            "{}:s{season:02}e{number:02}",
            series.replace("local:series:", "local:ep:")
        )
    });
    replace_or(db, one, &id, gone, || {
        let name = if one.name.is_empty() {
            format!("Episode {number}")
        } else {
            one.name.clone()
        };
        let show: String = db
            .query_row(
                "SELECT json_extract(data, '$.name') FROM items WHERE id = ?1",
                [&series],
                |row| row.get(0),
            )
            .unwrap_or(one.title.clone());
        let mut row = entry(&id, "Episode", &name);
        row["series_id"] = series.clone().into();
        row["series_name"] = show.into();
        row["season_no"] = season.into();
        row["episode_no"] = number.into();
        put(&row).map(|_| ())
    })
}

/// an entry whose file is gone gets the new file; one whose file is there keeps it, and this is just a second copy
fn replace_or(
    db: &Connection,
    one: &Found,
    id: &str,
    gone: &HashSet<&str>,
    create: impl FnOnce() -> rusqlite::Result<()>,
) -> rusqlite::Result<Option<String>> {
    let exists: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM items WHERE id = ?1)", [id], |row| {
        row.get(0)
    })?;
    if !exists {
        create()?;
    } else if gone.contains(id) {
        db.execute(
            "UPDATE items SET path = ?2, data = json_set(data, '$.path', ?2) WHERE id = ?1",
            params![id, one.path],
        )?;
    } else {
        return Ok(None);
    }
    Ok(Some(id.to_string()))
}

pub fn sort_name(name: &str) -> String {
    let lower = name.to_lowercase();
    ["the ", "a ", "an "]
        .iter()
        .find_map(|article| lower.strip_prefix(article))
        .unwrap_or(&lower)
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_inside_another_one_stays_when_the_other_goes() {
        let left = [PathBuf::from(r"D:\Media")];
        assert!(is_left(Path::new(r"D:\Media\Films\a.mkv"), &left, &[]));
        assert!(!is_left(
            Path::new(r"D:\Media\Films\a.mkv"),
            &left,
            &[r"D:\Media\Films".into()]
        ));
        assert!(!is_left(Path::new(r"D:\Media 2\a.mkv"), &left, &[]));
    }

    #[test]
    fn a_library_is_one_folder_above_its_titles_or_around_loose_files() {
        let of = |title: &str, path: &'static str| {
            library_folder(title, Path::new(path)).map(|root| root.display().to_string())
        };
        assert_eq!(
            of(
                "Initial D",
                r"D:\Media\Anime\Initial D (1998) [tvdbid-1]\Season 01\a.mkv"
            )
            .as_deref(),
            Some(r"D:\Media\Anime")
        );
        assert_eq!(
            of("The Matrix", r"C:\Users\me\Films\matrix.mkv").as_deref(),
            Some(r"C:\Users\me\Films")
        );
        assert_eq!(of("Up", r"D:\Up (2009)\Up.mkv"), None);
    }
}
