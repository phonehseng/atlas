//! pictures for the library: read from disk or fetched from jellyfin once, decoded away from the window's thread
use crate::http;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Instant;
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::*;

/// pictures kept ready; a screenful is about thirty
const KEEP: usize = 70;
/// only the latest wishes count: scrolling fast past a row shouldn't load it
const QUEUE: usize = 48;
/// room on the disk for pictures of titles that aren't here; they can always be fetched again
const ROOM: u64 = 300 << 20;

pub struct Pixels {
    pub key: Key,
    pub size: Option<(u32, u32, Vec<u8>)>,
}

pub struct Shown {
    pub picture: ID2D1Bitmap,
    pub since: Instant,
    used: u64,
}

/// the address of a picture and how wide it is shown: enlarging a small copy would look blurred
pub type Key = (String, u32);
type Queue = Arc<(Mutex<Vec<Key>>, Condvar)>;

pub struct Art {
    ready: HashMap<Key, Shown>,
    asked: HashSet<Key>,
    missing: HashSet<Key>,
    queue: Queue,
    clock: u64,
}

impl Art {
    pub fn start(folder: PathBuf, server: http::Server, deliver: impl Fn(Pixels) + Send + Sync + 'static) -> Self {
        let queue: Queue = Queue::default();
        let own = folder.join("art");
        let _ = std::fs::create_dir_all(&own);
        let old = Arc::new(earlier_pictures(&folder.join("cache").join("images")));
        let deliver = Arc::new(deliver);
        let folder = own.clone();
        std::thread::spawn(move || make_room(&folder));
        for _ in 0..2 {
            let (queue, own, old, deliver, server) =
                (queue.clone(), own.clone(), old.clone(), deliver.clone(), server.clone());
            std::thread::spawn(move || {
                let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
                loop {
                    let (url, width) = {
                        let mut wishes = queue.0.lock().unwrap();
                        loop {
                            match wishes.pop() {
                                Some(wish) => break wish,
                                None => wishes = queue.1.wait(wishes).unwrap(),
                            }
                        }
                    };
                    let size = load(&url, &own, &old, &server).and_then(|bytes| decode(&bytes, width).ok());
                    deliver(Pixels {
                        key: (url, width),
                        size,
                    });
                }
            });
        }
        Self {
            ready: HashMap::new(),
            asked: HashSet::new(),
            missing: HashSet::new(),
            queue,
            clock: 0,
        }
    }

    /// the picture if it's ready; otherwise it's on its way
    pub fn get(&mut self, url: &str, width: u32) -> Option<&Shown> {
        self.clock += 1;
        // in steps, so resizing the window doesn't load everything again for every pixel
        let key = (url.to_string(), width.div_ceil(160) * 160);
        if url.is_empty() || self.missing.contains(&key) {
            return None;
        }
        if !self.ready.contains_key(&key) {
            if self.asked.insert(key.clone()) {
                let mut wishes = self.queue.0.lock().unwrap();
                if wishes.len() >= QUEUE {
                    let dropped = wishes.remove(0);
                    self.asked.remove(&dropped);
                }
                wishes.push(key);
                self.queue.1.notify_one();
            }
            return None;
        }
        let shown = self.ready.get_mut(&key)?;
        shown.used = self.clock;
        Some(shown)
    }

    pub fn arrived(&mut self, key: Key, picture: Option<ID2D1Bitmap>) {
        self.asked.remove(&key);
        let Some(picture) = picture else {
            self.missing.insert(key);
            return;
        };
        if self.ready.len() >= KEEP
            && let Some(oldest) = self
                .ready
                .iter()
                .min_by_key(|(_, shown)| shown.used)
                .map(|(key, _)| key.clone())
        {
            self.ready.remove(&oldest);
        }
        self.ready.insert(
            key,
            Shown {
                picture,
                since: Instant::now(),
                used: self.clock,
            },
        );
    }

    /// a server can be reached again, so its pictures are worth another try
    pub fn retry(&mut self) {
        self.missing.clear();
    }

    /// after the graphics driver restarts nothing drawn before is valid
    pub fn forget(&mut self) {
        self.ready.clear();
        self.missing.clear();
    }
}

/// "/img/Items/<id>/Images/<kind>?<size>" as the library stores it -> (id, kind, size). on a nas it begins with /nas
fn split(url: &str) -> Option<(&str, &str, &str)> {
    let (id, rest) = url
        .strip_prefix("/img/Items/")
        .or_else(|| url.strip_prefix("/nas/Items/"))?
        .split_once("/Images/")?;
    let (kind, size) = rest.split_once('?').unwrap_or((rest, ""));
    Some((id, kind, size))
}

