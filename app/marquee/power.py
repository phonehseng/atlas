"""turns the download side of the stack on when it is wanted and off again when it isn't

atlas plays films without any of the other programs. searching for something new needs seerr, and getting it needs
sonarr, radarr, prowlarr, qbittorrent and their helpers. this module starts them the moment they are needed, watches
what they are doing, and closes them once nothing worth finishing is left

nothing happens in the "always" mode (the default until the person agrees to the switch, see marquee.power_setup):
atlas then leaves every program alone, as older versions did"""
import json
import os
import re
import socket
import threading
import time
import xml.etree.ElementTree as ET
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass
from functools import lru_cache
from pathlib import Path
from urllib.parse import urlsplit

import psutil
import requests

from . import settings, taskman

OFF, FIND, GET = 0, 1, 2       # nothing; searching for new titles; getting them
EXTRA = 9                      # programs a normal download doesn't need
TICK = 15                      # seconds between looks at what is going on, only while something is on
STALLED = 30 * 60              # a download that hasn't moved for this long no longer keeps things on
IMPORT_GRACE = 30 * 60         # how long a finished download may take to reach the library
READY_WAIT = 120               # the slowest start worth waiting for, on an old pc with a hard drive
RETRIES = 3                    # restarts of a program that keeps closing before atlas gives up on it
DAY = 86400

# id: (name, what it does in plain words, the level that needs it, usual port). start order; stopping goes by WAVES.
# mediasorter comes first because it also holds the vpn kill switch
PARTS = {
    "mediasorter": ("MediaSorter", "Tidies finished downloads", GET, None),
    "jellyfin": ("Jellyfin", "Shows the library on TVs and phones", GET, 8096),
    "seerr": ("Seerr", "Finds new films and shows", FIND, 5055),
    "qbittorrent": ("qBittorrent", "Downloads", GET, 8080),
    "prowlarr": ("Prowlarr", "Looks up where to download from", GET, 9696),
    "byparr": ("Byparr", "Helps Prowlarr reach some sites", GET, 8191),
    "trawl": ("trawl", "Helps Prowlarr reach some sites", GET, 8190),
    "sonarr": ("Sonarr", "Gets shows and anime", GET, 8989),
    "radarr": ("Radarr", "Gets films", GET, 7878),
    "bazarr": ("Bazarr", "Gets subtitles", GET, 6767),
    "unpackerr": ("Unpackerr", "Unpacks downloads", GET, None),
    "cleanuparr": ("Cleanuparr", "Clears failed downloads", GET, 11011),
    "hub": ("Media Hub", "Checks requests and backups", GET, 8585),
    "lidarr": ("Lidarr", "Gets music", EXTRA, 8686),
    "qui": ("Qui", "Another view of qBittorrent", EXTRA, 7476),
    "autobrr": ("autobrr", "Grabs releases as they are announced", EXTRA, 7474),
    "jfago": ("jfa-go", "Invites people to Jellyfin", EXTRA, 8056),
    "requestrr": ("Requestrr", "Takes requests from Discord", EXTRA, 4545),
}
ALIASES = {"mediasorterwatcher": "mediasorter", "mediahub": "hub", "recyclarrweeklysync": "recyclarr"}
CHORES = {"recyclarr": 7 * DAY}     # scheduled jobs that need the programs running: atlas runs them when due
JOBS = ("recyclarr", "healthcheck", "backup", "restore")
SERVICES = {"jellyfin": ("JellyfinServer",), "radarr": ("Radarr",), "sonarr": ("Sonarr",), "prowlarr": ("Prowlarr",),
            "lidarr": ("Lidarr",)}
# the hub goes first: its watchdog would start the others again. mediasorter goes last: it guards the vpn
WAVES = (("hub", "autobrr", "qui", "jfago", "requestrr", "cleanuparr"),
         ("sonarr", "radarr", "lidarr", "bazarr", "seerr", "unpackerr"),
         ("prowlarr", "byparr", "trawl", "qbittorrent"), ("mediasorter", "jellyfin"))
