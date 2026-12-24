//! making room: titles that are deleted, by hand or after they were watched, and watched ones that are made smaller
use super::App;
use super::messages::Note;
use crate::get::Order;
use crate::gone::Gone;
use crate::library::Kind;
use crate::space::{self, Candidate};
use std::path::PathBuf;

/// a file, and what to tell the download programs once it is gone
type Going = (PathBuf, Gone);

impl App {
    /// hands over what was watched, when this is on; `changed`: it was just turned on or off
    pub(super) fn save_space(&self, changed: bool) {
        let on = self.settings.flag("save_space", false);
        if !on && !changed {
            return;
        }
        let watched = self
            .library
            .items
            .iter()
            .enumerate()
            .filter(|(_, item)| !item.missing && !item.path.is_empty() && item.kind != Kind::Series);
        let watched = watched.filter_map(|(index, item)| {
            let seen = self.library.watched(index);
            let name = if item.kind == Kind::Episode {
                format!("{}, season {} episode {}", item.series_name, item.season, item.episode)
            } else {
                item.name.clone()
            };
            seen.played.then(|| Candidate {
                path: item.path.clone().into(),
                name,
                last_played: seen.last_played,
            })
        });
        self.saver.set(on.then(|| watched.collect()));
    }

    /// the videos of a film or a whole show
    pub(super) fn files(&self, title: usize) -> Vec<PathBuf> {
        let item = &self.library.items[title];
        let paths = if item.kind == Kind::Series {
            self.library
                .episodes(title)
                .iter()
                .map(|one| &self.library.items[*one].path)
                .collect()
        } else {
            vec![&item.path]
        };
        paths
            .into_iter()
            .filter(|path| !path.is_empty())
            .map(PathBuf::from)
            .collect()
    }

    /// on a thread of its own, because a large file on a slow disk takes a while. `asked`: somebody waits for it
    pub(super) fn delete(&self, going: Vec<Going>, asked: bool) {
        let (post, orders) = (self.post.clone(), self.orders.clone());
        std::thread::spawn(move || {
            let mut trouble = None;
            let mut told: Vec<Gone> = Vec::new();
            for (file, gone) in going {
                match space::delete(&file) {
                    Ok(()) => {
                        crate::log::write(&format!("deleted {}", file.display()));
                        // a show is told about once, not for every episode
                        let folder =
                            |gone: &Gone| crate::scan::title_folder(std::path::Path::new(&gone.path)).to_path_buf();
                        if !told
                            .iter()
                            .any(|one| !gone.film && gone.part.is_none() && folder(one) == folder(&gone))
                        {
                            let _ = orders.send(Order::Gone(gone.clone()));
                            told.push(gone);
                        }
                    }
                    Err(why) => {
                        crate::log::write(&format!("{} wasn't deleted: {why}", file.display()));
                        trouble = Some(file).filter(|_| asked);
                    }
                }
            }
            post.send(Note::Deleted(trouble));
        });
    }

    /// takes away what was watched to its end more than a day ago, when that is wanted
    pub(super) fn tidy(&self) {
        if !self.settings.flag("delete_watched", false) {
            return;
        }
        let since = self.settings.number("delete_watched_since", f64::MAX);
        let going: Vec<Going> = self
            .library
            .items
            .iter()
            .enumerate()
            .filter(|(index, item)| {
                let seen = self.library.watched(*index);
                let playing = self.player.as_ref().is_some_and(|player| player.item == *index);
                let here = !item.missing && item.kind != Kind::Series && std::path::Path::new(&item.path).is_file();
                here && !playing && space::is_done(seen, since, crate::library::now())
            })
            .map(|(_, item)| {
                let part = (item.kind == Kind::Episode).then_some((item.season, item.episode));
                (
                    PathBuf::from(&item.path),
                    Gone {
                        film: part.is_none(),
                        path: item.path.clone(),
                        part,
                        ..Gone::default()
                    },
                )
            })
            .collect();
        if !going.is_empty() {
            self.delete(going, false);
        }
    }
}
