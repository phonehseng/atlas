//! what may be wrong on this pc, found without anybody having to look for it, and a report for whoever helps from afar
use crate::app::{Note, Post};
use crate::health::{Check, Fix, LITTLE};
use crate::http::Server;
use crate::{nas, space, tunnel, vpn};
use serde_json::Value;
use std::path::{Path, PathBuf};

/// two that have nothing to do with each other: when both are silent it is the connection
const OUTSIDE: [(&str, &str); 2] = [
    ("https://v3-cinemeta.strem.io", "/manifest.json"),
    ("https://api.tvmaze.com", "/shows/1"),
];
/// the end of the log that goes into a report
const LINES: usize = 150;

/// what the window knows already
pub struct Facts {
    /// the folders the person chose
    pub folders: Vec<PathBuf>,
    /// the disks videos are on, like "D:\"
    pub disks: Vec<PathBuf>,
    pub videos: usize,
    /// a nas's name, and whether it can be reached
    pub nas: Option<(String, bool)>,
    /// downloads happen on this pc, so its vpn matters
    pub downloads: bool,
    pub use_vpn: bool,
    /// the part that plays videos is there
    pub plays: bool,
}

pub fn start(facts: Facts, post: Post) {
    std::thread::spawn(move || post.send(Note::Checkup(look(&facts))));
}

fn look(facts: &Facts) -> Vec<Check> {
    let online = std::thread::scope(|scope| {
        let asks = OUTSIDE.map(|(site, path)| scope.spawn(move || Server::public(site).get(path).is_ok()));
        // every answer is waited for, so none is left behind
        asks.into_iter()
            .map(|ask| ask.join().unwrap_or(false))
            .fold(false, |any, one| any || one)
    });
    let mut list = vec![if online {
        Check::good("Internet", "Atlas can reach it.")
    } else {
        Check::bad(
            "Internet",
            "Atlas can't reach it. Check the Wi-Fi or cable, and that no firewall blocks Atlas.",
            Fix::Nothing,
        )
    }];
    list.push(videos(&facts.folders, facts.videos));
    list.extend(disks(
        &facts
            .disks
            .iter()
            .map(|disk| (disk.clone(), space::free_space(disk)))
            .collect::<Vec<_>>(),
    ));
    if !facts.plays {
        list.push(Check::bad(
            "Playing videos",
            "A part of Atlas is missing. Installing Atlas again fixes it.",
            Fix::Nothing,
        ));
    }
    if facts.downloads {
        list.push(private(facts.use_vpn));
    }
    if let Some((name, reachable)) = &facts.nas {
        list.push(if *reachable {
            Check::good("Your NAS", format!("{name} answers."))
        } else {
            Check::bad(
                "Your NAS",
                format!("{name} can't be reached. Is it on, and is this PC on the same network?"),
                Fix::Nas,
            )
        });
        list.extend(on_the_nas());
    }
    list
}

fn videos(folders: &[PathBuf], count: usize) -> Check {
    let name = "Movies and shows";
    match folders.iter().find(|folder| !folder.is_dir()) {
        Some(lost) => Check::bad(
            name,
            format!("{} can't be opened. Is that disk plugged in?", lost.display()),
            Fix::Folders,
        ),
        None if count == 0 => Check::bad(
            name,
            "No videos were found. Choose the folder they are in.",
            Fix::Folders,
        ),
        None => Check::good(name, format!("{count} videos are ready to play.")),
    }
}

/// the fullest disk is the one that matters. one that isn't there is told about with its folder
fn disks(free: &[(PathBuf, u64)]) -> Option<Check> {
    let (disk, least) = free
        .iter()
        .filter(|(_, free)| *free > 0)
        .min_by_key(|(_, free)| *free)?;
    let (name, room) = (
        disk.display().to_string().trim_end_matches('\\').to_string(),
        least / 1_000_000_000,
    );
    Some(if *least < LITTLE {
        Check::bad("Room for more", format!("{name} has only {room} GB free."), Fix::Space)
    } else {
        Check::good("Room for more", format!("{name} has {room} GB free."))
    })
}

fn private(wanted: bool) -> Check {
    let name = "VPN";
    if let Some(provider) = tunnel::private_name() {
        return Check::good(
            name,
            format!("Only downloads use it ({provider}). The rest of your PC doesn't."),
        );
    }
    match vpn::Vpn::own_program() {
        // going without one is a choice, and this only reminds of it
        _ if !wanted => Check {
            fix: Fix::Vpn,
            ..Check::good(name, "Off, as you chose. Others can see what you download.")
        },
        Some((program, _)) => Check {
            fix: Fix::Vpn,
            ..Check::good(name, format!("Downloads use {program}, like the rest of your PC."))
        },
        None => Check::bad(name, "None is set up, so downloads wait until there is one.", Fix::Vpn),
    }
}

