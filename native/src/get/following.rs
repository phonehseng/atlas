//! how far a title is: still searched, downloading, or here
use super::asking::{arrived, picked};
use super::wanted::{Stage, Wanted, Why};
use super::{numbers, owner, read, search_time, word};
use crate::http::Server;
use crate::library::{Kind, now};
use serde_json::Value;
use std::collections::HashSet;

/// a download nobody shares doesn't keep the programs on forever
const STUCK: f64 = 1800.0;

/// is it the sites that are out of reach, rather than the title?
fn sites_silent(server: &Server) -> bool {
    let health = read(server, "/api/v3/health").unwrap_or_default();
    health.as_array().into_iter().flatten().any(|one| {
        one["type"] == "error"
            && one["source"]
                .as_str()
                .is_some_and(|source| source.starts_with("Indexer"))
    })
}

/// where a title is on its way into the library
pub(super) fn follow(server: &Server, wanted: &mut Wanted, queue: &[Value]) {
    let film = wanted.item.kind == Kind::Movie;
    let mine: Vec<&Value> = queue
        .iter()
        .filter(|record| record[owner(film)] == wanted.number)
        .collect();
    if !mine.is_empty() {
        let stage = progress(&mine);
        let share = |stage: &Stage| {
            if let Stage::Downloading(share, ..) = stage {
                *share
            } else {
                -1.0
            }
        };
        if share(&stage) != share(&wanted.stage) || stage == Stage::Adding {
            wanted.moved = now();
        }
        wanted.since = now();
        wanted.stage = stage;
        if now() - wanted.moved > STUCK {
            // out of the way, so the next search may take another copy
            for id in mine.iter().filter_map(|record| record["id"].as_i64()) {
                if let Err(why) = server.call(
                    "DELETE",
                    &format!("/api/v3/queue/{id}?removeFromClient=true&blocklist=true&skipRedownload=true"),
                    None,
                ) {
                    crate::log::write(&format!("a download that stands still stays: {why}"));
                }
            }
            wanted.wait(Why::NotShared);
        }
        return;
    }
    if !wanted.parts.is_empty() {
        let Ok(episodes) = picked(server, wanted.number, &wanted.parts) else {
            return;
        };
        if now() - wanted.since >= search_time() && still_searched(server, wanted, &episodes) {
            return;
        }
        let (any, every) = arrived(&episodes, &crate::library::date(now()));
        // some of a season may have come alone, and the rest of it is still looked for
        if every || any && now() - wanted.since >= search_time() {
            wanted.stage = Stage::Done;
        } else if now() - wanted.since >= search_time() {
            wanted.wait(if sites_silent(server) {
                Why::NoAnswer
            } else {
                Why::Nowhere
            });
        }
        return;
    }
    let Ok(known) = read(server, &format!("/api/v3/{}/{}", word(film), wanted.number)) else {
        return;
    };
    let here = known["hasFile"] == true || known["statistics"]["episodeFileCount"].as_i64().unwrap_or(0) > 0;
    // a show with some episodes may still be looking for the others
    let searching = now() - wanted.since < if here { 20.0 } else { search_time() };
    if !searching && !(film && here) {
        let episodes = if film {
            Value::Null
        } else {
            read(server, &format!("/api/v3/episode?seriesId={}", wanted.number)).unwrap_or_default()
        };
        let asked: Vec<Value> = episodes
            .as_array()
            .into_iter()
            .flatten()
            .filter(|one| one["monitored"] == true && one["hasFile"] != true)
            .cloned()
            .collect();
        if still_searched(server, wanted, &asked) {
            return;
        }
    }
    if here && (film || !searching) {
        wanted.stage = Stage::Done;
    } else if !searching {
        wanted.wait(if sites_silent(server) {
            Why::NoAnswer
        } else {
            Why::Nowhere
        });
    }
}

