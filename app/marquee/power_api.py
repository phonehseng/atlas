"""the page's side of marquee.power: status, on and off, the first-run switch, and the answer to "close atlas?" """
import urllib.parse

from flask import Blueprint, jsonify, request

from . import power, power_setup, settings
from .power import POWER

bp = Blueprint("atlas_power", __name__)


@bp.before_request
def _guard():
    """another website open in a browser must not be able to switch programs off"""
    origin = request.headers.get("Origin")
    if origin and urllib.parse.urlsplit(origin).netloc != request.host:
        return jsonify(ok=False, message="forbidden"), 403
    if request.method == "POST" and not request.is_json:
        return jsonify(ok=False, message="send JSON"), 415


def _app():
    from . import server
    return server.APP


def _body():
    return request.get_json(silent=True) or {}


@bp.get("/api/power")
def status():
    return jsonify(ok=True, **POWER.status())


@bp.post("/api/power/on")
def on():
    level = power.FIND if _body().get("level") == "find" else power.GET
    POWER.need(level, "asked")
    return jsonify(ok=True, **POWER.status())


@bp.post("/api/power/off")
def off():
    """refuses while something worth finishing is going on, unless the person has seen what and insists"""
    if not _body().get("sure"):
        POWER.acts = POWER.activity()
        busy = [a for a in POWER.acts if a["important"]]
        if busy:
            return jsonify(ok=False, busy=busy, message="Something is still running"), 409
    power.pool.submit(POWER.off, "asked")
    return jsonify(ok=True)


@bp.post("/api/power/touch")
def touch():
    """the person is still looking at the search or downloads page"""
    POWER.touch()
    return jsonify(ok=True)


@bp.get("/api/power/plan")
def plan():
    return jsonify(ok=True, **power_setup.plan(), asked=bool(settings.load().get("power_asked")))


@bp.post("/api/power/adopt")
def adopt():
    b = _body()
    notes = power_setup.adopt(set(b.get("keep") or []), set(b.get("extra") or []), b.get("daily", True),
                              bool(b.get("startup")))
    return jsonify(ok=True, notes=notes, **POWER.status())


@bp.post("/api/power/later")
def later():
    settings.save({"power_asked": True})
    return jsonify(ok=True)


@bp.post("/api/power/undo")
def undo():
    return jsonify(ok=True, notes=power_setup.undo(), **POWER.status())


@bp.post("/api/power/keep")
def keep():
    return jsonify(ok=True, notes=power_setup.keep(set(_body().get("ids") or [])), **POWER.status())


@bp.post("/api/app/close")
def close():
    """choice: seen (the question is on screen) | background | stop | cancel"""
    _app().close_answer(_body().get("choice") or "cancel")
    return jsonify(ok=True)
