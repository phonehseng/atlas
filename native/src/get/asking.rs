//! asking sonarr and radarr for a title: all of it, whole seasons or single episodes
use super::following::is_searched;
use super::forgetting::as_it_is;
use super::profiles::{change_size, is_shared, own_folder, sized, usual};
use super::wanted::{Before, Part, Wanted};
use super::{owner, read, send, word};
use crate::http::Server;
use crate::library::{Kind, now};
use crate::{discover, packs};
use serde_json::{Value, json};
use std::time::Duration;

/// a copy that was given up on this many seconds ago may be shared again by now
const SECOND_CHANCE: f64 = 86_400.0;

/// adds the title with the quality and folder the person's other titles have. returns its number
pub(super) fn ask_for(server: &Server, sites: Option<&Server>, wanted: &mut Wanted) -> Result<i64, String> {
    let film = wanted.item.kind == Kind::Movie;
    let word = word(film);
    // sonarr goes by the tvdb number, but finds a show whose number the catalogue doesn't have by this one too
    let imdb = format!("imdb:{}", wanted.item.id);
    let term = if film {
        imdb
    } else {
        discover::tvdb(&wanted.item.id).map_or(imdb, |number| format!("tvdb:{number}"))
    };
    let found = read(server, &format!("/api/v3/{word}/lookup?term={term}"))?;
    let mut title = found.get(0).cloned().ok_or("it is not known there")?;
    let some = !wanted.parts.is_empty();
    let all = if some {
        "none"
    } else if film || wanted.all {
        "all"
    } else {
        "firstSeason"
    };
    if let Some(number) = title["id"].as_i64().filter(|number| *number > 0) {
        if let Err(why) = second_chance(server, film, number) {
            crate::log::write(&format!("copies given up on before stay left out: {why}"));
        }
        if !film && wanted.before.is_none() {
            // one that is being added right now says that all of it is wanted
            wait_for_episodes(server, number);
            wanted.before = Some(as_it_is(server, number)?);
        }
        if !film && !some {
            // one it already has only looks for what is asked for now
            watch_seasons(server, number, wanted.all)?;
        }
        // it is here already, and nobody asked for another resolution: searching would download it a second time
        if film && wanted.size == 0 && title["hasFile"] == true {
            return Ok(number);
        }
        change_size(server, word, number, wanted)?;
        if some {
            // it may have been added a moment ago, by following it
            wait_for_episodes(server, number);
            look_for_parts(server, sites, number, &wanted.parts)?;
            return Ok(number);
        }
        if !film && title["seriesType"] == "anime" {
            look_for_anime(server, sites, number)?;
            return Ok(number);
        }
        // a second search for the same would only make both slower
        if is_searched(&read(server, "/api/v3/command")?, film, number, &[]) {
            return Ok(number);
        }
        let command = if film {
            json!({"name": "MoviesSearch", "movieIds": [number]})
        } else {
            json!({"name": "SeriesSearch", "seriesId": number})
        };
        send(server, "/api/v3/command", &command)?;
        return Ok(number);
    }
    let others = read(server, &format!("/api/v3/{word}"))?;
    let profiles = read(server, "/api/v3/qualityprofile")?;
    let folders = read(server, "/api/v3/rootfolder")?;
    let (profile, folder) =
        usual(&others, &profiles, &folders, wanted.item.anime).ok_or("it has no folder or quality yet")?;
    // whoever has a nas and still gets something here wants it on this pc, not in a folder the nas shares
    let folder = if crate::nas::known() && is_shared(&folder) {
        own_folder(server, &folders, wanted.item.anime, film)?
    } else {
        folder
    };
    title["qualityProfileId"] = if wanted.size > 0 {
        sized(server, &profiles, profile, wanted.size)?
    } else {
        profile
    }
    .into();
    title["rootFolderPath"] = folder.into();
    title["monitored"] = true.into();
    if film {
        title["minimumAvailability"] = "released".into();
        title["addOptions"] = json!({"searchForMovie": true});
    } else {
        title["seasonFolder"] = true.into();
        title["seriesType"] = if wanted.item.anime { "anime" } else { "standard" }.into();
        title["addOptions"] = json!({"monitor": all, "searchForMissingEpisodes": !some && !wanted.item.anime});
        // whoever wants all of it also wants what is still to come
        title["monitorNewItems"] = if wanted.all { "all" } else { "none" }.into();
    }
    let number = send(server, &format!("/api/v3/{word}"), &title)?["id"]
        .as_i64()
        .ok_or("it was not added")?;
    wanted.before = Some(Before {
        new: true,
        ..Before::default()
    });
    if some {
        wait_for_episodes(server, number);
        look_for_parts(server, sites, number, &wanted.parts)?;
    } else if !film && wanted.item.anime {
        wait_for_episodes(server, number);
        look_for_anime(server, sites, number)?;
    }
    Ok(number)
}

