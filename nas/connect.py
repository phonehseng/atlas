#!/usr/bin/env python3
# connects the programs on the nas to each other and to the media folders, so nobody has to open their pages
# safe to run again: what is there already is left as it is
import http.cookiejar
import json
import re
import subprocess
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
import xml.etree.ElementTree as ET
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

HERE = Path(__file__).resolve().parent
MEDIA = "/data/media"


def setting(name, usual):
    """from .env, where a value may be in quotes"""
    lines = (HERE / ".env").read_text().splitlines()
    values = [line.split("=", 1)[1].strip("'\"") for line in lines if line.startswith(f"{name}=")]
    return (values or [""])[-1] or usual


# a second atlas on the same machine has another name, and a port that was taken is another one
PROJECT = setting("COMPOSE_PROJECT_NAME", "atlas")
NEAR = setting("LISTEN", "127.0.0.1").replace("0.0.0.0", "127.0.0.1")

# public ones that need no account. True: it checks for a real browser first
SITES = {"yts": False, "1337x": True, "eztv": True, "nyaasi": False, "animetosho": False, "shanaproject": False}

# folders and files anyone can read in a file browser, and that jellyfin and plex recognise
NAMES = {
    "radarr": {
        "renameMovies": True,
        "replaceIllegalCharacters": True,
        "colonReplacementFormat": "smart",
        "standardMovieFormat": "{Movie Title} ({Release Year}) [{Quality Full}]",
        "movieFolderFormat": "{Movie Title} ({Release Year}) [tmdbid-{TmdbId}]"
    },
    "sonarr": {
        "renameEpisodes": True,
        "replaceIllegalCharacters": True,
        "colonReplacementFormat": 4,
        "customColonReplacementFormat": "",
        "multiEpisodeStyle": 5,
        "standardEpisodeFormat": "{Series Title} - S{season:00}E{episode:00} - {Episode Title} [{Quality Full}]",
        "dailyEpisodeFormat": "{Series Title} - {Air-Date} - {Episode Title} [{Quality Full}]",
        "animeEpisodeFormat": "{Series Title} - S{season:00}E{episode:00} - {absolute:000} - {Episode Title} [{Quality Full}]",
        "seriesFolderFormat": "{Series TitleYear} [tvdbid-{TvdbId}]",
        "seasonFolderFormat": "Season {season:00}",
        "specialsFolderFormat": "Season 00"
    }
}


class Program:
    """one of the programs, reached from the nas itself with the key it made for itself"""

    def __init__(self, name, port, version):
        self.name = name
        self.port = port
        near = f"http://{NEAR}:{setting(f'{name.upper()}_PORT', port)}"
        self.base = f"{near}/api/{version}/"
        # the first start takes a while, and only then it has a key
        for _ in range(60):
            try:
                urllib.request.urlopen(f"{near}/ping", timeout=5).close()
                self.key = ET.parse(HERE / "data" / name / "config.xml").getroot().findtext("ApiKey")
                return
            except (OSError, ET.ParseError):
                time.sleep(3)
        sys.exit(f"{name} doesn't answer. This shows why: docker compose logs {name}")

    def call(self, path, body=None, method=None):
        data = None if body is None else json.dumps(body).encode()
        request = urllib.request.Request(self.base + path, data, method=method)
        request.add_header("X-Api-Key", self.key)
        request.add_header("Content-Type", "application/json")
        try:
            with urllib.request.urlopen(request, timeout=60) as answer:
                return json.loads(answer.read() or "null")
        except urllib.error.HTTPError as error:
            sys.exit(f"{self.name} refused {path}: {error.read().decode()[:400]}")


def filled(schema, name, values):
    """a form of the program's own, with these answers in it"""
    for field in schema["fields"]:
        if field["name"] in values:
            field["value"] = values[field["name"]]
    return schema | {"name": name}


def library(program, folder):
    path = f"{MEDIA}/{folder}"
    if not (Path(setting("MEDIA", "/")) / folder).is_dir():
        print(f"{program.name}: skipped {folder}, which isn't there")
        return
    if path not in [root["path"].rstrip("/") for root in program.call("rootfolder")]:
        program.call("rootfolder", {"path": path})
    media = program.call("config/mediamanagement")
    # linking keeps one copy on the disk while the download is still being shared
    media["copyUsingHardlinks"] = True
    # what is deleted can be brought back for two weeks. beside the library's folders, so it isn't shown as a film
    if not media["recycleBin"]:
        media |= {"recycleBin": f"{MEDIA}/.atlas-bin", "recycleBinCleanupDays": 14}
    program.call(f"config/mediamanagement/{media['id']}", media, "PUT")
    names = program.call("config/naming")
    program.call(f"config/naming/{names['id']}", names | NAMES[program.name], "PUT")
    print(f"{program.name}: files go to {folder}")


