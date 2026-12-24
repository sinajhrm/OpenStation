"""What an extension contributes: its commands, event handlers and tests,
collected by the decorators and reported to OpenStation when it starts.

OpenStation checks every entry again (names, kinds, keys) and leaves out what
it does not take, saying why in the extension's log.
"""

import inspect
import typing

# Filled by the decorators while the extension is imported.
COMMANDS = {}
EVENTS = {}
TESTS = {}


class _Kind:
    """A marker type for an argument of one of the engine's kinds."""

    kind = "text"


class Targets(list, _Kind):
    """Targets: names, @sel, @all, patterns (a list of names when called)."""

    kind = "targets"


class Paths(list, _Kind):
    """Paths (a backup's routines)."""

    kind = "paths"


class Moves(list, _Kind):
    """Moves (Path:1-3)."""

    kind = "moves"


class Objects(list, _Kind):
    """Parts and work objects."""

    kind = "objects"


class Frame(str, _Kind):
    """A frame: world, own, wobj, a target, work object or part, Part.top."""

    kind = "frame"


class Vec3(tuple, _Kind):
    """x, y, z in mm."""

    kind = "vec3"


class File(str, _Kind):
    """A file or folder."""

    kind = "file"


_PLAIN = {int: "integer", float: "number", bool: "bool", str: "text"}


def _param(p):
    """One argument of a command from its Python parameter."""
    ann = p.annotation
    help_text = ""
    if typing.get_origin(ann) is typing.Annotated:
        args = typing.get_args(ann)
        ann = args[0]
        help_text = next((a for a in args[1:] if isinstance(a, str)), "")
    out = {"key": p.name, "kind": "text", "help": help_text}
    if typing.get_origin(ann) is typing.Literal:
        out["kind"] = "choice"
        out["choices"] = [str(c) for c in typing.get_args(ann)]
    elif ann in _PLAIN:
        out["kind"] = _PLAIN[ann]
    elif isinstance(ann, type) and issubclass(ann, _Kind):
        out["kind"] = ann.kind
    if p.default is inspect.Parameter.empty:
        out["required"] = True
    elif p.default is not None and isinstance(p.default, (int, float, str, bool, list)):
        out["default"] = p.default
    return out


def command(fn=None, *, name=None, summary=None, edits=None, ribbon=None, menus=None):
    """Make a function a command of the extension (x.<extension>.<name>)."""

    def wrap(f):
        doc = (inspect.getdoc(f) or "").strip().splitlines()
        entry = {
            "name": name or f.__name__.replace("_", "-"),
            "summary": summary if summary is not None else (doc[0] if doc else ""),
            "params": [
                _param(p)
                for p in inspect.signature(f).parameters.values()
                if p.kind in (p.POSITIONAL_OR_KEYWORD, p.KEYWORD_ONLY)
            ],
            "menus": list(menus or []),
        }
        if edits is not None:
            entry["edits"] = bool(edits)
        if ribbon is not None:
            if isinstance(ribbon, dict):
                entry["ribbon"] = dict(ribbon)
            else:
                tab, group, label, *icon = ribbon
                entry["ribbon"] = {"tab": tab, "group": group, "label": label,
                                   "icon": icon[0] if icon else "extension"}
        COMMANDS[entry["name"]] = (f, entry)
        return f

    return wrap(fn) if fn is not None else wrap


def on(event, edits=False):
    """Make a function the handler of an event (opened, saved, simulated,
    selection, changed)."""

    def wrap(f):
        EVENTS[event] = (f, {"event": event, "edits": bool(edits)})
        return f

    return wrap


def test(fn):
    """Make a function one of the extension's tests."""
    TESTS[fn.__name__] = fn
    return fn


def contributions(title):
    """What the extension contributes, as OpenStation reads it."""
    return {
        "title": title,
        "commands": [entry for _, entry in COMMANDS.values()],
        "panels": [],
        "events": [entry for _, entry in EVENTS.values()],
        "tests": list(TESTS),
    }
