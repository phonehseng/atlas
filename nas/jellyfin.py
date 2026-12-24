#!/usr/bin/env python3
# finishes the first setup of a new jellyfin: its administrator, and a library for each of atlas's folders.
# install.sh runs it, with the name and the password on two lines, so neither is in the list of programs that run
import json
import sys
import time
import urllib.error
import urllib.parse
import urllib.request

ADDRESS = sys.argv[1]
WHO = 'MediaBrowser Client="Atlas setup", Device="Atlas", DeviceId="atlas-setup", Version="1"'
# as compose.yaml puts them into jellyfin's container
LIBRARIES = ("Movies", "movies", "Movies"), ("Shows", "tvshows", "TVShows"), ("Anime", "tvshows", "Anime")


def call(path, body=None, method=None):
    data = None if body is None else json.dumps(body).encode()
    request = urllib.request.Request(ADDRESS + path, data, method=method)
    request.add_header("Authorization", WHO)
    request.add_header("Content-Type", "application/json")
    # it answers that it is still starting for a while after its port is open
    for _ in range(60):
        try:
            with urllib.request.urlopen(request, timeout=60) as answer:
                return json.loads(answer.read() or "null")
        except urllib.error.HTTPError as error:
            if error.code != 503:
                sys.exit(f"Jellyfin refused {path.split('?')[0]}: {error.code} {error.read().decode()[:300]}")
        time.sleep(3)
    sys.exit("Jellyfin takes too long to start. Run ./install.sh again.")


name, password = (sys.stdin.readline().rstrip("\n") for _ in range(2))
call("/Startup/Configuration", {"UICulture": "en-US", "MetadataCountryCode": "US", "PreferredMetadataLanguage": "en"})
# asking for the first user is what makes it
call("/Startup/User")
# without an account it still takes libraries from anybody, so this needs no sign-in
here = [one["Name"] for one in call("/Library/VirtualFolders")]
for title, kind, folder in LIBRARIES:
    if title not in here:
        form = urllib.parse.urlencode({"name": title, "collectionType": kind, "refreshLibrary": "false"})
        call(f"/Library/VirtualFolders?{form}", {"LibraryOptions": {
            "EnableRealtimeMonitor": True, "PreferredMetadataLanguage": "en", "MetadataCountryCode": "US",
            "PathInfos": [{"Path": f"/data/media/{folder}"}]}})
# last, so that what fails before this can be tried again
call("/Startup/User", {"Name": name, "Password": password})
call("/Startup/RemoteAccess", {"EnableRemoteAccess": True, "EnableAutomaticPortMapping": False})
call("/Startup/Complete", method="POST")
print(f"Jellyfin is set up, and {name} is its administrator.")
