//! the programs that do the downloading: finds them on this pc, starts them when they are needed and closes them again.
//! only what atlas started is ever closed; a program that was already running belongs to the person
use crate::http::Server;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, ERROR_SERVICE_ALREADY_RUNNING, ERROR_SUCCESS, HANDLE};
use windows::Win32::NetworkManagement::IpHelper::{GAA_FLAG_INCLUDE_ALL_INTERFACES, GetAdaptersAddresses, IP_ADAPTER_ADDRESSES_LH};
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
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
    ("bazarr", 0, 1),
    ("unpackerr", 0, 1),
    ("cleanuparr", 0, 0),
];
/// without these nothing can be downloaded
const ESSENTIAL: [&str; 4] = ["qbittorrent", "prowlarr", "sonarr", "radarr"];
/// the installer's folder in the task scheduler, then the one older hand-made setups use
const FOLDERS: [&str; 2] = ["\\Media Stack", "\\Media Server"];
/// the slowest start worth waiting for, on an old pc with a hard drive
const SLOW_START: Duration = Duration::from_secs(120);

enum Runs {
    Task(IRegisteredTask),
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
    vpn: Option<Vpn>,
    memory: PathBuf,
}

/// programs that must not go online while the vpn is off
struct Vpn {
    adapter: String,
    guarded: Vec<String>,
}

fn ident(name: &str) -> String {
    name.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_lowercase()
}

impl Helpers {
    /// to be used on the thread that called this
    pub fn find(home: &Path) -> Self {
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        // tests have a folder of their own, so they can never touch the real programs
        let test = if cfg!(debug_assertions) { std::env::var("ATLAS_TASK_FOLDER").ok() } else { None };
        let folders: Vec<String> = match &test {
            Some(folder) => vec![folder.clone()],
            None => FOLDERS.iter().map(|folder| folder.to_string()).collect(),
        };
        let mut parts = Vec::new();
        let mut vpn = None;
        for folder in folders {
            for (name, arguments, task) in tasks(&folder).unwrap_or_default() {
                let Some((id, port, closes)) = PARTS.into_iter().find(|part| part.0 == ident(&name)) else { continue };
                if id == "mediasorterwatcher" {
                    vpn = Vpn::of(&arguments);
                }
                parts.push(Part { id, runs: Runs::Task(task), server: address(id, port, &arguments), closes, ours: false });
            }
            if !parts.is_empty() {
                break; // one setup per pc: a leftover folder from an older one is ignored
            }
        }
        if test.is_none() {
            for (id, port, closes) in PARTS {
                if ESSENTIAL.contains(&id) && !parts.iter().any(|part| part.id == id) && service_state(id).is_some() {
                    parts.push(Part { id, runs: Runs::Service(id.into()), server: address(id, port, ""), closes, ours: false });
                }
            }
        }
        parts.sort_by_key(|part| PARTS.iter().position(|known| known.0 == part.id));
        let mut helpers = Self { parts, vpn, memory: home.join("started.json") };
        helpers.remember_ours();
        helpers
    }

    /// what can't be done without a program that isn't there
    pub fn complete(&self) -> bool {
        ESSENTIAL.iter().all(|id| self.parts.iter().any(|part| part.id == *id))
    }

    pub fn server(&self, id: &str) -> Option<&Server> {
        self.parts.iter().find(|part| part.id == id).map(|part| &part.server)
    }

    pub fn any_ours(&self) -> bool {
        self.parts.iter().any(|part| part.ours)
    }

