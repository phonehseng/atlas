// the player: plays the file as it is when the browser can, and lets jellyfin convert it when not
"use strict";

let playing = null;

/** what this browser can play by itself */
function abilities(most) {
  const test = document.createElement("video");
  const can = (kind) => test.canPlayType(kind) !== "";
  const video = ["h264", can('video/mp4; codecs="hvc1.2.4.L153"') && "hevc", can('video/mp4; codecs="av01.0.08M.10"') && "av1", "vp9"].filter(Boolean).join(",");
  const sound = ["aac", "mp3", "opus", "flac", can('audio/mp4; codecs="ac-3"') && "ac3", can('audio/mp4; codecs="ec-3"') && "eac3"].filter(Boolean).join(",");
  return {
    MaxStreamingBitrate: most, MaxStaticBitrate: most,
    DirectPlayProfiles: [{ Type: "Video", Container: "mp4,m4v,webm", VideoCodec: video, AudioCodec: sound }],
    TranscodingProfiles: [{ Type: "Video", Context: "Streaming", Protocol: "hls", Container: "mp4", VideoCodec: video.includes("hevc") ? "hevc,h264" : "h264", AudioCodec: "aac", MaxAudioChannels: "2", BreakOnNonKeyFrames: true }],
    // pictures as subtitles have to be drawn into the film
    SubtitleProfiles: [{ Format: "vtt", Method: "External" }, ...["pgssub", "dvdsub", "dvbsub"].map((Format) => ({ Format, Method: "Encode" }))],
  };
}

const clock = (seconds) => {
  const s = Math.max(0, Math.floor(seconds || 0)), two = (n) => String(n).padStart(2, "0");
  return (s >= 3600 ? Math.floor(s / 3600) + ":" + two(Math.floor(s / 60) % 60) : Math.floor(s / 60)) + ":" + two(s % 60);
};

function loadHls() {
  if (window.Hls) return Promise.resolve();
  return new Promise((done, failed) => document.head.append(Object.assign(document.createElement("script"), { src: "/hls.js", onload: done, onerror: failed })));
}

/** done once jellyfin knows where it was stopped, so the next page shows it. a jellyfin that is gone isn't waited for */
async function closePlayer() {
  const last = playing;
  playing = null;
  if (last) await Promise.race([last.close(), new Promise((done) => setTimeout(done, 1500))]);
}

async function openPlayer(id) {
  const number = page;
  const item = await jelly(`/Items/${id}?userId=${user()}`);
  const segments = await jelly(`/MediaSegments/${id}`).catch(() => null);
  let after = null;
  let show = item;
  if (item.SeriesId) {
    show = await jelly(`/Items/${item.SeriesId}?userId=${user()}`).catch(() => item);
    const near = await list(`/Shows/${item.SeriesId}/Episodes?userId=${user()}&adjacentTo=${id}`).catch(() => []);
    after = near[near.findIndex((one) => one.Id === id) + 1] || null;
  }
  if (number !== page) return;
  playing = new Player(item, segments?.Items || [], after, isAnime(show));
  await playing.start((item.UserData?.PlaybackPositionTicks || 0) / 1e7);
}

/** what people call a size. a wide film has no black bars in its file, so 1920 x 800 is 1080p as well */
const resolution = (width, height) => {
  const names = { 4320: "8K", 2160: "4K" };
  const lines = Math.max(height, (width * 9) / 16);
  const near = [4320, 2160, 1440, 1080, 720, 576, 480, 360].find((full) => Math.abs(lines / full - 1) < 0.08);
  return names[near] || `${near || Math.round(lines)}p`;
};

/** four corners: pointing out to fill the screen, pointing in to leave it */
const corners = (full) => `<svg viewBox="0 0 24 24" aria-hidden="true"><path d="${full
  ? "M9 4v5H4M15 4v5h5M9 20v-5H4M15 20v-5h5"
  : "M4 9V4h5M20 9V4h-5M4 15v5h5M20 15v5h-5"}"/></svg>`;

