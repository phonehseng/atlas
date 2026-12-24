// what jellyfin's answers mean for atlas: which titles are really there and what they are called. it touches neither the
// page nor the network, so test/library.test.js can try it without a browser
"use strict";

/** words only the name of a file or its folder has. "web" and "extended" are missing, because titles have them too */
const MARKS = /\b(?:2160p|1080p|720p|576p|480p|x26[45]|h\.?26[45]|hevc|10bit|blu-?ray|bdrip|brrip|web-?dl|webrip|dvdrip)\b/i;

/** jellyfin calls a title it doesn't recognise like its folder. the title is in there, between who shared it and how sharp it is */
function cleanName(name) {
  if (!MARKS.test(name || "")) return name;
  let clean = name.replace(/\[[^\]]*\]|\{[^}]*\}/g, " ");
  // the last year counts: "2001 a space odyssey 1968"
  const year = [...clean.matchAll(/[ ._(](?:19|20)\d\d(?=$|[ ._)])/g)].filter((found) => found.index > 0).at(-1);
  if (year) clean = clean.slice(0, year.index);
  clean = clean.replace(/\([^)]*\)/g, " ");
  clean = clean.replace(/[ ._-](?:4k|uhd|remux|web|hdtv|proper|repack|extended|unrated|multi)\b.*$/i, "");
  const mark = clean.search(MARKS);
  if (mark >= 0) clean = clean.slice(0, mark);
  clean = clean.replace(/[ ._-]+$/, "").replace(/[ ._-]+s\d{2}(?:-?s?\d{2})?$/i, "").trim();
  // dots stand for spaces only when there are no real ones
  if (!clean.includes(" ")) clean = clean.replace(/[._]/g, " ");
  return clean.replace(/\s+/g, " ").replace(/^[ ._,-]+|[ ._,-]+$/g, "") || name;
}

/** gives everything in an answer the name people know it by. an episode keeps its own */
function named(answer) {
  for (const item of [answer?.Items || answer].flat()) {
    if (item?.Type === "Movie" || item?.Type === "Series") item.Name = cleanName(item.Name);
    if (item?.SeriesName) item.SeriesName = cleanName(item.SeriesName);
  }
  return answer;
}

/** a folder that was left behind without a video in it is a show for jellyfin, but there is nothing to watch */
const playable = (item) => item.Type !== "Series" || item.RecursiveItemCount !== 0;

/** jellyfin has no kind for anime, but its tags or its japanese name say it */
const isAnime = (item) => {
  const has = (list, name) => (item[list] || []).some((one) => one.toLowerCase() === name);
  return has("Tags", "anime") || has("Genres", "anime") || (has("Genres", "animation") && /[\u3040-\u30ff\u4e00-\u9fff]/.test(item.OriginalTitle || ""));
};

/** the number of the film series something is part of, like all of harry potter */
const setOf = (item) => (item.Type === "Movie" && item.ProviderIds?.TmdbCollection) || "";

/** what to go on with: half-watched films, and for each show only the episode after the last one that was watched */
function goingOn(half, history, next) {
  const last = new Map(); // the show, and the episode of it that was watched last
  for (const one of history) if (one.UserData?.LastPlayedDate && !last.has(one.SeriesName)) last.set(one.SeriesName, one);
  const shows = [...last].map(([name, one]) => ({
    at: one.UserData.LastPlayedDate,
    item: one.UserData.PlaybackPositionTicks > 0 ? one : next.find((other) => other.SeriesName === name),
  }));
  const films = half.filter((one) => one.Type !== "Episode").map((item) => ({ at: item.UserData?.LastPlayedDate || "", item }));
  return [...films, ...shows].filter((one) => one.item).sort((a, b) => b.at.localeCompare(a.at)).map((one) => one.item);
}

const DAY = 864e5;
/** a number from 0 to 1 that changes daily, so the suggestions don't look the same for weeks */
function chance(id, day) {
  // 64 bits in two halves, as numbers here are only exact up to 53
  let high = 0xcbf29ce4, low = 0x84222325;
  const days = Array.from({ length: 8 }, (_, n) => Math.floor(day / 256 ** n) % 256);
  for (const byte of [...new TextEncoder().encode(id), ...days]) {
    const changed = (low ^ byte) >>> 0;
    const product = changed * 0x1b3;
    high = (high * 0x1b3 + Math.floor(product / 2 ** 32) + changed * 256) % 2 ** 32;
    low = product % 2 ** 32;
  }
  return high / 0xffffffff;
}

