//! trailers for titles that aren't on this pc. the catalogue names them, and yt-dlp finds the video behind the name.
//! it is fetched the first time a trailer is wanted and kept new, because the old ones stop working after a while
use crate::app::{Note, Post};
use crate::discover;
use crate::http;
use crate::library::Kind;
use crate::space::sha256;
use serde_json::Value;
use std::collections::HashMap;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant, SystemTime};
use windows::Win32::System::Threading::{BELOW_NORMAL_PRIORITY_CLASS, CREATE_NO_WINDOW};

const PROGRAM: &str = "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp.exe";
const HASHES: &str = "https://github.com/yt-dlp/yt-dlp/releases/latest/download/SHA2-256SUMS";
/// a newer one is looked for this often
const OLD: Duration = Duration::from_secs(7 * 86_400);
/// the addresses of a video work for about six hours
const GOOD_FOR: Duration = Duration::from_secs(3 * 3600);
/// a title without a trailer, or without internet, is asked about again after this
const AGAIN: Duration = Duration::from_secs(600);
/// the first one may be gone or only for some countries
const TRIES: usize = 3;
/// about one time in twelve the site names a place that only gives the first part. asking again names another
const LOOKS: usize = 3;
/// what every graphics card plays without effort comes first
const FORMAT: &str = "bv*[height<=1080][vcodec^=avc1][protocol=https]+ba[ext=m4a][protocol=https]\
    /bv*[height<=1080][protocol=https]+ba[protocol=https]\
    /b[protocol=https]";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Trailer {
    pub video: String,
    /// empty when the video has its own
    pub sound: String,
    pub subtitles: Option<PathBuf>,
}

/// the answer comes as a note
pub struct Wish {
    pub id: String,
    pub kind: Kind,
    /// the short code of the language its subtitles should have
    pub language: &'static str,
    /// what was found last time didn't play
    pub again: bool,
}

pub fn start(home: PathBuf, post: Post) -> Sender<Wish> {
    let (sender, wishes) = channel();
    std::thread::spawn(move || work(&home, &wishes, &post));
    sender
}

fn work(home: &Path, wishes: &Receiver<Wish>, post: &Post) {
    let mut known: HashMap<(String, &str), (Instant, Option<Trailer>)> = HashMap::new();
    let folder = home.join("trailers");
    // the subtitles of last time belong to nothing any more
    let _ = std::fs::remove_dir_all(&folder);
    while let Ok(wish) = wishes.recv() {
        // the mouse went on meanwhile, so only the last title matters
        let Wish {
            id,
            kind,
            language,
            again,
        } = wishes.try_iter().last().unwrap_or(wish);
        let kept = known
            .get(&(id.clone(), language))
            .filter(|(at, trailer)| !again && at.elapsed() < if trailer.is_some() { GOOD_FOR } else { AGAIN });
        let trailer = match kept {
            Some((_, trailer)) => trailer.clone(),
            None => {
                let found = find(home, &folder, &id, kind, language);
                if let Err(why) = &found {
                    crate::log::write(&format!("no trailer for {id}: {why}"));
                }
                known.insert((id.clone(), language), (Instant::now(), found.clone().ok()));
                found.ok()
            }
        };
        post.send(Note::Trailer(id, trailer));
    }
}

fn find(home: &Path, folder: &Path, id: &str, kind: Kind, language: &str) -> Result<Trailer, String> {
    let names = discover::trailers(id, kind)?;
    if names.is_empty() {
        return Err("the catalogue has none".into());
    }
    let program = program(&home.join("tools"))?;
    let mut last = String::new();
    for name in names.iter().take(TRIES) {
        match look_well(&program, name) {
            Ok(answer) => {
                let mut trailer = streams(&answer).ok_or("nothing in it can be played")?;
                trailer.subtitles = subtitles(&answer, language).and_then(|text| {
                    std::fs::create_dir_all(folder).ok()?;
                    let file = folder.join(format!("{name}.{language}.srt"));
                    std::fs::write(&file, text).ok()?;
                    Some(file)
                });
                return Ok(trailer);
            }
            Err(why) => last = why,
        }
    }
    Err(last)
}

fn look_well(program: &Path, name: &str) -> Result<Value, String> {
    for _ in 0..LOOKS {
        let answer = look(program, name)?;
        if is_whole(&answer) {
            return Ok(answer);
        }
    }
    Err("the site only gives the first part of it".into())
}