/** a video over the whole page, with controls that hide while nobody moves. what they do is for the kind of player */
class Screen {
  constructor() {
    this.closed = false;
    this.hls = null;
    this.video = el("video", { playsInline: true, crossOrigin: "anonymous" });
    this.stop = el("button", { onclick: () => this.toggle(), "aria-label": "Play or pause" }, "Pause");
    this.say = el("div", { class: "say", hidden: true });
    this.whole = el("button", { class: "sign", onclick: () => this.full() });
  }

  /** puts it on the page, with these controls above and below */
  open(top, low, ...more) {
    this.box = el("div", { id: "watch" }, this.video, this.say,
      el("div", { class: "over", onclick: (event) => event.target === event.currentTarget && this.toggle() },
        el("div", { class: "top" }, el("button", { onclick: () => this.leave() }, "‹ Back"), ...top), el("div", { class: "low" }, ...low)), ...more);
    document.body.append(this.box);
    this.video.addEventListener("play", () => { this.stop.textContent = "Pause"; });
    this.video.addEventListener("pause", () => { this.stop.textContent = "Play"; this.wake(); });
    this.keys = (event) => this.key(event);
    this.turned = () => {
      const full = Boolean(document.fullscreenElement);
      this.whole.innerHTML = corners(full);
      this.whole.title = full ? "Leave full screen" : "Full screen";
      this.whole.setAttribute("aria-label", this.whole.title);
    };
    this.turned();
    document.addEventListener("fullscreenchange", this.turned);
    addEventListener("keydown", this.keys);
    this.box.addEventListener("pointermove", () => this.wake());
    this.wake();
  }

  tell(words) {
    this.say.textContent = words;
    this.say.hidden = !words;
  }

  toggle() { if (this.video.paused) this.video.play(); else this.video.pause(); this.wake(); }
  leave() { if (history.length > 1) history.back(); else location.hash = "#/"; }

  full() {
    if (document.fullscreenElement) document.exitFullscreen();
    else if (this.box.requestFullscreen) this.box.requestFullscreen();
    else this.video.webkitEnterFullscreen?.(); // iphones only know this one
  }

  /** what the keys do */
  shortcuts() {
    return { " ": () => this.toggle(), k: () => this.toggle(), f: () => this.full(), m: () => { this.video.muted = !this.video.muted; } };
  }

  key(event) {
    if (event.target.matches?.("select, input[type=search]")) return;
    const does = this.shortcuts()[event.key];
    // a button that has the focus reacts to space itself
    if (does && !(event.key === " " && event.target.matches?.("button"))) {
      event.preventDefault();
      does();
    }
  }

  wake() {
    this.box.classList.remove("calm");
    clearTimeout(this.resting);
    this.resting = setTimeout(() => !this.video.paused && this.box.classList.add("calm"), 3000);
  }

  close() {
    this.closed = true;
    clearTimeout(this.resting);
    removeEventListener("keydown", this.keys);
    document.removeEventListener("fullscreenchange", this.turned);
    this.hls?.destroy();
    this.video.removeAttribute("src");
    this.video.load();
    if (document.fullscreenElement) document.exitFullscreen();
    this.box.remove();
  }
}

