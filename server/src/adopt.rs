//! tells radarr and sonarr about films and shows that were put into their folders by hand. without that they don't know
//! that a title is here, and would download it a second time when somebody asks for it
use crate::helpers::Helpers;
use crate::http::{Server, escape};
use crate::lookup::simple;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;

/// somebody may be copying a whole collection, so it looks again every now and then
const EVERY: Duration = Duration::from_secs(1800);
/// a program that doesn't answer is often only starting
const SOON: Duration = Duration::from_secs(60);

pub fn start() {
    std::thread::spawn(|| {
        // what wasn't recognised once is only said once
        let mut unknown = HashSet::new();
        loop {
            let helpers = Helpers::find(Path::new(""), true);
            let mut next = EVERY;
            for film in [true, false] {
                let Some(server) = helpers.server(if film { "radarr" } else { "sonarr" }) else {
                    continue;
                };
                if let Err(why) = look(server, film, &mut unknown) {
                    next = SOON;
                    crate::log::write(&format!(
                        "the {} that are here weren't looked at: {why}",
                        if film { "films" } else { "shows" }
                    ));
                }
            }
            std::thread::sleep(next);
        }
    });
}

fn look(server: &Server, film: bool, unknown: &mut HashSet<String>) -> Result<(), String> {
    let kind = if film { "movie" } else { "series" };
    let read = |path: &str| crate::get::read(server, path);
    let list = |value: Value| value.as_array().cloned().unwrap_or_default();
    let known = list(read(&format!("/api/v3/{kind}"))?);
    let number = if film { "tmdbId" } else { "tvdbId" };
    let mut have: HashSet<i64> = known.iter().filter_map(|one| one[number].as_i64()).collect();
    let profiles = read("/api/v3/qualityprofile")?;
    for root in list(read("/api/v3/rootfolder")?) {
        let anime = root["path"]
            .as_str()
            .unwrap_or_default()
            .to_lowercase()
            .contains("anime");
        for folder in list(root["unmappedFolders"].clone()) {
            let (Some(name), Some(path)) = (folder["name"].as_str(), folder["path"].as_str()) else {
                continue;
            };
            // folders with a dot are for programs, like the bin and unfinished copies
            if name.starts_with('.') || unknown.contains(path) {
                continue;
            }
            let label = Label::of(name);
            let found = list(read(&format!(
                "/api/v3/{kind}/lookup?term={}",
                escape(&label.term(film))
            ))?);
            let Some(title) = label.choose(&found, number, anime) else {
                crate::log::write(&format!(
                    "{name} isn't recognised, so it can't be told apart from something that isn't here"
                ));
                unknown.insert(path.to_string());
                continue;
            };
            if !have.insert(title[number].as_i64().unwrap_or(0)) {
                unknown.insert(path.to_string()); // a second folder of a title it has
                continue;
            }
            let Some((profile, _)) = crate::get::usual(&json!(known), &profiles, &json!([root]), anime) else {
                return Err("it has no quality yet".into());
            };
            let new = entry(title, film, anime, path, profile);
            server.call("POST", &format!("/api/v3/{kind}"), Some(&new.to_string()))?;
            crate::log::write(&format!(
                "{} was here already, and is known now",
                new["title"].as_str().unwrap_or(name)
            ));
        }
    }
    Ok(())
}

/// nothing is searched for: this only says that it is here
fn entry(title: &Value, film: bool, anime: bool, path: &str, profile: i64) -> Value {
    let mut new = title.clone();
    new["path"] = path.into();
    new["qualityProfileId"] = profile.into();
    // better versions of anime often have only the japanese sound, so what somebody chose themselves stays
    new["monitored"] = (!anime).into();
    if film {
        new["minimumAvailability"] = "released".into();
        new["addOptions"] = json!({"searchForMovie": false});
    } else {
        new["seasonFolder"] = true.into();
        new["monitorNewItems"] = "none".into();
        let is_anime = title["genres"]
            .as_array()
            .is_some_and(|genres| genres.iter().any(|genre| genre == "Anime"));
        new["seriesType"] = if is_anime { "anime" } else { "standard" }.into();
        new["addOptions"] = json!({"monitor": if anime { "none" } else { "existing" },
            "searchForMissingEpisodes": false, "searchForCutoffUnmetEpisodes": false});
    }
    new
}

/// what the name of a folder says: "Dune (2021) [tmdbid-438631]"
#[derive(Debug, PartialEq)]
struct Label {
    name: String,
    year: i64,
    /// the number of the title, and which catalogue it is from
    number: Option<(String, String)>,
}

impl Label {
    fn of(folder: &str) -> Self {
        let number = ["tmdb", "tvdb", "imdb"].iter().find_map(|site| {
            let rest = &folder[folder
                .find(&format!("{site}id-"))
                .or_else(|| folder.find(&format!("{site}-")))?..];
            let number: String = rest
                .split_once('-')?
                .1
                .chars()
                .take_while(|one| one.is_ascii_alphanumeric())
                .collect();
            (!number.is_empty()).then(|| (site.to_string(), number))
        });
        // what comes after the first bracket is about the title. one at the start is who shared it
        let mut rest = folder.trim();
        while rest.starts_with('[') {
            rest = rest.split_once(']').map_or("", |(_, rest)| rest.trim());
        }
        let name = rest
            .split(['(', '['])
            .next()
            .unwrap_or_default()
            .trim()
            .replace(" - ", " ");
        let year = rest
            .split_once('(')
            .and_then(|(_, rest)| rest.get(..4)?.parse().ok())
            .unwrap_or(0);
        Self { name, year, number }
    }