/// can it be read to its end? picture and sound are always refused together, so one tells for both
fn is_whole(answer: &Value) -> bool {
    let one = answer["requested_formats"].get(1).unwrap_or(answer);
    match (one["url"].as_str(), one["filesize"].as_u64()) {
        (Some(url), Some(size)) if size > 0 => http::has_byte(url, size - 1),
        // nothing to go by, so the player finds out
        _ => true,
    }
}

fn look(program: &Path, name: &str) -> Result<Value, String> {
    let done = Command::new(program)
        .args([
            "--ignore-config",
            "--no-playlist",
            "--no-warnings",
            "--no-js-runtimes",
            "--socket-timeout",
            "10",
            "-f",
            FORMAT,
            "-J",
            "--",
        ])
        .arg(format!("https://www.youtube.com/watch?v={name}"))
        .creation_flags(CREATE_NO_WINDOW.0 | BELOW_NORMAL_PRIORITY_CLASS.0)
        .stdin(Stdio::null())
        .output()
        .map_err(|why| why.to_string())?;
    if !done.status.success() {
        let why = String::from_utf8_lossy(&done.stderr);
        return Err(why
            .lines()
            .last()
            .unwrap_or("it stopped without a word")
            .chars()
            .take(200)
            .collect());
    }
    serde_json::from_slice(&done.stdout).map_err(|why| why.to_string())
}

/// the picture and the sound, which are usually two files
fn streams(answer: &Value) -> Option<Trailer> {
    let address = |one: &Value| {
        one["url"]
            .as_str()
            .filter(|url| url.starts_with("https://"))
            .map(str::to_string)
    };
    match answer["requested_formats"].as_array() {
        Some(two) => Some(Trailer {
            video: address(two.first()?)?,
            sound: address(two.get(1)?)?,
            subtitles: None,
        }),
        None => Some(Trailer {
            video: address(answer)?,
            ..Trailer::default()
        }),
    }
}

/// words for it in this language: written by somebody, or else what the site heard. none when it has neither, because
/// what the site translates by itself is hard to follow
fn subtitles(answer: &Value, language: &str) -> Option<String> {
    let words: Value = serde_json::from_slice(&http::fetch(&words_at(answer, language)?).ok()?).ok()?;
    Some(as_srt(&words)).filter(|text| !text.is_empty())
}

fn words_at(answer: &Value, language: &str) -> Option<String> {
    let list = |kind: &str, name: &str| {
        let kinds = answer[kind][name].as_array()?;
        kinds.iter().find(|one| one["ext"] == "json3")?["url"]
            .as_str()
            .map(str::to_string)
    };
    // "en" and "en-GB" are the same to a reader
    let is_it = |name: &str| name == language || name.strip_prefix(language).is_some_and(|rest| rest.starts_with('-'));
    let names = answer["subtitles"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(name, _)| name.as_str())
        .filter(|name| is_it(name));
    let written = names
        .min_by_key(|name| name.len())
        .and_then(|name| list("subtitles", name));
    let heard = || {
        let spoken = answer["language"].as_str().is_some_and(is_it);
        list("automatic_captions", &format!("{language}-orig")).or_else(|| {
            if spoken {
                list("automatic_captions", language)
            } else {
                None
            }
        })
    };
    written.or_else(heard)
}

/// what the site heard comes in lines that overlap, and only one at a time should show
fn as_srt(words: &Value) -> String {
    let lines: Vec<(i64, i64, String)> = words["events"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|event| {
            let text: String = event["segs"]
                .as_array()?
                .iter()
                .filter_map(|piece| piece["utf8"].as_str())
                .collect();
            let start = event["tStartMs"].as_i64()?;
            let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
            (!text.is_empty()).then(|| (start, start + event["dDurationMs"].as_i64().unwrap_or(2000), text))
        })
        .collect();
    let time = |ms: i64| {
        format!(
            "{:02}:{:02}:{:02},{:03}",
            ms / 3_600_000,
            ms / 60_000 % 60,
            ms / 1000 % 60,
            ms % 1000
        )
    };
    let mut text = String::new();
    for (n, (start, end, words)) in lines.iter().enumerate() {
        let end = lines.get(n + 1).map_or(*end, |next| next.0.clamp(*start, *end));
        text.push_str(&format!("{}\n{} --> {}\n{words}\n\n", n + 1, time(*start), time(end)));
    }
    text
}

/// yt-dlp, fetched when it isn't there. an old one is replaced first, and still used when that doesn't work
fn program(folder: &Path) -> Result<PathBuf, String> {
    let file = folder.join("yt-dlp.exe");
    let age = std::fs::metadata(&file)
        .and_then(|about| about.modified())
        .ok()
        .map(|then| SystemTime::now().duration_since(then).unwrap_or_default());
    if age.is_some_and(|age| age < OLD) {
        return Ok(file);
    }
    match fetch(&file) {
        Err(why) if age.is_none() => return Err(format!("yt-dlp couldn't be fetched: {why}")),
        Err(why) => crate::log::write(&format!("yt-dlp stays as it is: {why}")),
        Ok(()) => {}
    }
    Ok(file)
}