ESSENTIAL = {FIND: ("seerr",), GET: ("seerr", "sonarr", "radarr", "prowlarr", "qbittorrent")}

pool = ThreadPoolExecutor(max_workers=12, thread_name_prefix="power")


class Asleep(requests.ConnectionError):
    """raised instead of a slow connection error while atlas knows the program is switched off"""


@dataclass
class Part:
    id: str
    task: taskman.Task = None
    service: str = ""
    url: str = ""
    key: str = ""

    @property
    def name(self):
        return PARTS[self.id][0]

    @property
    def tier(self):
        return PARTS[self.id][2]


# ------------------------------------------------------------------ finding the programs
def ident(name):
    n = re.sub(r"[^a-z0-9]", "", name.lower())
    return ALIASES.get(n, n)


def _config():
    from . import stack
    cfg = stack.stack_config()
    return cfg if cfg and cfg.get("platform") != "docker" else None


def folders():
    """where the scheduled tasks may live: the installer's folder, then the ones older hand-made setups use"""
    dev = os.environ.get("MARQUEE_DEV_TASK_FOLDER")
    if dev:
        return [dev]
    own = (_config() or {}).get("task_folder")
    return ([own.rstrip("\\")] if own else []) + ["\\Media Stack", "\\Media Server"]


def _servarr_config(task, name):
    """port and api key from an *arr app's own config.xml, for setups atlas's installer didn't make"""
    dirs = [a.split("=", 1)[1] for a in (task.args if task else []) if a.lower().startswith(("-data=", "/data="))]
    dirs.append(os.path.join(os.environ.get("ProgramData", r"C:\ProgramData"), name))
    for d in dirs:
        try:
            x = ET.parse(Path(d) / "config.xml").getroot()
            base = (x.findtext("UrlBase") or "").strip("/")
            return f"http://127.0.0.1:{x.findtext('Port')}" + (f"/{base}" if base else ""), x.findtext("ApiKey") or ""
        except (OSError, ET.ParseError):
            continue
    return "", ""


def discover():
    """({id: Part}, {id: Task} of the scheduled jobs) on this pc"""
    parts, jobs = {}, {}
    cfg = (_config() or {}).get("apps") or {}
    for folder in folders():
        found = taskman.tasks(folder)
        for t in found:
            i = ident(t.name)
            if i in PARTS:
                parts.setdefault(i, Part(i, task=t))
            elif i in JOBS:
                jobs.setdefault(i, t)
        if any(p.task for p in parts.values()):
            break  # one stack per pc: a leftover folder from an older setup is ignored
    if not parts:
        return {}, {}
    if not os.environ.get("MARQUEE_DEV_TASK_FOLDER"):
        for i, names in SERVICES.items():
            name = next((n for n in names if i not in parts and taskman.service(n)), None)
            if name:
                parts[i] = Part(i, service=name)
    for i, p in parts.items():
        port = PARTS[i][3]
        known = cfg.get(i) or {}
        p.url, p.key = (known.get("url") or "").rstrip("/"), known.get("key") or ""
        if i in ("sonarr", "radarr", "prowlarr", "lidarr") and not (p.url and p.key):
            url, key = _servarr_config(p.task, p.name)
            p.url, p.key = p.url or url, p.key or key
        p.url = p.url or (f"http://127.0.0.1:{port}" if port else "")
    return {i: parts[i] for i in PARTS if i in parts}, jobs


@lru_cache(maxsize=1)
def _here():
    """every name and address this pc answers to"""
    own = {a.address for nic in psutil.net_if_addrs().values() for a in nic if a.family == socket.AF_INET}
    return own | {"localhost", "127.0.0.1", "::1", socket.gethostname().lower()}


