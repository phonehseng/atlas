//! the programs that do the downloading: finds them on this pc, starts them when they are needed and closes them again.
//! only what atlas started is ever closed; a program that was already running belongs to the person
use crate::autostart::{self, Memory, State};
use crate::http::Server;
use crate::relay;
use crate::vpn::{self, Vpn};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, ERROR_SERVICE_ALREADY_RUNNING, HANDLE};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::Services::*;
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::System::TaskScheduler::*;
use windows::Win32::System::Threading::*;
use windows::Win32::System::Variant::VARIANT;
use windows::core::{BSTR, HSTRING, Interface, PCWSTR};

/// task or service name, usual port, and when it is closed: the ones that watch the others first, the vpn guard last
const PARTS: [(&str, u16, u8); 10] = [
    ("mediasorterwatcher", 0, 3),
    ("qbittorrent", 8080, 2),
    ("prowlarr", 9696, 2),
    ("byparr", 0, 2),
    ("trawl", 0, 2),
    ("sonarr", 8989, 1),
    ("radarr", 7878, 1),
    ("bazarr", 6767, 1),
    ("unpackerr", 0, 1),
    ("cleanuparr", 0, 0),
];
/// without these nothing can be downloaded
pub const ESSENTIAL: [&str; 4] = ["qbittorrent", "prowlarr", "sonarr", "radarr"];
/// these show what is already there, also on a tv, so they stay on whatever happens to the downloads
const WATCHING: [&str; 2] = ["jellyfin", "jfago"];
/// the installer's folder in the task scheduler, then the one older hand-made setups use
const FOLDERS: [&str; 2] = ["\\Media Stack", "\\Media Server"];
/// the slowest start worth waiting for, on an old pc with a hard drive
const SLOW_START: Duration = Duration::from_secs(120);
/// how long the sites that were given up on may take to answer before the search begins without them
const SLOW_SITE: Duration = Duration::from_secs(8);

enum Runs {
    /// with its name
    Task(String, IRegisteredTask),
    Service(String),
}

struct Part {
    id: &'static str,
    runs: Runs,
    server: Server,
    closes: u8,
    ours: bool,
}

pub struct Helpers {
    parts: Vec<Part>,
    pub vpn: Option<Vpn>,
    memory: PathBuf,
    /// the setup's folder in the task scheduler
    folder: Option<ITaskFolder>,
    /// the setup's other tasks that start with windows, or did before atlas took over
    others: Vec<(String, IRegisteredTask)>,
    autostart: Memory,
    /// qbittorrent's settings file
    settings: Option<PathBuf>,
}

struct Tasks {
    folder: Option<ITaskFolder>,
    /// name, arguments, task
    list: Vec<(String, String, IRegisteredTask)>,
}

/// why nothing can be downloaded now
pub enum Trouble {
    /// this pc has no download programs yet
    Missing,
    /// the vpn with this name isn't connected
    /// and whether going without is a choice
    Vpn(String, bool),
    /// a sentence for the person
    Other(String),
}

pub fn ident(name: &str) -> String {
    name.chars()
        .filter(char::is_ascii_alphanumeric)
        .collect::<String>()
        .to_lowercase()
}

impl Helpers {
    /// to be used on the thread that called this
    pub fn find(home: &Path, use_vpn: bool) -> Self {
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        // tests have a folder of their own, so they can never touch the real programs
        let test = if cfg!(debug_assertions) {
            std::env::var("ATLAS_TASK_FOLDER").ok()
        } else {
            None
        };
        let folders: Vec<String> = match &test {
            Some(folder) => vec![folder.clone()],
            None => FOLDERS.iter().map(|folder| folder.to_string()).collect(),
        };
        let mut parts = Vec::new();
        let mut guard = None;
        let mut others = Vec::new();
        let mut folder = None;
        let autostart = Memory::read(home);
        for name in folders {
            let Ok(tasks) = tasks(&name) else { continue };
            for (name, arguments, task) in tasks.list {
                let Some((id, port, closes)) = PARTS.into_iter().find(|part| part.0 == ident(&name)) else {
                    if !WATCHING.contains(&ident(&name).as_str())
                        && (autostart.has(&name) || autostart::starts_itself(&name, &task))
                    {
                        others.push((name, task));
                    }
                    continue;
                };
                if id == "mediasorterwatcher" {
                    guard = Some(arguments.clone());
                }
                parts.push(Part {
                    id,
                    runs: Runs::Task(name, task),
                    server: address(id, port, &arguments),
                    closes,
                    ours: false,
                });
            }
            if !parts.is_empty() {
                folder = tasks.folder;
                break; // one setup per pc: a leftover folder from an older one is ignored
            }
        }
        if test.is_none() {
            for (id, port, closes) in PARTS {
                if ESSENTIAL.contains(&id) && !parts.iter().any(|part| part.id == id) && service_state(id).is_some() {
                    parts.push(Part {
                        id,
                        runs: Runs::Service(id.into()),
                        server: address(id, port, ""),
                        closes,
                        ours: false,
                    });
                }
            }
        }
        parts.sort_by_key(|part| PARTS.iter().position(|known| known.0 == part.id));
        let tied = tied_adapter(guard.as_deref()).filter(|_| test.is_none());
        let vpn = Vpn::find(tied.as_deref(), test.is_some()).filter(|vpn| use_vpn || vpn.tied);
        let settings = match &test {
            Some(_) => Some(home.join("qBittorrent.ini")),
            None => qbittorrent_settings(),
        };
        let mut helpers = Self {
            parts,
            vpn,
            memory: home.join("started.json"),
            folder,
            others,
            autostart,
            settings,
        };
        helpers.remember_ours();
        helpers
    }

