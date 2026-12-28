// atlas in a browser: signs in at jellyfin, shows what is there and what could be, and asks atlas to get more
"use strict";

const main = document.querySelector("main");
const top_ = document.querySelector("header");
const search = document.querySelector("#search");

/** what this browser remembers. a sign-in is only for now, until the browser closes, unless the person wants it kept */
const kept = {
  get: (key) => sessionStorage.getItem("atlas." + key) || localStorage.getItem("atlas." + key) || "",
  set: (key, value, forNow = false) => {
    for (const store of [sessionStorage, localStorage]) store.removeItem("atlas." + key);
    if (value) (forNow ? sessionStorage : localStorage).setItem("atlas." + key, value);
  },
};
if (!kept.get("device")) kept.set("device", Array.from(crypto.getRandomValues(new Uint8Array(12)), (n) => n.toString(16).padStart(2, "0")).join(""));

/** the languages a person can choose, and the codes files use for them */
const LANGUAGES = {
  en: ["English", "eng"], ja: ["Japanese", "jpn"], es: ["Spanish", "spa"], fr: ["French", "fre", "fra"], de: ["German", "ger", "deu"],
  it: ["Italian", "ita"], pt: ["Portuguese", "por"], ko: ["Korean", "kor"], zh: ["Chinese", "chi", "zho"], ru: ["Russian", "rus"],
  ar: ["Arabic", "ara"], hi: ["Hindi", "hin"], vi: ["Vietnamese", "vie"], th: ["Thai", "tha"], my: ["Burmese", "bur", "mya"],
};
const myLanguage = () => (LANGUAGES[kept.get("language")] ? kept.get("language") : "en");
/** is this code, of either kind, the language with this short one? */
const speaks = (code, language) => Boolean(code) && (code === language || LANGUAGES[language].includes(code));

/** is anime heard in japanese, with subtitles? without a choice it is like everything else */
const subbed = () => (kept.get("anime") || (kept.get("spoken") === "made" ? "subbed" : "dubbed")) === "subbed";

let jellyfin = "";
/** counts pages, so an answer that comes late doesn't end up on another one */
let page = 0;
let pages = 0;
/** how many pages deep this is, and the lists that were left, so going back finds them as they were */
let step = null;
const left = new Map();
const LISTS = ["", "movies", "shows", "search"];
let timer = 0;

/** makes an element. text is always only text, whatever a title is called */
function el(name, set = {}, ...inside) {
  const made = document.createElement(name);
  for (const [key, value] of Object.entries(set)) {
    if (key === "class") made.className = value;
    else if (key.startsWith("on")) made.addEventListener(key.slice(2), value);
    else if (key in made) made[key] = value;
    else made.setAttribute(key, value);
  }
  made.append(...inside.filter((one) => one !== null && one !== undefined && one !== false));
  return made;
}

/** jellyfin: films that are here, and who watched what */
async function jelly(path, body, method) {
  const token = kept.get("token");
  const who = `MediaBrowser Client="Atlas", Device="Browser", DeviceId="${kept.get("device")}", Version="2.0.1"` + (token ? `, Token="${token}"` : "");
  const answer = await fetch(jellyfin + path, {
    method: method || (body ? "POST" : "GET"),
    headers: { Authorization: who, ...(body && { "Content-Type": "application/json" }) },
    body: body && JSON.stringify(body),
  });
  if (answer.status === 401 && token) signOut();
  if (!answer.ok) throw Object.assign(new Error("jellyfin answered " + answer.status), { status: answer.status });
  const text = await answer.text();
  return text ? named(JSON.parse(text)) : null;
}

/** atlas: what could be here, and what is on its way */
async function atlas(path, body) {
  const answer = await fetch("/api/" + path, {
    method: body ? "POST" : "GET",
    headers: { "X-Atlas-Token": kept.get("token") },
    body: body && JSON.stringify(body),
  });
  if (answer.status === 401) signOut();
  if (!answer.ok) throw new Error("atlas answered " + answer.status);
  return answer.json();
}

const user = () => kept.get("user");
const list = async (path) => ((await jelly(path)).Items || []).filter(playable);
const minutes = (ticks) => Math.round(ticks / 6e8);

/** the wide picture of something at jellyfin */
function picture(item, width = 480) {
  const from = (id, kind, tag) => `${jellyfin}/Items/${id}/Images/${kind}?maxWidth=${width}&quality=85&tag=${tag}`;
  if (item.Type === "Episode" && item.ImageTags?.Primary) return from(item.Id, "Primary", item.ImageTags.Primary);
  if (item.BackdropImageTags?.length) return from(item.Id, "Backdrop/0", item.BackdropImageTags[0]);
  if (item.ParentBackdropImageTags?.length) return from(item.ParentBackdropItemId, "Backdrop/0", item.ParentBackdropImageTags[0]);
  return item.ImageTags?.Primary ? from(item.Id, "Primary", item.ImageTags.Primary) : "";
}

function image(address) {
  return address ? el("img", { src: address, loading: "lazy", alt: "", onerror: (event) => event.target.remove() }) : null;
}

function card(item) {
  const share = item.UserData?.PlayedPercentage;
  const episode = item.Type === "Episode";
  const under = episode ? `S${item.ParentIndexNumber} E${item.IndexNumber} · ${item.Name}` : item.ProductionYear || "";
  const to = episode || (share > 0 && item.Type === "Movie") ? `#/watch/${item.Id}` : `#/title/${item.Id}`;
  return el("a", { class: "card", href: to },
    el("div", { class: "art" }, image(picture(item)), share > 0 && el("div", { class: "bar" }, el("i", { style: `width:${share}%` }))),
    el("b", {}, episode ? item.SeriesName : item.Name), el("small", {}, String(under)));
}

/** what the names of the films have in common, as nobody else says what a series is called */
function setName(films) {
  const bare = (word) => word.replace(/[:,-]+$/, "");
  const names = films.map((film) => film.Name.split(/\s+/));
  const end = names[0].findIndex((word, at) => names.some((name) => bare(name[at] || "") !== bare(word)));
  const shared = end < 0 ? names[0] : names[0].slice(0, end);
  while (shared.length && ["", "&", "a", "and", "of", "part", "the"].includes(bare(shared.at(-1)).toLowerCase())) shared.pop();
  return bare(shared.join(" ")) || films[0].Name;
}

