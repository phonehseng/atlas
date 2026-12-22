#!/usr/bin/env python3
# connects the programs on the nas to each other and to the media folders, so nobody has to open their pages
# safe to run again: what is there already is left as it is
import http.cookiejar
import json
import re
import subprocess
import sys
import urllib.error
import urllib.parse
import urllib.request
import xml.etree.ElementTree as ET
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

HERE = Path(__file__).resolve().parent
MEDIA = "/data/media"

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
        self.base = f"http://127.0.0.1:{port}/api/{version}/"
        self.key = ET.parse(HERE / "data" / name / "config.xml").getroot().findtext("ApiKey")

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
    if path not in [root["path"].rstrip("/") for root in program.call("rootfolder")]:
        program.call("rootfolder", {"path": path})
    media = program.call("config/mediamanagement")
    # linking keeps one copy on the disk while the download is still being shared
    media["copyUsingHardlinks"] = True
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
    base = "http://127.0.0.1:8085/api/v2/"
    opener = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()))

    def ask(path, **form):
        data = urllib.parse.urlencode(form).encode() if form else None
        with opener.open(urllib.request.Request(base + path, data, {"Referer": base}), timeout=20) as answer:
            return answer.read().decode()

    try:
        ask("app/version")
    except urllib.error.HTTPError:
        first = re.findall(r"temporary password.*?: (\S+)", docker("logs", "atlas-qbittorrent"))
        if not first:
            sys.exit("qbittorrent has a password of its own already, so it was left alone")
        ask("auth/login", username="admin", password=first[-1])
    beside = json.loads(docker("network", "inspect", "atlas_default"))[0]["IPAM"]["Config"][0]["Subnet"]
    ask("app/setPreferences", json=json.dumps({
        "bypass_auth_subnet_whitelist_enabled": True, "bypass_auth_subnet_whitelist": beside,
        "save_path": f"{MEDIA}/.atlas-downloads", "temp_path_enabled": False,
        # the vpn's own adapter, on top of having no other network
        "current_network_interface": "tun0", "upnp": False,
        # shared back as much as was taken, then left alone
        "max_ratio_enabled": True, "max_ratio": 1.0, "max_ratio_act": 0}))


def downloads(programs):
    """qbittorrent, once the vpn works"""
    running = subprocess.run(["docker", "inspect", "-f", "{{.State.Running}}", "atlas-qbittorrent"], capture_output=True, text=True)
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
    if docker("inspect", "-f", "{{.State.Running}}", "atlas-byparr").strip() != "true":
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


radarr, sonarr = Program("radarr", 7878, "v3"), Program("sonarr", 8989, "v3")
library(radarr, "Movies")
library(sonarr, "TVShows")
prowlarr = Program("prowlarr", 9696, "v1")
searches(prowlarr, [(radarr, 7878), (sonarr, 8989)])
downloads([(radarr, "movies"), (sonarr, "shows")])
sites(prowlarr)