    /// the way for searches, when there is a tunnel for it to go through
    pub fn open_searches() {
        if vpn::private_address().is_some() {
            relay::open();
        }
    }

    /// what can't be done without a program that isn't there
    pub fn complete(&self) -> bool {
        ESSENTIAL.iter().all(|id| self.parts.iter().any(|part| part.id == *id))
    }

    pub fn server(&self, id: &str) -> Option<&Server> {
        self.parts.iter().find(|part| part.id == id).map(|part| &part.server)
    }

    pub fn any_ours(&self) -> bool {
        self.parts.iter().any(|part| part.ours) || self.vpn.as_ref().is_some_and(|vpn| vpn.ours)
    }

    /// everything needed for downloading is on and answers. the error is a sentence for the person
    pub fn start(&mut self) -> Result<(), Trouble> {
        if !self.complete() {
            return Err(Trouble::Missing);
        }
        // before anything else: a search would leave from the home connection otherwise
        let connected = self.vpn.as_mut().is_none_or(Vpn::connect);
        self.save_ours();
        if !connected {
            let (name, tied) = self
                .vpn
                .as_ref()
                .map(|vpn| (vpn.name.clone(), vpn.tied))
                .unwrap_or_default();
            return Err(Trouble::Vpn(name, !tied));
        }
        let private = self.vpn.as_ref().is_some_and(Vpn::private);
        if private && !relay::open() {
            return Err(Trouble::Other(
                "Searches can't get to the VPN. Restart the PC and try again.".into(),
            ));
        }
        let mut failed = None;
        for part in self.parts.iter_mut().filter(|part| !part.running()) {
            if let Some(file) = self.settings.as_ref().filter(|_| part.id == "qbittorrent") {
                keep_quiet(file);
            }
            match part.start() {
                Ok(()) => part.ours = true,
                Err(why) => {
                    crate::log::write(&format!("{} did not start: {why}", part.id));
                    if ESSENTIAL.contains(&part.id) {
                        failed = Some(format!("{} couldn't start.", part.id));
                    }
                }
            }
        }
        self.save_ours();
        if let Some(why) = failed {
            return Err(Trouble::Other(why));
        }
        let since = Instant::now();
        while let Some(late) = self
            .parts
            .iter()
            .find(|part| ESSENTIAL.contains(&part.id) && !part.answers())
        {
            if vpn::LEAVING.load(Ordering::Relaxed) {
                return Err(Trouble::Other("Atlas is closing.".into()));
            }
            if since.elapsed() > SLOW_START {
                return Err(Trouble::Other(format!("{} is taking very long to start.", late.id)));
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        self.tie_downloads();
        self.tie_looking();
        if let Err(why) = self.tie_searches(private) {
            crate::log::write(&format!("prowlarr's connection: {why}"));
            if private {
                return Err(Trouble::Other("Searches couldn't be sent through the VPN.".into()));
            }
        }
        // prowlarr first: the others only hear from the sites it hasn't given up on
        if let Some(server) = self.server("prowlarr") {
            forgive_sites(server);
        }
        std::thread::scope(|scope| {
            for server in ["sonarr", "radarr"].iter().filter_map(|id| self.server(id)) {
                scope.spawn(|| forgive(server));
            }
        });
        Ok(())
    }

    /// qbittorrent only talks through the vpn, so a dropped connection stops it instead of showing the home address.
    /// a choice somebody already made there stays, unless atlas has a tunnel of its own
    fn tie_downloads(&self) {
        let (Some(adapter), Some(server)) = (self.vpn.as_ref().and_then(Vpn::adapter), self.server("qbittorrent"))
        else {
            return;
        };
        let read = |path: &str| {
            server
                .get(path)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
                .unwrap_or_default()
        };
        let now = read("/api/v2/app/preferences");
        let offered = read("/api/v2/app/networkInterfaceList");
        let Some(one) = offered
            .as_array()
            .into_iter()
            .flatten()
            .find(|one| one["name"] == adapter.as_str())
        else {
            return;
        };
        // its own tunnel can come back with another address
        let address = vpn::private_address()
            .filter(|_| adapter == vpn::PRIVATE)
            .map(|address| address.to_string());
        let settled = match &address {
            // windows may also know it by another number each time it is opened
            Some(address) => {
                now["current_network_interface"] == one["value"] && now["current_interface_address"] == address.as_str()
            }
            // tied to atlas's own tunnel from before, it would wait for that one forever
            None => now["current_network_interface"] != "" && now["current_interface_name"] != vpn::PRIVATE,
        };
        if !settled {
            let wish = json!({"current_network_interface": one["value"], "current_interface_name": adapter,
                "current_interface_address": address.unwrap_or_default()});
            let _ = server.form(
                "/api/v2/app/setPreferences",
                &format!("json={}", crate::http::escape(&wish.to_string())),
            );
        }
    }

    /// sonarr and radarr go through everything new every few minutes. somebody who doesn't want that has it off, and
    /// gets their own pace back later. what atlas itself is asked to get doesn't need it
    fn tie_looking(&mut self) {
        for id in ["sonarr", "radarr"] {
            let Some(server) = self.server(id).cloned() else {
                continue;
            };
            let read = server
                .get("/api/v3/config/indexer")
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
            let Some(mut now) = read else { continue };
            let minutes = now["rssSyncInterval"].as_i64().unwrap_or(0);
            let (wish, before) = match self.autostart.pace(id) {
                _ if self.autostart.asks_only() && minutes > 0 => (0, Some(minutes)),
                Some(before) if !self.autostart.asks_only() => (before, None),
                _ => continue,
            };
            // remembered before it is changed, and only forgotten once it is back
            if before.is_some() {
                self.autostart.keep_pace(id, before);
            }
            now["rssSyncInterval"] = wish.into();
            let path = format!("/api/v3/config/indexer/{}", now["id"].as_i64().unwrap_or(1));
            match server.call("PUT", &path, Some(&now.to_string())) {
                Ok(_) if before.is_none() => self.autostart.keep_pace(id, None),
                Ok(_) => {}
                Err(why) => crate::log::write(&format!("{id} looks for new things as before: {why}")),
            }
        }
    }

    /// whether new episodes and films are looked for without being asked. closed programs hear of it when they start
    pub fn look_alone(&mut self, on: bool) -> State {
        self.autostart.ask_only(!on);
        self.tie_looking();
        self.autostart()
    }

    /// prowlarr, and the helpers it hands its settings to, go through atlas's own tunnel. without one, only a setting
    /// that atlas made is taken back
    fn tie_searches(&self, private: bool) -> Result<(), String> {
        let Some(server) = self.server("prowlarr") else {
            return Ok(());
        };
        let mut now: Value =
            serde_json::from_slice(&server.get("/api/v1/config/host")?).map_err(|why| why.to_string())?;
        let ours =
            now["proxyEnabled"] == true && now["proxyHostname"] == "127.0.0.1" && now["proxyPort"] == relay::PORT;
        if ours == private {
            return Ok(());
        }
        now["proxyEnabled"] = private.into();
        if private {
            now["proxyType"] = "http".into();
            now["proxyHostname"] = "127.0.0.1".into();
            now["proxyPort"] = relay::PORT.into();
            now["proxyUsername"] = "".into();
            now["proxyPassword"] = "".into();
            now["proxyBypassLocalAddresses"] = true.into(); // sonarr, radarr and its own helpers are on this pc
        }
        let path = format!("/api/v1/config/host/{}", now["id"].as_i64().unwrap_or(1));
        server.call("PUT", &path, Some(&now.to_string())).map(|_| ())
    }

    /// something is still on its way in qbittorrent, also when it was not asked for here. sharing finished ones is not
    pub fn downloading(&self) -> bool {
        const MOVING: [&str; 6] = [
            "downloading",
            "forcedDL",
            "metaDL",
            "forcedMetaDL",
            "allocating",
            "moving",
        ];
        let list = self
            .server("qbittorrent")
            .and_then(|server| server.get("/api/v2/torrents/info").ok());
        let list: Value = list
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        list.as_array()
            .into_iter()
            .flatten()
            .any(|one| one["state"].as_str().is_some_and(|state| MOVING.contains(&state)))
    }

    /// the vpn dropped while it is needed
    pub fn unprotected(&self) -> bool {
        self.vpn.as_ref().is_some_and(|vpn| !vpn.up())
    }

    /// what starts with windows and what doesn't any more
    pub fn autostart(&self) -> State {
        let on = self.autostart.on();
        if on {
            return State {
                on: Some(true),
                names: self.autostart.names(),
                looks: !self.autostart.asks_only(),
                words: String::new(),
            };
        }
        let tasks = self
            .tasks()
            .filter(|(name, task)| autostart::starts_itself(name, task))
            .map(|(name, _)| name.clone());
        State {
            on: Some(false),
            names: tasks.chain(self.services()).collect(),
            looks: !self.autostart.asks_only(),
            words: String::new(),
        }
    }

    fn tasks(&self) -> impl Iterator<Item = (&String, &IRegisteredTask)> {
        let parts = self.parts.iter().filter_map(|part| {
            if let Runs::Task(name, task) = &part.runs {
                Some((name, task))
            } else {
                None
            }
        });
        parts.chain(self.others.iter().map(|(name, task)| (name, task)))
    }

    fn services(&self) -> Vec<String> {
        self.parts
            .iter()
            .filter_map(|part| {
                if let Runs::Service(name) = &part.runs {
                    Some(name.clone())
                } else {
                    None
                }
            })
            .collect()
    }

    /// true: they only start when atlas needs them. false: windows starts them again, as before
    pub fn only_when_needed(&mut self, on: bool) -> State {
        let Some(folder) = self.folder.clone() else {
            return self.autostart();
        };
        let list: Vec<(String, IRegisteredTask)> =
            self.tasks().map(|(name, task)| (name.clone(), task.clone())).collect();
        let mut stubborn = Vec::new();
        for (name, task) in list {
            let changed = if on {
                autostart::switch_off(&mut self.autostart, &folder, &name, &task)
            } else if self.autostart.has(&name) {
                autostart::switch_on(&mut self.autostart, &folder, &name, &task)
            } else {
                Ok(())
            };
            if let Err(why) = changed {
                crate::log::write(&format!("{name} still starts as before: {why}"));
                stubborn.push(name);
            }
        }
        let services = if on { self.services() } else { self.autostart.services() };
        if !services.is_empty() {
            if autostart::change_services(&services, on) {
                self.autostart.keep_services(if on { &services } else { &[] });
            } else {
                stubborn.extend(services);
            }
        }
        let mut state = self.autostart();
        if !stubborn.is_empty() {
            state.words = format!("Windows didn't allow this for {}.", stubborn.join(", "));
        }
        state
    }

    /// closes what atlas started, and nothing else.
    /// once they no longer start with windows, that is all of them
    pub fn stop(&mut self) {
        if self.autostart.on() {
            for part in self.parts.iter_mut().filter(|part| !part.ours) {
                part.ours = part.running() && part.may_stop();
            }
            for (_, task) in &self.others {
                end(task, 0);
            }
            // only the downloads use this one, so nobody else misses it
            if let Some(vpn) = self.vpn.as_mut().filter(|vpn| vpn.private() && vpn.up()) {
                vpn.ours = true;
            }
        }
        for wave in 0..=3 {
            std::thread::scope(|scope| {
                for part in self.parts.iter_mut().filter(|part| part.ours && part.closes == wave) {
                    // com objects from a multithreaded apartment may be used on any of its threads
                    let part = Shared(part);
                    scope.spawn(move || {
                        let part = part;
                        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
                        match part.0.stop() {
                            Ok(()) => part.0.ours = false,
                            Err(why) => crate::log::write(&format!("{} did not close: {why}", part.0.id)),
                        }
                    });
                }
            });
        }
        // last, so nothing is left running without it
        if let Some(vpn) = &mut self.vpn {
            if vpn.ours && vpn.private() {
                relay::close();
            }
            vpn.disconnect();
        }
        self.save_ours();
    }

    /// they all run now, whoever started them
    pub fn awake(&self) -> bool {
        ESSENTIAL
            .iter()
            .all(|id| self.parts.iter().any(|part| part.id == *id && part.listens()))
    }

    /// closes them and opens them again, also the ones that always run. those keep running afterwards
    pub fn restart(&mut self) -> Result<(), Trouble> {
        let before: Vec<(bool, bool)> = self.parts.iter().map(|part| (part.running(), part.ours)).collect();
        for (part, (running, _)) in self.parts.iter_mut().zip(&before) {
            part.ours = *running && part.may_stop();
        }
        self.stop();
        let answer = self.start();
        for (part, (running, ours)) in self.parts.iter_mut().zip(&before) {
            if *running {
                part.ours = *ours;
            }
        }
        self.save_ours();
        answer
    }

    /// after a crash atlas still knows what it started, unless windows started everything anew since
    fn remember_ours(&mut self) {
        let kept: Value = std::fs::read(&self.memory)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        if (kept["boot"].as_f64().unwrap_or(0.0) - boot()).abs() > 60.0 {
            return;
        }
        for part in &mut self.parts {
            part.ours = kept["ours"].as_array().into_iter().flatten().any(|id| id == part.id) && part.running();
        }
        if let Some(vpn) = &mut self.vpn {
            vpn.ours = kept["vpn"] == true && vpn.up();
        }
    }

    fn save_ours(&self) {
        let ours: Vec<&str> = self.parts.iter().filter(|part| part.ours).map(|part| part.id).collect();
        let _ = std::fs::write(
            &self.memory,
            json!({"boot": boot(), "ours": ours, "vpn": self.vpn.as_ref().is_some_and(|vpn| vpn.ours)}).to_string(),
        );
    }
}

struct Shared<'a>(&'a mut Part);
// safe because every thread that uses it joined the same multithreaded apartment first
unsafe impl Send for Shared<'_> {}

/// when windows started, in seconds
fn boot() -> f64 {
    crate::library::now() - unsafe { GetTickCount64() } as f64 / 1000.0
}

impl Part {
    fn running(&self) -> bool {
        let known = match &self.runs {
            Runs::Task(_, task) => unsafe { task.State() }.is_ok_and(|state| state == TASK_STATE_RUNNING),
            Runs::Service(name) => service_state(name).is_some_and(|state| state != SERVICE_STOPPED),
        };
        // the person may also have opened it by hand
        known || self.listens()
    }

