//! atlas for windows: opens the one window, loads the library behind it and passes on what windows reports
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod app;
mod art;
mod autostart;
mod checkup;
mod credits;
mod discover;
mod fill;
mod frames;
mod get;
mod gfx;
mod gone;
mod health;
mod helpers;
mod http;
mod jellyfin;
mod keep;
mod languages;
mod library;
mod live;
mod log;
mod lookup;
mod menu;
mod mpv;
mod nas;
mod packs;
mod page;
mod player;
mod programs;
mod relay;
mod rows;
mod scan;
mod scores;
mod settings;
mod sources;
mod space;
mod taste;
mod trailers;
mod tunarr;
mod tuner;
mod tunnel;
mod upscale;
mod vpn;
mod weight;

use app::{App, Note, Post, WM_FOLDER, WM_NOTE, WM_TRACKS};
use get::Change;
use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::mpsc::channel;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{
    DWMWA_CAPTION_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DwmFlush, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BLACK_BRUSH, CreateSolidBrush, GetStockObject, HBRUSH, ScreenToClient, ValidateRect,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemServices::MK_SHIFT;
use windows::Win32::System::Threading::{CreateMutexW, GetCurrentProcess, TerminateProcess};
use windows::Win32::UI::Controls::{
    TASKDIALOG_BUTTON, TASKDIALOGCONFIG, TDCBF_CANCEL_BUTTON, TDF_ALLOW_DIALOG_CANCELLATION,
    TDF_POSITION_RELATIVE_TO_WINDOW, TDF_USE_COMMAND_LINKS, TaskDialogIndirect, WM_MOUSELEAVE,
};
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, FileOpenDialog, FileSaveDialog, IFileDialog,
    IFileOpenDialog, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, Result, w};

const MAIN: PCWSTR = w!("AtlasWindow");
const HOST: PCWSTR = w!("AtlasVideo");
const BAR: PCWSTR = w!("AtlasControls");
const FRAME: PCWSTR = w!("AtlasFrame");

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// None while the app is busy: windows sends some messages from inside a call the app itself just made
fn with_app<T>(work: impl FnOnce(&mut App) -> T) -> Option<T> {
    APP.with(|app| app.try_borrow_mut().ok()?.as_mut().map(work))
}

