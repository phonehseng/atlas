//! the rows of the first page that come from the person's own library, so nobody has to open a tab to see what is there
//! the page of the nas builds the same ones in server/web/library.js, and test/home-rows.json holds both to one result
use crate::library::{Kind, Library, Shelf};
use crate::taste::Taste;
use std::collections::{HashMap, HashSet};

/// more than that nobody scrolls through sideways, and each of the tabs has everything
const LONGEST: usize = 20;
/// a row with fewer looks like something went wrong
const FEWEST: usize = 4;
/// a library with fewer titles than this is one row
const SMALL: usize = 12;
/// the newest take at most this part of the library, so there is something new left for the rows below
const SHARE: usize = 3;
const MOST_BECAUSE: usize = 2;
const MOST_GENRES: usize = 4;
/// how much of two titles' genres has to be the same for one to be shown because of the other
const ALIKE: f64 = 0.5;
/// the next film of a series somebody began is a better guess than any genre
const SEQUEL: f64 = 0.5;

/// the first row, if there is something to go on with
pub const CONTINUE: &str = "Continue watching";

pub struct Row {
    pub name: String,
    pub titles: Vec<usize>,
    /// a film stands for its whole series
    pub piled: bool,
}

/// one place in a row: a show, a film, or all films of a series
struct Entry {
    /// what stands for it: the first of the films
    front: usize,
    score: f64,
    /// nothing of it is left to see
    watched: bool,
}

/// everything there is to show, best first. a title that is in one row already only comes back where a row has nothing
/// else, at its end
pub fn build(library: &Library, taste: &Taste) -> Vec<Row> {
    let going = library.carry_on(LONGEST);
    let mut shown: HashSet<usize> = going.iter().map(|title| front(library, *title)).collect();
    let mut entries = entries(library, taste);
    entries.sort_by(|a, b| a.watched.cmp(&b.watched).then(b.score.total_cmp(&a.score)));

    let mut rows = Vec::new();
    if !going.is_empty() {
        rows.push(Row {
            name: CONTINUE.into(),
            titles: going,
            piled: false,
        });
    }
    if entries.len() < SMALL {
        if entries.iter().any(|entry| !shown.contains(&entry.front)) {
            rows.push(row("Your library", new_first(&entries, &shown)));
        }
        return rows;
    }

    let lead = (entries.len() / SHARE).min(LONGEST);
    // this one says when something came, so it is complete whatever the others show
    let mut newest = library.folded(&library.newest(usize::MAX));
    newest.truncate(lead);
    shown.extend(&newest);
    rows.push(row("Recently added", newest));

    for (name, shelf) in [
        ("Movies", Shelf::Movies),
        ("Shows", Shelf::Shows),
        ("Anime", Shelf::Anime),
    ] {
        let on_it: HashSet<usize> = library.shelf(shelf).into_iter().collect();
        let mut list = new_first(entries.iter().filter(|entry| on_it.contains(&entry.front)), &shown);
        list.truncate(LONGEST);
        add(&mut rows, &mut shown, name, list);
    }
    genres(library, taste, &entries, &mut rows, &mut shown);
    rows
}

fn row(name: &str, titles: Vec<usize>) -> Row {
    Row {
        name: name.into(),
        titles,
        piled: true,
    }
}

/// true when there was enough for a row
fn add(rows: &mut Vec<Row>, shown: &mut HashSet<usize>, name: &str, titles: Vec<usize>) -> bool {
    let enough = titles.len() >= FEWEST;
    if enough {
        shown.extend(&titles);
        rows.push(row(name, titles));
    }
    enough
}

/// what no other row has, then what one has already, and what was seen last
fn new_first<'a>(entries: impl IntoIterator<Item = &'a Entry>, shown: &HashSet<usize>) -> Vec<usize> {
    let mut list: Vec<&Entry> = entries.into_iter().collect();
    list.sort_by_key(|entry| (entry.watched, shown.contains(&entry.front)));
    list.iter().map(|entry| entry.front).collect()
}

/// what to get: what fits somebody best, and what is like the ones they finished last. only titles that aren't here, as
/// nobody needs to be told about what they have
pub fn offers(library: &Library, taste: &Taste, feed: &[usize]) -> Vec<Row> {
    let mut left: Vec<usize> = feed
        .iter()
        .copied()
        .filter(|title| library.items[*title].missing)
        .collect();
    let rest = left.split_off(left.len().min(LONGEST));
    if left.len() < FEWEST {
        return Vec::new();
    }
    let mut rows = vec![Row {
        name: "You might like".into(),
        titles: left,
        piled: false,
    }];
    because(library, taste, rest, &mut rows);
    rows
}

