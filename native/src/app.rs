//! the window's state and what clicks, keys and the video do to it
use crate::art::{Art, Pixels};
use crate::autostart;
use crate::checkup;
use crate::discover::{Ask, Guide};
use crate::fill::Keeper;
use crate::frames::{self, Frame, Spot};
use crate::get::{Change, Order, Stage, Wanted};
use crate::gfx::{Canvas, Factories, Rect};
use crate::gone::Gone;
use crate::health::Check;
use crate::keep::{self, Keep};
use crate::library::{Item, Kind, Library, Shelf};
use crate::menu::{Entry, Pick};
use crate::mpv::Event;
use crate::nas;
use crate::page;
use crate::player::{Mode, Player, SUBTITLE_SIZES, Then, Tracks, wanted_track};
use crate::settings::Settings;
use crate::sources::Source;
use crate::space::{self, Candidate, Saver};
use crate::taste::Taste;
use crate::trailers::{Trailer, Wish};
use crate::tunnel;
use crate::upscale::{self, Method};
use crate::vpn;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap;
use windows::Win32::Graphics::Dwm::{
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DEFAULT, DWMWCP_ROUND, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromRect,
    MonitorFromWindow,
};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// something waits in the channel
pub const WM_NOTE: u32 = WM_APP + 1;
/// open one of the player's menus: 0 for subtitles and sound, 1 for speed and sharpness (a menu runs its own message
/// loop, so it can't open mid-click)
pub const WM_TRACKS: u32 = WM_APP + 2;
/// open windows' folder picker, for the same reason
pub const WM_FOLDER: u32 = WM_APP + 3;
/// with it: the folder is for copies from the nas
pub const KEPT: usize = 1;
/// the download programs are closed, so the app can end
pub const WM_CLOSED: u32 = WM_APP + 4;
/// open windows' save or open dialog for the list of sources (wparam: 1 to save)
pub const WM_SOURCES: u32 = WM_APP + 5;
/// asks for a vpn's connection file
pub const WM_TUNNEL: u32 = WM_APP + 6;
/// tests ask for a picture of the page
#[cfg(debug_assertions)]
pub const WM_SAVE_FRAME: u32 = WM_APP + 9;
/// tests choose from a menu without one covering the screen (wparam: which menu, lparam: the choice, 0 for none)
#[cfg(debug_assertions)]
pub const WM_TEST_MENU: u32 = WM_APP + 8;
pub const CLIP_TIMER: usize = 1;
pub const HIDE_TIMER: usize = 2;
/// runs only while another window covers this one
pub const COVERED_TIMER: usize = 3;
pub const PEEK_TIMER: usize = 4;
/// how long a picture says that there is no trailer
const NO_TRAILER: Duration = Duration::from_secs(3);
/// the line in the search bar that shows where letters go
pub const CARET_TIMER: usize = 5;
/// how long the mouse rests on a title before its preview opens: passing over it on the way elsewhere shouldn't
const PEEK_DELAY: u32 = 450;
const CLIP_DELAY: u32 = 600;
const CONTROLS_STAY: Duration = Duration::from_millis(2500);
/// long enough to notice the button that skips an intro
const INTRO_STAY: Duration = Duration::from_secs(6);
/// the click that closes a menu also reaches the picture behind it, where it would pause
const AFTER_MENU: Duration = Duration::from_millis(250);
/// the choices about playing, by their names in the settings
const WATCHING: [&str; 12] = [
    "fullscreen_on_play",
    "autoplay_next",
    "skip_intros",
    "credits_mini",
    "previews",
    "subtitles",
    "sub_size",
    "language",
    "sound_language",
    "passthrough",
    "upscaling",
    "hwdec",
];
/// the others that say something to a person who helps
const ELSEWHERE: [&str; 6] = [
    "download_size",
    "get_here",
    "use_vpn",
    "vpn_whole_pc",
    "save_space",
    "delete_watched",
];
const SPEEDS: [f64; 7] = [0.5, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0];
const SKIP: f64 = 10.0;
/// the genres a page that goes on takes turns with
const FEED_GENRES: usize = 6;
/// after this many answers without anything new there is nothing left to show
const ENOUGH: usize = 20;
/// how long to leave a site alone that can't be reached
const TRY_AGAIN: Duration = Duration::from_secs(15);
const SLIDE: f32 = 0.28;
/// the small window, in drawing units: its first width, how small it may get, and how near an edge pulls it larger
const MINI: f32 = 460.0;
const MINI_LEAST: f32 = 240.0;
const MINI_EDGE: f32 = 14.0;

#[derive(Clone, Debug, PartialEq)]
pub enum View {
    Nas,
    Home,
    Shelf(Shelf),
    Search,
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
    /// an item, and whether to ignore where it was left
    Play(usize, bool),
    Season(i64),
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
    /// something may be new there
    NasNew,
    NasGetting(Vec<Wanted>),
    /// what went wrong there, and with which title when it was about one
    NasSays(String, String),
    /// a page of it that somebody has to see
    NasPage(String),
    /// subtitles beside this video
    NasWords(String, Vec<nas::Words>),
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
    sender: Sender<Note>,
    window: isize,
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

/// the card with a clip and a description that opens over a title the mouse rests on
pub struct Peek {
    pub title: usize,
    pub from: Rect,
    pub card: Rect,
    pub since: Instant,
}

/// a hand on the small window: moving it, or pulling one of its corners
struct Grip {
    mouse: (i32, i32),
    window: RECT,
    /// the corner being pulled: left or right, top or bottom
    corner: Option<(bool, bool)>,
    moved: bool,
}

struct Slide {
    from: Rect,
    since: Instant,
}

pub struct App {
    pub window: HWND,
    pub host: HWND,
    pub bar: HWND,
    canvas: Option<Canvas>,
    bar_canvas: Option<Canvas>,
    /// the small window above the timeline, what it shows, and the last picture that was asked for
    frame_window: HWND,
    frame_canvas: Option<Canvas>,
    frames: Option<Sender<Spot>>,
    pub still: Option<Frame>,
    still_picture: Option<ID2D1Bitmap>,
    still_wish: Option<Spot>,
    pub settings: Settings,
    pub library: Library,
    pub loaded: bool,
    /// a newer copy of the library, waiting for a film to end
    next_library: Option<Box<Library>>,
    /// the folders were read at least once since they were chosen
    pub looked: bool,
    keeper: Keeper,
    asks: Sender<Ask>,
    trailers: Sender<Wish>,
    /// the sound of clips, until atlas is closed
    clip_sound: bool,
    /// the title whose trailer is being fetched, since when, and whether there turned out to be none
    seeking: Option<(String, Instant, bool)>,
    /// the last title whose trailer was found a second time
    found_again: String,
    orders: Sender<Order>,
    pub getting: Vec<Wanted>,
    nas: Sender<nas::Ask>,
    pub nas_state: nas::State,
    nas_getting: Vec<Wanted>,
    /// what somebody types as its address
    pub nas_address: String,
    keep: Keep,
    pub keeping: Vec<keep::One>,
    saver: Saver,
    pub space: space::State,
    pub autostart: autostart::State,
    /// what came of looking for new episodes, or that it is on its way
    pub new_episodes: String,
    /// what became of opening one of the programs
    pub visiting: String,
    /// what critics and fans think of the title that is open
    pub scores: (String, Vec<String>),
    pub sources: Vec<Source>,
    /// what the last look at everything found, and how many answers are still on their way
    pub checks: Vec<Check>,
    pub checking: u8,
    /// waiting for the list of sources to change
    pub asking: bool,
    /// the vpn that is being set up, and what went wrong with it
    pub provider: Option<usize>,
    pub tunnel_words: Option<String>,
    /// the person's own vpn on this pc, and whether atlas can turn it on
    pub own_vpn: Option<(String, bool)>,
    /// whose vpn downloads go through now
    pub tunnel: Option<String>,
    asked: bool,
    /// the last search beyond the library, and what it found
    pub found: (String, Vec<usize>),
    /// that search never reached the internet
    pub offline: bool,
    pub taste: Taste,
    /// titles worth getting, in the order they are shown. it only grows, so nothing moves under a person who scrolls
    pub feed: Vec<usize>,
    /// waiting for the next ones
    pub fetching: bool,
    /// how often more was asked for, and how often in a row nothing new came
    steps: usize,
    in_vain: usize,
    /// when the site couldn't be reached
    unreachable: Option<Instant>,
    /// a title and what goes with it; working that out for each frame would be slow with thousands of titles
    beside: Option<(usize, Vec<usize>)>,
    pub art: Art,
    pub player: Option<Player>,
    player_number: u32,
    post: Post,
    notes: Receiver<Note>,
    pub view: View,
    back: Vec<(View, f32)>,
    /// the film or episode a watch page is about
    pub current: usize,
    pub season: i64,
    /// the title somebody may want to delete, once they said so
    pub sure: Option<Sure>,
    /// every episode there is of the show that was opened last
    guide: Option<Box<Guide>>,
    pub query: String,
    pub notice: String,
    pub scroll: f32,
    scroll_to: f32,
    pub deepest: f32,
    pub zones: Vec<(Rect, Do)>,
    pub mouse: (f32, f32),
    pub dragging: Option<f32>,
    dragging_volume: bool,
    /// the mouse over the controls, or a place outside them
    pub bar_mouse: (f32, f32),
    menu_open: bool,
    menu_closed: Instant,
    /// the title under the mouse and where it is, as last drawn
    pub hovered: Option<(usize, Rect)>,
    waiting: Option<usize>,
    pub peek: Option<Peek>,
    pub dirty: bool,
    /// the line in the search bar is in the visible half of its blinking
    pub caret: bool,
    /// something drawn is still fading or sliding
    pub moving: bool,
    pub full: bool,
    /// a small window with only the picture, above everything else, for watching while doing something else
    pub mini: bool,
    was_full: bool,
    grip: Option<Grip>,
    windowed: WINDOWPLACEMENT,
    video: Rect,
    slide: Option<Slide>,
    controls_until: Option<Instant>,
    /// how far each thing under the mouse has lit up, from 0 to 1
    glows: HashMap<u64, f32>,
    /// when this page came up, for its fade
    pub shown_since: Instant,
    frame: f32,
    last_mouse: (i32, i32),
    last_tick: Instant,
}

/// what goes when somebody says yes
pub struct Sure {
    pub title: usize,
    pub bytes: u64,
    /// every file fits in the recycle bin
    pub bin: bool,
    /// it is on the nas and not on this pc
    pub far: bool,
}

/// a file, and what to tell the download programs once it is gone
type Going = (PathBuf, Gone);

impl App {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        window: HWND,
        host: HWND,
        bar: HWND,
        frame_window: HWND,
        factories: &Factories,
        settings: Settings,
        art: Art,
        keeper: Keeper,
        asks: Sender<Ask>,
        trailers: Sender<Wish>,
        orders: Sender<Order>,
        nas: Sender<nas::Ask>,
        keep: Keep,
        saver: Saver,
        post: Post,
        notes: Receiver<Note>,
    ) -> Self {
        Self {
            window,
            host,
            bar,
            canvas: Some(Canvas::new(window, factories)),
            bar_canvas: Some(Canvas::new(bar, factories)),
            frame_window,
            frame_canvas: Some(Canvas::new(frame_window, factories)),
            frames: None,
            still: None,
            still_picture: None,
            still_wish: None,
            settings,
            library: Library::default(),
            loaded: false,
            next_library: None,
            looked: false,
            keeper,
            asks,
            trailers,
            clip_sound: false,
            seeking: None,
            found_again: String::new(),
            orders,
            getting: Vec::new(),
            nas,
            nas_state: nas::State::default(),
            nas_getting: Vec::new(),
            nas_address: String::new(),
            keeping: keep.add(Vec::new()),
            keep,
            saver,
            space: space::State::default(),
            autostart: autostart::State::default(),
            new_episodes: String::new(),
            visiting: String::new(),
            scores: Default::default(),
            checks: Vec::new(),
            checking: 0,
            sources: Vec::new(),
            asking: false,
            provider: None,
            tunnel_words: None,
            own_vpn: None,
            tunnel: None,
            asked: false,
            found: (String::new(), Vec::new()),
            offline: false,
            taste: Taste::of(&Library::default()),
            feed: Vec::new(),
            fetching: false,
            steps: 0,
            in_vain: 0,
            unreachable: None,
            beside: None,
            art,
            player: None,
            player_number: 0,
            post,
            notes,
            view: View::Home,
            back: Vec::new(),
            current: 0,
            season: 1,
            sure: None,
            guide: None,
            query: String::new(),
            notice: String::new(),
            scroll: 0.0,
            scroll_to: 0.0,
            deepest: 0.0,
            zones: Vec::new(),
            mouse: (-1.0, -1.0),
            dragging: None,
            dragging_volume: false,
            bar_mouse: (-1.0, -1.0),
            menu_open: false,
            menu_closed: Instant::now(),
            hovered: None,
            waiting: None,
            peek: None,
            dirty: true,
            caret: false,
            moving: false,
            full: false,
            mini: false,
            was_full: false,
            grip: None,
            windowed: WINDOWPLACEMENT::default(),
            video: Rect::default(),
            slide: None,
            controls_until: None,
            glows: HashMap::new(),
            shown_since: Instant::now(),
            frame: 0.0,
            last_mouse: (0, 0),
            last_tick: Instant::now(),
        }
    }

