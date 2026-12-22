"""switching to "only on when needed", and back. until this runs, windows starts every program of the stack at sign-in

what changes: the tasks lose their automatic start (they stay, so atlas can start them), qbittorrent's own start-up
entry and atlas's shortcut leave the start-up list, and the person's account may start and stop the stack's windows
services. every original is kept in %APPDATA%\\Marquee\\power, and `undo` puts all of it back"""
import base64
import ctypes
import ctypes.wintypes
import json
import os
import re
import shutil
import subprocess
import winreg
from pathlib import Path

from . import settings, taskman
from .power import EXTRA, GET, PARTS, POWER, ident

DIR = settings.DIR / "power"
FILE = DIR / "original.json"
RUN = r"Software\Microsoft\Windows\CurrentVersion\Run"
# jobs that would start everything again behind atlas's back, or that need programs which are now usually off.
# the nightly backup only copies files, so it keeps its schedule
JOBS_OFF = ("healthcheck", "recyclarr")
GRANT = "(A;;LCRPWPLORC;;;{sid})"      # see its state, start it, stop it, and nothing else


def originals():
    try:
        return json.loads(FILE.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return {"tasks": {}, "services": {}, "run": {}, "startup": []}


def _keep(data):
    DIR.mkdir(parents=True, exist_ok=True)
    tmp = FILE.with_suffix(".tmp")
    tmp.write_text(json.dumps(data, indent=1), encoding="utf-8")
    tmp.replace(FILE)


# ------------------------------------------------------------------ what's there
def _startup_dir():
    return Path(os.environ.get("APPDATA", "")) / r"Microsoft\Windows\Start Menu\Programs\Startup"


def _shortcuts():
    return [p for n in ("Atlas.lnk", "Marquee.lnk") if (p := _startup_dir() / n).exists()]


def _run_entries():
    """start-up entries of programs that atlas manages (qbittorrent adds one of its own)"""
    exes = {taskman.Match.of(p.task).exe for p in POWER.parts.values() if p.task}
    out = {}
    try:
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, RUN) as k:
            for i in range(winreg.QueryInfoKey(k)[1]):
                name, value, _ = winreg.EnumValue(k, i)
                exe = taskman.split_args(value)[:1]
                if exe and taskman.norm(exe[0]) in exes:
                    out[name] = value
    except OSError:
        pass
    return out


def _other_devices():
    """names of the devices that used jellyfin in the last month, other than atlas on this pc"""
    from .jellyfin import DEVICE_ID
    app = POWER.app
    if not app or not app.jf.online:
        return []
    try:
        items = (app.jf.get("/Devices", timeout=6) or {}).get("Items") or []
    except Exception:
        return []
    import datetime
    month = (datetime.datetime.now(datetime.timezone.utc) - datetime.timedelta(days=30)).isoformat()
    return sorted({d.get("Name") or d.get("AppName") for d in items if (d.get("DateLastActivity") or "") > month
                   and not str(d.get("Id") or "").startswith(DEVICE_ID)
                   and "setup" not in str(d.get("AppName") or "").lower()} - {None})


def plan():
    """what the first-run question shows"""
    parts = POWER.parts
    return {"parts": [{"id": i, "name": p.name, "does": PARTS[i][1], "running": i in POWER.live, "extra": p.tier == EXTRA}
                      for i, p in parts.items()],
            "running": len(POWER.live), "memory": _memory(), "devices": _other_devices() if "jellyfin" in parts else [],
            "permission": [p.name for p in parts.values() if p.service and not _granted(p.service)],
            "startup": bool(_shortcuts()), "done": bool(originals()["tasks"] or originals()["services"])}


def _memory():
    """bytes of memory the programs use right now"""
    total = 0
    found = taskman.running({i: taskman.Match.of(p.task) for i, p in POWER.parts.items() if p.task})
    procs = {p.pid: p for ps in found.values() for p in ps}
    for p in POWER.parts.values():
        s = p.service and taskman.service(p.service)
        if s and s["pid"]:
            root = taskman._proc(s["pid"])
            for q in [root, *root.children(recursive=True)] if root else []:
                procs[q.pid] = q
    for p in procs.values():
        try:
            total += p.memory_info().rss
        except Exception:
            pass  # it ended, or it belongs to windows
    return total


# ------------------------------------------------------------------ windows services
def _sid():
    out = subprocess.run(["whoami", "/user", "/fo", "csv", "/nh"], capture_output=True, text=True, errors="replace").stdout
    m = re.search(r"S-1-[\d-]+", out)
    if not m:
        raise OSError("Windows didn't say which account this is")
    return m.group(0)


