//! the window's state and what clicks, keys and the video do to it
mod arriving;
mod choices;
mod deleting;
mod drawing;
mod getting;
mod input;
mod live;
mod messages;
mod mini;
mod moving;
mod options;
mod picture;
mod playing;
mod previews;
mod sliding;

use crate::art::Art;
use crate::discover::{Ask, Guide};
use crate::fill::Keeper;
use crate::frames::{Frame, Spot};
use crate::get::{Change, Order, Stage, Wanted};
use crate::gfx::{Canvas, Factories, Rect};
use crate::gone::Gone;
use crate::health::Check;
use crate::keep::{self, Keep};
use crate::library::{Kind, Library};
use crate::player::Player;
use crate::rows::Row;
use crate::settings::Settings;
use crate::sources::Source;
use crate::space::{self, Saver};
use crate::taste::Taste;
use crate::trailers::Wish;
use crate::tuner::Tuner;
use crate::{autostart, nas, tunnel};
use choices::set_up;
pub use messages::{Do, Note, Post, View};
use mini::Grip;
pub use options::method_name;
use serde_json::Value;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender};
use std::time::Instant;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap;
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
/// the line in the search bar that shows where letters go
pub const CARET_TIMER: usize = 5;
/// looks after a tv channel, and moves the guide on
pub const LIVE_TIMER: usize = 6;
/// the choices about playing, by their names in the settings
const WATCHING: [&str; 13] = [
    "fullscreen_on_play",
    "autoplay_next",
    "skip_intros",
    "credits_mini",
    "previews",
    "subtitles",
    "sub_size",
    "language",
    "sound_language",
    "anime_sound",
    "passthrough",
    "upscaling",
    "hwdec",
];
const SPEEDS: [f64; 7] = [0.5, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0];
const SLIDE: f32 = 0.28;

/// the card with a clip and a description that opens over a title the mouse rests on
pub struct Peek {
    pub title: usize,
    pub from: Rect,
    pub card: Rect,
    pub since: Instant,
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
    /// one at home that this pc isn't connected to: its address and name
    pub nas_nearby: Option<(String, String)>,
    lives: Sender<crate::live::Ask>,
    /// the tv channels, none for most people
    pub live: crate::live::State,
    /// the channel that is on
    pub tuner: Option<Tuner>,
    /// what somebody types as the address of tunarr
    pub tunarr_address: String,
    /// when the controls were drawn last
    bar_drawn: Instant,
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
    /// the rows of the first page. None: they have to be worked out again
    rows: Option<Rc<Vec<Row>>>,
    offers: Option<Rc<Vec<Row>>>,
    /// where each row that slides is, by its name
    pub strips: HashMap<String, sliding::Strip>,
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
        lives: Sender<crate::live::Ask>,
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
            nas_nearby: None,
            lives,
            live: Default::default(),
            tuner: None,
            tunarr_address: String::new(),
            bar_drawn: Instant::now(),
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
            rows: None,
            offers: None,
            strips: HashMap::new(),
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
                    ("anime_sound", "".into()),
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
            Do::TurnRow(name, forward) => self.turn_row(&name, forward),
            Do::Play(index, from_start) => self.play(index, from_start),
            Do::Season(season) => {
                self.season = season;
                self.scroll = 0.0;
                self.scroll_to = 0.0;
            }
            Do::Channel(id) => self.watch_channel(&id),
            Do::UseTunarr => self.use_tunarr(),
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
            Do::NasTake(place) => {
                self.go(View::Nas);
                self.ask_nas(nas::Ask::Connect(place));
            }
            Do::NasNotNow => {
                self.nas_nearby = None;
                self.settings.set("nas_offer", false.into());
            }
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
