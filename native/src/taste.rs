//! what to suggest: titles that share something with what was watched lately and, above all, finished
//! it only looks at the library on this pc and sends nothing anywhere
use crate::library::{Kind, Library, now};
use std::collections::HashMap;

/// after this many days a watched title counts half as much
const HALF_LIFE: f64 = 60.0;
const DAY: f64 = 86_400.0;

pub struct Taste {
    liked: HashMap<String, f64>,
    /// genres half the library has say little; rare ones say a lot
    telling: HashMap<String, f64>,
    /// suggestions change from day to day
    day: u64,
}

impl Taste {
    pub fn of(library: &Library) -> Self {
        Self::on(library, (now() / DAY) as u64)
    }

    pub fn on(library: &Library, day: u64) -> Self {
        let titles: Vec<usize> = (0..library.items.len())
            .filter(|i| library.items[*i].kind != Kind::Episode && !library.items[*i].missing)
            .collect();
        let mut counts: HashMap<String, f64> = HashMap::new();
        for title in &titles {
            for genre in &library.items[*title].genres {
                *counts.entry(genre.clone()).or_default() += 1.0;
            }
        }
        let all = titles.len() as f64;
        let telling: HashMap<String, f64> = counts
            .into_iter()
            .map(|(genre, n)| (genre, (1.0 + all / n).ln()))
            .collect();
        let mut liked: HashMap<String, f64> = HashMap::new();
        for title in titles {
            let weight = interest(library, title);
            for genre in &library.items[title].genres {
                *liked.entry(genre.clone()).or_default() += weight;
            }
        }
        let most = liked
            .values()
            .fold(0.0f64, |most, v| most.max(v.abs()))
            .max(f64::MIN_POSITIVE);
        liked.values_mut().for_each(|v| *v /= most);
        Self { liked, telling, day }
    }

    /// how well a title fits, from about -1 to 1
    fn fit(&self, library: &Library, title: usize) -> f64 {
        let genres = &library.items[title].genres;
        let weight = |genre: &String| self.telling.get(genre).copied().unwrap_or(1.0);
        let total: f64 = genres.iter().map(weight).sum();
        if total == 0.0 {
            return 0.0;
        }
        genres
            .iter()
            .map(|g| self.liked.get(g).copied().unwrap_or(0.0) * weight(g))
            .sum::<f64>()
            / total
    }

    /// how much of a guess a title on this pc is: how well it fits, and a little chance
    pub fn rank(&self, library: &Library, title: usize) -> f64 {
        self.fit(library, title) + 0.25 * self.today(&library.items[title].id)
    }

    /// how much of what two titles are they are both, from 0 to 1
    pub fn alike(&self, library: &Library, one: usize, other: usize) -> f64 {
        let (one, other) = (&library.items[one].genres, &library.items[other].genres);
        let weigh = |genres: &mut dyn Iterator<Item = &String>| -> f64 {
            genres
                .map(|genre| self.telling.get(genre).copied().unwrap_or(1.0))
                .sum()
        };
        let shared = weigh(&mut one.iter().filter(|genre| other.contains(genre)));
        let all = weigh(&mut one.iter()) + weigh(&mut other.iter()) - shared;
        if all > 0.0 { shared / all } else { 0.0 }
    }

