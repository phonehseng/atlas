//! "save space": makes films and episodes that were already watched smaller, at the same size of picture and without a
//! difference one could see. it is off until the person turns it on
//! a few short pieces are tried first: when they look different or hardly save anything, the file is left alone. the
//! finished copy is checked before it takes the original's place and name, and the original goes to the recycle bin
use crate::app::{Note, Post};
use crate::library::now;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::io::{BufRead, BufReader, Read};
use std::os::windows::fs::MetadataExt;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};
use windows::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetVolumeNameForVolumeMountPointW, GetVolumePathNameW};
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx};
use windows::Win32::System::JobObjects::*;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::System::Threading::{CREATE_NO_WINDOW, IDLE_PRIORITY_CLASS};
use windows::Win32::UI::Shell::*;
use windows::core::{HSTRING, Owned, PCWSTR, w};

/// the picture is measured against the original; from here up nobody sees a difference
const ALIKE: f64 = 0.965;
/// a file has to become at least this much smaller to be worth the work
const WORTH: f64 = 0.75;
/// what was watched last night may be watched again tonight
const REST: f64 = 86_400.0;
/// how long each tried piece is, and where in the film they are
const PIECE: f64 = 6.0;
const PLACES: [f64; 3] = [0.2, 0.5, 0.8];
/// the copy while it is being made; the library doesn't take it for a video
const PART: &str = "atlas-part";
/// only fetched when somebody turns this on and has no ffmpeg yet
const TOOLS: &str = "https://github.com/GyanD/codexffmpeg/releases/download/9.0.2/ffmpeg-9.0.2-essentials_build.zip";
const TOOLS_HASH: &str = "60f467265b1e312373dbcd92200c2618a74850f98d3d078e94296bb3fa2047ba";
/// what the graphics card's own encoders are called, and how each is told to keep the quality
const ENCODERS: [(&str, &[&str]); 3] = [
    (
        "hevc_nvenc",
        &[
            "-preset",
            "p6",
            "-tune",
            "hq",
            "-rc",
            "vbr",
            "-cq",
            "24",
            "-b:v",
            "0",
            "-spatial-aq",
            "1",
            "-temporal-aq",
            "1",
        ],
    ),
    ("hevc_qsv", &["-preset", "slow", "-global_quality", "22"]),
    (
        "hevc_amf",
        &["-quality", "quality", "-rc", "cqp", "-qp_i", "22", "-qp_p", "24"],
    ),
];

pub struct Candidate {
    pub path: PathBuf,
    pub name: String,
    pub last_played: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    /// the file being made smaller, and how far that is
    pub current: Option<(String, f32)>,
    pub saved: u64,
    pub done: usize,
    /// a sentence when it can't go on
    pub trouble: String,
    /// fetching or testing the tools
    pub preparing: bool,
}

pub struct Saver {
    sender: Sender<Option<Vec<Candidate>>>,
    /// a film has the pc to itself
    pub playing: Arc<AtomicBool>,
}

impl Saver {
    pub fn start(home: PathBuf, post: Post) -> Self {
        let (sender, lists) = channel();
        let playing = Arc::new(AtomicBool::new(false));
        let busy = playing.clone();
        std::thread::spawn(move || Worker::new(home, post, lists, busy).work());
        Self { sender, playing }
    }

    /// what was watched; None turns it off
    pub fn set(&self, watched: Option<Vec<Candidate>>) {
        let _ = self.sender.send(watched);
    }
}

struct Worker {
    home: PathBuf,
    post: Post,
    lists: Receiver<Option<Vec<Candidate>>>,
    playing: Arc<AtomicBool>,
    waiting: Option<Vec<Candidate>>,
    /// files that were done or not worth it, by path, size and time
    seen: HashSet<String>,
    state: State,
}

/// why a file wasn't made smaller
enum Stop {
    /// turned off, or the list changed: look again
    Changed,
    /// this file is better left alone
    Leave(String),
}

