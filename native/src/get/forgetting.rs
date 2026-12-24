//! cancelling: ends the searches and downloads of a title and puts back what was wanted before it
use super::asking::watch_episodes;
use super::wanted::{Before, Wanted};
use super::{LOOK, numbers, read};
use crate::http::Server;
use crate::library::now;
use serde_json::Value;
use std::collections::HashSet;

/// a search through all seasons of a long show takes minutes. it is looked after this many times once it is cancelled
const SEARCH_ENDS: usize = 300;

pub(super) fn as_it_is(server: &Server, number: i64) -> Result<Before, String> {
    let show = read(server, &format!("/api/v3/series/{number}"))?;
    let episodes = read(server, &format!("/api/v3/episode?seriesId={number}"))?;
    let on = |list: &Value, key: &str| {
        numbers(
            list.as_array()
                .into_iter()
                .flatten()
                .filter(|one| one["monitored"] == true),
            key,
        )
    };
    Ok(Before {
        new: false,
        monitored: show["monitored"] == true,
        news: show["monitorNewItems"] == "all",
        profile: show["qualityProfileId"].as_i64().unwrap_or(0),
        seasons: on(&show["seasons"], "seasonNumber"),
        episodes: on(&episodes, "id"),
    })
}

/// puts a show back to how it was before it was asked for, and ends what that started
pub(super) fn forget_show(server: &Server, one: &Wanted) -> Result<(), String> {
    let number = one.number;
    // one from before atlas remembered this counts as new
    let before = one.before.clone().unwrap_or(Before {
        new: true,
        ..Before::default()
    });
    let address = format!("/api/v3/series/{number}");
    let mut show = read(server, &address)?;
    if before.new && show["statistics"]["episodeFileCount"].as_i64().unwrap_or(0) == 0 {
        for record in read(server, "/api/v3/queue?pageSize=1000")?["records"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|record| record["seriesId"] == number)
        {
            take_out(server, record)?;
        }
        return server
            .call("DELETE", &format!("{address}?deleteFiles=false"), None)
            .map(|_| ());
    }
    let episodes = read(server, &format!("/api/v3/episode?seriesId={number}"))?;
    let keep = still_wanted(&before, one.all, &show, &episodes, &crate::library::date(now()));
    let seasons: HashSet<i64> = episodes
        .as_array()
        .into_iter()
        .flatten()
        .filter(|episode| episode["id"].as_i64().is_some_and(|id| keep.contains(&id)))
        .filter_map(|episode| episode["seasonNumber"].as_i64())
        .collect();
    if one.all {
        show["monitorNewItems"] = if before.news { "all" } else { "none" }.into();
    }
    show["monitored"] = (before.monitored || !keep.is_empty()).into();
    if before.profile > 0 {
        show["qualityProfileId"] = before.profile.into();
    }
    for season in show["seasons"].as_array_mut().into_iter().flatten() {
        let place = season["seasonNumber"].as_i64().unwrap_or(0);
        season["monitored"] = (before.seasons.contains(&place) || seasons.contains(&place)).into();
    }
    server.call("PUT", &address, Some(&show.to_string()))?;
    // changing a season changes its episodes, so each of them is said again
    let (on, off): (Vec<i64>, Vec<i64>) = numbers(episodes.as_array().into_iter().flatten(), "id")
        .into_iter()
        .partition(|id| keep.contains(id));
    watch_episodes(server, &on, true)?;
    watch_episodes(server, &off, false)?;
    let searching = end_searches(server, number, &seasons)?;
    end_unwanted(server, number)?;
    if searching {
        // sonarr doesn't stop a search that has begun, and it may still find something
        let server = server.clone();
        std::thread::spawn(move || {
            for _ in 0..SEARCH_ENDS {
                std::thread::sleep(LOOK);
                let going = end_searches(&server, number, &seasons).unwrap_or(true);
                if let Err(why) = end_unwanted(&server, number) {
                    crate::log::write(&format!("a cancelled download may go on: {why}"));
                }
                if !going {
                    return;
                }
            }
        });
    }
    Ok(())
}

/// the episodes that are wanted without this request: those from before, and what is still to come of a followed show
fn still_wanted(before: &Before, all: bool, show: &Value, episodes: &Value, today: &str) -> HashSet<i64> {
    // whoever asks for all of it gets the new ones too, so only for the others it says that somebody follows it
    let followed = !all && show["monitorNewItems"] == "all";
    let to_come = |episode: &Value| {
        episode["monitored"] == true && episode["airDateUtc"].as_str().is_none_or(|date| date > today)
    };
    let coming = episodes
        .as_array()
        .into_iter()
        .flatten()
        .filter(|episode| followed && to_come(episode));
    numbers(coming, "id")
        .into_iter()
        .chain(before.episodes.iter().copied())
        .collect()
}

