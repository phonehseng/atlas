//! tells the download programs that a title was deleted, so it isn't fetched again, and takes its finished download
//! away: that is a second copy of the film, and without this deleting would free nothing
use crate::get::{Part, holds, read};
use crate::http::Server;
use serde_json::{Value, json};
use std::collections::HashSet;

/// what was deleted, by whatever is known about it
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Gone {
    pub film: bool,
    /// its file, or one of them
    pub path: String,
    pub imdb: String,
    /// a film's number at tmdb, a show's at tvdb. 0: not known
    pub number: i64,
    /// only this episode of the show
    pub part: Option<Part>,
}

impl Gone {
    pub fn to_file(&self) -> Value {
        json!({"film": self.film, "path": self.path, "imdb": self.imdb, "number": self.number, "part": self.part})
    }

    pub fn from_file(kept: &Value) -> Self {
        let text = |key: &str| kept[key].as_str().unwrap_or_default().to_string();
        let part = kept["part"][0].as_i64().zip(kept["part"][1].as_i64());
        Self {
            film: kept["film"] == true,
            path: text("path"),
            imdb: text("imdb"),
            number: kept["number"].as_i64().unwrap_or(0),
            part,
        }
    }

    fn is(&self, title: &Value) -> bool {
        let number = &title[if self.film { "tmdbId" } else { "tvdbId" }];
        self.number > 0 && *number == self.number
            || !self.imdb.is_empty() && title["imdbId"] == *self.imdb
            || title["path"].as_str().is_some_and(|folder| inside(&self.path, folder))
    }
}

/// a file in this folder. windows doesn't care about capitals and takes both slashes
fn inside(file: &str, folder: &str) -> bool {
    let plain = |text: &str| text.replace('\\', "/").to_lowercase();
    let folder = plain(folder);
    let folder = folder.trim_end_matches('/');
    !folder.is_empty()
        && plain(file)
            .strip_prefix(folder)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// the title as radarr or sonarr has it
pub fn known(server: &Server, gone: &Gone) -> Result<Option<Value>, String> {
    let titles = read(server, if gone.film { "/api/v3/movie" } else { "/api/v3/series" })?;
    Ok(titles
        .as_array()
        .into_iter()
        .flatten()
        .find(|title| gone.is(title))
        .cloned())
}

/// `files`: they are still there and go too, into the program's own bin if it has one. false: it doesn't know this
/// title
pub fn remove(server: &Server, torrents: Option<&Server>, gone: &Gone, files: bool) -> Result<bool, String> {
    let Some(title) = known(server, gone)? else {
        return Ok(false);
    };
    let id = &title["id"];
    let history = read(
        server,
        &if gone.film {
            format!("/api/v3/history/movie?movieId={id}")
        } else {
            format!("/api/v3/history/series?seriesId={id}")
        },
    )?;
    let mut going: HashSet<i64> = HashSet::new();
    if let Some(part) = gone.part {
        let episodes = read(server, &format!("/api/v3/episode?seriesId={id}"))?;
        let episodes: Vec<&Value> = episodes
            .as_array()
            .into_iter()
            .flatten()
            .filter(|episode| holds(&[part], episode))
            .collect();
        going = episodes.iter().filter_map(|episode| episode["id"].as_i64()).collect();
        server.call(
            "PUT",
            "/api/v3/episode/monitor",
            Some(&json!({"episodeIds": going, "monitored": false}).to_string()),
        )?;
        for file in episodes
            .iter()
            .filter_map(|episode| episode["episodeFileId"].as_i64())
            .filter(|file| files && *file > 0)
        {
            server.call("DELETE", &format!("/api/v3/episodefile/{file}"), None)?;
        }
    } else {
        server.call(
            "DELETE",
            &format!(
                "/api/v3/{}/{id}?deleteFiles={files}",
                if gone.film { "movie" } else { "series" }
            ),
            None,
        )?;
    }
    let old = downloads(&history, gone.part.map(|_| &going));
    if let Some(torrents) = torrents.filter(|_| !old.is_empty()) {
        torrents.form(
            "/api/v2/torrents/delete",
            &format!("hashes={}&deleteFiles=true", old.join("|")),
        )?;
    }
    Ok(true)
}

/// the downloads this came from. one with other episodes in it stays, because those are still here
fn downloads(history: &Value, only: Option<&HashSet<i64>>) -> Vec<String> {
    let records: Vec<(&str, i64)> = history
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|one| Some((one["downloadId"].as_str()?, one["episodeId"].as_i64().unwrap_or(0))))
        .collect();
    let mut ids: Vec<String> = records
        .iter()
        // what goes into a request is only ever a torrent's own number
        .filter(|(id, _)| id.len() >= 40 && id.bytes().all(|b| b.is_ascii_hexdigit()))
        .filter(|(id, _)| {
            only.is_none_or(|only| {
                records
                    .iter()
                    .filter(|(other, _)| other == id)
                    .all(|(_, episode)| only.contains(episode))
            })
        })
        .map(|(id, _)| id.to_lowercase())
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_title_a_file_belongs_to() {
        let film = json!({"path": "D:\\Media\\Up (2009)", "tmdbId": 14160, "imdbId": "tt1049413"});
        let by = |gone: Gone| Gone { film: true, ..gone }.is(&film);
        assert!(by(Gone {
            path: "d:/media/up (2009)/Up.mkv".into(),
            ..Gone::default()
        }));
        assert!(!by(Gone {
            path: "D:\\Media\\Up (2009) 2\\Up.mkv".into(),
            ..Gone::default()
        }));
        assert!(
            by(Gone {
                number: 14160,
                ..Gone::default()
            }) && by(Gone {
                imdb: "tt1049413".into(),
                ..Gone::default()
            })
        );
        assert!(!by(Gone::default()) && !Gone::default().is(&json!({"path": "", "imdbId": "", "tvdbId": 0})));
    }

    #[test]
    fn a_whole_season_isnt_deleted_with_one_episode() {
        let (pack, single) = ("A".repeat(40), "b".repeat(40));
        let history = json!([{"downloadId": pack, "episodeId": 1}, {"downloadId": pack, "episodeId": 2},
            {"downloadId": single, "episodeId": 1}, {"downloadId": "x&y", "episodeId": 1}]);
        assert_eq!(downloads(&history, Some(&HashSet::from([1]))), [single.clone()]);
        assert_eq!(
            downloads(&history, Some(&HashSet::from([1, 2]))),
            [pack.to_lowercase(), single.clone()]
        );
        assert_eq!(downloads(&history, None).len(), 2);
    }

    #[test]
    fn is_remembered_until_the_programs_run() {
        let one = Gone {
            path: "D:\\a.mkv".into(),
            number: 5,
            part: Some((2, 3)),
            ..Gone::default()
        };
        assert_eq!(Gone::from_file(&one.to_file()), one);
    }
}
