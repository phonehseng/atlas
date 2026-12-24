//! keeps a jellyfin server and this library in step, for people who have one. atlas never needs it to browse or play.
//! there can be two: one on this pc, whose files are here, and one on a nas
use crate::fill::sort_name;
use crate::http::Server;
use crate::library::{date, now};
use crate::scan::clean_name;
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

const TICKS: f64 = 10_000_000.0;
const PAGE: usize = 1000;
const FIELDS: &str = "Overview,Genres,ProductionYear,OfficialRating,CommunityRating,Path,ProviderIds,DateCreated,SortName,Tags,OriginalTitle";

/// what an entry is called that comes from the server on this pc, or from the one on a nas
pub const HERE: &str = "jellyfin";
pub const NAS: &str = "nas";

/// copies the library and what was watched from the server; true when something changed here
pub fn pull(db: &Connection, server: &Server, user: &str, source: &str) -> Result<bool, String> {
    let ask = |path: String| -> Result<Value, String> {
        serde_json::from_slice(&server.get(&path)?).map_err(|e| e.to_string())
    };
    let views = ask(format!("/UserViews?userId={user}"))?;
    let mut shelves: Vec<(&str, String)> = Vec::new();
    for view in views["Items"].as_array().into_iter().flatten() {
        let name = view["Name"].as_str().unwrap_or_default().to_lowercase();
        let shelf = match view["CollectionType"].as_str() {
            _ if name.contains("anime") => "anime",
            Some("movies") => "movies",
            Some("tvshows") => "shows",
            None => "mixed",
            _ => continue,
        };
        shelves.push((shelf, view["Id"].as_str().unwrap_or_default().to_string()));
    }
    // a title in two places belongs with the anime
    shelves.sort_by_key(|(shelf, _)| *shelf != "anime");
    let mut rows: HashMap<String, Value> = HashMap::new();
    let mut seen: HashMap<String, Value> = HashMap::new();
    for (shelf, view) in shelves {
        let mut start = 0;
        loop {
            let page = ask(format!(
                "/Items?userId={user}&ParentId={view}&Recursive=true&IncludeItemTypes=Movie,Series,Episode\
                 &CollapseBoxSetItems=false&Fields={FIELDS}\
                 &EnableImageTypes=Primary,Backdrop,Thumb&SortBy=SortName&StartIndex={start}&Limit={PAGE}"
            ))?;
            let items = page["Items"].as_array().cloned().unwrap_or_default();
            for item in items.iter().filter(|item| has_file(item)) {
                let id = item["Id"].as_str().unwrap_or_default().to_string();
                if !rows.contains_key(&id) {
                    rows.insert(id.clone(), row(item, shelf, source));
                    seen.insert(id, item["UserData"].clone());
                }
            }
            start += items.len();
            if items.is_empty() || start >= page["TotalRecordCount"].as_u64().unwrap_or(0) as usize {
                break;
            }
        }
    }
    if rows.is_empty() {
        return Ok(false); // the server is still starting, or has nothing: neither is a reason to empty this library
    }
    drop_empty_shows(&mut rows);
    store(db, &rows, &seen, source).map_err(|e| e.to_string())
}

/// a server also lists episodes that nobody has, going by the catalogue
fn has_file(item: &Value) -> bool {
    item["LocationType"] != "Virtual"
}

/// a folder that was left behind without a video in it is a show for the server, but there is nothing to watch
fn drop_empty_shows(rows: &mut HashMap<String, Value>) {
    let filled: HashSet<String> = rows
        .values()
        .filter(|row| row["type"] == "Episode")
        .filter_map(|row| row["series_id"].as_str().map(str::to_string))
        .collect();
    rows.retain(|id, row| row["type"] != "Series" || filled.contains(id));
}