    /// everything needed for downloading is on and answers. the error is a sentence for the person
    pub fn start(&mut self) -> Result<(), String> {
        if !self.complete() {
            return Err("The download programs aren't set up on this PC yet.".into());
        }
        // a search through a guarded program would leave from the home connection
        if self.vpn.as_ref().is_some_and(|vpn| !vpn.up()) {
            return Err("Turn on your VPN first, then try again.".into());
        }
        let mut failed = None;
        for part in self.parts.iter_mut().filter(|part| !part.running()) {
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
            return Err(why);
        }
        let since = Instant::now();
        while let Some(late) = self.parts.iter().find(|part| ESSENTIAL.contains(&part.id) && !part.answers()) {
            if since.elapsed() > SLOW_START {
                return Err(format!("{} is taking very long to start.", late.id));
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        Ok(())
    }

    /// closes what atlas started, and nothing else
    pub fn stop(&mut self) {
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
        self.save_ours();
    }

    /// after a crash atlas still knows what it started, unless windows started everything anew since
    fn remember_ours(&mut self) {
        let kept: Value = std::fs::read(&self.memory).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
        if (kept["boot"].as_f64().unwrap_or(0.0) - boot()).abs() > 60.0 {
            return;
        }
        for part in &mut self.parts {
            part.ours = kept["ours"].as_array().into_iter().flatten().any(|id| id == part.id) && part.running();
        }
    }

    fn save_ours(&self) {
        let ours: Vec<&str> = self.parts.iter().filter(|part| part.ours).map(|part| part.id).collect();
        let _ = std::fs::write(&self.memory, json!({"boot": boot(), "ours": ours}).to_string());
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
            Runs::Task(task) => unsafe { task.State() }.is_ok_and(|state| state == TASK_STATE_RUNNING),
            Runs::Service(name) => service_state(name).is_some_and(|state| state != SERVICE_STOPPED),
        };
        // the person may also have opened it by hand
        known || self.listens()
    }

    /// a closed port on this pc takes windows two seconds to refuse, and there are many to try
    fn listens(&self) -> bool {
        let port = self.server.address.rsplit(':').next().and_then(|rest| rest.split('/').next()?.parse::<u16>().ok());
        port.is_some_and(|port| TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_millis(250)).is_ok())
    }

    fn answers(&self) -> bool {
        let path = if self.id == "qbittorrent" { "/api/v2/app/version" } else { "/ping" };
        self.server.get(path).is_ok()
    }

    fn start(&self) -> Result<(), String> {
        match &self.runs {
            Runs::Task(task) => unsafe { task.Run(&VARIANT::default()) }.map(|_| ()).map_err(|e| e.message()),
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
                return service(name, SERVICE_STOP, |handle| unsafe { ControlService(handle, SERVICE_CONTROL_STOP, &mut SERVICE_STATUS::default()) });
            }
            Runs::Task(task) => task,
        };
        let processes = started_by(task);
        let asked = match self.id {
            "qbittorrent" => self.server.call("POST", "/api/v2/app/shutdown", None).is_ok(),
            "sonarr" | "radarr" => self.server.call("POST", "/api/v3/system/shutdown", None).is_ok(),
            "prowlarr" => self.server.call("POST", "/api/v1/system/shutdown", None).is_ok(),
            _ => false,
        };
        let patience = if !asked { 0 } else if self.id == "qbittorrent" { 60_000 } else { 20_000 };
        for process in &processes {
            process.end(patience);
        }
        let _ = unsafe { task.Stop(0) };
        Ok(())
    }
}

// ------------------------------------------------------------------ tasks
/// (name, arguments, task) of everything in one folder of the task scheduler
fn tasks(folder: &str) -> windows::core::Result<Vec<(String, String, IRegisteredTask)>> {
    let mut found = Vec::new();
    unsafe {
        let service: ITaskService = CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER)?;
        let none = VARIANT::default();
        service.Connect(&none, &none, &none, &none)?;
        let list = service.GetFolder(&BSTR::from(folder))?.GetTasks(TASK_ENUM_HIDDEN.0)?;
        for n in 1..=list.Count()? {
            let task = list.get_Item(&VARIANT::from(n))?;
            let action = task.Definition()?.Actions()?.get_Item(1)?;
            let mut arguments = BSTR::new();
            if let Ok(program) = action.cast::<IExecAction>() {
                program.Arguments(&mut arguments)?;
            }
            found.push((task.Name()?.to_string(), arguments.to_string(), task));
        }
    }
    Ok(found)
}

/// a process that can't be mistaken for a later one with the same number, because it is held open
struct Process(HANDLE);

