//! titles that aren't in the library: what is popular, what fits the person's taste, and what a search finds beyond it.
//! it needs none of the download programs. only a search text or the names of genres are sent
use crate::app::{Note, Post};
use crate::http;
use crate::library::{Item, Kind, now};
use crate::scores;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

const SITE: &str = "https://v3-cinemeta.strem.io";
/// how long a list of suggestions stays good
const FRESH: f64 = 86_400.0;
/// a person is still typing until they paused this long
const TYPING: Duration = Duration::from_millis(350);
/// enough for a home page; a list holds fifty
const FROM_EACH: usize = 30;
/// how many titles the site sends at once
const PAGE: usize = 50;

pub enum Ask {
    /// suggestions, with the genres this person likes best
    Suggest(Vec<String>),
    Search(String),
    /// the next titles for somebody who scrolls on: which step this is, and the genres they like best
    More(usize, Vec<String>),
    /// everything about one title
    About(String, Kind),
    /// every episode there is of this show, which may be on this pc
    Episodes(Item),
}

pub fn start(home: PathBuf, post: Post) -> Sender<Ask> {
    let (sender, asks) = channel();
    std::thread::spawn(move || work(&home.join("discover.json"), &asks, &post));
    sender
}

fn work(file: &PathBuf, asks: &Receiver<Ask>, post: &Post) {
    let mut next = None;
    while let Some(ask) = next.take().or_else(|| asks.recv().ok()) {
        match ask {
            Ask::Suggest(genres) => suggest(file, &genres, post),
            Ask::More(step, genres) => post.send(Note::More(more(step, &genres))),
            Ask::Search(text) => {
                // only the last of what was typed is worth asking for
                match asks.recv_timeout(TYPING) {
                    Ok(newer) => next = Some(newer),
                    Err(_) => post.send(Note::Found(text.clone(), search(&text))),
                }
            }
            Ask::About(id, kind) => {
                if let Some(item) = about(&id, kind) {
                    post.send(Note::About(Box::new(item)));
                }
            }
            Ask::Episodes(show) => {
                if let Some(guide) = guide(show) {
                    post.send(Note::Guide(Box::new(guide)));
                }
            }
        }
    }
}

/// what there is of a show, whether or not it is on this pc
pub struct Guide {
    /// its id in the library
    pub of: String,
    /// the show as the catalogue knows it, which is how it is asked for
    pub show: Item,
    pub episodes: Vec<Value>,
}

fn guide(show: Item) -> Option<Guide> {
    let of = show.id.clone();
    // one on this pc was named after its folder, so the catalogue's own entry has to be found first
    let show = if show.missing {
        show
    } else {
        search(&show.name)?.into_iter().find(|other| show.is_same(other))?
    };
    let episodes = episodes(&show.id)?;
    // a search leaves out where it is from and how long it is, which decide whether it is got as anime and how large it
    // gets
    let show = about(&show.id, show.kind).unwrap_or(show);
    Some(Guide { of, show, episodes })
}

/// what critics and fans think of it
pub fn scores(title: &Item) -> Vec<String> {
    let number = match title.imdb.as_str() {
        // one that was only named after its folder has to be found in the catalogue first
        "" => search(&title.name)
            .and_then(|list| list.into_iter().find(|other| title.is_same(other)))
            .map(|other| other.imdb)
            .unwrap_or_default(),
        number => number.to_string(),
    };
    // a search doesn't say what kind of film or show it is
    let whole = if title.genres.is_empty() && !number.is_empty() {
        about(&number, title.kind)
    } else {
        None
    };
    let title = whole.as_ref().unwrap_or(title);
    scores::of(
        &number,
        title.kind,
        title.anime
            || title
                .genres
                .iter()
                .any(|genre| genre == "Animation" || genre == "Anime"),
    )
}

