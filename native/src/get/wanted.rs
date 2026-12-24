//! one title that is wanted: how far it is in words, and how it is kept so a restart doesn't forget it
use super::again;
use crate::library::{Item, Kind, now};
use serde_json::{Value, json};

/// a season and one of its episodes. 0 as the episode: the whole season
pub type Part = (i64, i64);

#[derive(Clone, Debug, PartialEq)]
pub enum Stage {
    /// waits until the person connected the vpn with this name; true: they may also go without
    Vpn(String, bool),
    Starting,
    /// how many episodes were looked for already and how many there are; 0 of 0 until that is known, and for films
    Searching(usize, usize),
    /// how far, from 0 to 1, the seconds left when known, and the bytes of all of it
    Downloading(f32, Option<u64>, f64),
    Adding,
    /// nobody has it now, so it is looked for again at this time; and why it wasn't found
    Waiting(f64, Why),
    /// there is nothing on this pc to download with
    NotSetUp,
    Failed(String),
    /// atlas on a nas gets it: what it says about that, and how far it is
    Far(String, Option<f32>),
    Done,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Why {
    Nowhere,
    /// it was found, but nobody sends it
    NotShared,
    /// the sites or the programs didn't answer
    NoAnswer,
}

impl Stage {
    /// closing now would interrupt it
    pub fn busy(&self) -> bool {
        matches!(
            self,
            Self::Vpn(..) | Self::Starting | Self::Searching(..) | Self::Downloading(..) | Self::Adding | Self::Far(..)
        )
    }

    pub fn words(&self) -> String {
        match self {
            Self::Vpn(name, _) if name == crate::vpn::PRIVATE => {
                "The VPN for downloads isn't connecting. Atlas keeps trying.".into()
            }
            Self::Vpn(name, _) if name == crate::vpn::NONE => {
                "Set up a VPN first, so nobody can see what you download.".into()
            }
            Self::Vpn(name, _) => format!("Connect {name} and this starts by itself."),
            Self::Starting => "Getting ready\u{2026}".into(),
            Self::Searching(done, all) if *done > 0 => {
                format!("Looking for it. {done} of {all} episodes checked so far.")
            }
            Self::Searching(..) => "Looking for it\u{2026}".into(),
            Self::Downloading(share, left, size) => {
                let left = match left {
                    Some(seconds) if *seconds >= 5400 => format!(" · about {} hours left", (seconds + 1800) / 3600),
                    Some(seconds) if *seconds >= 90 => format!(" · about {} minutes left", (seconds + 30) / 60),
                    Some(_) => " · almost there".into(),
                    None => String::new(),
                };
                let of = if *size > 0.0 {
                    format!(" of {}", crate::weight::exact(*size))
                } else {
                    String::new()
                };
                format!("Downloading {}%{of}{left}", (share * 100.0) as i32)
            }
            Self::Adding => "Adding it to your library\u{2026}".into(),
            Self::Waiting(_, why) => match why {
                Why::Nowhere => "In the queue. Nobody has it yet, so Atlas keeps looking.",
                Why::NotShared => "In the queue. Nobody is sharing it right now, so Atlas keeps looking.",
                Why::NoAnswer => "In the queue. The download sites didn't answer, so Atlas tries again later.",
            }
            .into(),
            Self::NotSetUp => "Atlas needs a few free programs to download things.".into(),
            Self::Failed(why) => why.clone(),
            Self::Far(words, _) => words.clone(),
            Self::Done => "Ready to watch".into(),
        }
    }
}

/// what sonarr looked for before it was asked for more of a show, so a cancelled request leaves nothing behind
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Before {
    /// it didn't know the show at all
    pub(super) new: bool,
    pub(super) monitored: bool,
    /// new seasons were wanted by themselves
    pub(super) news: bool,
    /// how good its episodes should be; 0 when that isn't known
    pub(super) profile: i64,
    pub(super) seasons: Vec<i64>,
    pub(super) episodes: Vec<i64>,
}

#[derive(Clone, Debug)]
pub struct Wanted {
    pub item: Item,
    pub stage: Stage,
    pub all: bool,
    /// only these, when there are any
    pub parts: Vec<Part>,
    /// the lines the picture should have; 0 leaves it to what the other titles have
    pub size: i64,
    /// its number in sonarr or radarr; 0 until it is asked for
    pub(super) number: i64,
    pub(super) since: f64,
    pub(super) moved: f64,
    /// how often it was looked for without finding it
    pub(super) tries: usize,
    /// it has a number already but is to be looked for once more
    pub(super) again: bool,
    /// what was last seen downloading: numbers of episodes, or of the film. it isn't finished before these are here
    pub(super) coming: Vec<i64>,
    /// only for shows, and only once sonarr was asked
    pub(super) before: Option<Before>,
    /// the picked parts that were on their way when all of the show was asked for
    pub(super) earlier: Option<Box<Wanted>>,
}

impl Wanted {
    /// one that atlas on a nas is getting. asked: somebody else still has to allow it
    pub fn far(row: &Value, asked: bool) -> Option<Self> {
        let text = |key: &str| row[key].as_str().unwrap_or_default().to_string();
        let name = text("name");
        let item = Item {
            id: text("id"),
            imdb: text("id"),
            kind: if row["kind"] == "movie" {
                Kind::Movie
            } else {
                Kind::Series
            },
            missing: true,
            sort_name: name.to_lowercase(),
            name,
            year: row["year"].as_i64().unwrap_or(0),
            overview: text("overview"),
            rating: row["rating"].as_f64().unwrap_or(0.0),
            seasons: row["seasons"].as_i64().unwrap_or(0),
            art: text("art"),
            wide_art: text("art"),
            ..Item::default()
        };
        let words = if asked {
            "Asked for. Somebody has to allow it first.".into()
        } else {
            text("words")
        };
        (!item.id.is_empty()).then(|| Self {
            item,
            stage: Stage::Far(words, row["share"].as_f64().map(|share| share as f32)),
            all: row["all"] == true,
            parts: parts(&row["parts"]),
            size: row["size"].as_i64().unwrap_or(0),
            number: 0,
            since: now(),
            moved: now(),
            tries: 0,
            again: false,
            coming: Vec::new(),
            before: None,
            earlier: None,
        })
    }