/** cards where the films of one series share a single one. `every` is all that is here, which may be more than is shown */
function piles(items, every) {
  const done = new Set();
  return items.map((item) => {
    const set = setOf(item);
    const films = set ? every.filter((one) => setOf(one) === set) : [];
    if (films.length < 2) return card(item);
    if (done.has(set)) return null;
    done.add(set);
    films.sort((a, b) => (a.ProductionYear || 0) - (b.ProductionYear || 0));
    const front = items.find((one) => one.Id === films[0].Id) || item;
    return el("a", { class: "card pile", href: `#/set/${set}` },
      el("div", { class: "art" }, image(picture(front))), el("b", {}, setName(films)), el("small", {}, `${films.length} movies`));
  }).filter(Boolean);
}

function missing(item) {
  return el("a", { class: "card missing", href: `#/get/${item.kind}/${item.id}` },
    el("div", { class: "art" }, image(item.art)), el("b", {}, item.name), el("small", {}, String(item.year || "")));
}

function shelf(name, cards, kind = "row") {
  return cards.length ? el("section", {}, el("h2", {}, name), kind === "row" ? strip(cards) : el("div", { class: kind }, ...cards)) : null;
}

/** what the wheel moved last, a row or the page (null), and when */
let turned = { row: null, at: 0 };

/**
 * the wheel of a mouse slides the row under it, one title for each notch, and the page once the row is at its end. what
 * follows quickly goes on with what moved first, so a page that moves isn't stopped by a row that comes under the mouse
 */
function turnRow(row, event) {
  // a touchpad goes sideways by itself, and sends small steps
  if (event.shiftKey || event.ctrlKey || event.deltaX || (event.deltaMode === 0 && Math.abs(event.deltaY) < 100)) return;
  const forward = event.deltaY > 0;
  const more = forward ? row.scrollLeft + row.clientWidth < row.scrollWidth - 2 : row.scrollLeft > 2;
  const goesOn = Date.now() - turned.at < 350;
  if (!goesOn) turned.row = more ? row : null;
  if (turned.row !== row) {
    turned.at = Date.now();
    return;
  }
  event.preventDefault();
  if (!more) return; // the page goes on after a moment
  turned.at = Date.now();
  row.scrollBy({ left: (forward ? 1 : -1) * row.firstChild.offsetWidth, behavior: "smooth" });
}

/** a row that slides sideways: by touch, by the arrow keys once it has the focus, and by a button at each end for a mouse */
function strip(cards) {
  const row = el("div", { class: "row", onkeydown: (event) => {
    const step = { ArrowRight: 1, ArrowLeft: -1 }[event.key];
    const to = step && cards[cards.indexOf(event.target) + step];
    if (step) event.preventDefault();
    to?.focus();
  } }, ...cards);
  const slide = (way) => el("button", { class: `slide ${way < 0 ? "earlier" : "later"}`, tabIndex: -1, hidden: true, "aria-hidden": "true",
    onclick: () => row.scrollBy({ left: way * row.clientWidth * 0.85, behavior: "smooth" }) }, way < 0 ? "‹" : "›");
  const [earlier, later] = [slide(-1), slide(1)];
  // an arrow is only there while there is something in its direction
  const look = () => {
    earlier.hidden = row.scrollLeft < 2;
    later.hidden = row.scrollLeft + row.clientWidth > row.scrollWidth - 2;
  };
  row.addEventListener("scroll", look, { passive: true });
  row.addEventListener("wheel", (event) => turnRow(row, event), { passive: false });
  return el("div", { class: "strip", onpointerenter: look }, row, earlier, later);
}

/** everything that is here already, and its imdb numbers */
let here = null;
async function owned() {
  if (!here || Date.now() - here.at > 60000) {
    const items = await list(`/Items?userId=${user()}&recursive=true&includeItemTypes=Movie,Series&collapseBoxSetItems=false&sortBy=SortName`
      + "&fields=ProviderIds,RecursiveItemCount,Genres,Tags,OriginalTitle,DateCreated,DateLastMediaAdded&enableImageTypes=Primary,Backdrop&imageTypeLimit=1");
    here = { at: Date.now(), ids: new Map(items.map((item) => [item.ProviderIds?.Imdb, item.Id])), items };
  }
  return here;
}

function show(number, ...inside) {
  if (number !== page) return false;
  main.replaceChildren(...inside.filter(Boolean));
  main.dataset.where = location.hash.split("/")[1] || "";
  main.dataset.at = location.hash; // stays while a film plays over it
  return true;
}

/** which parts of a show somebody wants, in words */
function pieces(one) {
  if (one.all) return "all seasons";
  if (!one.parts?.length) return "season 1";
  const names = one.parts.map(([season, episode]) => (episode ? `S${season} E${episode}` : `season ${season}`));
  return names.slice(0, 3).join(", ") + (names.length > 3 ? ` and ${names.length - 3} more` : "");
}

/** the way to the downloads, which is only there while there are some */
function tellComing({ getting: rows, asks }) {
  const link = document.querySelector("#coming");
  const many = rows.length + asks.length;
  link.hidden = many === 0;
  link.textContent = `On its way · ${many}`;
}

/** after something was asked for, which takes a moment to be listed */
const comingSoon = () => setTimeout(() => atlas("getting").then(tellComing).catch(() => {}), 700);

/** which part of a title is on its way, to see whether cancelling changed it */
const what = (one) => JSON.stringify([one.all, one.parts]);