/// everything about one title. None: it can't be looked up now, or there is no such title
pub fn about(id: &str, kind: Kind) -> Option<Item> {
    let answer = ask_site(&format!("/meta/{}/{}.json", word(kind), http::escape(id))).ok()?;
    let mut item = item(&answer["meta"])?;
    let mut seasons: Vec<i64> = answer["meta"]["videos"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v["season"].as_i64())
        .filter(|s| *s > 0)
        .collect();
    seasons.sort_unstable();
    seasons.dedup();
    item.seasons = seasons.len() as i64;
    Some(item)
}

/// the names its trailers have on youtube, the best known first
pub fn trailers(id: &str, kind: Kind) -> Result<Vec<String>, String> {
    let answer = ask_site(&format!("/meta/{}/{}.json", word(kind), http::escape(id)))?;
    let names = answer["meta"]["trailers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|one| one["source"].as_str());
    // they end up in an address
    let proper = |name: &&str| {
        name.len() == 11
            && name
                .bytes()
                .all(|one| one.is_ascii_alphanumeric() || b"-_".contains(&one))
    };
    Ok(names.filter(proper).map(str::to_string).collect())
}

/// every episode of a show, with what it is about. None: it can't be looked up now
pub fn episodes(id: &str) -> Option<Vec<Value>> {
    let answer = ask_site(&format!("/meta/series/{}.json", http::escape(id))).ok()?;
    let lengths = lengths(&answer["meta"]["tvdb_id"]);
    let mut list: Vec<Value> = answer["meta"]["videos"]
        .as_array()?
        .iter()
        .filter_map(|one| {
            let (season, number) = (
                one["season"].as_i64()?,
                one["episode"].as_i64().or(one["number"].as_i64())?,
            );
            let text = |a: &str, b: &str| one[a].as_str().or(one[b].as_str()).unwrap_or_default().to_string();
            (season > 0 && number > 0).then(|| {
                json!({"season": season, "episode": number, "name": text("name", "title"), "overview": text("overview",
                    "description"), "at": text("released", "firstAired"), "art": text("thumbnail", ""),
                       "long": lengths.get(&(season, number)).copied().unwrap_or(0.0)})
            })
        })
        .collect();
    list.sort_by_key(|one| (one["season"].as_i64(), one["episode"].as_i64()));
    Some(list)
}

/// how many seconds each episode of a show lasts, by season and number. the catalogue only has one length for all of
/// them, but a finale can be twice as long. it is the list sonarr goes by. empty when it can't be told
fn lengths(tvdb: &Value) -> HashMap<(i64, i64), f64> {
    let Some(number) = tvdb.as_i64().or_else(|| tvdb.as_str()?.parse().ok()) else {
        return HashMap::new();
    };
    let answer = http::fetch(&format!("https://skyhook.sonarr.tv/v1/tvdb/shows/en/{number}")).unwrap_or_default();
    lengths_in(&serde_json::from_slice(&answer).unwrap_or_default())
}

fn lengths_in(show: &Value) -> HashMap<(i64, i64), f64> {
    let episodes = show["episodes"].as_array().into_iter().flatten();
    episodes
        .filter_map(|one| {
            Some((
                (one["seasonNumber"].as_i64()?, one["episodeNumber"].as_i64()?),
                one["runtime"].as_f64()? * 60.0,
            ))
        })
        .collect()
}

fn ask_site(path: &str) -> Result<Value, String> {
    serde_json::from_slice(&http::Server::public(SITE).get(path)?).map_err(|e| e.to_string())
}

/// a show's number at tvdb, which is what sonarr goes by
pub fn tvdb(id: &str) -> Result<i64, String> {
    let show = ask_site(&format!("/meta/series/{}.json", http::escape(id)))?;
    show["meta"]["tvdb_id"]
        .as_i64()
        .ok_or("its tvdb number is not known".into())
}

fn word(kind: Kind) -> &'static str {
    if kind == Kind::Movie { "movie" } else { "series" }
}

