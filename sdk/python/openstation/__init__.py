"""The OpenStation SDK for extensions (Python 3.10 or newer, standard library
only).

An extension is a Python file (or a folder with a pyproject.toml) in
OpenStation's extensions folder. Its functions become OpenStation commands
with @command, follow events with @on and test themselves with @test; they
read the station with `station` and change it with `station.run(...)`, which
runs engine commands exactly as the Command line does. A run is stopped with
Cancel: check `cancelled()` in long loops.

    from openstation import command, station, ui

    @command
    def hello(count: int = 1):
        \"\"\"Say how many parts the station has.\"\"\"
        return f"{len(station.parts())} parts"
"""

from . import _rpc
from ._registry import (
    File,
    Frame,
    Moves,
    Objects,
    Paths,
    Targets,
    Vec3,
    command,
    on,
    test,
)

__all__ = [
    "AccessDenied",
    "Cancelled",
    "CommandError",
    "File",
    "Frame",
    "Moves",
    "Objects",
    "Paths",
    "Targets",
    "Vec3",
    "cancelled",
    "command",
    "log",
    "on",
    "station",
    "test",
    "ui",
]


class CommandError(Exception):
    """OpenStation refused a command (its sentence is the message)."""


class Cancelled(Exception):
    """The run was cancelled."""


class AccessDenied(CommandError):
    """The extension may not run that command (its declared access)."""


def cancelled():
    """Whether the run being served was cancelled."""
    conn = _rpc.CONN
    return conn is not None and _rpc.RUN in conn.cancelled


def _ask(method, params):
    conn = _rpc.CONN
    if conn is None:
        raise CommandError("not running inside OpenStation")
    if cancelled():
        raise Cancelled()
    params = dict(params)
    params["run"] = _rpc.RUN
    try:
        return conn.request(method, params)
    except _rpc.RpcError as e:
        if e.kind == "cancelled":
            raise Cancelled() from None
        if e.kind == "access":
            raise AccessDenied(str(e)) from None
        raise CommandError(str(e)) from None


def _notify(method, params):
    conn = _rpc.CONN
    if conn is not None:
        conn.notify(method, params)


class _Station:
    """The station (or the opened backup) of the run."""

    def run(self, line):
        """Run one engine command, as typed on the Command line."""
        return self._result(_ask("station.call", {"line": line}))

    def call(self, command, **args):
        """Run one engine command with keyword arguments."""
        return self._result(_ask("station.call", {"command": command, "args": args}))

    @staticmethod
    def _result(r):
        if not r.get("ok", False):
            raise CommandError(r.get("message", "refused"))
        return r

    def read(self, what, **params):
        return _ask("station.read", dict(params, what=what))

    def paths(self):
        return self.read("paths")

    def targets(self, path=None):
        return self.read("targets", path=path) if path else self.read("targets")

    def parts(self):
        return self.read("parts")

    def get(self, name):
        return self.read("get", name=name)

    def selection(self):
        return self.read("selection")

    def overview(self):
        return self.read("overview")


class _Ui:
    """What the run shows the person in front of OpenStation."""

    def progress(self, done, total, phase=""):
        _notify("progress", {"run": _rpc.RUN, "done": int(done), "total": int(total),
                             "phase": str(phase)})

    def notify(self, message):
        _notify("ui.notify", {"run": _rpc.RUN, "message": str(message)})

    def ask(self, title, fields):
        return _ask("ui.ask", {"title": title, "fields": list(fields)}).get("values", {})


class _Log:
    """Lines for the extension's log (ext.log)."""

    def info(self, message):
        _notify("log", {"level": "info", "message": str(message)})

    def warn(self, message):
        _notify("log", {"level": "warn", "message": str(message)})

    def error(self, message):
        _notify("log", {"level": "error", "message": str(message)})


station = _Station()
ui = _Ui()
log = _Log()