    /// a closed port on this pc takes windows two seconds to refuse, and there are many to try
    fn listens(&self) -> bool {
        let port = self
            .server
            .address
            .rsplit(':')
            .next()
            .and_then(|rest| rest.split('/').next()?.parse::<u16>().ok());
        port.is_some_and(|port| {
            TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_millis(250)).is_ok()
        })
    }

    fn answers(&self) -> bool {
        let path = if self.id == "qbittorrent" {
            "/api/v2/app/version"
        } else {
            "/ping"
        };
        self.server.get(path).is_ok()
    }

    fn start(&self) -> Result<(), String> {
        match &self.runs {
            Runs::Task(_, task) => unsafe { task.Run(&VARIANT::default()) }
                .map(|_| ())
                .map_err(|e| e.message()),
            Runs::Service(name) => service(name, SERVICE_START, |handle| unsafe {
                match StartServiceW(handle, None) {
                    Err(e) if e.code() == ERROR_SERVICE_ALREADY_RUNNING.to_hresult() => Ok(()),
                    other => other,
                }
            }),
        }
    }

    /// asks first, so databases and downloads are saved; only a program that ignores that is ended
    fn stop(&self) -> Result<(), String> {
        let task = match &self.runs {
            Runs::Service(name) => {
                return service(name, SERVICE_STOP, |handle| unsafe {
                    ControlService(handle, SERVICE_CONTROL_STOP, &mut SERVICE_STATUS::default())
                });
            }
            Runs::Task(_, task) => task,
        };
        let processes = started_by(task);
        let asked = match self.id {
            "qbittorrent" => self.server.call("POST", "/api/v2/app/shutdown", None).is_ok(),
            "sonarr" | "radarr" => self.server.call("POST", "/api/v3/system/shutdown", None).is_ok(),
            "prowlarr" => self.server.call("POST", "/api/v1/system/shutdown", None).is_ok(),
            _ => false,
        };
        let patience = if !asked {
            0
        } else if self.id == "qbittorrent" {
            60_000
        } else {
            20_000
        };
        for process in &processes {
            process.end(patience);
        }
        let _ = unsafe { task.Stop(0) };
        Ok(())
    }