/// the last list at once, a newer one when that is old
fn suggest(file: &PathBuf, genres: &[String], post: &Post) {
    let kept: Value = std::fs::read(file)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let items = |list: &Value| {
        list.as_array()
            .into_iter()
            .flatten()
            .filter_map(item)
            .collect::<Vec<_>>()
    };
    let old = items(&kept["titles"]);
    let fresh = now() - kept["at"].as_f64().unwrap_or(0.0) < FRESH && !old.is_empty();
    if !old.is_empty() {
        post.send(Note::Suggestions(old));
    }
    if fresh {
        return;
    }
    let mut titles: Vec<Value> = Vec::new();
    for genre in genres
        .iter()
        .map(|genre| format!("/genre={}", http::escape(genre)))
        .chain([String::new()])
    {
        for kind in ["movie", "series"] {
            let Ok(answer) = ask_site(&format!("/catalog/{kind}/top{genre}.json")) else {
                continue;
            };
            for title in answer["metas"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|title| released(title))
                .take(FROM_EACH)
            {
                if !titles.iter().any(|known| known["id"] == title["id"]) {
                    titles.push(kept_facts(title));
                }
            }
        }
    }
    if titles.is_empty() {
        return; // offline: the old list has to do
    }
    let list = Value::from(titles);
    let _ = std::fs::write(file, json!({"at": now(), "titles": list}).to_string());
    post.send(Note::Suggestions(items(&list)));
}

/// one step takes the next films and shows of one genre, so a page that goes on stays varied: first every genre's best,
/// then what comes after those. None: the site can't be reached now
pub fn more(step: usize, genres: &[String]) -> Option<Vec<Item>> {
    let (genre, skip) = place(step, genres);
    let path = |kind: &str| format!("/catalog/{kind}/top/{genre}skip={skip}.json");
    let (films, shows) = std::thread::scope(|scope| {
        let shows = scope.spawn(|| ask_site(&path("series")));
        (ask_site(&path("movie")), shows.join().unwrap_or(Err(String::new())))
    });
    if films.is_err() && shows.is_err() {
        return None;
    }
    let lists = [films.unwrap_or_default(), shows.unwrap_or_default()];
    Some(
        lists
            .iter()
            .flat_map(|list| list["metas"].as_array().into_iter().flatten())
            .filter(|title| released(title))
            .filter_map(item)
            .collect(),
    )
}

/// the genre of a step and how many of its titles came before; after the genres comes everything together
fn place(step: usize, genres: &[String]) -> (String, usize) {
    let round = step / (genres.len() + 1);
    let genre = genres
        .get(step % (genres.len() + 1))
        .map(|genre| format!("genre={}&", http::escape(genre)))
        .unwrap_or_default();
    (genre, round * PAGE)
}