    fn canvas(&self) -> &Canvas {
        self.canvas.as_ref().expect("only taken while drawing")
    }

    // ---------------------------------------------------------------- moving around
    pub fn act(&mut self, action: Do) {
        self.dirty = true;
        match action {
            Do::Go(view) => self.go(view),
            Do::Choose(key, value) => self.choose(key, value),
            Do::Subtitles(language) => {
                let mut choice = self.settings.map("subtitles");
                match language {
                    None => choice.clear(),
                    Some(name) => {
                        choice.insert("on".into(), (!name.is_empty()).into());
                        // turned off, the language is kept for when they come back on
                        if !name.is_empty() {
                            choice.insert("name".into(), name.into());
                        }
                    }
                }
                self.settings.set("subtitles", choice.into());
            }
            Do::UsualWatching => {
                self.settings.forget(&WATCHING);
                for (key, usual) in [
                    ("sub_size", 1.0.into()),
                    ("language", "".into()),
                    ("sound_language", "".into()),
                    ("passthrough", false.into()),
                    ("upscaling", "auto".into()),
                    ("hwdec", true.into()),
                ] {
                    self.choose(key, usual);
                }
            }
            Do::RemoveFolder(folder) => {
                let rest: Vec<Value> = self
                    .settings
                    .list("library_folders")
                    .into_iter()
                    .filter(|one| one != folder.as_str())
                    .collect();
                self.settings.set("library_folders", rest.into());
                self.keeper.leave_folder(folder.into(), self.settings.folders());
            }
            Do::LookAgain => {
                self.notice = "Looking\u{2026} New videos show up by themselves.".into();
                self.keeper.look();
            }
            Do::KeepFolder(true) => {
                let _ = unsafe { PostMessageW(Some(self.window), WM_FOLDER, WPARAM(KEPT), LPARAM(0)) };
            }
            Do::KeepFolder(false) => self.keep_in(None),
            Do::CheckUp(open) => self.check_up(Order::Checkup(open)),
            Do::RestartPrograms if !self.downloading().is_empty() => {
                self.notice = "Something is being downloaded. Wait until it is done, then try again.".into();
                self.scroll_to = 0.0;
            }
            Do::RestartPrograms => self.check_up(Order::Restart),
            Do::FreshPictures => {
                self.notice = "Looking up every title. The pictures show up one after the other.".into();
                self.scroll_to = 0.0;
                self.art.retry();
                self.keeper.look_up_again();
            }
            Do::Report => {
                self.report();
                self.scroll_to = 0.0;
            }
            Do::Back => self.go_back(),
            Do::Search => {
                self.go(View::Search);
                self.show_caret();
            }
            Do::Open(index) => self.open(index),
            Do::Play(index, from_start) => self.play(index, from_start),
            Do::Season(season) => {
                self.season = season;
                self.scroll = 0.0;
                self.scroll_to = 0.0;
            }
            Do::Video => self.click_video(),
            Do::Get(title, all) => {
                self.order(Order::Get(self.library.items[title].clone(), all, self.size()));
            }
            Do::Pick(season, episode) => {
                if let View::Title(title) = self.view
                    && let Some(guide) = self.guide(title)
                {
                    self.order(Order::Pick(guide.show.clone(), vec![(season, episode)], self.size()));
                }
            }
            Do::Again(title) => {
                if let Some(one) = self.wanted(title).cloned() {
                    let order = if one.parts.is_empty() {
                        Order::Get(one.item, one.all, self.size())
                    } else {
                        Order::Pick(one.item, one.parts, self.size())
                    };
                    self.order(order);
                }
            }
            Do::Size(size) => {
                self.settings.set("download_size", size.into());
                // one that nobody had is looked for right away in the other resolution
                if let View::Title(title) = self.view
                    && self
                        .wanted(title)
                        .is_some_and(|one| matches!(one.stage, Stage::Waiting(..)) && one.size != size)
                {
                    self.act(Do::Again(title));
                }
            }
            Do::Cancel(title) => {
                if let Some(id) = self.wanted(title).map(|one| one.item.id.clone()) {
                    self.order(Order::Cancel(id));
                }
            }
            Do::Delete(title) => {
                let sizes: Vec<(u64, bool)> = self.files(title).iter().map(|file| space::weigh(file)).collect();
                self.sure = Some(Sure {
                    title,
                    bytes: sizes.iter().map(|one| one.0).sum(),
                    bin: sizes.iter().all(|one| one.1),
                    far: sizes.is_empty(),
                });
            }
            Do::Keep => self.sure = None,
            Do::ReallyDelete => {
                let Some(sure) = self.sure.take() else { return };
                if sure.far {
                    let id = self.library.items[sure.title].id.clone();
                    self.stop();
                    self.go(View::Home);
                    let _ = self.nas.send(nas::Ask::Delete(id));
                    return;
                }
                let film = self.library.items[sure.title].kind == Kind::Movie;
                let going = self.files(sure.title).into_iter().map(|file| {
                    let gone = Gone {
                        film,
                        path: file.display().to_string(),
                        ..Gone::default()
                    };
                    (file, gone)
                });
                let going = going.collect();
                self.stop();
                self.delete(going, true);
                self.go(View::Home);
            }
            Do::DeleteWatched(on) => {
                self.settings.set("delete_watched", on.into());
                // what was watched before this was turned on stays
                self.settings.set("delete_watched_since", crate::library::now().into());
            }
            Do::OnlyWhenNeeded(on) => {
                self.asking = true;
                let _ = self.orders.send(Order::OnlyWhenNeeded(Some(on)));
            }
            Do::LookAlone(on) => {
                self.autostart.looks = on;
                let _ = self.orders.send(Order::LookAlone(on));
            }
            Do::OpenProgram(id, name) => {
                self.visiting = format!("Opening {name}\u{2026} this can take a minute.");
                let _ = self.orders.send(Order::Open(id));
            }
            Do::OpenJellyfin => open_page(&self.settings.text("server")),
            Do::OpenNas => {
                if let Some(link) = nas::link() {
                    open_page(&format!("{}/#/settings", link.atlas.address.trim_end_matches('/')));
                }
            }
            Do::LookNow => {
                self.new_episodes = "One moment\u{2026}".into();
                let _ = self.orders.send(Order::LookNow);
            }
            Do::SaveSpace(on) => {
                self.settings.set("save_space", on.into());
                self.save_space(true);
            }
            Do::KeepHere(index) => {
                let new = self
                    .library
                    .on_nas(index)
                    .map(|id| (id.to_string(), self.is_anime(index)));
                self.keeping = self.keep.add(new.into_iter().collect());
            }
            Do::KeepSeason(season) => {
                if let View::Title(title) = self.view {
                    let episodes =
                        self.library.episodes(title).iter().filter(|one| {
                            self.library.items[**one].season == season && self.library.items[**one].remote
                        });
                    let new = episodes
                        .map(|one| (self.library.items[*one].id.clone(), self.library.items[title].anime))
                        .collect();
                    self.keeping = self.keep.add(new);
                }
            }
            Do::DontKeep(ids) => self.keeping = self.keep.drop_out(&ids),
            Do::NasFind => self.ask_nas(nas::Ask::Find),
            Do::NasConnect(place) => self.ask_nas(nas::Ask::Connect(place.unwrap_or_else(|| self.nas_address.clone()))),
            Do::NasStop => self.ask_nas(nas::Ask::Stop),
            Do::NasLeave => self.ask_nas(nas::Ask::Leave),
            Do::GetHere(here) => self.settings.set("get_here", here.into()),
            Do::NasPage(page) => open_page(&page),
            Do::SetUp => set_up(),
            Do::Provider(which) => {
                self.provider = Some(which).filter(|_| self.provider != Some(which));
                self.tunnel_words = None;
            }
            Do::ProviderPage => {
                if let Some(which) = self.provider {
                    open_page(tunnel::PROVIDERS[which].page);
                }
            }
            Do::ProviderFile if self.provider == Some(0) => self.set_up_tunnel(None),
            Do::ProviderFile => {
                let _ = unsafe { PostMessageW(Some(self.window), WM_TUNNEL, WPARAM(0), LPARAM(0)) };
            }
            Do::WholeVpn(_) if !self.downloading().is_empty() => {
                // the programs are closed for this, and a download would stop with them
                self.tunnel_words = Some("Wait until the downloads are done, then try again.".into());
            }
            Do::WholeVpn(on) => {
                self.tunnel_words = None;
                self.use_whole_vpn(on);
                let _ = self.orders.send(Order::VpnChanged);
            }
            Do::WithoutVpn => {
                self.settings.set("use_vpn", false.into());
                let _ = self.orders.send(Order::WithoutVpn);
            }
            Do::AddSource(site) => self.change_sources(Change::Add(site)),
            Do::RemoveSource(number) => self.change_sources(Change::Remove(number)),
            Do::SourcesFile(save) => {
                let _ = unsafe { PostMessageW(Some(self.window), WM_SOURCES, WPARAM(save as usize), LPARAM(0)) };
            }
            Do::Folder => {
                let _ = unsafe { PostMessageW(Some(self.window), WM_FOLDER, WPARAM(0), LPARAM(0)) };
            }
        }
    }

    /// keeps it, and tells a video that is open
    fn choose(&mut self, key: &'static str, value: Value) {
        self.settings.set(key, value.clone());
        if key == "language" {
            // subtitles that are always on follow it, and so does what bazarr looks for
            let name = crate::player::language(&self.settings);
            let mut subtitles = self.settings.map("subtitles");
            if subtitles.contains_key("name") {
                subtitles.insert("name".into(), name.as_str().into());
                self.settings.set("subtitles", subtitles.into());
            }
            let code = crate::languages::short(&name);
            let _ = self.orders.send(Order::Language(code.into()));
            if nas::known() {
                let _ = self.nas.send(nas::Ask::Order(Order::Language(code.into())));
            }
        }
        let Some(player) = &mut self.player else { return };
        match key {
            "sub_size" => player.set_subtitle_size(value.as_f64().unwrap_or(1.0)),
            "language" | "sound_language" => player.prefer_languages(&self.settings),
            "passthrough" => player.use_receiver(value == true),
            "upscaling" => player.choose_upscaling(upscale::Wish::from_word(value.as_str().unwrap_or_default())),
            "hwdec" => player.use_graphics_card(value != false),
            _ => {}
        }
    }

    pub fn keep_in(&mut self, folder: Option<String>) {
        self.settings
            .set("keep_folder", folder.clone().unwrap_or_default().into());
        self.keep.use_folder(folder.map(Into::into));
        self.dirty = true;
    }

    /// new things are got by the nas, so the programs on this pc don't matter
    pub fn checks_nas(&self) -> bool {
        nas::known() && !self.settings.flag("get_here", false)
    }

    /// looks at everything. `programs` is what to do with the download programs meanwhile
    fn check_up(&mut self, programs: Order) {
        if self.checking > 0 {
            return;
        }
        self.notice.clear();
        self.checks.clear();
        self.checking = 1;
        let here = !self.checks_nas();
        if here {
            self.checking += 1;
            let _ = self.orders.send(programs);
        }
        let files = || {
            self.library
                .items
                .iter()
                .filter(|item| !item.missing && item.kind != Kind::Series)
        };
        let mut disks: Vec<PathBuf> = files().filter_map(|item| checkup::disk_of(&item.path)).collect();
        disks.sort();
        disks.dedup();
        let facts = checkup::Facts {
            folders: self.settings.folders(),
            disks,
            videos: files().count(),
            nas: self
                .nas_state
                .known
                .as_ref()
                .map(|(name, _)| (name.clone(), self.nas_state.reachable)),
            downloads: here,
            use_vpn: self.settings.flag("use_vpn", true),
            plays: crate::mpv::is_there(),
        };
        checkup::start(facts, self.post.clone());
    }

