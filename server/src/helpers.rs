//! the download programs beside atlas, each in its own container and always on
use crate::autostart::State;
use crate::http::Server;
use crate::vpn::Vpn;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

const PROGRAMS: [(&str, u16); 3] = [("prowlarr", 9696), ("sonarr", 8989), ("radarr", 7878)];

pub struct Helpers {
    servers: HashMap<&'static str, Server>,
    pub vpn: Option<Vpn>,
}

/// why nothing can be downloaded now
pub enum Trouble {
    Missing,
    Vpn(String, bool),
    Other(String),
}

impl Helpers {
    /// each made a key for itself, which is in its settings
    pub fn find(_home: &Path, _use_vpn: bool) -> Self {
        let folder = PathBuf::from(crate::setting("ATLAS_PROGRAMS", "/programs"));
        let mut servers: HashMap<_, _> = PROGRAMS
            .iter()
            .filter_map(|(name, port)| {
                let text = std::fs::read_to_string(folder.join(name).join("config.xml")).ok()?;
                let key = text.split_once("<ApiKey>")?.1.split_once("</ApiKey>")?.0.to_string();
                let address = crate::setting(
                    &format!("ATLAS_{}", name.to_uppercase()),
                    &format!("http://{name}:{port}"),
                );
                Some((
                    *name,
                    Server {
                        address,
                        key,
                        ..Server::default()
                    },
                ))
            })
            .collect();
        if let Some(key) = std::fs::read_to_string(folder.join("bazarr/config/config.yaml"))
            .ok()
            .and_then(|text| crate::languages::key_in(&text))
        {
            servers.insert(
                "bazarr",
                Server {
                    address: crate::setting("ATLAS_BAZARR", "http://bazarr:6767"),
                    key,
                    ..Server::default()
                },
            );
        }
        // it shares the vpn's network, and trusts the programs beside it without a key
        servers.insert(
            "qbittorrent",
            Server::public(&crate::setting("ATLAS_QBITTORRENT", "http://vpn:8085")),
        );
        Self { servers, vpn: None }
    }

    /// the programs beside atlas are in the vpn's own network already
    pub fn open_searches() {}

    pub fn complete(&self) -> bool {
        PROGRAMS.iter().all(|(name, _)| self.servers.contains_key(name))
    }

    pub fn server(&self, id: &str) -> Option<&Server> {
        self.servers.get(id)
    }

    pub fn start(&mut self) -> Result<(), Trouble> {
        if self.complete() { Ok(()) } else { Err(Trouble::Missing) }
    }

    /// always on
    pub fn awake(&self) -> bool {
        true
    }

    /// their containers are docker's to restart
    pub fn restart(&mut self) -> Result<(), Trouble> {
        self.start()
    }

    /// none was started by atlas, so none is closed by it
    pub fn any_ours(&self) -> bool {
        false
    }

    pub fn downloading(&self) -> bool {
        false
    }

    /// qbittorrent can't be: its only network is the vpn's
    pub fn unprotected(&self) -> bool {
        false
    }

    pub fn autostart(&self) -> State {
        State::AlwaysOn
    }

    pub fn only_when_needed(&mut self, _on: bool) -> State {
        State::AlwaysOn
    }

    pub fn look_alone(&mut self, _on: bool) -> State {
        State::AlwaysOn
    }

    pub fn stop(&mut self) {}
}
