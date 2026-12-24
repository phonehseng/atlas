// live tv: a simple guide of the channels tunarr makes, and the player for them. atlas passes the streams on, so this
// works wherever the page does. it is only there while there are channels
"use strict";

/** a person who looks for something flips past channels, and only the one they stop at is started */
const SETTLES = 400;
/** a picture that stands still this long has died, whatever the browser says */
const STUCK = 20000;
/** how long a channel in trouble is started again and again before somebody has to press something */
const PATIENCE = 60000;
/** after this long a pause the channel goes on with what is on now */
const LONG_PAUSE = 30000;

/** the channels, and the ticket their streams are played with */
let tv = { channels: [], ticket: "", at: 0 };

/** what is on at this moment and what comes after it. between two programs there may be nothing with a name */
function onAt(channel, now) {
  return { on: channel.programs.find((one) => one.start <= now && now < one.stop), next: channel.programs.find((one) => one.start > now) };
}

/** how much of a program is over, in percent */
const over = (program, now) => Math.min(100, Math.max(0, (100 * (now - program.start)) / Math.max(1, program.stop - program.start)));

/** the channel so many places further, and after the last one comes the first */
function channelFrom(channels, id, by) {
  const at = channels.findIndex((one) => one.id === id);
  if (!channels.length) return null;
  return channels[at < 0 ? 0 : (((at + by) % channels.length) + channels.length) % channels.length];
}

/** how long to wait before it is started again, and null once it was tried long enough */
const retryAfter = (tries, troubled) => (troubled > PATIENCE ? null : Math.min(8000, 1000 * 2 ** tries));

const timeOf = (moment) => new Date(moment).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
const nameOf = (program) => (program.detail ? `${program.title} · ${program.detail}` : program.title);

/** asks which channels there are, unless that was asked a moment ago. without any, nothing on the page mentions live tv */
let reading = null;
function readLive(newest = 60000) {
  if (Date.now() - tv.at < newest) return Promise.resolve();
  reading ??= atlas("live").then((answer) => { tv = answer; }, () => { /* what was known stays */ }).then(() => {
    tv.at = Date.now();
    reading = null;
    document.querySelector("#live").hidden = !tv.channels.length;
  });
  return reading;
}

/** one line for each channel: what is on now, and what comes next */
function channelLine(channel, now) {
  const { on, next } = onAt(channel, now);
  return el("a", { class: "channel", href: `#/live/${channel.id}` },
    el("b", { class: "number" }, String(channel.number)), el("b", {}, channel.name),
    el("div", { class: "now" }, el("div", {}, on ? on.title : "Nothing listed"), on?.detail && el("small", {}, on.detail),
      on && el("div", { class: "bar" }, el("i", { style: `width:${over(on, now)}%` }))),
    el("div", { class: "then" }, next && el("small", {}, timeOf(next.start)), next && el("div", {}, next.title)));
}

async function liveGuide(number) {
  await readLive();
  const lines = el("div", { class: "channels" });
  const paint = () => lines.replaceChildren(...tv.channels.map((one) => channelLine(one, Date.now())));
  const look = async () => {
    await readLive();
    if (number !== page) return;
    // the line somebody is on keeps the focus
    const at = [...lines.children].indexOf(document.activeElement);
    paint();
    lines.children[at]?.focus();
    timer = setTimeout(look, 30000);
  };
  paint();
  if (show(number, el("h2", {}, "Live TV"), tv.channels.length ? lines : el("p", { class: "soft" }, "There are no channels right now."))) timer = setTimeout(look, 30000);
}

async function openChannel(id) {
  const number = page;
  await readLive();
  if (number !== page) return;
  const channel = tv.channels.find((one) => one.id === id);
  if (!channel) {
    show(number, el("h2", {}, "Live TV"), el("p", {}, "This channel isn't there any more."), el("a", { class: "button main", href: "#/live" }, "All channels"));
    return;
  }
  playing = new LivePlayer(channel);
  playing.choose(channel, 0);
}

/** plays a channel. there is nothing to go forward to, and nobody is told how far it was watched */
class LivePlayer extends Screen {
  constructor(channel) {
    super();
    this.name = el("b", {});
    this.now = el("div", {});
    this.next = el("div", { class: "soft" });
    this.done = el("i", {});
    this.open([el("span", { class: "live" }, "LIVE"), this.name],
      [el("div", { class: "what" }, this.now, this.next, el("div", { class: "bar" }, this.done)), this.stop,
        el("button", { onclick: () => this.flip(-1), "aria-label": "Previous channel" }, "Channel −"), el("button", { onclick: () => this.flip(1), "aria-label": "Next channel" }, "Channel +"),
        el("span", { class: "gap" }), this.whole]);
    this.channel = channel;
    this.video.addEventListener("pause", () => { this.paused = Date.now(); });
    this.video.addEventListener("playing", () => this.tell(""));
    this.video.addEventListener("ended", () => this.trouble("it ended"));
    this.video.addEventListener("error", () => this.video.getAttribute("src") && this.trouble(this.video.error?.message));
    this.watcher = setInterval(() => this.look(), 1000);
  }

  /** another channel, started after this many milliseconds unless it is changed again */
  choose(channel, wait) {
    this.channel = channel;
    this.trying = 0;
    this.since = null;
    this.halt();
    this.name.textContent = `${channel.number} ${channel.name}`;
    this.tell(`Starting ${channel.name}…`, true);
    this.paint();
    this.starting = setTimeout(() => this.start(), wait);
  }

