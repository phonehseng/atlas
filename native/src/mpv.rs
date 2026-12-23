//! the few libmpv calls atlas needs, loaded when the first video plays so a browsing window stays small
use crate::upscale::{State, Upscaler, WATCHED, Wish};
use libloading::{Library, Symbol};
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Debug)]
pub enum Event {
    /// there are more or fewer of them than before
    Tracks,
    Position(f64),
    Duration(f64),
    Paused(bool),
    /// the file is open and its tracks and chapters are known, before its first frame
    Loaded,
    /// the first frame after a load or a seek is on screen
    Showing,
    /// playback stopped at the end of the file, with the position it got to
    End(f64),
    Failed,
}

type Handle = *mut c_void;

struct Api {
    _dll: Library,
    handle: Handle,
    command_async: unsafe extern "C" fn(Handle, u64, *const *const c_char) -> c_int,
    set_property: unsafe extern "C" fn(Handle, *const c_char, *const c_char) -> c_int,
    get_property: unsafe extern "C" fn(Handle, *const c_char) -> *mut c_char,
    observe: unsafe extern "C" fn(Handle, u64, *const c_char, c_int) -> c_int,
    wait_event: unsafe extern "C" fn(Handle, f64) -> *mut RawEvent,
    free: unsafe extern "C" fn(*mut c_void),
    destroy: unsafe extern "C" fn(Handle),
    wake: unsafe extern "C" fn(Handle),
    /// a video that is about to start: is it a film rather than a clip, and is it anime?
    next: Mutex<Option<(bool, bool)>>,
    /// how to upscale from now on
    wish: Mutex<Option<Wish>>,
    /// what the upscaler does now
    upscaling: Mutex<State>,
}

// libmpv's client api may be called from any thread
unsafe impl Send for Api {}
unsafe impl Sync for Api {}

#[repr(C)]
struct RawEvent {
    id: c_int,
    error: c_int,
    reply: u64,
    data: *mut c_void,
}

#[repr(C)]
struct RawProperty {
    name: *const c_char,
    format: c_int,
    data: *mut c_void,
}

#[repr(C)]
struct RawEndFile {
    reason: c_int,
    error: c_int,
}

// numbers from mpv's client.h
const FORMAT_STRING: c_int = 1;
const FORMAT_FLAG: c_int = 3;
const FORMAT_INT64: c_int = 4;
const FORMAT_DOUBLE: c_int = 5;
const FORMAT_MAP: c_int = 8;
const FORMAT_BYTES: c_int = 9;
const EVENT_SHUTDOWN: c_int = 1;
const EVENT_END_FILE: c_int = 7;
const EVENT_FILE_LOADED: c_int = 8;
const EVENT_SEEK: c_int = 20;
const EVENT_PLAYBACK_RESTART: c_int = 21;
const EVENT_PROPERTY: c_int = 22;
const END_FILE_ERROR: c_int = 4;

const POSITION: u64 = 1;
const DURATION: u64 = 2;
const PAUSED: u64 = 3;
const END: u64 = 4;
const TRACKS: u64 = 5;
/// the upscaler's properties are numbered from here
const UPSCALER: u64 = 100;

/// how often the position is passed on; every frame would wake the window for nothing
const REPORT_EVERY: Duration = Duration::from_millis(250);

pub struct Mpv {
    api: Arc<Api>,
}

