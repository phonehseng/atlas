// tries server/web/library.js without a browser: node --test test/
"use strict";
const test = require("node:test");
const assert = require("node:assert");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const file = path.join(__dirname, "..", "server", "web", "library.js");
const names = "cleanName, named, playable, goingOn, homeRows";
const { cleanName, named, playable, goingOn, homeRows } = vm.runInThisContext(`(() => { ${fs.readFileSync(file, "utf8")}\nreturn { ${names} }; })()`);

const PACK = "[Anime Time] JoJo's Bizarre Adventure (S01-05)(Part 01-06) [BD] [Uncensored] [Dual Audio] [1080p][HEVC 10bit x265][AAC][Eng Sub]";

test("a folder named like a release shows its title", () => {
  for (const [name, clean] of [
    [PACK, "JoJo's Bizarre Adventure"],
    ["Severance.S01-S02.2160p.WEB-DL.x265", "Severance"],
    ["The.Matrix.1999.1080p.BluRay.x264-GROUP", "The Matrix"],
    // these are really called that
    ["[REC]", "[REC]"],
    ["Charlotte's Web", "Charlotte's Web"],
    ["(500) Days of Summer", "(500) Days of Summer"],
    // nothing would be left
    ["[1080p]", "[1080p]"],
  ]) assert.equal(cleanName(name), clean);
});

test("every kind of answer gets the names, and an episode keeps its own", () => {
  assert.equal(named({ Items: [{ Type: "Series", Name: PACK }] }).Items[0].Name, "JoJo's Bizarre Adventure");
  assert.equal(named([{ Type: "Movie", Name: "Heat.1995.1080p" }])[0].Name, "Heat");
  const episode = named({ Type: "Episode", Name: "Dio 1080p", SeriesName: PACK });
  assert.deepEqual([episode.Name, episode.SeriesName], ["Dio 1080p", "JoJo's Bizarre Adventure"]);
  assert.equal(named(null), null);
});

test("a show without a video is not there", () => {
  const items = [
    { Id: "left", Type: "Series", RecursiveItemCount: 0 },
    { Id: "filling", Type: "Series", RecursiveItemCount: 1 },
    // not every answer counts them, and those only list what has a video
    { Id: "untold", Type: "Series" },
    { Id: "film", Type: "Movie" },
  ];
  assert.deepEqual(items.filter(playable).map((item) => item.Id), ["filling", "untold", "film"]);
});

const ago = (days) => new Date(Date.now() - days * 864e5).toISOString();

/** the answers jellyfin would give for a list of titles, as test/home-rows.json writes them */
function answers(titles) {
  const all = [], half = [], history = [], next = [];
  for (const title of titles) {
    const film = title.kind === "movie", seen = film ? [] : title.seen || [];
    const item = { Id: title.id, Type: film ? "Movie" : "Series", Name: title.name, ProductionYear: title.year, Genres: title.genres, DateCreated: ago(title.added),
      ProviderIds: title.set ? { TmdbCollection: title.set } : {}, UserData: { Played: film ? title.seen !== undefined : seen.length === title.episodes } };
    if (film && title.seen !== undefined) item.UserData.LastPlayedDate = ago(title.seen);
    if (title.at) {
      Object.assign(item.UserData, { PlayedPercentage: title.at[0] * 100, PlaybackPositionTicks: title.at[0] * 1e10, LastPlayedDate: ago(title.at[1]) });
      half.push(item);
    }
    const episode = (number, UserData) => ({ Id: `${title.id}:${number}`, Type: "Episode", SeriesId: title.id, SeriesName: title.name, IndexNumber: number, UserData });
    for (const [number, days] of seen) history.push(episode(number, { Played: true, LastPlayedDate: ago(days) }));
    if (seen.length && seen.length < title.episodes) next.push(episode(seen.length + 1, {}));
    all.push(item);
  }
  history.sort((a, b) => b.UserData.LastPlayedDate.localeCompare(a.UserData.LastPlayedDate));
  return { all, history, next, going: goingOn(half, history, next) };
}

const told = (titles, day) => homeRows({ ...answers(titles), day }).map((row) => [row.name, row.items.map((item) => item.Id)]);
const films = (count) => Array.from({ length: count }, (_, n) => ({ id: `f${n}`, kind: "movie", name: `Film ${n}`, genres: [], added: n }));

test("both versions of atlas make the same rows", () => {
  const { day, titles, rows } = JSON.parse(fs.readFileSync(path.join(__dirname, "home-rows.json"), "utf8"));
  assert.deepEqual(told(titles, day), rows);
});

test("nothing and next to nothing look right", () => {
  assert.deepEqual(told([], 1), []);
  assert.deepEqual(told(films(3), 1).map(([name, ids]) => [name, ids.length]), [["Your library", 3]]);
  // the only show there is, is being watched: once is enough
  const show = { id: "s", kind: "series", name: "Show", genres: [], added: 1, episodes: 3, seen: [[1, 1]] };
  assert.deepEqual(told([show], 1), [["Continue watching", ["s:2"]]]);
});

test("a new episode brings its show back to the front", () => {
  const { all, history, going } = answers(films(30));
  const rows = homeRows({ all, history, going, latest: ["f25", "not-here-any-more"], day: 1 });
  assert.deepEqual(rows.find((row) => row.name === "Recently added").items.slice(0, 3).map((item) => item.Id), ["f25", "f0", "f1"]);
});

test("a show somebody began long ago is no new suggestion", () => {
  const { all } = answers([...films(8), ...Array.from({ length: 8 }, (_, n) => ({ id: `s${n}`, kind: "series", name: `Show ${n}`, genres: [], added: 50, episodes: 9 }))]);
  // too long ago to be among the episodes that were asked for, but jellyfin knows what comes next
  const next = ["s0", "s1"].map((SeriesId) => ({ Id: SeriesId + ":4", Type: "Episode", SeriesId, UserData: {} }));
  const suggested = Array.from({ length: 30 }, (_, day) => homeRows({ all, next, day }).find((row) => row.name === "What to watch next").items.map((item) => item.Id)).flat();
  assert.ok(suggested.includes("s2") && !suggested.includes("s0") && !suggested.includes("s1"));
});
