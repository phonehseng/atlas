//! what critics and anime fans think of a title, beside the stars it has already. rotten tomatoes comes from the free
//! list radarr's makers keep, which only has films; myanimelist is asked itself. only the title's public number is sent
use crate::http;
use crate::library::{Kind, now};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Mutex;

/// scores hardly move, so one answer is good for a day
const FRESH: f64 = 86_400.0;
/// enough for a long evening of looking around
const MOST: usize = 500;

static KNOWN: Mutex<Option<HashMap<String, (f64, Vec<String>)>>> = Mutex::new(None);

/// ready to be shown, like "Rotten Tomatoes 86%". `drawn`: it may be an anime
pub fn of(id: &str, kind: Kind, drawn: bool) -> Vec<String> {
    // it ends up in an address
    if !id
        .strip_prefix("tt")
        .is_some_and(|rest| !rest.is_empty() && rest.len() < 12 && rest.bytes().all(|b| b.is_ascii_digit()))
    {
        return Vec::new();
    }
    if let Some((_, words)) = KNOWN
        .lock()
        .unwrap()
        .get_or_insert_default()
        .get(id)
        .filter(|(at, _)| now() - at < FRESH)
    {
        return words.clone();
    }
    let (critics, fans) = std::thread::scope(|scope| {
        let critics = scope.spawn(|| if kind == Kind::Movie { critics(id) } else { Ok(None) });
        let fans = if drawn { fans(id) } else { Ok(None) };
        (critics.join().unwrap_or(Ok(None)), fans)
    });
    let complete = critics.is_ok() && fans.is_ok();
    let words: Vec<String> = [critics, fans]
        .into_iter()
        .filter_map(|one| one.ok().flatten())
        .collect();
    // a site that was silent is asked again the next time
    if complete {
        let mut known = KNOWN.lock().unwrap();
        let known = known.get_or_insert_default();
        if known.len() >= MOST {
            known.clear();
        }
        known.insert(id.into(), (now(), words.clone()));
    }
    words
}

fn read(url: &str) -> Result<Value, String> {
    serde_json::from_slice(&http::fetch(url)?).map_err(|why| why.to_string())
}

fn critics(id: &str) -> Result<Option<String>, String> {
    Ok(tomatoes(&read(&format!(
        "https://api.radarr.video/v1/movie/imdb/{id}"
    ))?))
}

fn tomatoes(films: &Value) -> Option<String> {
    let score = films[0]["MovieRatings"]["RottenTomatoes"]["Value"]
        .as_f64()
        .filter(|score| (1.0..=100.0).contains(score))?;
    Some(format!("Rotten Tomatoes {score:.0}%"))
}

fn fans(id: &str) -> Result<Option<String>, String> {
    let names = read(&format!("https://api.ani.zip/mappings?imdb_id={id}"))?;
    let Some(number) = names["mappings"]["mal_id"].as_i64() else {
        return Ok(None);
    };
    let card = http::fetch(&format!(
        "https://myanimelist.net/includes/ajax.inc.php?t=64&id={number}"
    ))?;
    Ok(score(&String::from_utf8_lossy(&card)))
}

/// the small card the site shows when the mouse is over a name: `<span class="dark_text">Score:</span> 8.58 <small>...`
fn score(card: &str) -> Option<String> {
    let after = card.split_once("Score:")?.1;
    let number = after
        .split(|c: char| !c.is_ascii_digit() && c != '.')
        .find(|word| word.contains('.') && word.len() > 1)?;
    let score: f64 = number.parse().ok().filter(|score| (0.1..=10.0).contains(score))?;
    Some(format!("MyAnimeList {score:.1}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn scores_are_read() {
        assert_eq!(
            tomatoes(&json!([{"MovieRatings": {"RottenTomatoes": {"Value": 86}}}])).as_deref(),
            Some("Rotten Tomatoes 86%")
        );
        assert_eq!(
            tomatoes(&json!([{"MovieRatings": {"RottenTomatoes": {"Value": 0}}}])),
            None
        );
        assert_eq!(tomatoes(&json!([])), None);
        assert_eq!(
            score("<span class=\"dark_text\">Score:</span> 8.58 <small>(scored by 3,138,438 users)</small>").as_deref(),
            Some("MyAnimeList 8.6")
        );
        assert_eq!(score("<span>Score:</span> N/A <small>"), None);
        assert_eq!(score("nothing"), None);
    }

    #[test]
    fn only_a_real_number_is_sent() {
        assert!(
            of("tt1/../x", Kind::Movie, false).is_empty()
                && of("", Kind::Movie, true).is_empty()
                && of("tt", Kind::Movie, true).is_empty()
        );
    }

    #[test]
    #[ignore = "asks the real sites"]
    fn the_real_sites() {
        println!(
            "{:?} {:?} {:?}",
            of("tt1375666", Kind::Movie, false),
            of("tt0245429", Kind::Movie, true),
            of("tt2560140", Kind::Series, true)
        );
    }
}