  flip(by) {
    const to = channelFrom(tv.channels, this.channel.id, by);
    this.wake();
    if (!to || to.id === this.channel.id) return;
    // one step back leaves the player, however many channels were looked at
    history.replaceState(history.state, "", `#/live/${to.id}`);
    this.choose(to, SETTLES);
  }

  /** a line runs across below the words while something is on its way */
  tell(words, busy = false) {
    super.tell(words);
    this.say.classList.toggle("loading", busy);
  }

  /** nothing of the last try may still arrive */
  halt() {
    clearTimeout(this.starting);
    this.starting = null;
    this.asked?.abort();
    this.hls?.destroy();
    this.hls = null;
    this.video.removeAttribute("src");
    this.video.load();
    this.moved = null;
  }

  async start() {
    this.halt();
    const asked = (this.asked = new AbortController());
    try {
      const address = `/live/${tv.ticket}/${this.channel.id}/live.m3u8`;
      // a channel nobody watches takes up to half a minute to begin, and only then this is answered. a player would give up
      const answer = await fetch(address, { signal: asked.signal });
      if (!answer.ok) throw new Error("atlas answered " + answer.status);
      await loadHls().catch(() => {});
      if (asked.signal.aborted) return;
      if (window.Hls?.isSupported()) {
        this.hls = new Hls({ backBufferLength: 30 });
        this.hls.on(Hls.Events.ERROR, (_, problem) => problem.fatal && this.trouble(problem.details));
        this.hls.loadSource(address);
        this.hls.attachMedia(this.video);
      } else this.video.src = address;
      this.moved = { place: 0, when: Date.now() };
      // a browser may insist on a click first
      await this.video.play().catch((why) => why.name === "NotAllowedError" && this.tell("Press play"));
    } catch (why) {
      if (!asked.signal.aborted) this.trouble(why.message);
    }
  }

  /** starts it again by itself for a while. only then somebody has to do something */
  trouble(why) {
    if (this.closed || this.starting) return;
    console.error("live tv:", why);
    this.since ??= Date.now();
    const wait = retryAfter(this.trying++, Date.now() - this.since);
    this.halt();
    if (wait === null) {
      this.gaveUp = true;
      this.stop.textContent = "Play";
      this.tell(`${this.channel.name} isn't coming through right now. Try another channel, or press Play to try this one again.`);
      this.wake();
      return;
    }
    this.tell(`Starting ${this.channel.name} again…`, true);
    this.starting = setTimeout(async () => {
      // the ticket may be too old, or the channel gone
      await readLive(0);
      if (this.closed || !this.starting) return;
      this.start();
    }, wait);
  }

  /** every second: is it still moving, and what is on? */
  look() {
    this.paint();
    readLive().then(() => { this.channel = tv.channels.find((one) => one.id === this.channel.id) || this.channel; });
    if (!this.moved || this.video.paused) return;
    const place = this.video.currentTime;
    if (place !== this.moved.place) {
      this.moved = { place, when: Date.now() };
      this.tell("");
      this.played = (this.played || 0) + 1;
      // it is well again
      if (this.played > 10) { this.trying = 0; this.since = null; }
    } else {
      this.played = 0;
      if (Date.now() - this.moved.when > STUCK) this.trouble("the picture stood still");
    }
  }

  paint() {
    const now = Date.now();
    const { on, next } = onAt(this.channel, now);
    this.now.textContent = on ? nameOf(on) : "";
    this.next.textContent = next ? `${timeOf(next.start)} ${nameOf(next)}` : "";
    this.done.style.width = on ? `${over(on, now)}%` : "0";
  }

  toggle() {
    const long = this.paused && Date.now() - this.paused > LONG_PAUSE;
    if (this.gaveUp || (this.video.paused && long && this.moved)) {
      this.gaveUp = false;
      this.stop.textContent = "Pause";
      this.choose(this.channel, 0);
    } else if (this.moved) super.toggle();
  }

  shortcuts() {
    const [up, down] = [() => this.flip(1), () => this.flip(-1)];
    return { ...super.shortcuts(), ArrowUp: up, PageUp: up, ArrowDown: down, PageDown: down };
  }

  close() {
    clearInterval(this.watcher);
    this.halt();
    return super.close();
  }
}

/** where tunarr is, for who decides. it is usually found without this */
function liveSettings() {
  const words = el("p", { class: "soft", role: "status" }, "Looking for Tunarr…");
  const address = el("input", { placeholder: "Found by itself", "aria-label": "Address of Tunarr", autocomplete: "off", spellcheck: false });
  const tell = (state) => {
    address.value = state.address;
    words.textContent = state.found ? `Tunarr was found, with ${state.channels} ${state.channels === 1 ? "channel" : "channels"}.`
      : state.address ? "Tunarr doesn't answer at this address." : "Tunarr wasn't found. If you have it, type its address. If you don't, you don't need this.";
    tv.at = 0;
    readLive();
  };
  const save = async (event) => {
    event.preventDefault();
    words.textContent = "Looking for Tunarr…";
    try { tell(await atlas("live/address", { address: address.value })); } catch { words.textContent = "That didn't work. An address looks like 192.168.1.20:8000."; }
  };
  atlas("live/address").then(tell).catch(() => { words.textContent = ""; });
  return el("section", { style: "max-width:640px" }, el("h1", {}, "Live TV"),
    el("p", {}, "Your own TV channels, made from your videos by a program called Tunarr. Atlas shows them when it finds it."),
    el("form", { class: "buttons", onsubmit: save }, address, el("button", { class: "main" }, "Save")), words);
}