    /// a text file that opens right away, so the person sees what is in it before giving it to anybody
    fn report(&mut self) {
        let mut private: Vec<String> = ["USERPROFILE", "USERNAME", "COMPUTERNAME"]
            .iter()
            .filter_map(|name| std::env::var(name).ok())
            .collect();
        private.extend([self.settings.text("user_name"), self.nas_address.clone()]);
        private.extend(
            self.nas_state
                .known
                .iter()
                .flat_map(|(name, person)| [name.clone(), person.clone()]),
        );
        let choices: Vec<(&str, String)> = WATCHING
            .iter()
            .chain(&ELSEWHERE)
            .filter_map(|key| self.settings.value(key).map(|value| (*key, value.to_string())))
            .collect();
        let log = std::fs::read_to_string(self.settings.folder.join("logs").join("atlas.log")).unwrap_or_default();
        let text = checkup::report(&self.checks, &choices, &log, &private);
        // a test has no business on somebody's desktop
        let place = if cfg!(debug_assertions) {
            None
        } else {
            checkup::desktop()
        };
        let file = place
            .unwrap_or_else(|| self.settings.folder.clone())
            .join("Atlas report.txt");
        self.notice = match std::fs::write(&file, text) {
            Ok(()) => {
                open_page(&file.to_string_lossy());
                format!(
                    "Saved as {}. Names, addresses and passwords aren't in it. Titles you watched or got can be, so \
                        read it before you send it.",
                    file.display()
                )
            }
            Err(why) => {
                crate::log::write(&format!("the report wasn't saved: {why}"));
                "The report couldn't be saved.".into()
            }
        };
    }

    fn ask_nas(&self, ask: nas::Ask) {
        let _ = self.nas.send(ask);
    }

    /// with a nas, new things are got there unless the person wants them here. what is on its way already stays where
    /// it is
    fn order(&self, order: Order) {
        let id = match &order {
            Order::Get(item, ..) | Order::Pick(item, ..) => &item.id,
            Order::Cancel(id) => id,
            _ => "",
        };
        let on_its_way = |list: &[Wanted]| list.iter().any(|one| one.item.id == id);
        let here = on_its_way(&self.getting) || !on_its_way(&self.nas_getting) && self.settings.flag("get_here", false);
        if nas::known() && !here {
            self.ask_nas(nas::Ask::Order(order));
        } else {
            let _ = self.orders.send(order);
        }
    }

    fn is_anime(&self, index: usize) -> bool {
        let item = &self.library.items[index];
        item.anime
            || self
                .library
                .find(&item.series_id)
                .is_some_and(|show| self.library.items[show].anime)
    }

    /// can this be played now: is its file on the disk, or the nas within reach?
    fn there(&self, index: usize) -> bool {
        let item = &self.library.items[index];
        if item.remote {
            nas::link().is_some()
        } else {
            std::path::Path::new(&item.path).exists()
        }
    }

    /// how much of a video is copied from the nas already, while that goes on
    pub fn being_kept(&self, index: usize) -> Option<&keep::One> {
        let id = self.library.on_nas(index)?;
        self.keeping.iter().find(|one| one.id == id)
    }

    fn use_whole_vpn(&mut self, on: bool) {
        self.settings.set("use_vpn", true.into());
        self.settings.set("vpn_whole_pc", on.into());
        vpn::WHOLE.store(on, Ordering::Relaxed);
        self.dirty = true;
    }

    pub fn set_up_tunnel(&mut self, file: Option<std::path::PathBuf>) {
        let Some(which) = self.provider else { return };
        // the tunnel is closed for this, and a download would stop with it
        if !self.downloading().is_empty() {
            self.tunnel_words = Some("Wait until the downloads are done, then try again.".into());
        } else {
            self.asking = true;
            self.tunnel_words = None;
            tunnel::set_up(which, file, self.post.clone());
        }
        self.dirty = true;
    }

    pub fn change_sources(&mut self, change: Change) {
        self.asking = true;
        self.notice.clear();
        self.dirty = true;
        let _ = self.orders.send(Order::Sources(change));
    }

    /// hands over what was watched, when this is on; `changed`: it was just turned on or off
    fn save_space(&self, changed: bool) {
        let on = self.settings.flag("save_space", false);
        if !on && !changed {
            return;
        }
        let watched = self
            .library
            .items
            .iter()
            .enumerate()
            .filter(|(_, item)| !item.missing && !item.path.is_empty() && item.kind != Kind::Series);
        let watched = watched.filter_map(|(index, item)| {
            let seen = self.library.watched(index);
            let name = if item.kind == Kind::Episode {
                format!("{}, season {} episode {}", item.series_name, item.season, item.episode)
            } else {
                item.name.clone()
            };
            seen.played.then(|| Candidate {
                path: item.path.clone().into(),
                name,
                last_played: seen.last_played,
            })
        });
        self.saver.set(on.then(|| watched.collect()));
    }

    /// the videos of a film or a whole show
    fn files(&self, title: usize) -> Vec<PathBuf> {
        let item = &self.library.items[title];
        let paths = if item.kind == Kind::Series {
            self.library
                .episodes(title)
                .iter()
                .map(|one| &self.library.items[*one].path)
                .collect()
        } else {
            vec![&item.path]
        };
        paths
            .into_iter()
            .filter(|path| !path.is_empty())
            .map(PathBuf::from)
            .collect()
    }

    /// on a thread of its own, because a large file on a slow disk takes a while. `asked`: somebody waits for it
    fn delete(&self, going: Vec<Going>, asked: bool) {
        let (post, orders) = (self.post.clone(), self.orders.clone());
        std::thread::spawn(move || {
            let mut trouble = None;
            let mut told: Vec<Gone> = Vec::new();
            for (file, gone) in going {
                match space::delete(&file) {
                    Ok(()) => {
                        crate::log::write(&format!("deleted {}", file.display()));
                        // a show is told about once, not for every episode
                        let folder =
                            |gone: &Gone| crate::scan::title_folder(std::path::Path::new(&gone.path)).to_path_buf();
                        if !told
                            .iter()
                            .any(|one| !gone.film && gone.part.is_none() && folder(one) == folder(&gone))
                        {
                            let _ = orders.send(Order::Gone(gone.clone()));
                            told.push(gone);
                        }
                    }
                    Err(why) => {
                        crate::log::write(&format!("{} wasn't deleted: {why}", file.display()));
                        trouble = Some(file).filter(|_| asked);
                    }
                }
            }
            post.send(Note::Deleted(trouble));
        });
    }

    /// takes away what was watched to its end more than a day ago, when that is wanted
    fn tidy(&self) {
        if !self.settings.flag("delete_watched", false) {
            return;
        }
        let since = self.settings.number("delete_watched_since", f64::MAX);
        let going: Vec<Going> = self
            .library
            .items
            .iter()
            .enumerate()
            .filter(|(index, item)| {
                let seen = self.library.watched(*index);
                let playing = self.player.as_ref().is_some_and(|player| player.item == *index);
                let here = !item.missing && item.kind != Kind::Series && std::path::Path::new(&item.path).is_file();
                here && !playing && space::is_done(seen, since, crate::library::now())
            })
            .map(|(_, item)| {
                let part = (item.kind == Kind::Episode).then_some((item.season, item.episode));
                (
                    PathBuf::from(&item.path),
                    Gone {
                        film: part.is_none(),
                        path: item.path.clone(),
                        part,
                        ..Gone::default()
                    },
                )
            })
            .collect();
        if !going.is_empty() {
            self.delete(going, false);
        }
    }

    /// how far a title is on its way here
    /// the resolution chosen last, which stays for the next title
    pub fn size(&self) -> i64 {
        self.settings.number("download_size", 0.0) as i64
    }

    pub fn wanted(&self, title: usize) -> Option<&Wanted> {
        // more of a show that is here is asked for under the name the catalogue has for it
        let other = self.guide(title).map(|guide| &guide.show.id);
        self.on_its_way()
            .find(|one| one.item.id == self.library.items[title].id || Some(&one.item.id) == other)
    }

    /// everything that is being got, by this pc or by the nas
    pub fn on_its_way(&self) -> impl Iterator<Item = &Wanted> {
        self.getting.iter().chain(&self.nas_getting)
    }

    /// every episode there is of this show, once that is known
    pub fn guide(&self, title: usize) -> Option<&Guide> {
        self.guide
            .as_deref()
            .filter(|guide| guide.of == self.library.items[title].id)
    }

    fn read_guide(&self) {
        if let View::Title(title) = self.view
            && self.library.items[title].kind == Kind::Series
            && self.guide(title).is_none()
        {
            let _ = self.asks.send(Ask::Episodes(self.library.items[title].clone()));
        }
    }

    /// the names of what closing would interrupt. what only waits for its turn or for the vpn goes on next time anyway
    pub fn downloading(&self) -> Vec<String> {
        self.getting
            .iter()
            .filter(|one| one.stage.busy() && !matches!(one.stage, Stage::Vpn(..) | Stage::Starting))
            .map(|one| one.item.name.clone())
            .collect()
    }

    pub fn close_helpers(&self, finish: bool) {
        vpn::LEAVING.store(!finish, Ordering::Relaxed);
        if self.orders.send(Order::Close(finish)).is_err() {
            let _ = unsafe { PostMessageW(Some(self.window), WM_CLOSED, WPARAM(0), LPARAM(0)) };
        }
    }

    /// the window is back, so nothing closes behind its back
    pub fn stay(&mut self) {
        vpn::LEAVING.store(false, Ordering::Relaxed);
        let _ = self.orders.send(Order::Stay);
        self.dirty = true;
    }

    fn go(&mut self, view: View) {
        if view == self.view {
            self.scroll_to = 0.0;
            return;
        }
        if view == View::Search {
            self.query.clear();
        }
        self.leave_page();
        self.back.push((self.view.clone(), self.scroll));
        self.show(view, 0.0);
        match self.view {
            View::Sources => self.change_sources(Change::Show),
            View::Fix => self.check_up(Order::Checkup(false)),
            View::Folders => self.notice.clear(),
            View::Vpn => {
                self.tunnel = tunnel::private_name();
                self.own_vpn = vpn::Vpn::own_program();
            }
            View::Programs => {
                self.new_episodes.clear();
                self.visiting.clear();
                let _ = self.orders.send(Order::OnlyWhenNeeded(None));
            }
            _ => {}
        }
    }

    pub fn can_go_back(&self) -> bool {
        !self.back.is_empty()
    }

    pub fn go_back(&mut self) {
        if let Some((view, scroll)) = self.back.pop() {
            self.leave_page();
            self.show(view, scroll);
            // somebody comes back from the page where it can be fixed
            if self.view == View::Fix {
                self.check_up(Order::Checkup(false));
            }
        }
    }

    fn show(&mut self, view: View, scroll: f32) {
        if view != self.view {
            self.shown_since = Instant::now();
            self.glows.clear();
        }
        if let View::Title(title) = view
            && self.title_of(self.current) != title
        {
            self.current = self.entry(title);
            self.season = self.library.items[self.current].season;
        }
        self.view = view;
        self.sure = None;
        self.read_guide();
        self.scroll = scroll;
        self.scroll_to = scroll;
        self.dirty = true;
        self.show_caret();
    }

    /// starts the blinking anew, so the line is there right after a click or a letter
    fn show_caret(&mut self) {
        self.caret = self.view == View::Search || self.types_address();
        self.dirty = true;
        let pace = unsafe { GetCaretBlinkTime() };
        // some people have told windows that nothing should blink
        if self.caret && pace != 0 && pace != u32::MAX {
            unsafe { SetTimer(Some(self.window), CARET_TIMER, pace, None) };
        } else {
            let _ = unsafe { KillTimer(Some(self.window), CARET_TIMER) };
        }
    }

    /// only while letters really go here
    pub fn blink(&mut self) {
        let typing = unsafe { GetForegroundWindow() } == self.window
            || cfg!(debug_assertions) && std::env::var_os("ATLAS_SILENT").is_some();
        let caret = typing && !self.caret;
        self.dirty |= caret != self.caret;
        self.caret = caret;
    }