def _sddl(name):
    out = subprocess.run(["sc", "sdshow", name], capture_output=True, text=True, errors="replace").stdout
    return next((line.strip() for line in out.splitlines() if line.strip().startswith(("D:", "O:"))), "")


def _granted(name):
    """may this account start and stop the service?"""
    adv = ctypes.WinDLL("advapi32", use_last_error=True)
    adv.OpenSCManagerW.restype = adv.OpenServiceW.restype = ctypes.c_void_p
    adv.OpenServiceW.argtypes = [ctypes.c_void_p, ctypes.c_wchar_p, ctypes.c_uint]
    adv.CloseServiceHandle.argtypes = [ctypes.c_void_p]
    m = adv.OpenSCManagerW(None, None, 0x1)  # SC_MANAGER_CONNECT
    s = adv.OpenServiceW(m, name, 0x10 | 0x20)  # SERVICE_START | SERVICE_STOP
    if s:
        adv.CloseServiceHandle(s)
    adv.CloseServiceHandle(m)
    return bool(s)


def with_grant(sddl, sid):
    """the same permissions plus GRANT for one account"""
    ace = GRANT.format(sid=sid)
    if ace in sddl:
        return sddl
    m = re.search(r"D:[A-Z]*(?:\([^)]*\))*", sddl)
    if not m:
        raise ValueError("unexpected service permissions")
    return sddl[:m.end()] + ace + sddl[m.end():]


class _Exec(ctypes.Structure):
    _fields_ = [("cbSize", ctypes.wintypes.DWORD), ("fMask", ctypes.c_ulong), ("hwnd", ctypes.c_void_p),
                ("lpVerb", ctypes.c_wchar_p), ("lpFile", ctypes.c_wchar_p), ("lpParameters", ctypes.c_wchar_p),
                ("lpDirectory", ctypes.c_wchar_p), ("nShow", ctypes.c_int), ("hInstApp", ctypes.c_void_p),
                ("lpIDList", ctypes.c_void_p), ("lpClass", ctypes.c_wchar_p), ("hkeyClass", ctypes.c_void_p),
                ("dwHotKey", ctypes.wintypes.DWORD), ("hIcon", ctypes.c_void_p), ("hProcess", ctypes.c_void_p)]


def elevated(commands):
    """run a few sc.exe commands behind one windows permission prompt. False when the person said no"""
    script = "\n".join("& sc.exe " + " ".join("'" + a.replace("'", "''") + "'" for a in c) + " | Out-Null" for c in commands)
    code = base64.b64encode(script.encode("utf-16-le")).decode()
    ps = os.path.join(os.environ.get("SystemRoot", r"C:\Windows"), r"System32\WindowsPowerShell\v1.0\powershell.exe")
    e = _Exec(cbSize=ctypes.sizeof(_Exec), fMask=0x40, lpVerb="runas", lpFile=ps,  # 0x40: give the process back
              lpParameters=f"-NoProfile -NonInteractive -WindowStyle Hidden -EncodedCommand {code}", nShow=0)
    if not ctypes.windll.shell32.ShellExecuteExW(ctypes.byref(e)):
        return False
    k = ctypes.windll.kernel32
    k.WaitForSingleObject.argtypes = [ctypes.c_void_p, ctypes.wintypes.DWORD]
    k.CloseHandle.argtypes = [ctypes.c_void_p]
    k.WaitForSingleObject(e.hProcess, 60000)
    k.CloseHandle(e.hProcess)
    return True


# ------------------------------------------------------------------ the switch
def adopt(keep=(), extra=(), daily=True, startup=False):
    """change over to "only on when needed". `keep`: programs that stay as they are. `startup`: atlas itself keeps
    opening with windows. returns sentences about anything that couldn't be changed"""
    notes = []
    orig = originals()
    todo = [p for p in POWER.parts.values() if p.id not in keep]
    tasks = [p.task for p in todo if p.task] + [t for i, t in POWER.jobs.items() if i in JOBS_OFF]
    for t in tasks:
        if not t.triggers:
            continue
        # the first original wins: switching over twice must not save an already changed copy
        orig["tasks"].setdefault(t.path, {"folder": t.folder, "name": t.name, "xml": t.xml})
        _keep(orig)
        try:
            taskman.register(t.folder, t.name, taskman.without_triggers(t.xml))
        except OSError as e:
            print("power: task not changed:", t.path, e)
            notes.append(f"{t.name} will still start with Windows (its scheduled task couldn't be changed)")
    entries = {n: v for n, v in _run_entries().items()}
    if entries:
        orig["run"].update(entries)
        _keep(orig)
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, RUN, 0, winreg.KEY_SET_VALUE) as k:
            for n in entries:
                winreg.DeleteValue(k, n)
    if not startup:
        for p in _shortcuts():
            DIR.mkdir(parents=True, exist_ok=True)
            orig["startup"] = sorted({*orig["startup"], p.name})
            _keep(orig)
            shutil.move(p, DIR / p.name)
    notes += _services([p for p in todo if p.service], orig)
    settings.save({"power_mode": "auto", "power_asked": True, "power_keep": sorted(keep), "power_extra": sorted(extra),
                   "power_daily": bool(daily)})
    POWER.load()
    POWER.look()
    POWER.level, POWER.phase = GET, "on"
    POWER.touch()
    POWER.wake.set()
    POWER.changed()
    return notes