fn main() -> Result<()> {
    // started by atlas itself as administrator, for one small job and without a window
    let words: Vec<String> = std::env::args().skip(1).collect();
    if words.first().is_some_and(|word| word == autostart::AS_ADMIN) {
        autostart::as_admin(&words[1..], &helpers::ESSENTIAL);
        return Ok(());
    }
    if words.first().is_some_and(|word| word == relay::ALONE) {
        relay::alone();
        return Ok(());
    }
    let settings = settings::Settings::load();
    // a second start brings the open window forward; a test with its own folder is a different atlas
    let name = HSTRING::from(format!("Atlas {}", settings.folder.display()).replace('\\', "/"));
    let _only = unsafe { CreateMutexW(None, false, &name)? };
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        show_open_window(&name);
        return Ok(());
    }
    let graphics = gfx::head_start();
    log::start(&settings.folder);
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };

    let module: HINSTANCE = unsafe { GetModuleHandleW(None)? }.into();
    let back = COLORREF(page::BACK.swap_bytes() >> 8); // windows writes colours the other way round
    let arrow = unsafe { LoadCursorW(None, IDC_ARROW)? };
    for (class, handler) in [
        (MAIN, main_window as WndProc),
        (HOST, video_window),
        (BAR, bar_window),
        (FRAME, frame_window),
    ] {
        let class = WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(handler),
            hInstance: module,
            hCursor: arrow,
            // the number build.rs gives it; without this the title bar and alt+tab show a blank one
            hIcon: unsafe { LoadIconW(Some(module), PCWSTR(1 as *const u16)) }.unwrap_or_default(),
            // the colour before the first frame, so nothing flashes white
            hbrBackground: if class == HOST {
                HBRUSH(unsafe { GetStockObject(BLACK_BRUSH) }.0)
            } else {
                unsafe { CreateSolidBrush(back) }
            },
            lpszClassName: class,
            ..Default::default()
        };
        unsafe { RegisterClassW(&class) };
    }
    let make = |class, title: &HSTRING, style, size: (i32, i32), parent| unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            title,
            style,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            size.0,
            size.1,
            parent,
            None,
            Some(module),
            None,
        )
    };
    let scale = unsafe { GetDpiForSystem() } as f32 / 96.0;
    let size = ((1280.0 * scale) as i32, (820.0 * scale) as i32);
    let window = make(
        MAIN,
        &HSTRING::from("Atlas"),
        WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
        size,
        None,
    )?;
    let host = make(
        HOST,
        &HSTRING::new(),
        WS_CHILD | WS_CLIPSIBLINGS | WS_CLIPCHILDREN,
        (0, 0),
        Some(window),
    )?;
    let bar = make(BAR, &HSTRING::new(), WS_CHILD | WS_CLIPSIBLINGS, (0, 0), Some(window))?;
    let frame = make(FRAME, &HSTRING::new(), WS_CHILD | WS_CLIPSIBLINGS, (0, 0), Some(window))?;
    dark_frame(window, back);
    // how a second start finds this window
    unsafe { SetPropW(window, &name, Some(HANDLE(window.0)))? };

    let (sender, notes) = channel();
    let post = Post::new(sender, window);
    let server = http::Server {
        address: settings.text("server"),
        token: settings.secret("token"),
        ..Default::default()
    };
    let art = {
        let post = post.clone();
        art::Art::start(settings.folder.clone(), server.clone(), move |pixels| {
            post.send(Note::Art(pixels))
        })
    };
    let keeper = fill::Keeper::start(
        settings.folder.clone(),
        settings.folders(),
        server,
        settings.text("user_id"),
        post.clone(),
    );
    let asks = discover::start(settings.folder.clone(), post.clone());
    let trailers = trailers::start(settings.folder.clone(), post.clone());
    vpn::WHOLE.store(
        settings.flag("vpn_whole_pc", false),
        std::sync::atomic::Ordering::Relaxed,
    );
    let orders = get::start(settings.folder.clone(), settings.flag("use_vpn", true), post.clone());
    if !settings.text("language").is_empty() {
        // it was chosen, so the programs may be told. until then they keep what somebody set there
        let _ = orders.send(get::Order::Language(
            languages::short(&settings.text("language")).into(),
        ));
    }
    let known = nas::Saved::from_file(&serde_json::Value::Object(settings.map("nas")));
    // a day apart where there was none, as this knocks at every address of the network
    let notice = settings.flag("nas_offer", true) && library::now() - settings.number("nas_looked", 0.0) > 86_400.0;
    let nas = nas::start(known, settings.secret("nas_token"), notice, post.clone());
    let chosen = Some(settings.text("keep_folder"))
        .filter(|folder| !folder.is_empty())
        .map(Into::into);
    let keep = keep::Keep::start(&settings.folder, chosen, post.clone());
    let saver = space::Saver::start(settings.folder.clone(), post.clone());
    let lives = live::start(settings.text("tunarr"), post.clone());
    let factories = gfx::Factories::new(graphics)?;
    let app = App::new(
        window, host, bar, frame, &factories, settings, art, keeper, asks, trailers, orders, nas, lives, keep, saver,
        post, notes,
    );
    APP.with(|slot| *slot.borrow_mut() = Some(app));
    let _ = unsafe { ShowWindow(window, SW_SHOWDEFAULT) };

    let mut message = MSG::default();
    loop {
        while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
            if message.message == WM_QUIT {
                log::write("closed");
                // everything is saved by now; taking the graphics apart piece by piece would only take time
                // (and the graphics driver has been seen to change the exit code on the way out)
                unsafe {
                    let _ = TerminateProcess(GetCurrentProcess(), 0);
                }
            }
            unsafe {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        if with_app(App::tick).unwrap_or(false) {
            let _ = unsafe { DwmFlush() }; // the next frame when the screen is ready for it
        } else {
            let _ = unsafe { WaitMessage() }; // nothing moves: no work at all until something happens
        }
    }
}