fn store(
    db: &Connection,
    rows: &HashMap<String, Value>,
    seen: &HashMap<String, Value>,
    source: &str,
) -> rusqlite::Result<bool> {
    let work = db.unchecked_transaction()?;
    let mut changed = false;
    let known: HashMap<String, (String, String, Option<String>)> = {
        let mut ask =
            work.prepare("SELECT id, source, data, path FROM items WHERE type IN ('Movie','Series','Episode')")?;
        let list = ask.query_map([], |r| {
            Ok((
                r.get(0)?,
                (r.get::<_, Option<String>>(1)?.unwrap_or_default(), r.get(2)?, r.get(3)?),
            ))
        })?;
        list.collect::<rusqlite::Result<_>>()?
    };
    let by_path: HashMap<String, &String> = rows
        .iter()
        .filter_map(|(id, row)| Some((row["path"].as_str()?.to_lowercase(), id)))
        .collect();
    for (id, (from, _, path)) in &known {
        let same = path.as_ref().and_then(|path| by_path.get(&path.to_lowercase()));
        if from == "local" {
            // the server knows this file now: its entry takes over, together with what was watched
            let Some(new) = same else { continue };
            work.execute(
                "INSERT INTO userdata (id, played, position, last_played, play_count, changed, dirty)
                 SELECT ?2, played, position, last_played, play_count, changed, 1 FROM userdata WHERE id = ?1
                 ON CONFLICT(id) DO NOTHING",
                params![id, new],
            )?;
        } else if rows.contains_key(id) || (from == NAS) != (source == NAS) {
            continue;
        }
        work.execute("DELETE FROM items WHERE id = ?1", [id])?;
        changed = true;
    }
    for (id, row) in rows {
        let data = row.to_string();
        if known.get(id).is_none_or(|(_, old, _)| *old != data) {
            work.execute(
                "INSERT OR REPLACE INTO items (id, type, source, series_id, season_id, path, data) VALUES (?1, ?2, ?6, \
                    ?3, NULL, ?4, ?5)",
                params![
                    id,
                    row["type"].as_str(),
                    row["series_id"].as_str(),
                    row["path"].as_str(),
                    data,
                    source
                ],
            )?;
            changed = true;
        }
        changed |= watched(&work, id, &seen[id])?;
    }
    changed |= join_shows(&work)?;
    work.execute(crate::fill::EMPTY_SHOWS, [])?;
    work.commit()?;
    Ok(changed)
}

/// new episodes the server hasn't seen yet go under its show when they lie in the same folder
fn join_shows(db: &Connection) -> rusqlite::Result<bool> {
    let folder = |path: &str| {
        crate::scan::title_folder(std::path::Path::new(path))
            .display()
            .to_string()
            .to_lowercase()
    };
    let mut ask = db.prepare(
        "SELECT id, source, series_id, path, json_extract(data, '$.series_name') FROM items WHERE \
        type = 'Episode' AND path IS NOT NULL",
    )?;
    let rows = ask.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?;
    let episodes: Vec<(String, String, Option<String>, String, Option<String>)> =
        rows.collect::<rusqlite::Result<_>>()?;
    let shows: HashMap<String, (&Option<String>, &Option<String>)> = episodes
        .iter()
        .filter(|e| e.1 == "jellyfin")
        .map(|e| (folder(&e.3), (&e.2, &e.4)))
        .collect();
    let mut changed = false;
    for (id, source, series, path, _) in &episodes {
        if source == "local"
            && let Some((show, name)) = shows.get(&folder(path))
            && *show != series
        {
            db.execute(
                "UPDATE items SET series_id = ?2, data = json_set(data, '$.series_id', ?2, '$.series_name', ?3) WHERE \
                    id = ?1",
                params![id, show, name],
            )?;
            changed = true;
        }
    }
    Ok(changed)
}

