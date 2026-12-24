//! how sharp a title should be and which folder it goes to, as sonarr and radarr want to hear it
use super::wanted::Wanted;
use super::{read, send};
use crate::http::Server;
use serde_json::{Value, json};
use std::collections::HashMap;

/// what the choices of atlas are called in sonarr and radarr
const SIZED: &str = "Atlas ";

/// a title that is already known there gets the resolution that is asked for now
pub(super) fn change_size(server: &Server, word: &str, number: i64, wanted: &Wanted) -> Result<(), String> {
    let path = format!("/api/v3/{word}/{number}");
    let mut title = read(server, &path)?;
    let profiles = read(server, "/api/v3/qualityprofile")?;
    let now = title["qualityProfileId"].as_i64().unwrap_or(0);
    let chosen = profiles
        .as_array()
        .into_iter()
        .flatten()
        .any(|one| one["id"] == now && is_sized(one));
    if wanted.size == 0 && !chosen {
        return Ok(()); // set by the person, or never changed
    }
    let others = read(server, &format!("/api/v3/{word}"))?;
    let folders = read(server, "/api/v3/rootfolder")?;
    let (usual, _) = usual(&others, &profiles, &folders, wanted.item.anime).ok_or("it has no folder or quality yet")?;
    let wish = if wanted.size > 0 {
        sized(server, &profiles, usual, wanted.size)?
    } else {
        usual
    };
    if wish != now {
        title["qualityProfileId"] = wish.into();
        server.call("PUT", &path, Some(&title.to_string()))?;
    }
    Ok(())
}

fn is_sized(profile: &Value) -> bool {
    profile["name"].as_str().is_some_and(|name| name.starts_with(SIZED))
}

/// the number of the profile for this resolution. it is made the first time somebody asks for it
pub(super) fn sized(server: &Server, profiles: &Value, usual: i64, size: i64) -> Result<i64, String> {
    let name = format!("{SIZED}{size}p");
    let list = || profiles.as_array().into_iter().flatten();
    // the usual one knows what this person wants to avoid
    let mut made = match list()
        .find(|one| one["id"] == usual)
        .and_then(|one| up_to(one, size, &name))
    {
        Some(made) => made,
        None => up_to(&read(server, "/api/v3/qualityprofile/schema")?, size, &name)
            .ok_or("this resolution is not known there")?,
    };
    if let Some(old) = list().find(|one| one["name"] == name.as_str()) {
        let number = old["id"].as_i64().ok_or("the resolution has no number")?;
        // an earlier atlas took nothing but this resolution
        if ["items", "cutoff", "upgradeAllowed"]
            .iter()
            .any(|part| old[part] != made[part])
        {
            made["id"] = number.into();
            server.call(
                "PUT",
                &format!("/api/v3/qualityprofile/{number}"),
                Some(&made.to_string()),
            )?;
        }
        return Ok(number);
    }
    send(server, "/api/v3/qualityprofile", &made)?["id"]
        .as_i64()
        .ok_or("the resolution was not accepted".into())
}

/// a profile like this one, but for this resolution, or the best below it while nobody has that. None when it has
/// nothing for it. whether a better one replaces it later stays as it is in the usual profile. exact copies of discs
/// are left out, they are several times as large and look the same on nearly every screen
fn up_to(like: &Value, size: i64, name: &str) -> Option<Value> {
    /// anything smaller looks bad on every screen
    const LEAST: i64 = 720;
    fn fits(quality: &Value, size: i64) -> bool {
        let name = quality["name"].as_str().unwrap_or_default().to_lowercase();
        quality["resolution"]
            .as_i64()
            .is_some_and(|lines| (LEAST..=size).contains(&lines))
            && !["remux", "br-disk", "raw"].iter().any(|part| name.contains(part))
    }
    let mut made = like.clone();
    let mut best = None;
    for one in made["items"].as_array_mut()? {
        let group = one["items"].as_array().is_some_and(|inside| !inside.is_empty());
        let good = if group {
            one["items"]
                .as_array()?
                .iter()
                .all(|inside| fits(&inside["quality"], size))
        } else {
            fits(&one["quality"], size)
        };
        one["allowed"] = good.into();
        for inside in one["items"].as_array_mut().into_iter().flatten() {
            inside["allowed"] = good.into();
        }
        if good {
            // the list goes from worst to best
            let lines = if group {
                &one["items"][0]["quality"]["resolution"]
            } else {
                &one["quality"]["resolution"]
            };
            best = Some((
                lines == size,
                if group {
                    one["id"].clone()
                } else {
                    one["quality"]["id"].clone()
                },
            ));
        }
    }
    made["cutoff"] = best.filter(|(there, _)| *there)?.1;
    made["name"] = name.into();
    made.as_object_mut()?.remove("id");
    Some(made)
}

/// the quality and folder most titles of this kind have; for the very first title, a sensible one
pub fn usual(others: &Value, profiles: &Value, folders: &Value, anime: bool) -> Option<(i64, String)> {
    let list = |value: &Value| value.as_array().cloned().unwrap_or_default();
    let is_anime = |text: &Value| text.as_str().unwrap_or_default().to_lowercase().contains("anime");
    let alike: Vec<Value> = list(others)
        .into_iter()
        .filter(|one| {
            (one["seriesType"] == "anime" || is_anime(&one["rootFolderPath"]) || is_anime(&one["path"])) == anime
        })
        .collect();
    let mut counts: HashMap<i64, usize> = HashMap::new();
    let mut profiles = list(profiles);
    // one title in another resolution says nothing about the next
    let chosen: Vec<i64> = profiles
        .iter()
        .filter(|one| is_sized(one))
        .filter_map(|one| one["id"].as_i64())
        .collect();
    profiles.retain(|one| !is_sized(one));
    for id in alike
        .iter()
        .filter_map(|one| one["qualityProfileId"].as_i64())
        .filter(|id| !chosen.contains(id))
    {
        *counts.entry(id).or_default() += 1;
    }
    let most = counts
        .into_iter()
        .max_by_key(|(id, count)| (*count, -id))
        .map(|(id, _)| id);
    let named = |part: &str| {
        profiles
            .iter()
            .find(|one| one["name"].as_str().unwrap_or_default().contains(part))
    };
    let profile = most.or_else(|| named("1080p").or(profiles.first())?["id"].as_i64())?;
    let folders = list(folders);
    let folder = folders
        .iter()
        .find(|one| is_anime(&one["path"]) == anime)
        .or(folders.first())?["path"]
        .as_str()?;
    Some((profile, folder.to_string()))
}

