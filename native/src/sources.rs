//! the sites prowlarr looks through: which ones are on, adding and removing them, and a file to hand the choice to
//! somebody else. the file holds names and addresses only, never an account
use crate::http::Server;
use serde_json::{Value, json};
use std::path::Path;

/// free and legal films, so a new setup finds something without anybody choosing anything
const FIRST: &str = "internetarchive";

#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    pub name: String,
    /// prowlarr's own word for the site
    pub site: String,
    pub language: String,
    /// its number in prowlarr when it is on
    pub on: Option<i64>,
    /// only for people with an account there
    pub account: bool,
}

fn read(server: &Server, path: &str) -> Result<Value, String> {
    serde_json::from_slice(&server.get(path)?).map_err(|e| e.to_string())
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

fn list(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

fn source(site: &Value, on: Option<i64>) -> Source {
    Source {
        name: text(site, "name").into(),
        site: text(site, "definitionName").into(),
        language: text(site, "language").split('-').next().unwrap_or_default().into(),
        on,
        account: text(site, "privacy") != "public",
    }
}

/// has films or shows, and isn't a site for adults
fn for_watching(site: &Value) -> bool {
    // the numbers every indexer uses for kinds of downloads, in thousands
    const FILMS: i64 = 2;
    const SHOWS: i64 = 5;
    const ADULT: i64 = 6;
    let kinds: Vec<i64> = list(&site["capabilities"]["categories"])
        .filter_map(|kind| kind["id"].as_i64())
        .map(|id| id / 1000)
        .collect();
    // general sites have a corner for adults as well; one without any other shelves is only that
    let general = kinds.iter().any(|kind| [1, 3, 4].contains(kind));
    kinds.iter().any(|kind| [FILMS, SHOWS].contains(kind)) && (general || !kinds.contains(&ADULT))
}

/// the ones that are on, then every open site there is, english ones first
pub fn all(server: &Server) -> Result<Vec<Source>, String> {
    let mine = read(server, "/api/v1/indexer")?;
    let offered = read(server, "/api/v1/indexer/schema")?;
    Ok(sorted(&mine, &offered))
}

fn sorted(mine: &Value, offered: &Value) -> Vec<Source> {
    let mut on: Vec<Source> = list(mine).map(|site| source(site, site["id"].as_i64())).collect();
    on.sort_by_key(|one| one.name.to_lowercase());
    let mut others: Vec<Source> = list(offered)
        .filter(|site| for_watching(site))
        .map(|site| source(site, None))
        .filter(|one| !one.account && !one.site.is_empty() && !on.iter().any(|known| known.site == one.site))
        .collect();
    others.sort_by_key(|one| (one.site != FIRST, one.language != "en", one.name.to_lowercase()));
    on.extend(others);
    on
}

/// a setup without any site gets the first one by itself. one that has some is left alone
pub fn first(server: &Server) -> Result<(), String> {
    if list(&read(server, "/api/v1/indexer")?).next().is_none() {
        add(server, &[(FIRST.into(), String::new())])?;
    }
    Ok(())
}

/// switches sites on: (prowlarr's word for it, address or nothing). says which ones didn't work
pub fn add(server: &Server, sites: &[(String, String)]) -> Result<Vec<String>, String> {
    let offered = read(server, "/api/v1/indexer/schema")?;
    let mine = read(server, "/api/v1/indexer")?;
    let profile = read(server, "/api/v1/appprofile")?[0]["id"].as_i64().unwrap_or(1);
    let helpers: Vec<Value> = list(&read(server, "/api/v1/indexerproxy")?)
        .flat_map(|one| list(&one["tags"]))
        .cloned()
        .collect();
    let mut failed = Vec::new();
    for (site, address) in sites {
        if list(&mine).any(|one| text(one, "definitionName") == site) {
            continue;
        }
        let Some(one) = list(&offered).find(|one| text(one, "definitionName") == site) else {
            failed.push(site.clone());
            continue;
        };
        let ready = ready(one, address, profile, &helpers);
        if text(one, "privacy") != "public"
            || server
                .call("POST", "/api/v1/indexer", Some(&ready.to_string()))
                .is_err()
        {
            failed.push(text(one, "name").to_string());
        }
    }
    tell_the_others(server);
    Ok(failed)
}

pub fn remove(server: &Server, number: i64) -> Result<(), String> {
    server.call("DELETE", &format!("/api/v1/indexer/{number}"), None)?;
    tell_the_others(server);
    Ok(())
}

/// sonarr and radarr search the sites prowlarr hands them
fn tell_the_others(server: &Server) {
    let _ = server.call(
        "POST",
        "/api/v1/command",
        Some(&json!({"name": "ApplicationIndexerSync"}).to_string()),
    );
}

/// what prowlarr wants to be sent for a site it offered
fn ready(offered: &Value, address: &str, profile: i64, helpers: &[Value]) -> Value {
    let mut site = offered.clone();
    site["enable"] = true.into();
    site["appProfileId"] = profile.into();
    // some sites only let browsers in; prowlarr has a helper for those when one is set up
    let guarded = list(&offered["fields"]).any(|field| text(field, "name") == "info_flaresolverr");
    if guarded {
        site["tags"] = Value::from(helpers.to_vec());
    }
    // a file from somebody else may only choose among the addresses prowlarr itself knows
    let known = list(&offered["indexerUrls"]).any(|one| one == address);
    for field in site["fields"].as_array_mut().into_iter().flatten() {
        if text(field, "name") == "baseUrl" {
            let first = offered["indexerUrls"][0].clone();
            if known {
                field["value"] = address.into();
            } else if text(field, "value").is_empty() {
                field["value"] = first;
            }
        }
    }
    site
}

/// writes the sites that are on to a file
pub fn save(server: &Server, file: &Path) -> Result<(), String> {
    let mine = read(server, "/api/v1/indexer")?;
    std::fs::write(file, serde_json::to_string_pretty(&to_file(&mine)).unwrap_or_default()).map_err(|e| e.to_string())
}

fn to_file(mine: &Value) -> Value {
    let sites: Vec<Value> = list(mine)
        .map(|one| {
            let address = list(&one["fields"])
                .find(|field| text(field, "name") == "baseUrl")
                .map(|field| text(field, "value"))
                .unwrap_or_default();
            json!({"name": text(one, "name"), "site": text(one, "definitionName"), "address": address})
        })
        .collect();
    json!({"atlas_sources": 1, "sources": sites})
}

/// adds the sites in a file; the answer is a sentence about how that went
pub fn load(server: &Server, file: &Path) -> Result<String, String> {
    const WRONG: &str = "That isn't a list of sources from Atlas.";
    let words = std::fs::read_to_string(file).map_err(|e| e.to_string())?;
    let sites = from_file(&serde_json::from_str(&words).unwrap_or_default());
    if sites.is_empty() {
        return Ok(WRONG.into());
    }
    let failed = add(server, &sites)?;
    Ok(if failed.is_empty() {
        "Your sources are ready.".into()
    } else {
        format!(
            "Ready, except for {}. They need an account or didn't answer.",
            failed.join(", ")
        )
    })
}

fn from_file(kept: &Value) -> Vec<(String, String)> {
    if kept["atlas_sources"] != 1 {
        return Vec::new();
    }
    list(&kept["sources"])
        .map(|one| (text(one, "site").to_string(), text(one, "address").to_string()))
        .filter(|one| !one.0.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offered() -> Value {
        json!([{"name": "Open", "definitionName": "open", "privacy": "public", "language": "en-US",
            "capabilities": {"categories": [{"id": 5000}]}, "indexerUrls": ["https://a/", "https://b/"],
                "fields": [{"name": "baseUrl"}, {"name": "info_flaresolverr"}]},
               {"name": "Members", "definitionName": "members", "privacy": "private", "language": "en-US",
                   "fields": []},
               {"name": "Archive", "definitionName": "internetarchive", "privacy": "public", "language": "en-US",
                   "capabilities": {"categories": [{"id": 2000}, {"id": 3000}]}, "fields": []},
               {"name": "Adults", "definitionName": "adults", "privacy": "public",
                   "capabilities": {"categories": [{"id": 6000}, {"id": 2000}]}, "fields": []},
               {"name": "Books", "definitionName": "books", "privacy": "public",
                   "capabilities": {"categories": [{"id": 7000}]}, "fields": []}])
    }

    #[test]
    fn lists_what_is_on_and_then_the_open_ones() {
        let mine = json!([{"id": 3, "name": "Members", "definitionName": "members", "privacy": "private"}]);
        let names: Vec<_> = sorted(&mine, &offered())
            .into_iter()
            .map(|one| (one.name, one.on))
            .collect();
        assert_eq!(
            names,
            [
                ("Members".into(), Some(3)),
                ("Archive".into(), None),
                ("Open".into(), None)
            ]
        );
    }

    #[test]
    fn a_file_carries_no_account_and_no_address_of_its_own() {
        let mine = json!([{"name": "Open", "definitionName": "open", "fields": [{"name": "baseUrl",
            "value": "https://b/"}, {"name": "password", "value": "hidden"}]}]);
        let file = to_file(&mine);
        assert!(!file.to_string().contains("hidden"));
        assert_eq!(from_file(&file), [("open".to_string(), "https://b/".to_string())]);
        let address = |wish: &str| ready(&offered()[0], wish, 1, &[json!(2)])["fields"][0]["value"].clone();
        assert_eq!(
            (address("https://b/"), address("https://evil/")),
            (json!("https://b/"), json!("https://a/"))
        );
        assert_eq!(ready(&offered()[0], "", 1, &[json!(2)])["tags"], json!([2]));
        assert!(from_file(&json!({"sources": [{"site": "open"}]})).is_empty());
    }
}
