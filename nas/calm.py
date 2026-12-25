#!/usr/bin/env python3
# slows the downloads while someone is watching, as both use the same drive, and lets them go again afterwards
#
# started every minute by cron, which only matters after a restart, as a second copy leaves at once:
#   * * * * * python3 ~/atlas/calm.py >> ~/atlas/calm.log 2>&1
import fcntl
import json
import subprocess
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
# there while someone is watching. other heavy jobs can wait for it to go
WATCHING = HERE / "watching"
LOOK_EVERY = 10
# long enough to go to the next episode or stop for a drink
STAY_CALM = 180
SLOW_DOWN = 2_000_000
SLOW_UP = 500_000

# jellyfin holds the video open while it sends it, and its converter writes into the transcodes folder
OPEN_FILES = r"""
for p in /proc/[0-9]*; do
  ls -l $p/fd 2>/dev/null
done | grep -qiE '/data/media/.*\.(mkv|mp4|m4v|avi|ts|webm|mov)$|/cache/transcodes/'
"""


def docker(*words):
    return subprocess.run(["docker", *words], capture_output=True, text=True, timeout=30)


def someone_is_watching():
    # one that was there before atlas, or the one that came with it
    if any(docker("exec", name, "sh", "-c", OPEN_FILES).returncode == 0 for name in ("jellyfin", "atlas-jellyfin")):
        return True
    # tunarr, for those who have tv channels, can be watched without jellyfin. this is how it plays at normal speed
    return " -readrate " in docker("top", "tunarr").stdout


def qbittorrent(path, **form):
    fields = [word for name, value in form.items() for word in ("--data-urlencode", f"{name}={value}")]
    # its page only answers inside the vpn's network, where sonarr is as well
    answer = docker("exec", "atlas-sonarr", "curl", "-sf", "-m", "10", *fields, f"http://vpn:8085/api/v2/{path}")
    if answer.returncode:
        raise OSError(f"qbittorrent did not answer {path}")
    return answer.stdout


def slow(on):
    if on:
        qbittorrent("app/setPreferences", json=json.dumps({"alt_dl_limit": SLOW_DOWN, "alt_up_limit": SLOW_UP}))
    # there is only a switch that flips, so look at it first
    if (qbittorrent("transfer/speedLimitsMode").strip() == "1") != on:
        qbittorrent("transfer/toggleSpeedLimitsMode", now="")


def main():
    lock = open(HERE / "calm.lock", "w")
    try:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        return
    last_seen = time.time() if WATCHING.exists() else 0
    while True:
        try:
            if someone_is_watching():
                last_seen = time.time()
            calm = time.time() - last_seen < STAY_CALM
            if calm != WATCHING.exists():
                slow(calm)
                # only after it worked, so that a failure is tried again
                WATCHING.touch() if calm else WATCHING.unlink()
                print(time.strftime("%F %T"), "someone is watching, downloads slowed" if calm else "nobody is watching, full speed", flush=True)
        except (OSError, subprocess.TimeoutExpired) as problem:
            print(time.strftime("%F %T"), problem, flush=True)
        time.sleep(LOOK_EVERY)


if __name__ == "__main__":
    main()
