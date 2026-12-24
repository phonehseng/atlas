//! the programs behind the downloads, for somebody who wants to look into them: their names and what each does

/// how it is called in the setup, its own name, and what it does
pub const LIST: [(&str, &str, &str); 5] = [
    ("sonarr", "Sonarr", "Follows shows and gets their episodes."),
    ("radarr", "Radarr", "Gets films."),
    ("prowlarr", "Prowlarr", "Searches the sites downloads come from."),
    ("qbittorrent", "qBittorrent", "Downloads the files."),
    ("bazarr", "Bazarr", "Finds subtitles."),
];