/** one word for one thing: databases write genres differently, and some put two together */
const genresOf = (item) => (item.Genres || []).flatMap((genre) => genre.split(" & ")).map((genre) => (/^science[ -]fiction$/i.test(genre) ? "Sci-Fi" : genre));

/** what somebody likes, from what they watched lately and, above all, finished. see native/src/taste.rs */
function tasteOf(titles, parts, day) {
  /** how much watching says about liking: finished counts, and given up early counts against */
  const said = (one) => {
    const seen = one.UserData || {};
    const days = Math.max(0, (Date.now() - (Date.parse(seen.LastPlayedDate) || 0)) / DAY);
    const share = (seen.PlayedPercentage || 0) / 100;
    const value = seen.Played ? 1 : share <= 0 ? 0 : share < 0.15 && days > 14 ? -0.5 : share;
    return { value, fresh: 0.5 ** (days / 60) };
  };
  const interests = new Map(titles.map((item) => {
    if (item.Type === "Movie") {
      const { value, fresh } = said(item);
      return [item.Id, value * fresh];
    }
    const episodes = (parts.get(item.Id) || []).map(said).filter((one) => one.value !== 0);
    const total = episodes.reduce((all, one) => all + one.value, 0);
    return [item.Id, Math.sign(total) * Math.log(1 + Math.abs(total)) * Math.max(0, ...episodes.map((one) => one.fresh))];
  }));
  const counts = new Map(), liked = new Map();
  for (const item of titles) {
    for (const genre of genresOf(item)) {
      counts.set(genre, (counts.get(genre) || 0) + 1);
      liked.set(genre, (liked.get(genre) || 0) + interests.get(item.Id));
    }
  }
  const most = Math.max(Number.MIN_VALUE, ...[...liked.values()].map(Math.abs));
  // genres half the library has say little; rare ones say a lot
  const weigh = (genres) => genres.reduce((all, genre) => all + Math.log(1 + titles.length / counts.get(genre)), 0);
  return {
    interest: (item) => interests.get(item.Id),
    rank: (item) => {
      const genres = genresOf(item), all = weigh(genres);
      const fit = all ? genres.reduce((sum, genre) => sum + (liked.get(genre) / most) * weigh([genre]), 0) / all : 0;
      return fit + 0.25 * chance(item.Id, day);
    },
    /** how much of what two titles are they are both, from 0 to 1 */
    alike: (one, other) => {
      const mine = genresOf(one), theirs = genresOf(other);
      const shared = weigh(mine.filter((genre) => theirs.includes(genre)));
      const all = weigh(mine) + weigh(theirs) - shared;
      return all > 0 ? shared / all : 0;
    },
    /** the genres they like, and then the ones there is most of */
    genres: () => {
      const by = (map) => [...map].sort((a, b) => b[1] - a[1] || (a[0] < b[0] ? -1 : 1)).map(([genre]) => genre);
      return [...new Set([...by(new Map([...liked].filter(([, value]) => value > 0))), ...by(counts)])];
    },
  };
}

/** the longest and the shortest a row can be, and how few titles make a library that is only one row */
const LONGEST = 20, FEWEST = 4, SMALL = 12;

/**
 * the rows of the first page that come from the library, best first: [{ name, items, piled }]. piled: a film stands for
 * its whole series. the windows version makes the same ones in native/src/rows.rs, where the reasons are written down,
 * and test/home-rows.json holds both to one result
 *
 * all: every film and show. history: the episodes watched last. next: the episodes that come after them. going: what
 * to go on with. latest: the ids jellyfin says are new, newest first
 */