/// a dark title bar in the page's own colour, and dark menus
fn dark_frame(window: HWND, back: COLORREF) {
    let on = windows::core::BOOL(1);
    unsafe {
        let _ = DwmSetWindowAttribute(window, DWMWA_USE_IMMERSIVE_DARK_MODE, &on as *const _ as *const _, 4);
        let _ = DwmSetWindowAttribute(window, DWMWA_CAPTION_COLOR, &back as *const _ as *const _, 4);
        // windows has no public call for dark menus; explorer uses this one, and without it they are just light
        const SET_PREFERRED_APP_MODE: u32 = 135;
        const FORCE_DARK: i32 = 2;
        if let Ok(theme) = libloading::os::windows::Library::load_with_flags(
            "uxtheme.dll",
            libloading::os::windows::LOAD_LIBRARY_SEARCH_SYSTEM32,
        ) {
            if let Ok(set) = theme.get_ordinal::<unsafe extern "system" fn(i32) -> i32>(SET_PREFERRED_APP_MODE as u16) {
                set(FORCE_DARK);
            }
            std::mem::forget(theme); // the setting lives as long as the library stays loaded
        }
    }
}

fn show_open_window(name: &HSTRING) {
    let mut window = HWND::default();
    while let Ok(found) = unsafe { FindWindowExW(None, Some(window), MAIN, PCWSTR::null()) } {
        window = found;
        if unsafe { GetPropW(window, name) }.0 as isize == window.0 as isize {
            unsafe {
                // it may be hidden, finishing downloads
                if !IsWindowVisible(window).as_bool() {
                    let _ = ShowWindow(window, SW_SHOW);
                }
                if IsIconic(window).as_bool() {
                    let _ = ShowWindow(window, SW_RESTORE);
                }
                let _ = SetForegroundWindow(window);
            }
            return;
        }
    }
}

type WndProc = unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT;

fn point(lparam: LPARAM) -> (i32, i32) {
    (lparam.0 as i16 as i32, (lparam.0 >> 16) as i16 as i32)
}

/// windows asks for the shape before it tells where the mouse went, so this is also called after each move
fn show_cursor(shape: PCWSTR) {
    unsafe { SetCursor(LoadCursorW(None, shape).ok()) };
}

/// windows only says that the mouse left a window when it is asked to
fn tell_when_left(window: HWND) {
    let mut leave = TRACKMOUSEEVENT {
        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
        dwFlags: TME_LEAVE,
        hwndTrack: window,
        dwHoverTime: 0,
    };
    // tests move a mouse that isn't really there, and windows would report at once that it left
    if !(cfg!(debug_assertions) && std::env::var_os("ATLAS_SILENT").is_some()) {
        let _ = unsafe { TrackMouseEvent(&mut leave) };
    }
}

/// a hand over what can be pressed, and the usual one for text where something can be typed
fn page_cursor() -> PCWSTR {
    match with_app(|app| app.under_mouse().cloned()).flatten() {
        Some(app::Do::Search) => IDC_IBEAM,
        Some(_) => IDC_HAND,
        None => IDC_ARROW,
    }
}