/// everything of it that is wanted and not here
fn look_for_anime(server: &Server, sites: Option<&Server>, number: i64) -> Result<(), String> {
    let show = read(server, &format!("/api/v3/series/{number}"))?;
    let seasons = show["seasons"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|season| season["monitored"] == true)
        .filter_map(|season| season["seasonNumber"].as_i64());
    let parts: Vec<Part> = seasons.filter(|season| *season > 0).map(|season| (season, 0)).collect();
    look_for_seasons(server, sites, number, &parts)
}

/// what comes as a whole needs no other search, which for anime goes through the episodes one by one
fn look_for_seasons(server: &Server, sites: Option<&Server>, number: i64, parts: &[Part]) -> Result<(), String> {
    let episodes = picked(server, number, parts)?;
    let today = crate::library::date(now());
    let wanted: Vec<i64> = parts
        .iter()
        .map(|part| part.0)
        .filter(|season| {
            episodes.iter().any(|one| {
                one["seasonNumber"] == *season
                    && one["hasFile"] != true
                    && one["airDateUtc"].as_str().is_some_and(|date| date <= today.as_str())
            })
        })
        .collect();
    let anime = read(server, &format!("/api/v3/series/{number}"))?["seriesType"] == "anime";
    let coming = sites
        .filter(|_| anime && !wanted.is_empty())
        .map(|sites| packs::get(server, sites, number, &wanted))
        .unwrap_or_default();
    // a second search for the same would only make both slower
    let running = is_searched(&read(server, "/api/v3/command")?, false, number, &[]);
    for season in wanted.iter().filter(|season| !running && !coming.contains(season)) {
        send(
            server,
            "/api/v3/command",
            &json!({"name": "SeasonSearch", "seriesId": number, "seasonNumber": season}),
        )?;
    }
    Ok(())
}

/// a show is there at once, but its episodes only when sonarr has read about them and sorted out which are wanted
pub fn wait_for_episodes(server: &Server, number: i64) {
    for _ in 0..30 {
        std::thread::sleep(Duration::from_millis(500));
        let commands = read(server, "/api/v3/command").unwrap_or_default();
        let reading = commands.as_array().into_iter().flatten().any(|one| {
            one["name"] == "RefreshSeries" && ["queued", "started"].iter().any(|status| one["status"] == *status)
        });
        let there = read(server, &format!("/api/v3/episode?seriesId={number}"))
            .is_ok_and(|list| list.as_array().is_some_and(|list| !list.is_empty()));
        if there && !reading {
            return;
        }
    }
}

/// the episodes these parts stand for
pub(super) fn picked(server: &Server, number: i64, parts: &[Part]) -> Result<Vec<Value>, String> {
    let episodes = read(server, &format!("/api/v3/episode?seriesId={number}"))?;
    Ok(episodes
        .as_array()
        .into_iter()
        .flatten()
        .filter(|episode| holds(parts, episode))
        .cloned()
        .collect())
}

pub fn holds(parts: &[Part], episode: &Value) -> bool {
    let place = |key: &str| episode[key].as_i64().unwrap_or(-1);
    parts
        .iter()
        .any(|(season, number)| *season == place("seasonNumber") && (*number == 0 || *number == place("episodeNumber")))
}

pub(super) fn watch_episodes(server: &Server, episodes: &[i64], on: bool) -> Result<(), String> {
    if !episodes.is_empty() {
        server.call(
            "PUT",
            "/api/v3/episode/monitor",
            Some(&json!({"episodeIds": episodes, "monitored": on}).to_string()),
        )?;
    }
    Ok(())
}

/// wants these parts and looks for them now. everything else about the show stays as it is
fn look_for_parts(server: &Server, sites: Option<&Server>, number: i64, parts: &[Part]) -> Result<(), String> {
    let episodes = picked(server, number, parts)?;
    let missing: Vec<&Value> = episodes.iter().filter(|episode| episode["hasFile"] != true).collect();
    if episodes.is_empty() {
        return Err("there is no such episode".into());
    }
    let path = format!("/api/v3/series/{number}");
    let mut show = read(server, &path)?;
    if show["monitored"] != true {
        show["monitored"] = true.into();
        server.call("PUT", &path, Some(&show.to_string()))?;
    }
    let ids = |list: &[&Value]| {
        list.iter()
            .filter_map(|episode| episode["id"].as_i64())
            .collect::<Vec<_>>()
    };
    watch_episodes(server, &ids(&missing), true)?;
    // a season is often shared as one piece, which only a search for the season finds
    let (seasons, single): (Vec<Part>, Vec<Part>) = parts.iter().partition(|(_, episode)| *episode == 0);
    if !seasons.is_empty() {
        look_for_seasons(server, sites, number, &seasons)?;
    }
    let single: Vec<&Value> = missing
        .into_iter()
        .filter(|episode| holds(&single, episode) && !holds(&seasons, episode))
        .collect();
    if !single.is_empty() {
        send(
            server,
            "/api/v3/command",
            &json!({"name": "EpisodeSearch", "episodeIds": ids(&single)}),
        )?;
    }
    Ok(())
}