/// the newer side wins: something watched here that the server doesn't know yet stays, unless it saw a later play
fn watched(db: &Connection, id: &str, theirs: &Value) -> rusqlite::Result<bool> {
    let played = theirs["Played"].as_bool().unwrap_or(false) as i64;
    let position = theirs["PlaybackPositionTicks"].as_f64().unwrap_or(0.0) / TICKS;
    let last = theirs["LastPlayedDate"].as_str().and_then(seconds).unwrap_or(0.0);
    let count = theirs["PlayCount"].as_i64().unwrap_or(0);
    let changed = db.execute(
        "INSERT INTO userdata (id, played, position, last_played, play_count, changed, dirty) VALUES (?1, ?2, ?3, ?4, \
            ?5, 0, 0)
         ON CONFLICT(id) DO UPDATE SET played = ?2, position = ?3, last_played = ?4, play_count = ?5, dirty = 0
         WHERE (dirty = 0 OR ?4 > changed + 1)
           AND (played != ?2 OR abs(position - ?3) > 0.5 OR abs(last_played - ?4) > 0.5 OR play_count != ?5)",
        params![id, played, position, last, count],
    )?;
    Ok(changed > 0)
}

/// sends what was watched here to the server
pub fn push(db: &Connection, server: &Server, user: &str, source: &str) -> Result<usize, String> {
    let list: Vec<(String, i64, f64, f64, i64, f64)> = {
        let mut ask = db
            .prepare(
                "SELECT u.id, u.played, u.position, u.last_played, u.play_count, u.changed FROM userdata u
                 JOIN items i ON i.id = u.id WHERE u.dirty = 1 AND i.source = ?1",
            )
            .map_err(|e| e.to_string())?;
        let rows = ask
            .query_map([source], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))
            })
            .map_err(|e| e.to_string())?;
        rows.filter_map(Result::ok).collect()
    };
    for (id, played, position, last, count, changed) in &list {
        let mut body =
            json!({"Played": *played != 0, "PlaybackPositionTicks": (position * TICKS) as i64, "PlayCount": count});
        if *last > 0.0 {
            body["LastPlayedDate"] = date(*last).into();
        }
        server.call(
            "POST",
            &format!("/UserItems/{id}/UserData?userId={user}"),
            Some(&body.to_string()),
        )?;
        // not when it changed again meanwhile
        db.execute(
            "UPDATE userdata SET dirty = 0 WHERE id = ?1 AND changed = ?2",
            params![id, changed],
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(list.len())
}

/// where the credits of an episode are, when the server has worked that out
pub fn segments(db: &Connection, server: &Server, id: &str) -> Result<String, String> {
    let answer: Value =
        serde_json::from_slice(&server.get(&format!("/MediaSegments/{id}"))?).map_err(|e| e.to_string())?;
    let list: Vec<Value> = answer["Items"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|one| {
            let at = |key: &str| one[key].as_f64().unwrap_or(0.0) / TICKS;
            json!({"type": one["Type"], "start": at("StartTicks"), "end": at("EndTicks")})
        })
        .collect();
    let data = Value::from(list).to_string();
    db.execute(
        "INSERT OR REPLACE INTO segments (id, data, fetched) VALUES (?1, ?2, ?3)",
        params![id, data, now()],
    )
    .map_err(|e| e.to_string())?;
    Ok(data)
}

/// a server with one folder for all shows doesn't say which are anime, but their tags or japanese names do
fn is_anime(item: &Value) -> bool {
    let has = |list: &str, name: &str| {
        let list = item[list].as_array().into_iter().flatten();
        list.filter_map(Value::as_str).any(|one| one.eq_ignore_ascii_case(name))
    };
    let japanese = |letter: char| matches!(letter, '\u{3040}'..='\u{30ff}' | '\u{4e00}'..='\u{9fff}');
    let name = item["OriginalTitle"].as_str().unwrap_or_default();
    has("Tags", "anime") || has("Genres", "Anime") || has("Genres", "Animation") && name.contains(japanese)
}

fn row(item: &Value, shelf: &str, source: &str) -> Value {
    let id = item["Id"].as_str().unwrap_or_default();
    let kind = item["Type"].as_str().unwrap_or_default();
    let shelf = if kind != "Episode" && is_anime(item) {
        "anime"
    } else if shelf == "mixed" {
        if kind == "Movie" { "movies" } else { "shows" }
    } else {
        shelf
    };
    let from = if source == NAS { NAS } else { "img" };
    let picture =
        |id: &str, kind: &str, size: &str| Value::from(format!("/{from}/Items/{id}/Images/{kind}?{size}&quality=90"));
    let (small, large) = ("maxWidth=960", "maxWidth=1920");
    let has = |tag: &str| item["ImageTags"][tag].is_string();
    let poster = if has("Primary") {
        picture(id, "Primary", small)
    } else {
        Value::Null
    };
    let filled = |list: &Value| list.as_array().is_some_and(|tags| !tags.is_empty());
    let backdrop = if filled(&item["BackdropImageTags"]) {
        picture(id, "Backdrop", large)
    } else if filled(&item["ParentBackdropImageTags"]) {
        picture(
            item["ParentBackdropItemId"]
                .as_str()
                .or(item["SeriesId"].as_str())
                .unwrap_or_default(),
            "Backdrop",
            large,
        )
    } else {
        Value::Null
    };
    let thumb = match kind {
        "Episode" if has("Primary") => poster.clone(),
        "Movie" | "Series" if has("Thumb") => picture(id, "Thumb", small),
        _ => backdrop.clone(),
    };
    let given = item["Name"].as_str().unwrap_or_default();
    let name = if kind == "Episode" {
        given.to_string()
    } else {
        clean_name(given)
    };
    // the server sorts by the name it gave, which may begin with who shared the title
    let sorted = if name == given {
        item["SortName"].as_str().unwrap_or(given).to_string()
    } else {
        sort_name(&name)
    };
    json!({
        "id": id, "type": kind, "source": source, "library": shelf, "name": name,
        "sort_name": sorted, "series_id": item["SeriesId"],
        "series_name": item["SeriesName"].as_str().map(clean_name),
        "season_no": item["ParentIndexNumber"], "episode_no": item["IndexNumber"], "year": item["ProductionYear"],
        "overview": item["Overview"].as_str().unwrap_or_default(), "genres": item["Genres"],
        "rating": item["CommunityRating"],
        // a place on the nas means nothing here
        "age": item["OfficialRating"], "runtime": item["RunTimeTicks"].as_f64().unwrap_or(0.0) / TICKS,
        "path": if source == NAS { &Value::Null } else { &item["Path"] },

        "provider": item["ProviderIds"], "added": item["DateCreated"].as_str().and_then(seconds).unwrap_or(0.0),
        "poster": poster, "backdrop": backdrop, "thumb": thumb,
    })
}

/// "2024-05-01T12:30:00.0000000Z" -> seconds since 1970
fn seconds(date: &str) -> Option<f64> {
    let number = |from: usize, to: usize| date.get(from..to)?.parse::<i64>().ok();
    let (year, month, day) = (number(0, 4)?, number(5, 7)?, number(8, 10)?);
    let (hour, minute, second) = (
        number(11, 13).unwrap_or(0),
        number(14, 16).unwrap_or(0),
        number(17, 19).unwrap_or(0),
    );
    // days from the civil calendar, counting years from march so leap days come last
    let (y, m) = if month > 2 {
        (year, month - 3)
    } else {
        (year - 1, month + 9)
    };
    let days = 365 * y + y / 4 - y / 100 + y / 400 + (153 * m + 2) / 5 + day - 1 - 719_468;
    Some((days * 86_400 + hour * 3600 + minute * 60 + second) as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_servers_leave_each_other_alone() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(crate::library::TABLES).unwrap();
        let film = |id: &str, source: &str| {
            let item = json!({"Id": id, "Type": "Movie", "Name": id, "Path": format!("/data/{id}.mkv"),
                "ImageTags": {"Primary": "x"}});
            (
                HashMap::from([(id.to_string(), row(&item, "movies", source))]),
                HashMap::from([(id.to_string(), json!({"Played": true}))]),
            )
        };
        let there = || {
            let mut ask = db.prepare("SELECT id, source, path FROM items ORDER BY id").unwrap();
            let rows = ask.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
            rows.collect::<rusqlite::Result<Vec<(String, String, Option<String>)>>>()
                .unwrap()
        };
        for (id, source) in [("a", HERE), ("b", NAS), ("c", NAS)] {
            let (rows, seen) = film(id, source);
            assert!(store(&db, &rows, &seen, source).unwrap());
        }
        // the nas has another film now, and the one from this pc stays
        assert_eq!(
            there(),
            [
                ("a".into(), HERE.into(), Some("/data/a.mkv".into())),
                ("c".into(), NAS.into(), None)
            ]
        );
        assert!(
            film("c", NAS).0["c"]["poster"]
                .as_str()
                .unwrap()
                .starts_with("/nas/Items/c/")
        );
    }

    #[test]
    fn a_show_without_a_video_is_not_there() {
        let mut rows = HashMap::new();
        for item in [
            json!({"Id": "film", "Type": "Movie", "Name": "Heat"}),
            json!({"Id": "left", "Type": "Series", "Name": "[Group] Left Behind [1080p]"}),
            json!({"Id": "l1", "Type": "Episode", "SeriesId": "left", "LocationType": "Virtual"}),
            json!({"Id": "good", "Type": "Series", "Name": "[Group] Good Show (S01) [1080p]", "SortName": "[group]"}),
            json!({"Id": "g1", "Type": "Episode", "SeriesId": "good", "SeriesName": "[Group] Good Show (S01) [1080p]",
                "LocationType": "FileSystem"}),
        ]
        .iter()
        .filter(|item| has_file(item))
        {
            rows.insert(item["Id"].as_str().unwrap().to_string(), row(item, "shows", NAS));
        }
        drop_empty_shows(&mut rows);
        let mut ids: Vec<&str> = rows.keys().map(String::as_str).collect();
        ids.sort();
        assert_eq!(ids, ["film", "g1", "good"]);
        // called like its folder by the server, and by its title here
        assert_eq!(
            (&rows["good"]["name"], &rows["good"]["sort_name"]),
            (&json!("Good Show"), &json!("good show"))
        );
        assert_eq!(rows["g1"]["series_name"], "Good Show");
    }

    #[test]
    fn anime_is_known_in_a_folder_with_other_shows() {
        let shelf = |item: Value| row(&item, "shows", NAS)["library"].as_str().unwrap().to_string();
        let show = |genre: &str, name: &str, tag: &str| {
            shelf(json!({"Id": "a", "Type": "Series", "Genres": [genre], "OriginalTitle": name, "Tags": [tag]}))
        };
        assert_eq!(
            show("Animation", "\u{9032}\u{6483}\u{306e}\u{5de8}\u{4eba}", "gore"),
            "anime"
        );
        assert_eq!(show("Animation", "Cyberpunk: Edgerunners", "anime"), "anime");
        // drawn, but made in english
        assert_eq!(show("Animation", "INVINCIBLE", "adult animation"), "shows");
        assert_eq!(show("Drama", "\u{6df1}\u{591c}\u{98df}\u{5802}", "cooking"), "shows");
    }

    #[test]
    fn dates_both_ways() {
        assert_eq!(seconds("1970-01-01T00:00:00Z"), Some(0.0));
        assert_eq!(seconds("2024-02-29T12:30:05.1234567Z"), Some(1_709_209_805.0));
        for moment in [0.0, 951_782_400.0, 1_709_209_805.0, 1_798_761_599.0] {
            assert_eq!(seconds(&date(moment)), Some(moment));
        }
    }
}