    fn term(&self, film: bool) -> String {
        match &self.number {
            Some((site, number)) if site != if film { "tvdb" } else { "tmdb" } => format!("{site}:{number}"),
            _ => self.name.clone(),
        }
    }

    /// only one that is certain. two shows may have the same name, and the wrong one would be worse than none
    fn choose<'a>(&self, found: &'a [Value], number: &str, anime: bool) -> Option<&'a Value> {
        if let Some((site, wanted)) = &self.number {
            let same = |one: &&Value| match site.as_str() {
                "imdb" => one["imdbId"] == wanted.as_str(),
                _ => {
                    number.starts_with(site) && one[number].as_i64().is_some_and(|number| number.to_string() == *wanted)
                }
            };
            if let Some(one) = found.iter().find(same) {
                return Some(one);
            }
        }
        // a catalogue adds the year to a name that others have too
        let bare = |one: &Value| {
            let title = one["title"].as_str().unwrap_or_default();
            simple(
                title
                    .rsplit_once(" (")
                    .filter(|(_, end)| end.trim_end_matches(')').parse::<i64>().is_ok())
                    .map_or(title, |(name, _)| name),
            )
        };
        let mut same: Vec<&Value> = found.iter().filter(|one| bare(one) == simple(&self.name)).collect();
        if self.year > 0 {
            same.retain(|one| one["year"].as_i64().is_some_and(|year| (year - self.year).abs() <= 1));
        }
        if same.len() > 1 && anime {
            same.retain(|one| {
                one["genres"]
                    .as_array()
                    .is_some_and(|genres| genres.iter().any(|genre| genre == "Anime"))
            });
        }
        if same.len() == 1 { same.pop() } else { None }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_names_of_folders() {
        let label = |name: &str, year: i64, number: Option<(&str, &str)>| Label {
            name: name.into(),
            year,
            number: number.map(|(a, b)| (a.into(), b.into())),
        };
        assert_eq!(
            Label::of("Dune - Part Two (2024) [tmdbid-693134]"),
            label("Dune Part Two", 2024, Some(("tmdb", "693134")))
        );
        assert_eq!(
            Label::of("Grey's Anatomy (2005) [tvdbid-73762]"),
            label("Grey's Anatomy", 2005, Some(("tvdb", "73762")))
        );
        assert_eq!(
            Label::of("Heat (1995) {imdb-tt0113277}"),
            label("Heat", 1995, Some(("imdb", "tt0113277")))
        );
        assert_eq!(
            Label::of("Avatar - The Last Airbender (2005 - 2008) [1080p]"),
            label("Avatar The Last Airbender", 2005, None)
        );
        assert_eq!(
            Label::of("[Anime Time] JoJo's Bizarre Adventure (S01-05) [BD]"),
            label("JoJo's Bizarre Adventure", 0, None)
        );
        assert_eq!(Label::of("Cowboy Bebop"), label("Cowboy Bebop", 0, None));
        assert_eq!(Label::of("Dune (2021) [tmdbid-438631]").term(true), "tmdb:438631");
        assert_eq!(Label::of("Dune (2021) [tmdbid-438631]").term(false), "Dune");
    }

    #[test]
    fn only_takes_what_is_certain() {
        let show = |name: &str, year: i64, number: i64, genre: &str| {
            json!({"title": name, "year": year,
            "tvdbId": number, "genres": [genre]})
        };
        let found = [
            show("Cowboy Bebop", 1998, 1, "Anime"),
            show("Cowboy Bebop (2021)", 2021, 2, "Drama"),
            show("Cowboy", 1957, 3, "Western"),
        ];
        let choose = |folder: &str, anime: bool| {
            Label::of(folder)
                .choose(&found, "tvdbId", anime)
                .map(|one| one["tvdbId"].as_i64().unwrap())
        };
        assert_eq!(choose("Cowboy Bebop", true), Some(1));
        assert_eq!(choose("Cowboy Bebop", false), None);
        assert_eq!(choose("Cowboy Bebop (2021)", false), Some(2));
        assert_eq!(choose("Anything [tvdbid-3]", false), Some(3));
        assert_eq!(choose("Space Dandy", true), None);
    }

    #[test]
    fn what_is_adopted_is_not_searched_for() {
        let film = entry(
            &json!({"title": "Dune", "tmdbId": 438631}),
            true,
            false,
            "/films/Dune",
            4,
        );
        assert!(
            film["addOptions"]["searchForMovie"] == false && film["monitored"] == true && film["path"] == "/films/Dune"
        );
        let show = entry(
            &json!({"title": "The Boys", "genres": ["Action"]}),
            false,
            true,
            "/anime/The Boys",
            4,
        );
        assert!(
            show["monitored"] == false && show["seriesType"] == "standard" && show["addOptions"]["monitor"] == "none"
        );
        assert!(show["addOptions"]["searchForMissingEpisodes"] == false && show["monitorNewItems"] == "none");
    }
}
