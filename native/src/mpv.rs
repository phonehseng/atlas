//! the few libmpv calls atlas needs, loaded when the first video plays so a browsing window stays small
use libloading::{Library, Symbol};
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use crate::upscale::{State, Upscaler, WATCHED, Wish};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Debug)]
pub enum Event {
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
const FORMAT_DOUBLE: c_int = 5;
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
                        FORMAT_STRING => unsafe { CStr::from_ptr(*(property.data as *const *const c_char)) }.to_string_lossy(),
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
                    (PAUSED, FORMAT_FLAG) => on_event(Event::Paused(unsafe { *(property.data as *const c_int) } != 0)),
                    (END, FORMAT_FLAG) if unsafe { *(property.data as *const c_int) } != 0 => on_event(Event::End(position)),
                    _ => {}
                }
            }
            _ => {}
        }
    }
    upscaler.report();
    unsafe { (api.destroy)(api.handle) };
}

unsafe fn symbol<'a, T>(dll: &'a Library, name: &str) -> Result<Symbol<'a, T>, String> {
    unsafe { dll.get(name.as_bytes()) }.map_err(|e| format!("this copy of the video player is too old: {e}"))
}

fn text(value: &str) -> CString {
    CString::new(value.replace('\0', "")).unwrap_or_default()
}

fn dll_path() -> std::path::PathBuf {
    let beside = std::env::current_exe().unwrap_or_default().with_file_name("libmpv-2.dll");
    std::env::var_os("ATLAS_MPV").map(Into::into).unwrap_or(beside)
}
