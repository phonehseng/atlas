//! "only when needed": the download programs stop starting with windows, because atlas starts them itself.
//! only their triggers are switched off, so the tasks stay as they are, and every one that was changed is remembered to
//! switch it back on. radarr and the others can also be windows services, which only an administrator may change; for
//! those atlas starts itself once more behind windows' own question
use crate::helpers::ident;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HLOCAL, LocalFree, VARIANT_FALSE, VARIANT_TRUE};
use windows::Win32::Security::Authorization::*;
use windows::Win32::Security::{
    DACL_SECURITY_INFORMATION, GetTokenInformation, PSECURITY_DESCRIPTOR, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows::Win32::System::Services::*;
use windows::Win32::System::TaskScheduler::*;
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken, WaitForSingleObject};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
use windows::core::{BSTR, HSTRING, PCWSTR, PWSTR, w};

/// these run on a clock and would start everything again behind atlas's back, or need programs that are usually off.
/// the nightly backup only copies files, so it keeps its time
const CLOCKS: [&str; 2] = ["healthcheck", "recyclarr"];
/// the first word on the command line of the one that runs as administrator
pub const AS_ADMIN: &str = "--services";
/// see how it is, start it and stop it, and nothing else
const RIGHTS: &str = "LCRPWP";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    /// None until somebody looked
    pub on: Option<bool>,
    /// what starts with windows now, or did before
    pub names: Vec<String>,
    /// sonarr and radarr look for new episodes and films by themselves while they run
    pub looks: bool,
    /// a sentence when something could not be changed
    pub words: String,
}

/// what was switched off, by task: the numbers of its triggers. and the services
pub struct Memory {
    file: PathBuf,
    kept: Value,
}

impl Memory {
    pub fn read(home: &Path) -> Self {
        let file = home.join("autostart.json");
        let kept = std::fs::read(&file)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_else(|| json!({"tasks": {}, "services": []}));
        Self { file, kept }
    }

    pub fn on(&self) -> bool {
        !self.names().is_empty()
    }

    pub fn has(&self, name: &str) -> bool {
        self.kept["tasks"].get(name).is_some()
    }

    pub fn names(&self) -> Vec<String> {
        let tasks = self.kept["tasks"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(name, _)| name.clone());
        tasks.chain(self.services()).collect()
    }

    pub fn services(&self) -> Vec<String> {
        self.kept["services"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|name| name.as_str().map(str::to_string))
            .collect()
    }

    pub fn keep_services(&mut self, names: &[String]) {
        self.kept["services"] = names.into();
        self.write();
    }

    /// new episodes and films are only looked for when the person asks
    pub fn asks_only(&self) -> bool {
        self.kept["asks_only"] == true
    }

    pub fn ask_only(&mut self, on: bool) {
        self.kept["asks_only"] = on.into();
        self.write();
    }

    /// how many minutes this program waited between two looks before it was told not to
    pub fn pace(&self, id: &str) -> Option<i64> {
        self.kept["pace"][id].as_i64()
    }

    pub fn keep_pace(&mut self, id: &str, minutes: Option<i64>) {
        self.kept["pace"][id] = minutes.into();
        self.write();
    }

    fn write(&self) {
        let _ = std::fs::write(&self.file, self.kept.to_string());
    }
}

/// true when windows starts it by itself
pub fn starts_itself(name: &str, task: &IRegisteredTask) -> bool {
    !triggers(name, task).unwrap_or_default().is_empty()
}

/// the numbers of the triggers that are on and start it with windows, or on a clock that would get in the way
fn triggers(name: &str, task: &IRegisteredTask) -> windows::core::Result<Vec<i32>> {
    let clock = CLOCKS.iter().any(|clock| ident(name).starts_with(clock));
    let mut found = Vec::new();
    unsafe {
        let list = task.Definition()?.Triggers()?;
        let mut count = 0;
        list.Count(&mut count)?;
        for n in 1..=count {
            let trigger = list.get_Item(n)?;
            let (mut kind, mut enabled) = (TASK_TRIGGER_TYPE2::default(), VARIANT_FALSE);
            trigger.Type(&mut kind)?;
            trigger.Enabled(&mut enabled)?;
            if enabled.as_bool() && (clock || kind == TASK_TRIGGER_LOGON || kind == TASK_TRIGGER_BOOT) {
                found.push(n);
            }
        }
    }
    Ok(found)
}