    /// a service belongs to windows until the person allowed this account to stop it
    fn may_stop(&self) -> bool {
        match &self.runs {
            Runs::Task(..) => true,
            Runs::Service(name) => autostart::is_ours(name),
        }
    }
}

// ------------------------------------------------------------------ tasks
/// everything in one folder of the task scheduler
fn tasks(folder: &str) -> windows::core::Result<Tasks> {
    let mut found = Vec::new();
    unsafe {
        let service: ITaskService = CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER)?;
        let none = VARIANT::default();
        service.Connect(&none, &none, &none, &none)?;
        let folder = service.GetFolder(&BSTR::from(folder))?;
        let list = folder.GetTasks(TASK_ENUM_HIDDEN.0)?;
        for n in 1..=list.Count()? {
            let task = list.get_Item(&VARIANT::from(n))?;
            let action = task.Definition()?.Actions()?.get_Item(1)?;
            let mut arguments = BSTR::new();
            if let Ok(program) = action.cast::<IExecAction>() {
                program.Arguments(&mut arguments)?;
            }
            found.push((task.Name()?.to_string(), arguments.to_string(), task));
        }
        Ok(Tasks {
            folder: Some(folder),
            list: found,
        })
    }
}

/// a process that can't be mistaken for a later one with the same number, because it is held open
struct Process(HANDLE);

