//! makes a video that is smaller than the screen look sharp on it, with the methods atlas 1.x used: anime4k for drawn
//! pictures, nvidia's super resolution for filmed ones, mpv's best scaler elsewhere. keeping up always comes first:
//! when frames are late it steps down for the rest of the video
use std::path::PathBuf;
use std::time::{Duration, Instant};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};

/// anime4k "mode a (hq)", in this order (mit licence, github.com/bloc97/anime4k)
const ANIME4K: [&str; 6] = [
    "Anime4K_Clamp_Highlights.glsl",
    "Anime4K_Restore_CNN_VL.glsl",
    "Anime4K_Upscale_CNN_x2_VL.glsl",
    "Anime4K_AutoDownscalePre_x2.glsl",
    "Anime4K_AutoDownscalePre_x4.glsl",
    "Anime4K_Upscale_CNN_x2_M.glsl",
];
/// enlarging by less than this isn't visible
const WORTH_IT: f64 = 1.05;
/// a resize comes as many small steps, and a new video reports its facts one by one
const SETTLE: Duration = Duration::from_millis(350);
const CHECK_EVERY: Duration = Duration::from_secs(5);
/// a new method is prepared by the graphics card first, which costs a few frames once and says nothing about after
const WARM_UP: Duration = Duration::from_secs(4);
/// frames that may be late between two checks
const LATE: i64 = 6;
/// below this many pictures a second the screen can't show 24 a second evenly without help
const FAST_SCREEN: f64 = 100.0;

/// from the most work to none
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Method {
    Anime,
    Nvidia,
    Best,
    Plain,
}

impl Method {
    fn lighter(self) -> Self {
        match self {
            Self::Anime => Self::Nvidia,
            Self::Nvidia => Self::Best,
            _ => Self::Plain,
        }
    }
}

/// what mpv says about the video and the place it is shown in
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Facts {
    video: (f64, f64),
    place: (f64, f64),
    on_card: bool,
    late: i64,
    late_decoding: i64,
    screen: f64,
}

pub struct Upscaler {
    facts: Facts,
    due: Option<Instant>,
    /// a film, not a clip: a small silent preview isn't worth the graphics card's time
    film: bool,
    anime: bool,
    heaviest: Method,
    now: Option<(Method, String)>,
    changed: Instant,
    paced: Option<bool>,
    keep_pace: bool,
    checked: (Instant, i64),
    rtx: bool,
    files: Vec<PathBuf>,
}