/** what is on its way, kept up to date while the page is open. empty: what it says when there is nothing */
function getting(empty = "") {
  const box = el("div");
  const number = page;
  let count = -1;
  let sure = false; // asked whether really everything should be cancelled
  const ending = new Map(); // what was cancelled a moment ago and may still be listed
  const look = async () => {
    if (number !== page) return;
    try {
      const state = await atlas("getting");
      const { decides, getting: rows, asks } = state;
      tellComing(state);
      const cancel = async (some) => {
        sure = false;
        for (const one of some) ending.set(one.id, what(one));
        await Promise.all(some.map((one) => atlas("cancel", { id: one.id }).catch(() => ending.delete(one.id))));
        look();
      };
      const stop = (one) => (ending.get(one.id) === what(one) ? el("span", { class: "soft" }, "Cancelling…") : el("button", { onclick: (event) => { event.target.disabled = true; cancel([one]); } }, "Cancel"));
      const every = sure ? [el("b", {}, `Cancel all ${rows.length}?`), el("button", { class: "main", onclick: () => cancel(rows) }, "Cancel all"), el("button", { onclick: () => { sure = false; look(); } }, "Keep them")]
        : [el("button", { onclick: () => { sure = true; look(); } }, "Cancel all")];
      const answer = (one, path, words, kind = "") => el("button", { class: kind, onclick: () => atlas(path, { id: one.id }).then(look) }, words);
      const lines = (one) => [one.kind === "series" && pieces(one), one.size && `${one.size === 2160 ? "4K" : one.size + "p"}`].filter(Boolean).join(", ");
      clearTimeout(timer);
      box.replaceChildren(...asks.map((one) => el("div", { class: "getting" },
        el("div", {}, el("b", {}, one.name), el("div", { class: "soft" }, (decides ? `${one.who} would like this` : "Waiting for an OK") + (lines(one) && ` · ${lines(one)}`))),
        decides && answer(one, "allow", "Get it", "main"), answer(one, "refuse", decides ? "No" : "Take back"))), ...rows.map((one) => el("div", { class: "getting" },
        el("div", {}, el("b", {}, one.name), el("div", { class: "soft" }, one.words + (one.kind === "series" ? ` · ${pieces(one)}` : ""))),
        decides && stop(one),
        one.share !== null && el("div", { class: "bar" }, el("i", { style: `width:${one.share * 100}%` })))),
        ...(decides && rows.length > 1 ? [el("div", { class: "buttons" }, ...every)] : []), ...(rows.length + asks.length || !empty ? [] : [el("p", { class: "soft" }, empty)]));
      if (count > rows.length) { here = null; left.clear(); } // something arrived
      count = rows.length;
    } catch { /* the next look may work */ }
    if (number === page) timer = setTimeout(look, 4000);
  };
  box.wake = look; // for when somebody comes back to this page
  look();
  return box;
}

/** "Today", "Tomorrow" or the weekday, and past a week the date */
function day(moment) {
  const then = new Date(moment), midnight = new Date();
  midnight.setHours(0, 0, 0, 0);
  const days = Math.floor((then - midnight) / 864e5);
  const time = then.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
  return (["Today", "Tomorrow"][days] || then.toLocaleDateString([], days < 7 ? { weekday: "long" } : { month: "short", day: "numeric" })) + " " + time;
}

const upcoming = (one) => el("div", { class: "card" }, el("div", { class: "art" }, image(one.art)), el("b", {}, one.show), el("small", {}, `S${one.season} E${one.episode} · ${day(one.at)}`));

/** new episodes of a show come by themselves while this is on. ended shows have none, so there is nothing to press */
function follow({ tvdb = 0, imdb = "" }, tell = () => {}) {
  const button = el("button", { hidden: true, title: "Gets every new episode and season by itself, as soon as it is out" });
  let on = false;
  const paint = () => { button.textContent = on ? "✓ Following" : "Follow new episodes"; button.classList.toggle("chosen", on); };
  if (tvdb || imdb) Promise.all([atlas(`follow?tvdb=${tvdb}&imdb=${encodeURIComponent(imdb)}`), atlas("getting")]).then(([state, { decides }]) => {
    on = state.on;
    paint();
    button.hidden = !decides || (state.ended && !on);
  }).catch(() => {});
  button.addEventListener("click", async () => {
    // a season asked for in the same moment would get in its way
    main.inert = true;
    button.textContent = "One moment…";
    try {
      await atlas("follow", { tvdb, imdb, on: !on });
      on = !on;
      paint();
      tell(on ? "New episodes and seasons come by themselves from now on. Pick what is already out yourself." : "New episodes no longer come by themselves.");
    } catch { button.textContent = "That didn't work. Try again"; }
    main.inert = false;
  });
  return button;
}

/** what the download programs need to know to find something again */
async function about(item) {
  const show = item.Type === "Episode" ? await jelly(`/Items/${item.SeriesId}?userId=${user()}`) : item;
  const ids = show.ProviderIds || {};
  return { name: item.Type === "Episode" ? `${item.SeriesName} S${item.ParentIndexNumber} E${item.IndexNumber}` : item.Name, type: item.Type, imdb: ids.Imdb || "",
    number: Number(item.Type === "Movie" ? ids.Tmdb : ids.Tvdb) || 0, ...(item.Type === "Episode" && { season: item.ParentIndexNumber, episode: item.IndexNumber }) };
}

/** a button that asks before it deletes, only for who decides */
function remove(item) {
  const box = el("span", { class: "buttons", hidden: true });
  const say = (text) => box.replaceChildren(el("span", { class: "soft" }, text));
  const start = () => box.replaceChildren(el("button", { onclick: ask }, "Delete"));
  const ask = async () => {
    say("One moment…");
    try {
      const what = await about(item);
      const known = await atlas("delete", { ...what, ask: true });
      const all = item.Type === "Series" ? " and every episode of it" : "";
      box.replaceChildren(el("b", {}, known ? `Delete ${item.Name}${all}?` : `Delete ${item.Name}${all} for good? This can't be undone.`),
        el("button", { class: "main", onclick: async () => {
          say("Deleting…");
          try {
            // one the download programs never had is deleted by jellyfin itself
            if (!(await atlas("delete", what))) await jelly(`/Items/${item.Id}`, undefined, "DELETE");
            here = null;
            left.clear();
            say("Deleted. It leaves the list in a minute.");
          } catch { say("That didn't work. It is still here."); }
        } }, "Delete"), el("button", { onclick: start }, "Keep it"));
    } catch { say("That didn't work. Try again in a moment."); }
  };
  start();
  atlas("getting").then(({ decides }) => { box.hidden = !decides; }).catch(() => {});
  return box;
}

/** deletes what was finished more than a day ago, when that is wanted. runs once each time the page is opened */
let tidied = false;
async function tidy() {
  if (tidied) return;
  tidied = true;
  const { since } = await atlas("tidy");
  if (!since) return;
  const seen = await list(`/Items?userId=${user()}&recursive=true&includeItemTypes=Movie,Episode&filters=IsPlayed&sortBy=DatePlayed&sortOrder=Descending&limit=100&fields=ProviderIds`);
  for (const item of seen) {
    const at = new Date(item.UserData?.LastPlayedDate || 0).getTime();
    if (at / 1000 < since || Date.now() - at < 86400000 || item.UserData?.PlaybackPositionTicks > 0) continue;
    await atlas("delete", await about(item)); // one the programs don't know has no bin to come back from, so it stays
  }
}