impl Mpv {
    pub fn start(options: &[(&str, String)], on_event: impl Fn(Event) + Send + 'static) -> Result<Self, String> {
        let dll = unsafe { Library::new(dll_path()) }.map_err(|e| format!("the video player is missing: {e}"))?;
        let api = unsafe {
            let create: Symbol<unsafe extern "C" fn() -> Handle> = symbol(&dll, "mpv_create")?;
            let set_option: Symbol<unsafe extern "C" fn(Handle, *const c_char, *const c_char) -> c_int> =
                symbol(&dll, "mpv_set_option_string")?;
            let initialize: Symbol<unsafe extern "C" fn(Handle) -> c_int> = symbol(&dll, "mpv_initialize")?;
            let handle = create();
            if handle.is_null() {
                return Err("the video player didn't start".into());
            }
            for (name, value) in options {
                if set_option(handle, text(name).as_ptr(), text(value).as_ptr()) < 0 {
                    crate::log::write(&format!("mpv doesn't take {name}={value}"));
                }
            }
            if initialize(handle) < 0 {
                return Err("the video player didn't start".into());
            }
            Api {
                handle,
                command_async: *symbol(&dll, "mpv_command_async")?,
                set_property: *symbol(&dll, "mpv_set_property_string")?,
                get_property: *symbol(&dll, "mpv_get_property_string")?,
                observe: *symbol(&dll, "mpv_observe_property")?,
                wait_event: *symbol(&dll, "mpv_wait_event")?,
                free: *symbol(&dll, "mpv_free")?,
                destroy: *symbol(&dll, "mpv_terminate_destroy")?,
                wake: *symbol(&dll, "mpv_wakeup")?,
                next: Mutex::new(None),
                wish: Mutex::new(None),
                upscaling: Mutex::new(State::default()),
                _dll: dll,
            }
        };
        let api = Arc::new(api);
        for (id, name, format) in [
            (POSITION, "time-pos", FORMAT_DOUBLE),
            (DURATION, "duration", FORMAT_DOUBLE),
            (PAUSED, "pause", FORMAT_FLAG),
            (END, "eof-reached", FORMAT_FLAG),
            (TRACKS, "track-list/count", FORMAT_INT64),
        ] {
            unsafe { (api.observe)(api.handle, id, text(name).as_ptr(), format) };
        }
        for (n, name) in WATCHED.iter().enumerate() {
            unsafe { (api.observe)(api.handle, UPSCALER + n as u64, text(name).as_ptr(), FORMAT_STRING) };
        }
        let listener = api.clone();
        std::thread::spawn(move || listen(&listener, on_event));
        Ok(Self { api })
    }

    /// tells the upscaler what kind of video comes next
    pub fn begin(&self, film: bool, anime: bool) {
        *self.api.next.lock().unwrap() = Some((film, anime));
        unsafe { (self.api.wake)(self.api.handle) };
    }

    pub fn choose_upscaling(&self, wish: Wish) {
        *self.api.wish.lock().unwrap() = Some(wish);
        unsafe { (self.api.wake)(self.api.handle) };
    }

    pub fn upscaling(&self) -> State {
        *self.api.upscaling.lock().unwrap()
    }

    pub fn command(&self, words: &[&str]) {
        let words: Vec<CString> = words.iter().map(|word| text(word)).collect();
        let mut pointers: Vec<*const c_char> = words.iter().map(|word| word.as_ptr()).collect();
        pointers.push(std::ptr::null());
        unsafe { (self.api.command_async)(self.api.handle, 0, pointers.as_ptr()) };
    }

    pub fn set(&self, name: &str, value: &str) {
        self.api.set(name, value);
    }

    pub fn get(&self, name: &str) -> Option<String> {
        unsafe {
            let value = (self.api.get_property)(self.api.handle, text(name).as_ptr());
            if value.is_null() {
                return None;
            }
            let copy = CStr::from_ptr(value).to_string_lossy().into_owned();
            (self.api.free)(value as *mut c_void);
            Some(copy)
        }
    }
}

impl Api {
    fn set(&self, name: &str, value: &str) -> bool {
        unsafe { (self.set_property)(self.handle, text(name).as_ptr(), text(value).as_ptr()) >= 0 }
    }
}

impl Drop for Mpv {
    fn drop(&mut self) {
        // the listener sees the shutdown and frees the player on its own thread: mpv closes its window by
        // talking to ours, which would lock up if our thread sat waiting here
        self.command(&["quit"]);
    }
}

