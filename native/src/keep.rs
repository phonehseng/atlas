//! copies of films and episodes from the nas on this pc, for a train or a dormitory where the internet is too slow to
//! watch over. a copy that was interrupted carries on where it stopped, also after a restart
use crate::app::{Note, Post};
use crate::{nas, space};
use serde_json::{Value, json};
use std::fs::File;
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// room that stays free on a disk, because windows gets slow and strange without any
const SPARE: u64 = 10 << 30;
/// until the nas is tried again
const AGAIN: Duration = Duration::from_secs(20);
/// how often the page hears how far it is
const TELL: Duration = Duration::from_millis(700);

#[derive(Clone, Debug, PartialEq)]
pub struct One {
    pub id: String,
    anime: bool,
    pub share: f32,
    /// why it stopped for good
    pub trouble: String,
    /// what is here of it so far, once it was begun
    part: PathBuf,
}

#[derive(Default)]
struct List {
    all: Mutex<Vec<One>>,
    /// the folder somebody chose for this
    chosen: Mutex<Option<PathBuf>>,
    more: Condvar,
}

/// the window's side of it
pub struct Keep {
    list: Arc<List>,
    file: PathBuf,
}

struct Worker {
    list: Arc<List>,
    file: PathBuf,
    post: Post,
}

enum End {
    Done,
    /// somebody changed their mind
    Dropped,
    /// it may work later
    Later(String),
    Never(String),
}

impl Keep {
    pub fn start(home: &Path, chosen: Option<PathBuf>, post: Post) -> Self {
        let file = home.join("keeping.json");
        let kept: Value = std::fs::read(&file)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let all = kept.as_array().into_iter().flatten().filter_map(|one| {
            Some(One {
                id: one["id"].as_str()?.into(),
                anime: one["anime"] == true,
                share: 0.0,
                trouble: String::new(),
                part: one["part"].as_str().unwrap_or_default().into(),
            })
        });
        let list = Arc::new(List {
            all: Mutex::new(all.collect()),
            chosen: Mutex::new(chosen),
            more: Condvar::new(),
        });
        let worker = Worker {
            list: list.clone(),
            file: file.clone(),
            post,
        };
        std::thread::spawn(move || worker.work());
        Self { list, file }
    }

    /// where the next copies go. None: wherever there is room
    pub fn use_folder(&self, folder: Option<PathBuf>) {
        *self.list.chosen.lock().unwrap() = folder;
    }

    /// ids on the nas, and whether each is anime
    pub fn add(&self, new: Vec<(String, bool)>) -> Vec<One> {
        let mut all = self.list.all.lock().unwrap();
        all.retain(|one| one.trouble.is_empty() || !new.iter().any(|(id, _)| *id == one.id));
        for (id, anime) in new {
            if !all.iter().any(|one| one.id == id) {
                all.push(One {
                    id,
                    anime,
                    share: 0.0,
                    trouble: String::new(),
                    part: PathBuf::new(),
                });
            }
        }
        save(&self.file, &all);
        self.list.more.notify_one();
        all.clone()
    }

    pub fn drop_out(&self, ids: &[String]) -> Vec<One> {
        let mut all = self.list.all.lock().unwrap();
        for one in all
            .iter()
            .filter(|one| ids.contains(&one.id) && !one.part.as_os_str().is_empty())
        {
            let _ = std::fs::remove_file(&one.part); // it may not have been begun
        }
        all.retain(|one| !ids.contains(&one.id));
        save(&self.file, &all);
        all.clone()
    }
}

fn save(file: &Path, all: &[One]) {
    let list: Vec<Value> = all
        .iter()
        .filter(|one| one.trouble.is_empty())
        .map(|one| json!({"id": one.id, "anime": one.anime, "part": one.part.to_string_lossy()}))
        .collect();
    let part = file.with_extension("tmp");
    if std::fs::write(&part, Value::from(list).to_string())
        .and_then(|()| std::fs::rename(&part, file))
        .is_err()
    {
        crate::log::write("what is being kept wasn't written down");
    }
}

