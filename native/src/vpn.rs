//! the person's vpn: finds which one they have, connects it before anything is downloaded and disconnects it
//! afterwards. one that atlas can't switch is waited for instead. a connection the person made themselves is never
//! ended
use serde_json::Value;
use std::net::Ipv4Addr;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::NetworkManagement::IpHelper::{
    GAA_FLAG_INCLUDE_ALL_INTERFACES, GetAdaptersAddresses, IP_ADAPTER_ADDRESSES_LH,
};
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

/// how long a vpn may take to connect
const PATIENCE: Duration = Duration::from_secs(45);
/// a new connection needs a moment before programs find their way through it
const SETTLE: Duration = Duration::from_secs(3);

/// atlas's own tunnel: its adapter and the task that opens it. only what is tied to that adapter goes through it, the
/// rest of the pc keeps its own connection and its own lookups, which the vpn companies' programs don't manage
pub const PRIVATE: &str = "Atlas VPN";
/// stands for the vpn of somebody who has none yet. going without one is something to decide, not something that
/// happens
pub const NONE: &str = "a VPN";
const PRIVATE_TASK: &str = r"\Media Server\Atlas VPN";
/// closes a wireguard tunnel, which is a service and doesn't end with the task that opened it
const PRIVATE_OFF: &str = r"\Media Server\Atlas VPN off";
/// below the program files folder: whose tunnel it is and which kind, written once it has worked
const PRIVATE_READY: &str = r"Atlas VPN\ready.txt";
/// how the very first ones were set up, only with nordvpn
const PRIVATE_FIRST: &str = r"OpenVPN\atlas\login.txt";

/// the window is closing, so nothing is waited for any more
pub static LEAVING: AtomicBool = AtomicBool::new(false);
/// the person wants their own vpn on for everything on this pc, instead of atlas's own tunnel for downloads
pub static WHOLE: AtomicBool = AtomicBool::new(false);

struct Known {
    name: &'static str,
    /// below the program files folder
    program: &'static str,
    connect: &'static [&'static [&'static str]],
    disconnect: &'static [&'static str],
    /// a part of its network adapter's name or description, in small letters
    adapter: &'static str,
}

/// the ones with commands of their own
const KNOWN: [Known; 5] = [
    Known {
        name: "NordVPN",
        program: r"NordVPN\NordVPN.exe",
        connect: &[&["-c"]],
        disconnect: &["-d"],
        adapter: "nord",
    },
    Known {
        name: "Mullvad",
        program: r"Mullvad VPN\resources\mullvad.exe",
        connect: &[&["connect"]],
        disconnect: &["disconnect"],
        adapter: "mullvad",
    },
    Known {
        name: "Private Internet Access",
        program: r"Private Internet Access\piactl.exe",
        connect: &[&["background", "enable"], &["connect"]], // without the first it only works while its window is open
        disconnect: &["disconnect"],
        adapter: "pia",
    },
    Known {
        name: "ExpressVPN",
        program: r"ExpressVPN\services\ExpressVPN.CLI.exe",
        connect: &[&["connect"]],
        disconnect: &["disconnect"],
        adapter: "expressvpn",
    },
    Known {
        name: "Windscribe",
        program: r"Windscribe\windscribe-cli.exe",
        connect: &[&["connect"]],
        disconnect: &["disconnect"],
        adapter: "windscribe",
    },
];
/// others, known only by the adapter they bring along. the person switches these
const OTHERS: [(&str, &str); 7] = [
    ("Proton VPN", "proton"),
    ("Surfshark", "surfshark"),
    ("CyberGhost", "cyberghost"),
    ("IVPN", "ivpn"),
    ("your VPN", "wireguard"),
    ("your VPN", "openvpn"),
    ("your VPN", "tap-windows"),
];

pub struct Vpn {
    pub name: String,
    program: Option<PathBuf>,
    connect: Vec<Vec<String>>,
    disconnect: Vec<String>,
    adapter: String,
    /// tests have a file instead of an adapter
    test: Option<PathBuf>,
    pub ours: bool,
    /// it is there for the whole pc, so atlas may turn it on but never off
    stays: bool,
    /// this setup is built around it, so going without isn't offered
    pub tied: bool,
}

struct Adapter {
    name: String,
    /// name and description in small letters
    words: String,
    up: bool,
    address: Option<Ipv4Addr>,
}