/// None: the site can't be reached, which is not the same as finding nothing
pub fn search(text: &str) -> Option<Vec<Item>> {
    let ask = |kind: &str| -> Option<Vec<Item>> {
        let answer = ask_site(&format!("/catalog/{kind}/top/search={}.json", http::escape(text))).ok()?;
        Some(
            answer["metas"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(item)
                .collect(),
        )
    };
    let (films, shows) = std::thread::scope(|scope| {
        let shows = scope.spawn(|| ask("series"));
        (ask("movie"), shows.join().unwrap_or_default())
    });
    if films.is_none() && shows.is_none() {
        return None;
    }
    // the two lists take turns, because each is sorted by how well it fits
    let mut mixed = Vec::new();
    let (mut films, mut shows) = (
        films.unwrap_or_default().into_iter(),
        shows.unwrap_or_default().into_iter(),
    );
    loop {
        let pair = (films.next(), shows.next());
        if pair.0.is_none() && pair.1.is_none() {
            return Some(mixed);
        }
        mixed.extend(pair.0);
        mixed.extend(pair.1);
    }
}

/// something announced for next year can't be watched
fn released(title: &Value) -> bool {
    let today = crate::library::date(now());
    title["released"].as_str().is_some_and(|date| date < today.as_str())
}

/// the catalogue sends every episode along, which nobody needs here
fn kept_facts(title: &Value) -> Value {
    let keep = [
        "id",
        "type",
        "name",
        "releaseInfo",
        "description",
        "genres",
        "imdbRating",
        "runtime",
        "poster",
        "background",
        "country",
    ];
    keep.iter()
        .map(|key| (key.to_string(), title[*key].clone()))
        .collect::<serde_json::Map<_, _>>()
        .into()
}

fn item(title: &Value) -> Option<Item> {
    let text = |key: &str| title[key].as_str().unwrap_or_default().to_string();
    let kind = match title["type"].as_str()? {
        "movie" => Kind::Movie,
        "series" => Kind::Series,
        _ => return None,
    };
    let genres: Vec<String> = title["genres"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|g| g.as_str().map(str::to_string))
        .collect();
    let minutes: f64 = text("runtime")
        .split_whitespace()
        .next()
        .and_then(|n| n.parse().ok())
        .unwrap_or(0.0);
    let name = text("name");
    let picture = if text("background").is_empty() {
        text("poster")
    } else {
        text("background")
    };
    (!name.is_empty() && title["id"].as_str()?.starts_with("tt")).then(|| Item {
        id: text("id"),
        imdb: text("id"),
        kind,
        missing: true,
        anime: kind == Kind::Series && genres.iter().any(|g| g == "Animation") && text("country").contains("Japan"),
        sort_name: name.to_lowercase(),
        name,
        year: text("releaseInfo")
            .get(..4)
            .and_then(|year| year.parse().ok())
            .unwrap_or(0),
        overview: text("description"),
        genres,
        rating: text("imdbRating").parse().unwrap_or(0.0),
        runtime: if kind == Kind::Movie { minutes * 60.0 } else { 0.0 },
        each: if kind == Kind::Series { minutes * 60.0 } else { 0.0 },
        art: picture.clone(),
        wide_art: picture,
        ..Item::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_finale_is_known() {
        let show = json!({"episodes": [{"seasonNumber": 4, "episodeNumber": 8, "runtime": 87}, {"seasonNumber": 4,
            "episodeNumber": 9, "runtime": 142}, {"seasonNumber": 5, "episodeNumber": 1}]});
        assert_eq!(lengths_in(&show), HashMap::from([((4, 8), 5220.0), ((4, 9), 8520.0)]));
        assert!(lengths_in(&Value::Null).is_empty());
    }

    #[test]
    #[ignore = "asks the internet"]
    fn finds_the_length_of_every_episode() {
        let episodes = episodes("tt4574334").unwrap();
        let of = |season: i64, number: i64| {
            episodes
                .iter()
                .find(|one| one["season"] == season && one["episode"] == number)
                .unwrap()["long"]
                .as_f64()
                .unwrap()
        };
        assert!(of(4, 9) > 1.5 * of(4, 3), "{} and {}", of(4, 9), of(4, 3));
    }

    #[test]
    fn every_genre_has_its_turn_before_going_deeper() {
        let genres = ["Drama".to_string(), "Sci-Fi".to_string()];
        let steps: Vec<_> = (0..4).map(|step| place(step, &genres)).collect();
        assert_eq!(
            steps,
            [
                ("genre=Drama&".into(), 0),
                ("genre=Sci-Fi&".into(), 0),
                (String::new(), 0),
                ("genre=Drama&".into(), 50)
            ]
        );
    }

    #[test]
    fn reads_a_catalogue_entry() {
        let one = item(&json!({"id": "tt1", "type": "series", "name": "Black Clover",
            "releaseInfo": "2017\u{2013}2026", "imdbRating": "8.2",
                               "genres": ["Animation"], "country": "Japan", "runtime": "25 min"}))
        .unwrap();
        assert_eq!(
            (one.year, one.rating, one.anime, one.missing, one.runtime),
            (2017, 8.2, true, true, 0.0)
        );
        assert!(item(&json!({"id": "x", "type": "channel", "name": "News"})).is_none());
        assert!(!released(&json!({"released": null})) && !released(&json!({"released": "2999-01-01T00:00:00Z"})));
    }
}
