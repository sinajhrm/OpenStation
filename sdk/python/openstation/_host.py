"""The program OpenStation starts for one extension.

    python -I -B -X utf8 -u _host.py --ext <file> --name <name>
           [--folder <folder>] [--env <environment>]

It keeps the real standard output for the protocol and points `sys.stdout` at
the error stream, so `print` goes to the extension's log; puts the SDK (and a
folder extension's folder) on the path, and the environment's site-packages
when the extension has libraries; imports the extension when OpenStation says
`initialize` and answers with what it contributes; then serves OpenStation's
requests one at a time until `shutdown` or the end of its input.

A command that raises answers with an error that carries the traceback (also
written to the log); the process goes on serving.
"""

import argparse
import importlib.util
import os
import site
import sys
import sysconfig
import traceback

# JSON-RPC error codes (the JSON-RPC 2.0 specification).
INTERNAL = -32603
METHOD_NOT_FOUND = -32601
INVALID_PARAMS = -32602


def _arguments():
    p = argparse.ArgumentParser(prog="_host.py")
    p.add_argument("--ext", required=True)
    p.add_argument("--name", required=True)
    p.add_argument("--folder")
    p.add_argument("--env")
    return p.parse_args()


def _load(name, path):
    spec = importlib.util.spec_from_file_location("openstation_ext_" + name.replace("-", "_"), path)
    if spec is None or spec.loader is None:
        raise ImportError("cannot read " + path)
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


def _reply_value(value):
    if value is None:
        return {"message": ""}
    if isinstance(value, dict):
        out = dict(value)
        out.setdefault("message", "")
        return out
    if isinstance(value, (list, tuple)):
        return {"message": "", "rows": [str(v) for v in value]}
    return {"message": str(value)}


def main():
    args = _arguments()
    real_out = sys.stdout.buffer
    sys.stdout = sys.stderr
    sdk = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    sys.path.insert(0, sdk)
    if args.folder:
        sys.path.insert(0, args.folder)
    if args.env:
        site.addsitedir(sysconfig.get_path("purelib", vars={"base": args.env, "platbase": args.env}))

    import openstation
    from openstation import _registry, _rpc

    conn = _rpc.Connection(sys.stdin.buffer, real_out)
    _rpc.CONN = conn
    conn.start()

    def serve(rid, run, work):
        _rpc.RUN = run
        try:
            conn.respond(rid, work())
        except openstation.Cancelled:
            conn.respond_error(rid, INTERNAL, "cancelled", {"kind": "cancelled"})
        except SystemExit:
            raise
        except BaseException as e:
            tb = traceback.format_exc()
            print(tb, file=sys.stderr, flush=True)
            conn.respond_error(rid, INTERNAL, "%s: %s" % (type(e).__name__, e),
                               {"kind": "failed", "traceback": tb})
        finally:
            conn.cancelled.discard(run)
            _rpc.RUN = None

    while True:
        msg = conn.requests.get()
        method = msg.get("method")
        rid = msg.get("id")
        params = msg.get("params") or {}
        if rid is None:
            continue
        run = params.get("run")
        if method == "initialize":
            try:
                _load(args.name, args.ext)
            except BaseException as e:
                tb = traceback.format_exc()
                print(tb, file=sys.stderr, flush=True)
                conn.respond_error(rid, INTERNAL,
                                   "the extension could not be imported: %s: %s" % (type(e).__name__, e),
                                   {"kind": "failed", "traceback": tb})
                continue
            conn.respond(rid, {"sdk": "1", "contributions": _registry.contributions(args.name)})
        elif method == "command.run":
            entry = _registry.COMMANDS.get(params.get("command"))
            if entry is None:
                conn.respond_error(rid, METHOD_NOT_FOUND, "no command %s" % params.get("command"))
                continue
            fn = entry[0]
            kwargs = params.get("args") or {}
            serve(rid, run, lambda: _reply_value(fn(**kwargs)))
        elif method == "test.run":
            fn = _registry.TESTS.get(params.get("test"))
            if fn is None:
                conn.respond_error(rid, METHOD_NOT_FOUND, "no test %s" % params.get("test"))
                continue

            def one_test(fn=fn):
                try:
                    fn()
                except AssertionError:
                    return {"ok": False, "message": traceback.format_exc()}
                return {"ok": True, "message": "passed"}

            serve(rid, run, one_test)
        elif method == "event":
            entry = _registry.EVENTS.get(params.get("event"))
            if entry is None:
                conn.respond(rid, {})
                continue
            fn = entry[0]
            data = params.get("data") or {}
            serve(rid, run, lambda: (fn(data), {})[1])
        elif method == "shutdown":
            conn.respond(rid, {})
            sys.stderr.flush()
            os._exit(0)
        else:
            conn.respond_error(rid, METHOD_NOT_FOUND, "this SDK has no method %s" % method)


if __name__ == "__main__":
    main()
