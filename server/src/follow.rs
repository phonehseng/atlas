//! shows somebody follows: sonarr looks for their new episodes by itself, all day long, and knows when they come
use crate::discover;
use crate::get;
use crate::http::Server;
use crate::library::{date, now};
use serde_json::{Value, json};

/// how far "coming up" looks ahead
const AHEAD: f64 = 14.0 * 86_400.0;

fn read(sonarr: &Server, path: &str) -> Result<Value, String> {
    serde_json::from_slice(&sonarr.get(path)?).map_err(|why| why.to_string())
}

fn list(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

fn known(sonarr: &Server, tvdb: i64) -> Result<Option<Value>, String> {
    Ok(list(&read(sonarr, &format!("/api/v3/series?tvdbId={tvdb}"))?)
        .next()
        .cloned())
}

/// the number sonarr goes by. a show that isn't in the library yet is only known by its imdb one
pub fn number(sonarr: &Server, tvdb: i64, imdb: &str) -> Result<i64, String> {
    if tvdb > 0 {
        return Ok(tvdb);
    }
    if !imdb
        .strip_prefix("tt")
        .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|one| one.is_ascii_digit()))
    {
        return Err("no show was named".into());
    }
    if let Ok(number) = discover::tvdb(imdb) {
        return Ok(number);
    }
    read(sonarr, &format!("/api/v3/series/lookup?term=imdb:{imdb}"))?[0]["tvdbId"]
        .as_i64()
        .ok_or("it is not known there".into())
}

/// not shown yet. one without a date was only announced
fn to_come(episode: &Value, today: &str) -> bool {
    episode["seasonNumber"].as_i64().unwrap_or(0) > 0 && episode["airDateUtc"].as_str().is_none_or(|date| date > today)
}

/// whether new episodes come by themselves, and whether there will be any
pub fn state(sonarr: &Server, tvdb: i64) -> Result<Value, String> {
    let Some(show) = known(sonarr, tvdb)? else {
        let found = read(sonarr, &format!("/api/v3/series/lookup?term=tvdb:{tvdb}"))?;
        return Ok(json!({"on": false, "ended": found[0]["status"] == "ended"}));
    };
    let today = date(now());
    let episodes = read(sonarr, &format!("/api/v3/episode?seriesId={}", show["id"]))?;
    let all = list(&episodes)
        .filter(|one| to_come(one, &today))
        .all(|one| one["monitored"] == true);
    Ok(
        json!({"on": show["monitored"] == true && show["monitorNewItems"] == "all" && all,
            "ended": show["status"] == "ended"}),
    )
}

/// only what is still to come. what was shown already is asked for on its own page
pub fn follow(sonarr: &Server, tvdb: i64, on: bool) -> Result<(), String> {
    let (mut show, new) = match known(sonarr, tvdb)? {
        Some(show) => {
            // one that is being added right now says that all of it is wanted
            get::wait_for_episodes(sonarr, show["id"].as_i64().unwrap_or(0));
            (known(sonarr, tvdb)?.unwrap_or(show), false)
        }
        None if on => (add(sonarr, tvdb)?, true),
        None => return Ok(()),
    };
    let today = date(now());
    let episodes = read(sonarr, &format!("/api/v3/episode?seriesId={}", show["id"]))?;
    let coming: Vec<&Value> = list(&episodes).filter(|one| to_come(one, &today)).collect();
    show["monitorNewItems"] = if on { "all" } else { "none" }.into();
    if on {
        show["monitored"] = true.into();
        // a season that isn't watched for hides its episodes from the search for new ones
        for season in show["seasons"].as_array_mut().into_iter().flatten() {
            if coming.iter().any(|one| one["seasonNumber"] == season["seasonNumber"]) {
                season["monitored"] = true.into();
            }
        }
    }
    // changing a season changes all of its episodes, so what each one was is put back afterwards
    // sonarr says that everything of a new one is wanted until it has sorted it, and nobody asked for the old ones
    let wanted = |one: &&Value| one["monitored"] == true && !new;
    let (before, past): (Vec<&Value>, Vec<&Value>) =
        list(&episodes).filter(|one| !to_come(one, &today)).partition(wanted);
    let ids = |list: &[&Value]| list.iter().filter_map(|one| one["id"].as_i64()).collect::<Vec<_>>();
    sonarr.call(
        "PUT",
        &format!("/api/v3/series/{}", show["id"]),
        Some(&show.to_string()),
    )?;
    for (ids, wanted) in [(ids(&before), true), (ids(&past), false), (ids(&coming), on)] {
        if !ids.is_empty() {
            sonarr.call(
                "PUT",
                "/api/v3/episode/monitor",
                Some(&json!({"episodeIds": ids, "monitored": wanted}).to_string()),
            )?;
        }
    }
    Ok(())
}

