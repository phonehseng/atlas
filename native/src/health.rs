//! looks whether the download programs can do their work, and says in plain words what is wrong.
//! nobody should need to know their names or open their pages to find that out
use crate::helpers::Helpers;
use serde_json::Value;

/// with less than this a film in 4k may not fit
pub const LITTLE: u64 = 40_000_000_000;

/// the page where a person can do something about it
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fix {
    Nothing,
    Folders,
    Space,
    Programs,
    Vpn,
    Sources,
    Nas,
    /// closing the download programs and starting them again usually helps
    Restart,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Check {
    pub name: String,
    pub words: String,
    pub good: bool,
    pub fix: Fix,
}

impl Check {
    pub fn good(name: &str, words: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            words: words.into(),
            good: true,
            fix: Fix::Nothing,
        }
    }

    pub fn bad(name: &str, words: impl Into<String>, fix: Fix) -> Self {
        Self {
            name: name.into(),
            words: words.into(),
            good: false,
            fix,
        }
    }
}

/// everything about programs that should be running now
pub fn programs(helpers: &Helpers) -> Vec<Check> {
    let ask = |id: &str, path: &str| {
        let bytes = helpers.server(id)?.get(path).ok()?;
        serde_json::from_slice::<Value>(&bytes).ok()
    };
    let silent: Vec<&str> = [
        ("prowlarr", "/ping"),
        ("sonarr", "/ping"),
        ("radarr", "/ping"),
        ("qbittorrent", "/api/v2/app/version"),
    ]
    .into_iter()
    .filter(|(id, path)| helpers.server(id).is_none_or(|server| server.get(path).is_err()))
    .map(|(id, _)| id)
    .collect();
    let mut list = vec![if silent.is_empty() {
        Check::good("Download programs", "They run and answer.")
    } else {
        Check::bad(
            "Download programs",
            format!("No answer from {}. Restarting them usually helps.", silent.join(", ")),
            Fix::Restart,
        )
    }];
    if let Some(sites) = ask("prowlarr", "/api/v1/indexer") {
        list.push(sites_check(
            &sites,
            &ask("prowlarr", "/api/v1/indexerstatus").unwrap_or_default(),
        ));
    }
    if let Some(state) = ask("qbittorrent", "/api/v2/transfer/info") {
        list.push(connection_check(&state));
    }
    let folders: Vec<Value> = ["sonarr", "radarr"]
        .iter()
        .filter_map(|id| ask(id, "/api/v3/rootfolder"))
        .flat_map(|all| all.as_array().cloned().unwrap_or_default())
        .collect();
    list.extend(folder_check(&folders));
    list
}

fn sites_check(sites: &Value, resting: &Value) -> Check {
    let name = "Where downloads come from";
    let on: Vec<&Value> = sites
        .as_array()
        .into_iter()
        .flatten()
        .filter(|site| site["enable"] == true)
        .collect();
    let rests = |site: &Value| {
        resting
            .as_array()
            .into_iter()
            .flatten()
            .any(|one| one["indexerId"] == site["id"])
    };
    let silent = on.iter().filter(|site| rests(site)).count();
    match on.len() {
        0 => Check::bad(name, "No site is on, so nothing can be found.", Fix::Sources),
        all if silent == all => Check::bad(
            name,
            "None of the sites answer right now. Add another one, or try again later.",
            Fix::Sources,
        ),
        all if silent > 0 => Check::good(
            name,
            format!("{} of {all} sites answer, which is enough.", all - silent),
        ),
        1 => Check::good(name, "1 site is on. With more of them, more is found."),
        all => Check::good(name, format!("All {all} sites answer.")),
    }
}

fn connection_check(state: &Value) -> Check {
    let name = "Connection for downloads";
    if state["connection_status"] == "disconnected" {
        Check::bad(name, "Downloads have no connection. The VPN may be off.", Fix::Vpn)
    } else {
        Check::good(name, "Downloads can reach the internet.")
    }
}

/// None: these programs have no folder yet, and get one with the first download
fn folder_check(folders: &[Value]) -> Option<Check> {
    let name = "Folders for downloads";
    if let Some(lost) = folders.iter().find(|folder| folder["accessible"] == false) {
        let path = lost["path"].as_str().unwrap_or_default();
        return Some(Check::bad(
            name,
            format!("{path} can't be reached. Is that disk plugged in?"),
            Fix::Nothing,
        ));
    }
    let least = folders.iter().filter_map(|folder| folder["freeSpace"].as_u64()).min()?;
    Some(if least < LITTLE {
        Check::bad(
            name,
            format!(
                "Only {} GB are free, so a large film may not fit.",
                least / 1_000_000_000
            ),
            Fix::Space,
        )
    } else {
        Check::good(name, format!("{} GB are free.", least / 1_000_000_000))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_few_silent_sites_are_no_problem_and_all_of_them_are() {
        let sites = json!([{"id": 1, "enable": true}, {"id": 2, "enable": true}, {"id": 3, "enable": false}]);
        assert!(sites_check(&sites, &json!([])).good);
        assert!(
            sites_check(&sites, &json!([{"indexerId": 1}]))
                .words
                .starts_with("1 of 2")
        );
        assert_eq!(
            sites_check(&sites, &json!([{"indexerId": 1}, {"indexerId": 2}])).fix,
            Fix::Sources
        );
        assert!(!sites_check(&json!([{"id": 3, "enable": false}]), &json!([])).good);
    }

    #[test]
    fn says_when_the_disk_is_gone_or_nearly_full() {
        let folder = |free: u64, there: bool| json!({"path": "/media/Movies", "accessible": there, "freeSpace": free});
        assert!(folder_check(&[folder(900_000_000_000, true)]).unwrap().good);
        assert_eq!(
            folder_check(&[folder(900_000_000_000, true), folder(3_000_000_000, true)])
                .unwrap()
                .fix,
            Fix::Space
        );
        assert!(folder_check(&[folder(0, false)]).unwrap().words.contains("plugged in"));
        assert!(folder_check(&[]).is_none());
    }

    #[test]
    fn a_dropped_connection_points_at_the_vpn() {
        assert_eq!(
            connection_check(&json!({"connection_status": "disconnected"})).fix,
            Fix::Vpn
        );
        assert!(connection_check(&json!({"connection_status": "firewalled"})).good);
    }
}