fn because(library: &Library, taste: &Taste, mut left: Vec<usize>, rows: &mut Vec<Row>) {
    let mut reasons: Vec<(f64, usize)> = (0..library.items.len())
        .filter(|title| library.items[*title].kind != Kind::Episode && !library.items[*title].missing)
        .filter_map(|title| Some((library.finished(title)?, title)))
        .collect();
    reasons.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut used = HashSet::new();
    for (_, reason) in reasons.into_iter().take(LONGEST) {
        // two films of one series would give the same row twice
        if used.len() == MOST_BECAUSE || used.contains(&front(library, reason)) {
            continue;
        }
        let like = |title: &usize| {
            library.items[*title].anime == library.items[reason].anime && taste.alike(library, reason, *title) >= ALIKE
        };
        let titles: Vec<usize> = left.iter().copied().filter(like).take(LONGEST).collect();
        if titles.len() >= FEWEST {
            left.retain(|title| !titles.contains(title));
            used.insert(front(library, reason));
            rows.push(Row {
                name: format!("Because you watched {}", library.items[reason].name),
                titles,
                piled: false,
            });
        }
    }
}

/// what is left, by the genres somebody likes and then by the ones there is most of
fn genres(library: &Library, taste: &Taste, entries: &[Entry], rows: &mut Vec<Row>, shown: &mut HashSet<usize>) {
    let mut counts: HashMap<&String, usize> = HashMap::new();
    for entry in entries {
        for genre in &library.items[entry.front].genres {
            *counts.entry(genre).or_default() += 1;
        }
    }
    let mut common: Vec<(&String, usize)> = counts.into_iter().collect();
    common.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    let mut names = taste.favourites(usize::MAX);
    for (genre, _) in common {
        if !names.contains(genre) {
            names.push(genre.clone());
        }
    }
    let mut made = 0;
    // anime has a row of its own already
    for genre in names.iter().filter(|genre| *genre != "Anime") {
        if made == MOST_GENRES {
            break;
        }
        let list = entries
            .iter()
            .filter(|entry| !entry.watched && !shown.contains(&entry.front))
            .filter(|entry| library.items[entry.front].genres.contains(genre))
            .map(|entry| entry.front)
            .take(LONGEST)
            .collect();
        made += usize::from(add(rows, shown, genre, list));
    }
}

fn entries(library: &Library, taste: &Taste) -> Vec<Entry> {
    let all: Vec<usize> = [Shelf::Movies, Shelf::Shows, Shelf::Anime]
        .into_iter()
        .flat_map(|shelf| library.shelf(shelf))
        .collect();
    library
        .folded(&all)
        .into_iter()
        .map(|front| {
            if library.items[front].kind == Kind::Series {
                return Entry {
                    front,
                    score: taste.rank(library, front),
                    watched: library.is_seen(front),
                };
            }
            let films = match library.set(&library.items[front].set) {
                [] => &[front],
                films => films,
            };
            let left = films.iter().copied().find(|film| !library.is_seen(*film));
            let next = left.unwrap_or(front);
            let begun = films.iter().any(|film| library.is_seen(*film));
            Entry {
                front,
                score: taste.rank(library, next) + if begun { SEQUEL } else { 0.0 },
                watched: left.is_none(),
            }
        })
        .collect()
}