class Player extends Screen {
  constructor(item, segments, after, anime) {
    super();
    Object.assign(this, { item, segments, after, anime, sound: null, words: null, source: null });
    this.line = el("input", { type: "range", min: 0, max: 1, step: "any", value: 0, "aria-label": "Place in the film", oninput: () => this.seek(Number(this.line.value)) });
    this.time = el("span");
    this.size = el("span", { title: "Resolution of what is playing now" });
    this.jump = el("button", { class: "main next", hidden: true });
    this.speed = el("select", { "aria-label": "Speed", onchange: () => { this.video.playbackRate = Number(this.speed.value); } },
      ...[0.5, 0.75, 1, 1.25, 1.5, 2].map((rate) => el("option", { value: rate, selected: rate === 1 }, rate === 1 ? "Normal speed" : rate + "×")));
    this.quality = el("select", { "aria-label": "Quality", onchange: () => { kept.set("rate", this.quality.value); this.start(this.video.currentTime); } },
      ...[["", "Best quality"], ["8000000", "Less data"], ["3000000", "Slow internet"]].map(([value, name]) => el("option", { value, selected: value === kept.get("rate") }, name)));
    this.sounds = el("select", { "aria-label": "Sound", onchange: () => this.chooseSound(Number(this.sounds.value)) });
    this.subs = el("select", { "aria-label": "Subtitles", onchange: () => this.chooseWords(this.subs.value) });
    const name = item.SeriesName ? `${item.SeriesName} · S${item.ParentIndexNumber} E${item.IndexNumber} · ${item.Name}` : item.Name;
    this.about = `#/title/${item.SeriesId || item.Id}`;
    this.open([el("a", { href: this.about, title: item.SeriesName ? "Go to the show" : "Go to the movie", onclick: (event) => this.toTitle(event) }, el("b", {}, name))],
      [this.line, this.stop, el("button", { onclick: () => this.step(-10) }, "−10 s"), el("button", { onclick: () => this.step(10) }, "+10 s"), this.time, this.size,
        el("span", { class: "gap" }), this.sounds, this.subs, this.speed, this.quality, this.whole], this.jump);

    const on = (what, does) => this.video.addEventListener(what, does);
    on("timeupdate", () => this.tick());
    // also comes when jellyfin sends another quality
    on("resize", () => { this.size.textContent = this.video.videoWidth ? "· " + resolution(this.video.videoWidth, this.video.videoHeight) : ""; });
    on("play", () => this.report("Progress"));
    on("pause", () => this.report("Progress"));
    on("waiting", () => this.tell("Loading…"));
    on("playing", () => this.tell(""));
    // the next one only starts when this one is really over
    on("ended", () => (this.after ? location.replace(`#/watch/${this.after.Id}`) : this.leave()));
    this.gone = () => this.report("Stopped", true);
    addEventListener("pagehide", this.gone);
    this.reporter = setInterval(() => !this.video.paused && this.report("Progress"), 10000);
  }

  /** begins, or begins again with another sound, quality or subtitle, at this second */
  async start(at) {
    const turn = (this.turn = (this.turn || 0) + 1);
    this.tell("Loading…");
    if (this.source) this.report("Stopped");
    try {
      const most = Number(kept.get("rate")) || 200000000;
      const body = { UserId: user(), DeviceProfile: abilities(most), MaxStreamingBitrate: most, AutoOpenLiveStream: false };
      if (this.sound !== null) body.AudioStreamIndex = this.sound;
      body.SubtitleStreamIndex = this.drawn ?? -1;
      const answer = await jelly(`/Items/${this.item.Id}/PlaybackInfo?userId=${user()}`, body);
      if (turn !== this.turn || this.closed) return;
      const source = answer.MediaSources?.[0];
      if (!source) throw new Error(answer.ErrorCode || "nothing to play");
      this.source = source;
      this.session = answer.PlaySessionId;
      this.length = source.RunTimeTicks / 1e7;
      this.line.max = this.length;
      const other = this.spoken();
      if (other !== null) {
        this.sound = other;
        return this.start(at);
      }
      this.offer();
      this.hls?.destroy();
      this.hls = null;
      if (source.SupportsDirectPlay) {
        this.video.src = `${jellyfin}/Videos/${this.item.Id}/stream?static=true&mediaSourceId=${source.Id}&ApiKey=${kept.get("token")}`;
      } else {
        const address = jellyfin + source.TranscodingUrl;
        await loadHls().catch(() => {});
        if (turn !== this.turn || this.closed) return;
        if (window.Hls?.isSupported()) {
          // reads far ahead, so a weak moment of the internet passes unnoticed
          this.hls = new Hls({ startPosition: at, maxBufferLength: 300, maxMaxBufferLength: 900, maxBufferSize: 400e6, backBufferLength: 60 });
          this.hls.on(Hls.Events.ERROR, (_, problem) => problem.fatal && this.fail(problem.details));
          this.hls.loadSource(address);
          this.hls.attachMedia(this.video);
        } else this.video.src = address;
      }
      this.video.onerror = () => this.fail(this.video.error?.message);
      this.video.addEventListener("loadedmetadata", () => {
        if (at > 1 && Math.abs(this.video.currentTime - at) > 2) this.video.currentTime = at;
        this.video.playbackRate = Number(this.speed.value);
        this.showWords();
      }, { once: true });
      // a browser may insist on a click first
      await this.video.play().catch((why) => why.name === "NotAllowedError" && this.tell("Press play"));
      this.report("");
    } catch (why) {
      this.fail(why.message);
    }
  }

