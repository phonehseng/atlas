//! copies the settings of atlas and its programs to the disk with the library once a day. they usually are on another
//! disk, so losing one of the two doesn't lose what took an evening to set up
use crate::helpers::Helpers;
use crate::http::Server;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

const EVERY: Duration = Duration::from_secs(86_400);
const LOOK: Duration = Duration::from_secs(3600);
/// so many of each are kept
const KEPT: usize = 7;
/// a program says that its backup is made within this many seconds
const SLOW: usize = 120;

pub fn start(home: PathBuf) {
    let goal = PathBuf::from(crate::setting("ATLAS_BACKUP", "/backup"));
    if !goal.is_dir() {
        return; // set up before there were any
    }
    std::thread::spawn(move || {
        loop {
            let helpers = Helpers::find(Path::new(""), true);
            for (name, version) in [("sonarr", "v3"), ("radarr", "v3"), ("prowlarr", "v1")] {
                let Some(server) = helpers.server(name).filter(|_| is_due(&goal, name)) else {
                    continue;
                };
                if let Err(why) = program(server, name, version, &goal) {
                    crate::log::write(&format!("the settings of {name} weren't backed up: {why}"));
                }
            }
            if is_due(&goal, "atlas")
                && let Err(why) = own(&home, &goal)
            {
                crate::log::write(&format!("atlas's own settings weren't backed up: {why}"));
            }
            std::thread::sleep(LOOK);
        }
    });
}

/// the program makes the backup itself, because its database can't be copied while it is in use
fn program(server: &Server, name: &str, version: &str, goal: &Path) -> Result<(), String> {
    let read = |path: &str| crate::get::read(server, &format!("/api/{version}/{path}"));
    let old: Vec<i64> = ids(&read("system/backup")?);
    let order = server.call(
        "POST",
        &format!("/api/{version}/command"),
        Some(&json!({"name": "Backup"}).to_string()),
    )?;
    let order: Value = serde_json::from_slice(&order).map_err(|why| why.to_string())?;
    let mut done = false;
    for _ in 0..SLOW {
        std::thread::sleep(Duration::from_secs(1));
        match read(&format!("command/{}", order["id"]))?["status"].as_str() {
            Some("completed") => done = true,
            Some("failed" | "aborted" | "cancelled" | "orphaned") => return Err("it couldn't make one".into()),
            _ => continue,
        }
        break;
    }
    if !done {
        return Err("it takes too long".into());
    }
    let made = read("system/backup")?;
    let new = made
        .as_array()
        .into_iter()
        .flatten()
        .find(|one| one["id"].as_i64().is_some_and(|id| !old.contains(&id)))
        .ok_or("it made none")?;
    let file = new["name"]
        .as_str()
        .filter(|file| !file.contains(['/', '\\']))
        .ok_or("its backup has no name")?;
    let folder = PathBuf::from(crate::setting("ATLAS_PROGRAMS", "/programs"))
        .join(name)
        .join("Backups")
        .join(new["type"].as_str().unwrap_or("manual"));
    let bytes = std::fs::read(folder.join(file)).map_err(|why| why.to_string())?;
    keep(goal, name, "zip", &bytes)?;
    // it would never remove the ones that were asked for
    server.call("DELETE", &format!("/api/{version}/system/backup/{}", new["id"]), None)?;
    crate::log::write(&format!("the settings of {name} are backed up"));
    Ok(())
}

fn ids(list: &Value) -> Vec<i64> {
    list.as_array()
        .into_iter()
        .flatten()
        .filter_map(|one| one["id"].as_i64())
        .collect()
}

/// everything atlas wrote down itself is small and in json, so it goes into one file
fn own(home: &Path, goal: &Path) -> Result<(), String> {
    let text = |why: std::io::Error| why.to_string();
    let mut all = serde_json::Map::new();
    for file in std::fs::read_dir(home).map_err(text)?.flatten() {
        let path = file.path();
        if path.extension().is_some_and(|ending| ending == "json") {
            let words = std::fs::read(&path).map_err(text)?;
            all.insert(
                file.file_name().to_string_lossy().into_owned(),
                serde_json::from_slice(&words).map_err(|why| why.to_string())?,
            );
        }
    }
    keep(goal, "atlas", "json", Value::from(all).to_string().as_bytes())
}

/// writes the newest one and removes the oldest
fn keep(goal: &Path, name: &str, ending: &str, bytes: &[u8]) -> Result<(), String> {
    let text = |why: std::io::Error| why.to_string();
    let date = &crate::library::date(crate::library::now())[..10];
    let part = goal.join(format!("{name}.part"));
    std::fs::write(&part, bytes)
        .and_then(|()| std::fs::rename(&part, goal.join(format!("{name}-{date}.{ending}"))))
        .map_err(text)?;
    let mut all = of(goal, name);
    all.sort();
    for old in all.iter().rev().skip(KEPT) {
        std::fs::remove_file(old).map_err(text)?;
    }
    Ok(())
}

/// only what was made here: "sonarr-2026-12-22.zip"
fn of(goal: &Path, name: &str) -> Vec<PathBuf> {
    let made = |file: &str| {
        let date = file.strip_prefix(name)?.strip_prefix('-')?.split_once('.')?.0;
        (date.len() == 10 && date.bytes().all(|one| one.is_ascii_digit() || one == b'-')).then_some(())
    };
    std::fs::read_dir(goal)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|file| made(&file.file_name().to_string_lossy()).is_some())
        .map(|file| file.path())
        .collect()
}

fn is_due(goal: &Path, name: &str) -> bool {
    let newest = of(goal, name)
        .iter()
        .filter_map(|file| file.metadata().ok()?.modified().ok())
        .max();
    newest.is_none_or(|then| SystemTime::now().duration_since(then).unwrap_or_default() >= EVERY)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_a_week_and_nothing_else_is_touched() {
        let folder = std::env::temp_dir().join(format!("atlas-backup-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        assert!(is_due(&folder, "sonarr"));
        for day in 1..=9 {
            std::fs::write(folder.join(format!("sonarr-2020-01-0{day}.zip")), "old").unwrap();
        }
        for other in ["sonarr-notes.zip", "radarr-2020-01-01.zip"] {
            std::fs::write(folder.join(other), "stays").unwrap();
        }
        keep(&folder, "sonarr", "zip", b"new").unwrap();
        assert_eq!(of(&folder, "sonarr").len(), KEPT);
        assert!(!folder.join("sonarr-2020-01-01.zip").exists() && folder.join("sonarr-2020-01-09.zip").exists());
        assert!(folder.join("sonarr-notes.zip").exists() && folder.join("radarr-2020-01-01.zip").exists());
        assert!(!is_due(&folder, "sonarr") && is_due(&folder, "prowlarr"));
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn own_settings_are_one_file() {
        let folder = std::env::temp_dir().join(format!("atlas-own-{}", std::process::id()));
        let goal = folder.join("goal");
        std::fs::create_dir_all(&goal).unwrap();
        std::fs::write(folder.join("asks.json"), "[1]").unwrap();
        own(&folder, &goal).unwrap();
        assert_eq!(
            std::fs::read_to_string(&of(&goal, "atlas")[0]).unwrap(),
            r#"{"asks.json":[1]}"#
        );
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
