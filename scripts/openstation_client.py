#!/usr/bin/env python3
"""Drive a running OpenStation from Python (standard library only).

OpenStation must be serving its API: Edit > Preferences > Automation >
"Let programs on this computer control OpenStation", or without a window
`openstation-app --serve`. The port and the key are read from api.txt
beside OpenStation's settings.

As a program:
    python openstation_client.py "list what=paths" "target.create name=p1 at=1500,0,800"
    python openstation_client.py --file commands.oscmd
    python openstation_client.py --api-file other/api.txt "help"

As a module:
    from openstation_client import OpenStation
    with OpenStation() as os_:
        print(os_.run("list what=targets")["rows"])

Every command is one of the OpenStation API's (type `help` in the
Command line, or run `help` here); each answer is a dict:
{"ok": bool, "message": str, "rows": [str, ...]}.
"""

import json
import os
import socket
import sys
from pathlib import Path


def api_file():
    """Where OpenStation writes its port and key while it serves."""
    if sys.platform == "win32":
        return Path(os.environ["APPDATA"]) / "OpenStation" / "api.txt"
    if sys.platform == "darwin":
        return Path.home() / "Library" / "Application Support" / "OpenStation" / "api.txt"
    base = os.environ.get("XDG_CONFIG_HOME") or str(Path.home() / ".config")
    return Path(base) / "openstation" / "api.txt"


class OpenStationError(RuntimeError):
    """A command OpenStation refused (the message says why)."""


class OpenStation:
    """A connection to the OpenStation API of a running window or server."""

    def __init__(self, port=None, token=None, path=None, timeout=600.0):
        if port is None or token is None:
            info = {}
            text = Path(path or api_file()).read_text(encoding="utf-8")
            for line in text.splitlines():
                if " = " in line and not line.startswith("#"):
                    key, value = line.split(" = ", 1)
                    info[key.strip()] = value.strip()
            port = port or int(info["port"])
            token = token or info["token"]
        self._sock = socket.create_connection(("127.0.0.1", int(port)), timeout=timeout)
        self._io = self._sock.makefile("rw", encoding="utf-8", newline="\n")
        hello = self._send("token " + token)
        if not hello.get("ok"):
            raise OpenStationError(hello.get("message", "refused"))
        self.version = hello.get("message", "")

    def _send(self, line):
        self._io.write(line.replace("\n", " ") + "\n")
        self._io.flush()
        answer = self._io.readline()
        if not answer:
            raise OpenStationError("OpenStation closed the connection")
        return json.loads(answer)

    def run(self, command, check=True):
        """Run one command (or several separated by `;`); returns the answer.

        With check=True a refused command raises OpenStationError."""
        answer = self._send(command)
        answer.setdefault("rows", [])
        if check and not answer.get("ok"):
            raise OpenStationError(answer.get("message", "refused"))
        return answer

    def close(self):
        try:
            self._io.close()
        finally:
            self._sock.close()

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        self.close()


def main(argv):
    commands = []
    path = None
    args = list(argv)
    while args:
        a = args.pop(0)
        if a == "--api-file" and args:
            path = args.pop(0)
        elif a == "--file" and args:
            text = Path(args.pop(0)).read_text(encoding="utf-8-sig")
            commands += [l for l in text.splitlines() if l.strip() and not l.lstrip().startswith("#")]
        else:
            commands.append(a)
    if not commands:
        print(__doc__)
        return 2
    with OpenStation(path=path) as client:
        for c in commands:
            answer = client.run(c, check=False)
            print("> " + c)
            print(("  " if answer.get("ok") else "  FAILED: ") + answer.get("message", ""))
            for row in answer.get("rows", []):
                print("    " + row)
            if not answer.get("ok"):
                return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