    fn leave_page(&mut self) {
        self.peek = None;
        self.notice.clear();
        self.stop();
        self.set_full(false);
    }

    fn open(&mut self, index: usize) {
        // an episode opens its show, with that episode ready to play
        let title = self.title_of(index);
        let current = if index == title { self.entry(title) } else { index };
        // a preview that is already playing carries on in its larger place
        let clip = self
            .peek
            .take()
            .and_then(|_| self.player.take())
            .filter(|player| player.item == current);
        self.go(View::Title(title));
        self.current = current;
        self.season = self.library.items[current].season;
        let item = &self.library.items[title];
        if item.missing {
            let _ = self.asks.send(Ask::About(item.id.clone(), item.kind));
        }
        if self.scores.0 != item.id {
            self.scores = (item.id.clone(), Vec::new());
            // on its own, so a slow site doesn't hold up a search
            let (item, post) = (item.clone(), self.post.clone());
            std::thread::spawn(move || post.send(Note::Scores(item.id.clone(), crate::discover::scores(&item))));
        }
        if clip.is_some() {
            self.player = clip;
            self.place_video();
        } else if self.settings.flag("previews", true) {
            unsafe { SetTimer(Some(self.window), CLIP_TIMER, CLIP_DELAY, None) };
        }
    }

    /// the film or show something belongs to
    fn title_of(&self, index: usize) -> usize {
        let Some(item) = self.library.items.get(index) else {
            return index;
        };
        if item.kind == Kind::Episode {
            self.library.find(&item.series_id).unwrap_or(index)
        } else {
            index
        }
    }

    /// what a title starts with: itself, or the episode of a show that is next
    pub fn entry(&self, title: usize) -> usize {
        if self.library.items[title].kind != Kind::Series {
            return title;
        }
        self.library
            .up_next(title)
            .or(self.library.episodes(title).first().copied())
            .unwrap_or(title)
    }

    // ---------------------------------------------------------------- previews
    /// after each drawing: is the mouse still on the open card, or resting on another title?
    pub fn follow_mouse(&mut self) {
        if let Some(peek) = &self.peek {
            if peek.card.holds(self.mouse.0, self.mouse.1) {
                return;
            }
            self.close_peek();
        }
        let title = self.hovered.map(|(title, _)| title);
        if title != self.waiting {
            self.waiting = title;
            unsafe {
                let _ = KillTimer(Some(self.window), PEEK_TIMER);
                if title.is_some() {
                    SetTimer(Some(self.window), PEEK_TIMER, PEEK_DELAY, None);
                }
            }
        }
    }

    pub fn open_peek(&mut self) {
        let _ = unsafe { KillTimer(Some(self.window), PEEK_TIMER) };
        let Some((title, from)) = self.hovered else { return };
        if self.scroll != self.scroll_to || self.peek.is_some() || !self.settings.flag("previews", true) {
            self.waiting = None; // still scrolling: ask again once it rests
            return;
        }
        let card = page::card_place(from, self.canvas().area());
        self.peek = Some(Peek {
            title,
            from,
            card,
            since: Instant::now(),
        });
        self.dirty = true;
        let item = self.entry(title);
        if self.library.items[item].missing {
            self.ask_for_trailer(item);
        } else if self.there(item) {
            self.run(item, Mode::Clip, false);
        }
    }

    fn close_peek(&mut self) {
        if self.peek.take().is_some() {
            self.stop();
            self.dirty = true;
        }
    }

    // ---------------------------------------------------------------- the video
    pub fn start_clip(&mut self) {
        let _ = unsafe { KillTimer(Some(self.window), CLIP_TIMER) };
        if self.library.items[self.current].missing {
            return if self.player.is_none() {
                self.ask_for_trailer(self.current)
            };
        }
        let there = self.there(self.current);
        if matches!(self.view, View::Title(_)) && self.player.is_none() && there {
            self.run(self.current, Mode::Clip, false);
        }
    }

    fn ask_for_trailer(&mut self, index: usize) {
        let item = &self.library.items[index];
        // opening a title from its card asks again, while the first answer is still on its way
        if !self
            .seeking
            .as_ref()
            .is_some_and(|(id, _, none)| *id == item.id && !none)
        {
            self.seeking = Some((item.id.clone(), Instant::now(), false));
        }
        self.dirty = true;
        let language = crate::languages::short(&crate::player::language(&self.settings));
        let _ = self.trailers.send(Wish {
            id: item.id.clone(),
            kind: item.kind,
            language,
            again: false,
        });
    }

    /// what the picture of this title says while its preview isn't there yet, and whether it is still coming
    pub fn preview_words(&self, index: usize) -> Option<(&'static str, bool)> {
        let item = &self.library.items[index];
        if let Some(player) = self
            .player
            .as_ref()
            .filter(|player| player.item == index && player.mode == Mode::Clip)
        {
            return (!player.showing).then_some((
                if player.trailer {
                    "Loading trailer\u{2026}"
                } else {
                    "Loading preview\u{2026}"
                },
                true,
            ));
        }
        match self.seeking.as_ref().filter(|one| item.missing && one.0 == item.id)? {
            (_, _, false) => Some(("Loading trailer\u{2026}", true)),
            (_, since, true) => (since.elapsed() < NO_TRAILER).then_some(("No trailer found", false)),
        }
    }

    /// it took a moment to find, so somebody may be elsewhere by now
    fn show_trailer(&mut self, id: &str, trailer: Option<&Trailer>) {
        let Some(trailer) = trailer else {
            if let Some(seeking) = self.seeking.as_mut().filter(|one| one.0 == id) {
                *seeking = (id.to_string(), Instant::now(), true);
                self.dirty = true;
            }
            return;
        };
        let title = match (&self.peek, &self.view) {
            (Some(peek), _) => peek.title,
            (None, View::Title(_)) => self.current,
            _ => return,
        };
        let item = &self.library.items[title];
        if self.player.is_some() || !item.missing || item.id != id || !self.has_player() {
            return;
        }
        if let Some(player) = &mut self.player {
            player.chosen = Tracks::default();
            player.play_trailer(title, trailer);
        }
        self.place_video();
    }

    fn play(&mut self, index: usize, from_start: bool) {
        let _ = unsafe { KillTimer(Some(self.window), CLIP_TIMER) };
        self.notice.clear();
        if let Some(player) = &mut self.player {
            player.save(&mut self.library);
        }
        self.current = index;
        self.season = self.library.items[index].season;
        if self.library.items[index].kind == Kind::Episode && !self.library.has_credits(index) {
            self.keeper.segments(&self.library.items[index].id);
            // a file jellyfin on this pc never saw may be known on the nas
            if let Some(id) = self.library.on_nas(index) {
                self.keeper.segments(id);
            }
        }
        if !self.there(index) {
            self.stop();
            self.set_mini(false);
            self.set_full(false);
            self.notice = if self.library.items[index].remote {
                "Your NAS can't be reached now. What you keep on this PC still plays.".into()
            } else {
                "This video isn't on the disk any more.".into()
            };
            return;
        }
        let first = self.player.as_ref().is_none_or(|p| p.mode == Mode::Clip);
        self.run(index, Mode::Film, from_start);
        if first && !self.mini && self.player.is_some() && self.settings.flag("fullscreen_on_play", true) {
            self.set_full(true);
        }
        self.place_video();
        self.show_controls();
    }

    /// starts one when there is none. false: it can't
    fn has_player(&mut self) -> bool {
        if self.player.is_none() {
            self.player_number += 1;
            let (post, number) = (self.post.clone(), self.player_number);
            match Player::start(self.host.0 as isize, &self.settings, move |event| {
                post.send(Note::Video(number, event))
            }) {
                Ok(mut player) => {
                    player.clip_sound = self.clip_sound;
                    self.player = Some(player);
                }
                Err(error) => {
                    crate::log::write(&error);
                    self.notice =
                        "Videos can't play because a part of Atlas is missing. Installing Atlas again fixes it.".into();
                    return false;
                }
            }
        }
        true
    }

    fn run(&mut self, index: usize, mode: Mode, from_start: bool) {
        if !self.has_player() {
            return;
        }
        let chosen = self.chosen_tracks(index);
        if let Some(player) = &mut self.player {
            player.chosen = chosen;
            player.play(&self.library, index, mode, from_start);
        }
        if self.library.items[index].remote {
            self.ask_nas(nas::Ask::Words(self.library.items[index].id.clone()));
        }
        self.place_video();
    }

    pub fn stop(&mut self) {
        let _ = unsafe { KillTimer(Some(self.window), CLIP_TIMER) };
        if let Some(mut player) = self.player.take() {
            player.save(&mut self.library);
            self.taste = Taste::of(&self.library);
            if player.mode == Mode::Film {
                self.keeper.watched();
                self.settings.set("base_volume", player.volume.into());
            }
        }
        self.controls_until = None;
        self.dragging = None;
        self.dragging_volume = false;
        self.place_video();
    }

    fn click_video(&mut self) {
        let missing = self.library.items[self.current].missing;
        let Some(player) = &mut self.player else {
            return if missing {
                self.ask_for_trailer(self.current)
            } else {
                self.play(self.current, false)
            };
        };
        match player.mode {
            // there is no film behind this clip yet
            Mode::Clip if missing => {
                if player.at_end() {
                    player.seek(0.0);
                }
                player.toggle_pause();
            }
            Mode::Clip => self.play(self.current, false),
            Mode::Film if player.in_credits => {
                player.keep_big();
                self.place_video();
            }
            Mode::Film => player.toggle_pause(),
        }
        self.show_controls();
    }

    fn is_film(&self) -> bool {
        self.player.as_ref().is_some_and(|p| p.mode == Mode::Film)
    }