impl<E: std::fmt::Display> From<E> for Stop {
    fn from(why: E) -> Self {
        Self::Leave(why.to_string())
    }
}

struct Tools {
    ffmpeg: PathBuf,
    ffprobe: PathBuf,
    encoder: (&'static str, &'static [&'static str]),
}

struct Facts {
    seconds: f64,
    streams: usize,
    codec: String,
    pixels: f64,
    rate: f64,
    ten_bit: bool,
    colours: Vec<String>,
}

impl Worker {
    fn new(home: PathBuf, post: Post, lists: Receiver<Option<Vec<Candidate>>>, playing: Arc<AtomicBool>) -> Self {
        let kept: Value = std::fs::read(home.join("space.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let seen = kept["seen"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|one| one.as_str().map(str::to_string))
            .collect();
        let state = State {
            saved: kept["saved"].as_u64().unwrap_or(0),
            done: kept["done"].as_u64().unwrap_or(0) as usize,
            ..State::default()
        };
        // stopped between taking the original away and naming the copy
        if let (Some(part), Some(goal)) = (kept["part"].as_str(), kept["goal"].as_str())
            && !Path::new(goal).exists()
        {
            let _ = std::fs::rename(part, goal);
        }
        // closed in the middle of a film: the unfinished copy goes, and only next to the film it was made from
        if let Some(film) = kept["working"].as_str().map(Path::new).filter(|film| film.exists()) {
            let _ = std::fs::remove_file(part_of(film));
        }
        Self {
            home,
            post,
            lists,
            playing,
            waiting: None,
            seen,
            state,
        }
    }

    fn work(&mut self) {
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        self.tell();
        let mut tools = None;
        loop {
            if self.waiting.as_ref().is_none_or(Vec::is_empty) {
                self.waiting = match self.lists.recv() {
                    Ok(list) => list,
                    Err(_) => return,
                };
            }
            let _ = self.newer();
            let Some(list) = &mut self.waiting else {
                self.state.trouble.clear();
                self.tell();
                continue;
            };
            let Some(one) = list.pop() else { continue };
            let Some(mark) = mark(&one.path).filter(|mark| !self.seen.contains(mark)) else {
                continue;
            };
            if now() - one.last_played < REST {
                continue;
            }
            if tools.is_none() {
                self.state.preparing = true;
                self.tell();
                let found = find_tools(&self.home);
                self.state.preparing = false;
                match found {
                    Ok(found) => tools = Some(found),
                    Err(why) => {
                        self.state.trouble = why;
                        self.waiting = None;
                        self.tell();
                        continue;
                    }
                }
            }
            let result = self.shrink(tools.as_ref().expect("just found"), &one);
            self.state.current = None;
            let part = part_of(&one.path);
            if part.exists() && one.path.exists() {
                let _ = std::fs::remove_file(&part); // the unfinished copy, never the film
            }
            match result {
                Ok(saved) => {
                    self.state.saved += saved;
                    self.state.done += 1;
                    self.seen.extend(self::mark(&one.path));
                    crate::log::write(&format!("{} is {} MB smaller", one.path.display(), saved >> 20));
                }
                Err(Stop::Leave(why)) => {
                    self.seen.insert(mark);
                    crate::log::write(&format!("{} stays as it is: {why}", one.path.display()));
                }
                Err(Stop::Changed) => {}
            }
            self.save(json!({}));
            self.tell();
        }
    }

    /// true when a newer list came, or it was turned off
    fn newer(&mut self) -> bool {
        let mut any = false;
        loop {
            match self.lists.try_recv() {
                Ok(list) => {
                    self.waiting = list;
                    any = true;
                }
                Err(TryRecvError::Empty) => return any,
                Err(TryRecvError::Disconnected) => {
                    self.waiting = None;
                    return true;
                }
            }
        }
    }

    fn tell(&self) {
        self.post.send(Note::Space(self.state.clone()));
    }

    /// `now`: what the next start has to finish or clean up if atlas is closed here
    fn save(&self, now: Value) {
        let mut kept = json!({"saved": self.state.saved, "done": self.state.done, "seen": self.seen});
        for (key, value) in now.as_object().into_iter().flatten() {
            kept[key] = value.clone();
        }
        let _ = std::fs::write(self.home.join("space.json"), kept.to_string());
    }

    fn shrink(&mut self, tools: &Tools, one: &Candidate) -> Result<u64, Stop> {
        let kind = one
            .path
            .extension()
            .map(|kind| kind.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let shape = match kind.as_str() {
            "mkv" => "matroska",
            "mp4" | "m4v" => "mp4",
            _ => return Err(Stop::Leave("this kind of file can't hold the new format".into())),
        };
        let size = std::fs::metadata(&one.path)?.len();
        let facts = facts(tools, &one.path)?;
        if !worth_trying(&facts) {
            return Err(Stop::Leave("it is small already".into()));
        }
        if links(&one.path) > 1 {
            return Err(Stop::Leave("it is still shared, so nothing would be saved".into()));
        }
        let folder = one.path.parent().ok_or("no folder")?;
        if free_space(folder) < size + (5 << 30) {
            return Err(Stop::Leave("there is no room for the copy".into()));
        }
        if recycle_room(folder) < size {
            return Err(Stop::Leave("the original doesn't fit in the recycle bin".into()));
        }
        self.state.current = Some((one.name.clone(), 0.0));
        self.tell();
        self.try_pieces(tools, one, &facts, size)?;

        let part = part_of(&one.path);
        self.save(json!({"working": one.path.to_string_lossy()}));
        let mut command = encode(tools, &one.path, &facts, None);
        command
            .args(["-progress", "pipe:1", "-nostats", "-f", shape])
            .arg(&part);
        self.run(command, facts.seconds)?;
        // the copy has to be whole before the original goes anywhere
        let copy = self::facts(tools, &part)?;
        let after = std::fs::metadata(&part)?.len();
        if (copy.seconds - facts.seconds).abs() > 2.0
            || copy.streams != facts.streams
            || after as f64 > size as f64 * 0.9
        {
            return Err(Stop::Leave("the copy wasn't good enough".into()));
        }
        let mut check = quiet(&tools.ffmpeg);
        check
            .args([
                "-v",
                "error",
                "-xerror",
                "-progress",
                "pipe:1",
                "-hwaccel",
                "auto",
                "-i",
            ])
            .arg(&part)
            .args(["-map", "0:v:0", "-map", "0:a?", "-f", "null", "-"]);
        self.run(check, 0.0)?;
        if self.playing.load(Ordering::Relaxed) {
            self.wait_for_quiet(None)?;
        }
        self.save(json!({"part": part.to_string_lossy(), "goal": one.path.to_string_lossy()}));
        recycle(&one.path)?;
        if one.path.exists() {
            return Err(Stop::Leave("the original couldn't go to the recycle bin".into()));
        }
        std::fs::rename(&part, &one.path)?;
        Ok(size - after)
    }

    /// encodes a few seconds from three places, and compares size and picture with the original
    fn try_pieces(&mut self, tools: &Tools, one: &Candidate, facts: &Facts, size: u64) -> Result<(), Stop> {
        let piece = self.home.join("piece.mkv");
        let mut bytes = 0;
        let mut worst = 1.0f64;
        for place in PLACES {
            let start = facts.seconds * place;
            let mut command = encode(tools, &one.path, facts, Some(start));
            command.args(["-progress", "pipe:1", "-nostats"]).arg(&piece);
            self.run(command, 0.0)?;
            bytes += std::fs::metadata(&piece)?.len();
            let mut compare = quiet(&tools.ffmpeg);
            compare
                .args(["-hide_banner", "-nostats", "-i"])
                .arg(&piece)
                .args(["-ss", &start.to_string(), "-t", &PIECE.to_string(), "-i"])
                .arg(&one.path);
            compare.args([
                "-lavfi",
                "[0:v]setpts=PTS-STARTPTS[a];[1:v]setpts=PTS-STARTPTS[b];[a][b]ssim",
                "-an",
                "-f",
                "null",
                "-",
            ]);
            let words = compare.stderr(Stdio::piped()).stdout(Stdio::null()).output()?.stderr;
            worst = worst.min(alike(&String::from_utf8_lossy(&words)).ok_or("the pieces couldn't be compared")?);
            if self.newer() {
                let _ = std::fs::remove_file(&piece);
                return Err(Stop::Changed);
            }
        }
        let _ = std::fs::remove_file(&piece);
        let share = bytes as f64 / (PIECE * PLACES.len() as f64) / (size as f64 / facts.seconds);
        if worst < ALIKE {
            return Err(Stop::Leave(format!("it would look different ({worst:.3})")));
        }
        if share > WORTH {
            return Err(Stop::Leave(format!("it would only shrink to {:.0}%", share * 100.0)));
        }
        Ok(())
    }

    /// runs to the end; held while a film plays, ended when it is turned off
    fn run(&mut self, mut command: Command, seconds: f64) -> Result<(), Stop> {
        let mut child = command.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
        let _tied = tie(&child);
        let mut errors = child.stderr.take().ok_or("no messages")?;
        let words = std::thread::spawn(move || {
            let mut text = String::new();
            let _ = errors.read_to_string(&mut text);
            text
        });
        let lines = BufReader::new(child.stdout.take().ok_or("no progress")?);
        let mut told = Instant::now();
        for line in lines.lines().map_while(Result::ok) {
            if self.playing.load(Ordering::Relaxed) || self.newer() {
                let go_on = self.wait_for_quiet(Some(&child));
                if go_on.is_err() || self.waiting.is_none() {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(Stop::Changed);
                }
            }
            if let Some(done) = line
                .strip_prefix("out_time_us=")
                .and_then(|time| time.parse::<f64>().ok())
                && seconds > 0.0
                && told.elapsed() > Duration::from_secs(1)
            {
                told = Instant::now();
                if let Some((_, share)) = &mut self.state.current {
                    *share = (done / 1e6 / seconds).clamp(0.0, 1.0) as f32;
                }
                self.tell();
            }
        }
        let good = child.wait()?.success();
        let words = words.join().unwrap_or_default();
        if good {
            Ok(())
        } else {
            Err(Stop::Leave(
                words.lines().last().unwrap_or("it didn't work").to_string(),
            ))
        }
    }

    /// holds the work still for as long as a film plays
    fn wait_for_quiet(&mut self, child: Option<&Child>) -> Result<(), Stop> {
        if self.playing.load(Ordering::Relaxed) {
            child.inspect(|child| hold(child, true));
            while self.playing.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(500));
                if self.newer() && self.waiting.is_none() {
                    child.inspect(|child| hold(child, false));
                    return Err(Stop::Changed);
                }
            }
            child.inspect(|child| hold(child, false));
        }
        Ok(())
    }
}

/// ends the program when atlas ends, however that happens. one that is being held still would stay forever otherwise
fn tie(child: &Child) -> Option<Owned<HANDLE>> {
    unsafe {
        let job = Owned::new(CreateJobObjectW(None, None).ok()?);
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        SetInformationJobObject(
            *job,
            JobObjectExtendedLimitInformation,
            &limits as *const _ as *const _,
            size_of_val(&limits) as u32,
        )
        .ok()?;
        AssignProcessToJobObject(*job, HANDLE(child.as_raw_handle())).ok()?;
        Some(job)
    }
}

/// stops a process where it is, or lets it go on. windows has this only as an undocumented call, which every debugger
/// uses
fn hold(child: &Child, still: bool) {
    unsafe {
        let Ok(ntdll) = libloading::os::windows::Library::load_with_flags(
            "ntdll.dll",
            libloading::os::windows::LOAD_LIBRARY_SEARCH_SYSTEM32,
        ) else {
            return;
        };
        let name: &[u8] = if still {
            b"NtSuspendProcess\0"
        } else {
            b"NtResumeProcess\0"
        };
        if let Ok(call) = ntdll.get::<unsafe extern "system" fn(HANDLE) -> i32>(name) {
            call(HANDLE(child.as_raw_handle()));
        }
    }
}

fn quiet(program: &Path) -> Command {
    let mut command = Command::new(program);
    // everything else on the pc goes first
    command
        .creation_flags(CREATE_NO_WINDOW.0 | IDLE_PRIORITY_CLASS.0)
        .stdin(Stdio::null());
    command
}

/// everything in the file stays; only the picture is written anew. with a start: just a short piece of the picture
fn encode(tools: &Tools, path: &Path, facts: &Facts, piece: Option<f64>) -> Command {
    let mut command = quiet(&tools.ffmpeg);
    command.args(["-hide_banner", "-y", "-loglevel", "error"]);
    if let Some(start) = piece {
        command.args(["-ss", &start.to_string(), "-t", &PIECE.to_string()]);
    }
    command.args(["-hwaccel", "auto", "-i"]).arg(path);
    if piece.is_some() {
        command.args(["-map", "0:v:0"]);
    } else {
        // cover pictures count as videos too, and are copied like everything else
        command.args([
            "-map",
            "0",
            "-c",
            "copy",
            "-map_metadata",
            "0",
            "-map_chapters",
            "0",
            "-max_muxing_queue_size",
            "4096",
        ]);
    }
    command.args(["-c:v:0", tools.encoder.0]).args(tools.encoder.1);
    command
        .args([
            "-pix_fmt:v:0",
            if facts.ten_bit { "p010le" } else { "nv12" },
            "-tag:v:0",
            "hvc1",
        ])
        .args(&facts.colours);
    command
}

fn facts(tools: &Tools, path: &Path) -> Result<Facts, Stop> {
    let answer = quiet(&tools.ffprobe)
        .args(["-v", "error", "-show_streams", "-show_format", "-of", "json"])
        .arg(path)
        .output()?;
    read_facts(&serde_json::from_slice(&answer.stdout)?)
}

fn read_facts(answer: &Value) -> Result<Facts, Stop> {
    let number = |value: &Value| {
        value
            .as_str()
            .and_then(|text| text.parse::<f64>().ok())
            .or(value.as_f64())
            .unwrap_or(0.0)
    };
    let streams = answer["streams"].as_array().ok_or("it can't be read")?;
    let video = streams
        .iter()
        .find(|one| one["codec_type"] == "video")
        .ok_or("it has no picture")?;
    let word = |key: &str| video[key].as_str().unwrap_or_default();
    let vision = video["side_data_list"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|one| one["dv_profile"] == 5);
    if vision {
        return Err(Stop::Leave("its colours only work in the original".into()));
    }
    let seconds = number(&answer["format"]["duration"]);
    if seconds < 60.0 {
        return Err(Stop::Leave("it is too short".into()));
    }
    let mut colours = Vec::new();
    for (option, key) in [
        ("-color_primaries", "color_primaries"),
        ("-color_trc", "color_transfer"),
        ("-colorspace", "color_space"),
    ] {
        if !["", "unknown"].contains(&word(key)) {
            colours.extend([option.to_string(), word(key).to_string()]);
        }
    }
    Ok(Facts {
        seconds,
        streams: streams.len(),
        codec: word("codec_name").into(),
        pixels: number(&video["width"]) * number(&video["height"]),
        rate: number(&answer["format"]["size"]) * 8.0 / seconds,
        ten_bit: word("pix_fmt").contains("10"),
        colours,
    })
}

/// already in a thrifty format, or already small for its picture
fn worth_trying(facts: &Facts) -> bool {
    let per_pixel = facts.rate / facts.pixels.max(1.0);
    match facts.codec.as_str() {
        "av1" | "vp9" => false,
        "hevc" => per_pixel > 3.5, // about 7 mbit/s for full hd
        _ => per_pixel > 1.5,
    }
}

/// "SSIM Y:0.98 ... All:0.987 (19.1)" -> 0.987
fn alike(words: &str) -> Option<f64> {
    let at = words.rfind("All:")? + 4;
    words[at..].split_whitespace().next()?.parse().ok()
}

fn part_of(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".");
    name.push(PART);
    name.into()
}

fn mark(path: &Path) -> Option<String> {
    let about = std::fs::metadata(path).ok()?;
    Some(format!(
        "{}|{}|{}",
        path.display(),
        about.len(),
        about.last_write_time()
    ))
}

// ------------------------------------------------------------------ the tools
fn find_tools(home: &Path) -> Result<Tools, String> {
    let own = home.join("tools").join("ffmpeg");
    let mut places = vec![own.clone(), PathBuf::from(r"C:\Program Files\Jellyfin\Server")];
    places.extend(std::env::var_os("PATH").iter().flat_map(std::env::split_paths));
    let there = |places: &[PathBuf]| {
        places
            .iter()
            .find(|place| place.join("ffmpeg.exe").is_file() && place.join("ffprobe.exe").is_file())
            .cloned()
    };
    let folder = match there(&places) {
        Some(folder) => folder,
        None => {
            fetch_tools(&own).map_err(|why| {
                crate::log::write(&format!("tools: {why}"));
                "Atlas couldn't download what it needs for this. Turn it off and on to try again.".to_string()
            })?;
            own
        }
    };
    let ffmpeg = folder.join("ffmpeg.exe");
    // a card may have the name of an encoder without being able to use it, so each one has to prove itself
    let works = |encoder: &str| {
        let mut test = quiet(&ffmpeg);
        test.args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=s=640x360:d=0.5",
            "-pix_fmt",
            "p010le",
            "-c:v",
            encoder,
            "-f",
            "null",
            "-",
        ]);
        test.stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    };
    let encoder = ENCODERS
        .into_iter()
        .find(|(name, _)| works(name))
        .ok_or("This PC's graphics can't do this quickly enough, so nothing was changed.")?;
    Ok(Tools {
        ffprobe: folder.join("ffprobe.exe"),
        ffmpeg,
        encoder,
    })
}