impl Vpn {
    /// `tied`: the adapter this setup's own guard or qbittorrent insists on. somebody without any gets one that never
    /// connects, so they are asked first
    pub fn find(tied: Option<&str>, testing: bool) -> Option<Self> {
        if testing {
            return Self::for_test(); // a test never switches the real one
        }
        let whole = WHOLE.load(Ordering::Relaxed);
        let tied = tied.filter(|tied| !whole || *tied != PRIVATE);
        let adapters: Vec<Adapter> = adapters()
            .into_iter()
            .filter(|one| !whole || one.name != PRIVATE)
            .collect();
        let tied_words = tied.map(|tied| {
            adapters
                .iter()
                .find(|one| one.name == tied)
                .map(|one| one.words.clone())
                .unwrap_or(tied.to_lowercase())
        });
        let roots: Vec<PathBuf> = ["ProgramFiles", "ProgramFiles(x86)"]
            .iter()
            .filter_map(std::env::var_os)
            .map(PathBuf::from)
            .collect();
        // the person's own choice of another vpn comes first, as long as it isn't one of those this replaces
        let own = |tied: &str| tied != PRIVATE && !tied.eq_ignore_ascii_case("NordLynx");
        if let Some((_, wireguard)) = private_tunnel().filter(|_| !whole && !tied.is_some_and(own)) {
            let task = |verb: &str, name: &str| [verb, "/TN", name].map(str::to_string).to_vec();
            return Some(Self {
                name: PRIVATE.into(),
                program: Some(PathBuf::from(std::env::var_os("SystemRoot")?).join(r"System32\schtasks.exe")),
                connect: vec![task("/Run", PRIVATE_TASK)],
                disconnect: if wireguard {
                    task("/Run", PRIVATE_OFF)
                } else {
                    task("/End", PRIVATE_TASK)
                },
                adapter: PRIVATE.to_lowercase(),
                test: None,
                ours: false,
                stays: false,
                tied: true,
            });
        }
        let installed = KNOWN.iter().filter_map(|known| {
            Some((
                known,
                roots
                    .iter()
                    .map(|root| root.join(known.program))
                    .find(|path| path.is_file())?,
            ))
        });
        for (known, program) in installed {
            // with two of them installed, the one this setup is tied to counts
            if tied_words.as_ref().is_none_or(|words| words.contains(known.adapter)) {
                let owned = |words: &[&str]| words.iter().map(|word| word.to_string()).collect::<Vec<_>>();
                return Some(Self {
                    name: known.name.into(),
                    program: Some(program),
                    connect: known.connect.iter().map(|words| owned(words)).collect(),
                    disconnect: owned(known.disconnect),
                    adapter: known.adapter.into(),
                    test: None,
                    ours: false,
                    stays: whole,
                    tied: tied.is_some(),
                });
            }
        }
        let by_hand = |name: &str, adapter: String| Self {
            name: name.into(),
            program: None,
            connect: Vec::new(),
            disconnect: Vec::new(),
            adapter,
            test: None,
            ours: false,
            stays: whole,
            tied: tied.is_some(),
        };
        if let Some(words) = tied_words {
            let name = OTHERS
                .iter()
                .find(|(_, part)| words.contains(part))
                .map(|(name, _)| *name)
                .unwrap_or("your VPN");
            return Some(by_hand(name, tied?.to_lowercase()));
        }
        OTHERS
            .iter()
            .find(|(_, part)| adapters.iter().any(|one| one.words.contains(part)))
            .map(|(name, part)| by_hand(name, part.to_string()))
            .or_else(|| Some(by_hand(if whole { "your VPN" } else { NONE }, "no vpn is here".into())))
    }

    /// the vpn on this pc that isn't atlas's own, and whether atlas can turn it on
    pub fn own_program() -> Option<(String, bool)> {
        let roots: Vec<PathBuf> = ["ProgramFiles", "ProgramFiles(x86)"]
            .iter()
            .filter_map(std::env::var_os)
            .map(PathBuf::from)
            .collect();
        if let Some(known) = KNOWN
            .iter()
            .find(|known| roots.iter().any(|root| root.join(known.program).is_file()))
        {
            return Some((known.name.into(), true));
        }
        let adapters = adapters();
        OTHERS
            .iter()
            .find(|(_, part)| {
                adapters
                    .iter()
                    .any(|one| one.name != PRIVATE && one.words.contains(part))
            })
            .map(|(name, _)| (name.to_string(), false))
    }

    /// atlas's own tunnel may look like the person's vpn, because it is made with the same programs
    fn is(&self, one: &Adapter) -> bool {
        one.up && one.words.contains(&self.adapter) && (self.private() || one.name != PRIVATE)
    }

