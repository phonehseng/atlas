"""windows plumbing for the service manager (marquee.power): scheduled tasks, windows services and the processes behind
them. nothing here decides what should run

tasks are reached through the task scheduler's own com interface: it starts no helper programs, answers in
milliseconds and gives a task's definition back exactly as it was stored"""
import ctypes
import ctypes.wintypes
import os
import subprocess
import threading
import xml.etree.ElementTree as ET
from dataclasses import dataclass, field

import psutil

NS = "{http://schemas.microsoft.com/windows/2004/02/mit/task}"
RUNNING = 4                    # TASK_STATE_RUNNING
CREATE_OR_UPDATE = 6           # TASK_CREATE_OR_UPDATE
INTERACTIVE = 3                # TASK_LOGON_INTERACTIVE_TOKEN
# programs that run other people's code: their path alone doesn't say which app a process belongs to
SHARED = {"python.exe", "pythonw.exe", "node.exe", "bun.exe", "java.exe", "javaw.exe", "cmd.exe", "powershell.exe"}
_local = threading.local()


# ------------------------------------------------------------------ com, late bound
class Com:
    """a com object used by name (`folder.GetTasks(1)`), so no type library has to be generated or shipped"""

    def __init__(self, obj):
        self.__dict__["_obj"] = obj

    def _invoke(self, name, flag, args):
        from System import Array, Object
        from System.Reflection import TargetInvocationException
        try:
            res = self._obj.GetType().InvokeMember(name, flag, None, self._obj, Array[Object](list(args)))
        except TargetInvocationException as e:  # the useful error is the one inside
            inner = e.InnerException
            raise OSError(inner.HResult & 0xFFFFFFFF, str(inner.Message).strip()) from None
        return Com(res) if res is not None and str(res.GetType() if hasattr(res, "GetType") else "") == "System.__ComObject" else res

    def get(self, name, *args):
        from System.Reflection import BindingFlags
        return self._invoke(name, BindingFlags.GetProperty, args)

    def call(self, name, *args):
        from System.Reflection import BindingFlags
        return self._invoke(name, BindingFlags.InvokeMethod, args)


def _service():
    """each thread keeps its own connection, because com objects belong to the thread that made them"""
    if not hasattr(_local, "svc"):
        import clr  # noqa: F401  (loads .net before the System import below)
        from System import Activator, Type
        svc = Com(Activator.CreateInstance(Type.GetTypeFromProgID("Schedule.Service")))
        svc.call("Connect")
        _local.svc = svc
    return _local.svc


def _folder(path):
    return _service().call("GetFolder", path.rstrip("\\") or "\\")


# ------------------------------------------------------------------ tasks
@dataclass
class Task:
    folder: str
    name: str
    xml: str
    command: str = ""
    args: list = field(default_factory=list)
    workdir: str = ""
    triggers: list = field(default_factory=list)   # the kinds that are switched on, e.g. ["LogonTrigger"]

    @property
    def path(self):
        return f"{self.folder.rstrip(chr(92))}\\{self.name}"


def split_args(line):
    """a command line cut into arguments by windows' own rules"""
    if not (line or "").strip():
        return []
    fn = ctypes.windll.shell32.CommandLineToArgvW
    fn.argtypes = [ctypes.c_wchar_p, ctypes.POINTER(ctypes.c_int)]
    fn.restype = ctypes.POINTER(ctypes.c_wchar_p)
    n = ctypes.c_int()
    # the first word is parsed by different rules (it is a program name), so a stand-in takes that place
    argv = fn("x " + line, ctypes.byref(n))
    try:
        return [argv[i] for i in range(1, n.value)]
    finally:
        ctypes.windll.kernel32.LocalFree(argv)


def parse(folder, name, xml):
    root = ET.fromstring(xml.encode("utf-16"))
    t = Task(folder, name, xml)
    ex = root.find(f"{NS}Actions/{NS}Exec")
    if ex is not None:
        t.command = os.path.expandvars((ex.findtext(f"{NS}Command") or "").strip().strip('"'))
        t.args = split_args(os.path.expandvars(ex.findtext(f"{NS}Arguments") or ""))
        t.workdir = os.path.expandvars(ex.findtext(f"{NS}WorkingDirectory") or "")
    for trig in root.find(f"{NS}Triggers") or []:
        if (trig.findtext(f"{NS}Enabled") or "true").strip().lower() != "false":
            t.triggers.append(trig.tag.replace(NS, ""))
    return t


