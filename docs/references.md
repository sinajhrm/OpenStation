# Reference Sources & Verification Policy

**Read when:** about to rely on any RAPID instruction, RWS endpoint, or robot model figure — before writing the code, not after.
**Related:** [glossary.md](glossary.md) · [decisions.md](decisions.md) (where verified decisions are logged)

## Sources

- **RAPID semantics:** the official ABB *RAPID Reference Manual* (and the application manuals for motion and I/O). When a signature or behavior is uncertain, ask the user for the relevant excerpt rather than guessing; cite the manual section in [decisions.md](decisions.md) for every semantic decision. Manuals on file (user-supplied, official ABB PDFs):
  - **Language rules:**
    - RobotWare 7/8: *Technical reference manual — RAPID kernel*, **3HAC098388-001 rev C** (RobotWare 8.3). It is authoritative for lexical elements, types, expressions, statements, routine declarations, error recovery, interrupts and modules. Cite it as `kernel §x.y`. Verification log: decisions.md, "M1 verification log — RAPID kernel 3HAC098388-001".
    - RobotWare 6: the same manual's RW 6 edition, **3HAC050946-001 rev L** (RobotWare 6.16.03). Cite it as `kernel 3HAC050946-001 rev L §x.y`. Its differences from rev C are logged in decisions.md, "Reference log — RAPID kernel RW 6 versus RW 8".
  - **Instruction, function and data-type signatures:**
    - RobotWare 6: *RAPID Instructions, Functions and Data types*, **3HAC050917-001 rev AC** (RobotWare 6.16.04). Cite it as `3HAC050917-001 rev AC p. N`. It verified `\TLoad` (MoveL syntax, p. 466). Log: decisions.md, "Reference log — RAPID Instructions, Functions and Data types RW 6".
    - RobotWare 5: the same title, **3HAC16581-1 rev J** (RobotWare 5.13). Cite it as `3HAC16581-1 rev J p. N`.
    - RobotWare 7/8: not on file (3HAC098387-001).
  - **Controller configuration (RW 6):** *Technical reference manual — System parameters*, **3HAC050948-001 rev AD** (RobotWare 6.16.03). It covers the `.cfg` files (SIO, SYS, EIO, MMC, MOC, PROC), I/O signals, tasks, module loading, and whether configurations and backups carry across RobotWare versions. It is **not** a data-type reference. Cite it as `sysparam p. N`. Log: decisions.md, "Reference log — System parameters 3HAC050948-001".
  - **Version policy (ADR-009, accepted):** a RAPID check is made for a target RobotWare (`rapid_core::target`; `rapid_check --robotware <version>`). Each version-dependent fact is a cited row there, and anything the manuals on file do not cover for that release is reported as unverified, naming the missing manual. Without a target, the toolchain checks "any RobotWare", the union of the manuals on file.
- **Robot model data:** the product specifications. Their numbers are the robot catalog, `station_model::robots`, where every entry cites its pages.
  - *Product specification — IRB 4600*, **3HAC032885-001 rev AK**. It gives the variants, axis working ranges, speeds and dimension drawings. Cite it as `PS IRB 4600 p. N`. Log: decisions.md, "Reference log — IRB 4600 product specification" and "Reference log — IRB 4600 variants".
  - *Product specification — IRB 1200*, **3HAC046982-001 rev V** (IRB 1200-5/0.9 and IRB 1200-7/0.7 on IRC5). The official ABB PDF, read from ABB's public library (it was not supplied by the user; it is not in the repository). Cite it as `PS IRB 1200 p. N`. Log: decisions.md, "Reference log — IRB 1200 product specification".
- **Manual sets by RobotWare line.** The IDs come from the manuals' own reference tables; a set must be on file before that line's profile can be called verified (ADR-009).

  | Line | Instructions, functions, data types | RAPID kernel | RAPID Overview | System parameters |
  |---|---|---|---|---|
  | RW 5.x (IRC5) | 3HAC16581-1, **on file** (rev J, RW 5.13) | 3HAC16585-1 | 3HAC16580-1 | not named |
  | RW 6.x (IRC5) | 3HAC050917-001, **on file** (rev AC, 6.16.04) | 3HAC050946-001, **on file** (rev L, 6.16.03) | 3HAC050947-001 | 3HAC050948-001, **on file** (rev AD, 6.16.03) |
  | RW 7/8 (OmniCore) | 3HAC098387-001 | 3HAC098388-001, **on file** (rev C, 8.3) | 3HAC098389-001 | 3HAC098390-001 |

  Sources for the IDs: rev J p. 13 (RW 5.x), sysparam p. 23–24 (RW 6.x), kernel p. 9 (RW 7/8). Rev J names no system-parameters manual for RW 5.x.