# ------------------------------------------------------------------ the vpn
class Vpn:
    """what the setup says about the vpn. guarded programs are never started while it is down: their searches would
    leave from the home connection. qbittorrent is tied to the vpn's network adapter, so it is safe either way"""

    def __init__(self, parts):
        self.adapter, self.guarded, self.state = "", set(), None
        v = (_config() or {}).get("vpn") or {}
        self.adapter = v.get("adapter") or ""
        sorter = parts.get("mediasorter")
        script = next((a for a in (sorter.task.args if sorter and sorter.task else []) if a.lower().endswith("mediasorter.py")), "")
        if not script:
            return
        home = Path(script).parent
        try:
            apps = json.loads((home / "config.json").read_text(encoding="utf-8-sig")).get("vpn_apps") or []
            guard = (home / "vpnguard.py").read_text(encoding="utf-8")
        except (OSError, ValueError):
            return
        self.guarded = {ident(a["task"]) for a in apps if a.get("task")}
        m = re.search(r'^VPN_ADAPTER\s*=\s*["\'](.+?)["\']', guard, re.M)
        if self.guarded and m:
            self.adapter = self.adapter or m.group(1)
            self.state = home / "data" / "vpnguard.json"

    def up(self):
        """True or False, or None when this setup doesn't use a vpn"""
        if not self.adapter:
            return None
        nic = psutil.net_if_stats().get(self.adapter)
        return bool(nic and nic.isup)

    def held(self):
        """programs that must stay off right now"""
        if not self.guarded:
            return set()
        if self.up() is False:
            return self.guarded
        try:  # the kill switch waits a little after the vpn returns, then starts what it paused by itself
            s = json.loads(self.state.read_text(encoding="utf-8"))
            return {ident(t) for t in s.get("tasks") or []} if s.get("locked") else set()
        except (OSError, ValueError):
            return set()


