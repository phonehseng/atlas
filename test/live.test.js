// tries what server/web/live.js works out by itself without a browser: node --test test/*.test.js
"use strict";
const test = require("node:test");
const assert = require("node:assert");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const file = path.join(__dirname, "..", "server", "web", "live.js");
const names = "onAt, over, channelFrom, retryAfter, nameOf, PATIENCE";
// the player in the same file is built on the one for films, which isn't tried here
const source = `(() => { class Screen {}\n${fs.readFileSync(file, "utf8")}\nreturn { ${names} }; })()`;
const { onAt, over, channelFrom, retryAfter, nameOf, PATIENCE } = vm.runInThisContext(source);

const channel = { id: "a", programs: [{ title: "Dune", start: 0, stop: 100 }, { title: "Alien", start: 120, stop: 200 }] };

test("the guide knows what is on, what is next and how far it is", () => {
  assert.equal(onAt(channel, 99).on.title, "Dune");
  assert.equal(onAt(channel, 99).next.title, "Alien");
  // a break between two programs
  assert.equal(onAt(channel, 110).on, undefined);
  assert.equal(onAt(channel, 110).next.title, "Alien");
  assert.deepEqual(onAt({ programs: [] }, 0), { on: undefined, next: undefined });
  assert.equal(over(channel.programs[1], 160), 50);
  assert.equal(over(channel.programs[1], 900), 100);
  assert.equal(nameOf({ title: "South Park", detail: "S7 E11" }), "South Park · S7 E11");
  assert.equal(nameOf({ title: "Dune", detail: "" }), "Dune");
});

test("after the last channel comes the first", () => {
  const all = [{ id: "a" }, { id: "b" }, { id: "c" }];
  assert.equal(channelFrom(all, "a", 1).id, "b");
  assert.equal(channelFrom(all, "c", 1).id, "a");
  assert.equal(channelFrom(all, "a", -1).id, "c");
  // one that was deleted while it played
  assert.equal(channelFrom(all, "gone", 1).id, "a");
  assert.equal(channelFrom([], "a", 1), null);
});

test("a channel in trouble is tried again, less and less often, and not forever", () => {
  assert.deepEqual([0, 1, 2, 9].map((tries) => retryAfter(tries, 0)), [1000, 2000, 4000, 8000]);
  assert.equal(retryAfter(5, PATIENCE + 1), null);
});
