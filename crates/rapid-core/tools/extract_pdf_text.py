"""Extract per-page text from a PDF into one text file with page markers.

Usage: python -I extract_pdf_text.py <in.pdf> <out.txt>

Each page starts with a line "===== PAGE n =====" (n counts from 1, the PDF's
own page order). Needs the `pypdf` package. Used to turn an ABB manual into
the text that manual_index.py and kernel_diff.py read (README.md).
"""

import sys

from pypdf import PdfReader


def main() -> int:
    if len(sys.argv) != 3:
        print("usage: extract_pdf_text.py <in.pdf> <out.txt>", file=sys.stderr)
        return 2
    reader = PdfReader(sys.argv[1])
    with open(sys.argv[2], "w", encoding="utf-8", errors="replace") as out:
        for i, page in enumerate(reader.pages, start=1):
            out.write(f"\n===== PAGE {i} =====\n")
            try:
                out.write(page.extract_text() or "")
            except Exception as exc:  # noqa: BLE001 - keep going page by page
                out.write(f"[extraction error: {exc}]")
    print(f"pages: {len(reader.pages)}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