# ------------------------------------------------------------------ the manager
class Power:
    def __init__(self, app=None):
        self.app = app
        self.parts, self.jobs, self.vpn = {}, {}, None
        self.level = OFF            # what is wanted
        self.phase = "off"          # off | starting | on | stopping
        self.last = time.time()     # when something last needed it
        self.why = ""
        self.problems = {}          # id -> a sentence about why it isn't running
        self.tries = {}
        self.moved = {}             # torrent -> (bytes done, when that last changed)
        self.acts = []
        self.live = set()           # ids seen running at the last look
        self.hold_until = 0
        self.ops = threading.RLock()        # one start or stop at a time
        self.wake = threading.Event()
        self.ready = threading.Condition()
        self.thread = None

    # -------------------------------------------------------------- set up
    @property
    def auto(self):
        return bool(self.parts) and settings.load().get("power_mode") == "auto"

    def load(self):
        try:
            self.parts, self.jobs = discover()
            self.vpn = Vpn(self.parts)
        except Exception as e:
            print("power: could not look for the programs:", type(e).__name__, e)
            self.parts, self.jobs = {}, {}
        return self

    def start(self):
        """atlas opened: find the programs, and take note of any that are already running"""
        self.load()
        self.look()
        if self.auto and self.live - self.kept():
            self.level, self.phase, self.last = GET, "on", time.time()
        if self.auto:
            self._start_missing(OFF)  # only the ones that are meant to stay on
        self.thread = threading.Thread(target=self._loop, daemon=True, name="power")
        self.thread.start()
        self.changed()
        if self.auto and self.due_check():
            threading.Timer(60, self._daily).start()  # after the window has settled

    def kept(self):
        return set(settings.load().get("power_keep") or [])

    def wanted(self, level):
        extra = set(settings.load().get("power_extra") or [])
        return [p for i, p in self.parts.items() if p.tier <= level or i in self.kept() or (level == GET and i in extra)]

    def look(self):
        """which programs are running now"""
        procs = taskman.running({i: taskman.Match.of(p.task) for i, p in self.parts.items() if p.task})
        live = {i for i, found in procs.items() if found}
        for i, p in self.parts.items():
            if p.service and (taskman.service(p.service) or {}).get("status") in ("running", "start_pending"):
                live.add(i)
        self.live = live
        return procs

    # -------------------------------------------------------------- asking for it
    def touch(self):
        self.last = time.time()

    def hold(self, seconds):
        """stay on for at least this long, e.g. just after a request, before any download has appeared"""
        self.hold_until = max(self.hold_until, time.time() + seconds)

    def need(self, level, why="", wait=0):
        """switch on what `level` needs. returns True once it answers, waiting up to `wait` seconds for that"""
        if not self.auto:
            return True
        self.touch()
        with self.ready:
            if self.phase == "on" and self.level >= level:
                return True
            if self.level < level or self.phase in ("off", "stopping"):
                self.level, self.why = max(level, self.level if self.phase in ("on", "starting") else OFF), why
                self.phase = "starting"
                threading.Thread(target=self._up, args=(self.level,), daemon=True, name="power-up").start()
        self.changed()
        if not wait:
            return False
        with self.ready:
            self.ready.wait_for(lambda: self.phase != "starting" or self.level < level, wait)
            return self.phase == "on" and self.level >= level

    def serves(self, part, base):
        """is `base` this pc's own copy of the program? (one on another computer is never atlas's to switch)"""
        return part in self.parts and (not base or urlsplit(base).hostname in _here())

    def asleep(self, part, base=""):
        """atlas knows this program is off, so there is no point in calling it"""
        if not self.serves(part, base) or not self.auto or part in self.kept():
            return False
        return self.phase in ("off", "stopping") or self.parts[part].tier > self.level

    # -------------------------------------------------------------- starting
    def _up(self, level):
        with self.ops:
            if self.level != level or self.phase != "starting":
                return  # switched off again, or asked for more, while this waited its turn
            self.problems.clear()
            self.tries.clear()
            self._start_missing(level)
            end = time.time() + READY_WAIT
            waiting = [i for i in ESSENTIAL[level] if i in self.live or i in self.parts and i not in self.problems]
            while waiting and time.time() < end and self.level == level and self.phase == "starting":
                oks = list(pool.map(lambda i: answers(self.parts[i]), waiting))
                waiting = [i for i, ok in zip(waiting, oks) if not ok]
                if waiting:
                    time.sleep(0.7)
            for i in waiting:
                self.problems.setdefault(i, f"{self.parts[i].name} is taking very long to start")
            with self.ready:
                if self.phase == "starting" and self.level == level:
                    self.phase = "on"
                    self.touch()
                self.ready.notify_all()
        if level == GET:
            self._remember(last_get=time.time())
            if self.app and self.app.jf.configured:
                self.app.jf.ping()
        self.wake.set()
        self.changed()

    def _start_missing(self, level):
        self.look()
        held = self.vpn.held() if self.vpn else set()
        for p in self.wanted(level):
            if p.id in self.live:
                self.problems.pop(p.id, None)
            elif p.id in held:
                self.problems[p.id] = f"{p.name} waits for the VPN to connect"
            elif self.tries.get(p.id, 0) <= RETRIES:
                self.tries[p.id] = self.tries.get(p.id, 0) + 1
                self._start(p)
            else:
                self.problems[p.id] = f"{p.name} keeps closing by itself"

    def _start(self, p):
        try:
            if p.service:
                taskman.service_do("start", p.service)
            else:
                taskman.run(p.task)
            self.live.add(p.id)
            self.problems.pop(p.id, None)
        except taskman.NeedsPermission:
            self.problems[p.id] = f"Windows won't let Atlas start {p.name} yet"
        except OSError as e:
            print("power: start failed:", p.id, e)
            self.problems[p.id] = f"{p.name} couldn't start"

    # -------------------------------------------------------------- stopping
    def off(self, why=""):
        """close everything atlas manages. blocks until it's done"""
        if not self.auto:
            return
        with self.ready:
            if self.phase == "off":
                return
            self.level, self.phase, self.why = OFF, "stopping", why
            self.ready.notify_all()
        self.changed()
        with self.ops:
            if self.phase != "stopping":
                return  # wanted again before it began
            procs = self.look()
            kept = self.kept()
            for wave in WAVES:
                todo = [self.parts[i] for i in wave if i in self.live and i not in kept]
                list(pool.map(lambda p: self._stop(p, procs.get(p.id) or []), todo))
                if self.phase != "stopping":
                    return  # wanted again: whatever is still running stays, _up starts the rest
            self.look()
            with self.ready:
                if self.phase == "stopping":
                    self.phase = "off"
                self.acts = []
                self.ready.notify_all()
        self.changed()

    def _stop(self, p, procs):
        """ask first, so databases and torrents are saved; only a program that ignores that is ended"""
        try:
            if p.service:
                taskman.service_do("stop", p.service)
                for _ in range(60):
                    if (taskman.service(p.service) or {}).get("status") != "stop_pending":
                        break
                    time.sleep(0.5)
                return
            asked = ask_to_quit(p)
            left = taskman.gone(procs, (60 if p.id == "qbittorrent" else 20) if asked else 0)
            taskman.end(p.task)
            if left:
                left = taskman.kill(left)
            if left:
                self.problems[p.id] = f"{p.name} didn't close"
        except taskman.NeedsPermission:
            self.problems[p.id] = f"Windows won't let Atlas close {p.name} yet"
        except OSError as e:
            print("power: stop failed:", p.id, e)

    # -------------------------------------------------------------- watching
    def _loop(self):
        while True:
            self.wake.wait(TICK if self.phase != "off" else None)
            self.wake.clear()
            if self.phase == "on" and self.auto:
                try:
                    self.tick()
                except Exception as e:
                    print("power: check failed:", type(e).__name__, e)

    def tick(self):
        before = [a["text"] for a in self.acts]
        self.acts = self.activity()
        now = time.time()
        if any(a["important"] for a in self.acts) or now < self.hold_until:
            self.touch()
        self._start_missing(self.level)  # one that closed by itself, or was waiting for the vpn
        if now - self.last > self.idle_after():
            if self.level == GET and self._chore():
                return
            self.off("idle")
        elif before != [a["text"] for a in self.acts]:
            self.changed()

    def idle_after(self):
        return max(2, int(settings.load().get("power_idle_min") or 10)) * 60

    def activity(self):
        """what would be interrupted by switching off now: [{kind, text, important}]"""
        jobs = [pool.submit(fn) for fn in (lambda: downloads(self), lambda: arr_work(self), lambda: watching(self),
                                           lambda: tidying(self))]
        out = []
        for j in jobs:
            try:
                out += j.result(timeout=15)
            except Exception as e:
                print("power: could not check:", type(e).__name__, e)
        return sorted(out, key=lambda a: not a["important"])

    # -------------------------------------------------------------- things that are due
    def _state(self):
        try:
            return json.loads((settings.DIR / "power.json").read_text(encoding="utf-8"))
        except (OSError, ValueError):
            return {}

    def _remember(self, **kw):
        settings.DIR.mkdir(parents=True, exist_ok=True)
        (settings.DIR / "power.json").write_text(json.dumps(self._state() | kw), encoding="utf-8")

    def due_check(self):
        """new episodes are looked for once a day, if the person wants that (sonarr does it itself on starting)"""
        return settings.load().get("power_daily") and time.time() - (self._state().get("last_get") or 0) > 20 * 3600

    def _daily(self):
        if getattr(self.app.player, "playing", False):
            threading.Timer(900, self._daily).start()  # a film has the pc to itself
        elif self.auto and self.due_check():
            self.need(GET, "daily")

    def _chore(self):
        """run one overdue scheduled job before switching off. True when one was started"""
        done = self._state().get("chores") or {}
        for i, every in CHORES.items():
            t = self.jobs.get(i)
            if t and time.time() - (done.get(i) or 0) > every:
                self._remember(chores=done | {i: time.time()})
                try:
                    taskman.run(t)
                except OSError as e:
                    print("power: job failed to start:", i, e)
                    continue
                self.hold(180)
                self.touch()
                return True
        return False

    # -------------------------------------------------------------- telling the page
    def status(self):
        s = settings.load()
        idle = max(0, int(self.idle_after() - (time.time() - self.last))) if self.phase == "on" and self.auto else None
        kept, extra = self.kept(), set(s.get("power_extra") or [])
        return {"available": bool(self.parts), "mode": "auto" if self.auto else "always", "phase": self.phase,
                "level": self.level, "why": self.why, "text": self.text(), "activity": self.acts,
                "busy": any(a["important"] for a in self.acts), "idle_left": idle,
                "vpn": self.vpn.up() if self.vpn else None, "idle_min": self.idle_after() // 60,
                "daily": bool(s.get("power_daily")),
                "parts": [{"id": i, "name": p.name, "does": PARTS[i][1], "running": i in self.live, "keep": i in kept,
                           "extra": p.tier == EXTRA, "with_downloads": i in extra, "url": p.url,
                           "problem": self.problems.get(i)} for i, p in self.parts.items()]}

    def text(self):
        if not self.auto:
            return "Always on"
        if self.phase == "off":
            return "Off"
        if self.phase == "starting":
            return "Starting search" if self.level == FIND else "Starting downloads"
        if self.phase == "stopping":
            return "Turning off"
        first = next((a["text"] for a in self.acts if a["important"]), None)
        return first or ("Ready to search" if self.level == FIND else "On, nothing to do")

    def changed(self):
        if self.app and getattr(self.app, "window", None):
            self.app.notify_ui("power", self.status())


