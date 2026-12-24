//! whole seasons of anime. sonarr looks for each episode of one alone, which takes hours for a long show and finds
//! nothing for an older one, because people share those as whole seasons. so these are looked for first and offered to
//! sonarr, which still decides whether it wants them
use crate::get::read;
use crate::http::{Server, escape};
use regex_lite::Regex;
use serde_json::{Value, json};
use std::sync::LazyLock;

/// a very long show would keep everybody else waiting. sonarr looks for the rest
const MOST_SEASONS: usize = 8;
/// so many searches at once are fine for the sites
const AT_ONCE: usize = 4;
/// fewer people than this may be gone tomorrow
const LEAST_SHARED: i64 = 3;
/// how many copies are looked at closely, and how many are offered
const LOOKED_AT: usize = 20;
const OFFERED: usize = 5;
/// an episode larger than this fills disks without looking better
const LARGE: f64 = 5e9;

// sonarr takes some bundles for their first season, and halves of a season for all of it
static BUNDLE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\bS?0?\d\s*(-|~|to|\+|&)\s*S?0?\d\b|complete (series|collection)|\bpart ?\d|\bcour ?\d")
        .expect("is tested")
});
static BOTH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(dual|multi).?audio|english.?dub|english japanese|eng ?\+ ?jap?").expect("is tested")
});

/// a season that is finished and that nothing is here of
struct Season {
    number: i64,
    episodes: i64,
}

/// gets what it can of these seasons as a whole. returns the ones that are on their way now
pub fn get(sonarr: &Server, prowlarr: &Server, show: i64, wanted: &[i64]) -> Vec<i64> {
    let Ok(about) = read(sonarr, &format!("/api/v3/series/{show}")) else {
        return Vec::new();
    };
    let Some(name) = about["title"].as_str() else {
        return Vec::new();
    };
    let mut taken = Vec::new();
    for some in seasons(&about, wanted).chunks(AT_ONCE) {
        let answers: Vec<Option<i64>> = std::thread::scope(|scope| {
            let all: Vec<_> = some
                .iter()
                .map(|season| {
                    scope.spawn(move || get_one(sonarr, prowlarr, show, name, season).then_some(season.number))
                })
                .collect();
            all.into_iter().map(|one| one.join().unwrap_or(None)).collect()
        });
        taken.extend(answers.into_iter().flatten());
    }
    if !taken.is_empty() {
        crate::log::write(&format!("{} seasons come as a whole", taken.len()));
    }
    taken
}

fn seasons(about: &Value, wanted: &[i64]) -> Vec<Season> {
    let count = |season: &Value, key: &str| season["statistics"][key].as_i64().unwrap_or(0);
    let list = about["seasons"].as_array().into_iter().flatten().filter(|season| {
        let all = count(season, "totalEpisodeCount");
        count(season, "episodeFileCount") == 0 && all > 0 && count(season, "episodeCount") == all
    });
    let list = list.filter_map(|season| {
        Some(Season {
            number: season["seasonNumber"].as_i64()?,
            episodes: count(season, "totalEpisodeCount"),
        })
    });
    list.filter(|season| wanted.contains(&season.number))
        .take(MOST_SEASONS)
        .collect()
}

fn get_one(sonarr: &Server, prowlarr: &Server, show: i64, name: &str, season: &Season) -> bool {
    offers(sonarr, prowlarr, show, name, season)
        .iter()
        .any(|one| offer(sonarr, show, one))
}

