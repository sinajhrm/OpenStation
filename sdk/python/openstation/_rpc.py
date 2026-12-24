"""The protocol's framing between an extension and OpenStation.

One JSON-RPC 2.0 message per line, UTF-8, on the process's standard input
(from OpenStation) and its real standard output (to OpenStation). A reader
thread routes answers to the request waiting for them by id, queues
OpenStation's requests for the main thread, and notes `$/cancel` for the run
it names. When OpenStation closes the input, the process ends at once, so a
closed OpenStation leaves no extension behind.

Standard library only (Python 3.10 or newer).
"""

import itertools
import json
import os
import queue
import threading

# The connection of this process, and the run being served (set by _host).
CONN = None
RUN = None


class RpcError(Exception):
    """An error answer from OpenStation: its message and its kind."""

    def __init__(self, error):
        self.error = error if isinstance(error, dict) else {"message": str(error)}
        data = self.error.get("data") or {}
        self.kind = data.get("kind", "failed") if isinstance(data, dict) else "failed"
        super().__init__(self.error.get("message", "failed"))


def _end():
    os._exit(0)


class Connection:
    """Lines in from `reader`, lines out to `writer` (both binary)."""

    def __init__(self, reader, writer, on_end=_end):
        self._reader = reader
        self._writer = writer
        self._on_end = on_end
        self._lock = threading.Lock()
        self._waiting = {}
        self._ids = itertools.count(1)
        self.requests = queue.Queue()
        self.cancelled = set()
        self._thread = threading.Thread(target=self._read, daemon=True)

    def start(self):
        self._thread.start()

    def _read(self):
        for raw in self._reader:
            line = raw.decode("utf-8", "replace").strip()
            if not line:
                continue
            try:
                msg = json.loads(line)
            except ValueError:
                continue
            if not isinstance(msg, dict):
                continue
            if "method" in msg:
                if msg["method"] == "$/cancel":
                    params = msg.get("params") or {}
                    self.cancelled.add(params.get("run"))
                else:
                    self.requests.put(msg)
            elif "id" in msg:
                slot = self._waiting.pop(msg["id"], None)
                if slot is not None:
                    slot[1] = msg
                    slot[0].set()
        self._on_end()

    def send(self, msg):
        data = (json.dumps(msg, separators=(",", ":")) + "\n").encode("utf-8")
        with self._lock:
            self._writer.write(data)
            self._writer.flush()

    def request(self, method, params):
        """Ask OpenStation and wait for its answer (its result)."""
        rid = "e%d" % next(self._ids)
        slot = [threading.Event(), None]
        self._waiting[rid] = slot
        self.send({"jsonrpc": "2.0", "id": rid, "method": method, "params": params})
        slot[0].wait()
        msg = slot[1]
        if "error" in msg:
            raise RpcError(msg["error"])
        return msg.get("result")

    def notify(self, method, params):
        self.send({"jsonrpc": "2.0", "method": method, "params": params})

    def respond(self, rid, result):
        self.send({"jsonrpc": "2.0", "id": rid, "result": result})

    def respond_error(self, rid, code, message, data=None):
        error = {"code": code, "message": message}
        if data is not None:
            error["data"] = data
        self.send({"jsonrpc": "2.0", "id": rid, "error": error})