/// one sonarr doesn't know yet, without looking for anything old
fn add(sonarr: &Server, tvdb: i64) -> Result<Value, String> {
    let found = read(sonarr, &format!("/api/v3/series/lookup?term=tvdb:{tvdb}"))?;
    let mut show = found.get(0).cloned().ok_or("it is not known there")?;
    let anime = list(&show["genres"]).any(|genre| genre == "Anime");
    let (others, profiles, folders) = (
        read(sonarr, "/api/v3/series")?,
        read(sonarr, "/api/v3/qualityprofile")?,
        read(sonarr, "/api/v3/rootfolder")?,
    );
    let (profile, folder) = get::usual(&others, &profiles, &folders, anime).ok_or("it has no folder or quality yet")?;
    show["qualityProfileId"] = profile.into();
    show["rootFolderPath"] = folder.into();
    show["monitored"] = true.into();
    show["monitorNewItems"] = "all".into();
    show["seasonFolder"] = true.into();
    show["seriesType"] = if anime { "anime" } else { "standard" }.into();
    show["addOptions"] = json!({"monitor": "future", "searchForMissingEpisodes": false});
    let id = serde_json::from_slice::<Value>(&sonarr.call("POST", "/api/v3/series", Some(&show.to_string()))?)
        .map_err(|why| why.to_string())?["id"]
        .clone();
    // it reads the list of episodes after it said yes
    for _ in 0..20 {
        std::thread::sleep(std::time::Duration::from_millis(500));
        if list(&read(sonarr, &format!("/api/v3/episode?seriesId={id}"))?)
            .next()
            .is_some()
        {
            break;
        }
    }
    read(sonarr, &format!("/api/v3/series/{id}"))
}

/// the next episodes of everything that is followed
pub fn coming(sonarr: &Server) -> Result<Value, String> {
    let path = format!(
        "/api/v3/calendar?includeSeries=true&start={}&end={}",
        date(now()),
        date(now() + AHEAD)
    );
    let picture = |show: &Value| {
        list(&show["images"])
            .find(|one| one["coverType"] == "fanart")
            .and_then(|one| one["remoteUrl"].as_str())
            .unwrap_or_default()
            .to_string()
    };
    Ok(list(&read(sonarr, &path)?)
        .map(|one| {
            json!({"show": one["series"]["title"], "tvdb": one["series"]["tvdbId"],
            "season": one["seasonNumber"], "episode": one["episodeNumber"],
                          "at": one["airDateUtc"], "art": picture(&one["series"])})
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_what_is_still_to_come() {
        let today = "2026-12-22T20:00:00Z";
        let one = |season: i64, date: Value| to_come(&json!({"seasonNumber": season, "airDateUtc": date}), today);
        assert!(one(1, "2026-12-23T01:00:00Z".into()) && one(2, Value::Null));
        assert!(!one(1, "2026-12-22T19:00:00Z".into()) && !one(0, "2027-01-01T00:00:00Z".into()));
    }
}