/// the best ones first
fn offers(sonarr: &Server, prowlarr: &Server, show: i64, name: &str, season: &Season) -> Vec<Value> {
    let words = format!("{} S{:02}", name.split(" (").next().unwrap_or(name), season.number);
    let found = match read(
        prowlarr,
        &format!("/api/v1/search?type=search&limit=100&query={}", escape(&words)),
    ) {
        Ok(found) => found,
        Err(why) => {
            crate::log::write(&format!("whole seasons weren't looked for: {why}"));
            return Vec::new();
        }
    };
    let mut good: Vec<&Value> = found
        .as_array()
        .into_iter()
        .flatten()
        .filter(|one| may_be(one, season.number))
        .collect();
    good.sort_by_key(|one| std::cmp::Reverse(one["seeders"].as_i64()));
    good.truncate(LOOKED_AT);
    let mut offers: Vec<(i64, &Value)> = good
        .into_iter()
        .filter_map(|one| {
            let about = read(
                sonarr,
                &format!("/api/v3/parse?title={}", escape(one["title"].as_str()?)),
            )
            .ok()?;
            is_season(&about, show, season.number).then(|| (worth(one, &about, season.episodes), one))
        })
        .collect();
    offers.sort_by_key(|(worth, _)| std::cmp::Reverse(*worth));
    offers.into_iter().take(OFFERED).map(|(_, one)| one.clone()).collect()
}

/// what can be told from a name alone, before sonarr is asked about it
fn may_be(one: &Value, season: i64) -> bool {
    let title = one["title"].as_str().unwrap_or_default();
    let lower = title.to_lowercase();
    let named = [
        format!("s{season:02}"),
        format!("s{season} "),
        format!("season {season}"),
    ]
    .iter()
    .any(|word| lower.contains(word));
    named
        && one["protocol"] != "usenet"
        && one["seeders"].as_i64().unwrap_or(0) >= LEAST_SHARED
        && !BUNDLE.is_match(title)
}

fn is_season(about: &Value, show: i64, season: i64) -> bool {
    let read = &about["parsedEpisodeInfo"];
    about["series"]["id"] == show
        && read["seasonNumber"] == season
        && read["fullSeason"] == true
        && read["isMultiSeason"] != true
        && read["isPartialSeason"] != true
}

/// sharp, with both languages and well shared. many tvs can't play av1, and exact copies of discs are only large
fn worth(one: &Value, about: &Value, episodes: i64) -> i64 {
    let title = one["title"].as_str().unwrap_or_default();
    let lower = title.to_lowercase();
    let lines = about["parsedEpisodeInfo"]["quality"]["quality"]["resolution"]
        .as_i64()
        .unwrap_or(0);
    let mut worth = one["seeders"].as_i64().unwrap_or(0).min(60) + lines / 20;
    if BOTH.is_match(title) {
        worth += 40;
    }
    if lower.contains("av1") {
        worth -= 100;
    }
    if lower.contains("remux") || one["size"].as_f64().unwrap_or(0.0) / episodes.max(1) as f64 > LARGE {
        worth -= 80;
    }
    worth
}