    /// takes the notes other threads left
    pub fn read_notes(&mut self) {
        while let Ok(note) = self.notes.try_recv() {
            match note {
                Note::Library(library) => {
                    self.next_library = Some(library);
                }
                Note::Looked => {
                    self.looked = true;
                    // a newer list that waits to be shown brings this along
                    if self.next_library.is_none() {
                        self.tidy();
                    }
                    self.dirty = true;
                }
                Note::Frame(frame) => {
                    self.still = Some(frame);
                    self.still_picture = None;
                    self.place_frame();
                }
                Note::Suggestions(items) => {
                    let titles = self.library.add_missing(items);
                    self.feed_with(titles);
                }
                Note::More(items) => {
                    self.fetching = false;
                    self.dirty = true;
                    let Some(items) = items else {
                        self.unreachable = Some(Instant::now());
                        continue;
                    };
                    self.steps += 1;
                    let before = self.feed.len();
                    let titles = self.library.add_missing(items);
                    self.feed_with(titles);
                    self.in_vain = if self.feed.len() > before { 0 } else { self.in_vain + 1 };
                }
                Note::Found(query, items) => {
                    self.offline = items.is_none();
                    self.found = (query, self.library.add_missing(items.unwrap_or_default()));
                    self.dirty = true;
                }
                Note::Nas(state) => {
                    if state.reachable && !self.nas_state.reachable {
                        self.art.retry();
                    }
                    self.dirty |= state != self.nas_state;
                    self.nas_state = state;
                }
                Note::NasIs(saved) => {
                    let (about, token) =
                        saved.map_or((Value::Null, String::new()), |(saved, token)| (saved.to_file(), token));
                    if about.is_null() {
                        self.keeper.forget_nas();
                        // the copies of it that are complete stay
                        let ids: Vec<String> = self.keeping.iter().map(|one| one.id.clone()).collect();
                        self.keeping = self.keep.drop_out(&ids);
                    }
                    self.settings.set("nas", about);
                    self.settings.set_secret("nas_token", &token);
                    self.dirty = true;
                }
                Note::NasNew => self.keeper.look(),
                Note::NasGetting(list) => {
                    self.library
                        .add_missing(list.iter().map(|one| one.item.clone()).collect());
                    self.nas_getting = list;
                    self.dirty = true;
                }
                Note::NasSays(id, words) => {
                    if let Some(item) = self.library.find(&id) {
                        self.open(item);
                    }
                    self.notice = words;
                    self.dirty = true;
                }
                Note::NasPage(page) => open_page(&page),
                Note::NasWords(id, words) => {
                    if let Some(player) = self
                        .player
                        .as_mut()
                        .filter(|player| self.library.items[player.item].id == id)
                    {
                        player.add_words(words);
                    }
                }
                Note::Keeping(list) => {
                    self.keeping = list;
                    self.dirty = true;
                }
                Note::Kept { root: folder, path, id } => {
                    self.library.remember_kept(&path, &id);
                    let mut folders = self.settings.folders();
                    if !folders.iter().any(|known| folder.starts_with(known)) {
                        folders.push(folder);
                        let list: Vec<Value> = folders
                            .iter()
                            .map(|folder| folder.display().to_string().into())
                            .collect();
                        self.settings.set("library_folders", list.into());
                        self.keeper.use_folders(folders);
                    }
                    self.keeper.look();
                }
                Note::Getting(list) => {
                    // one that is no longer on its way has usually arrived
                    if self
                        .getting
                        .iter()
                        .any(|old| !list.iter().any(|one| one.item.id == old.item.id))
                    {
                        self.keeper.look();
                    }
                    self.library
                        .add_missing(list.iter().map(|one| one.item.clone()).collect());
                    self.getting = list;
                    self.dirty = true;
                }
                Note::Deleted(trouble) => {
                    let left = trouble.and_then(|file| {
                        self.library
                            .items
                            .iter()
                            .position(|item| std::path::Path::new(&item.path) == file)
                    });
                    if let Some(item) = left {
                        self.open(item);
                        self.notice = "This couldn't be deleted. Another program may be using it.".into();
                    }
                    self.keeper.look();
                    self.dirty = true;
                }
                Note::Space(state) => {
                    self.space = state;
                    self.dirty = true;
                }
                Note::Tunnel(why) => {
                    self.asking = false;
                    self.dirty = true;
                    if why.is_none() {
                        self.provider = None;
                        self.use_whole_vpn(false);
                        let _ = self.orders.send(Order::VpnChanged);
                    }
                    self.tunnel_words = why;
                    self.tunnel = tunnel::private_name();
                }
                Note::Autostart(state) => {
                    self.asking = false;
                    self.autostart = state;
                    self.dirty = true;
                }
                Note::Checkup(list) => {
                    self.checks.extend(list);
                    self.checking = self.checking.saturating_sub(1);
                    self.dirty = true;
                }
                Note::NewEpisodes(words) => {
                    self.new_episodes = words;
                    self.dirty = true;
                }
                Note::Program(answer) => {
                    self.visiting = match answer {
                        Ok(place) => {
                            open_page(&place);
                            String::new()
                        }
                        Err(why) => why,
                    };
                    self.dirty = true;
                }
                Note::Sources(list, words) => {
                    self.asking = false;
                    if !list.is_empty() {
                        self.sources = list;
                    }
                    if self.view == View::Sources {
                        self.notice = words;
                    }
                    self.dirty = true;
                }
                Note::Closed => {
                    let _ = unsafe { PostMessageW(Some(self.window), WM_CLOSED, WPARAM(0), LPARAM(0)) };
                }
                Note::About(item) => {
                    self.library.describe(*item);
                    self.dirty = true;
                }
                Note::Scores(id, words) => {
                    if self.scores.0 == id {
                        self.scores.1 = words;
                        self.dirty = true;
                    }
                }
                Note::Trailer(id, trailer) => self.show_trailer(&id, trailer.as_ref()),
                Note::Guide(guide) => {
                    self.guide = Some(guide);
                    self.dirty = true;
                }
                Note::Segments(id, data) => {
                    self.library.learn_segments(&id, &data);
                    if let Some(player) = &mut self.player {
                        player.find_markers(&self.library);
                    }
                }
                Note::Art(pixels) => {
                    let picture = pixels
                        .size
                        .and_then(|(w, h, bytes)| self.canvas().picture(&bytes, w, h).ok());
                    self.art.arrived(pixels.key, picture);
                    self.dirty = true;
                }
                Note::Video(number, event) if number == self.player_number => self.video_event(event),
                Note::Video(..) => {}
            }
        }
    }

    /// adds what isn't in the feed yet to its end, best fit first
    fn feed_with(&mut self, titles: Vec<usize>) {
        let known: HashSet<usize> = self.feed.iter().copied().collect();
        let new = titles.into_iter().filter(|title| !known.contains(title)).collect();
        self.feed.extend(self.taste.beyond(&self.library, new));
        self.dirty = true;
    }

    /// called while the end of the feed is near; asks for more unless that is underway or pointless
    pub fn want_more(&mut self) {
        let wait = self.unreachable.is_some_and(|since| since.elapsed() < TRY_AGAIN);
        if self.fetching || wait || self.in_vain >= ENOUGH || !self.loaded {
            return;
        }
        self.fetching = self
            .asks
            .send(Ask::More(self.steps, self.taste.favourites(FEED_GENRES)))
            .is_ok();
    }

    /// what goes with a title, then everything else worth getting
    pub fn beside(&mut self, title: usize) -> Vec<usize> {
        if self.beside.as_ref().is_none_or(|(of, _)| *of != title) {
            self.beside = Some((title, self.taste.beside(&self.library, title, 20)));
        }
        let mut list = self.beside.as_ref().map(|(_, list)| list.clone()).unwrap_or_default();
        let near: HashSet<usize> = list.iter().copied().chain([title]).collect();
        list.extend(self.feed.iter().copied().filter(|other| !near.contains(other)));
        list
    }

    /// a newer copy of the library takes over; everything the window remembers by place has to be found again in it
    fn adopt(&mut self, mut library: Library) {
        self.close_peek();
        library.keep_watched(&self.library);
        library.add_missing(self.library.items.iter().filter(|item| item.missing).cloned().collect());
        self.beside = None;
        self.feed = self
            .feed
            .iter()
            .filter_map(|index| library.same(&self.library.items[*index]))
            .filter(|index| library.items[*index].missing)
            .collect();
        self.found.1 = self
            .found
            .1
            .iter()
            .filter_map(|index| library.same(&self.library.items[*index]))
            .collect();
        let place = |index: usize| self.library.items.get(index).and_then(|item| library.same(item));
        let view = |view: &View| match view {
            View::Title(title) => place(*title).map(View::Title),
            other => Some(other.clone()),
        };
        let back = self
            .back
            .iter()
            .filter_map(|(old, scroll)| Some((view(old)?, *scroll)))
            .collect();
        let here = view(&self.view);
        let current = place(self.current);
        self.back = back;
        self.library = library;
        self.taste = Taste::of(&self.library);
        self.loaded = true;
        self.save_space(false);
        if self.looked {
            self.tidy();
        }
        if !self.asked {
            self.asked = true;
            let _ = self.asks.send(Ask::Suggest(self.taste.favourites(3)));
        }
        self.glows.clear();
        self.waiting = None;
        self.dirty = true;
        self.current = current.unwrap_or(0);
        match (&mut self.player, current) {
            (Some(player), Some(current)) => player.item = current,
            (Some(_), None) => self.stop(),
            _ => {}
        }
        self.view = here.unwrap_or(View::Home);
        if let View::Title(title) = self.view
            && current.is_none()
        {
            self.current = self.entry(title);
        }
        // one that just arrived has another id now
        self.read_guide();
    }

    pub fn use_folder(&mut self, folder: String) {
        let mut folders = self.settings.list("library_folders");
        if !folders.iter().any(|known| known == folder.as_str()) {
            folders.push(folder.into());
        }
        self.settings.set("library_folders", folders.into());
        self.looked = false;
        self.dirty = true;
        self.keeper.use_folders(self.settings.folders());
    }

    fn video_event(&mut self, event: Event) {
        let Some(player) = &mut self.player else { return };
        let clip = player.mode == Mode::Clip;
        if matches!(event, Event::Showing) {
            self.seeking = None;
        }
        let only_moved = matches!(event, Event::Position(_));
        player.small_credits = self.settings.flag("credits_mini", true);
        let in_intro = player.intro_end().is_some();
        let then = player.event(&mut self.library, event);
        let intro_began = !in_intro && player.intro_end().is_some();
        // the page only changes with bigger events; the time is in the bar, which is drawn on its own
        self.dirty |= !only_moved || then != Then::Nothing;
        match then {
            Then::Nothing => {}
            Then::Shrink | Then::Grow => {}
            Then::Over => {
                let next = self
                    .library
                    .after(self.current)
                    .filter(|_| self.settings.flag("autoplay_next", true));
                match next {
                    Some(next) => self.play(next, false),
                    None => self.finish(""),
                }
            }
            // the picture behind it is good enough
            Then::BrokeOff if clip => {
                let item = &self.library.items[player.item];
                crate::log::write(&format!("the clip of {} couldn't be played", item.name));
                // now and then the site names a place that turns out to be closed
                self.seeking = player
                    .trailer
                    .then(|| (item.id.clone(), Instant::now(), self.found_again == item.id));
                if player.trailer && self.found_again != item.id {
                    self.found_again = item.id.clone();
                    let language = crate::languages::short(&crate::player::language(&self.settings));
                    let _ = self.trailers.send(Wish {
                        id: item.id.clone(),
                        kind: item.kind,
                        language,
                        again: true,
                    });
                }
                self.stop();
            }
            Then::BrokeOff => {
                crate::log::write("the video stopped before its end");
                self.finish("The video stopped before its end. Press Resume to try again.");
            }
        }
        self.place_video();
        let skips = intro_began && self.settings.flag("skip_intros", false);
        if skips
            && let Some(player) = self.player.as_mut().filter(|player| !player.intro_skipped)
            && let Some(end) = player.intro_end()
        {
            player.intro_skipped = true;
            player.seek(end);
        } else if intro_began && then == Then::Nothing {
            self.show_controls();
            self.controls_until = Some(Instant::now() + INTRO_STAY);
        }
        self.draw_bar();
    }

    // ---------------------------------------------------------------- the player's options
    /// what a choice of sound is remembered for: a whole show, or one film
    fn choice_name(&self, index: usize) -> String {
        let item = &self.library.items[index];
        if item.kind == Kind::Episode {
            item.series_id.clone()
        } else {
            item.id.clone()
        }
    }

    fn chosen_tracks(&self, index: usize) -> Tracks {
        // subtitles are one choice for everything: who needs them needs them everywhere
        let subtitles = self.settings.map("subtitles");
        let name = subtitles.get("name").and_then(Value::as_str).unwrap_or_default();
        let on = subtitles.get("on").and_then(Value::as_bool);
        let sound = self
            .settings
            .map("sound")
            .get(&self.choice_name(index))
            .and_then(Value::as_str)
            .map(str::to_string);
        // on without a language yet: the player picks one
        let wish = on.filter(|on| !on || !name.is_empty());
        Tracks {
            subtitles: wish.map(|on| if on { name.to_string() } else { String::new() }),
            sound,
        }
    }

    fn choose_track(&mut self, kind: &str, id: &str, name: &str) {
        let Some(player) = &mut self.player else { return };
        player.choose_track(kind, id);
        if kind == "sub" {
            player.chosen.subtitles = Some(name.to_string());
            let mut choice = self.settings.map("subtitles");
            choice.insert("on".into(), (!name.is_empty()).into());
            // turned off, the language is kept for when they come back on
            if !name.is_empty() {
                choice.insert("name".into(), name.into());
            }
            self.settings.set("subtitles", choice.into());
        } else {
            player.chosen.sound = Some(name.to_string());
            let mut all = self.settings.map("sound");
            all.insert(self.choice_name(self.current), name.into());
            self.settings.set("sound", all.into());
        }
    }

    /// subtitles off, or back on
    fn toggle_subtitles(&mut self) {
        let Some(list) = self.player.as_ref().map(Player::tracks) else {
            return;
        };
        if list.iter().any(|(kind, .., shown)| kind == "sub" && *shown) {
            return self.choose_track("sub", "no", "");
        }
        let subtitles = self.settings.map("subtitles");
        let last = subtitles.get("name").and_then(Value::as_str).unwrap_or("English");
        let first = list
            .iter()
            .find(|(kind, ..)| kind == "sub")
            .map(|track| track.1.clone());
        let id = wanted_track(&list, "sub", last).or(first);
        if let Some((_, id, name, _)) = list
            .iter()
            .find(|track| track.0 == "sub" && Some(&track.1) == id.as_ref())
        {
            self.choose_track("sub", id, name);
        }
    }

