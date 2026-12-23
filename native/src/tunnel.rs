//! setting up atlas's own vpn tunnel from inside atlas: which vpns there are, where each hands out its connection file,
//! and the one step that needs an administrator. nothing but downloads and searches ever goes through that tunnel
use crate::app::{Note, Post};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

/// part of the program itself, so what runs as administrator is what this version came with
const SETUP: &str = include_str!("../package/tunnel/setup.ps1");

pub struct Provider {
    pub name: &'static str,
    /// what to know before choosing it
    pub about: &'static str,
    /// where its connection file is. empty: none is needed, or it can come from anywhere
    pub page: &'static str,
}

/// free plans are only named where they matter: hardly any of them lets a download through
pub const PROVIDERS: [Provider; 9] = [
    Provider {
        name: "NordVPN",
        about: "No file needed, only the service credentials from your Nord Account.",
        page: "",
    },
    Provider {
        name: "Proton VPN",
        about: "Choose WireGuard and a P2P server. The free plan blocks downloads like these.",
        page: "https://account.protonvpn.com/downloads",
    },
    Provider {
        name: "Mullvad",
        about: "Paid by the month, without giving a name or an email.",
        page: "https://mullvad.net/en/account/wireguard-config",
    },
    Provider {
        name: "Surfshark",
        about: "Choose WireGuard or OpenVPN under manual setup.",
        page: "https://my.surfshark.com/vpn/manual-setup/main",
    },
    Provider {
        name: "Private Internet Access",
        about: "Get an OpenVPN file from its generator.",
        page: "https://www.privateinternetaccess.com/account/ovpn-config-generator",
    },
    Provider {
        name: "Windscribe",
        about: "Files need a paid plan.",
        page: "https://windscribe.com/getconfig/wireguard",
    },
    Provider {
        name: "AirVPN",
        about: "Get a WireGuard file for Windows from its generator.",
        page: "https://airvpn.org/generator/",
    },
    Provider {
        name: "IVPN",
        about: "Get a WireGuard file from your account.",
        page: "https://www.ivpn.net/account/wireguard-config",
    },
    Provider {
        name: "Another VPN",
        about: "Any WireGuard (.conf) or OpenVPN (.ovpn) file works.",
        page: "",
    },
];

/// whose tunnel is set up now
pub fn private_name() -> Option<String> {
    crate::vpn::private_tunnel().map(|(name, _)| name)
}

/// runs until the tunnel has worked once or the person gave up, then says how it went. None as the sentence: it works
pub fn set_up(provider: usize, file: Option<PathBuf>, post: Post) {
    std::thread::spawn(move || {
        let words = run(provider, file).unwrap_or_else(|why| {
            crate::log::write(&format!("vpn setup: {why}"));
            Some("Nothing was changed. Windows has to allow this once.".into())
        });
        post.send(Note::Tunnel(words));
    });
}

fn run(provider: usize, file: Option<PathBuf>) -> Result<Option<String>, String> {
    let failed = |why: std::io::Error| why.to_string();
    let work = std::env::temp_dir().join(format!("atlas-vpn-{}", std::process::id()));
    std::fs::create_dir_all(&work).map_err(failed)?;
    let script = work.join("setup.ps1");
    std::fs::write(&script, SETUP).map_err(failed)?;
    let result = work.join("result.txt");
    let _ = std::fs::remove_file(&result);
    let quoted = |text: &str| format!("\"{}\"", text.replace('"', ""));
    let mut words = format!(
        "-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File {} -Work {} -Name {} -User $me",
        quoted(&script.to_string_lossy()),
        quoted(&work.to_string_lossy()),
        quoted(PROVIDERS[provider].name)
    );
    match &file {
        Some(file) => words += &format!(" -File {}", quoted(&file.to_string_lossy())),
        None => words += " -Nord",
    }
    // powershell itself asks windows for the administrator, which nothing else here ever needs
    let ask = format!(
        "$me = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value; Start-Process powershell.exe -Verb RunAs \
            -WindowStyle Hidden -Wait -ArgumentList ('{}'.Replace('$me', $me))",
        words.replace('\'', "''")
    );
    let asked = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &ask])
        .creation_flags(CREATE_NO_WINDOW.0)
        .status()
        .map_err(failed)?;
    let said = std::fs::read_to_string(&result);
    if let Ok(details) = std::fs::read_to_string(work.join("details.txt")) {
        crate::log::write(&format!(
            "vpn setup: {}",
            details
                .trim_start_matches('\u{feff}')
                .lines()
                .next()
                .unwrap_or_default()
        ));
    }
    let _ = std::fs::remove_dir_all(&work);
    if !asked.success() {
        return Err("windows did not start it".into());
    }
    let said = said.map_err(failed)?.trim_start_matches('\u{feff}').trim().to_string();
    Ok((said != "ok").then_some(said))
}