# ------------------------------------------------------------------ talking to the programs
def _get(p, path, timeout=4, **params):
    r = requests.get(p.url + path, params=params, headers={"X-Api-Key": p.key} if p.key else None, timeout=timeout)
    r.raise_for_status()
    return r.json()


def answers(p):
    if not p.url:
        return True
    try:
        return requests.get(p.url + ("/ping" if p.id in ("sonarr", "radarr", "prowlarr") else "/"), timeout=3,
                            allow_redirects=False).status_code < 500
    except requests.RequestException:
        return False


def ask_to_quit(p):
    """True when the program was asked to close by itself"""
    try:
        if p.id == "qbittorrent":
            return requests.post(p.url + "/api/v2/app/shutdown", timeout=5).ok
        if p.id in ("sonarr", "radarr", "prowlarr", "lidarr") and p.key:
            api = "v3" if p.id in ("sonarr", "radarr") else "v1"
            return requests.post(f"{p.url}/api/{api}/system/shutdown", headers={"X-Api-Key": p.key}, timeout=5).ok
    except requests.RequestException:
        pass
    return False


# ------------------------------------------------------------------ what's going on
def act(kind, text, important=True, **kw):
    return {"kind": kind, "text": text, "important": important, **kw}


def _title(name):
    """a readable name for a release: "The.Show.S01E02.1080p.WEB" -> "The Show S01E02" """
    n = re.sub(r"[._]+", " ", re.sub(r"^\[[^\]]*\]\s*", "", name or "")).strip()
    m = re.match(r"(.+?\bS\d{1,2}(?:E\d{1,3})?\b)", n, re.I) or re.match(r"(.+?)\s*[\[(]?\b(?:19|20)\d{2}\b", n)
    return (m.group(1) if m else n).strip(" -[(")[:70]