/// what the nas finds when it looks at itself. only people who may decide there are told, and an older one doesn't know
/// how
fn on_the_nas() -> Vec<Check> {
    let Some(link) = nas::link() else { return Vec::new() };
    let answer: Value = match link.atlas.atlas(&link.jellyfin.token, "GET", "/api/health", None) {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_default(),
        Err(why) if why.ends_with("403") || why.ends_with("404") => return Vec::new(),
        Err(why) => {
            crate::log::write(&format!("the nas didn't look at itself: {why}"));
            return vec![Check::bad(
                "Downloads on the NAS",
                "The NAS couldn't check them. Try again in a moment, or restart the NAS.",
                Fix::Nothing,
            )];
        }
    };
    let text = |one: &Value, key: &str| one[key].as_str().unwrap_or_default().to_string();
    answer
        .as_array()
        .into_iter()
        .flatten()
        .map(|one| Check {
            name: format!("{}, on the NAS", text(one, "name")),
            words: text(one, "words"),
            good: one["good"] == true,
            fix: Fix::Nothing,
        })
        .collect()
}

/// a text for somebody who helps. `private`: words that say who or where this is
pub fn report(checks: &[Check], choices: &[(&str, String)], log: &str, private: &[String]) -> String {
    let mut text = format!(
        "Atlas {}, Windows {}\n\nWhat the checks found\n",
        env!("CARGO_PKG_VERSION"),
        windows_build()
    );
    for one in checks {
        text += &format!(
            "{} {}: {}\n",
            if one.good { "ok     " } else { "PROBLEM" },
            one.name,
            one.words
        );
    }
    text += "\nChoices\n";
    for (name, value) in choices {
        text += &format!("{name}: {value}\n");
    }
    let lines: Vec<&str> = log.lines().collect();
    text += "\nWhat happened last\n";
    text += &lines[lines.len().saturating_sub(LINES)..].join("\n");
    without_names(&text, private)
}

fn without_names(text: &str, private: &[String]) -> String {
    let mut text = regex_lite::Regex::new(r"\b\d{1,3}(\.\d{1,3}){3}\b")
        .expect("is tested")
        .replace_all(text, "[address]")
        .into_owned();
    let mut words: Vec<&String> = private.iter().filter(|word| word.chars().count() > 2).collect();
    words.sort_by_key(|word| std::cmp::Reverse(word.len())); // a folder before the name in it
    for word in words {
        let pattern = format!("(?i){}", regex_lite::escape(word));
        if let Ok(pattern) = regex_lite::Regex::new(&pattern) {
            text = pattern.replace_all(&text, "[private]").into_owned();
        }
    }
    text.replace('\n', "\r\n")
}

fn windows_build() -> String {
    use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
    use windows::core::w;
    let mut text = [0u16; 32];
    let mut size = size_of_val(&text) as u32;
    let answer = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion"),
            w!("CurrentBuildNumber"),
            RRF_RT_REG_SZ,
            None,
            Some(text.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if answer.is_ok() {
        String::from_utf16_lossy(&text).trim_end_matches('\0').to_string()
    } else {
        "of an unknown version".into()
    }
}

/// where people look for a file they were just told about
pub fn desktop() -> Option<PathBuf> {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{FOLDERID_Desktop, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
    unsafe {
        let name = SHGetKnownFolderPath(&FOLDERID_Desktop, KF_FLAG_DEFAULT, None).ok()?;
        let folder = name.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(name.0 as *const _));
        folder
    }
}

/// "D:\" for a file on a disk of this pc
pub fn disk_of(path: &str) -> Option<PathBuf> {
    Path::new(path)
        .ancestors()
        .last()
        .filter(|root| root.to_string_lossy().len() == 3)
        .map(Path::to_path_buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_says_nothing_about_who_it_is_from() {
        let log = "1.0 C:\\Users\\Ann Lee\\Videos wasn't read\n2.0 no atlas at that address: 192.168.2.55\n3.0 \
            connected to TOWER as ann";
        let private = [
            "C:\\Users\\Ann Lee".to_string(),
            "Ann Lee".into(),
            "tower".into(),
            "ann".into(),
            "a".into(),
        ];
        let text = report(
            &[Check::bad("Your NAS", "Tower can't be reached.", Fix::Nas)],
            &[("previews", "true".into())],
            log,
            &private,
        );
        for word in ["Ann", "ann", "ower", "TOWER", "192.168"] {
            assert!(!text.contains(word), "{word} is in {text}");
        }
        assert!(text.contains("PROBLEM Your NAS") && text.contains("[address]") && text.contains("previews: true"));
    }

    #[test]
    fn only_the_fullest_disk_is_told_about() {
        let of = |free: &[u64]| {
            disks(
                &free
                    .iter()
                    .map(|free| (PathBuf::from("D:\\"), *free))
                    .collect::<Vec<_>>(),
            )
        };
        assert!(of(&[900_000_000_000, 80_000_000_000]).unwrap().words.contains(" 80 GB"));
        assert_eq!(of(&[900_000_000_000, 8_000_000_000]).unwrap().fix, Fix::Space);
        assert!(of(&[0]).is_none());
        assert_eq!(disk_of("D:\\Films\\a.mkv"), Some("D:\\".into()));
        assert_eq!(disk_of("\\\\nas\\media\\a.mkv"), None);
    }

    #[test]
    fn a_missing_folder_is_named() {
        let gone = videos(&[PathBuf::from("Q:\\Films")], 10);
        assert!(!gone.good && gone.words.contains("Q:\\Films"));
        assert_eq!(videos(&[], 0).fix, Fix::Folders);
        assert!(videos(&[], 3).good);
    }
}