/// true: it is being downloaded
fn offer(sonarr: &Server, show: i64, one: &Value) -> bool {
    // some sites only give a magnet, and that address leads to it just as well
    let Some(address) = [&one["downloadUrl"], &one["magnetUrl"]]
        .into_iter()
        .find_map(|address| address.as_str().filter(|text| !text.is_empty()))
    else {
        return false;
    };
    let key = if address.starts_with("magnet:") {
        "magnetUrl"
    } else {
        "downloadUrl"
    };
    let mut wish = json!({"title": one["title"], "protocol": "torrent", "publishDate": one["publishDate"],
        "size": one["size"], "seeders": one["seeders"], "indexer": one["indexer"]});
    wish[key] = address.into();
    let answer = sonarr.call("POST", "/api/v3/release/push", Some(&wish.to_string()));
    let answer: Value = answer
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let answer = answer.get(0).unwrap_or(&answer);
    // it says yes before it tried, so what it did afterwards counts
    answer["approved"] == true
        && read(
            sonarr,
            &format!("/api/v3/history/series?seriesId={show}&eventType=grabbed"),
        )
        .is_ok_and(|list| {
            list.as_array()
                .into_iter()
                .flatten()
                .any(|past| past["sourceTitle"] == one["title"])
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn copy(title: &str, seeders: i64, size: f64) -> Value {
        json!({"title": title, "seeders": seeders, "size": size, "protocol": "torrent"})
    }

    #[test]
    fn bundles_and_halves_are_no_season() {
        for (title, good) in [
            (
                "Attack on Titan (2013) Season 1 S01 (1080p BluRay x265 10 bit SDR AAC 5.1) [WeSLeY]",
                true,
            ),
            (
                "Attack on Titan (Season 1 Complete) BluRay 1080p HD [Dual Audio with Eng-Subs]",
                true,
            ),
            (
                "[TatakaeFuniSubs] Attack on Titan S01-04 (BD 1080p) [Dual Audio]",
                false,
            ),
            ("Attack On Titan Season 1 to 4 OVA Hybrid BD 1080p", false),
            ("[Trix] Shingeki no Kyojin (Complete Series + OVAs) S01", false),
            ("Shingeki no Kyojin (Season 1 Part 2) [1080p]", false),
            ("Attack on Titan S02 1080p", false),
        ] {
            assert_eq!(may_be(&copy(title, 50, 1.0), 1), good, "{title}");
        }
        assert!(!may_be(&copy("Attack on Titan S01 1080p", 1, 1.0), 1));
        assert!(may_be(
            &copy(
                "[Maximus] Attack on Titan S03 (2018/19) [BluRay 1080p Dual Audio Eng AC3 5.1 + Jap AAC]",
                70,
                1.0
            ),
            3
        ));
    }

    #[test]
    fn what_everybody_can_play_comes_first() {
        let about = json!({"parsedEpisodeInfo": {"quality": {"quality": {"resolution": 1080}}}});
        let worth = |title: &str, seeders: i64, size: f64| worth(&copy(title, seeders, size), &about, 12);
        let best = worth("Show S02 BluRay 1080p x265 Dual Audio", 67, 20e9);
        assert!(best > worth("Show S02 BD 1080p AV1 Multi-Audio", 800, 7e9));
        assert!(best > worth("Show S02 Bluray REMUX 1080p Eng+Jap", 60, 150e9));
        assert!(best > worth("Show S02 1080p", 60, 20e9));
    }

    #[test]
    fn only_finished_seasons_nothing_is_here_of() {
        let season = |number: i64, files: i64, out: i64, all: i64| {
            json!({"seasonNumber": number,
            "statistics": {"episodeFileCount": files, "episodeCount": out, "totalEpisodeCount": all}})
        };
        let about =
            json!({"seasons": [season(0, 0, 3, 3), season(1, 0, 25, 25), season(2, 4, 12, 12), season(3, 0, 5, 12)]});
        assert_eq!(
            seasons(&about, &[1, 2, 3])
                .iter()
                .map(|one| one.number)
                .collect::<Vec<_>>(),
            [1]
        );
    }

    #[test]
    #[ignore = "asks real programs: ATLAS_SONARR and ATLAS_PROWLARR as address|key, ATLAS_SHOW as \
        number|name|season|episodes"]
    fn what_would_be_offered() {
        let parts = |name: &str| {
            std::env::var(name)
                .unwrap()
                .split('|')
                .map(str::to_string)
                .collect::<Vec<_>>()
        };
        let server = |name: &str| Server {
            address: parts(name)[0].clone(),
            key: parts(name)[1].clone(),
            ..Server::default()
        };
        let show = parts("ATLAS_SHOW");
        let season = Season {
            number: show[2].parse().unwrap(),
            episodes: show[3].parse().unwrap(),
        };
        for one in offers(
            &server("ATLAS_SONARR"),
            &server("ATLAS_PROWLARR"),
            show[0].parse().unwrap(),
            &show[1],
            &season,
        ) {
            println!(
                "{} shared by {}, {:.1} GB",
                one["title"],
                one["seeders"],
                one["size"].as_f64().unwrap_or(0.0) / 1e9
            );
        }
    }

    #[test]
    fn sonarr_has_to_see_the_same_season() {
        let about = |full: bool, multi: bool| {
            json!({"series": {"id": 22}, "parsedEpisodeInfo": {"seasonNumber": 2,
            "fullSeason": full, "isMultiSeason": multi}})
        };
        assert!(is_season(&about(true, false), 22, 2));
        assert!(
            !is_season(&about(true, true), 22, 2)
                && !is_season(&about(false, false), 22, 2)
                && !is_season(&about(true, false), 22, 3)
                && !is_season(&about(true, false), 7, 2)
        );
    }
}