/// the checksum that shows whether a download is what it should be
pub fn sha256(bytes: &[u8]) -> Option<String> {
    let mut hash = [0u8; 32];
    unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, bytes, &mut hash) }
        .ok()
        .ok()?;
    Some(hash.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn fetch_tools(goal: &Path) -> Result<(), String> {
    let failed = |e: std::io::Error| e.to_string();
    let bytes = crate::http::fetch(TOOLS)?;
    if sha256(&bytes).as_deref() != Some(TOOLS_HASH) {
        return Err("the download isn't what it should be".into());
    }
    std::fs::create_dir_all(goal).map_err(failed)?;
    let file = goal.join("download.zip");
    std::fs::write(&file, &bytes).map_err(failed)?;
    // windows has had this program for unpacking since 2018
    let unpack = PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_default()).join(r"System32\tar.exe");
    let status = quiet(&unpack)
        .arg("-xf")
        .arg(&file)
        .arg("-C")
        .arg(goal)
        .args(["--strip-components=2", "*/bin/ffmpeg.exe", "*/bin/ffprobe.exe"])
        .status()
        .map_err(failed)?;
    let _ = std::fs::remove_file(&file);
    if status.success() {
        Ok(())
    } else {
        Err("the download couldn't be unpacked".into())
    }
}