- **Real-world evidence, not a manual:** the user's cell sample: a RobotStudio virtual-controller backup (IRC5, RobotWare 6.10.01, IRB 4600-40/2.55 Type C), its station file, and the part's SAT CAD. It is kept out of git (`RobotStudioExampleFiles/`; private).
  - It shows what one RobotWare 6.10 system accepted and how its files look; it never defines semantics.
  - Log: decisions.md, "Reference log — user cell sample".
  - To re-check its RAPID: `rapid-core`'s `rapid_check` example with `--robotware 6.10.01` (progress.md, how to run).
- **RWS:** the official ABB Developer Center Robot Web Services API reference. Build the mock server from real response shapes, and note in [decisions.md](decisions.md) which controller/RobotWare versions the fixtures represent.
- **STEP (ISO 10303) for the CAD import:** the STEP Tools pages of the standard; the reader's facts and their quotations are logged in [decisions.md](decisions.md), entries "Exact-CAD STEP reader ... A35" and "STEP B-spline faces and assembly placements (ADR-010 follow-up)" (in "Round 8 of the completion plan"), and in [plan/m2-step.md](plan/m2-step.md) (Facts).
  - Part 42 geometry schema (P42): `https://www.steptools.com/stds/smrl/data/resource_docs/geometric_and_topological_representation/sys/4_schema.htm`; topology schema: `.../sys/5_schema.htm`. Cite as `P42 4.5.n` / `P42 5.5.n`.
  - Part 43 representation structures (P43): `https://www.steptools.com/stds/smrl/data/resource_docs/representation_structures/sys/4_schema.htm`. Cite as `P43 4.4.n`.
  - ISO/TS 10303-1345 Annex F, assembly structure guide (G1345): `https://www.steptools.com/stds/smrl/data/modules/item_definition_structure/sys/f_guide.htm`. Cite as `G1345 F.n`.
  - ISO/TS 10303-1027 contextual shape positioning: `https://www.steptools.com/stds/smrl/data/modules/contextual_shape_positioning/sys/4_info_reqs.htm`.
  - Merged AP schema, entity pages (AIM): `https://www.steptools.com/stds/stp_aim/html/t_<entity>.html` (attribute orders; inherited attributes first, the Part 21 order of a simple instance). Cite as `AIM t_<entity>`.
  - Part 21 exchange structure: only secondary sources so far (Wikipedia "ISO 10303-21"); what rests on them stays under A35.
  - Real exporter files: NIST MBE PMI test files (`https://www.nist.gov/el/systems-integration-division-73400/mbe-pmi-validation-and-conformance-testing/download-free-cad`), "can be used without any restrictions", not committed while the user's answer is open. They show how exporters write files; they never define the standard.
- **The managed Python for extensions (M8-4a1):** the pins and the facts behind the runtime are logged in [decisions.md](decisions.md), "Round 10 of the completion plan", M8-4a1.
  - uv installation and releases: `https://docs.astral.sh/uv/getting-started/installation/`, `https://github.com/astral-sh/uv/releases` (the pinned version's SHA-256 values from `https://github.com/astral-sh/uv/releases/download/<version>/<asset>.sha256`).
  - uv CLI (`uv python install`, `uv python find`, `uv sync --script`, `uv tool install`, `--offline`): `https://docs.astral.sh/uv/reference/cli/`; environment variables: `https://docs.astral.sh/uv/reference/environment/`; storage: `https://docs.astral.sh/uv/reference/storage/`; scripts guide: `https://docs.astral.sh/uv/guides/scripts/`.
  - PEP 723 inline script metadata: `https://packaging.python.org/en/latest/specifications/inline-script-metadata/`.
  - ruff on PyPI: `https://pypi.org/pypi/ruff/json`.
  - Windows `tar`: `https://learn.microsoft.com/en-us/windows/tar/`; WinHTTP redirect defaults: `https://learn.microsoft.com/en-us/windows/win32/winhttp/option-flags`; process creation flags: `https://learn.microsoft.com/en-us/windows/win32/procthread/process-creation-flags`.

## Policy

An unverified fact is either an `// ASSUMPTION:` comment logged in [decisions.md](decisions.md), or a question to the user — never a silent invention. This restates CLAUDE.md rule 5 with the concrete sources.
