//! descriptions and pictures for films and shows, from two free databases that need no account: tvmaze.com for shows
//! (cc by-sa) and stremio's cinemeta for films. only a title, a year and public ids are ever sent
use crate::http;
use serde_json::Value;
use std::collections::HashMap;

#[derive(Clone, Debug, Default)]
pub struct About {
    pub name: String,
    pub year: i64,
    pub overview: String,
    pub genres: Vec<String>,
    pub rating: f64,
    pub runtime: f64,
    pub poster: String,
    pub backdrop: String,
}

#[derive(Clone, Debug, Default)]
pub struct Show {
    pub about: About,
    /// by season and number
    pub episodes: HashMap<(i64, i64), About>,
}

impl Show {
    /// databases number episodes differently, so the name counts first and the number only when no name fits
    pub fn episode(&self, name: &str, place: (i64, i64)) -> Option<&About> {
        let wanted = simple(name);
        let named = self
            .episodes
            .values()
            .find(|one| !wanted.is_empty() && simple(&one.name) == wanted);
        named.or_else(|| self.episodes.get(&place))
    }
}

/// Err: the internet can't be reached, so ask again later. Ok(None): nobody knows this title
type Answer<T> = Result<Option<T>, String>;

fn ask(site: &str, path: &str) -> Answer<Value> {
    match http::Server::public(site).get(path) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes).ok()),
        Err(error) if error.contains("404") => Ok(None),
        Err(error) => Err(error),
    }
}

const SHOWS: &str = "https://api.tvmaze.com";
const FILMS: &str = "https://v3-cinemeta.strem.io";

pub fn show(title: &str, year: i64, tvdb: &str) -> Answer<Show> {
    let mut found = if tvdb.is_empty() {
        None
    } else {
        ask(SHOWS, &format!("/lookup/shows?thetvdb={tvdb}"))?
    };
    if found.is_none() {
        let list = ask(SHOWS, &format!("/search/shows?q={}", http::escape(title)))?.unwrap_or_default();
        let shows: Vec<&Value> = list.as_array().into_iter().flatten().map(|one| &one["show"]).collect();
        found = best(&shows, title, year, |show| {
            (text(&show["name"]), first_year(&show["premiered"]))
        })
        .cloned();
    }
    let Some(id) = found.and_then(|show| show["id"].as_i64()) else {
        return Ok(None);
    };
    let Some(show) = ask(SHOWS, &format!("/shows/{id}?embed[]=episodes&embed[]=images"))? else {
        return Ok(None);
    };
    let backdrop = show["_embedded"]["images"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|image| image["type"] == "background");
    let picture = |value: &Value| text(&value["image"]["original"]);
    let about = About {
        name: text(&show["name"]),
        year: first_year(&show["premiered"]),
        overview: plain(&text(&show["summary"])),
        genres: words(&show["genres"]),
        rating: show["rating"]["average"].as_f64().unwrap_or(0.0),
        poster: picture(&show),
        backdrop: backdrop
            .map(|image| text(&image["resolutions"]["original"]["url"]))
            .unwrap_or_default(),
        ..About::default()
    };
    let mut episodes = HashMap::new();
    for one in show["_embedded"]["episodes"].as_array().into_iter().flatten() {
        let (Some(season), Some(number)) = (one["season"].as_i64(), one["number"].as_i64()) else {
            continue;
        };
        let about = About {
            name: text(&one["name"]),
            overview: plain(&text(&one["summary"])),
            runtime: one["runtime"].as_f64().unwrap_or(0.0) * 60.0,
            poster: picture(one),
            ..About::default()
        };
        episodes.insert((season, number), about);
    }
    Ok(Some(Show { about, episodes }))
}

pub fn film(title: &str, year: i64, imdb: &str) -> Answer<About> {
    let mut id = imdb.to_string();
    if id.is_empty() {
        let list = ask(
            FILMS,
            &format!("/catalog/movie/top/search={}.json", http::escape(title)),
        )?
        .unwrap_or_default();
        let films: Vec<&Value> = list["metas"].as_array().into_iter().flatten().collect();
        let Some(film) = best(&films, title, year, |film| {
            (text(&film["name"]), first_year(&film["releaseInfo"]))
        }) else {
            return Ok(None);
        };
        id = text(&film["id"]);
    }
    let Some(answer) = ask(FILMS, &format!("/meta/movie/{}.json", http::escape(&id)))? else {
        return Ok(None);
    };
    let film = &answer["meta"];
    if film["name"].is_null() {
        return Ok(None);
    }
    let minutes: f64 = text(&film["runtime"])
        .split_whitespace()
        .next()
        .and_then(|n| n.parse().ok())
        .unwrap_or(0.0);
    Ok(Some(About {
        name: text(&film["name"]),
        year: first_year(&film["releaseInfo"]),
        overview: text(&film["description"]),
        genres: words(&film["genres"]),
        rating: text(&film["imdbRating"]).parse().unwrap_or(0.0),
        runtime: minutes * 60.0,
        poster: text(&film["poster"]).replace("/poster/small/", "/poster/medium/"),
        backdrop: text(&film["background"]),
    }))
}