/** looks whether downloading works, and says what is wrong */
function health() {
  const found = el("div");
  const button = el("button", { class: "main", onclick: async () => {
    button.disabled = true;
    found.replaceChildren(el("p", { class: "soft" }, "Looking at everything…"));
    try {
      const checks = await atlas("health");
      // what is wrong comes first
      checks.sort((a, b) => a.good - b.good);
      found.replaceChildren(...checks.map((one) => el("p", {}, el("b", { class: one.good ? "" : "alert" }, `${one.good ? "✓" : "!"} ${one.name}`), el("br"), el("span", { class: "soft" }, one.words))));
    } catch {
      found.replaceChildren(el("p", { class: "alert" }, "Atlas on the NAS isn't answering. Restarting the NAS usually helps."));
    }
    button.disabled = false;
  } }, "Check now");
  return el("section", { style: "max-width:640px" }, el("h1", {}, "Fix a problem"),
    el("p", {}, "Atlas checks its download programs, their connection and the disk, and says what to do."), el("div", { class: "buttons" }, button), found);
}

/** one language for subtitles, what is spoken and trailers. somebody who decides also chooses what new downloads get */
function languages(decides) {
  const words = el("p", { class: "soft" });
  const choice = el("select", { "aria-label": "Your language", onchange: async () => {
    kept.set("language", choice.value);
    // subtitles that are on stay on, in the new language
    if (kept.get("subs") && kept.get("subs") !== "off") kept.set("subs", choice.value);
    words.textContent = "Saved.";
    if (decides) await atlas("language", { code: choice.value }).catch(() => { words.textContent = "Saved here, but new downloads keep the subtitles they had. Try again in a moment."; });
  } }, ...Object.entries(LANGUAGES).map(([code, [name]]) => el("option", { value: code, selected: code === myLanguage() }, name)));
  const spoken = el("select", { "aria-label": "Spoken language", onchange: () => kept.set("spoken", spoken.value) },
    el("option", { value: "" }, "Spoken in my language if it can be"), el("option", { value: "made", selected: kept.get("spoken") === "made" }, "Spoken as it was made"));
  const now = kept.get("subs");
  const subs = el("select", { "aria-label": "Subtitles", onchange: () => kept.set("subs", subs.value === "on" ? myLanguage() : subs.value) },
    ...[["", "Subtitles when I need them"], ["on", "Subtitles always"], ["off", "No subtitles"]].map(([value, name]) =>
      el("option", { value, selected: value === (now && now !== "off" ? "on" : now) }, name)));
  const anime = el("select", { "aria-label": "Anime", onchange: () => kept.set("anime", anime.value) },
    el("option", { value: "subbed", selected: subbed() }, "Anime subbed, in Japanese"), el("option", { value: "dubbed", selected: !subbed() }, "Anime dubbed, in my language"));
  return el("section", { style: "max-width:640px" }, el("h1", {}, "Your language"),
    el("p", {}, `For subtitles, what is spoken and trailers, in this browser.${decides ? " New downloads get subtitles in it too, for everybody." : ""}`),
    el("div", { class: "buttons" }, choice, subs, spoken, anime), words);
}

/** the programs behind atlas, for somebody who wants to look into them */
async function programs() {
  const words = el("p", { class: "soft", role: "status" });
  const open = async (program) => {
    // opened before asking, or the browser takes it for an advertisement
    const other = window.open("about:blank");
    if (!other) return void (words.textContent = "Your browser blocked the new tab. Allow it for this page and try again.");
    try {
      const { port, ticket } = await atlas("door", { program: program.id });
      other.opener = null;
      other.location = `http://${location.hostname}:${port}/atlas-door?ticket=${ticket}`;
      words.textContent = "";
    } catch {
      other.close();
      words.textContent = `${program.name} couldn't be opened. Try again in a moment.`;
    }
  };
  return el("section", { style: "max-width:640px" }, el("h1", {}, "Download programs"),
    el("p", {}, "Atlas looks after these by itself. Open one if you want to see or change something yourself."),
    ...(await atlas("programs")).map((one) => el("div", { class: "program" }, el("div", {}, el("strong", {}, one.name), el("div", { class: "soft" }, one.about)),
      el("button", { onclick: () => open(one), "aria-label": `Open ${one.name}` }, "Open"))), words);
}

async function settings(number) {
  const code = el("input", { inputmode: "numeric", maxlength: "7", placeholder: "Code", "aria-label": "Code", autocomplete: "off" });
  const pc = el("section", { style: "max-width:640px" }, el("h1", {}, "Connect a PC"),
    el("p", {}, "In Atlas on the PC, open Settings, then Your NAS, and press Find my NAS. It shows a code. Type it here."),
    el("form", { class: "buttons", onsubmit: (event) => {
      event.preventDefault();
      const digits = code.value.replace(/\D/g, "");
      if (digits.length === 6) location.hash = "#/connect/" + digits; else code.focus();
    } }, code, el("button", { class: "main" }, "Next")));
  const account = el("section", { style: "max-width:640px" }, el("h1", {}, "Your account"),
    el("p", {}, "This device stays signed in until you sign out."),
    el("div", { class: "buttons" }, el("button", { class: "chosen", onclick: () => jelly("/Sessions/Logout", undefined, "POST").catch(() => {}).then(signOut) }, "Sign out")));
  const { decides } = await atlas("getting");
  // checking and deleting is for those who may decide about the library
  if (!decides) return show(number, languages(false), pc, account);
  let { since } = await atlas("tidy");
  const button = el("button", { onclick: async () => {
    button.disabled = true;
    try { await atlas("tidy", { on: !since }); since = !since; } catch { words.textContent = "That didn't work. Try again in a moment."; }
    button.disabled = false;
    paint();
  } });
  const words = el("p", { class: "soft" });
  const paint = () => { button.textContent = since ? "Turn off" : "Turn on"; button.className = since ? "" : "main"; };
  paint();
  show(number, languages(true), pc, health(), el("section", { style: "max-width:640px" }, el("h1", {}, "Delete after watching"),
    el("p", {}, "Atlas deletes a film or episode a day after you finish it, and doesn't download it again. What you watched before turning this on stays."),
    el("p", { class: "soft" }, "It goes by what you watch, not by what others do, and happens when you open Atlas. Deleted videos stay in a bin on the NAS for 14 days."),
    el("div", { class: "buttons" }, button), words), liveSettings(), await programs(), account);
}