impl Process {
    fn open(id: u32) -> Option<Self> {
        unsafe { OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, false, id) }
            .ok()
            .map(Self)
    }
    fn end(&self, patience: u32) {
        unsafe {
            if WaitForSingleObject(self.0, patience).0 != 0 {
                let _ = TerminateProcess(self.0, 1);
                WaitForSingleObject(self.0, 5000);
            }
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

fn end(task: &IRegisteredTask, patience: u32) {
    for process in started_by(task) {
        process.end(patience);
    }
    let _ = unsafe { task.Stop(0) };
}

/// the task's own process and everything that one started, parents first
fn started_by(task: &IRegisteredTask) -> Vec<Process> {
    let mut ids = Vec::new();
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    unsafe {
        if let Ok(running) = task.GetInstances(0) {
            for n in 1..=running.Count().unwrap_or(0) {
                ids.extend(
                    running
                        .get_Item(&VARIANT::from(n))
                        .and_then(|one| one.EnginePID())
                        .ok()
                        .filter(|id| *id != 0),
                );
            }
        }
        if let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) {
            let mut entry = PROCESSENTRY32W {
                dwSize: size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };
            let mut more = Process32FirstW(snapshot, &mut entry).is_ok();
            while more {
                children
                    .entry(entry.th32ParentProcessID)
                    .or_default()
                    .push(entry.th32ProcessID);
                more = Process32NextW(snapshot, &mut entry).is_ok();
            }
            let _ = CloseHandle(snapshot);
        }
    }
    let mut at = 0;
    while at < ids.len() {
        for child in children.get(&ids[at]).into_iter().flatten() {
            if !ids.contains(child) {
                ids.push(*child);
            }
        }
        at += 1;
    }
    ids.into_iter().filter_map(Process::open).collect()
}

// ------------------------------------------------------------------ services
fn service(name: &str, access: u32, work: impl FnOnce(SC_HANDLE) -> windows::core::Result<()>) -> Result<(), String> {
    let failed = |e: windows::core::Error| e.message();
    unsafe {
        let manager = OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT).map_err(failed)?;
        let result = OpenServiceW(manager, &HSTRING::from(name), access).and_then(|handle| {
            let result = work(handle);
            let _ = CloseServiceHandle(handle);
            result
        });
        let _ = CloseServiceHandle(manager);
        result.map_err(failed)
    }
}

