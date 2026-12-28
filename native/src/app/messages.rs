//! what the parts of atlas say to each other: the pages there are, what a click does, and what comes back from other
//! threads
use super::WM_NOTE;
use crate::art::Pixels;
use crate::discover::Guide;
use crate::frames::Frame;
use crate::get::Wanted;
use crate::health::Check;
use crate::library::{Item, Library, Shelf};
use crate::mpv::Event;
use crate::sources::Source;
use crate::trailers::Trailer;
use crate::{autostart, keep, live, nas, space};
use serde_json::Value;
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Debug, PartialEq)]
pub enum View {
    Nas,
    Home,
    Shelf(Shelf),
    Search,
    /// the tv channels and what is on
    Live,
    Title(usize),
    /// the films of one series
    Set(String),
    /// where downloads come from
    Sources,
    /// saving space, on or off
    Space,
    /// whether the download programs start with windows
    Programs,
    /// the vpn only downloads use
    Vpn,
    Settings,
    /// where the tv channels come from
    Tunarr,
    /// where the films and shows are
    Folders,
    /// everything about playing
    Watching,
    /// how sharp downloads are, and the way to the pages about them
    Downloads,
    /// what works and what doesn't
    Fix,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Do {
    /// one of the choices in the settings, by its name there
    Choose(&'static str, Value),
    /// one of the programs behind the downloads, by its id and name
    OpenProgram(&'static str, &'static str),
    OpenJellyfin,
    OpenNas,
    /// a language for subtitles, empty for none at all, or None for what fits the video
    Subtitles(Option<String>),
    /// everything about playing back to how it was
    UsualWatching,
    RemoveFolder(String),
    LookAgain,
    /// true: asks for a folder for copies from the nas. false: any with room
    KeepFolder(bool),
    /// true: opens the download programs for it
    CheckUp(bool),
    RestartPrograms,
    FreshPictures,
    Report,
    Go(View),
    /// to the page before this one, where it was left
    Back,
    Search,
    Open(usize),
    /// slides this row of the first page, forward or back
    TurnRow(String, bool),
    /// an item, and whether to ignore where it was left
    Play(usize, bool),
    Season(i64),
    /// a tv channel, by its id
    Channel(String),
    UseTunarr,
    Video,
    /// choose where the films and shows are
    Folder,
    /// download a title; for a show, all of it or only the first season
    Get(usize, bool),
    /// a season of the show on this page and one of its episodes, 0 for the whole season
    Pick(i64, i64),
    /// looks for the same again
    Again(usize),
    Cancel(usize),
    /// the lines the picture of the next download should have, 0 for the usual
    Size(i64),
    SaveSpace(bool),
    /// asks first
    Delete(usize),
    ReallyDelete,
    Keep,
    /// copies this video from the nas, or stops doing that
    KeepHere(usize),
    /// the same for a season of the show on this page
    KeepSeason(i64),
    DontKeep(Vec<String>),
    /// looks for a nas, connects to this one or to the address that was typed, and forgets it again
    NasFind,
    /// connects to the one that was noticed, and shows how that goes. or never offers one again
    NasTake(String),
    NasNotNow,
    NasConnect(Option<String>),
    NasStop,
    NasLeave,
    /// with a nas: whether new downloads come to this pc instead
    GetHere(bool),
    /// its page in the browser
    NasPage(String),
    DeleteWatched(bool),
    OnlyWhenNeeded(bool),
    LookAlone(bool),
    LookNow,
    WithoutVpn,
    /// true: the person's own vpn for everything on this pc. false: one only for downloads
    WholeVpn(bool),
    /// one of the vpns there are, to begin with
    Provider(usize),
    /// its page in the browser
    ProviderPage,
    /// its connection file, or its login when it has none
    ProviderFile,
    SetUp,
    AddSource(String),
    RemoveSource(i64),
    /// true: write the sources to a file. false: read them from one
    SourcesFile(bool),
}

pub enum Note {
    Library(Box<Library>),
    /// the folders were read, whatever came of it
    Looked,
    /// titles worth getting
    Suggestions(Vec<Item>),
    /// the next ones for a page that goes on, or None when they couldn't be fetched
    More(Option<Vec<Item>>),
    /// what a search found beyond the library, or None when there was no way to look
    Found(String, Option<Vec<Item>>),
    About(Box<Item>),
    /// a title and what critics and fans think of it
    Scores(String, Vec<String>),
    /// a title's id and its trailer, or that there is none
    Trailer(String, Option<Trailer>),
    Guide(Box<Guide>),
    /// everything being downloaded, whenever something about it changes
    Getting(Vec<Wanted>),
    Nas(nas::State),
    /// connected, with the sign-in to remember, or not any more
    NasIs(Option<(nas::Saved, String)>),
    /// one that was noticed at home, by its address and name, or that there is none
    NasNearby(Option<(String, String)>),
    /// something may be new there
    NasNew,
    NasGetting(Vec<Wanted>),
    /// what went wrong there, and with which title when it was about one
    NasSays(String, String),
    /// a page of it that somebody has to see
    NasPage(String),
    /// subtitles beside this video
    NasWords(String, Vec<nas::Words>),
    /// the tv channels there are now
    Live(live::State),
    /// what is being copied from there
    Keeping(Vec<keep::One>),
    /// a copy is complete, in this folder
    Kept {
        root: PathBuf,
        path: PathBuf,
        id: String,
    },
    /// files were deleted, or this one somebody chose couldn't be
    Deleted(Option<PathBuf>),
    Closed,
    Space(space::State),
    Autostart(autostart::State),
    /// what came of looking for new episodes
    NewEpisodes(String),
    /// where the page of a program is, or why it can't be opened
    Program(Result<String, String>),
    /// a part of what was looked at, and how it is
    Checkup(Vec<Check>),
    /// the vpn was set up, or why not
    Tunnel(Option<String>),
    /// the sites, and a sentence when something is to be said
    Sources(Vec<Source>, String),
    /// an episode's id and where its credits are
    Segments(String, String),
    Art(Pixels),
    /// a picture for the timeline
    Frame(Frame),
    /// numbered by player, so the last words of a closed one are ignored
    Video(u32, Event),
}

/// lets other threads leave a note and wake the window
#[derive(Clone)]
pub struct Post {
    pub(super) sender: Sender<Note>,
    pub(super) window: isize,
}

impl Post {
    pub fn new(sender: Sender<Note>, window: HWND) -> Self {
        Self {
            sender,
            window: window.0 as isize,
        }
    }
    pub fn send(&self, note: Note) {
        if self.sender.send(note).is_ok() {
            let _ = unsafe { PostMessageW(Some(HWND(self.window as *mut _)), WM_NOTE, WPARAM(0), LPARAM(0)) };
        }
    }
}

/// one that nobody listens to, as the version for a nas has it, so both compile the same tests
#[cfg(test)]
impl Default for Post {
    fn default() -> Self {
        Self::new(std::sync::mpsc::channel().0, HWND::default())
    }
}