impl Process {
    fn open(id: u32) -> Option<Self> {
        unsafe { OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, false, id) }.ok().map(Self)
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

/// the task's own process and everything that one started, parents first
fn started_by(task: &IRegisteredTask) -> Vec<Process> {
    let mut ids = Vec::new();
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    unsafe {
        if let Ok(running) = task.GetInstances(0) {
            for n in 1..=running.Count().unwrap_or(0) {
                ids.extend(running.get_Item(&VARIANT::from(n)).and_then(|one| one.EnginePID()).ok().filter(|id| *id != 0));
            }
        }
        if let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) {
            let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
            let mut more = Process32FirstW(snapshot, &mut entry).is_ok();
            while more {
                children.entry(entry.th32ParentProcessID).or_default().push(entry.th32ProcessID);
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
    service(name, SERVICE_QUERY_STATUS, |handle| unsafe { QueryServiceStatus(handle, &mut status) }).ok()?;
    Some(status.dwCurrentState)
}

// ------------------------------------------------------------------ where they answer
/// address and key, for the ones that have an address. sonarr, radarr and prowlarr keep both in a file of their own
fn address(id: &str, port: u16, arguments: &str) -> Server {
    if port == 0 {
        return Server::default();
    }
    let usual = Server { address: format!("http://127.0.0.1:{port}"), ..Server::default() };
    let shared = PathBuf::from(std::env::var_os("ProgramData").unwrap_or_default()).join(id);
    let folders = data_folder(arguments).map(PathBuf::from).into_iter().chain([shared]);
    let text = folders.filter_map(|folder| std::fs::read_to_string(folder.join("config.xml")).ok()).next();
    let Some(text) = text else { return usual };
    let value = |tag: &str| {
        let start = text.find(&format!("<{tag}>"))? + tag.len() + 2;
        Some(text[start..start + text[start..].find('<')?].trim().to_string())
    };
    let base = value("UrlBase").unwrap_or_default();
    let base = base.trim_matches('/');
    Server {
        address: format!("http://127.0.0.1:{}{}{base}", value("Port").unwrap_or(port.to_string()), if base.is_empty() { "" } else { "/" }),
        key: value("ApiKey").unwrap_or_default(),
        ..Server::default()
    }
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

impl Vpn {
    /// mediasorter guards the vpn, and its own files say for whom
    fn of(arguments: &str) -> Option<Self> {
        let script = arguments.split('"').find(|part| part.to_lowercase().ends_with("mediasorter.py"))?;
        let home = Path::new(script).parent()?;
        let config: Value = serde_json::from_str(std::fs::read_to_string(home.join("config.json")).ok()?.trim_start_matches('\u{feff}')).ok()?;
        let guarded: Vec<String> = config["vpn_apps"].as_array()?.iter().filter_map(|app| app["task"].as_str().map(ident)).collect();
        let guard = std::fs::read_to_string(home.join("vpnguard.py")).ok()?;
        let line = guard.lines().find(|line| line.starts_with("VPN_ADAPTER"))?;
        let adapter = line.split(['"', '\'']).nth(1)?.to_string();
        (!guarded.is_empty()).then_some(Self { adapter, guarded })
    }

    fn up(&self) -> bool {
        debug_assert!(!self.guarded.is_empty());
        adapter_up(&self.adapter)
    }
}

fn adapter_up(name: &str) -> bool {
    let mut size = 32 * 1024u32;
    loop {
        // the list has pointers in it, so it needs their alignment
        let mut list = vec![0u64; size as usize / 8 + 1];
        let first = list.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH;
        let before = size;
        let answer = unsafe { GetAdaptersAddresses(0, GAA_FLAG_INCLUDE_ALL_INTERFACES, None, Some(first), &mut size) };
        if answer != ERROR_SUCCESS.0 {
            if size > before {
                continue; // it said how much room it needs
            }
            return false;
        }
        let mut at = first;
        while let Some(adapter) = unsafe { at.as_ref() } {
            if unsafe { adapter.FriendlyName.to_string() }.is_ok_and(|known| known == name) {
                return adapter.OperStatus == IfOperStatusUp;
            }
            at = adapter.Next;
        }
        return false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_data_folder() {
        assert_eq!(data_folder(r"-nobrowser -data=D:\Apps\Data"), Some(r"D:\Apps\Data"));
        assert_eq!(data_folder(r#"-data="D:\My Apps\Data" -x"#), Some(r"D:\My Apps\Data"));
        assert_eq!(data_folder(r#""-data=D:\My Apps\Data" -x"#), Some(r"D:\My Apps\Data"));
        assert_eq!(data_folder("-nobrowser"), None);
    }

    #[test]
    fn an_adapter_that_is_not_there_is_not_up() {
        assert!(!adapter_up("no such adapter"));
    }
}