/// takes back the searches that didn't begin yet. true: one is going on
fn end_searches(server: &Server, number: i64, keep: &HashSet<i64>) -> Result<bool, String> {
    let mut going = false;
    for one in read(server, "/api/v3/command")?
        .as_array()
        .into_iter()
        .flatten()
        .filter(|one| one["body"]["seriesId"] == number)
    {
        let whole = one["name"] == "SeriesSearch";
        let season = one["name"] == "SeasonSearch"
            && one["body"]["seasonNumber"]
                .as_i64()
                .is_some_and(|season| !keep.contains(&season));
        if (whole || season) && one["status"] == "queued" {
            server.call("DELETE", &format!("/api/v3/command/{}", one["id"]), None)?;
        }
        going |= (whole || season) && one["status"] == "started";
    }
    Ok(going)
}

/// ends the downloads of a show that hold nothing anybody wants
fn end_unwanted(server: &Server, number: i64) -> Result<(), String> {
    let episodes = read(server, &format!("/api/v3/episode?seriesId={number}"))?;
    let wanted: HashSet<i64> = numbers(
        episodes
            .as_array()
            .into_iter()
            .flatten()
            .filter(|one| one["monitored"] == true),
        "id",
    )
    .into_iter()
    .collect();
    let queue = read(server, "/api/v3/queue?pageSize=1000")?;
    let mine: Vec<&Value> = queue["records"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|record| record["seriesId"] == number)
        .collect();
    for record in unwanted(&mine, &wanted) {
        take_out(server, record)?;
    }
    Ok(())
}

/// a season comes as one download with a line for each episode. it stays when one of them is wanted
fn unwanted<'a>(queue: &[&'a Value], wanted: &HashSet<i64>) -> Vec<&'a Value> {
    let is_wanted = |record: &Value| record["episodeId"].as_i64().is_some_and(|id| wanted.contains(&id));
    let stays: HashSet<&str> = queue
        .iter()
        .filter(|record| is_wanted(record))
        .filter_map(|record| record["downloadId"].as_str())
        .collect();
    let mut seen = HashSet::new();
    queue
        .iter()
        .copied()
        .filter(|record| !is_wanted(record))
        .filter(|record| match record["downloadId"].as_str() {
            // the first line takes the whole download with it
            Some(id) => !stays.contains(id) && seen.insert(id),
            None => true,
        })
        .collect()
}

fn take_out(server: &Server, record: &Value) -> Result<(), String> {
    server
        .call(
            "DELETE",
            &format!(
                "/api/v3/queue/{}?removeFromClient=true&blocklist=false&skipRedownload=true",
                record["id"]
            ),
            None,
        )
        .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    use serde_json::json;

    #[test]
    fn cancelling_leaves_what_was_wanted_before() {
        let episode = |id: i64, on: bool, date: &str| json!({"id": id, "monitored": on, "airDateUtc": date});
        let episodes = json!([
            episode(1, true, "2005-01-01"),
            episode(2, true, "2026-10-01"),
            episode(3, true, "2027-01-08")
        ]);
        let before = Before {
            episodes: vec![2],
            ..Before::default()
        };
        let kept = |all: bool, news: &str| {
            let mut kept: Vec<i64> =
                still_wanted(&before, all, &json!({"monitorNewItems": news}), &episodes, "2026-12-22")
                    .into_iter()
                    .collect();
            kept.sort();
            kept
        };
        assert_eq!(
            (kept(true, "all"), kept(false, "none"), kept(false, "all")),
            (vec![2], vec![2], vec![2, 3])
        );

        let line =
            |id: i64, episode: i64, download: &str| json!({"id": id, "episodeId": episode, "downloadId": download});
        let queue = [
            line(10, 1, "old season"),
            line(11, 4, "old season"),
            line(12, 2, "picked"),
            line(13, 5, "both"),
            line(14, 2, "both"),
        ];
        let gone: Vec<i64> = numbers(
            unwanted(&queue.iter().collect::<Vec<_>>(), &HashSet::from([2])).into_iter(),
            "id",
        );
        assert_eq!(gone, [10]);
    }
}
