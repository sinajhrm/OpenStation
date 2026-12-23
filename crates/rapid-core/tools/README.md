# rapid-core manual tools

Developer scripts that turn ABB's RAPID manuals (official PDFs) into the
cited tables in `src/target/` (ADR-009). They are not part of the build or the
tests: nothing here runs during `cargo build` or `cargo test`.

The manuals themselves are ABB's copyright and stay out of git, and so does
every file made from their text (the extracted text, the review dump, the
example modules). Download them into a folder of their own, keep it apart
from these scripts, and pass paths as arguments. Run Python in isolated mode
(`-I`) from an empty working folder.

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
| `gen_rw6_signatures.py` | the text of 3HAC050917-001 rev AC | `src/target/rw6_signatures.rs`; with `--tsv`, a review dump of every Syntax block |
| `manual_examples.py` | the text of 3HAC050917-001 rev AC | one small module per example statement of the manual, to run through `rapid_check` |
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

## Regenerating `src/target/rw6_signatures.rs`

The table of builtin parameter lists (`rapid_core::target::BuiltinSignature`)
comes from the formal Syntax block that ends each instruction and function
section of the same manual. The PDF is public; ABB's library serves it from

    https://search.abb.com/library/Download.aspx?DocumentID=3HAC050917-001&LanguageCode=en&DocumentPartId=&Action=Launch

(16,120,263 bytes, SHA-256
`0B027A9D7C569407EDD3C74D0789E0FC97B688672B9E80B261878D775EDA06B1` on
2026-12-23; its page footers read "3HAC050917-001 Revision: AC").

    python -I extract_pdf_text.py <3HAC050917-001 rev AC.pdf> <work>/rw6.txt
    python -I gen_rw6_signatures.py <work>/rw6.txt ../src/target/rw6_signatures.rs --tsv <work>/review.tsv

Expected output: `pages: 1848`, then
`blocks: 588 rows: 500 skipped: 88 (data-type blocks left out: 8; Syntax headings outside a catalog section: 3)`
and one line per skipped section. On 2026-12-23 this reproduced the committed
table byte for byte. The unit test `signatures_are_sorted_and_well_formed`
pins the row count.

What the generator does, in order:

1. **Reads each block** into parameters: name, optional (written with `'\'`),
   position (`|` alternatives share one), access mode, data type, array
   dimensions. It survives the manual's spacing and quoting slips and
   repairs four known typos (a bracket that closes before its type, a stray
   `]`, a nested bracket around alternatives, a function without `'('`); the
   dump names every repair. A block that does not read completely gives no
   row.
2. **Holds the block against the section's Arguments list.** The short form
   under the heading must have the same number, order and optionality of
   parameters, and each parameter's own entry must give the same data type
   (a switch against a value included). The other way round, every entry
   with a `Data type:` line must name a parameter of the block or the short
   form; a placeholder for numbered parameters counts (`TPFKx` for `TPFK1`
   to `TPFK5`). Where they disagree there is no row. Where only a spelling
   differs between block and short form the row keeps both (`alias`). A `|`
   between optional parameters counts only where both print it.
3. **Applies three hand tables**, each entry with its page and reason:
   `OVERRIDES` (a corrected block to read in place of the manual's; empty so
   far), `NO_ROW` (sections dropped because an example of the manual
   contradicts both the block and the Arguments list) and `UNCLEAR_MODES`
   (parameters whose access mode becomes `Unknown` because an example passes
   a literal where the block prints VAR).

A builtin without a row keeps its arguments unjudged; the generated file
lists every such section with a reason code. To give a missing instruction a
row (the visual-programming palette may need one), add an `OVERRIDES` entry
with the page and the reason; do not edit the generated file.

### Review after regenerating

Read `review.tsv` beside the PDF for at least the rows the unit tests
`movel_signature_matches_page_466` and `hand_checked_rows_match_the_manual`
pin, and for every row with a repair note. Then run the manual's own
examples through the checker:

    python -I manual_examples.py <work>/rw6.txt <work>/examples
    cargo run -p rapid-core --example rapid_check -- --robotware 6.16.04 <work>/examples/ex*.mod

(A shell that does not expand `*` needs the file names passed in batches of
a few hundred.) On 2026-12-23 this wrote `statements: 1205`, and the output
held exactly one diagnostic containing `syntax p.`: `SetupCyclicBool m1, 5;`,
which the manual itself gives as a wrong call (p. 721). Any other such
diagnostic is the manual contradicting its own Syntax block: read the pages,
then correct the block (`OVERRIDES`), drop the row (`NO_ROW`) or mark the
mode (`UNCLEAR_MODES`). Lines of the manual that are not RAPID fail to parse
there; those errors do not matter.

## Comparing kernel manuals

    python -I kernel_diff.py <old kernel.txt> <new kernel.txt> <work>/kernel.diff

This is how the RobotWare 6 kernel (3HAC050946-001 rev L) was compared with
the RobotWare 8 kernel (3HAC098388-001 rev C). The findings are in
`docs/decisions.md`, "Reference log — RAPID kernel RW 6 versus RW 8".
