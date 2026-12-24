//! gives up on downloads that stand still, also those atlas wasn't asked for, like the next episode of a show that is
//! followed. the copy is remembered as a bad one, and sonarr or radarr looks for another
use crate::helpers::Helpers;
use crate::http::Server;
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

const EVERY: Duration = Duration::from_secs(600);
/// somebody who shares a rare one may only be there in the evening, so it gets a good part of a day
const PATIENCE: Duration = Duration::from_secs(6 * 3600);

/// how much was left of a download, and since when
type Seen = HashMap<String, (f64, Instant)>;

pub fn start() {
    std::thread::spawn(|| {
        let mut seen = Seen::new();
        loop {
            let helpers = Helpers::find(Path::new(""), true);
            if connected(helpers.server("qbittorrent")) {
                for film in [true, false] {
                    let Some(server) = helpers.server(if film { "radarr" } else { "sonarr" }) else {
                        continue;
                    };
                    if let Err(why) = look(server, film, &mut seen) {
                        crate::log::write(&format!("downloads that stand still weren't looked for: {why}"));
                    }
                }
            } else {
                // nothing moves without the vpn, and that is no download's fault
                seen.clear();
            }
            std::thread::sleep(EVERY);
        }
    });
}

fn connected(client: Option<&Server>) -> bool {
    let state = client.and_then(|client| crate::get::read(client, "/api/v2/transfer/info").ok());
    state.is_some_and(|state| matches!(state["connection_status"].as_str(), Some("connected" | "firewalled")))
}

fn look(server: &Server, film: bool, seen: &mut Seen) -> Result<(), String> {
    let unknown = if film {
        "includeUnknownMovieItems"
    } else {
        "includeUnknownSeriesItems"
    };
    let queue = crate::get::read(server, &format!("/api/v3/queue?pageSize=1000&{unknown}=false"))?;
    let records = queue["records"].as_array().cloned().unwrap_or_default();
    for (id, name) in standing(&records, if film { "film" } else { "show" }, seen, Instant::now()) {
        server.call(
            "DELETE",
            &format!("/api/v3/queue/{id}?removeFromClient=true&blocklist=true&skipRedownload=false"),
            None,
        )?;
        crate::log::write(&format!("{name} stood still for hours, so another copy is looked for"));
    }
    Ok(())
}

/// the downloads nothing came of for too long: the number of one of their records, and their name.
/// a whole season is one download with a record for each episode
fn standing(records: &[Value], kind: &str, seen: &mut Seen, now: Instant) -> Vec<(i64, String)> {
    let key = |record: &Value| format!("{kind} {}", record["downloadId"].as_str().unwrap_or_default());
    // what waits for its turn, was paused or is complete doesn't stand still
    let tries = |record: &&Value| {
        matches!(record["status"].as_str(), Some("downloading" | "warning"))
            && record["trackedDownloadState"] == "downloading"
            && record["downloadId"].is_string()
            && record["sizeleft"].as_f64().is_some_and(|left| left > 0.0)
    };
    let trying: Vec<&Value> = records.iter().filter(tries).collect();
    seen.retain(|known, _| !known.starts_with(kind) || trying.iter().any(|record| key(record) == *known));
    let mut left: HashMap<String, (f64, i64, String)> = HashMap::new();
    for record in &trying {
        let Some(id) = record["id"].as_i64() else { continue };
        let one =
            left.entry(key(record))
                .or_insert((0.0, id, record["title"].as_str().unwrap_or("a download").to_string()));
        one.0 += record["sizeleft"].as_f64().unwrap_or_default();
    }
    let mut given_up = Vec::new();
    for (key, (left, id, name)) in left {
        let known = seen.entry(key.clone()).or_insert((left, now));
        if known.0 != left {
            *known = (left, now);
        } else if now - known.1 >= PATIENCE {
            seen.remove(&key);
            given_up.push((id, name));
        }
    }
    given_up
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn record(id: i64, download: &str, status: &str, left: i64) -> Value {
        json!({"id": id, "downloadId": download, "status": status, "trackedDownloadState": "downloading",
            "sizeleft": left, "title": download})
    }

    #[test]
    fn only_gives_up_on_what_stands_still() {
        let (mut seen, start) = (Seen::new(), Instant::now());
        let queue = |moving: i64| {
            [
                record(1, "still", "warning", 50),
                record(2, "moving", "downloading", moving),
                record(3, "paused", "paused", 50),
                record(4, "waiting", "queued", 50),
                record(5, "whole", "downloading", 0),
            ]
        };
        assert!(standing(&queue(90), "film", &mut seen, start).is_empty());
        assert!(standing(&queue(80), "film", &mut seen, start + PATIENCE / 2).is_empty());
        assert_eq!(
            standing(&queue(80), "film", &mut seen, start + PATIENCE),
            [(1, "still".to_string())]
        );
        // the other kind's downloads aren't forgotten when this one's are looked at
        assert!(standing(&[], "show", &mut seen, start + PATIENCE).is_empty());
        assert_eq!(
            standing(&queue(80), "film", &mut seen, start + PATIENCE * 3 / 2),
            [(2, "moving".to_string())]
        );
    }

    #[test]
    fn a_season_is_one_download() {
        let (mut seen, start) = (Seen::new(), Instant::now());
        let season = [
            record(1, "season", "downloading", 10),
            record(2, "season", "downloading", 10),
        ];
        assert!(standing(&season, "show", &mut seen, start).is_empty());
        assert_eq!(standing(&season, "show", &mut seen, start + PATIENCE).len(), 1);
    }

    #[test]
    fn a_pause_starts_the_time_anew() {
        let (mut seen, start) = (Seen::new(), Instant::now());
        standing(&[record(1, "one", "downloading", 10)], "film", &mut seen, start);
        standing(
            &[record(1, "one", "paused", 10)],
            "film",
            &mut seen,
            start + PATIENCE / 2,
        );
        assert!(
            standing(
                &[record(1, "one", "downloading", 10)],
                "film",
                &mut seen,
                start + PATIENCE * 2
            )
            .is_empty()
        );
    }
}
