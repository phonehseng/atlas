"""atlas's log file and crash catcher: the packaged app has no console, so everything it prints, every uncaught error
and hard crashes inside native code are written to %APPDATA%\\Marquee\\logs, where a bug report can find them"""
import faulthandler
import re
import sys
import threading
import time
import traceback

from . import __version__, settings

DIR = settings.DIR / "logs"
FILE = DIR / "atlas.log"
CRASH = DIR / "crash.log"
MAX = 1_000_000      # bytes in one log before it moves to atlas.1.log
_lock = threading.Lock()
# addresses with a token in them reach the log through error texts, so the token is cut out
_secret = re.compile(r"((?:api_?key|token|password|x-api-key)[\"']?\s*[=:]\s*[\"']?)[^\s&\"',)]+", re.I)


def clean(text):
    return _secret.sub(r"\1***", text)


class Tee:
    """stands in for stdout and stderr: lines go to the log with a time, and to the console when there is one"""
    encoding = "utf-8"

    def __init__(self, console):
        self.console = console
        self.part = ""
        self.size = FILE.stat().st_size if FILE.exists() else 0
        self.f = open(FILE, "a", encoding="utf-8", errors="replace")

    def write(self, text):
        if self.console:
            try:
                self.console.write(text)
            except Exception:
                pass  # a closed or ascii-only console must never break the app
        with _lock:
            *lines, self.part = (self.part + text).split("\n")
            for line in lines:
                if line.strip():
                    self._line(line)
        return len(text)

    def _line(self, line):
        out = f"{time.strftime('%Y-%m-%d %H:%M:%S')} {clean(line)}\n"
        try:
            if self.size > MAX:
                self._rotate()
            self.f.write(out)
            self.f.flush()
            self.size += len(out)
        except (OSError, ValueError):
            pass  # a full disk or a closed file: the app matters more than its log

    def _rotate(self):
        self.f.close()
        try:
            FILE.replace(FILE.with_name("atlas.1.log"))
        except OSError:
            pass  # another program has it open: keep adding to the same file
        self.f = open(FILE, "a", encoding="utf-8", errors="replace")
        self.size = 0

    def flush(self):
        if self.console:
            try:
                self.console.flush()
            except Exception:
                pass

    def isatty(self):
        return False


def start():
    """turn the log on; anything that goes wrong here only costs the log"""
    try:
        DIR.mkdir(parents=True, exist_ok=True)
        tee = Tee(sys.stdout)
        sys.stdout = sys.stderr = tee
        # python can't run code during a hard crash, so faulthandler writes the stacks straight to its own open file
        if CRASH.exists() and CRASH.stat().st_size > MAX:
            CRASH.unlink()
        start.crash = open(CRASH, "a", encoding="utf-8")
        faulthandler.enable(start.crash)
    except Exception as e:
        print("no log file:", e)
        return

    def report(kind, exc, tb):
        print("uncaught error:\n" + "".join(traceback.format_exception(kind, exc, tb)))

    sys.excepthook = report
    threading.excepthook = lambda a: a.exc_type is SystemExit or report(a.exc_type, a.exc_value, a.exc_traceback)
    print(f"--- atlas {__version__} starting ---")
