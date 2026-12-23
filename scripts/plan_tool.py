"""Plan tooling for the OpenStation completion program.

Reads the reconciled work packages (reconcile-result.json), resolves the
dependencies between them, checks for cycles, and prints layers, the ready
set, or the package table. Standard library only.

Usage:
  python -I plan_tool.py check   <reconcile-result.json>
  python -I plan_tool.py tsv     <reconcile-result.json> <out.tsv>
  python -I plan_tool.py layers  <reconcile-result.json>
  python -I plan_tool.py ready   <packages.tsv>          (reads status column)
"""
import json
import sys

OPTIONAL = {"M8-2a5c", "M2-c4", "M3-c5", "M6-c4", "M8-3b-9"}
# Packages that need a person or an account: never "ready" on their own.
WITH_USER = {"M8-live-2b", "M8-live-3"}
DONE_ALREADY = {"REL-b5"}  # replaced by the publication done on 2026-12-23


def load(path):
    with open(path, encoding="utf-8-sig") as f:
        data = json.load(f)
    pk = []
    for b in data["briefs"]:
        for w in b["work_packages"]:
            pk.append({
                "id": w["id"].strip(),
                "brief": b["area"],
                "kind": "app" if w.get("builds_app") else "lib",
                "size": w.get("size", "M"),
                "deps_raw": [d.strip() for d in w.get("depends_on", []) if d.strip()],
                "title": " ".join(w.get("title", "").split()),
                "closes": w.get("closes", []) or [],
                "needs_ok": w.get("needs_user_ok", []) or [],
                "crates": w.get("crates", []) or [],
            })
    return pk


def resolve(pk):
    ids = [p["id"] for p in pk]
    idset = set(ids)
    unknown = []
    for p in pk:
        deps = []
        for d in p["deps_raw"]:
            if d in idset:
                deps.append(d)
                continue
            # a group id: every package whose id starts with it, optional ones left out
            group = [i for i in ids if i.startswith(d) and i != p["id"] and i not in OPTIONAL
                     and (len(i) == len(d) or not (d[-1].isdigit() and i[len(d)].isdigit()))]
            if group:
                deps.extend(group)
            else:
                unknown.append((p["id"], d))
        seen = []
        for d in deps:
            if d not in seen and d != p["id"]:
                seen.append(d)
        p["deps"] = seen
    return unknown


def cycles(pk):
    graph = {p["id"]: p["deps"] for p in pk}
    state, stack, found = {}, [], []

    def visit(n):
        state[n] = 1
        stack.append(n)
        for m in graph.get(n, []):
            if state.get(m) == 1:
                found.append(stack[stack.index(m):] + [m])
            elif state.get(m) is None:
                visit(m)
        stack.pop()
        state[n] = 2

    sys.setrecursionlimit(10000)
    for n in graph:
        if state.get(n) is None:
            visit(n)
    return found


def layers(pk):
    graph = {p["id"]: p["deps"] for p in pk}
    depth = {}

    def d(n, trail=()):
        if n in depth:
            return depth[n]
        if n in trail:
            return 0
        v = 0
        for m in graph.get(n, []):
            v = max(v, d(m, trail + (n,)) + 1)
        depth[n] = v
        return v

    for n in graph:
        d(n)
    return depth


def main():
    cmd = sys.argv[1]
    if cmd in ("check", "layers", "tsv"):
        pk = load(sys.argv[2])
        unknown = resolve(pk)
        cyc = cycles(pk)
        if cmd == "check":
            print(f"packages: {len(pk)}  app: {sum(p['kind']=='app' for p in pk)}  lib: {sum(p['kind']=='lib' for p in pk)}")
            print("unknown deps:", unknown)
            print("cycles:", len(cyc))
            for c in cyc[:12]:
                print("  ", " -> ".join(c))
            dup = {i for i in [p['id'] for p in pk] if [p['id'] for p in pk].count(i) > 1}
            print("duplicate ids:", sorted(dup))
        elif cmd == "layers":
            dep = layers(pk)
            by = {}
            for p in pk:
                by.setdefault(dep[p["id"]], []).append(p)
            for k in sorted(by):
                app = [p["id"] for p in by[k] if p["kind"] == "app"]
                lib = [p["id"] for p in by[k] if p["kind"] == "lib"]
                print(f"L{k:02d} lib[{len(lib)}]: {' '.join(lib)}")
                print(f"    app[{len(app)}]: {' '.join(app)}")
        else:
            dep = layers(pk)
            with open(sys.argv[3], "w", encoding="utf-8", newline="\n") as f:
                f.write("id\tbrief\tkind\tsize\tlayer\tstatus\tdepends_on\ttitle\n")
                for p in pk:
                    status = "done" if p["id"] in DONE_ALREADY else ("optional" if p["id"] in OPTIONAL else ("with-user" if p["id"] in WITH_USER else "open"))
                    f.write("\t".join([p["id"], p["brief"], p["kind"], p["size"], str(dep[p["id"]]), status,
                                       ",".join(p["deps"]), p["title"]]) + "\n")
            print("written", sys.argv[3], len(pk))
    elif cmd == "ready":
        rows = []
        with open(sys.argv[2], encoding="utf-8") as f:
            head = f.readline().rstrip("\n").split("\t")
            for line in f:
                v = line.rstrip("\n").split("\t")
                rows.append(dict(zip(head, v)))
        done = {r["id"] for r in rows if r["status"] == "done"}
        busy = {r["id"] for r in rows if r["status"] == "running"}
        for kind in ("lib", "app"):
            out = []
            for r in rows:
                if r["status"] != "open" or r["kind"] != kind:
                    continue
                deps = [d for d in r["depends_on"].split(",") if d]
                if all(d in done for d in deps):
                    out.append(f"{r['id']}({r['size']})")
            print(f"ready {kind} [{len(out)}]: {' '.join(out)}")
        print(f"done {len(done)}  running {len(busy)}  open {sum(r['status']=='open' for r in rows)}")


if __name__ == "__main__":
    main()
