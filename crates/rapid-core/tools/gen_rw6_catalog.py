"""Generate crates/rapid-core/src/target/rw6_catalog.rs from a manual index.

Usage: python -I gen_rw6_catalog.py <rw6-index.tsv> <out.rs>

The TSV comes from manual_index.py run over the text of 3HAC050917-001 rev AC:
section<TAB>name<TAB>first page<TAB>footer option label<TAB>title.
"""

import sys

KINDS = {"1": "Instruction", "2": "Function", "3": "DataType"}

# Footer labels that are not option names: the footer of the section's first
# page was cut by a page break and the following page's footer carries no
# label either (checked by hand in the page text).
NOT_STATED = {"===== PAGE 729 =====", "===== PAGE 1303 ====="}

# Spelling slips in the manual's footers, mapped to the spelling the manual
# uses everywhere else for the same option.
TYPOS = {
    "Robor Reference Interface": "Robot Reference Interface",
    "Integrated Vison": "Integrated Vision",
}


def main() -> int:
    if len(sys.argv) != 3:
        print("usage: gen_rw6_catalog.py <rw6-index.tsv> <out.rs>", file=sys.stderr)
        return 2
    rows = []
    with open(sys.argv[1], encoding="utf-8") as handle:
        for raw in handle:
            parts = raw.rstrip("\n").split("\t")
            if len(parts) != 5:
                print(f"bad row: {raw!r}", file=sys.stderr)
                return 1
            sec, name, page, option, _title = parts
            kind = KINDS[sec.split(".")[0]]
            if option in NOT_STATED:
                option = ""
            option = TYPOS.get(option, option)
            if '"' in option or "\\" in option or '"' in name:
                print(f"unexpected character in row: {raw!r}", file=sys.stderr)
                return 1
            rows.append((name.lower(), kind, name, int(page), option))
    rows.sort(key=lambda r: (r[0], r[1]))
    keys = [(r[0], r[1]) for r in rows]
    if len(set(keys)) != len(keys):
        print("duplicate (name, kind) rows", file=sys.stderr)
        return 1
    out = []
    out.append("// @generated from the section index of 3HAC050917-001 rev AC; do not edit by hand.\n")
    out.append("//\n")
    out.append("// Source: *Technical reference manual - RAPID Instructions, Functions and\n")
    out.append("// Data types*, 3HAC050917-001 rev AC (RobotWare 6.16.04): every section of\n")
    out.append("// chapters 1-3 with the first page of its section and the RobotWare option\n")
    out.append("// named in that page's running footer. Two sections' footers name no option\n")
    out.append("// (SiClose, GetNextOption): \"\". Two footer spelling slips are normalized to\n")
    out.append("// the spelling the manual uses elsewhere (\"Robor Reference Interface\",\n")
    out.append("// \"Integrated Vison\"). Regenerate with the scripts in crates/rapid-core/tools/\n")
    out.append("// (see the README there).\n")
    out.append("\n")
    out.append("use super::{BuiltinKind, CatalogRow};\n")
    out.append("\n")
    out.append(f"/// The {len(rows)} sections, sorted by lower-cased name, then kind.\n")
    out.append("#[rustfmt::skip]\n")
    out.append("pub(super) const CATALOG: &[CatalogRow] = &[\n")
    for key, kind, name, page, option in rows:
        out.append(
            f'    CatalogRow {{ key: "{key}", name: "{name}", kind: BuiltinKind::{kind}, '
            f'page: {page}, option: "{option}" }},\n'
        )
    out.append("];\n")
    with open(sys.argv[2], "w", encoding="utf-8", newline="\n") as handle:
        handle.write("".join(out))
    print(f"rows: {len(rows)}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