    /// what the menu offers; it stays open until `picked`
    pub fn open_menu(&mut self, options: bool) -> Vec<Entry> {
        let Some(player) = &self.player else { return Vec::new() };
        self.menu_open = true;
        if options {
            return self.speed_and_sharpness(player);
        }
        let list = player.tracks();
        let of_kind = |wanted: &str| -> Vec<Entry> {
            let these = list.iter().filter(|(kind, ..)| kind == wanted);
            these
                .map(|(kind, id, name, used)| {
                    Entry::Choice(name.clone(), *used, Pick::Track(kind.clone(), id.clone(), name.clone()))
                })
                .collect()
        };
        let shown = list.iter().any(|(kind, .., used)| kind == "sub" && *used);
        let mut menu = vec![Entry::Choice(
            "No subtitles".into(),
            !shown,
            Pick::Track("sub".into(), "no".into(), String::new()),
        )];
        menu.extend(of_kind("sub"));
        menu.push(Entry::Choice(
            "Open a subtitle file\u{2026}".into(),
            false,
            Pick::SubtitleFile,
        ));
        if shown {
            let sizes = SUBTITLE_SIZES.iter().map(|(name, size)| {
                Entry::Choice((*name).into(), player.subtitle_size == *size, Pick::SubtitleSize(*size))
            });
            menu.push(Entry::More("Size".into(), sizes.collect()));
            let delay = player.subtitle_delay;
            let now = match delay {
                0.0 => "As in the file".into(),
                late if late > 0.0 => format!("Now {late} s later"),
                early => format!("Now {} s earlier", -early),
            };
            let by = |words: &str, by: f64| Entry::Choice(words.into(), false, Pick::SubtitleTiming(Some(by)));
            let mut timing = vec![Entry::Words(now), Entry::Line];
            timing.extend([
                by("1 s earlier", -1.0),
                by("0.25 s earlier", -0.25),
                by("0.25 s later", 0.25),
                by("1 s later", 1.0),
            ]);
            if delay != 0.0 {
                timing.extend([
                    Entry::Line,
                    Entry::Choice("Put it back".into(), false, Pick::SubtitleTiming(None)),
                ]);
            }
            menu.push(Entry::More("Timing".into(), timing));
        }
        let sound = of_kind("audio");
        if !sound.is_empty() {
            menu.extend([
                Entry::Line,
                Entry::Words(
                    if player.at_receiver() {
                        "Sound, straight to your receiver"
                    } else {
                        "Sound"
                    }
                    .into(),
                ),
            ]);
            menu.extend(sound);
        }
        menu
    }

    fn speed_and_sharpness(&self, player: &Player) -> Vec<Entry> {
        let mut menu = vec![Entry::Words("Speed".into())];
        menu.extend(SPEEDS.iter().map(|speed| {
            let name = if *speed == 1.0 {
                "Normal".to_string()
            } else {
                format!("{speed}\u{d7}")
            };
            Entry::Choice(name, player.speed == *speed, Pick::Speed(*speed))
        }));
        let (state, wish) = (
            player.upscaling(),
            upscale::Wish::from_word(&self.settings.text("upscaling")),
        );
        let now = match state.method {
            _ if !state.needed => "Upscaling: not needed, the video fills the screen".to_string(),
            None | Some(Method::Plain) => "Upscaling: off now".to_string(),
            Some(method) => format!("Upscaling: {} now", method_name(method)),
        };
        menu.extend([Entry::Line, Entry::Words(now)]);
        for (choice, _) in upscale::Wish::ALL {
            let words = match choice {
                upscale::Wish::Automatic => "Automatic".to_string(),
                upscale::Wish::Always(Method::Anime) if !state.anime4k => continue,
                upscale::Wish::Always(Method::Nvidia) if !state.nvidia => continue,
                upscale::Wish::Always(Method::Anime) => "Anime4K, for drawn pictures".into(),
                upscale::Wish::Always(Method::Plain) => "Off".into(),
                upscale::Wish::Always(method) => method_name(method).into(),
            };
            menu.push(Entry::Choice(words, wish == choice, Pick::Upscaling(choice)));
        }
        menu
    }

    /// the menu closed, with a choice or without
    pub fn picked(&mut self, pick: Option<Pick>) {
        self.menu_open = false;
        self.menu_closed = Instant::now();
        match pick {
            Some(Pick::Track(kind, id, name)) => self.choose_track(&kind, &id, &name),
            Some(Pick::SubtitleSize(size)) => {
                self.settings.set("sub_size", size.into());
                if let Some(player) = &mut self.player {
                    player.set_subtitle_size(size);
                }
            }
            Some(Pick::SubtitleTiming(by)) => self.move_subtitles(by),
            Some(Pick::Speed(speed)) => self.set_speed(speed),
            Some(Pick::Upscaling(wish)) => {
                self.settings.set("upscaling", wish.word().into());
                if let Some(player) = &self.player {
                    player.choose_upscaling(wish);
                }
            }
            Some(Pick::SubtitleFile) | None => {} // the window asks for the file first
        }
        self.show_controls();
    }

    pub fn add_subtitles(&mut self, file: &str) {
        if let Some(player) = &self.player {
            player.add_subtitles(file);
            let mut choice = self.settings.map("subtitles");
            choice.insert("on".into(), true.into());
            self.settings.set("subtitles", choice.into());
        }
    }

    fn move_subtitles(&mut self, by: Option<f64>) {
        if let Some(player) = &mut self.player {
            player.set_subtitle_delay(by.map_or(0.0, |by| player.subtitle_delay + by));
        }
    }

    fn set_speed(&mut self, speed: f64) {
        if let Some(player) = &mut self.player {
            player.set_speed(speed);
        }
        self.show_controls();
    }

    /// one step slower or faster
    fn change_speed(&mut self, faster: bool) {
        let Some(now) = self.player.as_ref().map(|p| p.speed) else {
            return;
        };
        let next = if faster {
            SPEEDS.iter().find(|s| **s > now)
        } else {
            SPEEDS.iter().rev().find(|s| **s < now)
        };
        self.set_speed(*next.unwrap_or(&now));
    }

    fn skip(&mut self, by: f64) {
        if let Some(player) = &mut self.player {
            player.seek(player.position + by);
        }
        self.show_controls();
    }

    /// false when there is no intro now
    fn skip_intro(&mut self) -> bool {
        let Some(player) = &mut self.player else { return false };
        let Some(end) = player.intro_end() else { return false };
        player.seek(end);
        self.show_controls();
        true
    }

    fn toggle_mute(&mut self) {
        if let Some(player) = &mut self.player {
            player.toggle_mute();
        }
        self.show_controls();
    }

    fn finish(&mut self, notice: &str) {
        self.was_full = false;
        self.stop();
        self.set_mini(false);
        self.set_full(false);
        self.notice = notice.into();
        self.dirty = true;
    }

    // ---------------------------------------------------------------- where the picture is
    fn target(&self) -> Option<Rect> {
        let player = self.player.as_ref()?;
        // a clip shows up with its first frame; a film may start black
        if player.mode == Mode::Clip && !player.showing {
            return None;
        }
        let area = self.canvas().area();
        let big = self.mini || self.full && !player.in_credits;
        if let Some(peek) = &self.peek {
            return (peek.since.elapsed().as_secs_f32() >= page::GROW).then(|| page::card_picture(peek.card));
        }
        Some(if big {
            Rect::new(0.0, 0.0, area.0, area.1)
        } else {
            page::video_place(area)
        })
    }

    pub fn place_video(&mut self) {
        let Some(target) = self.target() else {
            self.slide = None;
            self.video = Rect::default();
            let _ = unsafe { ShowWindow(self.host, SW_HIDE) };
            let _ = unsafe { ShowWindow(self.bar, SW_HIDE) };
            self.place_frame();
            return;
        };
        if target != self.video {
            // only the credits slide; going full screen or resizing the window is instant
            let slides = self.full && !self.mini && self.video.w > 0.0;
            self.slide = slides.then(|| Slide {
                from: self.current_place(),
                since: Instant::now(),
            });
            self.video = target;
        }
        self.move_video();
    }

    fn current_place(&self) -> Rect {
        match &self.slide {
            Some(slide) => {
                let t = (slide.since.elapsed().as_secs_f32() / SLIDE).min(1.0);
                slide.from.toward(self.video, 1.0 - (1.0 - t).powi(3))
            }
            None => self.video,
        }
    }

    fn move_video(&mut self) {
        let place = self.current_place();
        // a clip lets the mouse through to the page behind it
        let _ = unsafe { EnableWindow(self.host, self.is_film()) };
        set_place(self.host, HWND_BOTTOM, place, self.canvas().scale);
        let over = self.bar_covers();
        // a clip only has the button for its sound
        let clip = self.player.as_ref().is_some_and(|p| p.mode == Mode::Clip);
        let shown = clip || self.is_film() && self.slide.is_none() && (!over || self.controls_until.is_some());
        if shown {
            set_place(self.bar, HWND_TOP, self.bar_place(), self.canvas().scale);
        } else {
            let _ = unsafe { ShowWindow(self.bar, SW_HIDE) };
        }
        self.place_frame();
    }

    /// are the controls on the picture instead of below it?
    fn bar_covers(&self) -> bool {
        self.mini || self.full && self.player.as_ref().is_some_and(|p| !p.in_credits)
    }

    fn bar_place(&self) -> Rect {
        let place = self.current_place();
        if !self.is_film() {
            return Rect::new(
                place.right() - page::SOUND,
                place.bottom() - page::SOUND,
                page::SOUND,
                page::SOUND,
            );
        }
        let y = if self.bar_covers() {
            place.bottom() - page::BAR
        } else {
            place.bottom()
        };
        Rect::new(place.x, y, place.w, page::BAR)
    }

    /// where on the timeline the mouse is, from 0 to 1, when a picture of that place should be shown
    fn pointed(&self) -> Option<f32> {
        // the small window has no room for it
        if self.mini || !self.is_film() || !unsafe { IsWindowVisible(self.bar) }.as_bool() {
            return None;
        }
        let line = self.bar_places().line;
        let over = line.w > 0.0 && line.holds(self.bar_mouse.0, self.bar_mouse.1) && !self.dragging_volume;
        self.dragging
            .or_else(|| over.then(|| (self.bar_mouse.0 - line.x) / line.w))
    }

    /// shows the picture for the place the mouse is on, and asks for it when it isn't there yet. until then the last
    /// one stays
    fn place_frame(&mut self) {
        let share = self.pointed();
        let film = self
            .player
            .as_ref()
            .filter(|player| player.duration > 0.0)
            .map(|player| (player.item, player.duration));
        let (Some(share), Some((item, duration))) = (share, film) else {
            self.still_wish = None;
            let _ = unsafe { ShowWindow(self.frame_window, SW_HIDE) };
            return;
        };
        let scale = self.canvas().scale;
        let item = &self.library.items[item];
        let path = &if item.remote {
            nas::video(&item.id).unwrap_or_default()
        } else {
            item.path.clone()
        };
        let room = ((page::STILL.0 * scale) as u32, (page::STILL.1 * scale) as u32);
        let wish = Spot::new(path, share as f64, duration, room);
        if self.still.as_ref().is_some_and(|still| still.path != *path) {
            self.still = None;
        }
        if self.still_wish.as_ref() != Some(&wish) {
            let frames = self.frames.get_or_insert_with(|| frames::start(self.post.clone()));
            let _ = frames.send(wish.clone());
            self.still_wish = Some(wish);
        }
        let Some(still) = &self.still else {
            let _ = unsafe { ShowWindow(self.frame_window, SW_HIDE) };
            return;
        };
        let bar = self.bar_place();
        let line = self.bar_places().line;
        let place = page::still_place(
            bar,
            bar.x + line.x + line.w * share,
            (still.width as f32 / scale, still.height as f32 / scale),
        );
        set_place(self.frame_window, HWND_TOP, place, scale);
        self.draw_frame();
    }

    pub fn draw_frame(&mut self) {
        let (Some(share), Some(still)) = (self.pointed(), &self.still) else {
            return;
        };
        let time = self
            .player
            .as_ref()
            .map_or(0.0, |player| player.duration * share as f64);
        let mut canvas = self.frame_canvas.take().expect("only taken while drawing");
        if let Ok(fresh) = canvas.begin() {
            if fresh || self.still_picture.is_none() {
                self.still_picture = canvas.picture(&still.pixels, still.width, still.height).ok();
            }
            page::draw_still(&mut canvas, self.still_picture.as_ref(), time);
            canvas.end();
        }
        self.frame_canvas = Some(canvas);
    }