/// what atlas 1.x already downloaded, by "<id>_<kind>"; it kept several sizes, the largest is the best one
fn earlier_pictures(folder: &PathBuf) -> HashMap<String, PathBuf> {
    let mut best: HashMap<String, (u64, PathBuf)> = HashMap::new();
    for file in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = file.file_name().to_string_lossy().into_owned();
        let bytes = file.metadata().map(|meta| meta.len()).unwrap_or(0);
        if let Some((key, _)) = name.rsplit_once('_')
            && best.get(key).is_none_or(|(largest, _)| bytes > *largest)
        {
            best.insert(key.to_string(), (bytes, file.path()));
        }
    }
    best.into_iter().map(|(key, (_, path))| (key, path)).collect()
}

/// a list that goes on for ever would fill the disk with its pictures, so the oldest go when there are too many
fn make_room(folder: &PathBuf) {
    // named by a number: fetched from the web. the library's own pictures have names of their own and stay
    let fetched = |name: &str| {
        name.strip_suffix(".img")
            .is_some_and(|name| name.len() == 16 && name.bytes().all(|b| b.is_ascii_hexdigit()))
    };
    let mut files: Vec<_> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|file| fetched(&file.file_name().to_string_lossy()))
        .filter_map(|file| {
            file.metadata()
                .ok()
                .and_then(|about| Some((about.modified().ok()?, about.len(), file.path())))
        })
        .collect();
    let mut all: u64 = files.iter().map(|(_, bytes, _)| bytes).sum();
    files.sort();
    for (_, bytes, path) in files {
        if all <= ROOM {
            return;
        }
        if std::fs::remove_file(path).is_ok() {
            all -= bytes;
        }
    }
}

fn load(url: &str, own: &PathBuf, old: &HashMap<String, PathBuf>, server: &http::Server) -> Option<Vec<u8>> {
    if url.starts_with("https://") {
        let file = own.join(format!("{:016x}.img", hash(url)));
        return std::fs::read(&file).ok().or_else(|| {
            let bytes = http::fetch(url).ok()?;
            let _ = std::fs::write(&file, &bytes);
            Some(bytes)
        });
    }
    let (id, kind, size) = split(url)?;
    let key = format!("{id}_{kind}");
    let file = own.join(format!("{key}.img"));
    if let Ok(bytes) = std::fs::read(&file) {
        return Some(bytes);
    }
    if let Some(bytes) = old.get(&key).and_then(|path| std::fs::read(path).ok()) {
        return Some(bytes);
    }
    let path = format!("/Items/{id}/Images/{kind}?{size}");
    let bytes = if url.starts_with("/nas/") {
        crate::nas::link()?.jellyfin.get(&path)
    } else {
        server.get(&path)
    }
    .ok()?;
    let _ = std::fs::write(&file, &bytes);
    Some(bytes)
}

/// a file name for an address; it has to stay the same between versions
fn hash(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ b as u64).wrapping_mul(0x100_0000_01b3)
    })
}

fn decode(bytes: &[u8], width: u32) -> windows::core::Result<(u32, u32, Vec<u8>)> {
    unsafe {
        let factory: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let stream = factory.CreateStream()?;
        stream.InitializeFromMemory(bytes)?;
        let decoder = factory.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?;
        let frame = decoder.GetFrame(0)?;
        let (mut w, mut h) = (0, 0);
        frame.GetSize(&mut w, &mut h)?;
        let target_w = width.min(w).max(1);
        let target_h = (h as u64 * target_w as u64 / w.max(1) as u64).max(1) as u32;
        let scaler = factory.CreateBitmapScaler()?;
        scaler.Initialize(&frame, target_w, target_h, WICBitmapInterpolationModeFant)?;
        let converter = factory.CreateFormatConverter()?;
        converter.Initialize(
            &scaler,
            &GUID_WICPixelFormat32bppPBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )?;
        let mut pixels = vec![0; (target_w * target_h * 4) as usize];
        converter.CopyPixels(std::ptr::null(), target_w * 4, &mut pixels)?;
        Ok((target_w, target_h, pixels))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn picture_addresses() {
        assert_eq!(
            super::split("/img/Items/abc/Images/Thumb?fillWidth=640"),
            Some(("abc", "Thumb", "fillWidth=640"))
        );
        assert_eq!(
            super::split("/nas/Items/abc/Images/Primary"),
            Some(("abc", "Primary", ""))
        );
        assert_eq!(super::split("/img/tmdb/w500/x.jpg"), None);
    }
}