def searches(prowlarr, programs):
    """prowlarr finds the downloads for the others, and only by way of the vpn"""
    host = prowlarr.call("config/host")
    host |= {"proxyEnabled": True, "proxyType": "http", "proxyHostname": "vpn", "proxyPort": 8888,
             "proxyBypassLocalAddresses": True, "proxyBypassFilter": "radarr,sonarr,byparr"}
    prowlarr.call(f"config/host/{host['id']}", host, "PUT")
    known = [one["implementation"].lower() for one in prowlarr.call("applications")]
    for program, port in programs:
        if program.name in known:
            continue
        schema = next(one for one in prowlarr.call("applications/schema") if one["implementation"].lower() == program.name)
        form = filled(schema, program.name.capitalize(), {
            "prowlarrUrl": "http://prowlarr:9696", "baseUrl": f"http://{program.name}:{port}", "apiKey": program.key})
        prowlarr.call("applications", form | {"syncLevel": "fullSync"})
    print("prowlarr: finds downloads for radarr and sonarr, through the vpn only")


def docker(*words):
    done = subprocess.run(["docker", *words], capture_output=True, text=True)
    return done.stdout + done.stderr


def settle_qbittorrent():
    """its first password is only in its log. after this it trusts the programs beside it and needs none from them"""
    base = f"http://{NEAR}:{setting('QBITTORRENT_PORT', 8085)}/api/v2/"
    opener = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()))

    def ask(path, **form):
        data = urllib.parse.urlencode(form).encode() if form else None
        with opener.open(urllib.request.Request(base + path, data, {"Referer": base}), timeout=20) as answer:
            return answer.read().decode()

    try:
        ask("app/version")
    except urllib.error.HTTPError:
        first = re.findall(r"temporary password.*?: (\S+)", docker("logs", f"{PROJECT}-qbittorrent"))
        if not first:
            sys.exit("qbittorrent has a password of its own already, so it was left alone")
        ask("auth/login", username="admin", password=first[-1])
    beside = json.loads(docker("network", "inspect", f"{PROJECT}_default"))[0]["IPAM"]["Config"][0]["Subnet"]
    ask("app/setPreferences", json=json.dumps({
        "bypass_auth_subnet_whitelist_enabled": True, "bypass_auth_subnet_whitelist": beside,
        "save_path": f"{MEDIA}/.atlas-downloads", "temp_path_enabled": False,
        # the vpn's own adapter, on top of having no other network
        "current_network_interface": "tun0", "upnp": False,
        # shared back as much as was taken, then left alone
        "max_ratio_enabled": True, "max_ratio": 1.0, "max_ratio_act": 0,
        # shared for twelve hours at most, or one with nobody downloading
        "max_seeding_time_enabled": True, "max_seeding_time": 720, "max_inactive_seeding_time_enabled": True, "max_inactive_seeding_time": 60,
        # a nas is always on, so everything that is asked for goes at once and nothing waits its turn
        "queueing_enabled": False}))


def downloads(programs):
    """qbittorrent, once the vpn works"""
    running = subprocess.run(["docker", "inspect", "-f", "{{.State.Running}}", f"{PROJECT}-qbittorrent"], capture_output=True, text=True)
    if running.stdout.strip() != "true":
        print("downloads: waiting for the vpn login, run login.sh")
        return
    settle_qbittorrent()
    for program, category in programs:
        if program.call("downloadclient"):
            continue
        schema = next(one for one in program.call("downloadclient/schema") if one["implementation"] == "QBittorrent")
        form = filled(schema, "qBittorrent", {"host": "vpn", "port": 8085, "movieCategory": category, "tvCategory": category})
        program.call("downloadclient", form | {"enable": True})
    print("downloads: radarr and sonarr use qbittorrent")