/// how much of what was picked is here: nothing, some, or everything that was shown already
pub(super) fn arrived(episodes: &[Value], today: &str) -> (bool, bool) {
    let mut shown = episodes
        .iter()
        .filter(|episode| {
            episode["hasFile"] == true || episode["airDateUtc"].as_str().is_some_and(|date| date <= today)
        })
        .peekable();
    let any = episodes.iter().any(|episode| episode["hasFile"] == true);
    (
        any,
        shown.peek().is_some() && shown.all(|episode| episode["hasFile"] == true),
    )
}

/// programs that tidy up block each copy that didn't start within half an hour, and for good. after a few bad days
/// nothing is left to choose from, so the older entries of a title are taken off that list before it is looked for
fn second_chance(server: &Server, film: bool, number: i64) -> Result<(), String> {
    let path = if film {
        format!("/api/v3/blocklist/movie?movieId={number}")
    } else {
        format!("/api/v3/blocklist?pageSize=1000&seriesIds={number}")
    };
    let answer = read(server, &path)?;
    let list = if film { &answer } else { &answer["records"] };
    let before = crate::library::date(now() - SECOND_CHANCE);
    let old: Vec<i64> = list
        .as_array()
        .into_iter()
        .flatten()
        .filter(|one| one[owner(film)] == number && one["date"].as_str().is_some_and(|date| date < before.as_str()))
        .filter_map(|one| one["id"].as_i64())
        .collect();
    if old.is_empty() {
        return Ok(());
    }
    server.call(
        "DELETE",
        "/api/v3/blocklist/bulk",
        Some(&json!({"ids": old}).to_string()),
    )?;
    crate::log::write(&format!("{} copies given up on before may be tried again", old.len()));
    Ok(())
}

/// switches on looking for the first season or for all of them, and leaves what was on already
fn watch_seasons(server: &Server, number: i64, all: bool) -> Result<(), String> {
    let mut show = read(server, &format!("/api/v3/series/{number}"))?;
    show["monitored"] = true.into();
    if all {
        show["monitorNewItems"] = "all".into();
    }
    let mut seasons = Vec::new();
    for season in show["seasons"].as_array_mut().into_iter().flatten() {
        let place = season["seasonNumber"].as_i64().unwrap_or(0);
        if place == 1 || all && place > 0 {
            season["monitored"] = true.into();
            seasons.push(place);
        }
    }
    server.call("PUT", &format!("/api/v3/series/{number}"), Some(&show.to_string()))?;
    let episodes = read(server, &format!("/api/v3/episode?seriesId={number}"))?;
    let wanted: Vec<i64> = episodes
        .as_array()
        .into_iter()
        .flatten()
        .filter(|episode| {
            episode["seasonNumber"]
                .as_i64()
                .is_some_and(|season| seasons.contains(&season))
        })
        .filter_map(|episode| episode["id"].as_i64())
        .collect();
    server.call(
        "PUT",
        "/api/v3/episode/monitor",
        Some(&json!({"episodeIds": wanted, "monitored": true}).to_string()),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::get::running::newest;
    use crate::get::wanted::parts;

    #[test]
    fn a_picked_episode_is_only_that_one() {
        let missing = json!([{"id": 3, "airDateUtc": "2026-12-20T02:00:00Z"}, {"id": 2,
            "airDateUtc": "2026-09-24T02:00:00Z"}, {"id": 1, "airDateUtc": "2019-01-01T02:00:00Z"}, {"id": 4}]);
        assert_eq!(newest(&missing, "2026-09-24"), [3, 2]);
        let one = |season: i64, number: i64, here: bool, date: &str| {
            json!({"seasonNumber": season,
            "episodeNumber": number, "hasFile": here, "airDateUtc": date})
        };
        assert!(
            holds(&[(3, 5)], &one(3, 5, false, ""))
                && !holds(&[(3, 5)], &one(3, 6, false, ""))
                && !holds(&[(3, 5)], &one(5, 3, false, ""))
        );
        assert!(
            holds(&[(23, 0)], &one(23, 9, false, ""))
                && !holds(&[(23, 0)], &one(22, 9, false, ""))
                && !holds(&[], &one(1, 1, false, ""))
        );
        let season = [
            one(1, 1, true, "2026-01-01"),
            one(1, 2, false, "2026-01-08"),
            one(1, 3, false, "2027-01-01"),
        ];
        assert_eq!(arrived(&season, "2026-12-22"), (true, false));
        // what comes next year doesn't keep it waiting
        assert_eq!(
            arrived(&[season[0].clone(), season[2].clone()], "2026-12-22"),
            (true, true)
        );
        assert_eq!(arrived(&season[2..], "2026-12-22"), (false, false));
        assert_eq!(parts(&json!([[23, 0], [3, 5], ["x"]])), [(23, 0), (3, 5)]);
    }
}
