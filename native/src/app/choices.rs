//! what a person decides in the settings, and looking for what is wrong
use super::{App, WATCHING, open_page};
use crate::get::{Change, Order};
use crate::library::Kind;
use crate::{checkup, nas, tunnel, upscale, vpn};
use serde_json::Value;
use std::path::PathBuf;
use std::sync::atomic::Ordering;

/// the others that say something to a person who helps
const ELSEWHERE: [&str; 6] = [
    "download_size",
    "get_here",
    "use_vpn",
    "vpn_whole_pc",
    "save_space",
    "delete_watched",
];

impl App {
    /// keeps it, and tells a video that is open
    pub(super) fn choose(&mut self, key: &'static str, value: Value) {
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
            "language" | "sound_language" | "anime_sound" => player.prefer_languages(&self.settings),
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

    /// looks at everything. `programs` is what to do with the download programs meanwhile
    pub(super) fn check_up(&mut self, programs: Order) {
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
    pub(super) fn report(&mut self) {
        let mut private: Vec<String> = ["USERPROFILE", "USERNAME", "COMPUTERNAME"]
            .iter()
            .filter_map(|name| std::env::var(name).ok())
            .collect();
        private.extend([
            self.settings.text("user_name"),
            self.nas_address.clone(),
            self.settings.text("tunarr"),
        ]);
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

    pub(super) fn use_whole_vpn(&mut self, on: bool) {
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
}

pub(super) fn set_up() {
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