// ------------------------------------------------------------------ files
/// how many names the file has; one that is still shared in qbittorrent has a second one there
fn links(path: &Path) -> u32 {
    use windows::Win32::Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle};
    let mut about = BY_HANDLE_FILE_INFORMATION::default();
    let read = std::fs::File::open(path)
        .is_ok_and(|file| unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut about) }.is_ok());
    if read { about.nNumberOfLinks } else { u32::MAX }
}

/// a disk that stays in this pc
pub fn is_fixed(disk: &Path) -> bool {
    const FIXED: u32 = 3;
    unsafe { windows::Win32::Storage::FileSystem::GetDriveTypeW(&HSTRING::from(disk)) == FIXED }
}

pub fn free_space(folder: &Path) -> u64 {
    let mut free = 0;
    let _ = unsafe { GetDiskFreeSpaceExW(&HSTRING::from(folder), Some(&mut free), None, None) };
    free
}

/// how much this drive's recycle bin holds. a file that doesn't fit would be gone for good, so 0 when it isn't known
fn recycle_room(folder: &Path) -> u64 {
    let (mut root, mut volume) = ([0u16; 260], [0u16; 64]);
    let text =
        |letters: &[u16]| String::from_utf16_lossy(&letters[..letters.iter().position(|c| *c == 0).unwrap_or(0)]);
    unsafe {
        if GetVolumePathNameW(&HSTRING::from(folder), &mut root).is_err()
            || GetVolumeNameForVolumeMountPointW(PCWSTR(root.as_ptr()), &mut volume).is_err()
        {
            return 0;
        }
        let name = text(&volume); // \\?\Volume{...}\
        let Some(id) = name.find('{').and_then(|start| Some(&name[start..=name.find('}')?])) else {
            return 0;
        };
        let key = HSTRING::from(format!(
            r"Software\Microsoft\Windows\CurrentVersion\Explorer\BitBucket\Volume\{id}"
        ));
        let read = |value: PCWSTR| {
            let (mut number, mut size) = (0u32, 4u32);
            let answer = RegGetValueW(
                HKEY_CURRENT_USER,
                &key,
                value,
                RRF_RT_REG_DWORD,
                None,
                Some(&mut number as *mut u32 as *mut _),
                Some(&mut size),
            );
            answer.is_ok().then_some(number)
        };
        if read(w!("NukeOnDelete")) != Some(0) {
            return 0;
        }
        read(w!("MaxCapacity"))
            .map(|megabytes| (megabytes as u64) << 20)
            .unwrap_or(0)
    }
}