async function home(number) {
  const coming = atlas("coming").catch(() => []);
  const [half, history, next, latest, have] = await Promise.all([
    list(`/UserItems/Resume?userId=${user()}&limit=40&mediaTypes=Video`),
    list(`/Items?userId=${user()}&recursive=true&includeItemTypes=Episode&sortBy=DatePlayed&sortOrder=Descending&limit=200`), list(`/Shows/NextUp?userId=${user()}&limit=40`),
    jelly(`/Items/Latest?userId=${user()}&limit=20&enableImages=false`), owned()]);
  // sonarr may take a moment, and the page doesn't wait for it
  const later = el("div");
  coming.then((episodes) => later.append(...[shelf("Coming up", episodes.map(upcoming))].filter(Boolean)));
  const rows = homeRows({ all: have.items, history, going: goingOn(half, history, next), latest: latest.map((one) => one.SeriesId || one.Id) });
  const parts = rows.map((row) => shelf(row.name, row.piled ? piles(row.items, have.items) : row.items.map(card)));
  // what somebody could get comes right after what they are in the middle of. it takes a moment, so it has its place
  const offer = el("div");
  parts.splice(rows[0]?.name === "Continue watching" ? 1 : 0, 0, offer);
  const more = el("div", { class: "grid" });
  const end = el("div", { style: "height:1px" });
  if (!show(number, getting(), ...parts, later, el("h2", {}, "More to get"), more, end)) return;

  // goes on for as long as somebody scrolls
  let step = 0, busy = false;
  const seen = new Set();
  const fill = async () => {
    if (busy || number !== page) return;
    busy = true;
    try {
      const found = await atlas(`discover?step=${step}`);
      step += 1;
      const cards = found.filter((item) => !have.ids.has(item.id) && !seen.has(item.id) && seen.add(item.id)).map(missing);
      if (!offer.firstChild && cards.length >= 4) offer.append(shelf("You might like", cards.splice(0, 20)));
      more.append(...cards);
    } catch { step += 1; }
    busy = false;
    if (step < 300 && end.getBoundingClientRect().top < innerHeight * 2) setTimeout(fill, 300);
  };
  fill(); // the first ones are for the row near the top
  new IntersectionObserver((entries) => entries[0].isIntersecting && fill(), { rootMargin: "800px" }).observe(end);
}

async function all(number, kind, name) {
  const items = await list(`/Items?userId=${user()}&recursive=true&includeItemTypes=${kind}&collapseBoxSetItems=false&fields=ProviderIds,RecursiveItemCount&sortBy=SortName&enableUserData=true`);
  show(number, el("h1", {}, name), items.length ? el("div", { class: "grid" }, ...piles(items, items)) : el("p", { class: "soft" }, "Nothing here yet. Search for something to get it."));
}

/** all films of a series, in the order they came out */
async function filmsOf(number, set) {
  const items = await list(`/Items?userId=${user()}&recursive=true&includeItemTypes=Movie&collapseBoxSetItems=false&fields=ProviderIds&sortBy=ProductionYear,SortName&enableUserData=true`);
  const films = items.filter((item) => setOf(item) === set);
  show(number, films.length ? el("h1", {}, setName(films)) : null,
    films.length ? el("div", { class: "grid" }, ...films.map(card)) : el("p", { class: "soft" }, "These movies aren't here any more."));
}

async function find(number, text) {
  const words = encodeURIComponent(text);
  const [mine, others, have] = await Promise.all([
    list(`/Items?userId=${user()}&recursive=true&includeItemTypes=Movie,Series&collapseBoxSetItems=false&fields=RecursiveItemCount&searchTerm=${words}&limit=24`), atlas(`search?q=${words}`).catch(() => null), owned()]);
  const rest = (others || []).filter((item) => !have.ids.has(item.id));
  show(number, shelf("Ready to watch", mine.map(card), "grid"), shelf("You could get these", rest.map(missing), "grid"),
    !mine.length && !rest.length && el("p", { class: "soft" }, others ? `Nothing found for “${text}”.` : "Atlas can't look for more right now. Try again in a moment."));
}

/** a file for this device, for places with bad internet */
const keep = (item) => el("a", { class: "button", href: `${jellyfin}/Items/${item.Id}/Download?ApiKey=${kept.get("token")}`, download: "" }, "Keep on this device");

/** the line under a name. what critics and fans think of it comes a moment later, and nothing waits for it */
function factsOf(facts, id, kind, genres = []) {
  const line = el("p", { class: "soft" }, facts.filter(Boolean).join(" · "));
  const drawn = genres.some((genre) => genre === "Animation" || genre === "Anime");
  if (id) atlas(`scores?id=${encodeURIComponent(id)}&kind=${kind}&drawn=${drawn}`).then((scores) => line.append(...scores.map((one) => " · " + one))).catch(() => {});
  return line;
}