/// remembered before it is changed, so a crash in between can still be undone
pub fn switch_off(
    memory: &mut Memory,
    folder: &ITaskFolder,
    name: &str,
    task: &IRegisteredTask,
) -> windows::core::Result<()> {
    let numbers = triggers(name, task)?;
    if numbers.is_empty() {
        return Ok(());
    }
    if !memory.has(name) {
        memory.kept["tasks"][name] = json!(numbers);
        memory.write();
    }
    set(folder, name, task, &numbers, false)
}

pub fn switch_on(
    memory: &mut Memory,
    folder: &ITaskFolder,
    name: &str,
    task: &IRegisteredTask,
) -> windows::core::Result<()> {
    let numbers: Vec<i32> = memory.kept["tasks"][name]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|n| Some(n.as_i64()? as i32))
        .collect();
    set(folder, name, task, &numbers, true)?;
    if let Some(tasks) = memory.kept["tasks"].as_object_mut() {
        tasks.remove(name);
    }
    memory.write();
    Ok(())
}

fn set(
    folder: &ITaskFolder,
    name: &str,
    task: &IRegisteredTask,
    numbers: &[i32],
    on: bool,
) -> windows::core::Result<()> {
    unsafe {
        let definition = task.Definition()?;
        let list = definition.Triggers()?;
        for n in numbers {
            list.get_Item(*n)?
                .SetEnabled(if on { VARIANT_TRUE } else { VARIANT_FALSE })?;
        }
        let mut way = TASK_LOGON_TYPE::default();
        definition.Principal()?.LogonType(&mut way)?;
        let none = VARIANT::default();
        folder.RegisterTaskDefinition(&BSTR::from(name), &definition, TASK_UPDATE.0, &none, &none, way, &none)?;
    }
    Ok(())
}

// ------------------------------------------------------------------ services
/// asks windows' own question, then changes the services. false when the person said no
pub fn change_services(names: &[String], rest: bool) -> bool {
    let Some(person) = person() else { return false };
    let Ok(program) = std::env::current_exe() else {
        return false;
    };
    let words = HSTRING::from(format!(
        "{AS_ADMIN} {} {person} {}",
        if rest { "rest" } else { "back" },
        names.join(" ")
    ));
    let program = HSTRING::from(program.as_path());
    let mut start = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(program.as_ptr()),
        lpParameters: PCWSTR(words.as_ptr()),
        ..Default::default()
    };
    unsafe {
        if ShellExecuteExW(&mut start).is_err() || start.hProcess.is_invalid() {
            return false;
        }
        WaitForSingleObject(start.hProcess, 30_000);
        let _ = CloseHandle(start.hProcess);
    }
    // what counts is how it is now, not what the other one says
    names.iter().all(|name| is_ours(name) == rest)
}

/// this account may start and stop it
pub fn is_ours(name: &str) -> bool {
    open(name, SERVICE_START | SERVICE_STOP, |_| Ok(())).is_ok()
}