extern "system" fn main_window(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let (x, y) = point(lparam);
    let done = match message {
        WM_NOTE => with_app(App::read_notes),
        WM_TRACKS => Some(player_menu(window, wparam.0 == 1)),
        app::WM_SOURCES => {
            let save = wparam.0 == 1;
            if let Some(file) = choose_file(window, if save { File::SaveSources } else { File::Sources }) {
                with_app(|app| app.change_sources(if save { Change::Save(file) } else { Change::Load(file) }));
            }
            Some(())
        }
        app::WM_CLOSED => {
            let _ = unsafe { DestroyWindow(window) };
            Some(())
        }
        WM_SHOWWINDOW if wparam.0 != 0 => {
            with_app(App::stay);
            None
        }
        app::WM_TUNNEL => {
            if let Some(file) = choose_file(window, File::Tunnel) {
                with_app(|app| app.set_up_tunnel(Some(file)));
            }
            Some(())
        }
        WM_FOLDER => {
            if let Some(folder) = choose_folder(window) {
                with_app(|app| {
                    if wparam.0 == app::KEPT {
                        app.keep_in(Some(folder))
                    } else {
                        app.use_folder(folder)
                    }
                });
            }
            Some(())
        }
        #[cfg(debug_assertions)]
        app::WM_TEST_MENU => {
            let entries = with_app(|app| app.open_menu(wparam.0 == 1)).unwrap_or_default();
            let pick = menu::answer(entries, lparam.0 as usize);
            with_app(|app| {
                if pick == Some(menu::Pick::SubtitleFile) {
                    app.add_subtitles(&std::env::var("ATLAS_SUBTITLE").unwrap_or_default());
                }
                app.picked(pick);
                app.log_player();
            })
        }
        #[cfg(debug_assertions)]
        app::WM_SAVE_FRAME => with_app(App::save_frame),
        WM_PAINT => with_app(|app| {
            let _ = unsafe { ValidateRect(Some(window), None) };
            app.draw();
        }),
        // once the app paints by itself, erasing first would flicker
        WM_ERASEBKGND if with_app(|_| ()).is_some() => return LRESULT(1),
        WM_SIZE if wparam.0 as u32 != SIZE_MINIMIZED => with_app(App::resized),
        // minimizing something that plays makes it small instead of hiding it
        WM_SYSCOMMAND if wparam.0 as u32 & 0xfff0 == SC_MINIMIZE && with_app(App::minimize).unwrap_or(false) => {
            Some(())
        }
        WM_GETMINMAXINFO if !with_app(|app| app.mini).unwrap_or(true) => {
            let scale = unsafe { GetDpiForWindow(window) }.max(96) as f32 / 96.0;
            let limits = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
            limits.ptMinTrackSize = POINT {
                x: (860.0 * scale) as i32,
                y: (560.0 * scale) as i32,
            };
            Some(())
        }
        WM_MOUSEMOVE => {
            tell_when_left(window);
            let moved = with_app(|app| app.mouse_moved(x, y));
            show_cursor(page_cursor());
            moved
        }
        WM_MOUSELEAVE => with_app(App::mouse_left),
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => with_app(|app| app.click(x, y)),
        WM_XBUTTONUP if (wparam.0 >> 16) as u16 == XBUTTON1 => with_app(App::go_back),
        WM_MOUSEWHEEL | WM_MOUSEHWHEEL => with_app(|app| {
            let notches = (wparam.0 >> 16) as i16 as f32 / WHEEL_DELTA as f32;
            if message == WM_MOUSEHWHEEL {
                app.wheel_sideways(notches)
            } else if wparam.0 as u32 & MK_SHIFT.0 != 0 {
                app.wheel_sideways(-notches)
            } else {
                app.wheel(notches)
            }
        }),
        WM_KEYDOWN => with_app(|app| app.key(VIRTUAL_KEY(wparam.0 as u16))),
        WM_CHAR => char::from_u32(wparam.0 as u32).and_then(|letter| with_app(|app| app.typed(letter))),
        WM_SETCURSOR if (lparam.0 & 0xffff) as u32 == HTCLIENT => {
            show_cursor(page_cursor());
            return LRESULT(1);
        }
        WM_TIMER => with_app(|app| match wparam.0 {
            app::CLIP_TIMER => app.start_clip(),
            app::HIDE_TIMER => app.maybe_hide_controls(),
            app::PEEK_TIMER => app.open_peek(),
            app::CARET_TIMER => app.blink(),
            app::LIVE_TIMER => app.look_after_live(),
            _ => app.maybe_uncovered(),
        }),
        WM_CLOSE => {
            close(window);
            Some(())
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            Some(())
        }
        _ => None,
    };
    done.map(|()| LRESULT(0))
        .unwrap_or_else(|| unsafe { DefWindowProcW(window, message, wparam, lparam) })
}