/// what stands for a title in a row: its show, or the first film of its series
fn front(library: &Library, title: usize) -> usize {
    let item = &library.items[title];
    match library.set(&item.set) {
        [first, _, ..] => *first,
        _ => library.find(&item.series_id).unwrap_or(title),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::{Item, Watched, now};
    use serde_json::{Value, json};

    const DAY: f64 = 86_400.0;

    /// the library a list of titles stands for, as test/home-rows.json writes them
    fn library(titles: &[Value]) -> Library {
        let ago = |days: &Value| now() - days.as_f64().unwrap_or(0.0) * DAY;
        let text = |value: &Value| value.as_str().unwrap_or_default().to_string();
        let mut items = Vec::new();
        let mut watched = Vec::new();
        let mut see = |id: String, position: f64, last_played: f64| {
            watched.push((
                id,
                Watched {
                    played: position == 0.0,
                    position,
                    last_played,
                    play_count: 1,
                },
            ));
        };
        for (place, title) in titles.iter().enumerate() {
            let id = text(&title["id"]);
            let film = title["kind"] == "movie";
            items.push(Item {
                id: id.clone(),
                kind: if film { Kind::Movie } else { Kind::Series },
                anime: title["anime"] == true,
                name: text(&title["name"]),
                sort_name: format!("{place:04}"),
                year: title["year"].as_i64().unwrap_or(0),
                genres: title["genres"].as_array().into_iter().flatten().map(text).collect(),
                set: text(&title["set"]),
                runtime: 1000.0,
                added: ago(&title["added"]),
                ..Item::default()
            });
            if film && !title["seen"].is_null() {
                see(id.clone(), 0.0, ago(&title["seen"]));
            }
            if let Some(share) = title["at"][0].as_f64() {
                see(id.clone(), share * 1000.0, ago(&title["at"][1]));
            }
            for number in 1..=title["episodes"].as_i64().unwrap_or(0) {
                items.push(Item {
                    id: format!("{id}:{number}"),
                    kind: Kind::Episode,
                    sort_name: format!("{place:04}"),
                    series_id: id.clone(),
                    season: 1,
                    episode: number,
                    runtime: 1000.0,
                    added: ago(&title["added"]),
                    ..Item::default()
                });
            }
            if !film {
                for one in title["seen"].as_array().into_iter().flatten() {
                    see(format!("{id}:{}", one[0]), 0.0, ago(&one[1]));
                }
            }
        }
        Library::with_watched(items, watched)
    }

    /// the names of the rows, and the ids in them
    fn told(library: &Library, day: u64) -> Vec<(String, Vec<String>)> {
        build(library, &Taste::on(library, day))
            .into_iter()
            .map(|row| {
                let ids = row
                    .titles
                    .iter()
                    .map(|title| library.items[*title].id.clone())
                    .collect();
                (row.name, ids)
            })
            .collect()
    }

    fn films(count: usize) -> Vec<Value> {
        (0..count)
            .map(|n| json!({"id": format!("f{n}"), "kind": "movie", "name": format!("Film {n}"), "added": n}))
            .collect()
    }

    #[test]
    fn both_versions_of_atlas_make_the_same_rows() {
        let file: Value = serde_json::from_str(include_str!("../../test/home-rows.json")).unwrap();
        let rows = told(
            &library(file["titles"].as_array().unwrap()),
            file["day"].as_u64().unwrap(),
        );
        let lines: Vec<String> = rows.iter().map(|row| json!(row).to_string()).collect();
        let wanted: Vec<String> = file["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row.to_string())
            .collect();
        assert!(lines == wanted, "now they are\n{}", lines.join(",\n"));
    }

    #[test]
    fn nothing_and_next_to_nothing_look_right() {
        assert!(told(&library(&[]), 1).is_empty());
        let names = |titles: &[Value]| {
            told(&library(titles), 1)
                .into_iter()
                .map(|row| (row.0, row.1.len()))
                .collect::<Vec<_>>()
        };
        assert_eq!(names(&films(3)), [("Your library".to_string(), 3)]);
        // the only show there is, is being watched: once is enough
        let show = json!({"id": "s", "kind": "series", "name": "Show", "episodes": 3, "seen": [[1, 1]]});
        assert_eq!(names(&[show]), [("Continue watching".to_string(), 1)]);
    }

    #[test]
    fn a_large_library_repeats_little_and_keeps_seen_titles_for_the_end() {
        let mut titles = films(400);
        for (n, title) in titles.iter_mut().enumerate() {
            let genre = ["Drama", "Crime", "Comedy", "War", "Horror"][n % 5];
            title["genres"] = json!([genre]);
            if n % 4 == 0 {
                title["seen"] = json!(n + 1);
            }
        }
        let library = library(&titles);
        let rows = told(&library, 7);
        let mut places: HashMap<&String, usize> = HashMap::new();
        for (name, ids) in &rows {
            assert_eq!(ids.iter().collect::<HashSet<_>>().len(), ids.len(), "{name}");
            assert!((FEWEST..=LONGEST).contains(&ids.len()), "{name}");
            // the newest are the newest, seen or not
            if name != "Recently added" {
                assert!(
                    ids.iter().all(|id| !library.is_seen(library.find(id).unwrap())),
                    "{name}"
                );
                ids.iter().for_each(|id| *places.entry(id).or_default() += 1);
            }
        }
        assert!(places.values().all(|times| *times == 1));
        assert_eq!(rows[0].0, "Recently added");
    }

    #[test]
    fn only_what_is_not_here_is_offered() {
        let mut titles = films(20);
        for title in &mut titles {
            title["genres"] = json!(["Horror"]);
        }
        titles[3]["seen"] = 1.into();
        let mut library = library(&titles);
        let here = library.items.len();
        let elsewhere = |n: usize| Item {
            id: format!("tt{n}"),
            name: format!("Elsewhere {n}"),
            genres: vec![if n % 2 == 0 { "Horror" } else { "Comedy" }.into()],
            missing: true,
            ..Item::default()
        };
        library.add_missing((0..60).map(elsewhere).collect());
        let feed: Vec<usize> = (0..library.items.len()).collect(); // one that came in the meantime is still in the feed
        let rows = offers(&library, &Taste::on(&library, 1), &feed);
        let names: Vec<&str> = rows.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(names, ["You might like", "Because you watched Film 3"]);
        let all: Vec<usize> = rows.iter().flat_map(|row| row.titles.clone()).collect();
        assert!(all.iter().all(|title| *title >= here && library.items[*title].missing));
        assert_eq!(all.iter().collect::<HashSet<_>>().len(), all.len());
        assert!(
            rows[1]
                .titles
                .iter()
                .all(|title| library.items[*title].genres == ["Horror"])
        );
        // two or three would look like something went wrong
        assert!(offers(&library, &Taste::on(&library, 1), &feed[..here + 3]).is_empty());
    }

    #[test]
    fn what_is_not_here_is_in_no_row() {
        let mut library = library(&films(20));
        library.add_missing(vec![Item {
            id: "tt1".into(),
            name: "Elsewhere".into(),
            missing: true,
            ..Item::default()
        }]);
        assert!(told(&library, 1).iter().all(|row| !row.1.contains(&"tt1".to_string())));
    }
}
