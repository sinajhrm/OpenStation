# rapid-core manual tools

Developer scripts that turn ABB's RAPID manuals (official PDFs) into the
cited tables in `src/target/` (ADR-009). They are not part of the build or the
tests: nothing here runs during `cargo build` or `cargo test`.

The manuals themselves are ABB's copyright and stay out of git. Download them
into a folder of their own, keep it apart from these scripts, and pass paths as
arguments. Run Python in isolated mode (`-I`) from an empty working folder.

Needs Python, and [`pypdf`](https://pypi.org/project/pypdf/) for the text
extraction only. Verified with Python 3.15.2 and pypdf 7.2.0; other versions
may extract text differently. Under `-I` a user-site `pypdf` is not visible,
so either install it where `-I` sees it or add its folder to `sys.path` in a
launcher.

| Script | Input | Output |
|---|---|---|
| `extract_pdf_text.py` | a manual PDF | its text, one `===== PAGE n =====` marker per page |
| `manual_index.py` | the text of an *Instructions, Functions and Data types* manual | one TSV row per section: section, name, first page, footer option label, title |
| `gen_rw6_catalog.py` | that TSV, for 3HAC050917-001 rev AC | `src/target/rw6_catalog.rs` |
| `kernel_diff.py` | the texts of two RAPID kernel manuals | a diff of their content, page furniture removed, each hunk naming its PDF pages |

## Regenerating `src/target/rw6_catalog.rs`

    python -I extract_pdf_text.py <3HAC050917-001 rev AC.pdf> <work>/rw6.txt
    python -I manual_index.py <work>/rw6.txt <work>/rw6-index.tsv
    python -I gen_rw6_catalog.py <work>/rw6-index.tsv ../src/target/rw6_catalog.rs

Expected output: `pages: 1848`, `sections: 690`, `rows: 690`. On 2026-12-04
this pipeline reproduced the committed catalog byte for byte. The generator
fixes two hand-checked footer quirks (`NOT_STATED`, `TYPOS`); a new manual
revision needs those lists re-checked.

The revision-table rows in `src/target.rs` (`RW6_ADDED`, `RW6_REMOVED`,
`ARG_ROWS`) and the language rules (`FEATURE_ROWS`) are written by hand from
the manuals, each with its page cite. These scripts do not produce them.

## Comparing kernel manuals

    python -I kernel_diff.py <old kernel.txt> <new kernel.txt> <work>/kernel.diff

This is how the RobotWare 6 kernel (3HAC050946-001 rev L) was compared with
the RobotWare 8 kernel (3HAC098388-001 rev C). The findings are in
`docs/decisions.md`, "Reference log — RAPID kernel RW 6 versus RW 8".