/// the entry with the same name and year; without a match on the name a title stays unknown rather than wrong
fn best<'a>(list: &[&'a Value], title: &str, year: i64, facts: impl Fn(&Value) -> (String, i64)) -> Option<&'a Value> {
    let score = |one: &Value| {
        let (name, its_year) = facts(one);
        let same_name = simple(&name) == simple(title);
        let near = year > 0 && its_year > 0 && (its_year - year).abs() <= 1;
        match (same_name, near) {
            (true, true) => 3,
            (true, false) if year == 0 => 2,
            (false, true) if simple(&name).contains(&simple(title)) || simple(title).contains(&simple(&name)) => 1,
            _ => 0,
        }
    };
    if let Some(top) = list.iter().map(|one| score(one)).max().filter(|top| *top > 0) {
        return list.iter().find(|one| score(one) == top).copied();
    }
    // people shorten names ("frieren") and countries change them ("the philosopher's stone"), so the database's own
    // first answer counts when it starts the same way
    list.first().copied().filter(|one| {
        let (name, its_year) = facts(one);
        let (name, wanted) = (simple(&name), simple(title));
        let alike = name.chars().zip(wanted.chars()).take_while(|(a, b)| a == b).count();
        let whole = alike >= 4 && alike == name.chars().count().min(wanted.chars().count());
        if year == 0 {
            whole
        } else {
            its_year == year && alike >= 10
        }
    })
}

/// letters and digits only: file names can't hold every sign a title has
pub fn simple(name: &str) -> String {
    name.to_lowercase()
        .replace('&', "and")
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect()
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_string()
}

fn words(value: &Value) -> Vec<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .map(text)
        .map(|word| {
            if word == "Science-Fiction" {
                "Sci-Fi".into()
            } else {
                word
            }
        })
        .collect()
}

fn first_year(value: &Value) -> i64 {
    value.as_str().and_then(|date| date.get(..4)?.parse().ok()).unwrap_or(0)
}

/// tvmaze writes its descriptions as small pieces of a web page
fn plain(page: &str) -> String {
    let mut out = String::new();
    let mut inside = false;
    for c in page.chars() {
        match c {
            '<' => inside = true,
            '>' if inside => inside = false,
            _ if !inside => out.push(c),
            _ => {}
        }
    }
    for (sign, letter) in [
        ("&quot;", "\""),
        ("&#39;", "'"),
        ("&nbsp;", " "),
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&amp;", "&"),
    ] {
        out = out.replace(sign, letter);
    }
    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn picks_the_right_one_or_none() {
        let list = json!([{"n": "Fight Club: Members Only", "y": "2006"}, {"n": "Fight Club", "y": "2023"},
            {"n": "Fight Club", "y": "1999"}]);
        let list: Vec<&Value> = list.as_array().unwrap().iter().collect();
        let facts = |one: &Value| (text(&one["n"]), first_year(&one["y"]));
        assert_eq!(best(&list, "Fight Club", 1999, facts).unwrap()["y"], "1999");
        assert_eq!(best(&list, "Fight Club", 0, facts).unwrap()["y"], "2023");
        assert!(best(&list, "Holiday", 0, facts).is_none());
        let one = |name: &str, year: &str| json!({"n": name, "y": year});
        assert!(best(&[&one("Frieren: Beyond Journey's End", "2023")], "Frieren", 0, facts).is_some());
        assert!(best(&[&one("The Office", "2005")], "the office us", 0, facts).is_some());
        assert!(
            best(
                &[&one("Harry Potter and the Sorcerer's Stone", "2001")],
                "Harry Potter and the Philosopher's Stone",
                2001,
                facts
            )
            .is_some()
        );
        assert!(
            best(
                &[&one("Harry Potter and the Goblet of Fire", "2005")],
                "Harry Potter and the Philosopher's Stone",
                2001,
                facts
            )
            .is_none()
        );
        assert_eq!(
            simple("Percy Jackson & the Olympians: The Lightning Thief"),
            simple("Percy Jackson and the Olympians - The Lightning Thief")
        );
    }

    #[test]
    fn descriptions_lose_their_markup() {
        assert_eq!(plain("<p>Rick &amp; <b>Morty</b></p>"), "Rick & Morty");
    }
}
