//! the programs that do the downloading: when they run, and what they are told besides titles
use super::orders::Change;
use super::wanted::Stage;
use super::{Getter, read};
use crate::app::Note;
use crate::gone::{self, Gone};
use crate::health::{self, Check, Fix};
use crate::helpers::{Helpers, Trouble};
use crate::http::Server;
use crate::languages;
use crate::library::now;
use crate::sources::{self, Source};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

/// subtitles and tidying up still happen after a download arrived
const IDLE: Duration = Duration::from_secs(300);
/// an episode that came out longer ago than this many days isn't new
const NEW: f64 = 90.0;

impl Getter {
    /// the newest episodes that are missing, of every show somebody follows. the answer is a sentence for the person
    pub(super) fn look_now(&mut self) -> Result<String, String> {
        self.helpers().start().map_err(trouble)?;
        let failed = |why: String| {
            crate::log::write(&format!("new episodes: {why}"));
            "That didn't work. Try again in a moment.".to_string()
        };
        let server = self.server(false).ok_or("Sonarr isn't set up on this PC yet.")?;
        let missing = "/api/v3/wanted/missing?page=1&pageSize=1000&monitored=true\
                       &sortKey=episodes.airDateUtc&sortDirection=descending";
        let list = read(&server, missing).map_err(failed)?;
        let new = newest(&list["records"], &crate::library::date(now() - NEW * 86400.0)[..10]);
        if new.is_empty() {
            return Ok("Nothing new is missing.".into());
        }
        let words = if new.len() == 1 {
            "Looking for 1 new episode.".into()
        } else {
            format!("Looking for {} new episodes.", new.len())
        };
        let answer = server
            .call(
                "POST",
                "/api/v3/command",
                Some(&json!({"name": "EpisodeSearch", "episodeIds": new}).to_string()),
            )
            .map_err(failed)?;
        self.looking = serde_json::from_slice::<Value>(&answer)
            .ok()
            .and_then(|one| one["id"].as_i64());
        Ok(words)
    }

    pub(super) fn check_up(&mut self, open: bool) -> Vec<Check> {
        if open && let Err(why) = self.helpers().start() {
            return vec![broken(why)];
        }
        let helpers = self.helpers();
        if !helpers.complete() {
            return vec![broken(Trouble::Missing)];
        }
        if !helpers.awake() {
            return vec![Check::good(
                "Download programs",
                "Ready. They are closed until you get something.",
            )];
        }
        health::programs(helpers)
    }

    /// the programs stay open until sonarr is through with it
    pub(super) fn still_looking(&mut self) -> bool {
        let Some(number) = self.looking else { return false };
        let runs = self
            .server(false)
            .and_then(|server| read(&server, &format!("/api/v3/command/{number}")).ok());
        if !runs.is_some_and(|one| one["status"] == "queued" || one["status"] == "started") {
            self.looking = None;
        }
        self.looking.is_some()
    }

    /// the list as it is after the change, and a sentence when there is something to say
    pub(super) fn sources(&mut self, change: Change) -> Result<(Vec<Source>, String), String> {
        self.helpers().start().map_err(trouble)?;
        let server = self
            .helpers()
            .server("prowlarr")
            .cloned()
            .ok_or("Prowlarr isn't set up on this PC yet.")?;
        let failed = |why: String| {
            crate::log::write(&format!("sources: {why}"));
            "That didn't work. Try again in a moment.".to_string()
        };
        let words = match change {
            Change::Show => sources::first(&server).map(|()| String::new()),
            Change::Add(site) => sources::add(&server, &[(site, String::new())]).map(|failed| {
                failed
                    .first()
                    .map(|name| format!("{name} didn't answer. Try another one."))
                    .unwrap_or_default()
            }),
            Change::Remove(number) => sources::remove(&server, number).map(|()| String::new()),
            Change::Save(file) => {
                sources::save(&server, &file).map(|()| "Saved. Give the file to anyone who uses Atlas.".to_string())
            }
            Change::Load(file) => sources::load(&server, &file),
        };
        let words = words.unwrap_or_else(failed);
        Ok((sources::all(&server).map_err(failed)?, words))
    }

    pub(super) fn busy(&self) -> bool {
        self.wanted.iter().any(|one| one.stage.busy())
    }

    pub(super) fn helpers(&mut self) -> &mut Helpers {
        let (home, use_vpn) = (&self.home, self.use_vpn);
        // they may have been set up since
        self.helpers.take_if(|helpers| !helpers.complete());
        self.helpers.get_or_insert_with(|| Helpers::find(home, use_vpn))
    }

    pub(super) fn switch_on(&mut self) {
        if let Err(why) = self.helpers().start() {
            if crate::vpn::LEAVING.load(std::sync::atomic::Ordering::Relaxed) {
                return; // it was only cut short, so the titles stay as they are for the next start
            }
            let stage = match why {
                Trouble::Missing => Stage::NotSetUp,
                Trouble::Vpn(name, choice) => Stage::Vpn(name, choice),
                Trouble::Other(why) => Stage::Failed(why),
            };
            let before: Vec<Stage> = self.wanted.iter().map(|one| one.stage.clone()).collect();
            for one in self.wanted.iter_mut().filter(|one| one.stage.busy()) {
                one.stage = stage.clone();
            }
            if self.wanted.iter().map(|one| &one.stage).ne(&before) {
                self.tell();
            }
        } else if let Some(server) = self.helpers().server("prowlarr").cloned()
            && let Err(why) = sources::first(&server)
        {
            crate::log::write(&format!("sources: {why}"));
        }
        self.tell_gone();
        self.tell_language();
        self.last_busy = Instant::now();
    }