def sites(prowlarr):
    """where to look. each is tried once while it is added, so one that is down is only skipped"""
    def health(name):
        return docker("inspect", "-f", "{{.State.Health.Status}}", f"{PROJECT}-{name}").strip()

    # every search goes through the vpn, so without it each site would seem to be down
    if health("vpn") != "healthy":
        return
    # prowlarr only takes the one that opens sites once it answers
    for _ in range(60):
        if health("byparr") == "healthy":
            break
        time.sleep(3)
    else:
        print("search sites: skipped, because byparr doesn't start. run connect.py again later")
        return
    tags = [tag["id"] for tag in prowlarr.call("tag") if tag["label"] == "browser"] or [prowlarr.call("tag", {"label": "browser"})["id"]]
    if not prowlarr.call("indexerproxy"):
        schema = next(one for one in prowlarr.call("indexerproxy/schema") if one["implementation"] == "FlareSolverr")
        prowlarr.call("indexerproxy", filled(schema, "Byparr", {"host": "http://byparr:8191/", "requestTimeout": 60}) | {"tags": tags})
    known = [one["definitionName"] for one in prowlarr.call("indexer")]
    offered = {one["definitionName"]: one for one in prowlarr.call("indexer/schema")}
    profile = prowlarr.call("appprofile")[0]["id"]

    def add(site):
        form = offered[site] | {"enable": True, "appProfileId": profile, "tags": tags if SITES[site] else []}
        try:
            prowlarr.call("indexer", form)
            return f"  {offered[site]['name']}: added"
        except SystemExit as why:
            return f"  {offered[site]['name']}: skipped, {str(why)[:160]}"

    print("search sites:")
    with ThreadPoolExecutor() as pool:
        for line in pool.map(add, [site for site in SITES if site in offered and site not in known]):
            print(line)


def subtitles(radarr, sonarr):
    """english ones, for what isn't spoken in english. these sites need no account"""
    near = f"http://{NEAR}:{setting('BAZARR_PORT', 6767)}"
    settings = HERE / "data/bazarr/config/config.yaml"
    # docker takes the call before bazarr is there to answer it
    for _ in range(60):
        try:
            urllib.request.urlopen(near, timeout=5).close()
            if "apikey:" in settings.read_text():
                break
        except OSError:
            pass
        time.sleep(3)
    else:
        sys.exit("bazarr doesn't answer. This shows why: docker compose logs bazarr")
    key = re.search(r"^auth:\n(?:  .*\n)*?  apikey: '?([^'\s]+)", settings.read_text(), re.M).group(1)
    english = [{"profileId": 1, "name": "English", "cutoff": None, "mustContain": [], "mustNotContain": [],
                "originalFormat": False, "tag": None, "items": [{
                    "id": 1, "language": "en", "audio_exclude": "False", "audio_only_include": "False", "hi": "False", "forced": "False"}]}]
    with urllib.request.urlopen(urllib.request.Request(f"{near}/api/system/languages/profiles", headers={"X-API-KEY": key}), timeout=60) as answer:
        chosen = json.load(answer)
    # a language that was chosen in atlas since stays
    form = [] if chosen else [("languages-enabled", "en"), ("languages-profiles", json.dumps(english))]
    for program, port in (radarr, 7878), (sonarr, 8989):
        form += [(f"settings-general-use_{program.name}", "true"), (f"settings-{program.name}-ip", program.name),
                 (f"settings-{program.name}-port", port), (f"settings-{program.name}-apikey", program.key)]
    for name, value in {
        "serie_default_enabled": "true", "serie_default_profile": 1, "movie_default_enabled": "true", "movie_default_profile": 1,
        # subtitles inside the file count, and its own sound tells which language is spoken
        "use_embedded_subs": "true", "parse_embedded_audio_track": "true", "minimum_score": 80,
        # but not the ones a disc keeps as pictures. drawing those takes a lot of work, and many players cannot
        "ignore_pgs_subs": "true", "ignore_vobsub_subs": "true",
    }.items():
        form.append((f"settings-general-{name}", value))
    # moves subtitles to where the speech is
    form.append(("settings-subsync-use_subsync", "true"))
    # the sites that need no account. bazarr passes over a name it does not know without a word, so a site that it has
    # dropped has to go from here too
    form.append(("settings-subtitlecat-include_machine_translated", "false"))
    sites = "subvault", "yifysubtitles", "tsukihime", "animetosho_net", "subtitlecat", "bsplayer"
    form += [("settings-general-enabled_providers", site) for site in sites]
    request = urllib.request.Request(f"{near}/api/system/settings", urllib.parse.urlencode(form).encode(), {"X-API-KEY": key})
    for attempt in range(10):
        try:
            with urllib.request.urlopen(request, timeout=60):
                print("bazarr: looks for subtitles")
                return
        except OSError as error:
            why = error
            time.sleep(3)
    sys.exit(f"bazarr didn't take its settings: {why}")


radarr, sonarr = Program("radarr", 7878, "v3"), Program("sonarr", 8989, "v3")
library(radarr, "Movies")
library(sonarr, "TVShows")
library(sonarr, "Anime")
prowlarr = Program("prowlarr", 9696, "v1")
searches(prowlarr, [(radarr, 7878), (sonarr, 8989)])
downloads([(radarr, "movies"), (sonarr, "shows")])
sites(prowlarr)
subtitles(radarr, sonarr)