/// what the player has to be told: names of mpv settings with their values
pub type Orders = Vec<(&'static str, String)>;

/// the properties to watch
pub const WATCHED: [&str; 8] = [
    "video-params/w", "video-params/h", "osd-width", "osd-height", "hwdec-current", "frame-drop-count", "decoder-frame-drop-count", "display-fps",
];

impl Upscaler {
    pub fn new() -> Self {
        Self {
            facts: Facts::default(),
            due: None,
            film: false,
            anime: false,
            heaviest: Method::Anime,
            now: None,
            changed: Instant::now(),
            paced: None,
            keep_pace: true,
            checked: (Instant::now(), 0),
            rtx: has_rtx(),
            files: files(),
        }
    }

    /// another video begins; what the last one couldn't keep up with may be fine for this one
    pub fn begin(&mut self, film: bool, anime: bool) {
        self.film = film;
        self.anime = anime;
        self.heaviest = Method::Anime;
        self.keep_pace = true;
        self.checked = (Instant::now(), self.late());
        self.due = Some(Instant::now() + SETTLE);
    }

    /// how smoothly the last video went, for the log
    pub fn report(&self) {
        if self.film {
            crate::log::write(&format!("{} frames late in the last video, on a {:.0} hz screen", self.late(), self.facts.screen));
        }
    }

    fn late(&self) -> i64 {
        self.facts.late + self.facts.late_decoding
    }

    pub fn learn(&mut self, which: usize, value: &str) {
        let number = value.parse::<f64>().unwrap_or(0.0);
        let before = self.facts;
        match which {
            0 => self.facts.video.0 = number,
            1 => self.facts.video.1 = number,
            2 => self.facts.place.0 = number,
            3 => self.facts.place.1 = number,
            4 => self.facts.on_card = !matches!(value, "" | "no"),
            5 => self.facts.late = number as i64,
            6 => self.facts.late_decoding = number as i64,
            _ => self.facts.screen = number,
        }
        if which == 5 || which == 6 {
            self.judge();
        } else if self.facts != before {
            self.due = Some(Instant::now() + SETTLE);
        }
    }

    /// late frames piling up mean this is too much for the pc
    fn judge(&mut self) {
        let late = self.late();
        if late < self.checked.1 || self.changed.elapsed() < WARM_UP {
            self.checked = (Instant::now(), late); // still warming up, or counted from zero again for a new file
        }
        if late - self.checked.1 >= LATE && self.film && self.checked.0.elapsed() < CHECK_EVERY {
            let method = self.now.as_ref().map(|(method, _)| *method).unwrap_or(Method::Plain);
            if method < Method::Plain {
                self.heaviest = method.lighter();
            } else {
                self.keep_pace = false;
            }
            crate::log::write(&format!("{} frames were late with {method:?} upscaling, so it does less now", late - self.checked.1));
            self.due = Some(Instant::now());
            self.checked = (Instant::now(), late);
        } else if self.checked.0.elapsed() >= CHECK_EVERY {
            self.checked = (Instant::now(), late);
        }
    }

    /// seconds until there is something to do; None: nothing planned
    pub fn wait(&self) -> Option<f64> {
        self.due.map(|due| due.saturating_duration_since(Instant::now()).as_secs_f64())
    }

    /// what to change now, usually nothing
    pub fn orders(&mut self) -> Orders {
        let mut orders = Orders::new();
        if self.due.is_none_or(|due| due > Instant::now()) {
            return orders;
        }
        self.due = None;
        let Facts { video, place, screen, .. } = self.facts;
        if video.0 <= 0.0 || video.1 <= 0.0 || place.0 <= 0.0 || place.1 <= 0.0 {
            return orders; // no picture yet; its size will wake this again
        }
        let scale = (place.0 / video.0).min(place.1 / video.1);
        let method = choose(self.film, self.anime && !self.files.is_empty(), self.rtx && self.facts.on_card, scale).max(self.heaviest);
        let method = if method == Method::Nvidia && !(self.rtx && self.facts.on_card) { Method::Best } else { method };
        let method = if scale <= WORTH_IT { Method::Plain } else { method };
        // nvidia's filter works for one exact size
        let filter = if method == Method::Nvidia { format!("d3d11vpp=scaling-mode=nvidia:scale={scale:.2}") } else { String::new() };
        let wish = (method, filter.clone());
        if self.now.as_ref() != Some(&wish) {
            let shaders: Vec<String> = self.files.iter().map(|file| file.display().to_string()).collect();
            orders.push(("glsl-shaders", if method == Method::Anime { shaders.join(";") } else { String::new() }));
            orders.push(("vf", filter));
            let scaler = if method == Method::Best { "ewa_lanczossharp" } else { "lanczos" };
            orders.push(("scale", scaler.into()));
            orders.push(("cscale", scaler.into()));
            if self.film {
                crate::log::write(&format!("{method:?} upscaling, {:.0}p shown at {:.0}p", video.1, video.1 * scale));
            }
            self.now = Some(wish);
            self.changed = Instant::now();
        }
        // on a slow screen, frames that fall between two refreshes are shared between them instead of coming unevenly
        let paced = self.film && self.keep_pace && screen > 0.0 && screen < FAST_SCREEN;
        if self.paced != Some(paced) {
            orders.push(("interpolation", if paced { "yes" } else { "no" }.into()));
            orders.push(("video-sync", if self.film && self.keep_pace { "display-resample" } else { "audio" }.into()));
            self.paced = Some(paced);
        }
        orders
    }
}

fn choose(film: bool, anime: bool, nvidia: bool, scale: f64) -> Method {
    match (film && scale > WORTH_IT, anime, nvidia) {
        (false, ..) => Method::Plain,
        (true, true, _) => Method::Anime,
        (true, false, true) => Method::Nvidia,
        (true, false, false) => Method::Best,
    }
}

/// super resolution needs an rtx card, and only the first card draws the video
fn has_rtx() -> bool {
    let name = || -> windows::core::Result<String> {
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
            let look = factory.EnumAdapters1(0)?.GetDesc1()?;
            Ok(String::from_utf16_lossy(&look.Description))
        }
    };
    name().is_ok_and(|name| name.contains("RTX"))
}

/// the anime4k files beside the program, or nothing when one is missing
fn files() -> Vec<PathBuf> {
    let beside = std::env::current_exe().unwrap_or_default().with_file_name("anime4k");
    let source = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/anime4k"));
    let folder = if cfg!(debug_assertions) { source } else { beside };
    let files: Vec<PathBuf> = ANIME4K.iter().map(|name| folder.join(name)).collect();
    if files.iter().all(|file| file.exists()) { files } else { Vec::new() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn film(anime: bool, rtx: bool) -> Upscaler {
        let mut upscaler = Upscaler { rtx, files: vec!["a".into()], ..Upscaler::new() };
        upscaler.begin(true, anime);
        for (which, value) in ["1920", "1080", "2560", "1440", "d3d11va", "0", "0", "60"].iter().enumerate() {
            upscaler.learn(which, value);
        }
        upscaler.due = Some(Instant::now());
        upscaler
    }

    fn method(upscaler: &mut Upscaler) -> Method {
        upscaler.orders();
        upscaler.now.as_ref().unwrap().0
    }

    #[test]
    fn drawn_and_filmed_pictures_get_their_own_method() {
        assert_eq!(method(&mut film(true, true)), Method::Anime);
        assert_eq!(method(&mut film(false, true)), Method::Nvidia);
        assert_eq!(method(&mut film(false, false)), Method::Best);
    }

    #[test]
    fn a_picture_that_already_fills_its_place_is_left_alone() {
        let mut upscaler = film(true, true);
        upscaler.learn(0, "3840");
        upscaler.learn(1, "2160");
        upscaler.due = Some(Instant::now());
        assert_eq!(method(&mut upscaler), Method::Plain);
    }

    #[test]
    fn late_frames_step_it_down_until_playback_keeps_up() {
        let mut upscaler = film(true, false);
        let mut late = 0;
        for expected in [Method::Anime, Method::Best, Method::Plain] {
            assert_eq!(method(&mut upscaler), expected);
            upscaler.learn(5, &(late + 40).to_string()); // while it warms up nothing counts
            assert!(upscaler.due.is_none());
            late += 40 + LATE;
            upscaler.changed = Instant::now().checked_sub(WARM_UP).unwrap();
            upscaler.learn(5, &late.to_string());
        }
        assert!(!upscaler.keep_pace);
    }
}
