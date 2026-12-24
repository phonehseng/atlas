//! finds films and episodes in the person's folders and works out what each one is from its name and place
use regex_lite::Regex;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::UNIX_EPOCH;

const VIDEOS: [&str; 11] = [
    "mkv", "mp4", "m4v", "avi", "mov", "webm", "ts", "m2ts", "wmv", "mpg", "mpeg",
];
/// folders with things that belong to a film but aren't one
const EXTRAS: [&str; 10] = [
    "extras",
    "featurettes",
    "trailers",
    "behind the scenes",
    "deleted scenes",
    "interviews",
    "shorts",
    "sample",
    "samples",
    "other",
];
/// folders that sort titles and aren't one themselves
const SORTING: [&str; 14] = [
    "movies",
    "films",
    "movie",
    "tv",
    "tv shows",
    "shows",
    "series",
    "anime",
    "anime movies",
    "anime shows",
    "videos",
    "media",
    "downloads",
    "complete",
];

static EPISODE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\bs(\d{1,2})[ ._-]*e(\d{1,4})").unwrap());
static CROSS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b(\d{1,2})x(\d{2,3})\b").unwrap());
static LOOSE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:^|[-_ ]+|episode |ep\.? ?)(\d{1,4})(?:v\d)?(?:$|[ ._-]*[\[(]|[ ._]*-)").unwrap()
});
static SEASON: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^(?:season|series|staffel|s)[ ._-]*(\d{1,2})\b").unwrap());
static YEAR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[ ._(\[](19\d\d|20\d\d)(?:$|[ ._)\]])").unwrap());
static ID: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)[\[{](tmdb|tvdb|imdb)(?:id)?[-=]([a-z0-9]+)[\]}]").unwrap());
static BRACKETS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[[^\]]*\]|\{[^}]*\}|\([^)]*\)").unwrap());
static RELEASE: LazyLock<Regex> = LazyLock::new(|| {
    let sharpness = "2160p|1080p|720p|576p|480p|4k|uhd";
    let source = "bluray|blu-ray|brrip|bdrip|remux|web|web-?dl|webrip|hdtv|dvdrip";
    let picture = r"x26[45]|h\.?26[45]|hevc|10bit";
    let edition = "proper|repack|extended|unrated|multi";
    Regex::new(&format!(r"(?i)[ ._-](?:{sharpness}|{source}|{picture}|{edition})\b.*$")).unwrap()
});
/// words only the name of a file or its folder has. "web" and "extended" are missing, because titles have them too
static MARKS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(?:2160p|1080p|720p|576p|480p|x26[45]|h\.?26[45]|hevc|10bit|blu-?ray|bdrip|brrip|web-?dl|webrip|dvdrip)\b",
    )
    .unwrap()
});
/// which seasons are in a folder: "show s01", "show s01-s05"
static SEASONS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)[ ._-]+s\d{2}(?:-?s?\d{2})?$").unwrap());

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Found {
    pub path: String,
    pub title: String,
    pub year: i64,
    /// season and number, when it is an episode
    pub episode: Option<(i64, i64)>,
    pub name: String,
    pub anime: bool,
    pub tvdb: String,
    pub tmdb: String,
    pub imdb: String,
    pub size: u64,
    pub added: f64,
}

/// every film and episode below these folders
pub fn walk(roots: &[PathBuf]) -> Vec<Found> {
    let mut found = Vec::new();
    for root in roots {
        let mut folders = vec![root.clone()];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
                let (path, name) = (entry.path(), entry.file_name().to_string_lossy().to_lowercase());
                let Ok(meta) = entry.metadata() else { continue };
                if meta.is_dir() {
                    if !EXTRAS.contains(&name.as_str()) && !name.starts_with('.') && !name.starts_with('$') {
                        folders.push(path);
                    }
                    continue;
                }
                let Some(mut one) = read_name(root, &path) else {
                    continue;
                };
                one.size = meta.len();
                let added = meta.created().or_else(|_| meta.modified()).ok();
                one.added = added
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_secs_f64())
                    .unwrap_or_default();
                found.push(one);
            }
        }
    }
    found
}

/// the folder that holds everything of one film or show: the file's own, or the one above when that is a season
pub fn title_folder(file: &Path) -> &Path {
    let own = file.parent().unwrap_or(file);
    let season = own
        .file_name()
        .map(|name| name.to_string_lossy())
        .is_some_and(|name| season(&name).is_some());
    if season { own.parent().unwrap_or(own) } else { own }
}