/// None when there is no such service
fn service_state(name: &str) -> Option<SERVICE_STATUS_CURRENT_STATE> {
    let mut status = SERVICE_STATUS::default();
    service(name, SERVICE_QUERY_STATUS, |handle| unsafe {
        QueryServiceStatus(handle, &mut status)
    })
    .ok()?;
    Some(status.dwCurrentState)
}

// ------------------------------------------------------------------ where they answer
/// address and key, for the ones that have an address. sonarr, radarr and prowlarr keep both in a file of their own
fn address(id: &str, port: u16, arguments: &str) -> Server {
    if port == 0 {
        return Server::default();
    }
    if id == "bazarr" {
        return Server {
            address: format!("http://127.0.0.1:{port}"),
            key: bazarr_key(arguments).unwrap_or_default(),
            ..Server::default()
        };
    }
    let usual = Server {
        address: format!("http://127.0.0.1:{port}"),
        ..Server::default()
    };
    let shared = PathBuf::from(std::env::var_os("ProgramData").unwrap_or_default()).join(id);
    let folders = data_folder(arguments).map(PathBuf::from).into_iter().chain([shared]);
    let text = folders
        .filter_map(|folder| std::fs::read_to_string(folder.join("config.xml")).ok())
        .next();
    let Some(text) = text else { return usual };
    let value = |tag: &str| {
        let start = text.find(&format!("<{tag}>"))? + tag.len() + 2;
        Some(text[start..start + text[start..].find('<')?].trim().to_string())
    };
    let base = value("UrlBase").unwrap_or_default();
    let base = base.trim_matches('/');
    Server {
        address: format!(
            "http://127.0.0.1:{}{}{base}",
            value("Port").unwrap_or(port.to_string()),
            if base.is_empty() { "" } else { "/" }
        ),
        key: value("ApiKey").unwrap_or_default(),
        ..Server::default()
    }
}

