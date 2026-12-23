//! what the pages ask of the downloads
use super::wanted::Part;
use crate::gone::Gone;
use crate::library::Item;
use std::path::PathBuf;

pub enum Order {
    /// a title, for a show whether to get all of it or only the first season, and how many lines the picture should
    /// have (0: what the other titles have)
    Get(Item, bool, i64),
    /// only these parts of a show, and the lines the picture should have
    Pick(Item, Vec<Part>, i64),
    /// deleted here, so the programs shouldn't fetch it again
    #[cfg_attr(not(windows), allow(dead_code))]
    Gone(Gone),
    /// changed their mind
    Cancel(String),
    /// this person downloads without a vpn
    WithoutVpn,
    /// whether the programs start with windows: Some to change it, None to only look
    OnlyWhenNeeded(Option<bool>),
    /// whether new episodes and films are looked for without being asked
    #[cfg_attr(not(windows), allow(dead_code))]
    LookAlone(bool),
    /// look for the newest episodes of every followed show, once
    #[cfg_attr(not(windows), allow(dead_code))]
    LookNow,
    /// whether the programs can do their work. true: opens them for that
    #[cfg_attr(not(windows), allow(dead_code))]
    Checkup(bool),
    /// closes the programs and opens them again
    #[cfg_attr(not(windows), allow(dead_code))]
    Restart,
    /// opens the page of one of the programs, for somebody who wants to look into it
    Open(&'static str),
    /// the short code of the language subtitles are looked for in
    Language(String),
    /// the sites downloads come from
    Sources(Change),
    /// the vpn was set up anew, so it is looked for again
    VpnChanged,
    /// the window is closing: say when the programs are closed too. true: finish the downloads first
    Close(bool),
    /// the window is wanted again after all
    Stay,
}

pub enum Change {
    Show,
    Add(String),
    Remove(i64),
    Save(PathBuf),
    Load(PathBuf),
}
