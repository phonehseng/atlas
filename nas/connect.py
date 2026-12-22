#!/usr/bin/env python3
# connects the programs on the nas to each other and to the media folders, so nobody has to open their pages
# safe to run again: what is there already is left as it is
import json
import subprocess
import sys
import urllib.error
import urllib.request
import xml.etree.ElementTree as ET
from pathlib import Path

HERE = Path(__file__).resolve().parent
MEDIA = "/data/media"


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
    print(f"{program.name}: files go to {folder}")


def searches(prowlarr, programs):
    """prowlarr finds the downloads for the others, and only by way of the vpn"""
    host = prowlarr.call("config/host")
    host |= {"proxyEnabled": True, "proxyType": "http", "proxyHostname": "vpn", "proxyPort": 8888,
             "proxyBypassLocalAddresses": True, "proxyBypassFilter": "radarr,sonarr"}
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


def downloads(programs):
    """qbittorrent, once the vpn works. it trusts the other programs, which are the only ones that can reach it"""
    running = subprocess.run(["docker", "inspect", "-f", "{{.State.Running}}", "atlas-qbittorrent"], capture_output=True, text=True)
    if running.stdout.strip() != "true":
        print("downloads: waiting for the vpn login, run login.sh")
        return
    for program, category in programs:
        if program.call("downloadclient"):
            continue
        schema = next(one for one in program.call("downloadclient/schema") if one["implementation"] == "QBittorrent")
        form = filled(schema, "qBittorrent", {"host": "vpn", "port": 8085, "movieCategory": category, "tvCategory": category})
        program.call("downloadclient", form | {"enable": True})
    print("downloads: radarr and sonarr use qbittorrent")


radarr, sonarr = Program("radarr", 7878, "v3"), Program("sonarr", 8989, "v3")
library(radarr, "Movies")
library(sonarr, "TVShows")
searches(Program("prowlarr", 9696, "v1"), [(radarr, 7878), (sonarr, 8989)])
downloads([(radarr, "movies"), (sonarr, "shows")])
