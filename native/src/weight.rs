//! how much room a download will take, guessed before it is got. nobody knows it until a copy is found, so it is a range
use crate::library::{Item, Kind};
use serde_json::{Value, json};

/// gigabytes for an hour, from good copies as they are shared: the small ones and the large ones, for 720p, 1080p and 4k
const FILM: [(f64, f64); 3] = [(1.0, 2.5), (2.0, 6.0), (10.0, 30.0)];
const SHOW: [(f64, f64); 3] = [(0.6, 1.5), (0.8, 3.0), (5.0, 12.0)];
/// drawn pictures need less, and hardly any of them exist in 4k
const ANIME: [(f64, f64); 3] = [(0.5, 1.2), (1.0, 4.0), (1.0, 4.0)];
/// an episode the catalogue has no length for
const EPISODE: f64 = 45.0 * 60.0;
const ANIME_EPISODE: f64 = 24.0 * 60.0;

/// for an hour of this at a resolution
fn hourly(item: &Item, size: i64) -> (f64, f64) {
    let table = if item.kind == Kind::Movie { FILM } else if item.anime { ANIME } else { SHOW };
    match size {
        720 => table[0],
        1080 => table[1],
        _ => table[2],
    }
}

/// how long one of it is, in hours. 0: a film nobody knows the length of
fn hours(item: &Item) -> f64 {
    let seconds = match item.kind {
        Kind::Movie => item.runtime,
        _ if item.each > 0.0 => item.each,
        _ if item.anime => ANIME_EPISODE,
        _ => EPISODE,
    };
    seconds / 3600.0
}

/// "about 20 to 60 GB" for so many of it. empty when it can't be told. 0 leaves the resolution open, so both likely ones are told
pub fn words(item: &Item, size: i64, many: usize) -> String {
    if size == 0 {
        let (usual, sharp) = (words(item, 1080, many), words(item, 2160, many));
        return if usual == sharp { usual } else { format!("{usual} in 1080p or {} in 4K", sharp.trim_start_matches("about ")) };
    }
    let long = hours(item) * many as f64;
    if long <= 0.0 {
        return String::new();
    }
    let (least, most) = hourly(item, size);
    let (least, most) = (round(least * long), round(most * long));
    if least == most { format!("about {most} GB") } else { format!("about {least} to {most} GB") }
}

/// a guess shouldn't look exact
fn round(size: f64) -> f64 {
    let step = if size >= 100.0 { 10.0 } else if size >= 20.0 { 5.0 } else { 1.0 };
    ((size / step).round() * step).max(1.0)
}

/// for one of it at every choice, in gigabytes, for a page that counts the episodes itself
#[cfg_attr(windows, allow(dead_code))]
pub fn table(item: &Item) -> Value {
    let long = hours(item);
    [720, 1080, 2160].iter().map(|size| {
        let (least, most) = hourly(item, *size);
        (size.to_string(), json!([least * long, most * long]))
    }).collect::<serde_json::Map<_, _>>().into()
}

/// a size that is known: "13.8 GB", "740 MB"
pub fn exact(bytes: f64) -> String {
    if bytes >= 99.5e9 { format!("{:.0} GB", bytes / 1e9) } else if bytes >= 1e9 { format!("{:.1} GB", bytes / 1e9) } else { format!("{:.0} MB", bytes / 1e6) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_range_that_doesnt_look_exact() {
        let film = Item { kind: Kind::Movie, runtime: 7200.0, ..Item::default() };
        assert_eq!(words(&film, 2160, 1), "about 20 to 60 GB");
        assert_eq!(words(&film, 1080, 1), "about 4 to 12 GB");
        assert_eq!(words(&film, 0, 1), "about 4 to 12 GB in 1080p or 20 to 60 GB in 4K");
        assert_eq!(words(&Item { runtime: 0.0, ..film }, 1080, 1), "");
        let show = Item { kind: Kind::Series, each: 1500.0, anime: true, ..Item::default() };
        assert_eq!(words(&show, 2160, 12), "about 5 to 20 GB");
        assert_eq!(words(&show, 0, 12), "about 5 to 20 GB");
        assert_eq!(words(&show, 720, 1), "about 1 GB");
        assert_eq!(words(&show, 1080, 0), "");
    }

    #[test]
    fn known_sizes() {
        assert_eq!((exact(13.84e9), exact(740.2e6), exact(105.2e9)), ("13.8 GB".into(), "740 MB".into(), "105 GB".into()));
    }
}