    /// a number from 0 to 1 that changes daily, so the suggestions don't look the same for weeks
    fn today(&self, id: &str) -> f64 {
        let hash = id
            .bytes()
            .chain(self.day.to_le_bytes())
            .fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
                (h ^ b as u64).wrapping_mul(0x100_0000_01b3)
            });
        (hash >> 32) as f64 / u32::MAX as f64
    }

    /// which of these are worth getting, best fit first; a well-liked one is worth more than one nobody rated
    pub fn beyond(&self, library: &Library, titles: Vec<usize>) -> Vec<usize> {
        let mut found: Vec<(f64, usize)> = titles
            .into_iter()
            .filter(|i| library.items[*i].missing && !library.items[*i].overview.is_empty())
            .map(|i| {
                (
                    self.fit(library, i) + library.items[i].rating / 20.0 + 0.25 * self.today(&library.items[i].id),
                    i,
                )
            })
            .collect();
        found.sort_by(|a, b| b.0.total_cmp(&a.0));
        found.into_iter().map(|(_, title)| title).collect()
    }

    /// the genres this person likes most
    pub fn favourites(&self, limit: usize) -> Vec<String> {
        let mut liked: Vec<(&String, f64)> = self
            .liked
            .iter()
            .filter(|(_, v)| **v > 0.0)
            .map(|(genre, v)| (genre, *v))
            .collect();
        liked.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(b.0)));
        liked.into_iter().take(limit).map(|(genre, _)| genre.clone()).collect()
    }

    /// what goes with this title: alike first, then the person's taste, and seen titles last
    pub fn beside(&self, library: &Library, title: usize, limit: usize) -> Vec<usize> {
        let this = &library.items[title];
        let mut found: Vec<(f64, usize)> = Vec::new();
        for (i, other) in library.items.iter().enumerate() {
            if other.kind == Kind::Episode || i == title {
                continue;
            }
            let weight = |genre: &String| self.telling.get(genre).copied().unwrap_or(1.0);
            let shared: f64 = other
                .genres
                .iter()
                .filter(|g| this.genres.contains(g))
                .map(weight)
                .sum();
            let own: f64 = this.genres.iter().map(weight).sum::<f64>().max(1.0);
            let mut score = shared / own + 0.4 * self.fit(library, i) + 0.1 * self.today(&other.id);
            score += if other.anime == this.anime { 0.2 } else { 0.0 };
            score += if other.kind == this.kind { 0.1 } else { 0.0 };
            // "dune" and "dune: part two" belong together whatever their genres say
            score += if same_name(&this.name, &other.name) { 2.0 } else { 0.0 };
            score -= if other.missing { 0.35 } else { 0.0 }; // what can be watched now comes first
            score -= if interest(library, i) == 0.0 { 0.0 } else { 0.5 };
            found.push((score, i));
        }
        found.sort_by(|a, b| b.0.total_cmp(&a.0));
        found.into_iter().take(limit).map(|(_, i)| i).collect()
    }
}

/// how much watching says about liking: finished counts, more episodes count more, given up early counts against
pub fn interest(library: &Library, title: usize) -> f64 {
    let one = |i: usize| {
        let watched = library.watched(i);
        let days = ((now() - watched.last_played) / DAY).max(0.0);
        let share = watched.position / library.items[i].runtime.max(1.0);
        let value = if watched.played {
            1.0
        } else if share <= 0.0 {
            0.0
        } else if share < 0.15 && days > 14.0 {
            -0.5
        } else {
            share
        };
        (value, 0.5f64.powf(days / HALF_LIFE))
    };
    if library.items[title].kind == Kind::Movie {
        let (value, fresh) = one(title);
        return value * fresh;
    }
    let episodes: Vec<(f64, f64)> = library
        .episodes(title)
        .iter()
        .map(|e| one(*e))
        .filter(|(value, _)| *value != 0.0)
        .collect();
    let total: f64 = episodes.iter().map(|(value, _)| value).sum();
    let fresh = episodes.iter().map(|(_, fresh)| *fresh).fold(0.0, f64::max);
    total.signum() * (1.0 + total.abs()).ln() * fresh
}

fn same_name(a: &str, b: &str) -> bool {
    let stem = |name: &str| {
        name.to_lowercase()
            .split([':', '('])
            .next()
            .unwrap_or_default()
            .trim_end_matches(|c: char| c.is_numeric() || c == ' ')
            .to_string()
    };
    let (a, b) = (stem(a), stem(b));
    a.len() > 2 && a == b
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::Item;

    fn film(id: &str, genres: &[&str]) -> Item {
        let genres = genres.iter().map(|g| g.to_string()).collect();
        Item {
            id: id.into(),
            name: id.into(),
            sort_name: id.into(),
            runtime: 1000.0,
            genres,
            ..Item::default()
        }
    }

    #[test]
    fn what_is_like_the_finished_ones_ranks_first() {
        let films = vec![
            film("alien", &["horror"]),
            film("heat", &["crime"]),
            film("saw", &["horror"]),
            film("up", &["family"]),
        ];
        let mut library = Library::with(films);
        library.save_position(library.find("alien").unwrap(), 990.0, 1000.0);
        let taste = Taste::of(&library);
        let rank = |id: &str| taste.rank(&library, library.find(id).unwrap());
        assert!(rank("saw") > rank("heat") && rank("saw") > rank("up"));
        let alike = |a: &str, b: &str| taste.alike(&library, library.find(a).unwrap(), library.find(b).unwrap());
        assert_eq!((alike("alien", "saw"), alike("alien", "up")), (1.0, 0.0));
    }

    #[test]
    fn parts_of_a_series_of_films_stay_together() {
        assert!(same_name("Dune", "Dune: Part Two"));
        assert!(same_name("Toy Story", "Toy Story 3"));
        assert!(!same_name("Fury", "Fight Club"));
    }
}