  fail(why) {
    console.error("player:", why);
    this.tell("This didn't play. Go back and try again.");
  }

  streams(kind) {
    return this.source.MediaStreams.filter((one) => one.Type === kind);
  }

  /** the sound in the language it should be heard in, when the video would begin with another one. null: it is fine as it is */
  spoken() {
    if (this.sound !== null || (!this.anime && kept.get("spoken") === "made")) return null;
    const language = this.anime && subbed() ? "ja" : myLanguage();
    const sounds = this.streams("Audio");
    const usual = sounds.find((one) => one.Index === this.source.DefaultAudioStreamIndex) || sounds[0];
    if (!usual || speaks(usual.Language, language)) return null;
    const mine = sounds.find((one) => speaks(one.Language, language) && !/comment|descri/i.test(one.DisplayTitle + one.Title));
    return mine ? mine.Index : null;
  }

  /** the sounds and subtitles there are. a language chosen once is chosen for every film */
  offer() {
    const name = (one) => one.DisplayTitle || one.Language || "Unknown";
    const sounds = this.streams("Audio");
    const now = this.sound ?? this.source.DefaultAudioStreamIndex;
    this.sounds.replaceChildren(...sounds.map((one) => el("option", { value: one.Index, selected: one.Index === now }, name(one))));
    this.sounds.hidden = sounds.length < 2;
    const subs = this.streams("Subtitle");
    if (this.words === null) {
      // without a choice they come when something else is spoken
      const heard = sounds.find((one) => one.Index === now)?.Language;
      // subbed anime needs them, also when they are off for the rest
      const chosen = this.anime && subbed() && speaks(heard, "ja") && kept.get("subs") === "off" ? myLanguage() : kept.get("subs");
      const wish = chosen || (heard && heard !== "und" && !speaks(heard, myLanguage()) ? myLanguage() : "off");
      const right = (one) => one.IsTextSubtitleStream && (one.Language === wish || Boolean(LANGUAGES[wish]) && speaks(one.Language, wish));
      // one in a file of its own comes at once. for one inside the film jellyfin first reads all of the film
      const whole = subs.filter((one) => right(one) && !one.IsForced);
      // some only translate signs and songs
      const partial = (one) => /sign|song/i.test(`${one.DisplayTitle} ${one.Title}`);
      const plain = (list) => list.find((one) => !one.IsHearingImpaired && !partial(one)) || list.find((one) => !partial(one)) || list[0];
      const fit = plain(whole.filter((one) => one.IsExternal)) || plain(whole) || subs.find(right);
      this.words = fit ? fit.Index : -1;
    }
    this.subs.replaceChildren(el("option", { value: -1 }, "No subtitles"), ...subs.map((one) => el("option", { value: one.Index, selected: one.Index === this.words }, name(one))));
    this.subs.hidden = !subs.length;
  }