fn listen(api: &Api, on_event: impl Fn(Event)) {
    let mut position = 0.0;
    let mut reported = Instant::now() - REPORT_EVERY;
    // it lives on this thread, so looking at frames and changing filters never holds up the window
    let mut upscaler = Upscaler::new();
    loop {
        if let Some((film, anime)) = api.next.lock().unwrap().take() {
            upscaler.begin(film, anime);
        }
        if let Some(wish) = api.wish.lock().unwrap().take() {
            upscaler.choose(wish);
        }
        for (name, value) in upscaler.orders() {
            if !api.set(name, &value) {
                crate::log::write(&format!("mpv refused {name}={value}"));
            }
        }
        *api.upscaling.lock().unwrap() = upscaler.state();
        let event = unsafe { &*(api.wait_event)(api.handle, upscaler.wait().unwrap_or(-1.0)) };
        match event.id {
            EVENT_SHUTDOWN => break,
            EVENT_FILE_LOADED => on_event(Event::Loaded),
            EVENT_SEEK => upscaler.jumped(),
            EVENT_PLAYBACK_RESTART => {
                upscaler.jumped();
                reported = Instant::now() - REPORT_EVERY;
                on_event(Event::Showing);
            }
            EVENT_END_FILE => {
                if unsafe { &*(event.data as *const RawEndFile) }.reason == END_FILE_ERROR {
                    on_event(Event::Failed);
                }
            }
            EVENT_PROPERTY => {
                let property = unsafe { &*(event.data as *const RawProperty) };
                if event.reply >= UPSCALER {
                    let value = match property.format {
                        FORMAT_STRING => {
                            unsafe { CStr::from_ptr(*(property.data as *const *const c_char)) }.to_string_lossy()
                        }
                        _ => "".into(),
                    };
                    upscaler.learn((event.reply - UPSCALER) as usize, &value);
                    continue;
                }
                match (event.reply, property.format) {
                    (POSITION, FORMAT_DOUBLE) => {
                        position = unsafe { *(property.data as *const f64) };
                        if reported.elapsed() >= REPORT_EVERY {
                            reported = Instant::now();
                            on_event(Event::Position(position));
                        }
                    }
                    (DURATION, FORMAT_DOUBLE) => on_event(Event::Duration(unsafe { *(property.data as *const f64) })),
                    (TRACKS, FORMAT_INT64) => on_event(Event::Tracks),
                    (PAUSED, FORMAT_FLAG) => on_event(Event::Paused(unsafe { *(property.data as *const c_int) } != 0)),
                    (END, FORMAT_FLAG) if unsafe { *(property.data as *const c_int) } != 0 => {
                        on_event(Event::End(position))
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    upscaler.report();
    unsafe { (api.destroy)(api.handle) };
}

/// mpv's own way to hand over a value of any kind; the union in front is as wide as a pointer
#[repr(C)]
struct Node {
    value: *mut c_void,
    format: c_int,
}

#[repr(C)]
struct NodeList {
    count: c_int,
    values: *const Node,
    keys: *const *const c_char,
}

#[repr(C)]
struct Bytes {
    data: *const u8,
    size: usize,
}

/// takes single small frames from a file without showing or playing it. it belongs to one thread, which may wait for it
pub struct Stills {
    handle: Handle,
    set_property: unsafe extern "C" fn(Handle, *const c_char, *const c_char) -> c_int,
    command: unsafe extern "C" fn(Handle, *const *const c_char, *mut Node) -> c_int,
    wait_event: unsafe extern "C" fn(Handle, f64) -> *mut RawEvent,
    free_node: unsafe extern "C" fn(*mut Node),
    destroy: unsafe extern "C" fn(Handle),
    _dll: Library,
}

/// a frame that takes longer than this isn't worth waiting for
const PATIENCE: Duration = Duration::from_secs(5);

impl Stills {
    pub fn open(path: &str, at: f64, room: (u32, u32)) -> Result<Self, String> {
        let dll = unsafe { Library::new(dll_path()) }.map_err(|e| format!("the video player is missing: {e}"))?;
        let (width, height) = room;
        let stills = unsafe {
            let create: Symbol<unsafe extern "C" fn() -> Handle> = symbol(&dll, "mpv_create")?;
            let initialize: unsafe extern "C" fn(Handle) -> c_int = *symbol(&dll, "mpv_initialize")?;
            let stills = Self {
                set_property: *symbol(&dll, "mpv_set_property_string")?,
                command: *symbol(&dll, "mpv_command_ret")?,
                wait_event: *symbol(&dll, "mpv_wait_event")?,
                free_node: *symbol(&dll, "mpv_free_node_contents")?,
                destroy: *symbol(&dll, "mpv_terminate_destroy")?,
                handle: create(),
                _dll: dll,
            };
            if stills.handle.is_null() {
                return Err("the video player didn't start".into());
            }
            for (name, value) in [
                ("vo", "null"),
                ("ao", "null"),
                ("aid", "no"),
                ("sid", "no"),
                ("audio-file-auto", "no"),
                ("sub-auto", "no"),
                ("pause", "yes"),
                ("idle", "yes"),
                ("keep-open", "yes"),
                ("ytdl", "no"),
                ("load-scripts", "no"),
                // the graphics card is busy with the film itself, and one frame at a time is little work
                ("hwdec", "no"),
                // more threads would each want another frame before the first one comes out
                ("vd-lavc-threads", "1"),
                ("vd-lavc-fast", "yes"),
                ("vd-lavc-skiploopfilter", "all"),
                ("hr-seek", "no"),
                ("cache", "no"),
                ("demuxer-readahead-secs", "0"),
                ("demuxer-max-bytes", "8MiB"),
                ("demuxer-max-back-bytes", "0"),
                ("start", &at.to_string()),
                (
                    "http-header-fields",
                    &if path.starts_with("http") {
                        crate::nas::header().unwrap_or_default()
                    } else {
                        String::new()
                    },
                ),
                (
                    "vf",
                    &format!(
                        "lavfi=[scale=w='min({width},{height}*dar)':h='min({height},{width}/dar)'\
                         :flags=bilinear,setsar=1]"
                    ),
                ),
            ] {
                if (stills.set_property)(stills.handle, text(name).as_ptr(), text(value).as_ptr()) < 0 {
                    crate::log::write(&format!("mpv doesn't take {name}={value} for frames"));
                }
            }
            if initialize(stills.handle) < 0 {
                return Err("the video player didn't start".into());
            }
            stills
        };
        stills.command(&["loadfile", path], None);
        Ok(stills)
    }

    /// the frame nearest to this time that can be shown without the ones before it, which is what makes this quick
    pub fn take_at(&mut self, at: f64) -> Option<(u32, u32, Vec<u8>)> {
        // what is left from an earlier frame that came too late would be taken for this one
        while unsafe { &*(self.wait_event)(self.handle, 0.0) }.id != 0 {}
        self.command(&["seek", &at.to_string(), "absolute+keyframes"], None)
            .then_some(())?;
        self.take()
    }

    /// waits for the frame that was asked for: its width, height and pixels, four bytes each
    pub fn take(&mut self) -> Option<(u32, u32, Vec<u8>)> {
        let until = Instant::now() + PATIENCE;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return None;
            }
            match unsafe { &*(self.wait_event)(self.handle, left.as_secs_f64()) }.id {
                EVENT_PLAYBACK_RESTART => break,
                EVENT_SHUTDOWN | EVENT_END_FILE => return None,
                _ => {}
            }
        }
        let mut answer = Node {
            value: std::ptr::null_mut(),
            format: 0,
        };
        if !self.command(&["screenshot-raw", "video", "bgr0"], Some(&mut answer)) {
            return None;
        }
        let picture = unsafe { read_picture(&answer) };
        unsafe { (self.free_node)(&mut answer) };
        picture
    }

    fn command(&self, words: &[&str], answer: Option<&mut Node>) -> bool {
        let words: Vec<CString> = words.iter().map(|word| text(word)).collect();
        let mut pointers: Vec<*const c_char> = words.iter().map(|word| word.as_ptr()).collect();
        pointers.push(std::ptr::null());
        unsafe {
            (self.command)(
                self.handle,
                pointers.as_ptr(),
                answer.map_or(std::ptr::null_mut(), |node| node as *mut Node),
            ) >= 0
        }
    }
}

impl Drop for Stills {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe { (self.destroy)(self.handle) };
        }
    }
}

/// the answer to screenshot-raw: a list with "w", "h", "stride" and "data"
unsafe fn read_picture(answer: &Node) -> Option<(u32, u32, Vec<u8>)> {
    if answer.format != FORMAT_MAP {
        return None;
    }
    let (mut width, mut height, mut stride, mut data) = (0usize, 0usize, 0usize, &[][..]);
    unsafe {
        let list = &*(answer.value as *const NodeList);
        for n in 0..list.count as usize {
            let node = &*list.values.add(n);
            match (CStr::from_ptr(*list.keys.add(n)).to_bytes(), node.format) {
                (b"w", FORMAT_INT64) => width = node.value as usize,
                (b"h", FORMAT_INT64) => height = node.value as usize,
                (b"stride", FORMAT_INT64) => stride = node.value as usize,
                (b"data", FORMAT_BYTES) => {
                    let bytes = &*(node.value as *const Bytes);
                    data = std::slice::from_raw_parts(bytes.data, bytes.size);
                }
                _ => {}
            }
        }
    }
    if width == 0 || height == 0 || stride < width * 4 || data.len() < stride * (height - 1) + width * 4 {
        return None;
    }
    let mut pixels: Vec<u8> = data
        .chunks(stride)
        .take(height)
        .flat_map(|row| &row[..width * 4])
        .copied()
        .collect();
    // the fourth byte is unused by mpv, but means see-through when it is drawn
    pixels.chunks_exact_mut(4).for_each(|pixel| pixel[3] = 255);
    Some((width as u32, height as u32, pixels))
}

unsafe fn symbol<'a, T>(dll: &'a Library, name: &str) -> Result<Symbol<'a, T>, String> {
    unsafe { dll.get(name.as_bytes()) }.map_err(|e| format!("this copy of the video player is too old: {e}"))
}

fn text(value: &str) -> CString {
    CString::new(value.replace('\0', "")).unwrap_or_default()
}

/// the part that plays videos is where it should be
pub fn is_there() -> bool {
    dll_path().exists()
}

fn dll_path() -> std::path::PathBuf {
    let beside = std::env::current_exe()
        .unwrap_or_default()
        .with_file_name("libmpv-2.dll");
    std::env::var_os("ATLAS_MPV").map(Into::into).unwrap_or(beside)
}
