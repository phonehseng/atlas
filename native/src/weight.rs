//! how much room a download will take, guessed before it is got. nobody knows it until a copy is found, so it is a
//! range
use crate::library::{Item, Kind};
use serde_json::{Value, json};

/// gigabytes for an hour, from good copies as they are shared: the small ones and the large ones, for 720p, 1080p and
/// 4k
const FILM: [(f64, f64); 3] = [(1.0, 2.5), (2.0, 6.0), (10.0, 30.0)];
const SHOW: [(f64, f64); 3] = [(0.6, 1.5), (0.8, 3.0), (5.0, 12.0)];
/// drawn pictures need less, and hardly any of them exist in 4k
const ANIME: [(f64, f64); 3] = [(0.5, 1.2), (1.0, 4.0), (1.0, 4.0)];
/// an episode the catalogue has no length for
const EPISODE: f64 = 45.0 * 60.0;
const ANIME_EPISODE: f64 = 24.0 * 60.0;

/// for an hour of this at a resolution
fn hourly(item: &Item, size: i64) -> (f64, f64) {
    let table = if item.kind == Kind::Movie {
        FILM
    } else if item.anime {
        ANIME
    } else {
        SHOW
    };
    match size {
        720 => table[0],
        1080 => table[1],
        _ => table[2],
    }
}

/// how many seconds one of it lasts: a film, or an ordinary episode. 0: a film nobody knows the length of
pub fn length(item: &Item) -> f64 {
    match item.kind {
        Kind::Movie => item.runtime,
        _ if item.each > 0.0 => item.each,
        _ if item.anime => ANIME_EPISODE,
        _ => EPISODE,
    }
}

/// "2 h 47 min", or "13 hours" for more than anybody watches at once
pub fn lasts(seconds: f64) -> String {
    let minutes = (seconds / 60.0).round() as i64;
    match (minutes / 60, minutes % 60) {
        (0, minutes) => format!("{minutes} min"),
        (hours, _) if hours >= 10 => format!("{:.0} hours", seconds / 3600.0),
        (hours, 0) => format!("{hours} h"),
        (hours, minutes) => format!("{hours} h {minutes} min"),
    }
}

/// "about 20 to 60 GB" for so many seconds of it. empty when it can't be told. 0 leaves the resolution open, so both
/// likely ones are told
pub fn words(item: &Item, size: i64, seconds: f64) -> String {
    if size == 0 {
        let (usual, sharp) = (words(item, 1080, seconds), words(item, 2160, seconds));
        return if usual == sharp {
            usual
        } else {
            format!("{usual} in 1080p or {} in 4K", sharp.trim_start_matches("about "))
        };
    }
    let long = seconds / 3600.0;
    if long <= 0.0 {
        return String::new();
    }
    let (least, most) = hourly(item, size);
    let (least, most) = (round(least * long), round(most * long));
    if least == most {
        format!("about {most} GB")
    } else {
        format!("about {least} to {most} GB")
    }
}

/// a guess shouldn't look exact
fn round(size: f64) -> f64 {
    let step = if size >= 100.0 {
        10.0
    } else if size >= 20.0 {
        5.0
    } else {
        1.0
    };
    ((size / step).round() * step).max(1.0)
}

/// for an hour of it at every choice, in gigabytes, for a page that adds up the episodes itself
#[cfg_attr(windows, allow(dead_code))]
pub fn table(item: &Item) -> Value {
    [720, 1080, 2160]
        .iter()
        .map(|size| {
            let (least, most) = hourly(item, *size);
            (size.to_string(), json!([least, most]))
        })
        .collect::<serde_json::Map<_, _>>()
        .into()
}

/// a size that is known: "13.8 GB", "740 MB"
pub fn exact(bytes: f64) -> String {
    if bytes >= 99.5e9 {
        format!("{:.0} GB", bytes / 1e9)
    } else if bytes >= 1e9 {
        format!("{:.1} GB", bytes / 1e9)
    } else {
        format!("{:.0} MB", bytes / 1e6)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_range_that_doesnt_look_exact() {
        let film = Item {
            kind: Kind::Movie,
            runtime: 7200.0,
            ..Item::default()
        };
        assert_eq!(words(&film, 2160, length(&film)), "about 20 to 60 GB");
        assert_eq!(words(&film, 1080, 7200.0), "about 4 to 12 GB");
        assert_eq!(
            words(&film, 0, 7200.0),
            "about 4 to 12 GB in 1080p or 20 to 60 GB in 4K"
        );
        // twice as long is twice as large
        assert_eq!(words(&film, 1080, 14400.0), "about 8 to 25 GB");
        assert_eq!(
            words(
                &film,
                1080,
                length(&Item {
                    runtime: 0.0,
                    ..film.clone()
                })
            ),
            ""
        );
        let show = Item {
            kind: Kind::Series,
            each: 1500.0,
            anime: true,
            ..Item::default()
        };
        assert_eq!(words(&show, 2160, 12.0 * length(&show)), "about 5 to 20 GB");
        assert_eq!(words(&show, 0, 18000.0), "about 5 to 20 GB");
        assert_eq!(words(&show, 720, 1500.0), "about 1 GB");
        assert_eq!(words(&show, 1080, 0.0), "");
    }

    #[test]
    fn lengths_in_words() {
        assert_eq!(
            [2820.0, 7200.0, 10020.0, 46800.0].map(lasts),
            ["47 min", "2 h", "2 h 47 min", "13 hours"]
        );
    }

    #[test]
    fn known_sizes() {
        assert_eq!(
            (exact(13.84e9), exact(740.2e6), exact(105.2e9)),
            ("13.8 GB".into(), "740 MB".into(), "105 GB".into())
        );
    }
}