def _services(parts, orig):
    sid, commands = _sid() if parts else "", []
    for p in parts:
        now = taskman.service(p.service) or {}
        sddl = _sddl(p.service)
        if not sddl or (_granted(p.service) and now.get("start") == "manual"):
            continue
        orig["services"].setdefault(p.service, {"sddl": sddl, "start": now.get("start")})
        commands += [("sdset", p.service, with_grant(sddl, sid)), ("config", p.service, "start=", "demand")]
    if not commands:
        return []
    _keep(orig)
    elevated(commands)
    return [f"{p.name} stays on: Windows needs your permission before Atlas may turn it off (Settings > Power)"
            for p in parts if not _granted(p.service)]


def _service_undo(saved):
    """the sc.exe commands that take atlas's permission away again. they run as administrator and the saved file is
    writable by any program of this account, so only the start type is read from it, and only known services count"""
    start = {"automatic": "auto", "manual": "demand", "disabled": "disabled"}
    known = {p.service for p in POWER.parts.values() if p.service}
    out = []
    for name, s in saved.items():
        if name in known:
            out += [("config", name, "start=", start.get(s.get("start"), "auto")), ("start", name)]
            now = _sddl(name)
            if now:
                out.append(("sdset", name, now.replace(GRANT.format(sid=_sid()), "")))
    return out


def keep(ids):
    """change which programs always stay on"""
    ids = {i for i in ids if i in POWER.parts}
    was, orig, notes = POWER.kept(), originals(), []
    for i in ids - was:   # starts with windows again
        p = POWER.parts[i]
        saved = p.task and orig["tasks"].get(p.task.path)
        if saved:
            taskman.register(saved["folder"], saved["name"], saved["xml"])
            del orig["tasks"][p.task.path]
        if p.service and p.service in orig["services"]:
            if elevated(_service_undo({p.service: orig["services"][p.service]})):
                del orig["services"][p.service]
            else:
                notes.append(f"{p.name} needs your permission before it can start with Windows")
        _keep(orig)
    s = settings.load()
    settings.save({"power_keep": sorted(ids)})
    if was - ids:         # atlas decides about these from now on
        notes += adopt(ids, s["power_extra"], s["power_daily"], startup=True)
    else:
        POWER.load()
        POWER._start_missing(POWER.level)
        POWER.changed()
    return notes


def undo():
    """everything the way it was: the programs start with windows again and atlas leaves them alone"""
    notes, orig = [], originals()
    for path, t in list(orig["tasks"].items()):
        try:
            taskman.register(t["folder"], t["name"], t["xml"])
            del orig["tasks"][path]
        except OSError as e:
            print("power: task not restored:", path, e)
            notes.append(f"{t['name']} couldn't be changed back")
    if orig["run"]:
        with winreg.CreateKeyEx(winreg.HKEY_CURRENT_USER, RUN, 0, winreg.KEY_SET_VALUE) as k:
            for n, v in orig["run"].items():
                winreg.SetValueEx(k, n, 0, winreg.REG_SZ, v)
        orig["run"] = {}
    for n in list(orig["startup"]):
        if (DIR / n).exists():
            shutil.move(DIR / n, _startup_dir() / n)
        orig["startup"].remove(n)
    commands = _service_undo(orig["services"])
    if commands:
        if elevated(commands):
            orig["services"] = {}
        else:
            notes.append(f"{', '.join(orig['services'])} couldn't be changed back without your permission")
    _keep(orig)
    POWER.need(GET, "undo")  # the next sign-in starts them, but today they are wanted too
    settings.save({"power_mode": "always", "power_asked": True})
    POWER.load()
    POWER.changed()
    return notes