def downloads(pw):
    p = pw.parts.get("qbittorrent")
    if not p or p.id not in pw.live:
        return []
    out, now, seen, seeding = [], time.time(), set(), 0
    for t in _get(p, "/api/v2/torrents/info"):
        state, key = t.get("state") or "", t.get("hash")
        if t.get("progress", 0) >= 1:
            seeding += state in ("uploading", "forcedUP", "stalledUP")
            continue
        if state in ("pausedDL", "stoppedDL", "error", "missingFiles"):
            continue
        seen.add(key)
        done, since = pw.moved.get(key, (None, now))
        if t.get("completed") != done or state.startswith(("checking", "moving")):
            since = now
        pw.moved[key] = (t.get("completed"), since)
        stuck = now - since > STALLED
        pct = int(100 * t.get("progress", 0))
        out.append(act("download", f"{_title(t.get('name'))}: nobody is sharing it right now" if stuck else
                       f"Downloading {_title(t.get('name'))} ({pct}%)", not stuck, progress=t.get("progress", 0),
                       eta=t.get("eta")))
    for key in set(pw.moved) - seen:
        pw.moved.pop(key)
    if seeding:
        out.append(act("seeding", f"Sharing {seeding} finished download{'s' * (seeding != 1)} with others", False))
    return out