/// finished after this was turned on, not begun anew, and left alone for a day in case somebody wants to see it again
pub fn is_done(seen: crate::library::Watched, since: f64, now: f64) -> bool {
    seen.played && seen.position == 0.0 && seen.last_played > since && now - seen.last_played > REST
}

/// how large a file is, and whether it fits in the recycle bin
pub fn weigh(file: &Path) -> (u64, bool) {
    let size = std::fs::metadata(file).map(|meta| meta.len()).unwrap_or(0);
    (size, file.parent().is_some_and(|folder| recycle_room(folder) > size))
}

/// deletes a video with its subtitles, then its folder when nothing else is in it
pub fn delete(file: &Path) -> Result<(), String> {
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let mut tries = 0;
    while let Err(why) = put_away(file) {
        // the preview of it may only just have stopped
        tries += 1;
        if tries == 6 {
            return Err(why);
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    let Some((folder, name)) = file
        .parent()
        .zip(file.file_stem().map(|name| name.to_string_lossy().into_owned()))
    else {
        return Ok(());
    };
    for beside in std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
    {
        if belongs(&beside, &name) {
            let _ = put_away(&beside);
        }
    }
    // only ever works for an empty one: a season's folder, then its show's
    for folder in [Some(folder), Some(crate::scan::title_folder(file))]
        .into_iter()
        .flatten()
    {
        if std::fs::read_dir(folder).is_ok_and(|mut inside| inside.next().is_none())
            && folder.parent().is_some_and(|above| above.parent().is_some())
        {
            let _ = std::fs::remove_dir(folder);
        }
    }
    Ok(())
}

/// "up.en.srt" goes with "up.mkv"
fn belongs(file: &Path, video: &str) -> bool {
    const KINDS: [&str; 8] = ["srt", "ass", "ssa", "sub", "idx", "vtt", "sup", "nfo"];
    let kind = file
        .extension()
        .map(|kind| kind.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let name = file
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    KINDS.contains(&kind.as_str()) && name.strip_prefix(video).is_some_and(|rest| rest.starts_with('.'))
}

fn put_away(file: &Path) -> Result<(), String> {
    if weigh(file).1 {
        recycle(file).map_err(|why| why.message())
    } else {
        std::fs::remove_file(file).map_err(|why| why.to_string())
    }?;
    if file.exists() {
        Err("it is still there".into())
    } else {
        Ok(())
    }
}

fn recycle(path: &Path) -> windows::core::Result<()> {
    unsafe {
        let work: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
        work.SetOperationFlags(
            FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI | FOF_ALLOWUNDO | FOFX_RECYCLEONDELETE | FOFX_EARLYFAILURE,
        )?;
        let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(path), None)?;
        work.DeleteItem(&item, None)?;
        work.PerformOperations()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_tries_what_can_shrink() {
        let of = |codec: &str, megabits: f64| {
            let size = megabits * 1e6 / 8.0 * 1000.0;
            let answer = json!({"streams": [{"codec_type": "video", "codec_name": codec, "width": 1920, "height": 1080,
                "pix_fmt": "yuv420p10le", "color_space": "bt709"}],
                                "format": {"duration": "1000", "size": size.to_string()}});
            read_facts(&answer)
                .ok()
                .map(|facts| (worth_trying(&facts), facts.ten_bit, facts.colours.len()))
                .unwrap()
        };
        assert_eq!(of("h264", 8.5), (true, true, 2));
        assert!(!of("h264", 2.0).0 && !of("hevc", 5.0).0 && of("hevc", 11.0).0 && !of("av1", 20.0).0);
    }

    #[test]
    fn reads_how_alike_two_pieces_are() {
        assert_eq!(
            alike("[Parsed_ssim_2 @ 0] SSIM Y:0.98 (18) U:0.99 (21) V:0.99 (22) All:0.985123 (18.27)\n"),
            Some(0.985123)
        );
        assert_eq!(alike("nothing"), None);
    }

    #[test]
    fn only_deletes_what_was_finished_a_day_ago() {
        let seen = crate::library::Watched {
            played: true,
            position: 0.0,
            last_played: 1_000_000.0,
            play_count: 1,
        };
        let done = |seen, since| is_done(seen, since, 1_000_000.0 + REST + 1.0);
        assert!(done(seen, 999_999.0) && !is_done(seen, 999_999.0, 1_000_000.0 + REST / 2.0));
        // watched before it was turned on, never finished, or begun again
        assert!(!done(seen, 1_000_001.0));
        assert!(
            !done(crate::library::Watched { played: false, ..seen }, 999_999.0)
                && !done(crate::library::Watched { position: 60.0, ..seen }, 999_999.0)
        );
    }

    #[test]
    fn only_its_own_subtitles_go_with_a_film() {
        let with = |name: &str| belongs(&Path::new(r"D:\a").join(name), "Up");
        assert!(
            with("Up.srt") && with("Up.en.forced.ass") && !with("Up 2.srt") && !with("Up.mkv") && !with("Other.srt")
        );
    }

    #[test]
    fn deletes_a_film_and_leaves_its_neighbours() {
        let base = std::env::temp_dir().join(format!("atlas delete {}", std::process::id()));
        let (gone, stays) = (base.join("Up (2009)"), base.join("Down (2010)"));
        std::fs::create_dir_all(&gone)
            .and_then(|()| std::fs::create_dir_all(&stays))
            .unwrap();
        for file in [gone.join("Up.mkv"), gone.join("Up.en.srt"), stays.join("Down.mkv")] {
            std::fs::write(file, "test").unwrap();
        }
        delete(&gone.join("Up.mkv")).unwrap();
        assert!(!gone.exists() && stays.join("Down.mkv").exists());
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn the_copy_is_not_taken_for_a_video() {
        assert_eq!(part_of(Path::new(r"D:\a\Up.mkv")), Path::new(r"D:\a\Up.mkv.atlas-part"));
    }
}