pub(super) fn is_shared(folder: &str) -> bool {
    folder.starts_with("\\\\")
}

/// a folder of the program that is on a disk of this pc. true: it is there already, false: it goes beside the others
fn on_disk(folders: &Value, anime: bool, film: bool) -> Option<(String, bool)> {
    let paths: Vec<&str> = folders
        .as_array()?
        .iter()
        .filter_map(|one| one["path"].as_str())
        .filter(|path| !is_shared(path))
        .collect();
    if let Some(path) = paths.iter().find(|path| path.to_lowercase().contains("anime") == anime) {
        return Some((path.to_string(), true));
    }
    let (above, _) = paths.first()?.trim_end_matches('\\').rsplit_once('\\')?;
    let name = match (anime, film) {
        (false, true) => "Movies",
        (false, false) => "TV Shows",
        (true, true) => "Anime Movies",
        (true, false) => "Anime",
    };
    Some((format!("{above}\\{name}"), false))
}

pub(super) fn own_folder(server: &Server, folders: &Value, anime: bool, film: bool) -> Result<String, String> {
    let (folder, known) = on_disk(folders, anime, film).ok_or("there is no folder on this pc for it")?;
    if !known {
        std::fs::create_dir_all(&folder).map_err(|why| why.to_string())?;
        send(server, "/api/v3/rootfolder", &json!({"path": folder}))?;
    }
    Ok(folder)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_comes_to_this_pc_never_lands_in_a_shared_folder() {
        let folders = json!([{"path": "D:\\Media\\Anime Movies"}, {"path": "\\\\nas\\Media\\Movies"}]);
        assert_eq!(
            on_disk(&folders, false, true),
            Some(("D:\\Media\\Movies".into(), false))
        );
        assert_eq!(
            on_disk(&folders, true, true),
            Some(("D:\\Media\\Anime Movies".into(), true))
        );
        assert_eq!(on_disk(&json!([{"path": "\\\\nas\\Media\\Movies"}]), false, true), None);
    }

    #[test]
    fn makes_a_profile_for_a_resolution_and_the_best_below_it() {
        let quality = |id: i64, name: &str, size: i64| {
            json!({"quality": {"id": id, "name": name, "resolution": size},
            "items": [], "allowed": true})
        };
        let like = json!({"id": 10, "name": "Mine", "cutoff": 31, "upgradeAllowed": true, "minFormatScore": -5000,
            "items": [
            quality(4, "HDTV-720p", 720),
            {"id": 1001, "name": "1080p", "allowed": true, "items": [quality(3, "WEBDL-1080p", 1080), quality(7,
                "Bluray-1080p", 1080)]},
            quality(30, "Remux-1080p", 1080), quality(19, "Bluray-2160p", 2160), quality(31, "Remux-2160p", 2160)]});
        let made = up_to(&like, 1080, "Atlas 1080p").unwrap();
        let on: Vec<bool> = made["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|one| one["allowed"] == true)
            .collect();
        assert_eq!(on, [true, true, false, false, false]);
        assert!(
            made["cutoff"] == 1001
                && made["upgradeAllowed"] == true
                && made["minFormatScore"] == -5000
                && made["id"].is_null()
        );
        assert_eq!(up_to(&like, 2160, "x").unwrap()["cutoff"], 19);
        assert!(up_to(&like, 480, "x").is_none());
    }

    #[test]
    fn a_chosen_resolution_does_not_become_the_usual_one() {
        let others = json!([{"qualityProfileId": 9, "path": "D:\\TV\\A"}, {"qualityProfileId": 9, "path": "D:\\TV\\B"},
            {"qualityProfileId": 7, "path": "D:\\TV\\C"}]);
        let profiles = json!([{"id": 7, "name": "Mine"}, {"id": 9, "name": "Atlas 2160p"}]);
        assert_eq!(
            usual(&others, &profiles, &json!([{"path": "D:\\TV"}]), false),
            Some((7, "D:\\TV".into()))
        );
    }

    #[test]
    fn takes_the_quality_and_folder_most_titles_have() {
        let others = json!([{"qualityProfileId": 7, "path": "D:\\TV\\A"}, {"qualityProfileId": 7, "path": "D:\\TV\\B"},
                            {"qualityProfileId": 8, "path": "D:\\Anime\\C", "seriesType": "anime"}]);
        let profiles = json!([{"id": 1, "name": "Any"}, {"id": 4, "name": "HD-1080p"}]);
        let folders = json!([{"path": "D:\\TV"}, {"path": "D:\\Anime"}]);
        assert_eq!(usual(&others, &profiles, &folders, false), Some((7, "D:\\TV".into())));
        assert_eq!(usual(&others, &profiles, &folders, true), Some((8, "D:\\Anime".into())));
        assert_eq!(
            usual(&json!([]), &profiles, &folders, false),
            Some((4, "D:\\TV".into()))
        );
        assert_eq!(usual(&json!([]), &profiles, &json!([]), false), None);
    }
}