SEARCHES = {"EpisodeSearch", "SeasonSearch", "SeriesSearch", "MoviesSearch", "MissingEpisodeSearch", "MissingMoviesSearch"}
FILING = {"ManualImport", "MoveSeries", "BulkMoveSeries", "MoveMovie", "BulkMoveMovie", "RenameFiles", "RenameSeries",
          "RenameMovie", "DownloadedEpisodesScan", "DownloadedMoviesScan"}


def arr_work(pw):
    out = []
    for i in ("sonarr", "radarr"):
        p = pw.parts.get(i)
        if not p or i not in pw.live or not p.key:
            continue
        try:
            running = [c for c in _get(p, "/api/v3/command") if c.get("status") in ("started", "queued")]
            queue = _get(p, "/api/v3/queue", timeout=8, pageSize=100).get("records") or []
        except (requests.RequestException, ValueError):
            continue  # still starting, or busy: the next look asks again
        names = {c.get("name") for c in running}
        what = "films" if i == "radarr" else "episodes"
        if names & SEARCHES:
            out.append(act("search", f"Looking for {what} to download"))
        if names & FILING:
            out.append(act("import", f"Moving {what} into your library"))
        for q in queue:
            if q.get("trackedDownloadState") == "importing":
                out.append(act("import", f"Adding {_title(q.get('title'))} to your library"))
    return out


def watching(pw):
    """someone watching on another device through jellyfin"""
    if "jellyfin" not in pw.live or "jellyfin" in pw.kept() or not pw.app or not pw.app.jf.online:
        return []
    from .jellyfin import DEVICE_ID
    out = []
    for s in pw.app.jf.get("/Sessions", timeout=5, activeWithinSeconds=120) or []:
        item = s.get("NowPlayingItem")
        if item and not str(s.get("DeviceId") or "").startswith(DEVICE_ID):
            out.append(act("watching", f"{s.get('UserName') or 'Someone'} is watching {item.get('SeriesName') or item.get('Name')} "
                                       f"on {s.get('DeviceName') or 'another device'}"))
    return out


def tidying(pw):
    """a finished file being cleaned up, or a finished download that isn't in the library yet"""
    out = []
    p = pw.parts.get("mediasorter")
    if p and p.task:
        for proc in taskman.running({"m": taskman.Match.of(p.task)})["m"]:
            try:
                if proc.name().lower() in ("mkvmerge.exe", "ffmpeg.exe"):
                    out.append(act("tidy", "Tidying a finished download"))
                    break
            except psutil.Error:
                pass
    arr = getattr(pw.app, "arrivals", None)
    for c in (arr.list()["ready"] if arr else []):
        if time.time() - (c.get("added") or 0) < IMPORT_GRACE:
            out.append(act("import", f"Adding {c.get('series') or c.get('name')} to your library"))
    return out


def own_work(app):
    """atlas's own jobs, which end with atlas whatever the other programs do"""
    out = []

    def check(fn):
        try:
            out.extend(fn() or [])
        except Exception as e:
            print("power: could not check atlas's own work:", type(e).__name__, e)

    def uploads():
        from . import share
        n = sum(r.get("status") in ("queued", "uploading") for r in share._store()["shares"].values())
        return [act("upload", f"Uploading {n} video{'s' * (n != 1)} to Google Drive", resumes=True)] if n else []

    def shrinking():
        from . import shrink
        cur = shrink._job.current if shrink._job else None
        return [act("shrink", f"Making {cur['title']} smaller ({int(cur['progress'] * 100)}%)")] if cur else []

    def casting():
        from .cast import session
        return [act("cast", "Playing on your TV")] if session.current is not None else []

    def phones():
        from .mobile import stream
        n = len(stream.active())
        return [act("watching", f"{n} phone{'s' * (n != 1)} watching from this PC")] if n else []

    for fn in (uploads, shrinking, casting, phones):
        check(fn)
    return out


POWER = Power()