async function title(number, id) {
  const item = await jelly(`/Items/${id}?userId=${user()}`);
  const facts = [item.ProductionYear, item.RunTimeTicks && item.Type === "Movie" && `${minutes(item.RunTimeTicks)} min`, item.CommunityRating && `★ ${item.CommunityRating.toFixed(1)}`, item.OfficialRating, (item.Genres || []).slice(0, 3).join(", ")];
  let first = item, rows = null, under = null;
  if (item.Type === "Series") {
    const [episodes, next] = await Promise.all([list(`/Shows/${id}/Episodes?userId=${user()}&fields=Overview`), list(`/Shows/NextUp?userId=${user()}&seriesId=${id}&limit=1`)]);
    first = next[0] || episodes[0];
    const seasons = [...new Set(episodes.map((one) => one.ParentIndexNumber))];
    rows = el("div");
    under = seasons.length > 1 ? el("div", { class: "buttons" }) : null;
    const pick = (season) => {
      rows.replaceChildren(...episodes.filter((one) => one.ParentIndexNumber === season).map((one) => el("div", { class: "episode" },
        el("a", { class: "card", href: `#/watch/${one.Id}` }, el("div", { class: "art" }, image(picture(one)), one.UserData?.PlayedPercentage > 0 && el("div", { class: "bar" }, el("i", { style: `width:${one.UserData.PlayedPercentage}%` })))),
        el("a", { href: `#/watch/${one.Id}` }, el("b", { class: one.UserData?.Played ? "soft" : "" }, `${one.IndexNumber}. ${one.Name}`), el("p", {}, one.Overview || "")), keep(one))));
      if (under) for (const button of under.children) button.classList.toggle("chosen", button.value === String(season));
    };
    under?.append(...seasons.map((season) => el("button", { value: String(season), onclick: () => pick(season) }, season ? `Season ${season}` : "Specials")));
    if (episodes.length) pick(first?.ParentIndexNumber ?? seasons[0]);
  }
  const at = first?.UserData?.PlaybackPositionTicks;
  const label = first?.Type === "Episode" ? `${at ? "Continue" : "Play"} S${first.ParentIndexNumber} E${first.IndexNumber}` : at ? `Continue at ${minutes(at)} min` : "Play";
  show(number, el("div", { class: "title" }, image(picture(item, 1100)) || el("div"),
    el("div", {}, el("h1", {}, item.Name), factsOf(facts, item.ProviderIds?.Imdb, item.Type === "Movie" ? "movie" : "series", item.Genres),
      el("div", { class: "buttons" }, first && el("a", { class: "button main", href: `#/watch/${first.Id}` }, label), item.Type === "Movie" ? keep(item) : follow({ tvdb: Number(item.ProviderIds?.Tvdb) || 0, imdb: item.ProviderIds?.Imdb }),
        item.Type === "Series" && item.ProviderIds?.Imdb && el("a", { class: "button", href: `#/get/series/${item.ProviderIds.Imdb}` }, "Get more episodes"), remove(item)),
      el("p", {}, item.Overview || ""))), under, rows);
}

/** the picture of something that isn't here, and its trailer over it: silent with words, and its own buttons for more */
function preview(item) {
  const box = el("div", { class: "preview loading" }, image(item.art), el("span", { role: "status" }, "Loading trailer…"));
  const words = box.querySelector("span");
  const ready = () => { box.classList.remove("loading"); words.remove(); };
  const language = myLanguage();
  const find = async () => {
    const [first] = await atlas(`trailers?kind=${item.kind}&id=${encodeURIComponent(item.id)}`);
    // without the right words there are none: youtube would show any it has
    return [first, first && await atlas(`words?name=${first}&language=${language}`).catch(() => false)];
  };
  find().then(([first, readable]) => (first ? box.append(el("iframe", {
    onload: ready,
    src: `https://www.youtube-nocookie.com/embed/${first}?autoplay=1&mute=1${readable ? `&cc_load_policy=1&cc_lang_pref=${language}` : ""}&playsinline=1&rel=0`, title: `Trailer of ${item.name}`,
    // youtube only plays for a page that says where it is
    referrerpolicy: "strict-origin-when-cross-origin", allow: "autoplay; encrypted-media; fullscreen; picture-in-picture" })) : ready())).catch(ready);
  return box;
}

/** the button that takes back what is on its way, or what was only asked for. then: what the page does with what is left */
function takeBack(id, decides, then) {
  const words = decides ? "Cancel" : "Take back";
  const now = async () => {
    const state = await atlas("getting");
    return { ...state, mine: (decides ? state.getting : state.asks).filter((one) => one.id === id) };
  };
  const button = el("button", { onclick: async () => {
    button.disabled = true;
    button.textContent = "One moment…";
    try {
      const mine = (state) => state.mine.map(what).join();
      const before = mine(await now());
      await atlas(decides ? "cancel" : "refuse", { id });
      let state = await now();
      for (let tries = 0; tries < 30 && mine(state) === before; tries += 1) {
        await new Promise((done) => setTimeout(done, 400));
        state = await now();
      }
      tellComing(state);
      then(state);
    } catch {
      button.disabled = false;
      button.textContent = words;
    }
  } }, words);
  return button;
}

/** "about 20 to 60 GB" for so many seconds of it, or nothing when that can't be told */
function heavy(item, size, seconds) {
  if (!size) {
    // the resolution is left open, so both likely ones are told
    const usual = heavy(item, 1080, seconds), sharp = heavy(item, 2160, seconds);
    return usual === sharp ? usual : `${usual} in 1080p or ${sharp.replace("about ", "")} in 4K`;
  }
  const [least, most] = (item.weights?.[size] || [0, 0]).map((one) => {
    const all = one * seconds / 3600, step = all >= 100 ? 10 : all >= 20 ? 5 : 1;
    return Math.max(1, Math.round(all / step) * step);
  });
  if (!seconds || !item.weights?.[size]) return "";
  return least === most ? `about ${most} GB` : `about ${least} to ${most} GB`;
}

/** "2 h 47 min", or "13 hours" for more than anybody watches at once */
function lasts(seconds) {
  const minutes = Math.round(seconds / 60), hours = Math.floor(minutes / 60);
  if (hours >= 10) return `${Math.round(seconds / 3600)} hours`;
  return [hours && `${hours} h`, minutes % 60 && `${minutes % 60} min`].filter(Boolean).join(" ") || "0 min";
}