    pub fn set_full(&mut self, full: bool) {
        if full == self.full {
            return;
        }
        self.full = full;
        unsafe {
            let style = GetWindowLongPtrW(self.window, GWL_STYLE);
            let frame = WS_OVERLAPPEDWINDOW.0 as isize;
            if full {
                self.windowed.length = size_of::<WINDOWPLACEMENT>() as u32;
                let _ = GetWindowPlacement(self.window, &mut self.windowed);
                let mut screen = MONITORINFO {
                    cbSize: size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                let _ = GetMonitorInfoW(MonitorFromWindow(self.window, MONITOR_DEFAULTTONEAREST), &mut screen);
                let RECT {
                    left,
                    top,
                    right,
                    bottom,
                } = screen.rcMonitor;
                SetWindowLongPtrW(self.window, GWL_STYLE, style & !frame);
                let _ = SetWindowPos(
                    self.window,
                    Some(HWND_TOP),
                    left,
                    top,
                    right - left,
                    bottom - top,
                    SWP_FRAMECHANGED,
                );
            } else {
                SetWindowLongPtrW(self.window, GWL_STYLE, style | frame);
                let _ = SetWindowPlacement(self.window, &self.windowed);
                let _ = SetWindowPos(
                    self.window,
                    None,
                    0,
                    0,
                    0,
                    0,
                    SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER,
                );
            }
        }
        self.slide = None;
        self.video = Rect::default(); // so the picture jumps there instead of sliding
        self.dirty = true;
        self.place_video();
    }

    // ---------------------------------------------------------------- the small window
    /// minimizing while something plays keeps it in view; true when that happened
    pub fn minimize(&mut self) -> bool {
        let playing = self.player.as_ref().is_some_and(|p| p.mode == Mode::Film && !p.paused);
        if self.mini || !playing {
            if self.is_film() && !self.player.as_ref().is_some_and(|p| p.paused) {
                self.toggle_pause(); // nobody sees it now
            }
            return false;
        }
        self.set_mini(true);
        true
    }

    pub fn set_mini(&mut self, mini: bool) {
        if mini == self.mini || (mini && !self.is_film()) {
            return;
        }
        let round = if mini { DWMWCP_ROUND } else { DWMWCP_DEFAULT };
        if mini {
            self.was_full = self.full;
            self.set_full(false);
        }
        self.mini = mini;
        unsafe {
            let style = GetWindowLongPtrW(self.window, GWL_STYLE);
            let frame = (WS_OVERLAPPEDWINDOW.0 | WS_MAXIMIZE.0) as isize;
            let _ = DwmSetWindowAttribute(
                self.window,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &round as *const _ as *const _,
                4,
            );
            if mini {
                self.windowed.length = size_of::<WINDOWPLACEMENT>() as u32;
                let _ = GetWindowPlacement(self.window, &mut self.windowed);
                let place = self.mini_place();
                SetWindowLongPtrW(self.window, GWL_STYLE, style & !frame | WS_POPUP.0 as isize);
                let (w, h) = (place.right - place.left, place.bottom - place.top);
                let _ = SetWindowPos(
                    self.window,
                    Some(HWND_TOPMOST),
                    place.left,
                    place.top,
                    w,
                    h,
                    SWP_FRAMECHANGED | SWP_NOACTIVATE,
                );
            } else {
                let mut place = RECT::default();
                let _ = GetWindowRect(self.window, &mut place);
                self.settings.set(
                    "pip_bounds",
                    vec![
                        place.left,
                        place.top,
                        place.right - place.left,
                        place.bottom - place.top,
                    ]
                    .into(),
                );
                SetWindowLongPtrW(
                    self.window,
                    GWL_STYLE,
                    style & !(WS_POPUP.0 as isize) | WS_OVERLAPPEDWINDOW.0 as isize,
                );
                let _ = SetWindowPlacement(self.window, &self.windowed);
                let _ = SetWindowPos(
                    self.window,
                    Some(HWND_NOTOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE,
                );
            }
        }
        self.video = Rect::default();
        self.dirty = true;
        self.place_video();
        self.show_controls();
        if !mini && self.was_full && self.is_film() {
            self.set_full(true);
        }
    }

    /// where the small window was last time, or the bottom right corner of the screen
    fn mini_place(&self) -> RECT {
        let last: Vec<i32> = self
            .settings
            .list("pip_bounds")
            .iter()
            .filter_map(|n| n.as_i64())
            .map(|n| n as i32)
            .collect();
        if let [x, y, w, h] = last[..] {
            let place = RECT {
                left: x,
                top: y,
                right: x + w,
                bottom: y + h,
            };
            // that screen may be gone by now
            if w > 0 && h > 0 && !unsafe { MonitorFromRect(&place, MONITOR_DEFAULTTONULL) }.is_invalid() {
                return place;
            }
        }
        let mut screen = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let _ = unsafe { GetMonitorInfoW(MonitorFromWindow(self.window, MONITOR_DEFAULTTONEAREST), &mut screen) };
        let px = |units: f32| (units * self.canvas().scale) as i32;
        let (right, bottom) = (screen.rcWork.right - px(20.0), screen.rcWork.bottom - px(20.0));
        RECT {
            left: right - px(MINI),
            top: bottom - px(MINI * 9.0 / 16.0),
            right,
            bottom,
        }
    }

    pub fn grab(&mut self, x: i32, y: i32) {
        let (mut mouse, mut window) = (POINT { x, y }, RECT::default());
        unsafe {
            let _ = ClientToScreen(self.host, &mut mouse);
            let _ = GetWindowRect(self.window, &mut window);
            SetCapture(self.host);
        }
        self.grip = Some(Grip {
            mouse: (mouse.x, mouse.y),
            window,
            corner: self.corner(x, y),
            moved: false,
        });
    }

    /// the corner of the small window nearest to the mouse, when the mouse is at an edge
    pub fn corner(&self, x: i32, y: i32) -> Option<(bool, bool)> {
        let ((x, y), area) = (self.units(x, y), self.canvas().area());
        let edge = x < MINI_EDGE || y < MINI_EDGE || x > area.0 - MINI_EDGE || y > area.1 - MINI_EDGE;
        (self.mini && edge).then_some((x > area.0 / 2.0, y > area.1 / 2.0))
    }

    fn pull(&mut self, x: i32, y: i32) {
        let mut mouse = POINT { x, y };
        let _ = unsafe { ClientToScreen(self.host, &mut mouse) };
        let least = (MINI_LEAST * self.canvas().scale) as i32;
        let Some(grip) = &mut self.grip else { return };
        let (dx, dy) = (mouse.x - grip.mouse.0, mouse.y - grip.mouse.1);
        if !grip.moved && dx.abs() + dy.abs() < 5 {
            return; // an unsteady click
        }
        grip.moved = true;
        let old = grip.window;
        let (w, h) = (old.right - old.left, old.bottom - old.top);
        let (left, top, w, h) = match grip.corner {
            None => (old.left + dx, old.top + dy, w, h),
            Some((right, bottom)) => {
                // the shape stays; the opposite corner stays where it is
                let wide = (if right { w + dx } else { w - dx }).max(least);
                let high = wide * h / w.max(1);
                (
                    if right { old.left } else { old.right - wide },
                    if bottom { old.top } else { old.bottom - high },
                    wide,
                    high,
                )
            }
        };
        let _ = unsafe { SetWindowPos(self.window, None, left, top, w, h, SWP_NOACTIVATE | SWP_NOZORDER) };
        self.video = Rect::default();
        self.dirty = true;
        self.place_video();
    }

    /// a click that didn't move the small window makes it large again
    pub fn let_go(&mut self) {
        let _ = unsafe { ReleaseCapture() };
        if self.grip.take().is_some_and(|grip| !grip.moved) {
            self.set_mini(false);
        }
    }

    /// the size of the window changed
    pub fn resized(&mut self) {
        self.close_peek();
        self.dirty = true;
        if !self.full {
            self.video = Rect::default();
        }
        self.place_video();
    }

    pub fn show_controls(&mut self) {
        if self.is_film() {
            let hidden = self.controls_until.is_none();
            let until = Instant::now() + CONTROLS_STAY;
            self.controls_until = Some(self.controls_until.map_or(until, |before| before.max(until)));
            unsafe { SetTimer(Some(self.window), HIDE_TIMER, 300, None) };
            if hidden {
                self.move_video();
            }
            self.draw_bar();
        }
    }

    pub fn maybe_hide_controls(&mut self) {
        let waiting = self.player.as_ref().is_some_and(|p| p.paused)
            || self.dragging.is_some()
            || self.dragging_volume
            || self.menu_open;
        if waiting || self.controls_until.is_some_and(|until| until > Instant::now()) {
            return;
        }
        let _ = unsafe { KillTimer(Some(self.window), HIDE_TIMER) };
        self.controls_until = None;
        if self.full && self.is_film() {
            self.move_video();
            unsafe { SetCursor(None) };
        }
    }

    pub fn hides_cursor(&self) -> bool {
        self.full
            && self.is_film()
            && self.controls_until.is_none()
            && self.player.as_ref().is_some_and(|p| !p.in_credits)
    }

    // ---------------------------------------------------------------- mouse and keys
    fn units(&self, x: i32, y: i32) -> (f32, f32) {
        let scale = self.canvas().scale;
        (x as f32 / scale, y as f32 / scale)
    }

    pub fn mouse_moved(&mut self, x: i32, y: i32) {
        self.mouse = self.units(x, y);
        self.dirty = true;
    }

    pub fn mouse_left(&mut self) {
        // the button on a clip is a window of its own, but still part of the card below it
        if !self.is_film() && mouse_is_over(self.bar) {
            return;
        }
        self.mouse = (-1.0, -1.0);
        self.dirty = true;
    }

    /// over the picture; windows also reports a move when only the picture moved, which isn't a hand on the mouse
    pub fn mouse_over_video(&mut self, x: i32, y: i32) {
        if self.grip.is_some() {
            return self.pull(x, y);
        }
        if (x, y) != self.last_mouse {
            self.last_mouse = (x, y);
            self.show_controls();
        }
    }

    pub fn under_mouse(&self) -> Option<&Do> {
        self.zones
            .iter()
            .rev()
            .find(|(zone, _)| zone.holds(self.mouse.0, self.mouse.1))
            .map(|(_, action)| action)
    }

    pub fn click(&mut self, x: i32, y: i32) {
        self.mouse = self.units(x, y);
        if let Some(action) = self.under_mouse().cloned() {
            self.act(action);
        }
    }

    pub fn click_host(&mut self, x: i32, y: i32) {
        if self.menu_closed.elapsed() < AFTER_MENU {
            return;
        }
        if self.mini {
            return self.grab(x, y);
        }
        self.click_video();
        self.dirty = true;
    }

    pub fn double_click_host(&mut self) {
        // the first click of the two paused it
        if self.is_film() && !self.mini {
            self.click_video();
            self.set_full(!self.full);
        }
    }

    pub fn wheel(&mut self, notches: f32) {
        if self.mini || self.full && self.player.as_ref().is_some_and(|p| !p.in_credits) {
            return self.change_volume(notches as f64 * 5.0);
        }
        self.close_peek();
        self.scroll_to = (self.scroll_to - notches * 130.0).clamp(0.0, self.deepest);
        self.dirty = true;
    }

    pub fn press_bar(&mut self, x: i32, y: i32) {
        if !self.is_film() {
            return self.toggle_clip_sound();
        }
        let (x, y) = self.units(x, y);
        let places = self.bar_places();
        self.show_controls();
        if places.play.holds(x, y) {
            self.toggle_pause();
        } else if places.back.holds(x, y) {
            self.skip(-SKIP);
        } else if places.forward.holds(x, y) {
            self.skip(SKIP);
        } else if places.intro.holds(x, y) {
            self.skip_intro();
        } else if places.speaker.holds(x, y) {
            self.toggle_mute();
        } else if places.close.holds(x, y) {
            self.finish("");
            let _ = unsafe { ShowWindow(self.window, SW_MINIMIZE) };
        } else if places.mini.holds(x, y) {
            self.set_mini(!self.mini);
        } else if places.full.holds(x, y) {
            self.set_full(!self.full);
        } else if places.tracks.holds(x, y) || places.options.holds(x, y) {
            let options = places.options.holds(x, y) as usize;
            let _ = unsafe { PostMessageW(Some(self.window), WM_TRACKS, WPARAM(options), LPARAM(0)) };
        } else if places.volume.holds(x, y) {
            unsafe { SetCapture(self.bar) };
            self.dragging_volume = true;
            self.drag_volume(x);
        } else if x >= places.line.x - 8.0 && x <= places.line.right() + 8.0 {
            unsafe { SetCapture(self.bar) };
            self.drag_bar(x, places.line);
        }
        self.draw_bar();
    }

    fn toggle_clip_sound(&mut self) {
        if let Some(player) = &mut self.player {
            player.toggle_clip_sound();
            self.clip_sound = player.clip_sound;
        }
        self.draw_bar();
    }

    fn bar_places(&self) -> page::BarPlaces {
        let area = self.bar_canvas.as_ref().expect("only taken while drawing").area();
        page::bar_places(
            area,
            self.mini,
            self.player.as_ref().is_some_and(|p| p.intro_end().is_some()),
        )
    }

    /// is the mouse on one of the player's controls?
    pub fn over_control(&self) -> bool {
        if !self.is_film() {
            return true;
        }
        let p = self.bar_places();
        let all = [
            p.play, p.back, p.forward, p.intro, p.line, p.speaker, p.volume, p.tracks, p.options, p.mini, p.full,
            p.close,
        ];
        all.iter()
            .any(|place| place.w > 0.0 && place.holds(self.bar_mouse.0, self.bar_mouse.1))
    }

    fn drag_volume(&mut self, x: f32) {
        let place = self.bar_places().volume;
        self.set_volume(((x - place.x - 4.0) / (place.w - 12.0)) as f64 * 100.0);
    }

    fn toggle_pause(&mut self) {
        if let Some(player) = &mut self.player {
            player.toggle_pause();
        }
    }

    fn drag_bar(&mut self, x: f32, line: Rect) {
        self.dragging = Some(((x - line.x) / line.w).clamp(0.0, 1.0));
    }

    pub fn move_on_bar(&mut self, x: i32, y: i32) {
        self.bar_mouse = self.units(x, y);
        if !self.is_film() {
            return self.draw_bar();
        }
        if self.dragging.is_some() {
            self.drag_bar(self.bar_mouse.0, self.bar_places().line);
        } else if self.dragging_volume {
            self.drag_volume(self.bar_mouse.0);
        }
        self.show_controls();
    }

    pub fn mouse_left_bar(&mut self) {
        self.bar_mouse = (-1.0, -1.0);
        self.draw_bar();
        if !self.is_film() && !mouse_is_over(self.window) {
            self.mouse_left();
        }
    }

    /// another program took the mouse in the middle of a drag, so its end never comes
    pub fn lost_mouse(&mut self) {
        self.dragging = None;
        self.dragging_volume = false;
        self.draw_bar();
    }

    pub fn release_bar(&mut self) {
        let _ = unsafe { ReleaseCapture() };
        self.dragging_volume = false;
        if let (Some(share), Some(player)) = (self.dragging.take(), &mut self.player) {
            player.seek(share as f64 * player.duration);
        }
        self.draw_bar();
    }

    fn change_volume(&mut self, by: f64) {
        if let Some(volume) = self.player.as_ref().map(|p| p.volume) {
            self.set_volume(volume + by);
        }
    }

    fn set_volume(&mut self, volume: f64) {
        if let Some(player) = &mut self.player {
            player.set_volume(volume.round());
        }
        self.show_controls();
    }

    /// letters go into the address of the nas
    pub fn types_address(&self) -> bool {
        self.view == View::Nas
            && self.nas_state.known.is_none()
            && !matches!(self.nas_state.step, nas::Step::Code(..) | nas::Step::Searching)
    }

    pub fn typed(&mut self, letter: char) {
        if self.is_film() || letter.is_control() || (letter == ' ' && self.view != View::Search) {
            return; // these are the player's keys then
        }
        if self.types_address() {
            self.nas_address.push(letter);
            self.show_caret();
            return;
        }
        if self.view != View::Search {
            self.go(View::Search);
        }
        self.query.push(letter);
        let _ = self.asks.send(Ask::Search(self.query.clone()));
        self.show(View::Search, 0.0);
    }

    pub fn key(&mut self, key: VIRTUAL_KEY) {
        let film = self.is_film();
        match key {
            VK_ESCAPE if self.mini => self.set_mini(false),
            VK_P if film => self.set_mini(!self.mini),
            VK_ESCAPE if self.full => self.set_full(false),
            VK_ESCAPE | VK_BROWSER_BACK => self.go_back(),
            VK_BACK if self.view == View::Search && !self.query.is_empty() => {
                self.query.pop();
                let _ = self.asks.send(Ask::Search(self.query.clone()));
                self.show(View::Search, 0.0);
            }
            VK_BACK if self.types_address() && !self.nas_address.is_empty() => {
                self.nas_address.pop();
            }
            VK_RETURN if self.types_address() && !self.nas_address.is_empty() => self.act(Do::NasConnect(None)),
            VK_BACK if !film => self.go_back(),
            VK_SPACE if film => {
                self.toggle_pause();
                self.show_controls();
            }
            VK_MEDIA_PLAY_PAUSE if film => self.toggle_pause(),
            VK_SPACE | VK_RETURN if matches!(self.view, View::Title(_)) && !film => self.click_video(),
            VK_LEFT | VK_J if film => self.skip(-SKIP),
            VK_RIGHT | VK_L if film => self.skip(SKIP),
            VK_K if film => {
                self.toggle_pause();
                self.show_controls();
            }
            VK_M if film => self.toggle_mute(),
            VK_C if film => self.toggle_subtitles(),
            VK_G if film => self.move_subtitles(Some(-0.25)),
            VK_H if film => self.move_subtitles(Some(0.25)),
            VK_OEM_4 if film => self.change_speed(false),
            VK_OEM_6 if film => self.change_speed(true),
            VK_S | VK_RETURN if film => {
                self.skip_intro();
            }
            VK_UP if film => self.change_volume(5.0),
            VK_DOWN if film => self.change_volume(-5.0),
            VK_F if film && !self.mini => self.set_full(!self.full),
            VK_N | VK_MEDIA_NEXT_TRACK if film => {
                if let Some(next) = self.library.after(self.current) {
                    self.play(next, false);
                }
            }
            VK_F11 if !self.mini => self.set_full(!self.full),
            VK_UP => self.wheel(1.0),
            VK_DOWN => self.wheel(-1.0),
            VK_PRIOR => self.wheel(5.0),
            VK_NEXT => self.wheel(-5.0),
            _ => {}
        }
        self.dirty = true;
    }

    // ---------------------------------------------------------------- frames
    /// eases something in while the mouse is on it and out again after
    pub fn glow(&mut self, key: u64, over: bool) -> f32 {
        let goal = if over { 1.0 } else { 0.0 };
        let now = self.glows.get(&key).copied().unwrap_or(0.0);
        let next = now + (goal - now) * (1.0 - (-self.frame * 14.0).exp());
        if (goal - next).abs() < 0.01 {
            if over {
                self.glows.insert(key, 1.0)
            } else {
                self.glows.remove(&key)
            };
            return goal;
        }
        self.glows.insert(key, next);
        self.moving = true;
        next
    }

    /// brings everything up to date; true while something still moves
    pub fn tick(&mut self) -> bool {
        self.saver
            .playing
            .store(self.player.is_some(), std::sync::atomic::Ordering::Relaxed);
        if !self.is_film()
            && let Some(library) = self.next_library.take()
        {
            self.adopt(*library);
        }
        // after a pause the first step is a normal frame, not a jump
        let step = self.last_tick.elapsed().as_secs_f32().min(1.0 / 30.0);
        self.last_tick = Instant::now();
        self.frame = step;
        self.scroll_to = self.scroll_to.clamp(0.0, self.deepest.max(0.0));
        let rest = self.scroll_to - self.scroll;
        if rest != 0.0 {
            self.scroll = if rest.abs() < 0.5 {
                self.scroll_to
            } else {
                self.scroll + rest * (1.0 - (-step * 16.0).exp())
            };
            self.dirty = true;
        }
        if let Some(slide) = &self.slide {
            if slide.since.elapsed().as_secs_f32() >= SLIDE {
                self.slide = None;
            }
            self.move_video();
            self.dirty = true;
        }
        if self.dirty {
            self.draw();
        }
        self.dirty || self.moving || self.slide.is_some() || self.scroll != self.scroll_to
    }

    pub fn draw(&mut self) {
        let mut canvas = self.canvas.take().expect("only taken while drawing");
        self.dirty = false;
        self.moving = false;
        match canvas.begin() {
            Ok(fresh) => {
                if fresh {
                    self.art.forget();
                }
                self.hovered = None;
                page::draw(self, &mut canvas);
                let seen = canvas.end();
                if fresh {
                    crate::log::write(&format!("first picture {} ms after the start", crate::log::age()));
                }
                if !seen {
                    unsafe { SetTimer(Some(self.window), COVERED_TIMER, 200, None) };
                    self.moving = false; // nobody sees it move
                }
            }
            Err(error) => crate::log::write(&format!("drawing failed: {error}")),
        }
        self.canvas = Some(canvas);
        self.dirty |= self.moving;
        self.follow_mouse();
        if self.peek.is_some() && self.video.w == 0.0 {
            self.place_video(); // the card has grown enough for its clip
        }
    }

    /// windows says when a window is covered but not when it can be seen again, so this asks now and then
    pub fn maybe_uncovered(&mut self) {
        if self.canvas().visible() {
            let _ = unsafe { KillTimer(Some(self.window), COVERED_TIMER) };
            self.dirty = true;
            self.draw_bar();
        }
    }

    #[cfg(debug_assertions)]
    pub fn log_player(&self) {
        if let Some(player) = &self.player {
            crate::log::write(&player.facts());
        }
    }

    #[cfg(debug_assertions)]
    pub fn save_frame(&mut self) {
        for (canvas, name) in [
            (&mut self.canvas, "page.raw"),
            (&mut self.bar_canvas, "bar.raw"),
            (&mut self.frame_canvas, "still.raw"),
        ] {
            canvas.as_mut().expect("only taken while drawing").save_to = Some(self.settings.folder.join(name));
        }
        self.dirty = true;
        self.draw_bar();
    }

    pub fn draw_bar(&mut self) {
        self.place_frame();
        if !unsafe { IsWindowVisible(self.bar) }.as_bool() {
            return;
        }
        let mut canvas = self.bar_canvas.take().expect("only taken while drawing");
        if canvas.begin().is_ok() {
            page::draw_bar(self, &mut canvas);
            canvas.end();
        }
        self.bar_canvas = Some(canvas);
    }
}

pub fn method_name(method: Method) -> &'static str {
    match method {
        Method::Anime => "Anime4K",
        Method::Nvidia => "NVIDIA super resolution",
        Method::Best => "Sharp",
        Method::Plain => "Off",
    }
}

fn mouse_is_over(window: HWND) -> bool {
    let mut at = POINT::default();
    unsafe { GetCursorPos(&mut at) }.is_ok() && unsafe { WindowFromPoint(at) } == window
}

fn set_place(window: HWND, order: HWND, place: Rect, scale: f32) {
    let px = |v: f32| (v * scale).round() as i32;
    let (x, y) = (px(place.x), px(place.y));
    let (w, h) = (px(place.right()) - x, px(place.bottom()) - y);
    let _ = unsafe { SetWindowPos(window, Some(order), x, y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW) };
}

/// opens the setup for the download programs, which comes with atlas
fn open_page(address: &str) {
    // a test has nobody who wants to see it, but goes on from there
    if cfg!(debug_assertions) && std::env::var_os("ATLAS_SILENT").is_some() {
        crate::log::write(&format!("page {address}"));
        return;
    }
    use windows::Win32::UI::Shell::ShellExecuteW;
    unsafe {
        ShellExecuteW(
            None,
            windows::core::w!("open"),
            &windows::core::HSTRING::from(address),
            None,
            None,
            SW_SHOWNORMAL,
        )
    };
}

fn set_up() {
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let program = std::env::current_exe()
        .unwrap_or_default()
        .with_file_name("MediaStackSetup.exe");
    let program = windows::core::HSTRING::from(program.as_path());
    let started = unsafe {
        ShellExecuteW(
            None,
            windows::core::PCWSTR::null(),
            &program,
            windows::core::w!("--for-atlas"),
            None,
            SW_SHOWNORMAL,
        )
    };
    if started.0 as usize <= 32 {
        crate::log::write("the setup for the download programs did not open");
    }
}