fn season(folder: &str) -> Option<i64> {
    if folder.eq_ignore_ascii_case("specials") {
        return Some(0);
    }
    SEASON.captures(folder)?[1].parse().ok()
}

fn read_name(root: &Path, file: &Path) -> Option<Found> {
    let kind = file.extension()?.to_string_lossy().to_lowercase();
    if !VIDEOS.contains(&kind.as_str()) {
        return None;
    }
    let stem = file.file_stem()?.to_string_lossy().into_owned();
    if stem
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .any(|word| word == "sample")
        || stem.to_lowercase().ends_with("-trailer")
    {
        return None;
    }
    // a folder names a title better than its files do, unless it only sorts
    let folder = title_folder(file);
    let folder_name = folder
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let names_a_title =
        folder != root && folder.starts_with(root) && !SORTING.contains(&folder_name.to_lowercase().as_str());
    let in_season = file
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|name| season(&name.to_string_lossy()));

    let numbers = EPISODE
        .captures(&stem)
        .or_else(|| CROSS.captures(&stem))
        .map(|c| (c.get(0).unwrap(), c[1].parse(), c[2].parse()));
    let mut one = Found {
        path: file.display().to_string(),
        ..Found::default()
    };
    let mut before = stem.clone();
    if let Some((place, Ok(season), Ok(number))) = &numbers {
        one.episode = Some((*season, *number));
        before = stem[..place.start()].to_string();
        one.name = episode_name(&stem[place.end()..]);
    } else {
        // "[group] show - 05 [1080p]" and "05 - name" only mean an episode where episodes are expected
        let bare = BRACKETS.replace_all(&stem, " ").trim().to_string();
        let expected = in_season.is_some() || (stem.starts_with('[') && bare.contains(" - "));
        if let Some(number) = LOOSE.captures(&bare).filter(|_| expected) {
            one.episode = Some((in_season.unwrap_or(1), number[1].parse().ok()?));
            before = bare[..number.get(0)?.start()].to_string();
            one.name = episode_name(&bare[number.get(0)?.end()..]);
        }
    }
    let from_file = title(&before);
    let from_folder = if names_a_title {
        title(&folder_name)
    } else {
        (String::new(), 0)
    };
    // a film's folder may hold a whole collection, so there the file decides when it knows its year
    let (name, year) = if one.episode.is_none() && from_file.1 > 0 || from_folder.0.is_empty() {
        from_file
    } else {
        from_folder
    };
    one.title = name;
    one.year = year;
    for text in [&folder_name, &stem] {
        for id in ID.captures_iter(text) {
            let slot = match id[1].to_lowercase().as_str() {
                "tmdb" => &mut one.tmdb,
                "tvdb" => &mut one.tvdb,
                _ => &mut one.imdb,
            };
            *slot = id[2].to_string();
        }
    }
    let all = file.display().to_string().to_lowercase();
    one.anime = all
        .split(['\\', '/'])
        .any(|part| part == "anime" || part.starts_with("anime "))
        || (stem.starts_with('[') && one.episode.is_some());
    (!one.title.is_empty()).then_some(one)
}

/// "The.Matrix.1999.1080p.BluRay" -> ("The Matrix", 1999)
fn title(text: &str) -> (String, i64) {
    // the last year counts: "2001 a space odyssey 1968"
    let year = YEAR.find_iter(text).last().filter(|found| found.start() > 0);
    let number = year
        .and_then(|found| YEAR.captures(found.as_str())?[1].parse().ok())
        .unwrap_or(0);
    let name = &text[..year.map(|found| found.start()).unwrap_or(text.len())];
    let name = BRACKETS.replace_all(name, " ");
    let name = RELEASE.replace(&name, "");
    (tidy(&SEASONS.replace(name.trim_end(), "")), number)
}

/// a server that doesn't recognise a title calls it like its folder. the title is somewhere in there, between who
/// shared it and how sharp it is
pub fn clean_name(name: &str) -> String {
    if !MARKS.is_match(name) {
        return name.to_string();
    }
    let clean = title(name).0;
    if clean.is_empty() { name.to_string() } else { clean }
}

fn episode_name(rest: &str) -> String {
    let rest = BRACKETS.replace_all(rest, " ");
    let rest = RELEASE.replace(&rest, "");
    // anime repeats its number counted from the first season: " - 199 - scary monsters"
    let name = tidy(&rest);
    let after = name
        .split_once(" - ")
        .filter(|(number, _)| number.chars().all(|c| c.is_ascii_digit()))
        .map(|(_, name)| name.to_string());
    after.unwrap_or(name)
}