def tasks(folder):
    """every task in one task scheduler folder; [] when the folder isn't there"""
    try:
        found = _folder(folder).call("GetTasks", 1)  # 1: hidden ones too
    except OSError:
        return []
    out = []
    for i in range(1, found.get("Count") + 1):
        t = found.get("Item", i)
        try:
            out.append(parse(folder, t.get("Name"), t.get("Xml")))
        except (OSError, ET.ParseError) as e:
            print("task not readable:", t.get("Name"), e)
    return out


def run(task):
    _folder(task.folder).call("GetTask", task.name).call("Run", None)


def end(task):
    """end the task itself; the programs it started usually live on (see `kill`)"""
    try:
        _folder(task.folder).call("GetTask", task.name).call("Stop", 0)
    except OSError as e:
        print("could not end task", task.name, e)


def is_running(task):
    try:
        return _folder(task.folder).call("GetTask", task.name).get("State") == RUNNING
    except OSError:
        return False


def register(folder, name, xml):
    """create the task or replace its definition; a running copy keeps running"""
    _folder(folder).call("RegisterTask", name, xml, CREATE_OR_UPDATE, None, None, INTERACTIVE)


def without_triggers(xml):
    """the same task, but windows never starts it by itself: every trigger is switched off, none is removed"""
    ET.register_namespace("", NS[1:-1])
    root = ET.fromstring(xml.encode("utf-16"))
    for trig in root.find(f"{NS}Triggers") or []:
        en = trig.find(f"{NS}Enabled")
        if en is None:
            en = ET.SubElement(trig, f"{NS}Enabled")
            # the schema fixes the order of a trigger's parts: Enabled comes before anything trigger specific
            trig.remove(en)
            first = ("Repetition", "StartBoundary", "EndBoundary", "ExecutionTimeLimit")
            trig.insert(sum(1 for c in trig if c.tag.replace(NS, "") in first), en)
        en.text = "false"
    return ET.tostring(root, encoding="unicode")


# ------------------------------------------------------------------ processes
def norm(path):
    return os.path.normcase(os.path.normpath(path)) if path else ""


class Match:
    """recognises the processes of one app from the way its task starts it"""

    def __init__(self, exe, args=(), folder=None):
        self.exe = norm(exe)
        self.args = list(args)
        self.folder = norm(folder) if folder else None   # any shared program started from here belongs to the app
        self.shared = os.path.basename(self.exe) in SHARED

    @classmethod
    def of(cls, task):
        """hidden-window launchers (run_hidden.pyw, the installer's launcher) name the real program further on"""
        args = task.args
        launched = any(os.path.basename(a).lower() == "run_hidden.pyw" for a in args[:1]) or (args[:1] == ["run"] and "--" in args)
        if launched:
            rest = args[args.index("--") + 1:] if "--" in args else args[1:]
            for i, a in enumerate(rest):
                if a.lower().endswith(".exe") and not ("=" in a and not os.path.exists(a)):
                    return cls(a, rest[i + 1:])
            # a launcher made for a single app sits in that app's own folder
            return cls(task.command, args, folder=os.path.dirname(args[0]))
        return cls(task.command, args)

    @property
    def names(self):
        return SHARED if self.folder else {os.path.basename(self.exe)}

    def __call__(self, proc):
        """proc: a psutil process whose name is one of `names`"""
        try:
            line = proc.cmdline()
        except (psutil.Error, OSError):
            line = []
        if self.folder:
            return any(norm(a).startswith(self.folder + os.sep) for a in line)
        try:
            exe = norm(line[0]) if self.shared and line else norm(proc.exe())
        except (psutil.Error, OSError):
            return False
        if exe != self.exe:
            return False
        # the program's own path is enough for an app; a shared program also has to run the same script
        return not self.shared or line[1:1 + len(self.args)] == self.args