impl Worker {
    fn work(&self) {
        loop {
            let one = {
                let mut all = self.list.all.lock().unwrap();
                loop {
                    match all.iter().find(|one| one.trouble.is_empty()) {
                        Some(one) => break one.clone(),
                        None => all = self.list.more.wait(all).unwrap(),
                    }
                }
            };
            let end = self.fetch(&one);
            let mut all = self.list.all.lock().unwrap();
            match end {
                End::Done | End::Dropped => all.retain(|other| other.id != one.id),
                End::Never(why) => {
                    crate::log::write(&format!("a copy from the nas was given up: {why}"));
                    all.iter_mut()
                        .filter(|other| other.id == one.id)
                        .for_each(|other| other.trouble = why.clone());
                }
                End::Later(why) => {
                    crate::log::write(&format!("a copy from the nas waits: {why}"));
                    drop(all);
                    std::thread::sleep(AGAIN);
                    continue;
                }
            }
            save(&self.file, &all);
            self.post.send(Note::Keeping(all.clone()));
        }
    }

    fn wanted(&self, id: &str) -> bool {
        self.list.all.lock().unwrap().iter().any(|one| one.id == id)
    }

    fn fetch(&self, one: &One) -> End {
        let Some(link) = nas::link() else {
            return End::Later("the nas can't be reached".into());
        };
        let item: Value = match link
            .jellyfin
            .get(&format!(
                "/Items/{}?userId={}&fields=Path,MediaSources",
                one.id, link.user
            ))
            .map(|answer| serde_json::from_slice(&answer))
        {
            Ok(Ok(item)) => item,
            Ok(Err(why)) => return End::Later(why.to_string()),
            Err(why) if why.contains("404") => return End::Never("It isn't on the NAS any more.".into()),
            Err(why) => return End::Later(why),
        };
        let source = &item["MediaSources"][0];
        let (Some(size), Some(version), Some(place)) = (
            source["Size"].as_u64(),
            source["Id"].as_str(),
            nas::kept_place(&item, one.anime),
        ) else {
            return End::Never("The NAS doesn't say where this video is.".into());
        };
        let Some(root) = self.root(&place, size) else {
            return End::Never(format!(
                "There isn't enough room on this PC. It needs {:.0} GB.",
                size as f64 / (1u64 << 30) as f64 + 0.5
            ));
        };
        let goal = root.join(place);
        let part = part_of(&goal);
        let Some(folder) = goal.parent() else {
            return End::Never("There is no folder for it.".into());
        };
        if let Err(why) = std::fs::create_dir_all(folder) {
            return End::Never(format!("The folder for it couldn't be made: {why}"));
        }
        {
            let mut all = self.list.all.lock().unwrap();
            all.iter_mut()
                .filter(|other| other.id == one.id)
                .for_each(|other| other.part = part.clone());
            save(&self.file, &all);
        }
        if !goal.exists() {
            match self.copy(&link, one, version, &part, size) {
                Ok(true) => {}
                Ok(false) => {
                    let _ = std::fs::remove_file(&part);
                    tidy(folder, &root);
                    return End::Dropped;
                }
                Err(why) => return End::Later(why),
            }
            // subtitles come first: the library takes the video in as soon as it has its name
            self.subtitles(&link, &one.id, &goal);
            if let Err(why) = std::fs::rename(&part, &goal) {
                return End::Later(why.to_string());
            }
        }
        crate::log::write(&format!("kept {} on this pc", goal.display()));
        self.post.send(Note::Kept {
            root,
            path: goal,
            id: one.id.clone(),
        });
        End::Done
    }