    /// {"program", "connect": [], "disconnect": [], "file": there while connected}
    fn for_test() -> Option<Self> {
        let told: Value = serde_json::from_str(&std::env::var("ATLAS_VPN").ok()?).ok()?;
        let words = |key: &str| {
            told[key]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|word| word.as_str().map(str::to_string))
                .collect::<Vec<_>>()
        };
        Some(Self {
            name: "Test VPN".into(),
            program: told["program"].as_str().map(PathBuf::from),
            connect: vec![words("connect")],
            disconnect: words("disconnect"),
            adapter: String::new(),
            test: told["file"].as_str().map(PathBuf::from),
            ours: false,
            stays: WHOLE.load(Ordering::Relaxed),
            tied: false,
        })
    }

    /// atlas can switch it, instead of only waiting for it
    pub fn switches(&self) -> bool {
        self.program.is_some()
    }

    pub fn up(&self) -> bool {
        match &self.test {
            Some(file) => file.exists(),
            None => adapters().iter().any(|one| self.is(one)),
        }
    }

    /// the adapter's name while it is connected
    pub fn adapter(&self) -> Option<String> {
        adapters()
            .into_iter()
            .find(|one| self.is(one))
            .map(|one| one.name)
            .filter(|_| self.test.is_none())
    }

    /// atlas's own tunnel, which nothing uses unless it is told to
    pub fn private(&self) -> bool {
        self.name == PRIVATE
    }

    /// true once it is really connected
    pub fn connect(&mut self) -> bool {
        if self.up() {
            return true;
        }
        let Some(program) = self.program.clone() else {
            return false;
        };
        self.ours = !self.stays; // from here on it is ours to end, also when connecting takes longer than atlas waits
        for words in &self.connect {
            run(&program, words);
        }
        let since = Instant::now();
        while !self.up() {
            if LEAVING.load(Ordering::Relaxed) {
                return false;
            }
            if since.elapsed() > PATIENCE {
                crate::log::write(&format!("{} did not connect", self.name));
                return false;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        std::thread::sleep(SETTLE);
        self.up()
    }

    pub fn disconnect(&mut self) {
        if let Some(program) = self.program.clone().filter(|_| self.ours) {
            run(&program, &self.disconnect);
        }
        self.ours = false;
    }
}

/// whose service atlas's own tunnel uses, and whether it is wireguard. None: it isn't set up
pub fn private_tunnel() -> Option<(String, bool)> {
    let programs = PathBuf::from(std::env::var_os("ProgramFiles")?);
    if let Ok(words) = std::fs::read_to_string(programs.join(PRIVATE_READY)) {
        let mut lines = words.lines();
        return Some((lines.next()?.trim().to_string(), lines.next()?.trim() == "wireguard"));
    }
    programs
        .join(PRIVATE_FIRST)
        .is_file()
        .then(|| ("NordVPN".into(), false))
}

/// where connections through atlas's own tunnel start, while it is open
pub fn private_address() -> Option<Ipv4Addr> {
    adapters()
        .into_iter()
        .find(|one| one.up && one.name == PRIVATE)?
        .address
}

/// some of these programs answer and end, others stay open as the vpn's own window, so nothing waits for them long
fn run(program: &Path, words: &[String]) {
    let started = Command::new(program)
        .args(words)
        .current_dir(program.parent().unwrap_or(Path::new(".")))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW.0)
        .spawn();
    match started {
        Ok(mut child) => {
            let since = Instant::now();
            while since.elapsed() < Duration::from_secs(10) && matches!(child.try_wait(), Ok(None)) {
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        Err(why) => crate::log::write(&format!("{} did not run: {why}", program.display())),
    }
}

fn adapters() -> Vec<Adapter> {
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
            return Vec::new();
        }
        let mut found = Vec::new();
        let mut at = first;
        while let Some(adapter) = unsafe { at.as_ref() } {
            let (name, about) = unsafe {
                (
                    adapter.FriendlyName.to_string().unwrap_or_default(),
                    adapter.Description.to_string().unwrap_or_default(),
                )
            };
            // without an address of its own nothing can go through it yet
            let mut address = adapter.FirstUnicastAddress;
            let mut own = None;
            while let Some(one) = unsafe { address.as_ref() } {
                if let Some(socket) =
                    unsafe { one.Address.lpSockaddr.as_ref() }.filter(|socket| socket.sa_family == AF_INET)
                {
                    let socket = unsafe { &*(socket as *const _ as *const SOCKADDR_IN) };
                    own = own.or(Some(Ipv4Addr::from(
                        unsafe { socket.sin_addr.S_un.S_addr }.to_ne_bytes(),
                    )));
                }
                address = one.Next;
            }
            found.push(Adapter {
                words: format!("{name} {about}").to_lowercase(),
                name,
                up: adapter.OperStatus == IfOperStatusUp && own.is_some(),
                address: own,
            });
            at = adapter.Next;
        }
        return found;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sees_the_adapters_of_this_pc() {
        // every pc has at least the one that talks to itself
        assert!(adapters().iter().any(|one| one.up));
    }

    #[test]
    fn atlas_s_own_tunnel_is_never_taken_for_the_person_s() {
        let one = |name: &str| Adapter {
            name: name.into(),
            words: format!("{name} openvpn data channel offload").to_lowercase(),
            up: true,
            address: None,
        };
        let vpn = |name: &str| Vpn {
            name: name.into(),
            program: None,
            connect: Vec::new(),
            disconnect: Vec::new(),
            adapter: "openvpn".into(),
            test: None,
            ours: false,
            stays: true,
            tied: false,
        };
        assert!(
            vpn("your VPN").is(&one("Office")) && !vpn("your VPN").is(&one(PRIVATE)) && vpn(PRIVATE).is(&one(PRIVATE))
        );
    }

    #[test]
    fn one_that_cannot_be_switched_is_only_waited_for() {
        let mut vpn = Vpn {
            name: "x".into(),
            program: None,
            connect: Vec::new(),
            disconnect: Vec::new(),
            adapter: "no such adapter".into(),
            test: None,
            ours: false,
            stays: false,
            tied: false,
        };
        assert!(!vpn.switches() && !vpn.connect() && !vpn.ours);
    }
}