async function wanted(number, kind, id) {
  const [item, have, { decides, getting: rows, asks }] = await Promise.all([atlas(`about?kind=${kind}&id=${encodeURIComponent(id)}`), owned(), atlas("getting")]);
  // a show may be here in part, so more of it can be had
  if (kind === "movie" && have.ids.has(id)) return void location.replace(`#/title/${have.ids.get(id)}`);
  let size = Number(kept.get("size")) || 0;
  const sizes = el("div", { class: "buttons" });
  const room = el("span", { class: "soft room" });
  // a show says how many seconds of the season and of all of it are to be had
  let counts = null;
  const line = (what, seconds) => `${what} is ${lasts(seconds)} long and takes ${heavy(item, size, seconds)}.`;
  const weigh = (some) => {
    counts = some || counts;
    room.textContent = item.kind === "movie" ? (heavy(item, size, item.seconds) && `${lasts(item.seconds)} long, which takes ${heavy(item, size, item.seconds)}, depending on the copy.`)
      : counts?.some ? [line(`Season ${counts.season}`, counts.some), counts.all > counts.some && line("All of it", counts.all)].filter(Boolean).join("\n") : "";
  };
  const paint = () => { weigh(); sizes.replaceChildren(el("span", { class: "soft" }, "Picture"), ...[[0, "Auto"], [2160, "4K"], [1080, "1080p"], [720, "720p"]].map(([lines, name]) =>
    el("button", { class: lines === size ? "chosen" : "", onclick: () => { size = lines; kept.set("size", lines ? String(lines) : ""); paint(); } }, name)), room); };
  paint();
  const words = el("p", { class: "soft" });
  const stop = () => takeBack(id, decides, () => number === page && wanted(number, kind, id));
  const ask = (every) => async () => {
    try {
      const answer = await atlas("get", { id, kind, all: every, size });
      buttons.replaceChildren(el("b", {}, answer === "asked" ? "Asked for. Atlas gets it once it is approved." : "Atlas is getting it. It shows up here when it is ready."), stop());
      sizes.remove();
      comingSoon();
    } catch { words.textContent = "That didn't work. Try again in a moment."; }
  };
  if (kind === "series") {
    const mine = have.ids.get(id);
    const [episodes, here_] = await Promise.all([atlas(`episodes?id=${encodeURIComponent(id)}`).catch(() => []), mine ? list(`/Shows/${mine}/Episodes?userId=${user()}`) : []]);
    return pickParts(number, item, { decides, rows, asks, sizes, weigh, words, episodes, size: () => size, here: new Map(here_.map((one) => [`${one.ParentIndexNumber}x${one.IndexNumber}`, one.Id])), mine });
  }
  const coming = rows.some((one) => one.id === id);
  const get = decides ? "Get" : "Ask for";
  if (!decides && asks.some((one) => one.id === id)) words.textContent = "You asked for this already. Asking again changes what you asked for.";
  const buttons = el("div", { class: "buttons" }, ...(coming ? [el("b", {}, "This is on its way already."), stop()]
    : [el("button", { class: "main", onclick: ask(true) }, `${get} it`)]));
  const facts = [item.year, item.minutes && `${item.minutes} min`, item.rating && `★ ${item.rating}`, item.genres.slice(0, 3).join(", ")];
  show(number, el("div", { class: "title" }, preview(item),
    el("div", {}, el("h1", {}, item.name), factsOf(facts, item.id, "movie", item.genres), buttons, !coming && sizes, words, el("p", {}, item.overview))));
}

/** a show: one season, one episode or everything */
function pickParts(number, item, { decides, rows, asks, sizes, weigh, words, episodes, size, here, mine }) {
  const get = decides ? "Get" : "Ask for";
  const parts = (rows, asks) => [...rows, ...asks].filter((one) => one.id === item.id).flatMap((one) => (one.all ? ["all"] : one.parts?.length ? one.parts : [[1, 0]]).map(String));
  let asked = new Set(parts(rows, asks));
  // what others only asked for isn't cancelled but answered, on the first page
  let coming = (decides ? rows : asks).some((one) => one.id === item.id);
  const taken = (state) => {
    asked = new Set(parts(state.getting, state.asks));
    coming = state.mine.length > 0;
    words.textContent = coming ? "Cancelled. What was on its way before still is." : "Cancelled.";
    paint();
  };
  const send = (parts, button) => async () => {
    button().disabled = true;
    try {
      const answer = await atlas("get", { id: item.id, kind: "series", all: !parts, parts: parts || [], size: size() });
      (parts || ["all"]).forEach((part) => asked.add(String(part)));
      coming = true;
      comingSoon();
      words.textContent = answer === "asked" ? "Asked for. Atlas gets it once it is approved." : "Atlas is getting it. It shows up here when it is ready.";
    } catch { words.textContent = "That didn't work. Try again in a moment."; }
    paint();
  };
  const seasons = [...new Set(episodes.map((one) => one.season))];
  const shown = (one) => one.at && new Date(one.at) <= new Date();
  // a season that was only announced can't be had yet
  const latest = Math.max(1, ...episodes.filter(shown).map((one) => one.season));
  const choice = el("select", { class: "choice", "aria-label": "Season", onchange: () => paint() },
    ...(seasons.length ? seasons : [1]).map((season) => el("option", { value: season }, `Season ${season}${season === latest && seasons.length > 1 ? " (latest)" : ""}`)));
  const buttons = el("div", { class: "buttons" });
  const following = follow({ imdb: item.id }, (text) => { words.textContent = text; });
  const table = el("div");
  const wanted = (season, episode) => asked.has("all") || asked.has(`${season},0`) || (episode && asked.has(`${season},${episode}`));

  const paint = () => {
    const season = Number(choice.value);
    const inside = episodes.filter((one) => one.season === season);
    const missing = (list) => list.filter((one) => shown(one) && !here.has(`${one.season}x${one.episode}`)).reduce((all, one) => all + (one.long || item.seconds), 0);
    weigh({ season, some: missing(inside), all: missing(episodes) });
    const all = inside.length > 0 && inside.filter(shown).every((one) => here.has(`${season}x${one.episode}`)) && inside.some(shown);
    const whole = el("button", { class: "main", disabled: all || wanted(season) }, all ? `Season ${season} is here` : wanted(season) ? "On its way" : `${get} season ${season}`);
    whole.addEventListener("click", send([[season, 0]], () => whole));
    const every = el("button", { disabled: asked.has("all") }, `${get} all ${seasons.length} seasons`);
    every.addEventListener("click", send(null, () => every));
    buttons.replaceChildren(choice, whole, ...(seasons.length > 1 ? [every] : []), following, ...(coming ? [takeBack(item.id, decides, taken)] : []));
    table.replaceChildren(...inside.map((one) => {
      const at = here.get(`${season}x${one.episode}`);
      const button = el("button", { disabled: Boolean(wanted(season, one.episode)) }, wanted(season, one.episode) ? "On its way" : get);
      button.addEventListener("click", send([[season, one.episode]], () => button));
      return el("div", { class: at ? "episode" : "episode missing" }, el("div", { class: "card" }, el("div", { class: "art" }, image(one.art))),
        el("div", {}, el("b", {}, `${one.episode}. ${one.name}`), el("p", {}, one.overview)),
        at ? el("a", { class: "button", href: `#/watch/${at}` }, "Play") : shown(one) ? button : el("span", { class: "soft" }, one.at ? day(one.at) : "Not out yet"));
    }));
  };
  paint();
  const facts = [item.year, item.rating && `★ ${item.rating}`, item.genres.slice(0, 3).join(", ")];
  show(number, el("div", { class: "title" }, preview(item),
    el("div", {}, el("h1", {}, item.name), factsOf(facts, item.id, "series", item.genres), buttons, sizes, words, el("p", {}, item.overview),
      mine && el("a", { class: "button", href: `#/title/${mine}` }, "‹ What is here"))), table);
}

