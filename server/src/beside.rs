//! gets a subtitle file beside every film. for the subtitles inside a film jellyfin first has to read all of it, which
//! takes many minutes with a large one and makes the film stutter meanwhile. bazarr leaves out films that have some
//! inside or are spoken in the person's language, so it is asked for those here, one at a time
use crate::helpers::Helpers;
use crate::http::{Server, escape};
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

const EVERY: Duration = Duration::from_secs(300);
/// somebody may have made one by then
const AGAIN: Duration = Duration::from_secs(7 * 86_400);
/// bazarr reads the whole film to get the times right, so it waits until the disks are quiet for this long
const LISTEN: Duration = Duration::from_secs(60);
/// a large film that is being watched reads more than this in a second. a small one isn't disturbed
const QUIET: u64 = 2_000_000;

/// which films were asked for, by radarr's numbers, and when
type Asked = HashMap<i64, Instant>;

pub fn start() {
    std::thread::spawn(|| {
        let mut asked = Asked::new();
        loop {
            std::thread::sleep(EVERY);
            let helpers = Helpers::find(Path::new(""), true);
            if let Some(bazarr) = helpers.server("bazarr")
                && let Err(why) = look(bazarr, &mut asked)
            {
                crate::log::write(&format!("subtitles beside the films weren't looked for: {why}"));
            }
        }
    });
}

fn look(bazarr: &Server, asked: &mut Asked) -> Result<(), String> {
    // the one language atlas told it
    let profiles = crate::get::read(bazarr, "/api/system/languages/profiles")?;
    let Some(code) = profiles[0]["items"][0]["language"].as_str() else {
        return Ok(());
    };
    let films = crate::get::read(bazarr, "/api/movies")?;
    let Some((id, name)) = without(&films["data"], code, asked, Instant::now()) else {
        return Ok(());
    };
    if !quiet() {
        return Ok(());
    }
    asked.insert(id, Instant::now());
    let path = format!(
        "/api/movies/subtitles?radarrid={id}&language={}&forced=False&hi=False",
        escape(code)
    );
    bazarr.call("PATCH", &path, None)?;
    crate::log::write(&format!("a subtitle file for {name} is looked for"));
    Ok(())
}

/// the first film with no file of its own in this language that wasn't asked for lately
fn without(films: &Value, code: &str, asked: &Asked, now: Instant) -> Option<(i64, String)> {
    films.as_array()?.iter().find_map(|film| {
        let id = film["radarrId"].as_i64()?;
        // the ones inside the film have no path, and forced ones only cover a few lines
        let has = film["subtitles"].as_array().into_iter().flatten().any(|one| {
            one["path"].as_str().is_some_and(|path| !path.is_empty()) && one["code2"] == code && one["forced"] != true
        });
        let lately = asked.get(&id).is_some_and(|at| now - *at < AGAIN);
        (!has && !lately).then(|| (id, film["title"].as_str().unwrap_or("a film").to_string()))
    })
}

/// a container sees the disks of the whole machine here. where it can't, nothing is known and nothing is started
fn quiet() -> bool {
    let read = || std::fs::read_to_string("/proc/diskstats").ok().map(|text| bytes(&text));
    let Some(before) = read() else { return false };
    std::thread::sleep(LISTEN);
    read().is_some_and(|after| after.saturating_sub(before) < QUIET * LISTEN.as_secs())
}

/// everything that was read from the disks since the machine started. parts of a disk and disks made of others would
/// count the same bytes again
fn bytes(stats: &str) -> u64 {
    let whole = |name: &str| {
        (name.starts_with("sd") && name.ends_with(|last: char| last.is_ascii_lowercase()))
            || (name.starts_with("nvme") && !name.contains('p'))
    };
    stats
        .lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace().skip(2);
            let name = words.next()?;
            // the third number is in pieces of 512 bytes, whatever the disk uses
            let pieces: u64 = words.nth(2)?.parse().ok()?;
            whole(name).then_some(pieces * 512)
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn asks_for_films_without_a_file_of_their_own() {
        let films = json!([
            {"radarrId": 1, "title": "Has one", "subtitles": [{"code2": "en", "path": "/a.en.srt", "forced": false}]},
            {"radarrId": 2, "title": "Only inside", "subtitles": [{"code2": "en", "path": null, "forced": false}]},
            {"radarrId": 3, "title": "Only a few lines", "subtitles": [{"code2": "en", "path": "/c.srt", "forced": true}]},
            {"radarrId": 4, "title": "Another language", "subtitles": [{"code2": "fr", "path": "/d.srt", "forced": false}]},
            {"radarrId": 5, "title": "None", "subtitles": []}
        ]);
        let (mut asked, now) = (Asked::new(), Instant::now());
        let mut found = Vec::new();
        while let Some((id, _)) = without(&films, "en", &asked, now) {
            asked.insert(id, now);
            found.push(id);
        }
        assert_eq!(found, [2, 3, 4, 5]);
        assert_eq!(
            without(&films, "en", &asked, now + AGAIN),
            Some((2, "Only inside".into()))
        );
        assert_eq!(without(&json!(null), "en", &asked, now), None);
    }

    #[test]
    fn counts_whole_disks_once() {
        let stats = "   8  0 sda 10 0 100 5 0 0 0 0\n   8  1 sda1 10 0 100 5 0 0 0 0\n 259 0 nvme0n1 1 0 10 0 0 0 0 0\n\
             259 1 nvme0n1p1 1 0 10 0 0 0 0 0\n 253 0 dm-0 1 0 900 0 0 0 0 0\n   7 0 loop0 1 0 900 0 0 0 0 0\n";
        assert_eq!(bytes(stats), 110 * 512);
        assert_eq!(bytes("nonsense"), 0);
    }
}