fn fetch(file: &Path) -> Result<(), String> {
    let failed = |why: std::io::Error| why.to_string();
    let hashes = String::from_utf8_lossy(&http::fetch(HASHES)?).into_owned();
    let hash = hash_of(&hashes, "yt-dlp.exe").ok_or("its checksum isn't listed")?;
    let mut bytes = std::fs::read(file).unwrap_or_default();
    if sha256(&bytes).as_deref() != Some(hash) {
        bytes = http::fetch(PROGRAM)?;
        if sha256(&bytes).as_deref() != Some(hash) {
            return Err("the download isn't what it should be".into());
        }
        crate::log::write("fetched yt-dlp, which finds trailers");
    }
    // written again even when it is the same one, so its date says when it was looked at
    std::fs::create_dir_all(file.parent().unwrap_or(file)).map_err(failed)?;
    let new = file.with_extension("new");
    std::fs::write(&new, &bytes).map_err(failed)?;
    std::fs::rename(&new, file).map_err(failed)
}

fn hash_of<'a>(list: &'a str, name: &str) -> Option<&'a str> {
    list.lines()
        .filter_map(|line| line.split_once(char::is_whitespace))
        .find(|(_, file)| file.trim() == name)
        .map(|(hash, _)| hash)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn words_come_in_the_right_language_or_not_at_all() {
        let file = |name: &str| json!([{"ext": "vtt", "url": "no"}, {"ext": "json3", "url": name}]);
        let answer = json!({"language": "ja", "subtitles": {"en-GB": file("written")},
            "automatic_captions": {"ja": file("heard"), "ja-orig": file("orig"), "fr": file("translated")}});
        assert_eq!(words_at(&answer, "en").as_deref(), Some("written"));
        assert_eq!(words_at(&answer, "ja").as_deref(), Some("orig"));
        assert_eq!(words_at(&answer, "fr"), None);
    }

    #[test]
    fn only_one_line_shows_at_a_time() {
        let words = json!({"events": [
            {"tStartMs": 1000, "dDurationMs": 5000, "segs": [{"utf8": "what is"}, {"utf8": " the most"}]},
            {"tStartMs": 3000, "dDurationMs": 10, "segs": [{"utf8": "\n"}]},
            {"tStartMs": 3500, "dDurationMs": 2000, "segs": [{"utf8": "resilient parasite"}]},
        ]});
        assert_eq!(
            as_srt(&words),
            "1\n00:00:01,000 --> 00:00:03,500\nwhat is the most\n\n2\n00:00:03,500 --> 00:00:05,500\nresilient \
                parasite\n\n"
        );
    }

    /// asks the real site, so it only runs when it is asked for
    #[test]
    #[ignore]
    fn every_trailer_can_be_read_to_its_end() {
        let folder = std::env::temp_dir().join("atlas-trailer-test");
        let program = program(&folder).unwrap();
        // one after the other, like the app: the site gives more half places to who asks a lot at once
        for name in ["rJSmz-zhDxE", "nW948Va-l10", "cdx31ak4KbQ", "R8teZZ-loaI"] {
            let answer = look_well(&program, name).unwrap();
            for one in answer["requested_formats"].as_array().unwrap() {
                let (url, size) = (one["url"].as_str().unwrap(), one["filesize"].as_u64().unwrap());
                assert!(http::has_byte(url, size - 1));
                assert!(!http::has_byte(url, size + 1000));
            }
        }
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn finds_the_right_checksum() {
        let list = "aa  yt-dlp\nbb  yt-dlp.exe\ncc  yt-dlp_x86.exe\n";
        assert_eq!(hash_of(list, "yt-dlp.exe"), Some("bb"));
        assert_eq!(hash_of(list, "other.exe"), None);
    }

    #[test]
    fn picture_and_sound_may_be_one_file_or_two() {
        let two = json!({"requested_formats": [{"url": "https://a/v"}, {"url": "https://a/s"}]});
        assert_eq!(
            streams(&two),
            Some(Trailer {
                video: "https://a/v".into(),
                sound: "https://a/s".into(),
                subtitles: None
            })
        );
        assert_eq!(streams(&json!({"url": "https://a/b"})).unwrap().sound, "");
        assert_eq!(streams(&json!({"url": "file:///c:/x"})), None);
    }
}
