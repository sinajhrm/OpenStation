"""List every section of a RAPID Instructions, Functions and Data types manual
with the RobotWare option named in its running footer.

Usage: python -I manual_index.py <manual-text.txt> <out.tsv>

The input is the text extract_pdf_text.py writes. Page footers look like:
    1 Instructions
    1.12 Break - Break program execution
    RobotWare Base
Each output row is: section<TAB>name<TAB>first pdf page<TAB>footer option
label<TAB>title. A section's first page is the first page whose footer names
it; pages before 26 (front matter and table of contents) are skipped.
"""

import re
import sys

HEADER = re.compile(r"^(?P<sec>[123]\.\d+) (?P<name>[A-Za-z_][A-Za-z0-9_]*) - (?P<title>.+)$")
CHAPTER = re.compile(r"^(?P<num>[123]) (Instructions|Functions|Data ?types)$")


def main() -> int:
    if len(sys.argv) != 3:
        print("usage: manual_index.py <manual-text.txt> <out.tsv>", file=sys.stderr)
        return 2
    page = 0
    seen: dict[str, tuple[str, str, int, str]] = {}
    with open(sys.argv[1], encoding="utf-8", errors="replace") as handle:
        lines = [raw.rstrip("\n") for raw in handle]
    for i, line in enumerate(lines):
        marker = re.match(r"^===== PAGE (\d+) =====$", line)
        if marker:
            page = int(marker.group(1))
            continue
        if not CHAPTER.match(line) or i + 2 >= len(lines):
            continue
        head = HEADER.match(lines[i + 1].strip())
        if not head or page < 26:
            continue
        option = lines[i + 2].strip()
        key = head.group("sec")
        if key not in seen:
            seen[key] = (head.group("name"), head.group("title"), page, option)
    with open(sys.argv[2], "w", encoding="utf-8") as out:
        for sec, (name, title, first_page, option) in sorted(
            seen.items(), key=lambda kv: [int(p) for p in kv[0].split(".")]
        ):
            out.write(f"{sec}\t{name}\t{first_page}\t{option}\t{title}\n")
    print(f"sections: {len(seen)}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