function homeRows({ all, history = [], next = [], going = [], latest = [], day = Math.floor(Date.now() / DAY) }) {
  const parts = new Map(), sets = new Map();
  for (const one of history) parts.set(one.SeriesId, [...(parts.get(one.SeriesId) || []), one]);
  for (const film of all) if (setOf(film)) sets.set(setOf(film), [...(sets.get(setOf(film)) || []), film]);
  for (const films of sets.values()) films.sort((a, b) => (a.ProductionYear || 0) - (b.ProductionYear || 0));
  const taste = tasteOf(all, parts, day);
  const seen = (item) => Boolean(item.UserData?.Played);
  const filmsOf = (item) => sets.get(setOf(item)) || [item];
  const front = (item) => (item.Type === "Episode" ? item.SeriesId : filmsOf(item)[0].Id);
  const kinds = [(item) => item.Type === "Movie", (item) => item.Type === "Series" && !isAnime(item), (item) => item.Type === "Series" && isAnime(item)];

  const begun = going.slice(0, LONGEST);
  const inside = new Set(next.map((item) => item.SeriesId)); // shows somebody is in the middle of, however long ago
  const entries = kinds.flatMap((kind) => all.filter(kind)).filter((item) => front(item) === item.Id).map((item) => {
    const films = filmsOf(item), left = films.find((film) => !seen(film)), then = left || item;
    return { item, next: then, watched: !left, fresh: taste.interest(then) === 0 && !inside.has(item.Id),
      score: taste.rank(then) + (item.Type === "Movie" && films.some(seen) ? 0.5 : 0) };
  }).sort((a, b) => a.watched - b.watched || b.score - a.score);

  const shown = new Set(begun.map(front));
  const isNew = (entry) => !entry.watched && !shown.has(entry.item.Id);
  const newFirst = (some) => [...some].sort((a, b) => a.watched - b.watched || shown.has(a.item.Id) - shown.has(b.item.Id));
  const rows = begun.length ? [{ name: "Continue watching", items: begun, piled: false }] : [];
  const add = (name, some, piled = true) => {
    if (some.length < FEWEST) return false;
    for (const entry of some) shown.add(entry.item.Id);
    rows.push({ name, items: some.map((entry) => (piled ? entry.item : entry.next)), piled });
    return true;
  };
  if (entries.length < SMALL) {
    if (entries.some((entry) => !shown.has(entry.item.Id))) rows.push({ name: "Your library", items: newFirst(entries).map((entry) => entry.item), piled: true });
    return rows;
  }

  // the first rows only take a part of the library, so there is something new left for the ones below
  const lead = Math.min(LONGEST, Math.floor(entries.length / 3));
  add("What to watch next", entries.filter((entry) => entry.fresh && isNew(entry)).slice(0, lead), false);
  const places = new Map(entries.map((entry) => [entry.item.Id, entry]));
  const added = (item) => Math.max(Date.parse(item.DateCreated) || 0, Date.parse(item.DateLastMediaAdded) || 0);
  const known = new Map(all.map((item) => [item.Id, item]));
  const newest = [...latest.map((id) => known.get(id)).filter(Boolean), ...[...all].sort((a, b) => added(b) - added(a))];
  add("Recently added", [...new Set(newest.map(front))].slice(0, lead).map((id) => places.get(id)));
  ["Movies", "Shows", "Anime"].forEach((name, n) => add(name, newFirst(entries.filter((entry) => kinds[n](entry.item))).slice(0, LONGEST)));

  // what was finished last and what is like it
  const finished = (item) => Math.max(0, ...(item.Type === "Movie" ? [item] : parts.get(item.Id) || []).filter(seen).map((one) => Date.parse(one.UserData.LastPlayedDate) || 0));
  const reasons = all.map((item) => ({ item, at: finished(item) })).filter((one) => one.at > 0).sort((a, b) => b.at - a.at).slice(0, LONGEST);
  const used = new Set();
  for (const { item } of reasons) {
    if (used.size === 2) break;
    if (used.has(front(item))) continue;
    const like = entries.filter((entry) => entry.fresh && isNew(entry) && isAnime(entry.item) === isAnime(item) && taste.alike(item, entry.next) >= 0.5);
    if (add(`Because you watched ${item.Name}`, like.slice(0, LONGEST))) used.add(front(item));
  }
  let made = 0;
  for (const genre of taste.genres()) {
    // anime has a row of its own already
    if (made === 4 || genre === "Anime") continue;
    made += add(genre, entries.filter((entry) => isNew(entry) && genresOf(entry.item).includes(genre)).slice(0, LONGEST));
  }
  return rows;
}