class _Entry(ctypes.Structure):
    _fields_ = [("dwSize", ctypes.wintypes.DWORD), ("cntUsage", ctypes.wintypes.DWORD),
                ("th32ProcessID", ctypes.wintypes.DWORD), ("th32DefaultHeapID", ctypes.c_size_t),
                ("th32ModuleID", ctypes.wintypes.DWORD), ("cntThreads", ctypes.wintypes.DWORD),
                ("th32ParentProcessID", ctypes.wintypes.DWORD), ("pcPriClassBase", ctypes.c_long),
                ("dwFlags", ctypes.wintypes.DWORD), ("szExeFile", ctypes.c_wchar * 260)]


def snapshot():
    """[(pid, parent pid, exe name)] of every process, in one call. psutil asks windows again for each process's
    parent, which takes seconds on a busy pc"""
    k = ctypes.windll.kernel32
    k.CreateToolhelp32Snapshot.restype = ctypes.c_void_p
    for fn in (k.Process32FirstW, k.Process32NextW):
        fn.argtypes = [ctypes.c_void_p, ctypes.POINTER(_Entry)]
    k.CloseHandle.argtypes = [ctypes.c_void_p]
    snap = k.CreateToolhelp32Snapshot(0x2, 0)  # TH32CS_SNAPPROCESS
    out, e = [], _Entry(dwSize=ctypes.sizeof(_Entry))
    try:
        more = k.Process32FirstW(snap, ctypes.byref(e))
        while more:
            out.append((e.th32ProcessID, e.th32ParentProcessID, e.szExeFile))
            more = k.Process32NextW(snap, ctypes.byref(e))
    finally:
        k.CloseHandle(snap)
    return out


def _proc(pid):
    try:
        return psutil.Process(pid)
    except psutil.Error:
        return None  # ended since the snapshot


def running(matches):
    """{key: [processes]} for {key: Match}: the app's own processes and everything they started"""
    out = {k: {} for k in matches}
    wanted, kids = {}, {}
    for k, m in matches.items():
        for n in m.names:
            wanted.setdefault(n.lower(), []).append((k, m))
    table = snapshot()
    for pid, parent, name in table:
        kids.setdefault(parent, []).append(pid)
        hits = wanted.get(name.lower())
        p = _proc(pid) if hits else None
        for k, m in hits or ():
            if p and m(p):
                out[k][pid] = p
    for seen in out.values():
        todo = list(seen.values())
        while todo:
            p = todo.pop()
            for pid in kids.get(p.pid, ()):
                c = _proc(pid) if pid not in seen else None
                # windows reuses process ids, so a real child is never older than its parent
                if c and _born(c) >= _born(p):
                    seen[pid] = c
                    todo.append(c)
    return {k: list(v.values()) for k, v in out.items()}


def _born(p):
    try:
        return p.create_time()
    except psutil.Error:
        return 0


def kill(procs, wait=5):
    """end these processes; returns the ones that are still there"""
    for p in procs:
        try:
            p.terminate()
        except psutil.Error:
            pass
    return psutil.wait_procs(procs, timeout=wait)[1]


def gone(procs, timeout):
    """wait for processes to end by themselves; returns the ones that didn't"""
    return psutil.wait_procs(procs, timeout=timeout)[1] if procs else []


# ------------------------------------------------------------------ services
def service(name):
    """{name, status, start, pid} of a windows service, or None"""
    try:
        s = psutil.win_service_get(name)
        return {"name": s.name(), "status": s.status(), "start": s.start_type(), "pid": s.pid()}
    except (psutil.Error, OSError):
        return None


class NeedsPermission(PermissionError):
    """windows only lets an administrator start or stop this service"""


def service_do(verb, name):
    """verb: start | stop. starting a running service or stopping a stopped one counts as done"""
    r = subprocess.run(["sc", verb, name], capture_output=True, text=True, errors="replace")
    if r.returncode == 5:
        raise NeedsPermission(name)
    if r.returncode not in (0, 1056, 1061, 1062):  # already running, busy with an earlier request, not started
        raise OSError(r.returncode, (r.stdout or "").strip()[-200:])