/// a long show takes hours, because its episodes are looked for one after the other. says how far that is
fn still_searched(server: &Server, wanted: &mut Wanted, episodes: &[Value]) -> bool {
    let film = wanted.item.kind == Kind::Movie;
    let ids: Vec<i64> = numbers(episodes.iter(), "id");
    let commands = read(server, "/api/v3/command").unwrap_or_default();
    if !is_searched(&commands, film, wanted.number, &ids) {
        return false;
    }
    let done = episodes
        .iter()
        .filter(|one| {
            one["lastSearchTime"]
                .as_str()
                .is_some_and(|at| at >= crate::library::date(wanted.since).as_str())
        })
        .count();
    wanted.stage = Stage::Searching(done, episodes.len());
    true
}

/// whether sonarr or radarr is looking for this title now, or is about to. `episodes`: a search that only names these
/// counts too
pub(super) fn is_searched(commands: &Value, film: bool, number: i64, episodes: &[i64]) -> bool {
    let holds = |list: &Value, wanted: &[i64]| {
        list.as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_i64)
            .any(|id| wanted.contains(&id))
    };
    commands.as_array().into_iter().flatten().any(|one| {
        let body = &one["body"];
        one["name"].as_str().is_some_and(|name| name.ends_with("Search"))
            && (one["status"] == "queued" || one["status"] == "started")
            && if film {
                holds(&body["movieIds"], &[number])
            } else {
                body["seriesId"] == number || holds(&body["episodeIds"], episodes)
            }
    })
}

/// all of a title's downloads as one
fn progress(records: &[&Value]) -> Stage {
    // a whole season has a line for each episode, and each of them gives the size of all of it
    let mut counted = HashSet::new();
    let records: Vec<&Value> = records
        .iter()
        .copied()
        .filter(|record| record["downloadId"].as_str().is_none_or(|id| counted.insert(id)))
        .collect();
    let sum = |key: &str| records.iter().filter_map(|record| record[key].as_f64()).sum::<f64>();
    let (size, left) = (sum("size"), sum("sizeleft"));
    if size > 0.0 && left <= 0.0 {
        return Stage::Adding;
    }
    let time = records
        .iter()
        .filter_map(|record| seconds(record["timeleft"].as_str()?))
        .max();
    Stage::Downloading(if size > 0.0 { (1.0 - left / size) as f32 } else { 0.0 }, time, size)
}

/// "1.02:03:04" (days, hours, minutes, seconds)
pub(super) fn seconds(text: &str) -> Option<u64> {
    let (days, clock) = text
        .split_once('.')
        .filter(|(days, _)| !days.contains(':'))
        .unwrap_or(("0", text));
    let mut total = days.parse::<u64>().ok()? * 24;
    for (n, part) in clock.split(':').enumerate() {
        let value = part.split('.').next()?.parse::<u64>().ok()?;
        total = if n == 0 { total + value } else { total * 60 + value };
    }
    Some(total)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_the_time_left() {
        assert_eq!(seconds("00:12:30"), Some(750));
        assert_eq!(seconds("1.02:00:00"), Some(26 * 3600));
        assert_eq!(seconds("soon"), None);
    }

    #[test]
    fn several_downloads_count_as_one() {
        let (a, b) = (
            json!({"size": 100, "sizeleft": 0}),
            json!({"size": 300, "sizeleft": 200, "timeleft": "00:02:00"}),
        );
        assert_eq!(progress(&[&a, &b]), Stage::Downloading(0.5, Some(120), 400.0));
        // two episodes of one season's download, beside another download
        let (pack, other) = (
            json!({"downloadId": "pack", "size": 100, "sizeleft": 50}),
            json!({"downloadId": "other", "size": 300, "sizeleft": 250}),
        );
        assert_eq!(progress(&[&pack, &pack, &other]), Stage::Downloading(0.25, None, 400.0));
        assert_eq!(progress(&[&a]), Stage::Adding);
    }
}