function door() {
  const name = el("input", { placeholder: "Name", autocomplete: "username", required: true, "aria-label": "Name" });
  const password = el("input", { type: "password", placeholder: "Password", autocomplete: "current-password", "aria-label": "Password" });
  const stay = el("input", { type: "checkbox" });
  const words = el("p", { class: "alert", role: "alert" });
  const enter = async (event) => {
    event.preventDefault();
    words.textContent = "";
    try {
      const answer = await jelly("/Users/AuthenticateByName", { Username: name.value, Pw: password.value });
      kept.set("token", answer.AccessToken, !stay.checked);
      kept.set("user", answer.User.Id, !stay.checked);
      go();
    } catch (why) {
      words.textContent = why.status === 401 ? "That name or password isn't right." : "Jellyfin isn't answering. Try again in a moment.";
    }
  };
  top_.hidden = true;
  main.replaceChildren(el("form", { class: "door", onsubmit: enter }, el("h1", {}, "Atlas"), el("p", { class: "soft" }, "Sign in with your Jellyfin account."), name, password,
    el("label", { class: "stay" }, stay, "Stay signed in on this device"), el("button", { class: "main" }, "Sign in"), words));
  name.focus();
}

function signOut() {
  kept.set("token", "");
  kept.set("user", "");
  here = null;
  tv = { channels: [], ticket: "", at: 0 };
  left.clear();
  go();
}

/** counts this page, and puts a list back that was left. true: it was, with everything that had been loaded */
function turn(where) {
  const from = step;
  const fresh = history.state?.step === undefined;
  step = history.state?.step ?? (from === null ? 0 : from + 1);
  if (fresh) history.replaceState({ step }, "");
  if (from !== null && from !== step && LISTS.includes(main.dataset.where)) left.set(from, { page, where: main.dataset.where, inside: [...main.childNodes], at: scrollY });
  // a new page takes the place of what was ahead. watching changes what the lists say
  if (where === "watch") here = null;
  for (const one of left.keys()) if ((fresh && one >= step) || where === "watch") left.delete(one);
  if (left.size > 8) left.delete(left.keys().next().value);
  document.querySelector("#back").hidden = step === 0 && where === "";
  const list = from !== step && left.get(step);
  if (!list || list.where !== where) {
    page = pages += 1;
    return false;
  }
  left.delete(step);
  page = list.page;
  main.replaceChildren(...list.inside);
  main.dataset.where = where;
  main.dataset.at = location.hash;
  scrollTo(0, list.at);
  for (const part of list.inside) part.wake?.();
  return true;
}

/** atlas on a pc shows a code, and whoever is signed in here lets it in with the same account */
function connect(number, code) {
  const words = el("p", {}, "Atlas on a PC wants to use your account to watch and get things. Go on only if you started this, and if that PC shows the same code.");
  const buttons = el("p", { class: "buttons" },
    el("button", { class: "main", onclick: async () => {
      buttons.hidden = true;
      try {
        await jelly(`/QuickConnect/Authorize?code=${encodeURIComponent(code)}&userId=${user()}`, undefined, "POST");
        words.textContent = "Done. You can close this page and go back to Atlas on the PC.";
      } catch {
        buttons.hidden = false;
        words.textContent = "That didn't work. The code may be too old: start again on the PC.";
      }
    } }, "Connect"), el("a", { class: "button", href: "#/" }, "Not now"));
  show(number, el("h2", {}, "Connect a PC"), el("p", { class: "code" }, code), words, buttons);
}

async function go() {
  const [, where = "", one = "", two = ""] = location.hash.split("/").map(decodeURIComponent);
  clearTimeout(timer);
  const back = kept.get("token") && turn(where);
  if (!kept.get("token")) page = pages += 1;
  const number = page;
  await closePlayer();
  if (number !== page) return;
  if (!kept.get("token")) return door();
  top_.hidden = false;
  atlas("getting").then((state) => {
    const { decides } = state;
    tellComing(state);
    if (decides) return tidy();
  }).catch(() => {});
  readLive();
  for (const link of document.querySelectorAll("nav a")) link.classList.toggle("here", link.hash === "#/" + where);
  if (where !== "search") search.value = "";
  else if (document.activeElement !== search) search.value = one;
  if (back) return;
  if (where !== "search") scrollTo(0, 0);
  try {
    if (where === "movies") await all(number, "Movie", "Movies");
    else if (where === "shows") await all(number, "Series", "Shows");
    else if (where === "search") await find(number, one);
    else if (where === "set") await filmsOf(number, one);
    else if (where === "title") await title(number, one);
    else if (where === "get") await wanted(number, one, two);
    else if (where === "watch") await openPlayer(one);
    else if (where === "live") await (one ? openChannel(one) : liveGuide(number));
    else if (where === "connect") connect(number, one);
    else if (where === "settings") await settings(number);
    else if (where === "downloads") show(number, el("h2", {}, "On its way"), getting("Nothing is on its way."));
    else await home(number);
  } catch (why) {
    console.error(why);
    show(number, el("p", { class: "soft", style: "margin-top:20px" }, "This page didn't load. "), el("button", { onclick: go }, "Try again"));
  }
}

// what others ask for shows up too, without a visit to another page. not while a film plays
setInterval(() => {
  if (kept.get("token") && !document.hidden && !playing) atlas("getting").then(tellComing).catch(() => {});
}, 8000);

let typing = 0;
search.addEventListener("input", () => {
  clearTimeout(typing);
  typing = setTimeout(() => {
    const text = search.value.trim();
    const to = text ? "#/search/" + encodeURIComponent(text) : "#/";
    // one step back leaves the search, not one letter
    if (location.hash.startsWith("#/search/") && text) { history.replaceState(history.state, "", to); go(); } else location.hash = to;
  }, 350);
});
document.querySelector("#back").addEventListener("click", () => {
  if (step > 0) return history.back();
  // opened on this page, or loaded anew by the phone: there is nothing before it, so back is home
  history.replaceState({ step }, "", "#/");
  go();
});
history.scrollRestoration = "manual";
addEventListener("hashchange", go);

fetch("/api/jellyfin").then((answer) => answer.json()).then(({ address }) => {
  jellyfin = address.includes("://") ? address.replace(/\/$/, "") : `${location.protocol}//${location.hostname}:${address}`;
  go();
});
