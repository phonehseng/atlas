// tries server/web/library.js without a browser: node --test test/
"use strict";
const test = require("node:test");
const assert = require("node:assert");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const file = path.join(__dirname, "..", "server", "web", "library.js");
const names = "cleanName, named, playable";
const { cleanName, named, playable } = vm.runInThisContext(`(() => { ${fs.readFileSync(file, "utf8")}\nreturn { ${names} }; })()`);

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