/// bazarr keeps its key in a file of another kind, in the folder it was told or beside its program
fn bazarr_key(arguments: &str) -> Option<String> {
    let after = |text: &str| {
        Some(PathBuf::from(match text.trim_start().strip_prefix('"') {
            Some(quoted) => quoted.split('"').next()?,
            None => text.split_whitespace().next()?,
        }))
    };
    let folder = match arguments.split_once("--config") {
        Some((_, rest)) => after(rest)?,
        None => after(arguments)?.parent()?.join("data"),
    };
    let text = std::fs::read_to_string(folder.join("config").join("config.yaml")).ok()?;
    crate::languages::key_in(&text)
}

/// `-nobrowser -data="D:\Some Folder"` -> the folder
fn data_folder(arguments: &str) -> Option<&str> {
    let start = arguments.to_lowercase().find("data=")? + 5;
    let rest = &arguments[start..];
    match rest.strip_prefix('"') {
        Some(quoted) => quoted.split('"').next(),
        // `"-data=D:\Some Folder"`: the quote opened before the name
        None if arguments[..start].matches('"').count() % 2 == 1 => rest.split('"').next(),
        None => rest.split_whitespace().next(),
    }
}

/// prowlarr leaves a site alone for up to a day when it didn't answer, also when it was only the connection that was
/// gone
fn forgive_sites(server: &Server) {
    let blocked = list(server, "/api/v1/indexerstatus");
    let sites = list(server, "/api/v1/indexer")
        .into_iter()
        .filter(|site| blocked.iter().any(|one| one["indexerId"] == site["id"]));
    test_each(server, "/api/v1/indexer/test", sites.collect());
}

/// sonarr and radarr do the same with everything that didn't answer them. while atlas keeps those programs closed that
/// is all of them, and a search would find nothing
fn forgive(server: &Server) {
    let health = list(server, "/api/v3/health");
    for (part, kind) in [("Indexer", "indexer"), ("DownloadClient", "downloadclient")] {
        if health
            .iter()
            .any(|one| one["source"].as_str().is_some_and(|source| source.starts_with(part)))
        {
            test_each(
                server,
                &format!("/api/v3/{kind}/test"),
                list(server, &format!("/api/v3/{kind}")),
            );
        }
    }
}

fn list(server: &Server, path: &str) -> Vec<Value> {
    server
        .get(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// a test that goes well makes them count again. all at the same time, and the slowest ones finish on their own: a site
/// behind a browser check can take a minute, and the others are enough to begin with
fn test_each(server: &Server, path: &str, all: Vec<Value>) {
    let (done, waiting) = std::sync::mpsc::channel();
    let count = all.len();
    for one in all {
        let (server, path, done) = (server.clone(), path.to_string(), done.clone());
        std::thread::spawn(move || {
            if let Err(why) = server.call("POST", &path, Some(&one.to_string())) {
                crate::log::write(&format!(
                    "{} is left out for now: {why}",
                    one["name"].as_str().unwrap_or_default()
                ));
            }
            let _ = done.send(());
        });
    }
    let since = Instant::now();
    for _ in 0..count {
        if waiting.recv_timeout(SLOW_SITE.saturating_sub(since.elapsed())).is_err() {
            break;
        }
    }
}

/// the adapter this setup insists on: mediasorter's guard names one, or qbittorrent is tied to it
fn tied_adapter(guard: Option<&str>) -> Option<String> {
    let guarded = || {
        let script = guard?
            .split('"')
            .find(|part| part.to_lowercase().ends_with("mediasorter.py"))?;
        let words = std::fs::read_to_string(Path::new(script).with_file_name("vpnguard.py")).ok()?;
        let line = words.lines().find(|line| line.starts_with("VPN_ADAPTER"))?;
        Some(line.split(['"', '\'']).nth(1)?.to_string())
    };
    let tied = || {
        let words = std::fs::read_to_string(qbittorrent_settings()?).ok()?;
        let name = words
            .lines()
            .find_map(|line| line.strip_prefix(r"Session\InterfaceName="))?;
        Some(name.trim().to_string()).filter(|name| !name.is_empty())
    };
    guarded().or_else(tied)
}

fn qbittorrent_settings() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join(r"qBittorrent\qBittorrent.ini"))
}

