//! atlas without a window: gets titles with the programs beside it and serves a page for every phone and computer at
//! home. people sign in with their jellyfin account, and jellyfin sends them the films
// what both versions of atlas do the same way is only written once, over there. each uses a part of it
#![allow(dead_code)]
mod adopt;
mod app;
mod asks;
mod autostart;
mod backup;
mod beside;
mod door;
mod follow;
mod helpers;
mod http;
mod live;
mod log;
mod nas;
mod people;
mod sweep;
mod vpn;
mod web;
mod words;

#[path = "../../native/src/credits.rs"]
mod credits;
#[path = "../../native/src/discover.rs"]
mod discover;
// its parts are in its own folder, where both versions find them
#[path = "../../native/src/get/mod.rs"]
mod get;
#[path = "../../native/src/gone.rs"]
mod gone;
#[path = "../../native/src/health.rs"]
mod health;
#[path = "../../native/src/languages.rs"]
mod languages;
#[path = "../../native/src/library.rs"]
mod library;
#[path = "../../native/src/lookup.rs"]
mod lookup;
#[path = "../../native/src/packs.rs"]
mod packs;
#[path = "../../native/src/programs.rs"]
mod programs;
#[path = "../../native/src/scores.rs"]
mod scores;
#[path = "../../native/src/sources.rs"]
mod sources;
#[path = "../../native/src/tunarr.rs"]
mod tunarr;
#[path = "../../native/src/weight.rs"]
mod weight;

use std::path::PathBuf;

/// a setting from the environment, which is how containers get theirs
fn setting(name: &str, usual: &str) -> String {
    std::env::var(name)
        .ok()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| usual.into())
}

/// where the page is. the doors to the programs follow it
fn page_port() -> u16 {
    setting("ATLAS_PORT", "8700").parse().unwrap_or(8700)
}

fn main() {
    let port = page_port();
    // "atlas-server status" in a terminal, for somebody who has no browser at hand
    if std::env::args().nth(1).as_deref() == Some("status") {
        match http::Server::public(&format!("http://127.0.0.1:{port}")).get("/status") {
            Ok(words) => print!("{}", String::from_utf8_lossy(&words)),
            Err(why) => {
                eprintln!("Atlas isn't running: {why}");
                std::process::exit(1);
            }
        }
        return;
    }
    // "atlas-server jellyfin" tells install.sh whether jellyfin can be reached from in here, where a firewall may be between
    if std::env::args().nth(1).as_deref() == Some("jellyfin") {
        let address = setting("ATLAS_JELLYFIN", "http://jellyfin:8096");
        if let Err(why) = http::Server::public(&address).get("/System/Info/Public") {
            eprintln!("Jellyfin doesn't answer at {address}: {why}");
            std::process::exit(1);
        }
        println!("Jellyfin answers at {address}");
        return;
    }
    let home = PathBuf::from(setting("ATLAS_HOME", "/data"));
    if let Err(why) = std::fs::create_dir_all(&home) {
        log::write(&format!("nothing can be kept in {}: {why}", home.display()));
    }
    let post = app::Post::default();
    let asks = asks::Asks::open(home.join("asks.json"));
    let orders = get::start(home.clone(), true, post.clone());
    adopt::start();
    sweep::start();
    backup::start(home.clone());
    beside::start();
    log::write(&format!("atlas {} listens on port {port}", env!("CARGO_PKG_VERSION")));
    web::serve(&format!("0.0.0.0:{port}"), post, orders, asks, &home);
}