    /// false: it isn't wanted any more
    fn copy(&self, link: &nas::Link, one: &One, version: &str, part: &Path, size: u64) -> Result<bool, String> {
        let mut have = std::fs::metadata(part).map(|about| about.len()).unwrap_or(0);
        if have > size {
            have = 0; // another version than the one it was begun with
        }
        let text = |why: std::io::Error| why.to_string();
        let mut file = File::options()
            .create(true)
            .write(true)
            .truncate(false)
            .open(part)
            .map_err(text)?;
        file.set_len(have)
            .and_then(|()| file.seek(SeekFrom::Start(have)))
            .map_err(text)?;
        let mut told = Instant::now() - TELL;
        let mut wanted = true;
        while have < size {
            let before = have;
            let mut begins = true;
            let answer = link.jellyfin.stream(
                &format!("/Videos/{}/stream?static=true&mediaSourceId={version}", one.id),
                have,
                &mut |status, bytes| {
                    if !(200..300).contains(&status) {
                        return Ok(()); // the words of a refusal are no part of the film
                    }
                    if std::mem::take(&mut begins) && have > 0 && status == 200 {
                        // it started over from the beginning, so this does too
                        have = 0;
                        file.set_len(0).and_then(|()| file.rewind()).map_err(text)?;
                    }
                    file.write_all(bytes).map_err(text)?;
                    have += bytes.len() as u64;
                    if told.elapsed() >= TELL {
                        told = Instant::now();
                        wanted = self.wanted(&one.id);
                        if !wanted {
                            return Err("not wanted any more".into());
                        }
                        self.progress(&one.id, have as f32 / size as f32);
                    }
                    Ok(())
                },
            );
            if !wanted {
                return Ok(false);
            }
            match answer {
                Ok(()) if have != size => return Err(format!("{have} of {size} bytes arrived")),
                // the connection was cut on the way, and the rest is asked for at once
                Err(why) if have > before => {
                    crate::log::write(&format!("a copy from the nas goes on at {have} of {size} bytes: {why}"));
                    std::thread::sleep(TELL);
                }
                answer => answer?,
            }
        }
        file.sync_all().map_err(text)?;
        Ok(self.wanted(&one.id))
    }

    fn progress(&self, id: &str, share: f32) {
        let mut all = self.list.all.lock().unwrap();
        all.iter_mut()
            .filter(|one| one.id == id)
            .for_each(|one| one.share = share);
        self.post.send(Note::Keeping(all.clone()));
    }

    fn subtitles(&self, link: &nas::Link, id: &str, goal: &Path) {
        for (n, (place, _, language)) in nas::words(link, id).unwrap_or_default().into_iter().enumerate() {
            let Some(path) = place.strip_prefix(&link.jellyfin.address) else {
                continue;
            };
            let Ok(words) = link.jellyfin.get(path) else { continue };
            let ending = path.rsplit('.').next().unwrap_or("srt");
            let language = nas::safe_name(if language.is_empty() { "und" } else { &language });
            // two in one language would overwrite each other
            let count = if n == 0 { String::new() } else { format!(".{}", n + 1) };
            // the film plays without
            let _ = std::fs::write(goal.with_extension(format!("{language}{count}.{ending}")), words);
        }
    }

    /// the folder for kept videos: the person's own videos, or the disk with the most room when they don't fit there
    fn root(&self, place: &Path, size: u64) -> Option<PathBuf> {
        let own = self
            .list
            .chosen
            .lock()
            .unwrap()
            .clone()
            .into_iter()
            .chain(std::env::var_os("USERPROFILE").map(|home| PathBuf::from(home).join("Videos").join("Atlas")));
        let mut disks: Vec<PathBuf> = ('C'..='Z')
            .map(|letter| PathBuf::from(format!("{letter}:\\")))
            .filter(|disk| space::is_fixed(disk))
            .collect();
        disks.sort_by_key(|disk| std::cmp::Reverse(space::free_space(disk)));
        let all: Vec<PathBuf> = own.chain(disks.into_iter().map(|disk| disk.join("Atlas"))).collect();
        // one that was begun stays where it is
        let begun = all
            .iter()
            .find(|root| root.join(place).exists() || part_of(&root.join(place)).exists());
        let have = |root: &Path| {
            std::fs::metadata(part_of(&root.join(place)))
                .map(|about| about.len())
                .unwrap_or(0)
        };
        let fits = |root: &&PathBuf| {
            let disk = root.ancestors().find(|folder| folder.exists());
            disk.is_some_and(|disk| space::free_space(disk) + have(root) > size + SPARE)
        };
        begun.filter(fits).or_else(|| all.iter().find(fits)).cloned()
    }
}

/// no video by its name, so nothing takes it for one before it is whole
fn part_of(goal: &Path) -> PathBuf {
    let mut name = goal.file_name().unwrap_or_default().to_os_string();
    name.push(".part");
    goal.with_file_name(name)
}

/// removes the folders that were made for something that didn't come. one with anything in it stays
fn tidy(folder: &Path, root: &Path) {
    for folder in folder
        .ancestors()
        .take_while(|folder| *folder != root && folder.starts_with(root))
    {
        if std::fs::remove_dir(folder).is_err() {
            return;
        }
    }
}