/// no messages about downloads and none about new versions. it reads this only while starting, and writes over it while
/// it runs
fn keep_quiet(file: &Path) {
    let Ok(before) = std::fs::read_to_string(file) else {
        return;
    };
    let after = quiet(&before);
    let new = file.with_extension("ini.atlas");
    if after != before
        && let Err(why) = std::fs::write(&new, after).and_then(|()| std::fs::rename(&new, file))
    {
        crate::log::write(&format!("qbittorrent still sends messages: {why}"));
    }
}

fn quiet(settings: &str) -> String {
    let line_end = if settings.contains("\r\n") { "\r\n" } else { "\n" };
    let mut lines: Vec<String> = settings.lines().map(str::to_string).collect();
    for (section, key, value) in [
        ("[Preferences]", r"Advanced\updateCheck=", "false"),
        ("[GUI]", r"Notifications\Enabled=", "false"),
    ] {
        let start = lines.iter().position(|line| line == section).unwrap_or_else(|| {
            lines.extend([String::new(), section.to_string()]);
            lines.len() - 1
        });
        let end = lines[start + 1..]
            .iter()
            .position(|line| line.starts_with('['))
            .map(|n| start + 1 + n)
            .unwrap_or(lines.len());
        match lines[start..end].iter().position(|line| line.starts_with(key)) {
            Some(n) => lines[start + n] = format!("{key}{value}"),
            None => lines.insert(start + 1, format!("{key}{value}")),
        }
    }
    lines.join(line_end) + line_end
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qbittorrent_is_told_to_be_quiet() {
        let before = "[GUI]\r\nNotifications\\Enabled=true\r\nX=1\r\n\r\n[Preferences]\r\nA=2\r\n";
        let after = quiet(before);
        assert_eq!(
            after,
            "[GUI]\r\nNotifications\\Enabled=false\r\nX=1\r\n\r\n[Preferences]\r\n\
             Advanced\\updateCheck=false\r\nA=2\r\n"
        );
        assert_eq!(quiet(&after), after);
        assert_eq!(
            quiet("A=1\n"),
            "A=1\n\n[Preferences]\nAdvanced\\updateCheck=false\n\n[GUI]\nNotifications\\Enabled=false\n"
        );
    }

    #[test]
    fn finds_the_data_folder() {
        assert_eq!(data_folder(r"-nobrowser -data=D:\Apps\Data"), Some(r"D:\Apps\Data"));
        assert_eq!(data_folder(r#"-data="D:\My Apps\Data" -x"#), Some(r"D:\My Apps\Data"));
        assert_eq!(data_folder(r#""-data=D:\My Apps\Data" -x"#), Some(r"D:\My Apps\Data"));
        assert_eq!(data_folder("-nobrowser"), None);
    }

    /// changes this pc: the programs stop starting with windows, only look when asked, and are closed now.
    /// ATLAS_HOME is the folder with atlas's settings: cargo test real_rest -- --ignored
    #[test]
    #[ignore]
    fn real_rest() {
        let home = PathBuf::from(std::env::var("ATLAS_HOME").unwrap());
        let mut helpers = Helpers::find(&home, true);
        assert!(
            helpers.complete()
                && !helpers
                    .others
                    .iter()
                    .any(|(name, _)| WATCHING.contains(&ident(name).as_str()))
        );
        println!("{:?}", helpers.look_alone(false));
        println!("{:?}", helpers.only_when_needed(true));
        assert!(!helpers.downloading());
        helpers.stop();
        for part in &helpers.parts {
            println!("{} runs: {}", part.id, part.running());
        }
    }

    /// needs a pc with the download programs and a vpn login, and starts them for real: cargo test real_tunnel --
    /// --ignored
    #[test]
    #[ignore]
    fn real_tunnel() {
        let home = std::env::temp_dir().join("atlas-tunnel-test");
        std::fs::create_dir_all(&home).unwrap();
        let mut helpers = Helpers::find(&home, true);
        assert!(helpers.vpn.as_ref().is_some_and(Vpn::private));
        let since = Instant::now();
        let started = helpers.start().is_ok();
        println!("started: {started}, after {:.1} s", since.elapsed().as_secs_f32());
        let hold = std::env::var("ATLAS_HOLD")
            .ok()
            .and_then(|seconds| seconds.parse().ok())
            .unwrap_or(0);
        std::thread::sleep(Duration::from_secs(hold)); // time to look at it from outside
        helpers.stop();
        assert!(started && helpers.unprotected());
    }
}
