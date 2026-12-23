"""Diff two RAPID kernel manual text extractions, ignoring page furniture.

Usage: python -I kernel_diff.py <old.txt> <new.txt> <out.diff>

Both inputs are extract_pdf_text.py dumps with "===== PAGE n =====" markers.
Page headers and footers, copyright lines and page-number cross references
are normalised away so that only content differences remain. Each hunk
header names the PDF pages of both sides, so findings can be cited.
"""

import difflib
import re
import sys

DROP = [
    re.compile(r"^===== PAGE \d+ =====$"),
    re.compile(r"^Technical reference manual - RAPID kernel( \d+)?$"),
    re.compile(r"^\d+ Technical reference manual - RAPID kernel$"),
    re.compile(r"^3HAC0\d+-001 Revision: \w+$"),
    re.compile(r"^© Copyright .*ABB\. All rights reserved\.$"),
    re.compile(r"^Continues on next page$"),
    re.compile(r"^Continued$"),
]
PAGE_REF = re.compile(r"on page \d+")


def load(path: str) -> list[tuple[int, str]]:
    lines: list[tuple[int, str]] = []
    page = 0
    with open(path, encoding="utf-8", errors="replace") as handle:
        for raw in handle:
            line = raw.rstrip("\n").strip()
            marker = re.match(r"^===== PAGE (\d+) =====$", line)
            if marker:
                page = int(marker.group(1))
                continue
            if not line or any(p.match(line) for p in DROP):
                continue
            lines.append((page, PAGE_REF.sub("on page N", line)))
    return lines


def main() -> int:
    if len(sys.argv) != 4:
        print("usage: kernel_diff.py <old.txt> <new.txt> <out.diff>", file=sys.stderr)
        return 2
    old = load(sys.argv[1])
    new = load(sys.argv[2])
    old_text = [t for _, t in old]
    new_text = [t for _, t in new]
    matcher = difflib.SequenceMatcher(a=old_text, b=new_text, autojunk=False)
    changed = 0
    with open(sys.argv[3], "w", encoding="utf-8") as out:
        for tag, i1, i2, j1, j2 in matcher.get_opcodes():
            if tag == "equal":
                continue
            changed += 1
            old_pages = sorted({old[i][0] for i in range(i1, i2)})
            new_pages = sorted({new[j][0] for j in range(j1, j2)})
            out.write(f"@@ {tag}: old pdf pages {old_pages} | new pdf pages {new_pages}\n")
            for i in range(i1, i2):
                out.write(f"- {old_text[i]}\n")
            for j in range(j1, j2):
                out.write(f"+ {new_text[j]}\n")
    print(f"old lines {len(old)}, new lines {len(new)}, changed hunks {changed}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