extern "system" fn video_window(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let (x, y) = point(lparam);
    let done = match message {
        WM_MOUSEMOVE => with_app(|app| app.mouse_over_video(x, y)),
        WM_LBUTTONDOWN => with_app(|app| app.click_host(x, y)),
        WM_LBUTTONUP => with_app(App::let_go),
        WM_LBUTTONDBLCLK => with_app(App::double_click_host),
        WM_SETCURSOR => {
            if with_app(|app| app.hides_cursor()).unwrap_or(false) {
                unsafe { SetCursor(None) };
                return LRESULT(1);
            }
            let mut at = POINT::default();
            let _ = unsafe { GetCursorPos(&mut at) };
            let _ = unsafe { ScreenToClient(window, &mut at) };
            let shape = match with_app(|app| app.corner(at.x, at.y)).flatten() {
                Some((right, bottom)) if right == bottom => IDC_SIZENWSE,
                Some(_) => IDC_SIZENESW,
                None => return unsafe { DefWindowProcW(window, message, wparam, lparam) },
            };
            unsafe { SetCursor(LoadCursorW(None, shape).ok()) };
            return LRESULT(1);
        }
        _ => None,
    };
    done.map(|()| LRESULT(0))
        .unwrap_or_else(|| unsafe { DefWindowProcW(window, message, wparam, lparam) })
}