    pub(super) fn wait(&mut self, why: Why) {
        self.stage = Stage::Waiting(now() + again(self.tries), why);
        self.tries += 1;
    }
}

pub(super) fn to_file(one: &Wanted) -> Value {
    let next = if let Stage::Waiting(at, _) = one.stage {
        Some(at)
    } else {
        None
    };
    json!({
        "id": one.item.id,
        "film": one.item.kind == Kind::Movie,
        "name": one.item.name,
        "year": one.item.year,
        "anime": one.item.anime,
        "art": one.item.art,
        "overview": one.item.overview,
        "all": one.all,
        "parts": one.parts,
        "size": one.size,
        "number": one.number,
        "busy": one.stage.busy(),
        "tries": one.tries,
        "next": next,
        "coming": one.coming,
        "before": one.before.as_ref().map(before_to_file),
        "earlier": one.earlier.as_deref().map(to_file),
    })
}

fn before_to_file(before: &Before) -> Value {
    json!({
        "new": before.new,
        "monitored": before.monitored,
        "news": before.news,
        "profile": before.profile,
        "seasons": before.seasons,
        "episodes": before.episodes,
    })
}

fn list(kept: &Value) -> Vec<i64> {
    kept.as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_i64)
        .collect()
}

fn before_from_file(kept: &Value) -> Option<Before> {
    kept.is_object().then(|| Before {
        new: kept["new"] == true,
        monitored: kept["monitored"] == true,
        news: kept["news"] == true,
        profile: kept["profile"].as_i64().unwrap_or(0),
        seasons: list(&kept["seasons"]),
        episodes: list(&kept["episodes"]),
    })
}

/// [[season, episode], ...]
pub fn parts(list: &Value) -> Vec<Part> {
    list.as_array()
        .into_iter()
        .flatten()
        .filter_map(|part| Some((part[0].as_i64()?, part[1].as_i64()?)))
        .collect()
}