  /** for anime this is the choice between subbed and dubbed, so the next episodes begin that way too */
  chooseSound(index) {
    this.sound = index;
    const language = this.streams("Audio").find((one) => one.Index === index)?.Language;
    if (this.anime && (speaks(language, "ja") || speaks(language, myLanguage()))) {
      kept.set("anime", speaks(language, "ja") ? "subbed" : "dubbed");
      this.words = null; // the other sound needs others, or none
      this.drawn = undefined;
    }
    this.start(this.video.currentTime);
  }

  chooseWords(value) {
    this.words = Number(value);
    const one = this.streams("Subtitle").find((sub) => sub.Index === this.words);
    kept.set("subs", one?.Language || "off");
    const drawn = one && !one.IsTextSubtitleStream ? one.Index : undefined;
    if (drawn !== this.drawn) {
      this.drawn = drawn;
      this.start(this.video.currentTime);
    } else this.showWords();
  }

  showWords() {
    this.video.replaceChildren();
    const one = this.streams("Subtitle").find((sub) => sub.Index === this.words && sub.IsTextSubtitleStream);
    if (!one) return;
    const track = el("track", { kind: "subtitles", srclang: one.Language || "en", default: true,
      src: `${jellyfin}/Videos/${this.item.Id}/${this.source.Id}/Subtitles/${one.Index}/0/Stream.vtt?ApiKey=${kept.get("token")}` });
    this.video.append(track);
    track.track.mode = "showing";
  }

  tick() {
    const at = this.video.currentTime;
    // not every browser says that it goes on after a pause for loading, but then the time moves
    const moved = at - (this.before ?? at);
    this.before = at;
    if (moved > 0 && moved < 2 && !this.video.paused && !this.video.seeking) this.tell("");
    this.line.value = at;
    this.time.textContent = `${clock(at)} / ${clock(this.length)}`;
    const inside = this.segments.find((one) => at >= one.StartTicks / 1e7 && at < one.EndTicks / 1e7 - 1);
    const outro = inside?.Type === "Outro" && this.after;
    this.jump.hidden = !(outro || inside?.Type === "Intro");
    if (!this.jump.hidden) {
      this.jump.textContent = outro ? "Next episode" : "Skip intro";
      this.jump.onclick = () => (outro ? location.replace(`#/watch/${this.after.Id}`) : this.seek(inside.EndTicks / 1e7));
    }
  }

  /** tells jellyfin where we are, so every tv and phone goes on from there */
  report(what, leaving) {
    if (!this.source) return;
    const body = { ItemId: this.item.Id, MediaSourceId: this.source.Id, PlaySessionId: this.session, PositionTicks: Math.round(this.video.currentTime * 1e7),
      IsPaused: this.video.paused, CanSeek: true, PlayMethod: this.source.SupportsDirectPlay ? "DirectPlay" : "Transcode" };
    const path = "/Sessions/Playing" + (what && "/" + what);
    if (leaving) {
      fetch(jellyfin + path, { method: "POST", keepalive: true, headers: { "Content-Type": "application/json", Authorization: `MediaBrowser Token="${kept.get("token")}"` }, body: JSON.stringify(body) });
    } else return jelly(path, body).catch(() => {});
  }

  seek(to) { this.video.currentTime = Math.min(Math.max(to, 0), this.length - 1); this.tick(); }
  step(by) { this.seek(this.video.currentTime + by); this.wake(); }

  /** to the page of what is playing. it takes the player's place, so that one step back doesn't start the film again */
  toTitle(event) {
    if (event.ctrlKey || event.metaKey || event.shiftKey) return; // these open another tab or window
    event.preventDefault();
    // often the film was started there, and then it is one step back
    if (main.dataset.at === this.about) this.leave(); else location.replace(this.about);
  }

  shortcuts() {
    return { ...super.shortcuts(), ArrowLeft: () => this.step(-10), ArrowRight: () => this.step(10) };
  }

  close() {
    const told = this.report("Stopped");
    clearInterval(this.reporter);
    removeEventListener("pagehide", this.gone);
    super.close();
    return told;
  }
}