/// the part that runs as administrator: `rest|back <account> <service>...`
pub fn as_admin(words: &[String], known: &[&str]) {
    let [way, person, names @ ..] = words else { return };
    let rest = way == "rest";
    // both come from a command line, so only what atlas itself would have written is taken
    if !person.starts_with("S-1-")
        || !person[4..]
            .bytes()
            .all(|letter| letter.is_ascii_digit() || letter == b'-')
    {
        return;
    }
    for name in names.iter().filter(|name| known.contains(&name.as_str())) {
        let start = if rest { SERVICE_DEMAND_START } else { SERVICE_AUTO_START };
        let _ = open(
            name,
            SERVICE_CHANGE_CONFIG | READ_CONTROL | WRITE_DAC,
            |service| unsafe {
                let same = SERVICE_NO_CHANGE;
                ChangeServiceConfigW(
                    service,
                    ENUM_SERVICE_TYPE(same),
                    start,
                    SERVICE_ERROR(same),
                    None,
                    None,
                    None,
                    None,
                    None,
                    None,
                    None,
                )?;
                let words = allowed(&rights(service)?, person, rest);
                let mut described = PSECURITY_DESCRIPTOR::default();
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    &HSTRING::from(words),
                    SDDL_REVISION_1,
                    &mut described,
                    None,
                )?;
                let result = SetServiceObjectSecurity(service, DACL_SECURITY_INFORMATION, described);
                LocalFree(Some(HLOCAL(described.0)));
                result
            },
        );
    }
}

const READ_CONTROL: u32 = 0x2_0000;
const WRITE_DAC: u32 = 0x4_0000;

fn open(
    name: &str,
    access: u32,
    work: impl FnOnce(SC_HANDLE) -> windows::core::Result<()>,
) -> windows::core::Result<()> {
    unsafe {
        let manager = OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT)?;
        let result = OpenServiceW(manager, &HSTRING::from(name), access).and_then(|service| {
            let result = work(service);
            let _ = CloseServiceHandle(service);
            result
        });
        let _ = CloseServiceHandle(manager);
        result
    }
}

/// who may do what with the service, in windows' own short form
unsafe fn rights(service: SC_HANDLE) -> windows::core::Result<String> {
    unsafe {
        let mut size = 0;
        let _ = QueryServiceObjectSecurity(service, DACL_SECURITY_INFORMATION.0, None, 0, &mut size);
        let mut room = vec![0u64; size as usize / 8 + 1];
        let described = PSECURITY_DESCRIPTOR(room.as_mut_ptr() as *mut _);
        QueryServiceObjectSecurity(service, DACL_SECURITY_INFORMATION.0, Some(described), size, &mut size)?;
        let mut words = PWSTR::null();
        ConvertSecurityDescriptorToStringSecurityDescriptorW(
            described,
            SDDL_REVISION_1,
            DACL_SECURITY_INFORMATION,
            &mut words,
            None,
        )?;
        let text = words.to_string().unwrap_or_default();
        LocalFree(Some(HLOCAL(words.0 as *mut _)));
        Ok(text)
    }
}

/// the same rights with or without the line for this account
fn allowed(rights: &str, person: &str, rest: bool) -> String {
    let line = format!("(A;;{RIGHTS};;;{person})");
    let without = rights.replace(&line, "");
    if rest { format!("{without}{line}") } else { without }
}

/// this account, the way windows writes it
fn person() -> Option<String> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).ok()?;
        let mut room = [0u64; 32];
        let mut size = 0;
        let read = GetTokenInformation(
            token,
            TokenUser,
            Some(room.as_mut_ptr() as *mut _),
            size_of_val(&room) as u32,
            &mut size,
        );
        let _ = CloseHandle(token);
        read.ok()?;
        let mut words = PWSTR::null();
        ConvertSidToStringSidW((*(room.as_ptr() as *const TOKEN_USER)).User.Sid, &mut words).ok()?;
        let text = words.to_string().ok();
        LocalFree(Some(HLOCAL(words.0 as *mut _)));
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_right_is_added_once_and_taken_away_again() {
        let before = "D:(A;;CCLCSWRPWPDTLOCRRC;;;SY)(A;;CCLCSWLOCRRC;;;IU)";
        let after = allowed(before, "S-1-5-21-1", true);
        assert_eq!(after, format!("{before}(A;;LCRPWP;;;S-1-5-21-1)"));
        assert_eq!(allowed(&after, "S-1-5-21-1", true), after);
        assert_eq!(allowed(&after, "S-1-5-21-1", false), before);
    }

    #[test]
    fn knows_who_is_here() {
        assert!(person().is_some_and(|person| person.starts_with("S-1-5-")));
    }
}