pub(super) fn from_file(kept: &Value) -> Option<Wanted> {
    let text = |key: &str| kept[key].as_str().unwrap_or_default().to_string();
    let name = text("name");
    let item = Item {
        id: text("id"),
        kind: if kept["film"] == true {
            Kind::Movie
        } else {
            Kind::Series
        },
        missing: true,
        anime: kept["anime"] == true,
        sort_name: name.to_lowercase(),
        name,
        year: kept["year"].as_i64().unwrap_or(0),
        overview: text("overview"),
        art: text("art"),
        wide_art: text("art"),
        ..Item::default()
    };
    let next = kept["next"].as_f64();
    // one that failed for another reason isn't tried again by itself
    ((kept["busy"] == true || next.is_some()) && !item.id.is_empty()).then(|| Wanted {
        item,
        stage: next.map_or(Stage::Starting, |at| Stage::Waiting(at, Why::Nowhere)),
        all: kept["all"] == true,
        parts: parts(&kept["parts"]),
        size: kept["size"].as_i64().unwrap_or(0),
        number: kept["number"].as_i64().unwrap_or(0),
        since: now(),
        moved: now(),
        tries: kept["tries"].as_u64().unwrap_or(0) as usize,
        again: false,
        coming: list(&kept["coming"]),
        before: before_from_file(&kept["before"]),
        earlier: from_file(&kept["earlier"]).map(Box::new),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::get::following::is_searched;

    #[test]
    fn a_restart_does_not_forget_what_cancelling_goes_back_to() {
        let mut one = from_file(&json!({"id": "tt1", "name": "Show", "busy": true, "all": true})).unwrap();
        assert!(one.before.is_none() && one.earlier.is_none());
        one.before = Some(Before {
            monitored: true,
            profile: 4,
            seasons: vec![23],
            episodes: vec![7, 8],
            ..Before::default()
        });
        one.earlier = from_file(&json!({"id": "tt1", "name": "Show", "busy": true, "parts": [[23, 0]], "number": 6}))
            .map(Box::new);
        let again = from_file(&to_file(&one)).unwrap();
        assert_eq!(again.before, one.before);
        assert_eq!(
            again.earlier.map(|one| (one.parts, one.number)),
            Some((vec![(23, 0)], 6))
        );
    }

    #[test]
    fn what_waits_is_kept_and_what_failed_is_not() {
        let kept =
            json!({"id": "tt1", "film": true, "name": "Heat", "busy": false, "tries": 2, "next": 5000.0, "number": 7});
        let one = from_file(&kept).unwrap();
        assert_eq!(
            (one.stage.clone(), one.tries, one.number),
            (Stage::Waiting(5000.0, Why::Nowhere), 2, 7)
        );
        assert!(!one.stage.busy());
        assert_eq!(to_file(&one)["next"], 5000.0);
        assert!(from_file(&json!({"id": "tt1", "film": true, "name": "Heat", "busy": false})).is_none());
        assert_eq!((again(0), again(2), again(50)), (3600.0, 21_600.0, 43_200.0));
    }

    #[test]
    fn a_long_search_is_noticed() {
        let commands = json!([
            {"name": "MissingEpisodeSearch", "status": "started", "body": {"seriesId": 22}},
            {"name": "EpisodeSearch", "status": "queued", "body": {"episodeIds": [5, 6]}},
            {"name": "SeriesSearch", "status": "completed", "body": {"seriesId": 30}},
            {"name": "RefreshSeries", "status": "started", "body": {"seriesId": 31}},
            {"name": "MoviesSearch", "status": "started", "body": {"movieIds": [7]}},
        ]);
        assert!(
            is_searched(&commands, false, 22, &[])
                && is_searched(&commands, false, 40, &[6])
                && is_searched(&commands, true, 7, &[])
        );
        assert!(
            !is_searched(&commands, false, 30, &[])
                && !is_searched(&commands, false, 31, &[])
                && !is_searched(&commands, true, 22, &[])
                && !is_searched(&commands, false, 7, &[8])
        );
        assert_eq!(
            Stage::Searching(19, 89).words(),
            "Looking for it. 19 of 89 episodes checked so far."
        );
        assert_eq!(Stage::Searching(0, 89).words(), "Looking for it\u{2026}");
    }
}
