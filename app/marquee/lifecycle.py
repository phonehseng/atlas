"""opening, closing and hiding atlas's window: asks before cutting something off, finishes work from the tray when the
person wants that, and closes the programs atlas started on the way out

pressing X never does any of it on the window's own thread: that thread has to stay free for the page's answer"""
import ctypes
import threading
import time

from . import power
from .power import POWER

ANSWER = 3          # seconds the page gets to show the question before a plain windows box asks instead
LOOK = 15           # seconds between looks at whether the work in the background is done
SHUTTINGDOWN = 0x2000


class Lifecycle:
    def __init__(self, app):
        self.app = app
        self.hidden = False
        self.leaving = False        # the window is gone and the programs are closing
        self.done = False           # nothing left to ask: let the window close
        self.asking = threading.Lock()
        self.seen = threading.Event()
        self.answered = threading.Event()
        self.choice = "cancel"
        self.tray = None

    # -------------------------------------------------------------- the window
    def _ui(self, fn):
        """run fn on the window's thread and wait for it"""
        from System import Action
        self.app.window.native.Invoke(Action(fn))

    def show(self):
        """bring the window to the front, wherever it is. False when it can't be shown any more"""
        app = self.app
        if self.done or app.window is None or not app.window.events.shown.wait(20) or app.window.native is None:
            return False
        self.leaving = False

        def go():
            from System.Windows.Forms import FormWindowState
            form = app.window.native
            if self.hidden:
                self._suspend(False)
                form.Show()
                self._drop_tray()
            if form.WindowState == FormWindowState.Minimized:
                form.WindowState = FormWindowState.Normal
            form.Activate()
            ctypes.windll.user32.SetForegroundWindow(ctypes.c_void_p(form.Handle.ToInt64()))
        self._ui(go)
        if self.hidden:
            self.hidden = False
            app.notify_ui("shown")
            POWER.changed()
        return True

    def hide(self):
        if self.app.player.playing:
            self.app.player.stop()
        self.hidden = True

        def go():
            self.app.window.native.Hide()
            self._suspend(True)
        self._ui(go)

    def _suspend(self, on):
        """a page nobody sees shouldn't use the processor or keep its memory"""
        try:
            core = self.app.webview_control().CoreWebView2
            core.TrySuspendAsync() if on else core.Resume()
        except Exception as e:
            print("page suspend:", type(e).__name__, e)

    # -------------------------------------------------------------- closing
    def closing(self):
        """the window's X. False keeps the window for now"""
        if self.done or ctypes.windll.user32.GetSystemMetrics(SHUTTINGDOWN):
            self.app.cleanup()  # windows is waiting: no questions, downloads carry on next time
            return None
        threading.Thread(target=self._close, daemon=True, name="closing").start()
        return False

    def busy(self):
        acts = power.own_work(self.app)
        if POWER.auto and POWER.phase in ("on", "starting"):
            acts = acts + POWER.acts
        return [a for a in acts if a["important"]]

    def _close(self):
        if not self.asking.acquire(blocking=False):
            return  # X pressed again while the question is up
        try:
            work = self.busy()
            choice = self._ask(work) if work else "stop"
            if choice == "background":
                self._finish_hidden()
            elif choice == "stop":
                self.leave()
        finally:
            self.asking.release()

    def _ask(self, work):
        self.seen.clear()
        self.answered.clear()
        self.choice = "cancel"
        # sent from its own thread: a page that hangs would never return from this call
        threading.Thread(target=self.app.notify_ui, args=("close-ask", {"work": work}), daemon=True).start()
        if self.seen.wait(ANSWER):
            self.answered.wait()
            return self.choice
        text = "\n".join("•  " + a["text"] for a in work[:6])
        r = ctypes.windll.user32.MessageBoxW(None, f"Atlas is still busy:\n\n{text}\n\nFinish this in the background?\n"
                                             "(No stops it and closes Atlas.)", "Close Atlas?", 0x3 | 0x30 | 0x10000)
        return {6: "background", 7: "stop"}.get(r, "cancel")

    def answer(self, choice):
        if choice == "seen":
            self.seen.set()
            return
        self.choice = choice
        self.answered.set()

    def leave(self):
        """close the programs atlas looks after, then atlas. opening atlas again meanwhile calls it off"""
        self.leaving = True
        self.hide()
        POWER.off("closing")
        if not self.leaving:
            return
        self.done = True
        self._ui(self._drop_tray)
        self.app.window.destroy()

    # -------------------------------------------------------------- finishing in the background
    def _finish_hidden(self):
        self.hide()
        self._ui(self._make_tray)
        threading.Thread(target=self._until_done, daemon=True, name="finishing").start()

    def _until_done(self):
        quiet = 0
        while self.hidden and not self.leaving:
            time.sleep(LOOK)
            work = self.busy()
            quiet = 0 if work or time.time() < POWER.hold_until else quiet + 1
            if self.tray and work:
                text = f"Atlas: {work[0]['text']}"[:63]  # windows' limit for a tray tip
                self._ui(lambda: self.tray and setattr(self.tray, "Text", text))
            # twice in a row: between a finished download and its import there is a moment with nothing to see
            if quiet >= 2 and self.hidden:
                self.leave()
                return

    def _make_tray(self):
        from System.Windows.Forms import ContextMenuStrip, NotifyIcon, ToolTipIcon
        t = NotifyIcon()
        t.Icon = self.app.window.native.Icon
        t.Text = "Atlas is finishing up"
        menu = ContextMenuStrip()
        menu.Items.Add("Open Atlas").Click += lambda *_: threading.Thread(target=self.show, daemon=True).start()
        menu.Items.Add("Stop and close").Click += lambda *_: threading.Thread(target=self.leave, daemon=True).start()
        t.ContextMenuStrip = menu
        t.DoubleClick += lambda *_: threading.Thread(target=self.show, daemon=True).start()
        t.Visible = True
        t.ShowBalloonTip(5000, "Atlas is finishing up", "It closes by itself when that's done.", ToolTipIcon.Info)
        self.tray = t

    def _drop_tray(self):
        if self.tray:
            self.tray.Visible = False
            self.tray.Dispose()
            self.tray = None
