"""one atlas at a time: the first copy holds a named lock, and a second copy asks it to come to the front and leaves"""
import ctypes
import hashlib
import threading

from . import settings

_k = ctypes.WinDLL("kernel32", use_last_error=True)
for _fn in (_k.CreateMutexW, _k.CreateEventW):
    _fn.restype = ctypes.c_void_p
_k.CreateMutexW.argtypes = [ctypes.c_void_p, ctypes.c_int, ctypes.c_wchar_p]
_k.CreateEventW.argtypes = [ctypes.c_void_p, ctypes.c_int, ctypes.c_int, ctypes.c_wchar_p]
_k.WaitForSingleObject.argtypes = [ctypes.c_void_p, ctypes.c_uint]
_k.SetEvent.argtypes = _k.ResetEvent.argtypes = _k.ReleaseMutex.argtypes = [ctypes.c_void_p]

GOT = (0, 0x80)          # WAIT_OBJECT_0, and WAIT_ABANDONED (the last copy crashed while holding the lock)
ANSWER_MS = 4000         # how long the running copy gets to say it is coming to the front
CLOSING_MS = 25000       # how long a copy that is on its way out gets to finish
FOREVER = 0xFFFFFFFF


class Instance:
    """each settings folder has its own lock, so a test copy with its own folder can run beside the real one"""

    def __init__(self, folder=None):
        tag = hashlib.sha1(str(folder or settings.DIR).lower().encode()).hexdigest()[:12]
        self.lock = _k.CreateMutexW(None, 0, f"Local\\Atlas-{tag}-lock")
        self.show = _k.CreateEventW(None, 0, 0, f"Local\\Atlas-{tag}-show")
        self.shown = _k.CreateEventW(None, 0, 0, f"Local\\Atlas-{tag}-shown")

    def claim(self):
        """"first": this is the only copy. "shown": another one is coming to the front. "stuck": another one neither
        answers nor ends"""
        if _k.WaitForSingleObject(self.lock, 0) in GOT:
            return "first"
        _k.ResetEvent(self.shown)
        ctypes.windll.user32.AllowSetForegroundWindow(-1)  # windows only lets the program in front pass that on
        _k.SetEvent(self.show)
        if _k.WaitForSingleObject(self.shown, ANSWER_MS) in GOT:
            return "shown"
        # no answer: it is closing (an update, a slow shutdown) or stuck, so take over once it is gone
        return "first" if _k.WaitForSingleObject(self.lock, CLOSING_MS) in GOT else "stuck"

    def listen(self, on_show):
        """call on_show whenever someone starts atlas again; it returns False when it can't show the window"""
        def run():
            while _k.WaitForSingleObject(self.show, FOREVER) == 0:
                try:
                    if on_show() is not False:
                        _k.SetEvent(self.shown)
                except Exception as e:
                    print("could not show the window:", type(e).__name__, e)
        threading.Thread(target=run, daemon=True, name="second-launch").start()


def tell_stuck():
    """the other copy neither answers nor ends, and starting beside it would open two windows on the same data"""
    ctypes.windll.user32.MessageBoxW(None, "Atlas is already open but isn't answering.\n\nEnd it in Task Manager "
                                     "(Ctrl+Shift+Esc), then start it again.", "Atlas", 0x30)
