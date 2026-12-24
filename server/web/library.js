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