    pub(super) fn tell_language(&mut self) {
        let Some(bazarr) = self
            .helpers()
            .server("bazarr")
            .filter(|server| !server.key.is_empty())
            .cloned()
        else {
            return;
        };
        if !self.language.is_empty()
            && let Err(why) = languages::fetch(&bazarr, &self.language)
        {
            crate::log::write(&format!("bazarr looks for subtitles as before: {why}"));
        }
    }

    /// what can't be told now, because the programs are closed, is kept for the next time
    pub(super) fn tell_gone(&mut self) {
        if self.gone.is_empty() {
            return;
        }
        let torrents = self.helpers().server("qbittorrent").cloned();
        let mut left = Vec::new();
        for gone in std::mem::take(&mut self.gone) {
            // nothing here downloads, so nothing comes back
            let Some(server) = self.server(gone.film) else { continue };
            if let Err(why) = gone::remove(&server, torrents.as_ref(), &gone, false) {
                crate::log::write(&format!("a deleted title isn't known to be gone yet: {why}"));
                left.push(gone);
            }
        }
        self.gone = left;
        let list: Vec<Value> = self.gone.iter().map(Gone::to_file).collect();
        let _ = std::fs::write(self.home.join("gone.json"), Value::from(list).to_string());
    }

    /// a vpn that dropped is connected again, or waited for, before anything goes on
    pub(super) fn keep_protected(&mut self) {
        let waiting = self.wanted.iter().any(|one| matches!(one.stage, Stage::Vpn(..)));
        let down = self.helpers().unprotected();
        // one that can only be waited for is looked at, not started, until it is there
        let can_switch = self.helpers().vpn.as_ref().is_some_and(|vpn| vpn.switches());
        if down && (can_switch || !waiting) || !down && waiting {
            for one in self
                .wanted
                .iter_mut()
                .filter(|one| matches!(one.stage, Stage::Vpn(..)) && !down)
            {
                one.stage = Stage::Starting;
                one.since = now();
            }
            self.switch_on();
        }
    }

    pub(super) fn switch_off(&mut self) {
        if let Some(helpers) = self.helpers.as_mut().filter(|helpers| helpers.any_ours()) {
            helpers.stop();
        }
        if self.closing {
            self.post.send(Note::Closed);
        }
    }

    pub(super) fn server(&mut self, film: bool) -> Option<Server> {
        self.helpers().server(if film { "radarr" } else { "sonarr" }).cloned()
    }
}

/// why a page can't do its work now, as a sentence for the person
pub(super) fn trouble(why: Trouble) -> String {
    match why {
        Trouble::Missing => "Atlas needs a few free programs first. Set them up under Settings, Downloads.".into(),
        Trouble::Vpn(name, _) if name == crate::vpn::PRIVATE => {
            "The VPN for downloads isn't connecting. Try again in a moment.".into()
        }
        Trouble::Vpn(name, _) if name == crate::vpn::NONE => {
            "Set up a VPN first, under Settings, Downloads. Then try again.".into()
        }
        Trouble::Vpn(name, _) => format!("Connect {name} first, then try again."),
        Trouble::Other(why) => why,
    }
}

pub(super) fn broken(why: Trouble) -> Check {
    let (words, fix) = match why {
        Trouble::Missing => (
            "They aren't set up yet. Atlas plays what you have without them, and needs them to download.".into(),
            Fix::Programs,
        ),
        Trouble::Vpn(..) => (trouble(why), Fix::Vpn),
        Trouble::Other(why) => (why, Fix::Restart),
    };
    Check::bad("Download programs", words, fix)
}

/// the numbers of the episodes that came out on this day or later
pub(super) fn newest(list: &Value, since: &str) -> Vec<i64> {
    let list = list.as_array().into_iter().flatten();
    list.filter(|one| one["airDateUtc"].as_str().is_some_and(|date| date >= since))
        .filter_map(|one| one["id"].as_i64())
        .collect()
}

/// tests can't wait that long
pub(super) fn idle() -> Duration {
    let test = if cfg!(debug_assertions) {
        std::env::var("ATLAS_IDLE").ok()
    } else {
        None
    };
    test.and_then(|seconds| seconds.parse().ok())
        .map(Duration::from_secs)
        .unwrap_or(IDLE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::get::profiles::sized;

    /// needs radarr and sonarr running, and leaves them as they were: cargo test real_profiles -- --ignored
    #[test]
    #[ignore]
    fn real_profiles() {
        let helpers = Helpers::find(&std::env::temp_dir(), true);
        for id in ["radarr", "sonarr"] {
            let server = helpers.server(id).unwrap();
            let before = read(server, "/api/v3/qualityprofile").unwrap();
            for size in [2160, 1080, 720] {
                let number = sized(server, &before, before[0]["id"].as_i64().unwrap(), size).unwrap();
                let made = read(server, &format!("/api/v3/qualityprofile/{number}")).unwrap();
                println!("{id} {} {number}", made["name"]);
                if !before.as_array().unwrap().iter().any(|one| one["id"] == number) {
                    server
                        .call("DELETE", &format!("/api/v3/qualityprofile/{number}"), None)
                        .unwrap();
                }
            }
        }
    }
}