fn tidy(text: &str) -> String {
    // dots and underscores stand for spaces only when there are no real ones
    let text = if text.trim().contains(' ') {
        text.to_string()
    } else {
        text.replace(['.', '_'], " ")
    };
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .trim_matches([' ', '-', '.', '_', ','])
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(path: &str) -> Found {
        read_name(Path::new(r"D:\Media"), Path::new(path)).unwrap()
    }

    #[test]
    fn a_tidy_library() {
        let one = read(concat!(
            r"D:\Media\Anime\JoJo's Bizarre Adventure (2012) [tvdbid-262954]\Season 06",
            r"\JoJo's Bizarre Adventure (2012) - S06E09 - 199 - Scary Monsters (1) [WEBDL-1080p].mkv",
        ));
        assert_eq!(
            (one.title.as_str(), one.year, one.episode, one.anime),
            ("JoJo's Bizarre Adventure", 2012, Some((6, 9)), true)
        );
        assert_eq!((one.name.as_str(), one.tvdb.as_str()), ("Scary Monsters", "262954"));
        let one =
            read(r"D:\Media\Movies\Dune - Part Two (2024) [tmdbid-693134]\Dune - Part Two (2024) [Remux-2160p].mkv");
        assert_eq!(
            (one.title.as_str(), one.year, one.episode, one.tmdb.as_str()),
            ("Dune - Part Two", 2024, None, "693134")
        );
    }

    #[test]
    fn whatever_people_have_lying_around() {
        let one = read(r"D:\Media\The.Matrix.1999.1080p.BluRay.x264-GROUP.mkv");
        assert_eq!((one.title.as_str(), one.year, one.episode), ("The Matrix", 1999, None));
        let one = read(r"D:\Media\the.office.us.s03e07.720p.web.mkv");
        assert_eq!((one.title.as_str(), one.episode), ("the office us", Some((3, 7))));
        let one = read(r"D:\Media\Shows\Firefly\Season 1\04 - Shindig.avi");
        assert_eq!(
            (one.title.as_str(), one.episode, one.name.as_str()),
            ("Firefly", Some((1, 4)), "Shindig")
        );
        let one = read(r"D:\Media\[Group] Frieren - 05 [1080p].mkv");
        assert_eq!(
            (one.title.as_str(), one.episode, one.anime),
            ("Frieren", Some((1, 5)), true)
        );
        let one = read(r"D:\Media\2001 A Space Odyssey (1968)\film.mp4");
        assert_eq!((one.title.as_str(), one.year), ("2001 A Space Odyssey", 1968));
        let one = read(r"D:\Media\Holiday.mp4");
        assert_eq!((one.title.as_str(), one.year, one.episode), ("Holiday", 0, None));
    }

    #[test]
    fn a_folder_named_like_a_release_shows_its_title() {
        let pack = "[Anime Time] JoJo's Bizarre Adventure (S01-05)(Part 01-06) [BD] [Uncensored] [Dual Audio] [1080p][HEVC 10bit x265][AAC][Eng Sub]";
        let one = read(&format!(
            r"D:\Media\TVShows\{pack}\Season 1\[Anime Time] JoJo - 01 [1080p].mkv"
        ));
        assert_eq!(
            (one.title.as_str(), one.episode),
            ("JoJo's Bizarre Adventure", Some((1, 1)))
        );
        let one = read(r"D:\Media\Severance.S01.1080p.WEB-DL\Severance.S01E02.1080p.WEB-DL.mkv");
        assert_eq!((one.title.as_str(), one.episode), ("Severance", Some((1, 2))));
        for (name, clean) in [
            (pack, "JoJo's Bizarre Adventure"),
            ("Severance.S01-S02.2160p.WEB-DL.x265", "Severance"),
            // these are really called that
            ("[REC]", "[REC]"),
            ("Charlotte's Web", "Charlotte's Web"),
            ("(500) Days of Summer", "(500) Days of Summer"),
            // nothing would be left
            ("[1080p]", "[1080p]"),
        ] {
            assert_eq!(clean_name(name), clean);
        }
    }

    #[test]
    fn leaves_other_files_alone() {
        assert_eq!(
            read_name(Path::new(r"D:\Media"), Path::new(r"D:\Media\a\sample.mkv")),
            None
        );
        assert_eq!(
            read_name(Path::new(r"D:\Media"), Path::new(r"D:\Media\a\cover.jpg")),
            None
        );
    }
}