extern "system" fn bar_window(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let (x, y) = point(lparam);
    let done = match message {
        WM_PAINT => {
            let _ = unsafe { ValidateRect(Some(window), None) };
            with_app(App::draw_bar)
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => with_app(|app| app.press_bar(x, y)),
        WM_MOUSEMOVE => {
            tell_when_left(window);
            let moved = with_app(|app| app.move_on_bar(x, y));
            show_cursor(if with_app(|app| app.over_control()).unwrap_or(false) {
                IDC_HAND
            } else {
                IDC_ARROW
            });
            moved
        }
        WM_SETCURSOR => {
            show_cursor(if with_app(|app| app.over_control()).unwrap_or(false) {
                IDC_HAND
            } else {
                IDC_ARROW
            });
            return LRESULT(1);
        }
        WM_MOUSELEAVE => with_app(App::mouse_left_bar),
        WM_CAPTURECHANGED => with_app(App::lost_mouse),
        WM_LBUTTONUP => with_app(App::release_bar),
        _ => None,
    };
    done.map(|()| LRESULT(0))
        .unwrap_or_else(|| unsafe { DefWindowProcW(window, message, wparam, lparam) })
}

/// the small picture above the timeline. the mouse goes through it to the video
extern "system" fn frame_window(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
        WM_PAINT => {
            let _ = unsafe { ValidateRect(Some(window), None) };
            with_app(App::draw_frame);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}

/// closing never leaves a download program behind, and never interrupts a download without asking
fn close(window: HWND) {
    let Some(names) = with_app(|app| {
        app.stop(); // remembers the place before anything is torn down
        app.downloading()
    }) else {
        return;
    };
    let mut finish = false;
    if !names.is_empty() {
        const FINISH: i32 = 101;
        const STOP: i32 = 102;
        let buttons = [
            TASKDIALOG_BUTTON {
                nButtonID: FINISH,
                pszButtonText: w!("Finish downloading, then close\nAtlas stays out of sight until it is done"),
            },
            TASKDIALOG_BUTTON {
                nButtonID: STOP,
                pszButtonText: w!("Close now\nThe download carries on the next time you open Atlas"),
            },
        ];
        let heading = HSTRING::from(match names.as_slice() {
            [one] => format!("{one} is still downloading"),
            more => format!("{} titles are still downloading", more.len()),
        });
        let question = TASKDIALOGCONFIG {
            cbSize: size_of::<TASKDIALOGCONFIG>() as u32,
            hwndParent: window,
            dwFlags: TDF_USE_COMMAND_LINKS | TDF_ALLOW_DIALOG_CANCELLATION | TDF_POSITION_RELATIVE_TO_WINDOW,
            dwCommonButtons: TDCBF_CANCEL_BUTTON,
            pszWindowTitle: w!("Atlas"),
            pszMainInstruction: PCWSTR(heading.as_ptr()),
            cButtons: buttons.len() as u32,
            pButtons: buttons.as_ptr(),
            nDefaultButton: FINISH,
            ..Default::default()
        };
        let mut answer = 0;
        if unsafe { TaskDialogIndirect(&question, Some(&mut answer), None, None) }.is_err()
            || answer != FINISH && answer != STOP
        {
            return;
        }
        finish = answer == FINISH;
    }
    let _ = unsafe { ShowWindow(window, SW_HIDE) };
    with_app(|app| app.close_helpers(finish));
}

/// windows' own folder picker; None when the person closed it
fn choose_folder(window: HWND) -> Option<String> {
    if unattended() {
        return None;
    }
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let picker: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        picker
            .SetOptions(FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST)
            .ok()?;
        picker.SetTitle(w!("Where are your films and shows?")).ok()?;
        picker.Show(Some(window)).ok()?;
        let name = picker.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let folder = name.to_string().ok();
        CoTaskMemFree(Some(name.0 as *const _));
        folder
    }
}

/// a test that clicks everywhere has nobody to answer a dialog
fn unattended() -> bool {
    cfg!(debug_assertions) && std::env::var_os("ATLAS_UNATTENDED").is_some()
}

/// what a file is chosen for
#[derive(Clone, Copy, PartialEq)]
enum File {
    SaveSources,
    Sources,
    Subtitles,
    /// a connection file from a vpn
    Tunnel,
}

fn choose_file(window: HWND, what: File) -> Option<PathBuf> {
    if unattended() {
        return None;
    }
    let save = what == File::SaveSources;
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let picker: IFileDialog = if save {
            CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER).ok()?
        } else {
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?
        };
        if what == File::Subtitles {
            let kinds = w!("*.srt;*.ass;*.ssa;*.vtt;*.sub;*.sup");
            picker
                .SetFileTypes(&[COMDLG_FILTERSPEC {
                    pszName: w!("Subtitles"),
                    pszSpec: kinds,
                }])
                .ok()?;
        } else if what == File::Tunnel {
            picker
                .SetFileTypes(&[COMDLG_FILTERSPEC {
                    pszName: w!("VPN connection files"),
                    pszSpec: w!("*.conf;*.ovpn"),
                }])
                .ok()?;
        } else {
            picker
                .SetFileTypes(&[COMDLG_FILTERSPEC {
                    pszName: w!("Atlas sources"),
                    pszSpec: w!("*.atlas-sources"),
                }])
                .ok()?;
            picker.SetDefaultExtension(w!("atlas-sources")).ok()?;
        }
        if save {
            picker.SetFileName(w!("My sources")).ok()?;
        }
        picker.Show(Some(window)).ok()?;
        let name = picker.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let file = name.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(name.0 as *const _));
        file
    }
}

/// the player's menus. they run a message loop, so the app isn't held meanwhile
fn player_menu(window: HWND, options: bool) {
    if unattended() {
        return;
    }
    let Some(entries) = with_app(|app| app.open_menu(options)).filter(|entries| !entries.is_empty()) else {
        return;
    };
    let pick = menu::show(window, entries);
    let file = pick == Some(menu::Pick::SubtitleFile);
    with_app(|app| app.picked(pick));
    if file && let Some(file) = choose_file(window, File::Subtitles) {
        with_app(|app| app.add_subtitles(&file.display().to_string()));
    }
}
