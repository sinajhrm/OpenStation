# Decision Log (ADRs) — append-only

**Read when:** making any architecture choice, adding any non-trivial dependency, or recording an assumption. Append entries; superseding an ADR is a new ADR, never an edit.
**Related:** [architecture.md](architecture.md) · [conventions.md](conventions.md) · [references.md](references.md)

## Format

    ## ADR-NNN: <title> — <date>
    Status: proposed | accepted | superseded by ADR-MMM
    Context: <the forces at play>
    Decision: <what we chose>
    Consequences: <what this costs/buys us>

Assumptions carried in code as `// ASSUMPTION:` are logged here too (one ADR or a dated assumptions list per milestone — either is fine, consistency within the milestone is not).

---

## ADR-001: UI / 3D stack — 2026-12-03

Status: proposed — **awaiting user approval; no GUI code until approved**

Context: the GUI framework is the one decision that is expensive to reverse. Candidates and criteria were fixed in the M0 pack:

1. Bevy (ECS + renderer) with egui tool panels
2. Tauri 2 shell with a Three.js / Babylon.js viewport (domain logic stays in Rust)
3. egui + wgpu (via eframe/winit) with a custom scene layer

### Tradeoff matrix

| Criterion | 1 · Bevy + egui | 2 · Tauri 2 + Three.js | 3 · egui + wgpu custom |
|---|---|---|---|
| 500k–1M-tri CAD meshes | **Good** — wgpu renderer, frustum culling, instancing built in | **Risky** — WebGL/WebGPU inside WebView2/WKWebView/webkitgtk; browser GPU blocklists and per-webview variance decide, not us | **Good** — same wgpu as Bevy; we write instancing/culling ourselves, tuned to CAD (static scenes, few materials) |
| Picking / selection / gizmos | Good — `bevy_picking` in-tree, `transform-gizmo-bevy` | **Best out of box** — three.js raycaster + TransformControls are mature | DIY ray-cast picking + `transform-gizmo-egui`; the BVH we need anyway for `kine` collision (M3) does double duty |
| Camera work (orbit/pan/zoom/focus) | Plugins exist, CAD feel needs tuning | Mature examples everywhere | Hand-rolled (~300 lines, well-understood); exact CAD feel |
| Packaging / offline install | ~50 MB+, self-contained | Smallest app, **but** needs system webview: WebView2 (preinstalled Win11, offline bootstrapper on Win10), webkitgtk pain on Linux | **Smallest self-contained** (~20–30 MB), no system dependency beyond GPU drivers |
| GPU driver pain per OS | wgpu: Vulkan/Metal/DX12 + GL fallback — ours to control | Webview GPU blocklists + compositor quirks — **not ours to control**; worst case for an industrial tool | Same wgpu story as Bevy, minus engine abstraction layers |
| Maintainability (multi-year industrial tool) | **Churn tax**: breaking 0.x releases ~every 3–4 months; ECS mirrors our domain state into a second world model | Two languages, IPC serialization across the UI↔domain boundary; contradicts "UI → domain crates" direct-call architecture and "Rust-based" charter | Small, stable API surfaces (egui famously so; wgpu migrations mechanical); all state lives in our domain crates, UI reads it directly |
| Dev velocity | **Fastest to first lit 3D scene**; slower later (fighting ECS for an app-shaped tool) | Fastest UI chrome; viewport + bridge slow and risky | Slowest first week (scene layer is ours: ~M2-sized, bounded); no framework fights after |
| E2E/testing fit (M0 hook, headless CI) | Headless possible (`bevy_render` off) but engine loop owns control flow | Driving a webview headless across 3 OSes in CI is the clunkiest path | **Best** — plain Rust app loop; hook calls domain code directly; offscreen wgpu for render tests |
| Accessibility (quality.md) | AccessKit integrated via egui | Full web a11y stack — strongest | AccessKit integrated in egui/eframe |

### Recommendation — option 3: egui + wgpu (eframe) with a custom scene layer

Why: this is an industrial CAD-style tool, not a game — a stable, inspectable, all-Rust stack beats engine convenience. Option 3 is the only candidate where (a) the UI calls domain crates directly with no ECS mirror or IPC bridge (architecture.md's load-bearing rule), (b) the M0 automation hook drives the real app headless on CI without fighting an engine loop or a webview, (c) dependency churn is lowest over a multi-year horizon, and (d) packaging is a single self-contained binary per OS. The cost is honest: M2 spends its first stretch building a viewport layer (mesh store, camera, grid, picking, display modes) instead of importing one — bounded, CAD-shaped work we control, and the picking BVH is shared with M3 collision.

Runner-up: Bevy (option 1), if M2's viewport work overruns its budget — it buys the renderer back at the price of ECS state-mirroring and version churn. Rejected: Tauri (option 2) — the viewport risk sits in webview GPU behavior we cannot control, and the IPC bridge violates the dependency-direction rule.

Consequences: UI crate (post-approval) = `eframe` + `egui` + `wgpu` + `winit`; we own the scene layer; egui/wgpu version bumps are scheduled maintenance; no system webview dependency; i18n via external string catalog (M2), accessibility via AccessKit.

Decision: **accepted — approved by the user 2026-12-03** (explicit approval in chat). GUI work is unblocked. The UI crate is named `openstation-app` (binary `openstation`), built on `eframe`/`egui` with the `wgpu` backend; version pins are recorded in the workspace manifest and below as they land.

---

## ADR-002: `automation-api` crate added to the crate map — 2026-12-03

Status: accepted

Context: M0 requires designing the test-automation hook trait now (architecture.md "Test-automation hook"), but the UI crate that implements it does not exist until ADR-001 is approved, and the E2E harness must link the trait without pulling in any UI. The crate map in architecture.md did not name a home for it; changing the crate map requires an ADR (architecture.md, "Changing this file").

Decision: add one UI-agnostic, zero-dependency crate `automation-api` holding the `AutomationHook` trait and its operation/probe/report vocabulary. The UI crate implements it by delegating to domain crates; the E2E harness consumes it; domain crates never depend on it. v0 surface is deliberately small and `#[non_exhaustive]`; it is locked when its first real consumer lands (M2), and surface changes until then go through this log.

Consequences: the crate map has eight workspace crates plus the future UI crate; architecture.md updated accordingly (same session). No new external dependencies (std only; the error enum hand-implements `Display`/`Error` to keep M0 dependency-free).

---

## ADR-003: M1 lexer design, parser library, test dependencies — 2026-12-03

Status: accepted

Context: M1 requires an industrial-grade RAPID frontend with lossless round-tripping, spans on everything, and no panics on arbitrary input. The milestone constrains the **parser** to `winnow` or `chumsky`; it does not constrain the lexer.

Decision:

1. **Lexer: hand-written**, in `rapid-core::lexer`. Rationale: the losslessness guarantee (trivia tokens; concatenation reproduces the source byte-for-byte) and totality (error tokens, never failures) are easiest to prove and test over a ~400-line hand-rolled scanner with zero dependencies; combinator or lexer-generator layers add nothing at this level. ASCII-case-insensitive keyword table; spans are byte ranges.
2. **Parser: `chumsky`** (over `winnow`), to be added when the parser lands. Rationale: chumsky is purpose-built for programming-language frontends — error *recovery* (keep parsing after a mistake, emit several good diagnostics per file), span-carrying combinators, and typed rich errors match the M1 diagnostic bar (`file:line:col` + caret). `winnow` is leaner and faster for data formats, but recovery and diagnostics are DIY there, which is where the milestone's quality actually lives. Parse-budget risk (5k lines < 100 ms) is low for either; benchmarked with `criterion` when the parser lands. If chumsky's API fights the lossless-token-stream design in practice, switching is a new ADR.
3. **Dev-dependency: `proptest 1`** (MIT OR Apache-2.0) in `rapid-core` — property-based tests are mandated by `docs/testing.md` (totality/losslessness over arbitrary input now; parser round-trip and formatter idempotence later).

Consequences: we own ~400 lines of scanner; the parser consumes the token stream (trivia-filtered) rather than raw text; chumsky and criterion enter `Cargo.toml` in the parser session, with version pins recorded here.

---

## M1 lexical assumptions — 2026-12-03 (status moved: A1–A12 settled in "M1 verification log — RAPID kernel 3HAC098388-001" below; `\TLoad` verified 2026-12-04 in "Reference log — RAPID Instructions RW 6"; only A10 remains open)

Per `docs/references.md`: these facts are implemented and marked `ASSUMPTION` in `rapid-core/src/lexer.rs`, pending verification against the Technical reference manual — RAPID kernel (3HAC050946), "Lexical elements" chapter. **User: an excerpt of that chapter (or the RobotStudio-installed PDF) settles all five.** Web verification attempt 2026-12-03 reached only a partial excerpt of RAPID Overview (3HAC050947).

- **A1 — Reserved words.** The 58-word list in `lexer::Kw` (ALIAS … XOR). Confirmed from the 3HAC050947 excerpt: ALIAS, BACKWARD, CONNECT, TRYNEXT, VIEWONLY. The remainder is high-confidence recall, unverified. Risk if wrong: a keyword lexes as an identifier or vice versa; parser-level tests will surface it.
- **A2 — Identifiers.** Start with a letter; continue letters/digits/underscore; max 32 characters (constant `MAX_IDENT_LEN`, to be enforced by the semantic checker, not the lexer); the language is case-insensitive.
- **A3 — Comments.** `!` starts a comment reaching end of line; no block comments.
- **A4 — Numeric literals.** Forms: `12`, `3.14`, `2.`, `.5`, and exponent `1E3` / `2.5E-2` (per the kernel EBNF's optional integer/fraction parts); no hex/octal/binary literals.
- **A5 — String literals.** Double-quoted; `""` embeds one quote; backslash is an ordinary character (no escape sequences); strings do not span lines.

Corpus note: `rapid-core/tests/corpus/valid/*` are written against the M1 scope list and standard RAPID practice but have not run on a real controller; real exported modules supplied by the user supersede them.

---

## ADR-004: multi-brand direction affirmed by the user — 2026-12-03

Status: accepted

Context: the user directed that OpenStation must be usable for non-ABB robots as well — in the spirit of tools that support a range of robot brands (RoboDK-style). The architecture already carries this ("Language abstraction (multi-brand readiness)" in architecture.md; `program-ir` is language-neutral by contract), and the charter still defers actually building KUKA KRL / FANUC TP / URScript frontends.

Decision: multi-brand support is a confirmed product goal, not just an architectural courtesy. Concretely, from now on: (1) `program-ir` neutrality is a review criterion for every M1 lowering decision — RAPID-only concepts need an explicit neutral generalization or a documented RAPID-extension node; (2) the robot definition schema in `station-model`/`kine` (M2/M3) is brand-neutral from its first version (generic serial-manipulator parameters, not ABB-specific fields); (3) the virtual controller's execution services API stays language-agnostic (it already interprets IR only); (4) UI copy prefers neutral terms where they exist, with brand terms shown in brand contexts. Building non-ABB frontends remains out of scope until the user pulls it in (charter unchanged).

Consequences: slightly more design effort at every IR/schema decision now; a dramatically cheaper path to a second robot brand later. The IR neutrality rule gains a practical test: "could a URScript frontend target this node without touching the interpreter?"

---

## ADR-005: UI stack pins and local-toolchain caveat — 2026-12-03

Status: accepted

Context: ADR-001 approval unblocked the app shell. Implementing it surfaced two facts. (1) The eframe 0.38 dependency set needs `rust-version = 1.95` (workspace floor raised from 1.85; toolchain is stable ≥ 1.100 everywhere we build) and initially resolved an incoherent pair of `windows` crate versions (0.61 for wgpu-hal, 0.62 for gpu-allocator/accesskit) that failed to compile; `cargo update -p wgpu` re-resolved the graph onto `windows 0.62` only. (2) On the local no-admin dev machine, which uses the `x86_64-pc-windows-gnu` toolchain (MSVC Build Tools need admin), **any binary linking `wgpu 30` dies pre-main with STATUS_ACCESS_VIOLATION** — isolated by micro-probes: `windows 0.62` alone OK, `winit 0.30` alone OK, `egui 0.38` alone OK, `wgpu 30` alone crashes; reproduced in debug/release, GNU ld and lld, eframe 0.38 and 0.32, with and without accesskit.

Decision: pin the UI stack as `eframe 0.38.0` (egui 0.38, wgpu 30.0.2), features `accesskit, default_fonts, wgpu, wayland, x11` (no `glow` — single render backend per ADR-001). Local development on the GNU toolchain builds and lints everything but excludes `openstation-app` from *test/run* (`cargo test --workspace --exclude openstation-app`); the app's runtime verification lives in the CI smoke job (SC-M0-01) on MSVC/Linux/macOS runners. The local fix is an MSVC toolchain, which requires a user decision (admin VS Build Tools install, or permitting `cargo install xwin` + `rust-lld`).

Consequences: honest hole until then — the blank-window criterion is implemented but locally unverifiable; everything else stays fully verified locally. When an MSVC toolchain lands, the exclusion is removed the same session.

**Resolution — 2026-12-03, same day:** the user authorized `xwin`. Setup that works with zero admin rights: official `xwin 0.10.0` release binary → `xwin --accept-license splat --disable-symlinks --output %LOCALAPPDATA%\xwin` (the one failing SDK-include alias symlink needs privileges Windows withholds, but only C/C++ *headers* are affected — the `.lib` directories splat completely); `rust-lld.exe` copied as `lld-link.exe`; user-level `~/.cargo/config.toml` sets `[target.x86_64-pc-windows-msvc]` linker to that `lld-link` plus three `-Lnative` paths (crt, sdk/um, sdk/ucrt). Result: `--target x86_64-pc-windows-msvc` builds, the app opens a real "OpenStation" window, `--smoke` exits 0 with its marker, and the FULL workspace test suite + clippy pass on the msvc target with **no exclusions**. The GNU wgpu pre-main crash is thereby confirmed toolchain-specific. Local builds now use the msvc target throughout; the gnu toolchain remains only as the rustup host.

---

## M1 verification log — 2026-12-03 (Technical reference manual RAPID 3HAC16581-1 rev J)

Source: user-supplied official manual (library.e.abb.com, "RAPID Instructions, Functions and Data types", RobotWare 5.13 era, rev J). Verified this session, with section/page cites:

- **Strings (A5 → VERIFIED, lexer corrected):** §3.57 `string`, p. 1195: max 80 chars; `""` embeds a quote; **`\\` embeds a backslash** (the original A5 wrongly allowed lone backslashes — fixed in `lexer.rs`, new error `BadStringEscape`, corpus files 11/93 added). Charset ISO 8859-1 + control characters. New **A6 (open):** `\xx` two-hex-digit raw-byte escape, implied by p. 473's pointer "Use of non printable characters (binary data) in string literals → RAPID kernel, section String literals"; exact grammar needs the kernel manual.
- **num literals (A4 → partially verified):** §3.34 `num`, p. 1146: integer (`-5`), decimal (`3.45`), exponent (`2E3`, `2.5E-2`); exact-integer range ±8388608. Leading/trailing-dot forms (`.5`, `2.`) remain open (kernel grammar needed).
- **Instruction signatures (corpus-relevant, all verbatim):** `MoveJ [\Conc] ToPoint [\ID] Speed [\V] | [\T] Zone [\Z] [\Inpos] Tool [\WObj]` · `MoveL … Tool [\WObj] [\Corr]` · `MoveC [\Conc] CirPoint ToPoint …` · `MoveAbsJ [\Conc] ToJointPos [\ID] [\NoEOffs] …` · `WaitDI Signal Value [\MaxTime] [\TimeFlag]` · `WaitTime [\InPos] Time` · `SetDO [\SDelay]|[\Sync] Signal Value` · `CONNECT Interrupt WITH Trap routine` · `ISignalDI [\Single]|[\SingleSafe] Signal TriggValue Interrupt` · `ISignalAI …` · `ITimer [\Single]|[\SingleSafe] Time Interrupt` · `AccSet Acc Ramp` · error constants `ERR_DIVZERO`, `ERR_WAIT_MAXTIME` (used exactly as in the manual's own examples).
- **Finding — `\TLoad`:** absent from every Move* signature in rev J; it is a later-RobotWare (6.x) addition. The M1 milestone lists it as required surface, so it stays in scope **marked ASSUMPTION** until a RW6 manual excerpt verifies its exact form; corpus file 04 keeps one `\TLoad` usage for that day.
- **A1/A2/A3 (reserved words, identifier rules, comment syntax): still open** — this manual volume covers instructions/functions/data types, not lexical elements; those live in the RAPID *kernel* / *overview* manuals (3HAC050946 / 3HAC050947). An excerpt of either settles them.

---

## M1 parser session — chumsky pin, statement-grammar verifications, assumptions A7/A8 — 2026-12-03

**Dependency pin (extends ADR-003):** `chumsky = 0.14.2`, `default-features = false, features = ["std", "pratt"]`. The default `stacker` feature spills parser recursion onto heap-allocated segmented stacks but compiles C via `cl.exe`, which the no-admin toolchain lacks (ADR-005). Replacement guard, implemented in `rapid-core::parser`: (1) a token pre-scan rejects nesting deeper than 512 levels (delimiters, block statements, prefix-operator runs) with a diagnostic; (2) the parse runs on a dedicated thread with a 64 MiB stack; a panicking parse (would be a bug) is caught at `join` and becomes a diagnostic, keeping `parse_module` total.

**Statement grammar — VERIFIED (3HAC16581-1 rev J, extraction page markers):**

- Compact IF: `IF <conditional expression> ( <instruction> | <SMT>) ';'` — p. 60.
- Block IF: `IF <conditional expression> THEN <instruction list> {ELSEIF <conditional expression> THEN <instruction list> | <EIT>} [ELSE <instruction list>] ENDIF` — p. 132.
- FOR: `FOR <loop variable> FROM <expression> TO <expression> [STEP <expression>] DO <instruction list> ENDFOR` — p. 111.
- WHILE: `WHILE <conditional expression> DO <instruction list> ENDWHILE` — p. 707.
- TEST: `TEST Test data {CASE Test value {, Test value} : ...} [DEFAULT: ...] ENDTEST` — p. 551.
- RETURN: `RETURN [ <expression> ]';'` — p. 368 · RAISE: `RAISE [<error number>] ';'` — p. 338.
- CONNECT: `CONNECT <connect target> WITH <trap>';'` — p. 66.
- Module attribute list (by example): `MODULE proc_module (SYSMODULE, NOSTEPIN)` — p. 330; also `MODULE MySysModule (SYSMODULE, NOSTEPIN, VIEWONLY)` elsewhere in the volume. The attribute-list EBNF itself is kernel-manual territory.

**New assumptions (implemented, marked in `parser.rs`, awaiting kernel manual 3HAC050946):**

- **A7 — operator priority (OPEN):** rows (1) `* / DIV MOD` (2) `+ -` binary and unary (3) `< > <> <= >= =` (4) `AND` (5) `XOR OR NOT`; within a row, left to right. Encoded once — the pratt table in `parser.rs` — with gapped binding strengths so each unary operator binds strictly between its neighbouring rows and no result depends on the library's tie-breaking: `NOT a AND b` = `NOT (a AND b)`, `NOT a OR b` = `(NOT a) OR b`, `-a * b` = `-(a * b)`, `-a + b` = `(-a) + b` (each pinned by a unit test). This is the standard RAPID kernel priority table as recalled; rev J's instruction volume does not print it. The kernel manual's "Expressions" chapter confirms or corrects it in one place.
- **A8 — declaration/parameter grammar (OPEN):** `[LOCAL] [TASK] VAR|PERS|CONST <type> <name> [{dim{,dim}}] [:= <expr>];` · routine bodies are local data declarations first, then statements, then sections in the order `BACKWARD`, `ERROR`, `UNDO` · parameters `[VAR|PERS|INOUT] <type> <name> [{*{,*}}]`; optional parameters `\p [| p …]` share one backslash; the comma before a `\` argument or parameter is optional (corpus files 04/06 use both forms, mirroring the manual's own instruction examples) · `ERROR` may take a parenthesised error-number list · a `.mod` file holds exactly one `MODULE … ENDMODULE`. All standard RAPID practice; the kernel manual settles each point.

Corpus: 15 → 21 files. New valid: 12 (records + module attributes), 13 (BACKWARD/UNDO sections), 14 (nested control flow), 15 (compact-IF variants). New invalid: 94 (missing ENDIF), 95 (broken declaration) — the first *parse*-level invalid files; `corpus_lex.rs` now names the four lex-invalid files explicitly and `corpus_parse.rs` asserts every invalid file yields a diagnostic.

**A9 — semantic-checker scope rules (OPEN, implemented in `rapid-core::check`):** single-module checking only, so (1) a name the module does not declare is **never** an error — I/O signals come from system configuration, data/routines from other modules and the instruction set from the system pool, and a single-file checker calling them undeclared would lie; (2) data, record types and routines share one namespace per scope (duplicates flagged within a scope); (3) a routine's parameters and locals share the routine scope and may shadow module-level names silently; (4) labels are routine-wide (any nesting depth, all sections) and GOTO existence is checked but not block-entry legality; (5) a FOR loop variable is an implicit routine-scoped `num` inside its body; (6) routine-kind misuse (PROC in an expression, FUNC as a statement, TRAP called at all), positional arity (= required parameters), switch names (∈ optional parameters) and writability of VAR/PERS/INOUT arguments are checked for same-module callees only. Each point is standard RAPID practice pending the kernel manual's scope chapter; whole-program checking (multi-module) is future work tied to program loading.

**Formatter design (v1, `rapid-core::format`):** token-stream-driven, not AST-driven — the formatter re-spaces and re-indents the lossless token stream and never adds, drops or reorders a non-trivia token, so comments and blank lines survive verbatim, invalid code still formats (total), and `parse(format(s)) == parse(s)` up to spans by construction (verified structurally over the whole corpus plus hand-reviewed golden snapshots of files 05/06; structural tests alone cannot see layout bugs — a joined `ENDIF y := 2;` line reparses identically — which is what the goldens are for). Fixed style: 4-space indent, one statement per line, UPPERCASE reserved words, spaced binary operators and statement `:=`, tight `\Switch:=value`, blank-line runs collapse to one, no line wrapping. Known v1 edges, all parse-preserving: a parenthesised ERROR-number list lands on its own line; `\V:= -3` gets a space before the sign; `-(x)` prints as `- (x)`. Merge guards keep re-lexing stable (`1 . 5` never becomes the single token `1.5`). Idempotence is tested over the corpus and property-tested over token soup; raw arbitrary input is only guaranteed panic-free (an unterminated string legally swallows the rest of its line on the first pass).

**Benchmark dependency pin (extends ADR-003):** `criterion = 0.7.0`, `default-features = false, features = ["cargo_bench_support"]`. Not 0.8: criterion 0.8 gained a hard dependency on `alloca`, which compiles C via `cl.exe` — the third such casualty on this toolchain (after chumsky's `stacker` and `ring` under `cargo install xwin`, see ADR-005). 0.7 builds pure-Rust with these features. First result, local machine, release profile, msvc target: **5,023-line generated module parses in ≈ 21 ms** (criterion `[20.3 ms, 21.1 ms, 22.7 ms]`, 20 samples) — comfortably inside the 100 ms M1 budget; the acceptance checkbox still waits for CI hardware.

---

## ADR-006: `program-ir` v1 — flat, language-neutral instruction set; RAPID lowering lives in `rapid-core` — 2026-12-03

Status: accepted

Context: M1 is the "frontend to `program-ir`" milestone; the IR node set was contractually deferred to it ("driven by what the RAPID frontend actually needs"). Consumers: the M4 interpreter, M5 path visualization, analysis tools. `architecture.md` names the concepts that must be brand-neutral and first-class: motion instruction, target, tool frame, signal wait, routine call. ADR-004 supplies the review question: *could a URScript frontend target this node without touching the interpreter?*

Decision — the v1 node set and lowering contract:

1. **Shape: per-routine flat instruction arrays** (`pc` = index; `Jump` / `JumpIfNot` + fallthrough; expressions stay trees). Why flat and not a statement tree: RAPID `GOTO` becomes a plain jump; `RETRY` = "re-run the failing pc" and `TRYNEXT` = "failing pc + 1" fall out of a pc machine; single-instruction stepping and motion-blend lookahead (M3/M4) want a linear stream. The manual-verified GOTO limitation (p. 117–118: a label inside IF/TEST/FOR/WHILE is reachable only from inside the same branch/loop) guarantees conforming programs never jump past the hidden-slot initialization a structured header emits.
2. **Structured lowering, manual-verified semantics:** IF/ELSEIF/ELSE, compact IF and WHILE lower to conditional branches. FOR (p. 108–109, "FOR - Repeats a given number of times"): start/end/step evaluated **once** into hidden slots; absent STEP defaults to 1, or −1 when start > end; continue test is *inclusive between start and end* (either order), exactly as the execution steps state; the counter is a named, routine-scoped slot (shadows outer names, A9) that conforming code only reads. TEST (p. 549–550): subject stored once in a hidden slot, each CASE is an equality-OR chain, first match wins, DEFAULT as else. Labels dissolve into pcs (a trailing label jumps to `body.len()`, the legal "end" pc).
3. **Neutral first-class instructions** (the architecture-mandated set): `Motion { kind: Joint|Linear|Circular|JointAbsolute, via, target, speed, zone, tool, workobject, extras }`; `SetSignal` (Set→1, Reset→0), `InvertSignal`, `WaitSignal` (WaitDI/WaitDO), `WaitTime`; `Return`, `RaiseError`, `RetryFailed`, `SkipFailed` (TRYNEXT), `ExitProgram` (EXIT); `BindInterrupt` (CONNECT); `Assign`; `CallProcedure`. The RAPID mapping hardcodes only the verified signatures (this file, "Instruction signatures"): positional `[via] target speed zone tool`, `\WObj` → workobject; **every other switch (`\Conc`, `\ID`, `\V`, `\T`, `\Z`, `\Inpos`, `\NoEOffs`, `\Corr`, `\TLoad`, `\MaxTime`, `\TimeFlag`, `\InPos`) passes through as named extras, order preserved** — nothing is dropped. A recognized instruction with the wrong positional shape is a lowering **error** (the signature is verified; silence would be a misparse). Everything else — ConfJ, AccSet, TPWrite, SetDO, user procedures — lowers to `CallProcedure`, resolved same-module or kept symbolic.
4. **Names:** every declaration carries `identity` (frontend-normalized — RAPID lowercases, implementing its case-insensitivity) plus `display` (original spelling). IR consumers match identity strings exactly; no language's case rule leaks into the M4 linker.
5. **References:** params/locals/module data resolve to indices at lowering; names the module does not declare stay `External(name)` — signals, system procs, cross-module data (mirrors A9). Linking modules into a task image, and honest "not supported" execution errors for unknown externals, are M4.
6. **Types:** atomic `Num`/`Bool`/`Str` first-class; `switch` → `Flag` (neutral presence-only parameter type); every other type `Named(identity)`, resolved at link; RECORDs lower to component lists. Array indexing in IR is **1-based** (RAPID/KRL/TP native; a 0-based frontend adjusts). IN params lower by-value, VAR/PERS/INOUT by-reference; optional-parameter alternatives (`\a | b`) keep a shared group id.
7. **Spans:** `program-ir` owns `Span { start, end }` (byte offsets into the originating source); every instruction, expression and declaration carries one — execution highlighting and runtime errors depend on it. Dependency direction stays `rapid-core` → `program-ir`.
8. **No serde yet:** programs persist as source and re-lower on load; IR serialization waits for a real consumer (new-dependency rule).
9. **Shipping with the types:** a structural `validate()` (jump targets ≤ body length, every index in range, walked through all expressions) and a deterministic text dump for golden tests and debugging.
10. **Lowering contract (`rapid-core::lower`):** total, never panics; input must be a recovered-error-free parse (any `Error` AST node → diagnostic, no IR), and lowering re-checks only what it cannot proceed without (label existence, assignable targets, recognized-instruction shapes) — run the checker first for the rest.

ADR-004 review: the instruction set passes — a URScript frontend emits the same `Motion`/`SetSignal`/`WaitSignal`/`CallProcedure` nodes and the interpreter dispatches on node kind, never on RAPID names. Known debt, deliberately deferred until a second frontend exists: the *values* flowing through `target`/`speed`/`zone` are frontend-defined record types (robtarget, speeddata, …), so brand neutrality today is at the instruction level, not the value level; a canonical pose/speed value vocabulary is a future ADR.

New assumptions (marked in code, awaiting kernel manual 3HAC050946): **A10** — TEST evaluates its subject exactly once (p. 549 presents one "test data" compared against successive values; evaluation count is not stated). **A11** — IN parameters are by-value copies (routine-local writes legal, caller unaffected). **A12** — a GOTO and its label must lie in the same routine *section* (body/BACKWARD/ERROR/UNDO are separate pc spaces; cross-section GOTO is a lowering error). Also noted: routine-level PERS declarations are tolerated by the IR (RAPID-level legality is a kernel-manual question, A8 family). Signal instructions verified this session, verbatim: `Set Signal` · `Reset Signal` · `InvertDO Signal` · `WaitDO Signal Value [\MaxTime] [\TimeFlag]`.

---

## M1 corpus session — corpus 21 → 63; new signature verifications — 2026-12-03

**Verified this session (3HAC16581-1 rev J, verbatim from the extraction):** instructions `WaitUntil [\InPos] Cond [\MaxTime] [\TimeFlag] [\PollRate]` · `ConfJ [\On]|[\Off]` · `ConfL [\On]|[\Off]` · `SingArea [\Wrist]|[\Off]` · `Stop [\NoRegain]|[\AllMoveTasks]` · `StopMove [\Quick] [\AllMotionTasks]` · `StartMove [\AllMotionTasks]` · `TPWrite String [\Num]|[\Bool]|[\Pos]|[\Orient]|[\Dnum]` · `IDelete Interrupt` — functions `Abs (Value)` · `Round (Val [\Dec])` · `Trunc (Val [\Dec])` · `Sin (Angle)` (degrees) · `Cos (Angle)` · `ATan (Value)` · `Offs (Point XOffset YOffset ZOffset)` · `RelTool (Point Dx Dy Dz [\Rx] [\Ry] [\Rz])` · `EulerZYX ([\X]|[\Y]|[\Z] Rotation)` (switch before the positional) · `StrLen (Str)` · `StrPart (Str ChPos Len)` · `NumToStr (Val Dec [\Exp])`.

**Corpus 21 → 63** (39 valid, 24 invalid; the M1 ≥60 floor is now asserted by `corpus_parse.rs`). New valid files 16–39 exercise WaitUntil, signal/interrupt-typed declarations, realistic palletizing/pick-place/welding cells, optional-parameter groups with `|` alternatives and INOUT/VAR modes, conformant-array parameters, nested records, ERROR filters, BACKWARD/UNDO with motion, GOTO state machines (manual-legal jumps only), TEST on strings, deep nesting, verified numeric literal forms, lowercase keywords, comment attachment, LOCAL shadowing, SYSMODULE attribute combos, and minimal declaration shapes. New invalid files are **one per pipeline stage**: 96–99 parse-level (missing ENDPROC, ELSEIF without THEN, FOR without TO, CASE without colon), 70–79 checker-level (duplicates, CONST assignment, unknown GOTO label, CONNECT to a PROC, arity, unknown switch, non-lvalue VAR argument, CONST division by zero, CONST cycle, initializer type mismatch), 80–83 lowering-level (MoveJ wrong shape, cross-section GOTO (A12), projection on a computed value, late-binding `%name%` call — unsupported, diagnosed, never misparsed). `corpus_parse.rs`'s invalid test now runs the full pipeline (parse → check → lower) and requires at least one diagnostic from some stage.

**Finding — alias data types (RESOLVED same session):** checker v1 flagged `VAR errnum x := 0` ("declared errnum, initializer is a num") because it did not know RAPID's alias types. Fixed: `check.rs` now carries `ALIAS_TYPES`, the complete 29-entry table extracted verbatim from rev J's Characteristics blocks ("\<name\> is an alias data type for \<base\>") — 28 aliases of `num` (aiotrigg, btnres, busstate, buttondata, byte, dionum, errdomain, errnum, errtype, event_type, exec_level, handler_type, icondata, identno, intnum, iounit_state, loadidnum, opcalc, opnum, paridnum, paridvalidnum, socketstatus, stoppoint, symnum, testsignal, tpnum, tunetype, uishownum) and `errstr` → `string`. Alias resolution applies to declaration-initializer, assignment and condition type checks; mismatches across different base types still error. The manual's own `CONST dionum close := 1;` example is a unit test and corpus file 17 uses both forms.

---

## Gate waiver: M2 starts with two M1 acceptance boxes open — 2026-12-03

Status: accepted (the user approved starting M2 without a GitHub remote and CI).

M1 is complete locally (corpus 63 ≥ 60, round-trip green, 5k-line parse ≈ 21 ms locally). Two acceptance boxes stay **open, not waived away**: the parse benchmark on CI hardware and the 60 s fuzz run — both need the deferred GitHub remote. They close the session a remote exists; until then M1's roadmap status reads "done locally, 2 CI boxes open".

---

## ADR-007: M2 foundations — `viewport` crate; glam, gltf, stl_io, tobj — 2026-12-03

Status: accepted (user approved both on 2026-12-03)

Context: M2 needs 3D math, mesh import (glTF primary, STL, OBJ) and camera/picking/snapping logic whose exact results the M2 E2E asserts ("create three targets … assert their exact poses"). The crate map had no home for view and interaction math.

Decision:
- **New crate `viewport`** (UI-agnostic, no rendering deps): camera (arcball orbit/pan/zoom, fit-to-bounds, view-cube presets, near/far clipping), screen→world rays, ray–mesh picking, and snap modes (vertex / edge midpoint / face origin / free point). Dependency direction: `openstation-app` → `viewport` → `station-model`. Mesh data and import live in `station-model` (meshes are station data).
- **Dependencies** (one line each, per conventions):
  - `glam` — the de-facto Rust 3D math library (Vec3/Quat/Mat4, f32+f64); pure Rust, no unsafe in our code; used by station-model and viewport.
  - `gltf` — glTF 2.0 reader (the primary import format per M2 scope); pure Rust.
  - `stl_io` — STL (ASCII + binary) reader; tiny, pure Rust.
  - `tobj` — Wavefront OBJ reader; tiny, pure Rust.
  - Already in the build via eframe (no new top-level cost): `wgpu`, `bytemuck`, `serde`.

Consequences: geometry logic is testable without a GPU or window; the app crate stays a thin renderer + panels layer.

---

## M1 verification log — RAPID kernel 3HAC098388-001 rev C (RobotWare 8.3) — 2026-12-03

Source: *Technical reference manual — RAPID kernel*, 3HAC098388-001 rev C (RobotWare 8.3), the official ABB PDF the user linked (library.e.abb.com). It is the kernel manual the entries above waited for under its older number 3HAC050946. It covers lexical elements, data types, expressions, statements, routine declarations, error recovery, interrupts and task modules. It does **not** list instruction signatures; those stay with 3HAC16581-1 rev J (entries above). Every point below was checked against the extracted text. Code comments carry the cite as `VERIFIED (§x.y)`.

**Assumption verdicts**

| # | Verdict | Cite | Change |
|---|---|---|---|
| A1 reserved words | **CORRECTED.** The manual lists 59 words. `BREAK` and `CONTINUE` were missing. `TASK` is *not* reserved. | §2.4 p. 24 | `lexer::Kw` is now the manual's list. `TASK` is parsed contextually (§2.18). BREAK/CONTINUE statements added (§4.8, §4.9). |
| A2 identifiers | **VERIFIED, extended.** Letters include the ISO 8859-1 letters except × and ÷. Names are case-insensitive, at most 32 characters. | §2.1 p. 21, §2.3 p. 23 | Latin-1 letters now lex as name characters. The parser now reports names over 32 characters; before, the limit was documented but never checked. |
| A3 comments | **VERIFIED.** `!` runs to the end of the line; there are no block comments. | §2.10 p. 30 | None. Placement rules are listed under gaps. |
| A4 numbers | **VERIFIED, and CORRECTED.** `.5` and `2.` are legal. **Prefixed integers exist** (`0x`, `0o`, `0b`, `0d`). A number may not run into a following name. | §2.5 p. 25, §2.2 p. 22 | The lexer handles every §2.5 form. New lexical errors: a prefix with no digits of its base, an out-of-range value, and a number running into a name. |
| A5 strings | **RE-VERIFIED.** | §2.7 p. 27 | None. |
| A6 `\xx` | **VERIFIED.** `<character code> ::= '\' <hex digit> <hex digit>` | §2.7 p. 27 | ASSUMPTION marker removed. |
| A7 operator priority | **VERIFIED.** `* / DIV MOD` binds tightest, then `+ -`, then the relational operators, then `AND`, then `XOR OR NOT`; equal priority runs left to right. | §3.1 p. 51–52 | One documented superset stays: a prefix operator after a binary one (`a AND NOT b`). The EBNF does not derive it, but ABB's own examples use it. |
| A8 declaration and parameter grammar | **VERIFIED, with corrections.** `TASK` combines only with VAR or PERS, never with LOCAL. LOCAL, TASK and PERS may appear only at module level. A module body runs type definitions → data → routines. Attributes appear in table order (SYSMODULE, NOVIEW, NOSTEPIN, VIEWONLY, READONLY), with the stated exclusions. A routine body runs data → statements → BACKWARD → ERROR → UNDO. | §2.18, §2.22–§2.24, §5.2, §5.4–§5.6, §7.2, §9.2 | Parser grammar and checker rules (see the list below). |
| A9 checker scope policy | **Mostly VERIFIED.** Point 4 is tightened: "A goto statement may not transfer control into a statement list" is now **enforced**. A label must sit in the GOTO's own statement list or one enclosing it. | §2.20, §4.4, §4.7, §5.3 | Checker. |
| A10 TEST evaluates its subject once | **Still an ASSUMPTION.** §4.20 states that the first matching value wins and when DEFAULT runs, but not how often the subject is evaluated. | §4.20 | The marker stays in `lower.rs`. |
| A11 IN parameters are by value | **VERIFIED.** "An in parameter is initialized with the value of the argument" and may be assigned like an ordinary routine variable. | §5.2 p. 90, §2.21 | Marker changed to VERIFIED. |
| A12 GOTO stays in its section | **VERIFIED**, as a corollary of §4.7: BACKWARD, ERROR and UNDO are separate statement lists, and neither encloses the other. | §4.7, §5.4 | Marker changed to VERIFIED. |
| `\TLoad` | **Still open.** Signatures are not in the kernel manual. Settling it needs the RW 6+ *Instructions, Functions and Data types* volume. (**Resolved 2026-12-04:** VERIFIED in 3HAC050917-001 rev AC, MoveL syntax p. 466; see "Reference log — RAPID Instructions RW 6" below.) | n/a | Corpus 04 keeps its one marked usage. |

**Checker rules added from the manual** (cited per rule in the `rapid-core::check` module doc):
- **Module:** attribute order and exclusions (§9.2); definition order (§9.2); a global object named like its module (§9.2); empty records (§2.14); an alias defined upon an alias (§2.15).
- **Data:**
  - LOCAL, TASK and PERS only at module level (§2.18, §2.23).
  - LOCAL and TASK persistents initialized (§2.23).
  - A persistent's initializer is a literal expression (§3.3).
  - A VAR or CONST initializer, and every array dimension, is a constant expression: no variables, persistents or function calls (§3.2).
  - Array degree 1–3, with dimensions that are integers > 0 (§2.22–§2.24).
- **Routines:**
  - Switch parameters are optional, take no mode and are scalar (§5.2).
  - BACKWARD appears only in procedures (§5.4–§5.6).
  - A function contains a RETURN (§5.5).
- **Statements:**
  - BREAK and CONTINUE only inside WHILE or FOR (§4.8, §4.9).
  - RETRY and TRYNEXT only in an ERROR handler (§4.13, §4.14).
  - RAISE numbers 1..90 (§4.11).
  - GOTO block entry (§4.7).
  - The FOR loop variable is read-only (§4.18).
  - A CONNECT target is a num-typed module variable or a VAR / INOUT parameter (§4.15).
- **Calls:**
  - A conditional argument `\p ? q` must name an optional parameter of the calling routine (§3.11).
  - For same-module callees: the names of named required arguments, and parameter order (§3.11, §4.6).
  - The access-mode table (§5.2 p. 91), read this way: a blank cell is illegal, and the table has no row for a *persistent* argument, so persistent arguments are not checked.
- **Types** compare by §2.17 ("equal types": alias names replaced by their definitions; an alias chain is followed even when the alias itself was rejected, so one bad ALIAS yields one diagnostic, not one per use).
  - A numeric literal serves num and dnum alike: the §2.13 example assigns `value := 2E+43;` to a `VAR dnum`.
  - num and dnum *values* are unequal types.
  - Only types the checker knows are compared: the atomic types, pos / orient / pose (§2.14) and this module's records. Installed types such as robtarget may come from elsewhere (A9), so they are not compared.
  - §4.18 says FOR bounds "must all have num (numeric) type". Whether dnum qualifies is ambiguous, so dnum bounds are not reported.

**Known gaps and manual inconsistencies** (accepted for now, none silent: each case either parses as RW 8.3 allows, or fails with a diagnostic):
1. **Placeholders** (§2.9: `<SMT>`, `<EXP>`, `<DDN>`, …; programs containing them load, and fail only when a placeholder is executed). Not supported. They fail with a generic parse error, not yet a dedicated "not supported" diagnostic.
2. **Comment placement** (§2.10): the manual names the lists a comment may stand in. The lexer treats comments as trivia anywhere, which is a superset (for example, a comment inside a multi-line expression is accepted).
3. **Comments inside RECORD definitions:** rev C's revision table says "Removed limitation about comments in records" (RW 8.3). Earlier RobotWare limited them, in a way no manual on file describes. The toolchain follows RW 8.3 and accepts them.
4. **Delimiters:** the §2.8 list omits `|` and `%`, yet §5.2 (optional-parameter alternatives) and §4.6 (late binding) use them. Both are lexed. Late-binding calls still fail to parse with a generic `found '%'` message (corpus 83).
5. **CASE values:** §4.20 says `<test value> ::= <expression>`, but the chapter-10 grammar summary says `<constant expression>`. We follow §4.20 and enforce no constness.
6. Not enforced yet:
   - a persistent declaration must "stand alone on its line" (§2.23);
   - the 80-byte string limit (§2.13; rev J said 80 *characters*, and with RW 8.3's UTF-8 the two differ);
   - switch parameters used other than through `Present` or as call arguments (§5.2);
   - `errno` / `intno` as read-only arguments (§5.2 footnote i);
   - non-switch optional arguments given without a value;
   - parameters inside constant expressions (§3.2 names only variables, persistents and calls).
7. **Diagnostic wording:** corpus 95 (a broken declaration) still gets chumsky's generic "found ':='" message.

**Semantics recorded for M4 (the interpreter must honour them):**
- **Evaluation order:**
  - The left operand of a binary operator is evaluated before the right one (§3.1).
  - **AND / OR short-circuit:** "the right operand of the expression will not be evaluated if the result of the operation can be determined after the evaluation of the left operand" (§3.1 p. 52).
  - Function arguments are evaluated left to right (§3.11).
- **Variable storage:**
  - Routine variables and IN parameters are allocated per call; recursion gives each instance its own copy (§2.21).
  - Variables without an initializer start at 0, 0, FALSE or "" (§2.22).
  - Updating a persistent also rewrites its declaration's initializer (§2.23).
- **Statement execution:**
  - FOR's from / to / step are evaluated once (§4.18). The WHILE condition is tested before each iteration (§4.19).
  - CONTINUE in a FOR still steps the counter: in §4.9's own example the loop runs for i = 4 and 5 after CONTINUE.
  - A CONNECT for the same target and the same trap may execute only once per session (§4.15).

**Parser recovery for missing tokens (this session).** A required keyword or separator (THEN after ELSEIF; DO; TO; the CASE/DEFAULT `:`; ENDIF, ENDWHILE, ENDFOR, ENDTEST; ENDPROC, ENDFUNC, ENDTRAP) is optional on a recovery path that names it: "missing ENDIF — an IF … THEN block ends with ENDIF (kernel §4.16) — found 'ENDPROC'".
- A closing word counts as missing only when the token found instead ends the routine, or closes or continues a *different* block, so nested omissions are reported at the right block.
- A stray terminator falls back to the old generic recovery instead of being explained as a missing one.
- Every inserted token leaves a `Stmt::Error` / `Expr::Error` marker, so a recovered parse is still refused by lowering. A recovered tree can never execute as a guessed program.

**Invalid corpus now names its reasons.** Every invalid-corpus file carries `! expect: <text>` lines, and `corpus_parse.rs` requires each text to appear in a diagnostic of the *first* stage that rejects the file (parse → check → lower). A file can no longer pass by failing for an unrelated reason. Adding them exposed real defects, all fixed this session:
- a cascade of diagnostics for a rejected alias;
- false type errors on dnum literals and on types declared in other modules;
- parser diagnostics placed at the wrong token in 94, 97, 98 and 99 (present since the parser first shipped).

**Corpus 63 → 89** (46 valid, 43 invalid). New valid files 40–46: BREAK/CONTINUE, every numeric literal form, Latin-1 names, alias types, named and conditional arguments, TASK/LOCAL data, dnum literals. New invalid files: 57–59 (lexical: 33-character name, bad radix digits, number running into a name) and 60–69, 84–89 (checker rules above). Each quotes or cites the § it tests.

**Corpus signature audit (same session).** Every instruction and function that a valid corpus file calls without declaring it was matched against the manuals on file.
- **One unverified call, now replaced:** `SpeedLimAxis 1, 90;` in corpus 04, written in the first session. Rev J does not contain `SpeedLimAxis` at all, so it is replaced by the manual's own example `VelSet 50, 800;` (`VelSet Override Max`, rev J p. 662).
- **Newly verified signatures:** `Incr Name | Dname` (rev J p. 131), `ISleep Interrupt` (p. 198), `IWatch Interrupt` (p. 205), `VectMagn (Vector)` (p. 1080), and `Present` (kernel §5.2).
- The one `\TLoad` usage in corpus 04 now carries an `! ASSUMPTION:` comment pointing here.

---

## ADR-008: `program-ir` v1.1 — conditional arguments, alias types, evaluation contract — 2026-12-03

Status: accepted (extends ADR-006 within M1 scope; no new crate, no new dependency; superseding nothing)

Context: verifying the kernel manual surfaced three things the v1 IR could not represent or did not state:
- §3.11 conditional arguments `\Name ? param`, which propagate an optional parameter's presence through call chains;
- §2.15 alias type definitions, which the M4 linker needs in order to resolve `TypeRef::Named` across modules;
- §3.1's evaluation-order guarantees.

Decision:
1. `ArgIr::Conditional { name, param, span }`. `param` indexes the *calling* routine's parameters and must be an optional one; the validator checks this. The argument is passed when that parameter is present and omitted otherwise. Used by both procedure calls and named extras.
2. `ModuleIr.aliases: Vec<AliasIr { name, local, target, span }>`. `target` is never itself an alias (§2.15).
3. **Evaluation contract** (doc comments on `BinOpIr`): the left operand is evaluated first. `And` and `Or` short-circuit. `Xor` evaluates both operands.
4. **Lowering rules:**
   - BREAK jumps to the loop's end (§4.8). CONTINUE jumps to the WHILE condition, or to the FOR counter update (§4.9's own example).
   - Named required arguments (`Signal := do1`) lower positionally, after the name is checked against the verified signature (§3.11, §4.6).
   - A conditional `\WObj ? w` on a motion instruction is **refused** with a diagnostic. The motion node's work object is unconditional, and a silent drop would change which frame the robot moves in.

Consequences: ADR-004 review passes. Presence propagation and short-circuit evaluation are language-neutral (URScript, KRL and TP have analogues or need none). The conditional `\WObj` refusal is a known hole until the motion node grows an optional work object. It is cheap to add when a real program needs it.

---

## Reference log — System parameters 3HAC050948-001 rev AD (RobotWare 6.16.03) — 2026-12-03

Source: *Technical reference manual — System parameters*, 3HAC050948-001 rev AD (RobotWare 6.16.03, the IRC5 generation), the official ABB PDF the user linked. It documents controller configuration (the `.cfg` files), not RAPID. For data types it refers the reader to *RAPID Instructions, Functions and Data types* (3HAC050917-001) throughout. The default text extraction drops some tables, so this log is based on a layout-mode extraction of all 940 pages. Verified facts we can use:

- **ABB publishes one manual set per RobotWare line.**
  - This manual's reference table (p. 23–24) names the RW 6 set:
    - 3HAC050917-001 *RAPID Instructions, Functions and Data types*;
    - 3HAC050946-001 *RAPID kernel*;
    - 3HAC050947-001 *RAPID Overview*;
    - IRC5 operating manuals.
  - The kernel manual on file (3HAC098388-001, RW 8.3) names a different set (p. 9):
    - 3HAC098387-001 *RAPID Instructions, Functions and Data types*;
    - 3HAC098389-001 *RAPID Overview*;
    - 3HAC098390-001 *System parameters*;
    - "Operating manual - OmniCore".

    Its overview still says "This manual describes RobotWare 7."
  - Rev J (3HAC16581-1) is RW 5.13 and refers to IRC5 manuals. Its own reference table (rev J p. 13) names the RW 5 siblings: 3HAC16585-1 *RAPID kernel* and 3HAC16580-1 *RAPID overview*.
- **Versions differ within a line, release by release.**
  - The revision table (p. 24–30) lists the parameters added, renamed or removed in each release from RW 6.0 to 6.16.03. For example, RapidLogging and StepOutNoStepin arrived in 6.06, QueueBackup in 6.11, and "Use spline parameters" was removed in 6.03.
  - Rev J shows the same for RAPID: "For RobotWare 5.08 and earlier versions it is not possible to use the instruction IOBusState with optional argument \Phys or \Logic" (rev J p. 157).
- **Availability also depends on installed options.** Task *Type* "can only be used if you have the option Multitasking" (p. 198), and *Use Mechanical Unit Group* needs MultiMove (p. 202). In rev J, CirPathMode's `\Wrist45` / `\Wrist46` / `\Wrist56` switches each "requires option Wrist Move" (rev J p. 41).
- **Configuration and backups are tied to the RobotWare version** (p. 35): "Configuration files and backups shall not be loaded into systems running an older RobotWare version than the one they were created in. Configuration files and backups are not guaranteed to be compatible between major releases of RobotWare and may need to be migrated after a RobotWare upgrade."
  - The six configuration files are SIO.cfg (Communication), SYS.cfg (Controller: "Safety and RAPID specific functions"), EIO.cfg (I/O), MMC.cfg (Man-machine communication), MOC.cfg (Motion) and PROC.cfg (Process).
  - Parameters left at their default are not written to the file (p. 35).
  - Relevant to M7.
- **I/O signals.** Each signal is one of Digital Input, Digital Output, Analog Input, Analog Output, Group Input or Group Output (p. 322).
  - The signal's name is what RAPID uses when "Accessing the I/O signal (that is reading or writing its value)". It has at most 32 characters, follows the RAPID rules, and "Names differing only in upper and lower case are considered to be equal" (p. 321).
  - This confirms A9's premise: signal names are declared in EIO.cfg, not in any RAPID module.
  - The mapping to the RAPID types signaldi … signalgo is in the instructions manual, not here.
  - Relevant to M4.
- **Tasks** (relevant to M4):
  - A task name has at most 30 characters and may not start with a digit (p. 196).
  - *Type* is NORMAL, STATIC or SEMISTATIC (default SEMISTATIC), and "A task that controls a mechanical unit must be of the type NORMAL" (p. 198).
  - *Main Entry* names the start routine: at most 32 characters, default `main` (p. 200).
  - *Check Unresolved References* (p. 199, default 1): "This parameter should be set to 0 if the system is to accept unresolved references in the program while linking a module, or otherwise set to 1. If set to 1, a runtime error will occur on execution of an unresolved reference." The M4 linker must honour this per-task setting. The M1 single-module tolerance (A9) is unaffected.
- **Module loading** (relevant to M4 and to kernel §2.18's note on task-global data):
  - A module can be *loaded* (visible) or *installed* (hidden) (p. 127).
  - An installed *shared* module "is reachable from all the tasks … All data in the module is then shared (that is the same) for all tasks" (p. 128).
- **RETRY limit** (relevant to M4): *NoOfRetry* (0–1000) "specifies the number of times the routine with a recoverable error is called before the error is reported as fatal and execution is stopped" (p. 156).
- **SpeedLimAxis exists in RW 6.** The manual names "RAPID instructions SpeedLimAxis and SpeedLimCheckPoint" (p. 362). Their signatures are still not on file, so the corpus-04 replacement logged above stands.

Not in this manual: definitions of RAPID data types (robtarget, tooldata, speeddata, …), instruction signatures, or language rules. Those need 3HAC050917-001 (RW 6) or 3HAC098387-001 (RW 7/8).

---

## ADR-009: user-selectable target RobotWare (controller software profiles) — 2026-12-03

Status: **accepted — approved by the user 2026-12-04** (yes for the first demo, on the condition that support for newer versions is added as well). The first verified profile is IRC5 + RobotWare 6.10, the user's cell. Newer RobotWare (7 and 8, OmniCore) is required as well, not optional: each follows as its manual set arrives. Phase 1 is implemented: see "ADR-009 phase 1 — target RobotWare profiles in `rapid-core`" below. The approval covers the crossing of crates (`rapid-core`, `station-model`, `controller-comms`, `backup`, `virtual-controller`) and milestones (M1, M2, M4, M6, M7) described here.

Context: the user asked that OpenStation not be tied to one RobotWare version, and that users choose the RobotWare they target. Today the toolchain accepts a single language: the union of what the manuals on file allow, checked by RW 8.3 kernel rules, with instruction signatures from RW 5.13 (rev J). The evidence logged above shows that a fixed version would be wrong for real users:
- **One manual set per RobotWare line.** The RW 5 and RW 6 manuals reference IRC5 manuals; the RW 7/8 kernel references OmniCore.
- **RAPID changes between versions:**
  - an argument arrives in a minor release (`IOBusState \Phys`, RW 5.09);
  - a language rule changes (comments in records, RW 8.3);
  - the character set changes (ISO 8859-1 in rev J, UTF-8 in RW 8.3);
  - the string limit is stated as 80 characters (rev J) but 80 bytes (RW 8.3).
- **Options gate arguments and features:** Wrist Move, Multitasking, MultiMove.
- **Configuration files and backups:** not guaranteed compatible across major releases, and they must never go to an older RobotWare (sys-params p. 35).
- **The controller interface changes by generation.** ABB's robotics downloads page reports that RWS 1.0 is not available in RobotWare 7, which ships RWS 2.0. The ROS-Industrial `abb_librws` README calls RobotWare 7.0+ incompatible with its RWS 1.0 client. Both came from a web search on 2026-12-03; verify endpoint-level details at M6.

Feasibility: **yes.** The architecture already keeps every RAPID fact in `rapid-core`, each with a cite, and the IR is version-neutral (ADR-004/006). So the version dimension has one natural home per layer. The cost is data, not code: each version is only as trustworthy as the manual set on file for it.

Decision (proposed):
1. **A target is a controller software profile:**
   - the controller family (IRC5 or OmniCore);
   - the RobotWare version, 2–4 numeric parts compared numerically (6.16.03, 6.08.00.01, 7.19, 8.3);
   - the installed options. These are optional: when they are unknown, option-gated items are reported as "needs option X", never as errors.
2. **Version knowledge is data.** Every version-dependent fact is a table row giving:
   - what it is: a language rule, instruction, argument, function or data type;
   - its *since* / *until* versions and any required option;
   - the manual page it comes from.

   There are no version branches scattered through the code.
3. **Three answers, never a guess:**
   - *available*;
   - *not available*: an error naming the version or option that adds it;
   - *unverified*: a warning naming the missing manual, for example "no RobotWare 6 instructions manual on file".
4. **One parser** for the union of all versions, plus a target-conformance pass in the checker. The lexer takes the target only if a verified difference makes the union ambiguous (for example, a word that is reserved in some versions only).
5. **Where it lives** (no new crate, no new dependency):
   - `rapid-core::target`: the RobotWare profile type and the cited tables. ABB-specific knowledge stays in the RAPID frontend.
   - `station-model`: a brand-neutral controller-target record (vendor, family, software version, options) saved in `station.json`. The app maps it to the frontend's type; KRL or TP frontends would map the same record to their own profiles (ADR-004).
   - `controller-comms` (M6): picks the protocol generation from the target, and on connect reads the real controller's version and options, flagging mismatches.
   - `backup` (M7): records the target and refuses to restore into an older RobotWare.
   - `virtual-controller` (M4): reads the target for version-dependent runtime behaviour.
6. **User experience:**
   - The target is chosen when a station is created, with the newest verified profile suggested.
   - It is shown with its verification status, for example "RobotWare 6.16 — instructions unverified: manual 3HAC050917-001 not on file".
   - It can be changed later, which re-checks everything.
   - Headless use: `--robotware <version>`.
   - A program with no station is checked against "any RobotWare": the union, today's behaviour.

Consequences:
- No lock-in to one version. Version differences live in a few reviewable, cited tables, and adding a version is mostly adding rows.
- Each version needs its manual set; until it is on file, that version runs as "unverified".
- The test matrix grows: corpus files declare the targets they are valid for (a `! target:` line), and each file runs against each of them.

Rollout if approved:
1. In `rapid-core`: the target type, tables for the facts already on file, the conformance pass, and per-file targets in the corpus.
2. With M2's station archive and UI: the target field and selector.
3. With M4, M6 and M7: their parts as listed above.

Verification effort goes first to the versions the user's controllers run.

---

## Reference log — user cell sample: IRC5, RobotWare 6.10.01, IRB 4600 (backup, station, SAT) — 2026-12-04

Status: **evidence, not a manual.** It shows what one real RobotWare 6.10 system accepted and how its files look; it does not define RAPID semantics, so it settles no assumption (A10 and `\TLoad` stay open: the program uses neither).

Source: three user-supplied files from the user's cell, kept out of git (`RobotStudioExampleFiles/`, private; nothing identifying is recorded here):
- a controller backup packed as `.tar`, taken by RobotStudio from a virtual controller (`BACKINFO/backinfo.txt`);
- the RobotStudio station (`.rsstn`), saved by a 2026 release of RobotStudio;
- the part's CAD as ACIS `.sat`, exported by AutoCAD.

Read as data in an isolated scratch folder. Only the RAPID, SYSPAR and system-information files were extracted; license files, the encrypted PIN file and the FlexPendant DLLs were left in the archive.

**The system** (`BACKINFO/backinfo.txt`, `BACKINFO/version.xml`, `system.xml`, `SYSPAR/MOC.cfg`):
- RobotWare **6.10.01.00**, on an IRC5: RW 6 is the IRC5 line (references.md), and the station names an IRC5 controller.
- Robot **IRB 4600-40/2.55 Type C**; MOC.cfg robot type `ROB1_4600_2.55_40`.
- Options (only what matters to this project is recorded; the full list stays with the private files):
  - 623-1 Multitasking (the backup has two tasks) and 608-1 World Zones;
  - 1125-2 SafeMove Pro with its safety module (see the second task below);
  - a fieldbus option and a PC interface option;
  - the drive module's calibration and service options (ABB spells one of them "Pendelum Calibration").
- Tasks:
  - `T_ROB1` (SYS.cfg `CAB_TASKS`: NORMAL, motion task);
  - a second task (name redacted 2026-12-04), which holds only `user.sys` and is not listed under `CAB_TASKS`. Its role is [UNVERIFIED]; a `CBC_REPORT.log` in HOME suggests SafeMove's cyclic brake check.
  - `user.sys` reaches every task through SYS.cfg `CAB_TASK_MODULES -File "HOME:/user.sys" -AllTask`.
- Backup layout:
  - `BACKINFO/` (backinfo.txt lists each task's modules);
  - `HOME/`;
  - `RAPID/TASK<n>/{PROGMOD,SYSMOD}/`;
  - `SYSPAR/{EIO,MMC,MOC,PROC,SIO,SYS}.cfg`;
  - `system.xml`.

  This is M7 test material, subject to the M7 honesty boundary.
- `SIO.cfg` holds no credential fields (checked with values masked).

**The RAPID** (8 files, 2,259 lines: 4 program modules, `user.sys` per task and in HOME, and an older `MainModule` in HOME):
- **Constructs used:**
  - module-level `CONST robtarget` aggregates (991 in the main program module), `TASK PERS wobjdata`, `PERS tooldata`, `VAR num`, `VAR clock`, `(SYSMODULE)`;
  - procedures with 847 motion instructions in that module (MoveL 520, MoveC 208, MoveJ 119), all with `\WObj:=`;
  - `Offs()` as MoveC arguments; Set, Reset, WaitDI, WaitTime; user procedure calls;
  - literals such as `9E+09` and values with a negative exponent (`E-07`); tab and space indentation.
- **Not exercised:** IF / WHILE / FOR / TEST, functions, error handlers and interrupts. This is the motion-and-data subset that RobotStudio generates.
- **File form** (RobotStudio's output): compact text (`MoveL p,v10,fine,t\WObj:=w;`, `name:=[...]`), CRLF line endings, no final newline, ASCII only.
- **Toolchain result** (`rapid_check` example, this session):
  - all 8 files: 0 errors, 0 warnings; every file lowers to IR;
  - formatting is idempotent and leaves the IR unchanged (spans aside);
  - the main program module (about 2,100 lines, about 240 KB) parsed in 32–36 ms in three single release runs. That is a data point, not a benchmark.
- **Signals:** every signal the program uses is configured in EIO.cfg with the type its instruction needs:
  - Set/Reset use one DO (the torch trigger; name redacted 2026-12-04);
  - WaitDI uses three DIs (handshakes with external equipment; names redacted 2026-12-04).

  Signals are configuration, not RAPID declarations, which matches A9's treatment of them as external names. EIO.cfg is real M4 fixture material.
- **Formatter versus RobotStudio** (not a defect; matters at M5–M7): our formatter adds spaces, converts CRLF to LF and appends a final newline. Whether RobotWare 6.10 loads LF-only modules is [UNVERIFIED]. Writing to a controller or into a backup should keep the original line endings and leave untouched text byte-identical.

**The station file** (inspected only; it is a proprietary format and no importer is planned without user approval):
- **Container:** a ZIP holding:
  - `PIM.xml`, an XML object model (`urn:abb-robotics-pim`, document version 6);
  - `MetaData.xml` and `Preview.png`;
  - `Streams/*.GeoDataStream.sab` (ACIS binary geometry);
  - `Streams/*.GfxDataStream.gfx` (graphics data; format unknown).
- **Contents:**
  - the robot `IRB4600_40_255_C_01`, from ABB's library `IRB4600_40_255_C_G_01.rslib`, with a `ForwardKinematicsDH` object (these are ABB's shipped library name and RobotStudio's default `_01` instance naming, not user-authored identifiers);
  - the torch tool and library equipment;
  - the RAPID program as an object model (997 targets, 852 move instructions, 30 procedures), mirroring the backup's text.

  The backup's RAPID text is the better interchange, because `rapid-core` reads it directly.

**The SAT file:**
- **Format:** ACIS SAT text, version 7.00 (header `700`), written by AutoCAD (ASM 231.3). Units are millimetres: header scale 1, which also matches the program's coordinates (below).
- **Geometry:** one solid with 14 faces: 6 planes and 8 cylinders (cone surfaces with zero half-angle). Its edges are 12 lines and 16 circles. It is a **flat plate with eight round through-holes**.
- **Exact CAD features:** two hole centres equal pierce targets of the main program module (names redacted 2026-12-04; one agrees within 4.7e-7 mm, the other within 4.3e-4 mm). The other plates sit elsewhere in the station. So the program's targets were created from exact B-rep features, not from a mesh.

**Consequences.** Each item below is a proposal or a pointer. Nothing is implemented, and the first two items need the user's approval.
- **ADR-009:** the first profile to verify is IRC5 + RobotWare 6.10 with the options above. That needs 3HAC050917-001 and 3HAC050946-001 at a revision that covers 6.10.
- **M2/M5:** this user programs from exact CAD features (hole centres, edges), which STL, OBJ and glTF meshes cannot carry. Proposal: native import of ACIS SAT text, analytic geometry first, keeping B-rep features for snapping. It changes M2's scope.
- **M3:** the IRB 4600-40/2.55 Type C becomes a priority model.
  - MOC.cfg gives this system's configured axis bounds in radians:
    - axis 1: ±3.1416;
    - axis 2: −1.5708 to 2.618;
    - axis 3: −3.1416 to 1.309;
    - axis 4: ±6.98132;
    - axis 5: −2.18167 to 2.0944;
    - axis 6: ±6.98132.
  - Link dimensions are not in the backup and must come from the product specification. The station's DH object may serve only as a cross-check.
- **North star:** the user's real application, plasma cutting of plates with an IRB 4600, differs from PickAndPlace-01. Adding a second scenario based on it would change acceptance criteria, so it is proposed, not done.

---

## User decisions — 2026-12-04

The user's answers to the questions of session (h) (progress.md):
1. **ADR-009: accepted, with an amendment.** The user said yes for the first demo, adding that newer versions must be supported as well. The first profile is IRC5 + RobotWare 6.10. RobotWare 7 and 8 (OmniCore) are required follow-ups, each as its manuals arrive.
2. **Exact-CAD import: approved in principle; the format is open.** If SAT is not freely available for commercial use, other formats are fine; the user has no preference for a particular file format. The format is ADR-010 (below; accepted later the same day, second round).
3. **The `.rsstn` station format stays unread** unless reading it becomes necessary (the user agreed, as long as it is not required).
4. **A second north-star scenario based on the plasma cell: approved** (the user said yes). This is an acceptance-criteria change the user approved. north-star.md gains scenario 2. It is synthetic: no names, targets, signals or plate geometry from the user's cell.
5. **Corpus excerpts from the user's cell sample: not answered.** No excerpt joins the corpus until the user says yes.

The user also supplied three manuals, logged below:
- the RobotWare 6 instructions manual (3HAC050917-001);
- the RobotWare 6 kernel (3HAC050946-001);
- the IRB 4600 product specification (3HAC032885-001).

---

## ADR-009 phase 1 — target RobotWare profiles in `rapid-core` — 2026-12-04

Status: implemented. This is ADR-009 rollout step 1; it adds no new crate and no new Rust dependency.

What exists:
- **`rapid_core::target`**, a new module:
  - `Target`: a RobotWare version, its line and, optionally, the installed options.
    - Versions have 2–4 numeric parts, compared numerically, so `6.10.01` equals `6.10.1`.
    - Lines map to controllers: RW 5 and 6 to IRC5, RW 7 and 8 to OmniCore.
    - Construction: `Target::parse("6.10.01")`, `.with_options([…])`.
  - `Answer`: `Available`, `NotAvailable(why)` (reported as an error) or `Unverified(why)` (a warning). Every `why` names a manual and a page.
  - Cited tables:
    - language rules: `FEATURE_ROWS`;
    - builtins: the generated RW 6 catalog, plus `RW6_ADDED`, `RW6_REMOVED` and `RW8_ONLY`;
    - optional arguments: `ARG_ROWS`.
- **Every stage takes a target:** `parser::parse_module_for`, `check::check_module_for` and `format::format_source_for`. The plain functions still check "any RobotWare", the union of the manuals on file.
  - **Lexer:** the reserved-word list depends on the line (`lexer::lex_with`). RobotWare 5 and 6 do not reserve BREAK or CONTINUE, so `Break;` is the RW 6 instruction and `continue` is a legal RW 6 name.
  - **Parser:** checks the text-level rules the syntax tree cannot see:
    - the character set;
    - comments inside RECORD;
    - persistent declarations sharing a line.

    It also gives a dedicated error when `\Break` or `\Continue` names an argument where the word is reserved.
  - **Checker:**
    - BREAK / CONTINUE statements and pos division;
    - builtins, told apart as instruction or function by their call site, with their options and their optional arguments;
    - the data types of declarations, parameters, record components and alias bases.

    Each Unverified reason is reported once per module.
- **`rapid_check --robotware <version> [--option <name>]…`** prints the target and what the manuals on file cover for it.
- **Corpus 89 → 100** (48 valid / 52 invalid). Files name their targets in `! target:` lines and run once per target (`tests/common/mod.rs`). New files: valid 47 and 48, invalid 100–108.
- **Manual tools** (`crates/rapid-core/tools/`, with a README):
  - what they do: extract a manual PDF's text, index its sections, generate `src/target/rw6_catalog.rs` (690 sections), and diff two kernel manuals;
  - they are dev-time only: nothing in `cargo build` or `cargo test` runs them;
  - **justification for their one dependency, `pypdf`** (Python): the extraction step needs a PDF text extractor;
  - on 2026-12-04 the pipeline re-ran from ABB's PDF and reproduced the committed catalog byte for byte, apart from the two header lines that now point to the README.

Design choices within ADR-009's decision:
- **Option mismatches are always warnings.** A section's page footer names a function group, which need not match the option's name on a controller, so a name mismatch says "check the controller's options".
- **One error per cause.** When a release does not have a builtin, no option warning follows the error.
- **Coverage ends are explicit constants:**
  - RW 6 kernel: up to 6.16.03;
  - RW 6 instructions: up to 6.16.04;
  - RW 8 kernel: 8.0 to 8.3.

  The following are Unverified, and the warning names the missing manual:
  - releases past these ends;
  - RW 5's language rules;
  - all of RW 7.
- **RW 8 builtins are not judged**, because the RW 7/8 instructions manual (3HAC098387-001) is not on file. The exceptions are what the RW 8 kernel itself defines: `DebugBreak` and RaiseToUser `\Resume`.
- **"Any RobotWare" keeps hints for RW 5 and 6.** A BREAK outside a loop, or a `\Continue` argument, mentions how RobotWare 5 and 6 read it, so someone who forgot `--robotware` learns why the check failed.

**Assumption A13 — how revision tables are read.** ABB's revision tables record changes to the documentation, not to the software. We read them as follows:
- "Added X" under "Released with RobotWare R" means X first shipped in R. "Removed X" means X is gone from R on.
- Entries that only move or complete documentation get no row: EGM, the Integrated Vision chapter, and "added missing argument".
- A plural entry ("added new instructions …, see X") gives a row to the named X only.

Risk: a builtin documented later than it shipped would be reported missing from releases that had it. The rows sit in one reviewable table (`RW6_ADDED`, `ARG_ROWS`), so a false error is a one-row fix. The code marks them "assumption A13".

[UNVERIFIED]:
- No program has been checked on real controllers of each version. The only real evidence is the user's RW 6.10.01 backup, which checks clean.
- RW 5's language rules: its kernel, 3HAC16585-1, is not on file.
- RobotWare 7 entirely.

Next: rollout step 2, with M2. The station archive gets a target field, and the app gets a target selector.

---

## Reference log — RAPID kernel RW 6 versus RW 8 (3HAC050946-001 rev L vs 3HAC098388-001 rev C) — 2026-12-04

Source: *Technical reference manual — RAPID kernel*, 3HAC050946-001 rev L (RobotWare 6.16.03), the official ABB PDF the user linked (search.abb.com). It was compared with rev C of the RW 7/8 kernel (logged above) using `crates/rapid-core/tools/kernel_diff.py`. Page numbers are each manual's own. Apart from what follows, the two kernels match: the other differences are cross-references, the index, the contact pages and motion-error-handling documentation (M4 material).

| Difference | RobotWare 6 (rev L) | RobotWare 8 (rev C) | Where it lives now |
|---|---|---|---|
| Reserved words | 57: the RW 8 list without BREAK and CONTINUE (§2.4 p. 22) | 59 (§2.4 p. 24) | `ReservedWords::Rw6` and `::Rw8` |
| Loop exits | No BREAK or CONTINUE statements. `Break` is the breakpoint routine: "The Break (breakpoint) procedure causes a temporary stop of program execution" (built-in routines, p. 135). | §4.8 p. 75 and §4.9 p. 76. The breakpoint routine is `DebugBreak` (§11 p. 141). | `BreakContinue`, `RW8_ONLY` |
| Character set and strings | ISO 8859-1 (§2.1 p. 19). Strings hold 0–80 *characters* (p. 32). Programs "have ASCII format" (p. 149). | UTF-8, but only in comments and strings (§2.1 p. 21, pp. 27, 30). Strings hold at most 80 *bytes* (p. 34). Programs "have UTF8 format" (p. 155). | `BeyondLatin1Text`. The length limit is still not enforced (gap 6 above). |
| Comments inside RECORD | "not allowed to have a comment in a separate line unless it is the last line" (§2.10 p. 28, §2.14 p. 33). The revision table documents this from RW 6.07 (p. 7). | The revision table "removed" the limitation in RW 8.3 (p. 9), and §2.10 (p. 30) no longer has it, but §2.14 (p. 35) still does. | `RecordOwnLineComment`: Unverified for RW 8.3, because the manual contradicts itself, and for RW 6.0–6.06, which the table does not cover. |
| A persistent on its own line | No such rule (§2.23 p. 46). | "Each persistent declaration must stand alone on its line" (§2.23 p. 48). | `PersistentSharesLine` |
| pos / num | "Division of pos" added in RW 6.13, "scalar vector division of pos" in 6.14 (revision table pp. 7–8). The operator table gives pos / num (p. 63). | In the operator table (p. 65). | `PosDivision`: Unverified in 6.13, where the two entries disagree. |
| RaiseToUser switch | `\Continue` (p. 103) | `\Resume` (§7.3 p. 107) | `ARG_ROWS`, and the reserved-switch error |

The other entries of the rev L revision table (RW 6.01 to 6.16.03, pp. 7–8) only add or correct documentation: NOSTEPIN modules, motion error handling, backward-execution limits, `.eng` text files, the company name. They give no rows.

---

## Reference log — RAPID Instructions, Functions and Data types RW 6 (3HAC050917-001 rev AC) — 2026-12-04

Source: *Technical reference manual — RAPID Instructions, Functions and Data types*, 3HAC050917-001 rev AC (RobotWare 6.16.04), 1,848 pages, the official ABB PDF the user linked (search.abb.com). It is the RW 6 volume the entries above waited for.
- **`\TLoad` is VERIFIED** (the last open item from rev J):
  - MoveL's syntax (p. 466) has `[ '\' TLoad ':=' < persistent (PERS) of loaddata > ]` after `\WObj` and `\Corr`, and the page's own example uses it.
  - The same syntax puts `[ '\' ID ':=' < expression (IN) of identno > ]` directly after ToPoint. Corpus 04 had `MoveL \ID:=11, p20, …`, with `\ID` before ToPoint; it now reads `MoveL p20 \ID:=11, …`. The checker does not yet check argument order for builtins, which is why this went unnoticed.
  - Corpus 04's `! ASSUMPTION:` comment now reads VERIFIED. The file is checked for "any RobotWare", 6.10.01 and 8.3.
- **The section catalog.** All 690 sections of chapters 1–3 (instructions, functions, data types) are in `src/target/rw6_catalog.rs`. Each row gives the section's first page and the RobotWare option its page footer names, for example "608-1 World Zones" for WZFree.
  - Two footers name no option (SiClose and GetNextOption), so those rows have none.
  - Two footer typos are normalized: "Robor Reference Interface" and "Integrated Vison".
- **The revision table** (pp. 20–25), read under A13, gives these rows:
  - **73 builtins added** after RobotWare 6.0 (`RW6_ADDED`). For example, StrFormat arrived in 6.11 (p. 23) and ReadDnum in 6.16 (p. 25).
  - **2 instructions removed:** DitherAct and DitherDeact, in 6.05 (p. 21).
  - **Optional arguments added** (`ARG_ROWS`):
    - `\Arg3`–`\Arg6` of StrFormat and TextGet, in 6.12 (p. 23);
    - `\Compact` of NumToStr and DnumToStr, in 6.14 (p. 23);
    - GetTime `\MSec` (p. 24), WaitUntil `\ErrorNumber` (p. 24), and the Wait* time-out signals (p. 24), all in 6.14;
    - MoveL and TriggL `\FollowConveyor`, in 6.15.07 (p. 24);
    - ReadStr `\Status`, in 6.15.08 (p. 25).
- **Version facts the checker relies on:**
  - Break is an instruction: "Break - Break program execution" (p. 53, RobotWare Base).
  - RaiseToUser takes `[\Continue] | [\BreakOff] [\ErrorNumber]` (pp. 584–585), and "can only be used in an error handler in a nostepin routine" (p. 584). Corpus 47 respects that.
- **Still open:**
  - **A10** (TEST evaluates its subject once): this manual does not define statements.
  - The RW 5.13 volume (rev J) has no tables built from it, so RobotWare 5 builtins are not judged.

---

## Reference log — IRB 4600 product specification 3HAC032885-001 rev AK — 2026-12-04

Source: *Product specification — IRB 4600*, 3HAC032885-001 rev AK, the official ABB PDF the user linked (library.e.abb.com). It is the robot data source for M2/M3. Read as extracted text, in default and layout mode.
- **Variants** (p. 15): -60/2.05, -45/2.05, -40/2.55 and -20/2.50, named as handling capacity in kg / reach in m. The user's robot is the **IRB 4600-40/2.55**.
- **Axis working ranges** (p. 62):
  - axis 1: +180° to −180°;
  - axis 2: +150° to −90°;
  - axis 3: +75° to −180°;
  - axis 4: +400° to −400° by default;
  - axis 5: +120° to −125° (±120° on the -20/2.50 only);
  - axis 6: +400° to −400° by default.

  Axes 4 and 6 can be extended in software, up to ±201 and ±241 revolutions. **These match, axis by axis, the bounds in the user's MOC.cfg**, converted from radians (reference log above). So the backup's configuration is the factory default range.
- **Dimensions** (p. 16): a drawing labels lengths C–F. For the 40/2.55 they are C 1,922 mm, D 1,095 mm, E 1,586 mm, F 1,270 mm, a mapping taken from the layout-mode table. Which length each letter measures is shown only in the drawing, so they are **not** kinematic parameters yet. M3 must take link lengths from the drawing or another cited ABB source, never from guesses or from the station file's DH object, which serves only as a cross-check.

---

## ADR-010: exact-CAD import format — 2026-12-04

Status: **accepted — approved by the user 2026-12-04** (the user left the choice of 3D format to the best option and said STEP is fine for the demo test): STEP is the primary format and the demo target, per decision 1 below. (2026-12-05: decision 2, the SAT 7.0 reader, is built — see "Exact-CAD SAT reader" below.) The user does not know whether their AutoCAD can write STEP (they did not know, and asked for the best possible approach), so the narrow SAT 7.0 fallback (decision 2) stays planned for their real parts; the demo does not wait on it. Any reader library this ADR leads to is still a new top-level dependency and needs its own approval. (The user had approved exact-CAD import in principle earlier the same day, format open.)

Context:
- **Meshes cannot carry the features the user programs from.** In the user's cell sample, two hole centres of the SAT part equal pierce targets to within 0.0005 mm (reference log above). A mesh (glTF, STL, OBJ) turns a circle into a polygon whose centre is no vertex.
- **What the user has:** AutoCAD writing ACIS SAT 7.0. The user: if SAT is not freely available for commercial use, other formats are fine; they have no preference for a particular file format.
- **Research.** A research subagent searched the web on 2026-12-04. The facts below are as its report gives them, with its sources in brackets. None has been re-checked by hand, so all are **[UNVERIFIED]** until re-checked at implementation time.

  **ACIS SAT**
  - Spatial, which owns ACIS, calls SAT "an open format, so applications that don't use ACIS can also read and write it" [1]. It publishes no specification or terms on that page.
  - The only public specification found is the 2001 "SAT Format 7.0" chapter. A third party hosts it, and it carries no licence text [2]. It leaves the meaning of entity fields to the ACIS class reference, which is not public.
  - Later format changes were not published [3]. "ACIS" and "SAT" are Spatial trademarks [4].
  - **Licence:** no licence, EULA or patent term restricting an independent reader was found, but none was confirmed absent either. Open Cascade sells a SAT reader that it says "does not require any third-party license" [5].
  - **Version churn:** each ACIS release writes a new SAT version; ACIS 2026 1.0 writes v36 [1]. Autodesk's kernel forked from ACIS 7.0 in 2001 [19], and AutoCAD removed its output-version setting (ACISOUTVER) in 2013 [20]. The user's file is version 700, the version of the public document, but whether AutoCAD always writes 700 is unconfirmed.
  - **Open readers:**
    - ezdxf (MIT): flat-faced polyhedra only [7][8];
    - InventorLoader (GPL-2.0) [9][10];
    - LibreDWG (GPL-3.0): raw data only [11][12];
    - three Rust crates, all created in 2026 and pre-1.0: acadrust (MPL-2.0) [13][14], acis-core / cq-acis (MIT, "experimental") [15][16], and cadmpeg-codec-sat (Apache-2.0, partial) [17][18].

  **STEP (ISO 10303)**
  - **Licence:** the Library of Congress lists Part 21 with "No licensing or patent issues" [21]. ISO sells the standard's text, but the EXPRESS schemas are a free official download, to be used unmodified under clauses of ISO's customer licence [22][23][24].
  - **Rust readers; none is production-grade:**
    - ruststep (Apache-2.0): "DO NOT USE FOR PRODUCT" [25][26];
    - truck-stepio (Apache-2.0): planes, cylinders, cones, spheres, tori and B-splines [27][28][29];
    - monstertruck-io (Apache-2.0), a fork of truck [30][31];
    - step-io (MIT/Apache-2.0): "experimental" [32][33];
    - foxtrot: meshes only, a proof of concept [34][35].
  - **OpenCASCADE (OCCT)** is LGPL-2.1 with the Open CASCADE exception, and its free core reads STEP and IGES [36][37].
    - Rust bindings: opencascade / occt-sys (LGPL-2.1, "a major work in progress") [38][39][40], and cadrum (an MIT wrapper that statically links OCCT 8.0.2 on Windows, macOS and Linux) [41][42].
    - Statically linking LGPL code carries distribution obligations, so this route needs legal review.

  **IGES**
  - 5.3 (1996) is the last version.
  - No usable Rust reader: monstertruck-io's IGES reader is unimplemented, cadmpeg-codec-iges is unverified, and brepkit-io is AGPL-3.0 [31][43][44][45].

  **The user's tools**
  - Plain AutoCAD 2026 exports SAT (ACISOUT) and IGES (IGESEXPORT), but not STEP [46][47][48][49]. Autodesk: "AutoCAD does not support export to STEP." STEPOUT exists in the AutoCAD Mechanical toolset [50]. Autodesk's product page says AutoCAD includes that toolset, but the page body could not be read [51].
  - RobotStudio's kernel is ACIS, and SAT is its native format. An optional CAD converter imports IGES and STEP AP203/AP214, according to an undated ABB specification [52] and a Spatial case study [53]. The list for current RobotStudio versions is unconfirmed.

Decision (proposed):
1. **STEP (AP203, AP214 and AP242) is the primary exact-CAD format.** It is royalty-free and patent-free, and every major CAD system exports it.
   - Our own reader maps the B-rep subset we need into `station-model`: planes, cylinders, cones, spheres, tori, lines, circles and ellipses, with B-spline surfaces later.
   - It keeps faces, edges and their analytic parameters, so snapping can use hole centres and axes.
   - truck-stepio, monstertruck-io and step-io are code to evaluate, not to depend on yet. Adopting one is a separate dependency approval.
2. **A narrow SAT 7.0 text reader is the fallback,** if the user's AutoCAD cannot write STEP (no Mechanical toolset).
   - It covers the same analytic subset.
   - It refuses spline and procedural surfaces with a clear message and never approximates silently.
   - Its open risk is SAT's unconfirmed licensing: Spatial calls the format open but grants nothing in writing.
3. **OCCT through cadrum is the escape hatch, not the plan.** It has the best coverage, but it brings a C++ build and LGPL obligations. It needs legal review and the user's approval first.
4. **IGES is skipped.**
5. **Mesh import stays.** glTF, STL and OBJ remain the display-geometry formats; the exact import adds features and replaces nothing.

Consequences:
- M2's scope gains exact-geometry import and snapping to B-rep features. The milestone file records this as pending until this ADR is accepted.
- Test parts must be synthetic, or used with the user's permission: the user's SAT file stays private.
- Questions for the user (answered 2026-12-04, second round — see "User decisions" below):
  1. Does your AutoCAD have STEPOUT (the Mechanical toolset)? — the user did not know; resolve only when their real parts matter.
  2. Do you approve STEP as the primary format, with our own reader? — Yes (STEP is fine for the demo test).
  3. Each reader crate, if one is adopted, needs approval when it is proposed. — Unchanged.

Sources (as the research report gave them):
1. https://www.spatial.com/resources/glossary/sat-file-type
2. https://paulbourke.net/dataformats/sat/sat.pdf
3. https://en.wikipedia.org/wiki/ACIS
4. https://doc.spatial.com/
5. https://github.com/Open-Cascade-SAS/OCCT-Components/tree/main/Exchange/ACIS_ImportExport
6. https://groups.google.com/g/oce-dev/c/7erPlPpJrsM (a 2016 forum thread: second-hand account of Spatial pointing a developer to its paid libraries in 2009)
7. https://api.github.com/repos/mozman/ezdxf
8. https://ezdxf.readthedocs.io/en/stable/acis.html
9. https://github.com/jmplonka/InventorLoader
10. https://api.github.com/repos/jmplonka/InventorLoader
11. https://api.github.com/repos/LibreDWG/libredwg
12. https://lists.libreplanet.org/archive/html/libredwg/2010-02/msg00049.html
13. https://docs.rs/crate/acadrust/latest
14. https://docs.rs/crate/acadrust/latest/source/src/entities/acis/mod.rs
15. https://crates.io/api/v1/crates/acis-core
16. https://github.com/monozukuri-ai/cq-acis
17. https://crates.io/api/v1/crates/cadmpeg-codec-sat
18. https://github.com/cadmpeg/cadmpeg
19. https://en.wikipedia.org/wiki/ShapeManager
20. https://help.autodesk.com/cloudhelp/2026/ENU/AutoCAD-Core/files/GUID-5647ACE3-412E-48A6-8C1B-6B0EE09F5E3F.htm
21. https://loc.gov/preservation/digital/formats/fdd/fdd000448.shtml
22. https://standards.iso.org/iso/10303/
23. https://standards.iso.org/iso/ts/10303/-442/ed-7/tech/express/
24. https://www.mbx-if.org/home/mbx/resources/express-schemas/
25. https://crates.io/api/v1/crates/ruststep
26. https://docs.rs/crate/ruststep/latest/source/README.md
27. https://crates.io/api/v1/crates/truck-stepio
28. https://docs.rs/truck-stepio/latest/truck_stepio/in/index.html
29. https://api.github.com/repos/ricosjp/truck
30. https://crates.io/api/v1/crates/monstertruck-io
31. https://github.com/virtualritz/monstertruck
32. https://crates.io/api/v1/crates/step-io
33. https://github.com/elgar328/step-io
34. https://github.com/Formlabs/foxtrot
35. https://api.github.com/repos/Formlabs/foxtrot
36. https://occt3d.com/dev/doc/overview/html/occt_public_license.html
37. https://occt3d.com/open-cascade-technology/index.html
38. https://github.com/bschwind/opencascade-rs
39. https://crates.io/api/v1/crates/opencascade
40. https://crates.io/api/v1/crates/occt-sys
41. https://crates.io/api/v1/crates/cadrum
42. https://github.com/lzpel/cadrum
43. https://en.wikipedia.org/wiki/IGES
44. https://crates.io/api/v1/crates/cadmpeg-codec-iges
45. https://crates.io/api/v1/crates/brepkit-io
46. https://help.autodesk.com/cloudhelp/2026/ENU/AutoCAD-Core/files/GUID-A72DB257-3410-4792-B548-6B9FC1DED72B.htm
47. https://help.autodesk.com/cloudhelp/2026/ENU/AutoCAD-Core/files/GUID-2C08F928-710D-4E3D-B02C-EDFF67C28809.htm
48. https://help.autodesk.com/cloudhelp/2026/ENU/AutoCAD-Core/files/GUID-C3F00D33-08E9-47DB-9608-94A366E48319.htm
49. https://help.autodesk.com/cloudhelp/2024/ENU/AutoCAD-Core/files/GUID-F61C578E-A246-417F-B826-6FB87BF03EF9.htm
50. https://help.autodesk.com/cloudhelp/2026/ENU/AutoCAD-Mechanical/files/GUID-1C9AFFCF-20C8-475A-83A1-255161A04A4B.htm
51. https://www.autodesk.com/uk/products/autocad/included-toolsets/autocad-mechanical
52. https://library.e.abb.com/public/c71333738041cd32c1257b4400523c88/ (ABB RobotStudio product specification PDF; the report gave the file name truncated)
53. https://www.spatial.com/case-studies/abb-robotics

---

## User decisions — 2026-12-04, second round

The user's answers to the session (i) report, including the calls the user delegated (the user asked us to choose the best option in each):

1. **STEPOUT in their AutoCAD: unknown.** The user did not know and asked for the best possible approach. Call: build the demo on synthetic STEP files; whether their AutoCAD exports STEP is resolved only when importing their real parts matters, and the narrow SAT 7.0 fallback (ADR-010 decision 2) stays planned for that day.
2. **ADR-010: accepted.** The user asked for the best option for 3D files and said STEP is fine for the demo test. STEP (AP203/AP214/AP242) with our own reader is the primary exact-CAD format; ADR-010's status line now records this.
3. **Corpus excerpts from the cell sample: delegated.** Call: **the corpus stays fully synthetic.** Constructs the user's backup exercises are covered by writing equivalent synthetic files — never by copying text, names or coordinates. Nothing is lost (the constructs are what the tests need) and the promise that their program never enters git holds unconditionally.
4. **RobotWare 7/8 manuals: deferred.** The user wants the initial version up and running first, with more added afterwards. No RW 7/8 catalog work until the initial version runs end-to-end; the RW 8 kernel rules already on file stay.
5. **Identifiers quoted in "Reference log — user cell sample": delegated.** Call: redacted today, in place — four signal names, one task name and two robtarget names replaced by descriptions (marked "redacted 2026-12-04"). ABB's own default names (`T_ROB1`, the shipped `.rslib` name and its `_01` instance) stay, since they identify the robot model, not the user. This is a privacy redaction to an otherwise append-only log. **Publication (2026-12-23):** the repository was published as one new commit made from the redacted files. The local history before that commit still carries the old text; it is kept offline and must never be pushed.

---

## User decision — cross-milestone vertical slice through M3–M7 — 2026-12-04

The user wants OpenStation to create robot programs, not only to be the graphical part it was then: create and edit 3D files, create a backup of the program, simulate it in the virtual controller and so on, without the work taking decades to finish, and told us to go ahead.

Read as approval (hard rule 2's "unless the user approves") to build a vertical slice across milestones while M2 still has open boxes: M3 kinematics for the user's robot, an M4 virtual-controller executor, an M5 program-building slice (targets → RAPID → check → simulate), the M2 station archive, and an M7-slice backup/transfer package — demo value first, breadth later. Milestone acceptance criteria themselves are unchanged; the boxes a slice does not cover stay open and honest in `docs/roadmap.md` / `docs/progress.md`.

---

## Reference log — IRB 4600-40/2.55 kinematics from the PS figures — 2026-12-04

The dimension figures of 3HAC032885-001 rev AK carry their numbers only in vector drawings, invisible to text extraction (the earlier log's C–F letters were table fragments, not link data). Resolved by rasterizing the PDF pages with Windows.Data.Pdf and reading the rendered images directly: pages 16 (dimensions), 37–39 (calibration pose and movement directions), 62 (working ranges), 63 (working-range table), 65 (axis speeds).

**Link parameters (p. 16 drawing, mm)** — encoded in `kine::model::RobotModel::irb4600_40_255`: d1 = 495 (base → axis 2), a1 = 175 (axis 1 → axis 2, radial), a2 = 1095 (axis 2 → axis 3; equals the p. 16 table's D), a3 = 175 (axis 3 → axis-4 line, up), d4 = 1270 (to the wrist center along the axis-4 line), d6 = 135 (wrist center → flange face). Axis-4 line height 495+1095+175 = 1765 matches the drawing.

**Independent cross-check (p. 63 working-range table, -40/2.55 column)**: with L2 = √(a3²+d4²) = 1282.0 — A = d1+a2+L2 = 2872 ✓, E = a2+L2−a1 = 2202 ✓, F = a1+a2+L2 = 2552 ✓ (all exact to the table's mm rounding; also 2.05-reach variants check out with their own d4′ = 960, a2′ = 900). These identities are unit tests (`fk::tests::reach_matches_working_range_table`, `model::tests::irb4600_constants_cross_check`).

**Axis directions (p. 39, §1.4.4.2** — "the positive direction is the same for all 6-axis robots"): axis 1 positive = counter-clockwise seen from above (+Z); axes 2, 3, 5 positive about +Y at the zero pose (arm tips forward, forearm/flange tip down) — consistent with axis 3's asymmetric range (+75 down / −180 folded up-back) and the envelope shape. Axis limits (p. 62) equal the user's MOC.cfg bounds axis-for-axis. Max speeds for -40/2.55 (p. 65): axes 1–3 175°/s, axes 4–5 250°/s, axis 6 360°/s.

**Zero (calibration) pose** (pp. 37, 16): lower arm vertical, upper arm horizontal; flange at (1580, 0, 1765), flange normal along +X.

---

## M3 assumptions A14–A17 — 2026-12-04

**A14 — axes 4 and 6 positive sign.** The §1.4.4.2 figure's arrows for axes 4/6 are too small to read a sign from the rendering. Assumed: right-hand rotation about the outgoing forearm/flange axis (+X at zero). Their ranges are symmetric (±400°), so FK/IK self-consistency is unaffected; only sign agreement with a real controller's jog is at stake. Verify against the real cell or RobotStudio before M6 transfer of programs that depend on axis-4/6 sign. Marked in `kine::model`.

**A15 — no acceleration model.** `kine::motion` v1 runs every axis at constant speed (synchronized). Real controllers ramp (QuickMove), so simulated cycle times are lower bounds. Durations must be presented as approximate until a velocity-profile model lands. Marked in `kine::motion`.

Superseded 2026-12-23 by A24 and A25 (there is an acceleration model since the trapezoid profiles): see "Wave 1 of the completion plan — 2026-12-23", M3.

**A16 — flange frame orientation.** Flange frame at zero pose: Z out of the flange (+X world), X down (−Z world), Y = +Y world. ABB's tool0 convention has not been verified against controller data yet; everything inside OpenStation is self-consistent, but robtarget orientations exchanged with a real controller depend on this. Verify before M6. Marked in `kine::model`.

**A17 — cfx front/behind sign mapping.** `confdata` is verified from 3HAC050917-001 rev AC §3.20 (quadrants; cfx = axis-5-negative +1, wrist center behind lower arm +2, behind axis 1 +4), but the manual defines front/behind in figures (xx0500002400–03) that are not machine-readable. The sign mapping is chosen so the calibration pose family yields cfx = 0 (matching ABB's conventional home configuration [0,0,0,0]). Marked in `kine::ik::conf_data`.

**Dependencies:** `kine` uses `glam` (ADR-007 math stack) and `station-model` (reuses `Pose` so robot poses compose with scene poses without conversion); dev-dependency `proptest` (already in the workspace via `station-model`). No new workspace dependency.

---

## Reference log — RAPID data and semantics for the M4 executor — 2026-12-04

Everything the `virtual-controller` crate encodes was read from the scratchpad
text of the two manuals this session; each item has a citing comment and a test.

From **3HAC050917-001 rev AC** (RAPID instructions/functions/data types, RW 6):
- `orient` §3.50: `[q1, q2, q3, q4]` with **q1 the scalar part**; `[1,0,0,0]`
  is no rotation; Example 1 (frame turned so z′ = x, x′ = −z) gives
  `[0.707, 0, 0.707, 0]` — reproduced as a unit test (`value::tests`).
- `speeddata` §3.75: `[v_tcp mm/s, v_ori °/s, v_leax, v_reax]`; the predefined
  `vN` rows are `[N, 500, 5000, 1000]` for N ∈ {5…7000}; `vrotN` =
  `[0,0,0,N]`; `vlinN` = `[0,0,N,0]`. **`vmax` is robot-dependent** per the
  section's note, so `sysdata` deliberately has no `vmax` (honest error).
- `zonedata` §3.102: `[finep, pzone_tcp, pzone_ori, pzone_eax, zone_ori,
  zone_leax, zone_reax]`; `fine` is the stop point; the z0…z200 table is
  encoded row-for-row (`pzone_eax = zone_leax = pzone_ori`,
  `zone_reax = zone_ori` in every predefined row).
- `tooldata` §3.87 (`tool0`), `wobjdata` §3.99 (`wobj0`; target frame =
  `uframe ∘ oframe`), `confdata` §3.20 (logged with A17), `Offs` §2.75
  (displacement in the work-object frame).
- `jointtarget` §3.38-area: `robax` component order `rax_1…rax_6` in degrees.

From **3HAC050946-001 rev L** (RAPID kernel, RW 6):
- §3.12 operator table (p. 63): `+` concatenates strings; `pos` has
  vector +, −, scalar · and ·⁄; `pos * pos` is the **cross product**;
  `orient * orient` links rotations; `=`/`<>` compare values of any equal
  type (deep); `<`/`<=`/`>`/`>=` are num-only; DIV/MOD operands "must
  represent an integer value".
- Defaults (p. 47): uninitialized `num` = 0, `bool` = FALSE, `string` = "";
  composites element-wise.
- §7.1 Error recovery (pp. 97–98), implemented as written: an error
  transfers control to the routine's error handler; `ERRNO` holds the most
  recent error number; the handler leaves via `RETRY` (re-run the failed
  statement), `TRYNEXT` (continue after it), `RETURN`, or `RAISE`
  (propagate; code-less `RAISE` is handler-only and re-raises the current
  error); **reaching the end of an error handler calls the system error
  handler, which "just reports the error and stops the execution"** — the
  executor was corrected to stop there during this session (a draft had it
  returning normally; the draft assumption "A21" is retired as verified
  wrong before ever being committed). Errors inside a handler are not
  recoverable.

**A16 support upgraded (still open until controller contact):** §3.50's
Example 1 and §3.87's tool0 narration ("the wrist coordinate system", TCP
straight out of the flange) independently match the A16 flange-frame
convention in `kine::model`. A16 stays listed only for on-controller
confirmation before M6.

---

## M4 assumptions A18–A23 — 2026-12-04

**A18 — fly-by zones execute as stop points.** Zone data is decoded and
`finep` respected, but zN corner paths are not blended: every motion stops at
its target. Simulated cycle times are slightly long and corner paths differ
from a real controller inside the zone radius. Logged once per run in the
execution log. Marked in `virtual-controller::exec`.

**A19 — runtime faults end the run; only `RAISE` is handler-recoverable.**
Kernel §7.1's own example recovers from `ERR_DIVZERO` in an error handler;
the v1 executor instead stops with an honest error for faults (division by
zero, bad operands, unreachable targets, out-of-range indices), because
mapping faults to ERRNO numbers requires ABB's predefined `errnum` values,
which have not been verified and must not be guessed. Upgrade path: verify
the `ERR_*` table, then convert fault sites to raisable errors.

**A20 — speeddata caps joint moves via the TCP chord.** For
MoveJ/MoveAbsJ the duration is max(slowest-axis time, straight-line TCP
distance ÷ v_tcp, reorientation ÷ v_ori). A real controller integrates TCP
speed along the curved path, so simulated joint-move durations are
approximate (and with A15's missing acceleration model, lower bounds).
Marked in `virtual-controller::exec::joint_motion_duration`.

**A21 — retired.** The draft assumption about error-handler fall-through was
settled from kernel §7.1 before commit (see the reference log above); the
number is not reused.

**A22 — by-reference parameters are copy-in / copy-out.** `VAR`/`PERS`/INOUT
arguments are evaluated at the call, and the final parameter values are
written back to the caller's data objects when the routine returns. True
aliasing is observationally different only through interrupts or two
parameters referencing the same object — neither exists in v1. CONST can
never be passed by reference (checked). Marked in
`virtual-controller::exec::call_routine`.

**A23 — MOD takes the dividend's sign.** DIV truncates toward zero and MOD
is the matching remainder (`a - b·trunc(a/b)`); the kernel says "integer
modulo; remainder" without a negative-operand example. RAPID checkers reject
non-integer operands, which the executor enforces. Marked in
`virtual-controller::exec::eval_binary`.

**Engine guards (not semantics):** instruction budget (default 2,000,000),
virtual-time cap (600 s), call depth 128, 64 RETRYs per error — each stops
the run with a message naming the limit, so runaway programs end honestly
instead of hanging the simulation.

**Dependencies:** `virtual-controller` uses `program-ir` (the only program
form it accepts), `kine` (motion), `station-model` (`Pose`), `glam`
(ADR-007). No new external dependency.

---

## M5 slice — program generation conventions — 2026-12-04

The Program panel builds rows (MoveJ/MoveL × target × predefined speed ×
predefined zone) and `openstation-app::program` turns them into a RAPID
module that goes through the real M1 toolchain (parse + check against the
station's target RobotWare, 6.10.01 by default, then lower) and runs on the
M4 virtual controller; the sampled trajectory drives the viewport robot.

Conventions encoded there:
- A robtarget is written in the frame of the work object its target is
  parented to (`\WObj:=<name>`, uframe = the object's world pose, oframe
  identity); frameless targets are written in world coordinates with the
  default `wobj0`.
- Orientation: the tool-less flange convention of
  `robot::flange_pose_for_target` (tool z against the target's +Z), so
  "Move to" in the jog panel and the generated program agree.
- confdata is computed by IK, seeded row to row from home; a row that IK
  cannot reach is written `[0, 0, 0, 0]` and fails at simulation time with
  the real reach error (generation never blocks on reachability).
- Identifiers are validated per kernel §2.3 (letter, then
  letters/digits/`_`, ≤ 32 chars); reserved-word and duplicate-name
  collisions are deliberately left to the parser/checker, whose
  diagnostics carry spans.
- The hook's `build_program`/`simulate` run the same pipeline headless;
  `simulate` drives the station robot to the run's final joints and keeps
  the report for the log/signal probes.

**Dependencies:** `openstation-app` now depends on `rapid-core`,
`program-ir` and `virtual-controller` — all workspace crates, no new
external dependency.

---

## M2 archive + M7 slice — `.ostation` files and transfer packages — 2026-12-04

Station persistence and the first restorable-backup slice, in one commit:

- **`.ostation` format 1** (`openstation-app::archive`): a single UTF-8
  JSON document, `{"format": "ostation", "version": 1.0, ...}` with
  `objects` (name/kind/pose/parent/mesh/display), `meshes` (flat `f64`
  positions + flat index triples), `targets`, `global_mode`, the `robot`
  (model name + base pose + joints — its link objects are *not* stored;
  the loader respawns them from the model), the `program` rows and the
  target RobotWare. Save→load→save is byte-identical (test), and a
  simulation run before saving equals one run after loading
  (`simulation_is_identical_across_the_archive`). Unknown `format`,
  bad `version`, and parts attached to robot links are refused with
  named-field errors, never a panic.
- **Own JSON, own SHA-256.** Rule 6 gates new top-level dependencies, so
  instead of serde/serde_json and a hash crate: `openstation-app::jsonio`
  (recursive-descent parser + writer, depth-capped, exact `f64`
  round-trip via shortest-representation formatting) and
  `backup::sha256` (FIPS 180-4, pinned by the NIST known-answer vectors
  in its tests). Precedent: the own PNG writer in `shot.rs`. If a future
  milestone needs general-purpose serialization, revisit with an ADR.
- **`backup` crate** (new, UI-agnostic): `package::create/verify/restore`
  — a package directory with `MANIFEST.sha256` (`<hex>  <relative path>`,
  sorted) and `PACKAGE.txt` label. `verify` names the first tampered
  file with expected/actual hashes; `restore` verifies first, stages to
  `<dest>.partial`, then renames, so a broken source never half-writes
  the destination. Manifest paths are confined (no `..`, no absolute, no
  backslash) against archive-traversal writes.
- **Transfer package ≠ RobotWare backup.** "Export package" writes
  `RAPID/TASK1/PROGMOD/<module>.mod` plus `station.ostation` under a
  manifest. The directory shape mirrors the controller convention so the
  `.mod` is easy to find, but `PACKAGE.txt` states explicitly that this
  is NOT a RobotWare `.backup` and cannot be restored from the
  FlexPendant; a real backup needs `BACKINFO`/system data we do not
  generate. Producing controller-loadable backups stays an open M7
  criterion.
- **UI**: toolbar "Save station" / "Export package"; dropping a
  `.ostation` file loads it (any other extension still imports as
  geometry). Loading resets the renderer's resident meshes
  (`SceneFrame::reset_meshes`) — mesh uploads are otherwise idempotent
  per index and stale geometry would survive a station swap.

**Dependencies:** `openstation-app` now also depends on `backup` — a
workspace crate; still no new external dependency.

---

## Reference log — motion realism (MoveC, corner zones, acceleration) — 2026-12-04

Verified from the manuals on file before implementing `kine::path` and the
executor's motion queue:

- **MoveC** (3HAC050917-001 rev AC §1.145, pp. 406–412): the TCP "is moved
  circularly at a constant programmed velocity"; the tool "is reoriented
  at a constant velocity from the orientation at the start position to
  the orientation at the destination point"; "the reorientation is
  performed relative to the circular path", so an orientation that is
  path-fixed at both ends stays path-fixed throughout (implemented as
  q(u) = R_axis(sweep·u)·slerp(q₀, R_axis(sweep)⁻¹q₁, u), which has
  exactly that property — a unit test pins it); "the orientation in the
  circle point is not reached. It is only used to distinguish between
  two possible directions of reorientation" (implemented: the slerp
  branch whose sampled orientation at the circle point lies nearer the
  programmed one wins); collinear points "result in a linear movement"
  (implemented + logged); minimum 0.1 mm between each pair of the three
  points (hard error); sweeps over 240° or a circle point outside 25–75%
  of the arc are what "Restrict placing of circle points" = Yes refuses —
  since that parameter's default is not stated, OpenStation executes them
  with a warning naming the parameter. `\Conc` (p. 407) and the fly-by
  note ("the subsequent instruction is executed some time before the
  robot has reached the programmed zone") document execution running
  ahead of motion — see A28.
- **zonedata** (same manual §3.102, pp. 1822–1827): a fly-by position
  "is never attained"; "a corner path is generated as soon as the edge
  of the corner zone is reached"; `pzone_tcp` is "the size (the radius)
  of the TCP zone in mm"; `pzone_ori`/`zone_ori` govern a separate,
  larger reorientation zone (not modeled yet — A27); "reduced corner
  zones" when points are close, details in the RAPID Overview manual
  (3HAC050947-001, not on file — A26 halving cap). Predefined table
  re-confirmed (z0 0.3 mm … z200 200 mm).
- **Maximum TCP acceleration** (PS IRB 4600 3HAC032885-001 rev AK §1.5.5
  p. 51): controlled motion at nominal load, IRB 4600-40/2.55: **49 m/s²**
  (table also gives 69–96 m/s² E-stop values; gravity included; higher
  possible below nominal load — QuickMove2). Stored on the model as
  `max_tcp_accel`; planners clamp to it.

### M4 assumptions, continued (A24–A28)

- **A24 — working planning accelerations.** The controller's QuickMove
  profile is load- and pose-dependent and not published. Planning uses
  TCP 15 m/s² (< the verified 49 m/s² maximum) and 20 rad/s²
  reorientation (`kine::path::{PLANNING_TCP_ACCEL, PLANNING_ORI_ACCEL}`).
  Upgrade path: AccSet support, then ramps identified from controller
  logs over RWS (M6).
- **A25 — axis accelerations.** Not published; each axis is modeled as
  ramping to its maximum speed in 0.25 s (`RobotModel::axis_accel`).
- **A26 — corner curve shape.** ABB documents where the corner starts
  (the zone-radius sphere) and that the position is never attained, not
  the curve itself. OpenStation uses a tangent-matched cubic Hermite
  between the zone entry and exit points, and caps the radius at half of
  each adjacent segment (the manual's "reduced corner zones" rule lives
  in the RAPID Overview manual, not on file; half-length is the safe
  geometric bound).
- **A27 — reorientation zone not modeled.** Orientation interpolates per
  segment and reaches each programmed via orientation at the corner
  apex; `pzone_ori`/`zone_ori` (which start reorientation earlier) are
  ignored for now.
  Replaced 2026-12-23 by A-M3-3: see "Wave 1 of the completion plan —
  2026-12-23", M3.
- **A28 — no prefetch.** Logic between zoned moves executes when the
  path reaches the junction (the queue flushes), not "some time before"
  as the documented look-ahead does. Zones on *joint* moves still run as
  stop points (A18 narrowed to joint moves only). Consequence: a Set
  between two zoned MoveLs lands at the corner time; on a real
  controller it can fire earlier.

Engine note: consecutive zoned `MoveL`/`MoveC` queue up (look-ahead cap
50) and plan as one blended path through `kine::path::plan_path`; any
instruction with an observable effect, a joint move, a tool change, a
`fine` zone or program end flushes the queue. The report now carries a
TCP trace (`RunReport::tcp_trace`) sampled with the trajectory.

App-layer note (same day): program rows carry `MoveKind`
(Joint/Linear/Circular{via}); generation refuses a MoveC whose circle
point and destination sit in different work objects (one `\WObj`
argument covers both robtargets, §1.145) with both names in the error.
`.ostation` stays **format 1** — rows gained `"kind"`
(`movej`/`movel`/`movec`) plus `"via"` for movec, additively; the loader
still accepts the pre-MoveC `"linear"` bool, and the id map remaps the
circle point like any target reference. `program::build_source` /
`simulate_source` expose the unchanged parse→check→lower→execute
pipeline for hand-written module text (the UI's RAPID tab); entry stays
`main`. Dev flag `--demo-sim [fraction]` (main.rs) exists solely so
smoke screenshots can verify the TCP-trace draw path headless.

---

## User decisions — 2026-12-04, third round

The user's direction, in summary: the roadmap need not always be followed;
adding standout features while OpenStation is being developed is always
encouraged; choose the best solutions for the gaps that were mentioned
and keep developing the software; a demo app does not mean fewer
features; use our own judgement to solve issues and build outstanding
features that make it better than RobotStudio or other rivals.

Recorded as standing policy:
- **Roadmap order is advisory from here on** (supersedes the hard rule 2
  gate for this project phase); milestone files remain the acceptance
  record, and every feature still lands with the full DoD gate.
- **Polish and differentiating features are in scope** without separate
  approval, provided domain facts stay verified-or-marked and the
  dependency gate (rule 6) still applies.
- Delegated: the choice of solution for the named gaps (zones, MoveC,
  acceleration, M2 close-out items).

---

## Setup-and-run scripts — provisioning strategy — 2026-12-04

User request: a cross-platform setup-and-run script. Decisions
(no new crate dependency; tooling only):

- **Three files, one command set.** `openstation.cmd` (launcher) +
  `scripts/openstation.ps1` (Windows PowerShell 5.1-compatible, ASCII) and
  `openstation.sh` (POSIX sh; hands over to the PowerShell script under Git
  Bash/MSYS/Cygwin). Commands: *(none)*, `setup`, `run`, `build`, `test`,
  `check`, `smoke`, `doctor`, `help`.
- **Verify by doing, not by guessing.** Readiness is decided by a *link
  probe*: a dependency-free hello-world built with the same cargo
  configuration as the real build. It replaces brittle detection of Visual
  Studio / cargo-config linkers, and reports a broken toolchain in seconds.
  A stamp in the build folder (target + `rustc -vV`) lets everyday commands
  skip the probe until the toolchain changes.
- **Windows linker routes** (ADR-005 made repeatable): Visual Studio Build
  Tools through winget (needs admin), or the no-admin kit — pinned xwin
  0.10.0 (archive and executable SHA-256 pinned in the script), `xwin
  splat` into `%LOCALAPPDATA%\xwin`, the toolchain's `rust-lld.exe` copied
  to `lld-link.exe`, and a `[target.x86_64-pc-windows-msvc]` table appended
  to the user-level cargo config (backup kept; an existing table the script
  did not write is never modified). The kit requires the GNU-hosted
  toolchain, as ADR-005 found.
- **Licenses are the user's to accept.** The Microsoft CRT/SDK license is
  shown with its link and the kit proceeds only after the user types
  `accept` or passes `--accept-microsoft-license`; `--yes` never implies
  it. The script passes no winget agreement-acceptance flags.
- **No silent toolchain downloads.** The scripts set `RUSTUP_AUTO_INSTALL=0`
  (verified on rustup 1.29.3: a missing pinned toolchain errors instead of
  downloading) and install the pinned toolchain explicitly in `setup`.
- **The app starts in `Documents/OpenStation`** (`OPENSTATION_WORKDIR`
  overrides): the app resolves save/export paths against its working
  folder, and user stations must not land in the source checkout.
- **OneDrive checkouts build into `%LOCALAPPDATA%\openstation-target`**
  unless `CARGO_TARGET_DIR` is set (sync churn; this project's own setup).
- Verified facts behind the pins: the rustup-init and xwin download URLs
  and hashes, the winget package id, xwin's CLI flags and license prompt,
  and the Linux build needing only a C toolchain (cargo tree + build.rs
  reading: wayland-sys `dlopen`, x11-dl tolerant of missing pkg-config).
- `// ASSUMPTION:` (marked in `openstation.sh`): the Linux **run-time
  library names** checked by `doctor` (libX11.so.6, libxkbcommon-x11.so.0,
  libwayland-client.so.0, libxkbcommon.so.0, libvulkan.so.1, libEGL.so.1)
  and the **apt/dnf/pacman package lists** come from the dependency tree
  and package indexes from memory, not from a run on a real Linux machine.
  They are advisory in `doctor` (never fail it). Remove this note when the
  Linux smoke job runs for real.

---

## User decisions — 2026-12-04, fourth round: the controller-backup loop

The user supplied two real cell backups (extracted folders and the `.tar`
files, kept private and git-ignored) and directed: do not stop until a
user can **(1) import those packages, (2) see the paths and targets in
the 3D environment, (3) edit them, (4) run the simulation on the virtual
controller, (5) create a backup of the new program ready to be downloaded
to the real controller** — as the bare minimum, to be surpassed.

Recorded consequences:

- **Scope change, charter boundary.** `docs/charter.md` put RobotWare
  backup production out of scope. The user's requirement (5) supersedes
  that, in this precise form: **OpenStation re-emits a backup it has
  read, with the edited RAPID module files replaced and every other byte
  unchanged.** It still never fabricates a backup (system identity,
  licenses, safety configuration, system parameters pass through
  uninterpreted). A `.tar` is patched in place; a folder is copied file
  for file. Export mirrors the import form.
- **Observed archive dialect** (both user archives; byte-level inspection
  of headers only): classic V7 tar — no `ustar` magic, type flag NUL for
  files and `5` for directories, numeric fields space-padded octal
  (size: digits then one space; checksum: 6 columns, NUL, space), a `./`
  root entry, forward-slash paths. `backup::tar` preserves each field's
  layout when it rewrites size and checksum, so an unedited export is
  byte-identical (verified on both archives).
- **Observed index** (`BACKINFO/backinfo.txt`, RW 6.10.01): `>>SYSTEM_ID:`,
  `>>PRODUCTS_ID:` (with `RobotWare Version:` and the option/robot lines),
  `>>HOME:`, `>>SYSPAR:`, one `>>TASKn: (NAME,,)` section per task listing
  `PROGMOD\Name.mod @ ` / `SYSMOD\Name.sys @ ` lines, `>>EOF:`. It carries
  no per-file checksum; nothing else in `BACKINFO` that we can read does.
- `// ASSUMPTION` **A29 — an edited backup restores.** That a controller
  restores a backup whose module text was changed is *not* verified from
  a manual on file (the Operating manual is not on file) nor on a real or
  virtual controller. Supporting evidence only: the index has no
  integrity data, and sys-params p. 35 restricts restores by RobotWare
  version, not by content. The app says so on export; the user's first
  restore should be on a virtual controller. Remove when verified.
- **Privacy** (standing): the samples stay out of git; tests use synthetic
  backups with invented names and values in the same layout; the system
  id is parsed but never logged or displayed.

## Task images, simulated inputs, programmed configurations — 2026-12-04

Status: accepted (no new crate, no new dependency). Second slice of the
controller-backup loop; delivers the "linking modules into a task image"
that ADR-006 point 5 deferred to M4.

- **Task image — `rapid_core::task`.** A task's modules are linked at the
  source level: their bodies are joined inside one synthetic module and a
  segment table maps every merged offset back to `(module, offset)`, so
  diagnostics, runtime errors and edits keep pointing into the user's own
  files. Why source level: check, lower and the virtual controller work
  on one module; a symbol-table linker across `ModuleIr`s would touch all
  three (a cross-crate refactor) for the same result.
  - The image is built in three passes — every module's type definitions,
    then data, then routines — because a module lists them in that order
    (kernel §9.2, verified in the M1 log, A8); appending whole bodies puts
    one module's data after another's routines. Each declaration's text,
    with the comments and `LOCAL`/`TASK` prefix above it, is copied
    verbatim; the split is lexical (`RECORD…ENDRECORD`, `ALIAS…;`,
    `VAR|PERS|CONST…;`, `PROC|FUNC|TRAP…END…`), so it does not depend on
    the parser's error recovery.
  - The image links; it does not judge a module's own layout. Per-module
    rules (declaration order, a global object named like its module) are
    checked by checking each module alone.
  - **Not modeled, reported instead of guessed:** `LOCAL` declarations
    with the same name in two modules show up as duplicates in the image;
    module attributes are dropped (they govern viewing/stepping rights,
    not execution); a global object named like *another* module is not
    detected.
- **Programmed configuration on `MoveJ` — VERIFIED** (3HAC050917-001 rev
  AC §1.54 `ConfJ`, pp. 158–159): configuration control is on by default,
  and then "the robot moves to the programmed position with configuration
  parameters equal or close to the given configuration parameters in the
  confdata". `kine::ik::solve_with_conf` therefore prefers the solution
  whose `confdata` equals the target's `robconf` (axes 4 and 6 are also
  tried one turn up and down, inside their limits) and the executor uses
  it for every `MoveJ`. This replaces the earlier "programmed confdata is
  not enforced" note for joint moves.
  - `// ASSUMPTION` **A31 — what "close" means.** The manual does not
    define the metric. When no solution matches exactly we take, in
    order: the same arm configuration (`cfx` and `cf1`) with the smallest
    axis-4/axis-6 quadrant difference, then the solution nearest the
    current posture — and the run says which one it used. Still subject
    to A17 (the `cfx` front/behind sign mapping).
  - **Not yet modeled:** the `ConfJ`/`ConfL` instructions themselves, and
    `ConfL` monitoring on linear and circular moves (§1.55, pp. 160–161:
    the robot takes the closest configuration and, with monitoring on —
    the default — the program stops if the programmed configuration will
    not be attained). Linear moves here follow the path continuously and
    do not compare the result with `robconf`; a pre-flight report is the
    planned place for that comparison.
- `// ASSUMPTION` **A30 — simulated inputs.** A real cell answers the
  program: an arc-established or clamp-closed input comes on some time
  after the output that asks for it. With no cell model, a wait on an
  input that nothing in the program drives would never end (the default
  stays that honest error). `ExecOptions::simulated_input_s = Some(t)`
  instead answers such a wait after `t` seconds by setting the signal to
  the awaited value; the event is flagged `simulated` in the I/O trace,
  logged, and noted once per run. This is a simulation convention, not a
  claim about any cell's timing: cycle times computed with it include an
  invented response time and are labeled so.
- **Execution marks.** The run report now carries, per executed motion,
  signal change and wait, the virtual start/end time and the source span
  (`ExecMark`). Purpose: a program pointer during playback and per-step
  statistics. No semantic content.
- **Static outline — `virtual_controller::inspect`.** Declared data with
  start values (evaluated by the engine's own initializer code) and, per
  routine, the motions, calls, signal changes and waits in source order
  with spans. Positional, not behavioral: a routine with jumps is flagged
  rather than interpreted.

## Imported cells — model, edits, export gates; A32; configuration evidence — 2026-12-04

Status: accepted (no new crate, no new dependency). Third slice of the
controller-backup loop: `openstation_app::imported`, a UI-free model of
one imported backup that the UI, the automation hook and the
`cell_report` example share.

- **What is placed in 3D.** Every `robtarget` and `wobj`/`tooldata` the
  task declares with a literal start value (the engine's own initializer
  evaluates it, `inspect::outline`), plus every motion argument written as
  an expression the engine can evaluate outside a routine (e.g. `Offs` on
  a literal target). World pose = work object (`uframe` ∘ `oframe`) ∘
  target; a work object moved by the robot (`robhold`) or with a
  programmed `ufprog` is shown but not edited. Circular moves are drawn
  with the same `kine::path` arc the executor runs; `MoveAbsJ` through FK.
- **Edits are text patches.** A target, work-object frame, speed or zone
  edit rewrites only the numeric literal(s) inside the declaration that
  changed (separator style and untouched components preserved), maps the
  patch back into the user's module through the task image, and rebuilds.
  An edit is refused when the value is not a literal aggregate or not
  finite, when a speed/zone name is neither predefined (sysdata) nor
  declared, or when the rebuilt program no longer builds (the patch is
  then rolled back). Undo restores the module text. Whole-module text
  edits (the RAPID tab) are kept even when they do not build — the
  diagnostics say why and export waits.
- **Export gates.** Export refuses when the build has errors or when an
  edited module has an error its original did not. It writes a plain-text
  change report next to the export (edits, verification, whether the
  program was simulated after the last edit, and the unverified points
  A29/A30/A32) — a report, not part of the backup.
- `// ASSUMPTION` **A32 — robot base = world.** Sys-params p. 811–812
  defines the robot's base frame (x, y, z in meters relative to the world
  frame) but not the configuration attribute names it is stored under in
  `MOC.cfg`, and the user's `MOC.cfg` (inspected locally, attribute names
  only) carries no base-frame attribute in its `ROBOT` section. Imported
  cells therefore put the base at the world origin and say so in the
  cell's notes. If a real cell has a moved base, every world pose shown
  is offset by it (relative motion and robot-frame IK are unaffected only
  when the work objects are calibrated in the same world). Remove when
  the attribute is verified and read.
- **A17 evidence from the user's two backups (counts only).** For each of
  the 1,046 literal targets, the IK solution nearest the programmed
  posture was compared with the programmed `robconf`: `cfx` agrees on
  all 1,046 (programmed values 0 and 1 both occur), so the front/behind
  sign mapping of A17 is consistent with real data — supporting, not
  verifying. All disagreements are in `cf1` (axis-1 quadrant): 222 in one
  backup (221 of them programmed one quadrant below the model), 1 in the
  other, plus 2 that differ only in `cf4`/`cf6`. The model's axis-1 angle
  is not near a quadrant boundary for most of them (< 1°: 38; 1–5°: 39;
  5–15°: 120; ≥ 15°: 25). Explanations not yet separable: a robot base
  rotated relative to world (A32), or `robconf` values left from before a
  work-object recalibration. Consequence: the preflight report shows
  "other arm configuration" for those targets instead of hiding them, and
  `MoveJ` falls back per A31. Neither backup contains `ConfJ`, `ConfL`,
  `SingArea`, `AccSet`, `VelSet` or `PathResol`, so controller defaults
  apply to both.
- **Cell UI (`ui/cell.rs`).** The cell is the single source of truth for
  its targets and work objects; the station holds only the robot, and
  the cell's geometry is drawn from the build (cached line vertices,
  rebuilt when the revision, selection or reach check changes). Runs go
  to a `std::thread` with an owned `SimJob` (no new dependency) and are
  polled each frame; the result carries its revision, so a run older
  than the latest edit is labeled stale. Playback rate defaults to the
  smallest of ×1…×200 that plays the cycle in about a minute. Clicks pick
  targets (9 px) before paths (5 px) before station objects. New flags
  `--open <path>` and `--select <target>` (verification shots).
- **Fix: egui discard passes.** egui 0.38 reruns a pass when a widget
  needs a sizing pass (a `Grid`'s first appearance) and drops the first
  pass's paint callbacks. The viewport handed its one-time mesh uploads
  to such a callback and the robot was never drawn after opening a
  backup. The viewport now skips building its frame when
  `Context::will_discard()` is true (egui's documented early-out).

## Run insights: closest approaches and speed — 2026-12-04

- **What is measured, from the simulation only.** Peak TCP speed; peak
  TCP speed in MoveL/MoveC; smallest |A5| in MoveL/MoveC; per axis the
  smallest distance to either limit of the robot model. All come from the
  virtual controller's samples (0.02 s), so they inherit its motion model
  (A20 joint-move timing, modeled accelerations), and the panel says so.
- **Wrist only in MoveL/MoveC.** A5 = 0 aligns axes 4 and 6 (the kine
  crate's wrist-singularity flag). Joint moves interpolate the axes
  directly and never solve the inverse kinematics along the way, so A5
  passing 0 in a joint move is not reported; in linear and circular moves
  the joints are solved from the TCP path all along. This is the
  kinematics of our simulator, not a statement about ABB's planner.
- **What counts as speed.** The first trace sample is the flange; the
  traced point jumps by the tool length at the first move and whenever
  the tool changes. A step is a speed only when both samples lie in one
  timed instruction, or across two back-to-back moves (no wait between)
  that name the same tool (RAPID names compared case-insensitively). The
  heat map draws other steps grey. Found on the sample: without this the
  "peak" was the tool length over one sample (≈15 000 mm/s).
- **The 5° highlight** is a display threshold chosen by OpenStation, not
  an ABB limit; the hint text says so.
- **Found on a real backup (local check, not committed):** from the
  all-zero start pose a program whose first move is a MoveL crawls out of
  the wrist singularity in our planner (≈17 mm/s for ≈140 s of a 292 s
  cycle). The simulated cycle time therefore depends on the start pose;
  documented in USER_GUIDE ("jog to where the real robot starts").
- **`ui::Startup`** bundles the startup flags (was six positional
  arguments); new dev flag `--speed-colors`.
- **Slow moves (part 2).** The planner (`kine::path`) stretches a whole
  linked chain uniformly when any sample would exceed an axis speed
  limit; the engine only logs the factor. Rather than widen the
  virtual-controller API, the app measures each MoveL/MoveC against its
  speed data: least time = max(path length / v_tcp, flange rotation /
  v_ori), both × override as the engine applies them; path length from
  the motion steps of the trace, rotation from FK at the move's ends.
  Flagged when the run took > 2× that and ≥ 0.5 s longer — OpenStation's
  thresholds, chosen to leave out acceleration-bound short stop-point
  moves (labeled in the UI, not ABB values). Speed data is the static
  value (`inspect` operand value); moves whose speed is a routine
  parameter are skipped. The engine, too, times a move from its speed
  argument alone (`exec.rs`, speed and override), so the two agree.
- **Warm start.** `RunSettings::warm_start` runs the entry once and
  measures a second run from its final joints; if the first run stops
  with an error, the measured run starts from the given joints and says
  so (`RunStart::FirstRunFailed`). Default stays "robot's pose now" (what
  the user sees is what runs). Local evidence on the user's backup #2:
  cold 292.2 s with one move flagged (140.0 s vs 7.8 s allowed); warm
  152.2 s, nothing flagged, A5 never nearer 0° than 48.6° in MoveL/MoveC.
  Backup #1: nothing flagged either way (3001.6 s cold, 2998.5 s warm).

## I/O check against EIO.cfg; A33, A34 — 2026-12-04

- **`backup::cfg`** reads a controller configuration file read-only:
  domain from the header, type sections, instances as attribute lists.
  No new dependency.
- `// ASSUMPTION` **A33 — `.cfg` syntax.** The system-parameters manual
  on file (3HAC050948-001) names the files and the I/O signal fields
  (name, signal type; p. 321–322) but its extracted text does not spell
  out the file syntax. The reader follows the layout both of the user's
  RW 6.10.01 backups contain (checked locally with every value masked):
  header `EIO:CFG_1.0:6:1::`, `#` comments, `TYPE:` lines at column 0,
  indented `-Attribute value` instances (quoted or bare values, bare
  flags such as `-Invert`), `\` continuations, blank lines between
  instances. Lines that fit none of that are counted, never guessed at,
  and the cell notes say how many. Both real files read with none left
  over. Retire when the manual's syntax section is on file.
- `// ASSUMPTION` **A34 — the signal type each instruction takes.**
  `Set`, `Reset`, `InvertDO`, `WaitDO` take a digital output and
  `WaitDI` a digital input. Their syntax is verified (M1 signal
  instructions, above); the argument data types (`signaldo` /
  `signaldi`) are read from the instruction names. The I/O tab labels a
  type mismatch with "assumption A34". Retire with the data-type lines
  of 3HAC050917-001.
- **What is checked.** Each signal instruction the simulator runs, by
  name (case-insensitive, sysparam p. 321) against `EIO_SIGNAL`: missing
  from EIO.cfg, or another type than the instruction takes. Signals
  read in expressions or used by other instructions (`SetDO`,
  `PulseDO`, …, lowered as calls today) are not checked; the tab says
  which instructions are. Without an EIO.cfg nothing is checked, and the
  tab says so.
- **I/O tab.** One row per configured signal (type, device, which
  instructions use it, "not used") plus the program's signals EIO.cfg
  lacks; "Now" is the last run's value at the playback time, inputs the
  simulator answered marked as such (A30). Problems link to the RAPID
  tab. Dev flag `--tab <run|edit|rapid|io|export>`.
- **Fix: narrow windows.** At 640 px (a disconnected desktop session
  clamps windows to that) the right panel overlapped the 3D view. Cause:
  egui anchors a right panel where its previous width put it, then widens
  it to fit its content (the I/O grid) past the window's edge. The
  right panel now scrolls both ways inside its width; both side panels
  are capped at a share of the window (28 % / 42 %, ≥ 160 px); the
  status line truncates and shows the drop hint only from 1100 px.
  Verified by logging the panel rects (removed) and screenshots.

## Exact-CAD STEP reader (ADR-010 decision 1); reference log — STEP entities; A35 — 2026-12-04

Design:
- **Our own reader, no new dependency** (ADR-010: candidate crates are
  code to evaluate, not to depend on). `station_model::step::part21`
  parses the exchange structure; `station_model::step` maps the B-rep
  subset to display geometry plus exact features. `station-model` owns
  it because it is "station data model, persistence" (architecture.md)
  and import already lives there; no crate boundary moves.
- **Subset.** Surfaces PLANE, CYLINDRICAL_SURFACE, CONICAL_SURFACE,
  SPHERICAL_SURFACE, TOROIDAL_SURFACE; curves LINE, CIRCLE, ELLIPSE, and
  SURFACE_CURVE / SEAM_CURVE / TRIMMED_CURVE unwrapped to their 3D curve;
  faces (ADVANCED_FACE, FACE_SURFACE) of every CLOSED_SHELL and
  OPEN_SHELL in the file, whatever refers to them (solids, voids,
  surface models), each face once; units from GLOBAL_UNIT_ASSIGNED_CONTEXT (SI
  prefixes, CONVERSION_BASED_UNIT). Anything else — B-spline surfaces
  and curves above all — makes the face be **skipped and listed**, never
  approximated. Assembly transforms (ITEM_DEFINED_TRANSFORMATION,
  MAPPED_ITEM) are not applied; a note says so.
- **Tessellation, per face, in (u, v)**: unwrap the periodic parameter,
  triangulate with ear clipping (holes bridged), flip interior edges
  toward Delaunay **in the surface's metric** (u scaled by the radius),
  then split interior edges longer than the chord-tolerance step; lift
  onto the surface; orient each triangle along the face's outward
  normal (σu × σv × same_sense). Boundary edges are sampled once per
  EDGE_CURVE and never split, so neighbouring faces share vertices and
  the part is watertight. Found on the first screenshot: without the
  flips, ear-clipping fans on a hole wall were split again and again
  (one Ø30 × 10 mm wall: 78 → 25 180 triangles; the plate 101 060); with
  them each wall is a 78-triangle strip and the plate 652.
- **OpenStation's numbers, not the standard's:** chord tolerance
  0.05 mm, angular step clamped to 2°–10°, 12 refinement passes, a flip
  budget of n·(16 + min(n, 2048)).
- **Exact features.** Every CIRCLE an edge uses becomes a
  `CircleFeature` (f64 centre, unit axis, radius, swept angle), deduped
  geometrically. The Circle-centre snap picks, on the clicked part, the
  circle whose plane contains the hit (tolerance 0.01 mm + 1e-6·|p|),
  nearest by rim distance, and returns its centre **unrounded**
  (E2E SC-M2-03 compares bit-for-bit). Tool Z = −(axis facing the
  clicked face's normal), as for the other snaps.
- **`.ostation`** gains optional per-mesh `outline` and `circles`; files
  without them load unchanged, so the archive version stays 1. Found
  while testing: loading renumbers object ids densely (by design since
  the archive's first version — parents are remapped), so a station
  saved after adding a part is byte-identical only from its first
  reload on; the test checks that fixed point and the part's data.

Reference log (research subagent, 2026-12-04; labels as it gave them:
[V] verbatim from the page, [S] the fetch tool's summary, [U]
unconfirmed):
- SMRL Part 42, geometry schema —
  https://www.steptools.com/stds/smrl/data/resource_docs/geometric_and_topological_representation/sys/4_schema.htm
  - [V] circle λ(u) = C + R(cos(u)x + sin(u)y), radius > 0; ellipse
    implicit form with semi_axis_1 and semi_axis_2 (the printed
    parametrisation repeats R1, read as a typo for R2 [U]).
  - [V] axis2_placement_3d: axis is the local Z; ref_direction gives the
    local X by projection; [V] first_proj_axis / build_axes
    (https://www.steptools.com/stds/stp_aim/html/t_first_proj_axis.html):
    default X is (1,0,0) projected, or (0,1,0) when Z is ±X; default Z
    (0,0,1).
  - [V] "The geometric direction of a curve is the direction of
    increasing parameter value"; angles in the current plane-angle unit.
  - [S] plane, cylinder, cone, sphere and torus parametric forms and
    normals (cylinder normal away from the axis; cone normal sign flips
    where R + v·tan α < 0; torus normal away from the nearest point of
    the major circle).
- SMRL Part 42, topology schema —
  https://www.steptools.com/stds/smrl/data/resource_docs/geometric_and_topological_representation/sys/5_schema.htm
  - [V] edge_curve same_sense "a logical flag which indicates whether
    (TRUE), or not (FALSE)" — the rest of the sentence was not read.
  - [S] face_bound orientation TRUE: the loop keeps its sense; loops run
    counter-clockwise seen with the face normal toward the viewer;
    face_surface same_sense TRUE: surface normal agrees with the face.
  - [V] open_shell (cfs_faces) and shell_based_surface_model
    (sbsm_boundary) attributes, from the STEP Tools AIM pages
    (https://www.steptools.com/stds/stp_aim/html/).
- Part 21 — https://en.wikipedia.org/wiki/ISO_10303-21 and
  https://www.steptools.com/stds/step/ : [V] `#n` instance names, `$`
  unset, `*` derived, `.ENUM.`, quoted strings, parenthesised lists,
  complex instances, the HEADER entities and section keywords.
- ADVANCED_FACE was not found in what was read.

- `// ASSUMPTION` **A35 — STEP conventions read only in summary, and the
  sample's layout.** (1) The loop convention: a face lies to the left
  of its bounds seen from the face's front, and face_bound orientation
  FALSE reverses a loop; (2) ADVANCED_FACE same_sense as for
  face_surface; (3) the surface forms and normals above ([S]); (4) Part
  21 details not found on any fetched page: `''` as the apostrophe
  escape inside strings and `/* … */` comments; (5) the product and
  context entities `step::sample` writes, modelled on common exporter
  output. Evidence so far: the synthetic plate in three hole styles,
  inch units, cones, tori and sphere caps read watertight with outward
  normals (tests). Retire when the ISO text of these clauses is on file
  **and** a part exported by a commercial CAD system (the user's, or a
  public sample with a known licence) imports watertight, outward and
  with its holes at the CAD's coordinates.
  Updated 2026-12-23: the edge sense (`edge_curve` same_sense; the code
  of `Reader::edge` marked it "ASSUMPTION (A35)", and the reference log
  above read only part of its sentence) is now taken from ISO 10303-42
  5.5.5, and the code quotes it there. The rest of A35 stands. See "Wave
  1 of the completion plan — 2026-12-23", M2.

## CAD holes in an opened backup — 2026-12-04

- **What.** With a backup open, a STEP part dropped into the station is
  an ordinary station object; `openstation_app::holes` compares every
  cell target that has a world pose with the world circles of the
  visible parts (`Station::world_circles`) and keeps each target's best
  relation: on a centre, near a centre, or on a rim. Recomputed per frame
  (targets × circles; parts move without the program changing).
- **Tolerances — OpenStation's choices, labeled in the UI, not ABB
  values.** On a centre ≤ 0.01 mm (positions are written with five
  decimals, so a snapped target lands far inside). Near = within ±0.5 mm
  of the hole's plane and inside half the radius: where a pierce point
  meant for the centre sits, while rim and lead-in points lie farther
  out. Rim = in the plane and within 0.5 mm of the radius. A target more
  than 0.5 mm off the plane (an approach point above the hole) is not
  compared. Ranking: on a centre, then near (nearer first), then rim
  (smaller offset first).
- **Snapping moves the position only.** The hole's axis need not be the
  tool's axis (torches are often tilted on purpose), so the orientation
  literal is never touched; `ImportedCell::move_targets_to` converts each
  world point into the target's work object (first use) and patches only
  the position, all targets in one edit (one undo step), refusing
  non-literal targets and unplaceable work objects without changing
  anything. Whether a controller accepts the edited backup stays A29.
- **Hidden parts are left out** of the check, so hiding is the way to
  compare against one part of several.
- **No hook change.** SC-M7-03 drives the same `AppState` functions the
  Edit tab calls and observes through `EntityPose` and the exported
  files, like SC-M2-03; `automation-api` (ADR-002) stays as it is.

## Configuration chooser; station targets editable; programmed path — 2026-12-04

Status: accepted (no new crate, no new dependency). Answers the user's
questions on how to move the targets or choose the robot's configuration
at a specific target, and why the path was not shown in the station.

- **Configuration options at a target** (`ImportedCell::conf_options`).
  Every in-limit inverse-kinematics solution at the target's pose (tool
  of its first use, robot base = world per A32), each with its `confdata`
  from `kine::ik::conf_data` (A17). Axes 4 and 6 of the IRB 4600 turn
  more than once around, so each solution is also listed one whole turn
  up and down where the limits allow ("whole-turn variants", hidden by
  default). Per option: programmed or not, the axis nearest a limit, and
  the largest single-axis change from the previous point (the move
  before the target's first use, in the same routine).
- **Which option the program uses.** "MoveJ uses this" is
  `solve_with_conf` (§1.54 verified; A31 for "close"). For a target
  reached by MoveL or MoveC, "arrives here" follows that move from the
  previous point's own solution in steps of 5 mm / 2° with
  `kine::path::Segment`'s interpolation (what the executor runs), keeping
  the branch nearest the previous step. The step sizes are OpenStation's
  choice, small enough that consecutive solutions stay on one branch away
  from singularities. When it arrives in a configuration other than the
  programmed one, the Edit tab says so, in two levels:
  - **a note** when the arm configuration (`cfx`) is the same and the
    axis-1/4/6 quadrants differ by one at most. Evidence (counts only,
    local probe, not committed): on the larger of the user's two
    backups — a program that runs on the real robot — 149 of 686
    linear-approach targets arrive that way (Δ`cf1` = +1: 35; Δ`cf1`,
    Δ`cf4`, Δ`cf6` = +1, +1, −1: 114), on the smaller 1 of 31 (Δ`cf6`
    = −1). Either a controller tolerates that, or the model's base or
    frames differ from the cell (A32); flagging them as stops would be
    149 false alarms on a working program.
  - **a warning** otherwise, citing §1.55 (`ConfL` monitoring on by
    default: a controller stops when the programmed configuration will
    not be attained; decisions.md "MoveJ honors the programmed
    configuration").
  Both say the tolerance a controller applies is **not modeled**.
- **Writing a choice** (`ImportedCell::set_target_conf`) patches only the
  robconf aggregate (`[cf1,cf4,cf6,cfx]`, path 2 of the robtarget
  literal, separator style kept), one undo step, logged in the change
  report. The written values are the model's: on the larger of the user's two
  backups 222 targets disagree with the model in `cf1` (A17 evidence
  above), so a value written there inherits that open question; the
  chooser's hint names A32.
- **Thresholds, OpenStation's, labeled in the UI:** A5 within 10° of 0
  (wrist singularity) and an axis within 10° of its limit are flagged.
- **Quadrant numbers at a boundary (kine).** `ik::quadrant` now counts an
  angle within 1e-9 quadrant (≈ 1e-7°) below a boundary as on it. A tool
  pointing straight down has axis 4 at exactly 0°, and −1e-12 of
  floating-point noise made that quadrant −1: the chooser offered
  `cf4 = −1`, and once written the reach check could disagree with it.
  Re-running `cell_report --conf-analysis` on both real backups gives the
  same counts as before (774 / 222 and 49 / 2 / 1).
- **Station targets are editable after placing.**
  `Station::set_target_world_pose` re-expresses a world pose in the
  target's work object (it stays parented). The jog panel's selected
  target gets world position/rotation fields and nudges; the hook's
  `SetEntityPose` now also accepts a station target by name (no API
  change, ADR-002). Editing a target drops the last run's trace so the
  only path drawn is the current one. Station targets still have no
  stored configuration: the generated program computes it by IK, chained
  row to row (program.rs), so the chooser is for imported cells only.
- **The station program's path is drawn before any run**: from the
  robot's flange through each row's target, MoveC along the executor's
  arc. A joint move is drawn as a straight line, as in imported cells: it
  says where the move goes, not the TCP's real curve (the trace after a
  run shows that).
- **UI fixes found on the way.** The side panel's scroll area scrolls
  both ways, and egui widens a `Ui` to its widest child, so the pose
  editor's 422 px grid (row labels beside three fields) pushed every
  later label past the panel's edge and hid the Z field at the default
  width. Labels now sit above the fields, the content is capped at the
  visible width, and the station panel defaults to 340 px. New flag
  `--sample-cell` opens the synthetic sample backup (verification shots).

## ADR-011: direct manipulation and the editing shell — 2026-12-05

Status: accepted. One new dependency (`rfd`). Answers the user's request
for a more modern, industry-ready and less messy UI, as 3D objects still
could not be moved easily by dragging them or by choosing a rotation or
scaling mode (user granted autonomy over the approach the same day).

- **Transform gizmo, math in `viewport::gizmo` (UI-agnostic).** Move
  (axis arrows, plane squares, view-plane centre), Rotate (three axis rings
  with front/back halves, a view ring) and Scale (axis boxes, uniform
  centre). Screen-constant size (96 px axes). Drags: along an axis = the
  closest point between the pick ray and the axis line; in a plane = the
  ray–plane hit; rotate = the accumulated signed angle of ring-plane hits,
  falling back to the screen tangent when the ring is seen edge-on
  (|n·view| < 0.17); scale = parameter ratio along the axis (floored at
  0.2 of the axis length) or screen-distance ratio for uniform, clamped to
  [0.001, 1000]. Steps (10 mm, 15°, 0.1) when snapping is on; holding Ctrl
  inverts it. World or Local axes (X); Scale always uses the object's own.
  9 unit tests.
- **What a drag changes** (`openstation_app::transform`). Station parts and
  station targets move live and are recorded once on release. A backup's
  target or work object is previewed as a ghost and patched once on
  release through the existing minimal text patches
  (`ImportedCell::set_target_world`, `set_frame_user`), so the RAPID text,
  the build check and the rollback rule are the same as the Properties
  editor's. Refused with a reason: robot links (placed by the robot's
  setup), a target whose value is not a literal, a work object held by the
  robot, scaling anything but a part/fixture/obstacle with a mesh.
- **Scale is baked** into a new mesh (`Mesh::scaled`; meshes are
  append-only so undo swaps the mesh id back). Exact CAD circles survive
  uniform scaling and scaling that keeps their plane round
  (`CircleFeature::scaled`); others are dropped and the status says how
  many no longer snap. A pose carries no scale (`Pose` stays rigid; robot
  kinematics and RAPID frames have none).
- **One undo history** (`openstation_app::journal`). Every station edit
  (move, rotate, scale, import, place target, delete) records its inverse
  step; undo applies it and records the redo. A backup's own text history
  (`ImportedCell::undo/redo`, now with redo) is interleaved as
  `CellUndo`/`CellRedo` entries kept in step with the cell's depth each
  frame, so Ctrl+Z walks back through both in the order they happened.
  Number-field drags fold into one entry until the mouse button comes up.
  Capped at 500 entries. Deleting a target that program rows use is
  refused (the rows would dangle).
- **Shell.** Menu bar (File, Edit, View, Tools, Simulation, Help), a tool
  bar (Select Q / Move W / Rotate E / Scale R / Place target T, World/Local,
  Snap and its steps, Undo/Redo, views, Fit, Run), a status bar (message,
  selection, tool · space, snap chip), a Browser on the left (backup:
  Program / Station tabs; station: robot, parts, work objects, targets with
  visibility and context menus) and Properties on the right (placement,
  size and scale with unit presets, display; target frame and editor).
  Every menu item, button and key goes through one `run_command`. The
  shortcuts window (F1) lists the same table the key handler uses, so it
  cannot drift. Camera: left-drag orbits, right/middle/Shift-drag pans,
  the wheel zooms toward the pointer (`Camera::zoom_at`); an axis triad
  in the corner snaps to Front/Right/Top. Dark theme with one accent.
- **New dependency `rfd = "0.18"`** (MIT): native Open/Save/folder dialogs
  (Win32 IFileDialog, macOS NSOpenPanel, XDG portal on Linux); egui has
  none, and typing paths was the only way to open a backup. Pure Rust
  bindings to the OS dialogs; default features. Cargo.lock gains two
  packages (`rfd`, `objc2-uniform-type-identifiers`); everything else it
  uses is already in the tree through eframe/winit. Linux runs need an XDG
  desktop portal — **[UNVERIFIED]** (no Linux machine; same as CI).
- **Fonts.** The default egui font has no arrows (→, ▶): user-facing
  strings that used "→" (the backup change report and edit log) now say
  "to". Found in the screenshots, not assumed.
- **Verification without a person at the mouse.** `--demo-drag` feeds real
  pointer events through eframe's `raw_input_hook` (hover, press on a
  handle, 12 moves, release) before a `--smoke-shot`, so the screenshot
  shows the whole mouse path working; used for Move, Rotate, Scale on a
  station part and Move on a backup target. Interactive use by a person
  is the user's to confirm.

## Auto-configure a routine — 2026-12-05

Status: accepted (no new crate, no new dependency). The user approved the
next parts (dragging targets, auto-configure with a preview, SAT parts).
This is OpenStation's own design, not a copy of any vendor's "auto
configuration" command: it only writes what the preview lists, and only
the rows the user keeps.

- **The walk** (`ImportedCell::auto_configure(routine, seed)`). The
  routine's moves are taken in written order, the way the robot executes
  them. A MoveJ puts the robot in its programmed configuration
  (`solve_with_conf`, A31 for "closest"). A MoveL or MoveC is followed from
  the robot's current axes in 5 mm / 2° steps, keeping the nearest branch
  (`follow_path`, as in the configuration chooser). Its start pose is the
  current tool's TCP at those axes (forward kinematics), so a tool change
  between moves is handled. A MoveAbsJ continues the walk from its written
  axes (`CellMove::joints`, new) when they are known before the program
  runs. A destination or tool known only at run time, or a stationary
  tool, restarts the walk. A routine that starts with a MoveL has no known
  start (it depends on the caller) and that move is listed as skipped.
  Branches and loops are not followed. Compared with the chooser, which
  starts each target from the previous point's own solution, the walk
  chains each arrival into the next move.
- **Rows.** One per target whose arrival differs from the written
  `robconf` (in order of first arrival), classed as: another arm
  configuration (`cfx`), another axis-1 quadrant (`cf1`), wrist quadrants
  only (`cf4`/`cf6`), or not whole numbers. A row is **blocked** (not
  writable) when the routine reaches the target in different
  configurations, when a MoveJ of the routine also goes to it (MoveJ goes to
  the written configuration: changing it would move that MoveJ), or when the
  configuration is not written as a literal.
- **Pre-selection is OpenStation's choice**, stated in the UI. A row is
  pre-selected when nothing blocks it, it changes the arm configuration
  or the axis-1 quadrant, no other routine uses the target, and the model
  can put the robot in the *written* configuration at that pose. If the
  model cannot, the written value is not just "another branch" by the
  model's account, and the model itself may be what is off (A32: base
  frame not read from MOC). Wrist-only rows are listed, never
  pre-selected (the chooser treats them as a note: the 2026-12-04 entry).
- **Write** (`ImportedCell::set_target_confs`) patches only each target's
  robconf aggregate, all rows in **one undo step**. It skips rows already
  equal to the written value, and is logged per target in the change
  report. `set_target_conf` (the chooser's Use) now goes through it.
- **UI.** Tools ▸ Auto-configure routine (Ctrl+K), or the "Auto-configure
  <routine>" section under the routine's Shift block in Properties.
  Preview first. The summary counts moves followed, those ending at
  declared targets, and those arriving as written. Each row's name selects
  the arriving move. The model warning and skipped moves (with reasons)
  are shown. Select suggested / all / none, then Write N. The preview is
  recomputed after every edit while open.
- **Evidence on the user's backups (counts only, `cell_report --auto-conf`,
  local, not committed).**
  - Larger backup: 26 routines, 730 MoveL/MoveC followed, all to declared
    targets, 581 arriving as written. All **149** proposals are an axis-1
    quadrant where the model *cannot* stand in the written configuration,
    so **none is pre-selected**. 25 of 122 MoveJ cannot match their
    written configuration exactly. The 149 are the same targets the
    chooser's note found (2026-12-04 entry: Δ`cf1` = +1).
  - Smaller backup: 31 followed, 30 as written, 1 wrist-only proposal, and
    9 MoveL skipped as the first motion of a routine.
  - Both backups run on the real robot as written, so OpenStation
    proposing nothing to write on them is the right outcome. The
    consistent `cf1` offset on the larger one is the strongest evidence yet
    for A32. The user has been asked whether the robot base is rotated or
    offset.
- **UI fix found on the way.** A scroll area inside the side panel's
  scroll area sized itself from the panel's *visible* remainder and
  collapsed to egui's 64 px minimum near the bottom of a long panel (the
  rows list was cut). Every fixed-height inner list now sets
  `min_scrolled_height` to its `max_height`: auto-configure rows, Run-tab
  routine times and log, export report, browser target rows, station
  program log, RAPID editor, generated source.

## Exact-CAD SAT reader (ADR-010 decision 2); reference log — SAT 7.0; A36 — 2026-12-05

Status: accepted (no new crate, no new dependency). The user made it
conditional: skip SAT if reading or editing it needs a licence.

- **Licence check.** The public chapter (below) says of ACIS save files:
  "These files have an open format so that external applications, even
  those not based on ACIS, can have access to the ACIS geometric model."
  Its extracted text has no copyright, licence or permission notice
  (searched). ADR-010's research found no term restricting an independent
  reader either (still [UNVERIFIED] there). Conclusion: **reading needs no
  licence, as far as found.** OpenStation only **reads** SAT. It writes
  no SAT: a SAT part is edited as a station object (placement, scale) like
  any other part. "ACIS" and "SAT" are used only to name the format.
- **Design.** `station_model::sat`, our own reader, beside
  `station_model::step`. It shares STEP's face tessellation and part
  assembly. The STEP module now exposes, inside the crate only, its
  surface and curve types, `tessellate`, `sample_edge` and `assemble`.
  STEP's behaviour is unchanged: its tests pass as before. No crate
  boundary moves. `import::Format::Sat` (`.sat`) feeds the same importer
  path: the File menu, drag-drop, `--open`, and Circle-centre snapping.
- **Subset.** Faces on `plane-surface` and on circular `cone-surface`
  (cylinders and cones), bounded by `straight-curve` and `ellipse-curve`
  (circles become exact `CircleFeature`s), plus degenerate edges (a cone
  apex). Bodies, lumps, shells, faces, loops and coedges are walked along
  their `next` chains. Each chain has a guard, so a broken file cannot
  loop forever. A body transform is applied; a mirroring or shearing one
  is refused for that body. Units come from the header (an unstated unit
  is taken as millimetres, with a note). Anything else is **skipped and
  listed with its reason, never approximated**: spheres and tori (their
  layout is not in the chapter), splines, elliptical cones, other curves.
  Only versions 700–799 are read. Others are refused with a message
  suggesting SAT 7.0 or STEP, because their layouts were not checked
  (ACIS changed the format with each release).
- **Every face is checked**: its boundary must lie on the surface as read,
  within max(0.001 mm, 1e-6 × size), or the face is skipped and the
  distance reported. This is the guard on A36.

Reference log — "SAT Format 7.0", Chapter 2 "SAT Save File Format" (2001,
hosted by a third party at https://paulbourke.net/dataformats/sat/sat.pdf;
downloaded 2026-12-05 into an isolated folder and its text extracted
locally). Verified from that text:
- The header's three lines:
  - version, record count (0 means an end marker is needed), body count,
    history flag;
  - product, ACIS version and date as counted strings;
  - millimetres per unit (≤ 0 = unknown), then resabs and resnor.
- Records:
  - an optional `-n` sequence number, then the type identifier (derived
    names joined by `-`, leaf first, e.g. `plane-surface`), then the data;
  - `#` ends a record; `$n` is a pointer and `$-1` is null;
  - `@n` counted strings (7.0), and `{ … }` subtypes with `ref n`;
  - since 7.0, an entity-ID integer follows the attribute pointer;
  - `End-of-ACIS-data`, and history-section markers.
- The worked example's layouts:
  - topology: `body`, `lump`, `shell`, `face` (sense `forward`/`reversed`,
    `single`/`double`), `loop`, `coedge`, `edge`, `vertex`, `point`;
  - geometry: `plane-surface` (root, normal, u direction, `forward_v`,
    ranges) and `ellipse-curve` (centre, normal, major axis, ratio, range);
  - `transform`: nine rotation numbers row by row, translation, scale and
    three flags. The example maps local z to world y with rows
    (1,0,0), (0,0,−1), (0,1,0) and translation (0,10,0), which fixes the
    row-vector order.
- `cone::restore_data`: the base ellipse, the sine and cosine of the
  half-angle, the u scale (since 4.0), the sense, and the surface ranges.
  A range end is `I` (infinite) or `F` and a value.
- Not in the chapter, and therefore not read: the meaning of most class
  fields, which it leaves to the non-public ACIS class reference, and the
  sphere, torus and spline layouts.

- `// ASSUMPTION` **A36 — SAT fields the chapter does not settle, and the
  AutoCAD dialect.**
  1. Files AutoCAD writes as version 700 carry one more pointer before
     each non-attribute entity's data, and edges carry their parameters
     and a convexity string. This was observed from the token patterns of
     the user's file only (counts and shapes, no values). Topology fields
     are therefore read as the **last** pointers before the first word,
     which fits both layouts.
  2. `straight-curve` is a root point, a direction and a range.
  3. An ellipse's minor axis is normal × major, scaled by the ratio.
  4. A cone's normal points away from its axis when the cosine is
     positive, and the radius grows along the normal when sine and cosine
     share a sign. A cone face that fits only mirrored is read mirrored,
     with a note.
  5. A transform is applied as (p · R) · scale + t.

  **Evidence:**
  - The synthetic plate reads closed, consistently oriented, outward and
    with bit-exact circles in three record layouts, including AutoCAD's.
    It reads the same way under inch units and the chapter's transform.
  - The user's real AutoCAD part (private, not committed; counts only):
    14 of 14 faces read, none skipped, 16 exact full circles (8 holes ×
    2 rims), every mesh edge used once in each direction, positive volume
    (outward normals), 41 ms to read. It shows in the app as exact CAD
    (screenshot kept locally).

  **Retire A36 when** a SAT 7.x file from a second writer (or the ACIS
  class reference for these fields) agrees. Until then, the per-face
  boundary check turns any mismatch into a listed, skipped face rather
  than a wrong shape.

## Shell conveniences: Open recent, right-click menu, hover — 2026-12-05

Status: accepted (no new crate, no new dependency). This follows the
user's request to make it industry-ready software, with no need to ask for
permission, and builds on ADR-011's shell.

- **Open recent** (`openstation_app::recent`). It keeps the last 10
  paths, newest first, without duplicates (compared without case on
  Windows), stored as absolute paths. A path is added when a backup or
  station opens, a station is saved, or a part is imported. The Sample
  cell is not added: it is not a file of the user's.
  - **Storage.** A plain UTF-8 text file, one path per line, in the
    platform's per-user settings folder: `%APPDATA%\OpenStation\recent.txt`,
    `~/Library/Application Support/OpenStation/recent.txt`, or
    `$XDG_CONFIG_HOME/openstation/recent.txt` (else
    `~/.config/openstation/recent.txt`). It is written to a temporary file
    first, then renamed. Paths are read from `std::env`; no crate such as
    `dirs` is needed for three variables.
  - **Errors.** A store that cannot be written leaves the list in memory
    and says so in the status line. Unreadable lines are ignored.
  - **Verification runs** (`--smoke`, `--smoke-shot`) keep the list in
    memory, so tests and screenshots never change the user's list.
  - A path is user data. It stays on the user's machine and is never
    logged, so samples' private names never reach the repo.
- **Right-click in the 3D view.**
  - A click without a drag selects what is under the pointer, exactly as
    a left click would. Then egui's `context_menu` opens; a right-drag
    still pans.
  - Its entries are the commands the menus and shortcuts already run
    (`run_command`), shown with their shortcuts, so each action has one
    code path.
  - Hide, Show only this and Show everything are `AppState::{hide_object,
    show_only, show_all}`, which are unit-tested. Show only keeps the
    robot, its links, the tool and work objects: hiding the robot is a
    Browser tick box away. Visibility is a view setting and is not
    recorded in the undo history (as with the Browser's tick boxes).
- **Hover highlight.** Picking runs again only when the pointer moves, and
  not during drags. A hovered part is tinted toward light blue, and a
  station target is shown larger. The name label is not drawn for the
  selection, which the status bar already names.
- **Verification.** `--demo-menu context|recent|hover|hide` drives real
  pointer events through eframe's input hook at places the UI reports as
  it lays itself out. It waits a fixed 0.6 s of egui time for menus to
  fade in before the screenshot. These are screenshots, not E2E
  scenarios (roadmap: "Still unmapped").

## Programming from scratch: new station, paths, shapes, paths from part edges — 2026-12-07

Status: accepted (no new crate, no new dependency). This follows the
user's 2026-12-07 request: shapes, moving and aligning in the Geometry
tab; a tree of every path; paths along part edges with automatic targets,
lead-in/out and direction; the same features in a new station as with a
backup open; and File ▸ New station asking for the robot.

- **Program model: paths are procedures.**
  - `program::Program` holds `paths: Vec<ProgramPath { name, in_main,
    rows }>`.
  - The generated module declares one PROC per path, and `main` calls the
    paths marked `in_main`, in order, with procedure calls (ProcCall,
    3HAC050917-001 p. 552, verified earlier).
  - Path names are checked as RAPID identifiers (kernel §2.3: a letter
    first, at most 32 characters) and against every other name in the
    station.
  - An empty path is written as an empty procedure; the M1 checker accepts
    it.
  - Simulating one path runs that procedure as the entry.
- **`.ostation` format 2.0.**
  - `program.paths: [{name, main, rows}]`, plus an optional top-level
    `name`, written only when set, so other stations keep their bytes.
  - Format 1.0 still loads: its `program.rows` become Path_10 (nothing,
    when empty).
  - Builds before this one refuse 2.0 with the version message.
- **Undo for program edits.**
  - `journal::Step::Program` swaps the whole program, which is small.
  - `Step::Batch` applies steps in order with rollback, so "path + its
    targets" is one undo step both ways.
  - Edits in the path editor record only when the program changed.
- **New station: robots offered.** Only models whose kinematics and axis
  limits this build carries from ABB data (`references.md`). Today that is
  the IRB 4600-40/2.55. The table is OpenStation's own 800 × 600 block,
  not a product.
- **Placed targets: convention fix.**
  - (Superseded 2026-12-07, see the last section: a target is now the tool frame.) A station target kept Z out of the surface, and the program wrote
    the tool frame as target ∘ Rx(π) (`robot::flange_pose_for_target`).
  - Click-placing stored the snap's tool frame (Z into the surface) as the
    target, so the program's tool pointed out of the part. It now stores
    tool ∘ Rx(π).
  - SC-M2-03 asserts the tool frame.
  - Targets placed in stations saved before this keep the old orientation
    (no migration: the archive cannot tell placed targets from typed ones).
- **Shapes** (`station_model::shapes`).
  - Box (low corner at the pose), cylinder and cone (base centre), sphere
    (centre).
  - Their meshes carry CAD edges and exact full-circle `CircleFeature`s
    for rims, so snapping and paths use the true circle.
- **Exact bounds** (`AppState::exact_world_bounds`).
  - Mesh vertices are placed in world in f64, then widened by each full
    circle's true half-extent r·√(1 − (a·e)²) along each world axis.
  - Align and "rotate through its centre" use it, so a faceted cylinder is
    centred on its axis. With mesh bounds it was 0.025 mm off.
  - Partial arcs (fillets) are not used for widening: their extent is
    under the mesh's already.
- **Edge picking** (`station_model::curves`, `edgepath.rs`).
  - Curves are built per mesh from its CAD edges and exact circles, and
    joined where ends meet within 0.05 mm. A pick is within 8 px of the
    pointer.
  - A pick's side is the face beside the edge whose normal is most toward
    the eye. "The loop" is that face's boundary chain through the edge.
  - Picks of one closed chain become one contour.
- **Toolpath conventions** (`station_model::toolpath`). These are
  OpenStation's choices, **not RAPID or ABB rules**, and they are shown in
  the panel.
  - **Tool frame.** Z into the face beside the edge. X either along world
    X projected ("keeps its turn") or along the travel direction.
  - **Approach.** A joint move to the approach height along the face
    normal, then a linear move down, which stops (`fine`) at the start.
  - **Leads.**
    - A line lead runs square to the contour: from the chosen side onto
      the start point, and away from the end point for a lead-out. An arc
      lead is a quarter circle of the given radius, tangent to the contour.
    - Both go on the outside or inside of the loop (by the contour's
      winding about its normal; an open chain uses its left side).
    - A lead-out ends with `fine`.
  - **Overlap** runs a closed loop past its start along the contour.
  - **Arcs.**
    - Exact arcs become MoveC with the arc's midpoint as the circle
      point, at most π per MoveC.
    - Polyline edges (meshes without CAD) become MoveL.
  - **Speeds and zones.** The leads and the contour use the process speed
    and zone; the approach and depart use the travel ones. The very last
    move is `fine`.
  - **Reach.** It is checked with IK from the robot's joints, seeded move
    to move, including MoveC circle points. With a backup open, it uses
    the chosen tool's `tframe`.
- **Into an opened backup** (`ImportedCell::add_routine`,
  `AppState::create_edge_path_in_backup`).
  - **Where the lines go.** The robtarget declarations go before the
    module's first routine and the PROC before `ENDMODULE`. This is
    VERIFIED as A8 (kernel 3HAC098388-001 §2.22–§2.24: type definitions,
    then data, then routines).
  - **Line endings.** New lines end as the module's lines do (controllers
    write CRLF).
  - **Names.** `<path>_10, _20, …`, checked free in every module of the
    task, whole word and ignoring case.
  - **Declarations.** The same `CONST robtarget` literal the station
    generator writes.
    - Positions are local to the chosen work object.
    - Configurations come from the modeled robot through IK. A32 (the
      base frame) and A31 apply, as for every configuration OpenStation
      writes.
  - **Build gate.** The cell is rebuilt with the module's RobotWare, and
    an addition that does not build is refused (the existing patch gate).
  - **Defaults.** Module, tool and work object default to what the
    backup's moves use most; ties go to the first.
- **UI strings.** About 210 new strings live in `i18n::WorkText` (English
  only, like the rest), with a test that every one is filled in.
- **Verification.** E2E SC-M2-07 and SC-M7-06. Screenshots come from
  `--demo-work new|geometry|edges|path` (a dev flag that builds a small
  cell and calls the same functions the buttons call) and
  `--sample-cell --tool edges --tab edges`.

---

(ADRs accumulate below)

## Backup path editing, themes, changeable shortcuts, targets are tool frames — 2026-12-07

- **A station target is the tool frame** (supersedes the 2026-12-07
  "Programming from scratch" note that a station target keeps Z out of
  the surface with the tool frame at target ∘ Rx(π)). VERIFIED against
  the RAPID data types reference 3HAC050917-001 §3.50 (`robtarget.rot`
  is the orientation of the tool frame in the work object): the robot's
  TCP takes the target's position and orientation. The user reported the
  flipped frames as a defect. `.ostation` format 3; versions 1–2 load with
  every target composed with Rx(π), which leaves the generated RAPID
  unchanged. Backups were already right (their robtargets are read as
  written).
- **Backup path edits** are text patches located by the toolchain
  (`CellMove` keeps the statement and operand spans). An instruction is
  moved or removed only when it has its lines to itself; one inside a
  compact IF or sharing a line is left to the RAPID editor. New
  robtargets are declared `CONST` after the module's last robtarget before
  its first routine (A8 module layout), named `Target_10`, `Target_20`, …
  Reversal: the first instruction goes to the old last destination; the
  others run the old stretches backwards; each zone travels with its
  target. Refused for routines with branches, MoveAbsJ, a starting MoveC,
  or several tools/work objects.
- **Settings** (`settings.rs`): `settings.txt` beside `recent.txt`,
  `name = value` lines, unknown lines skipped, never written by
  verification runs. **Themes** use egui styles only; the 3D background
  comes from `App::clear_color`. **Shortcuts** have stable ids; user keys
  replace a command's defaults; assigning a taken key removes it from its
  owner; the keymap in force lives in egui context data so every menu
  shows it. Previous/next move use Page Up/Page Down because egui shows
  `[`/`]` by name.
- No new dependency.

## Robot tool, program-from-scratch flow, export into a controller backup — 2026-12-08

- **Tool**: `ToolDef { name, tframe, mass_kg, cog }` on the robot, written
  as `PERS tooldata name := [TRUE, [[x,y,z],[q]], [mass, [cog], [1,0,0,0],
  0, 0, 0]];` — the layout the toolchain already decodes from backups
  (`value::decode_tooldata`, tooldata 3HAC050917-001); the load's axes of
  moment are written as the identity and its inertia as 0 (OpenStation's
  defaults; the user's own tools may need real values). A mass above 0 is
  OpenStation's rule. The shape is a cosmetic body to the TCP, parented to
  link 6 at the flange's zero pose so FK carries it.
- **Create target / Repeat path / Synchronize**: as described in USER_GUIDE.
  The RAPID code is kept with the station (`.ostation` "rapid"); export
  writes the code, not a fresh generation.
- **Export into a controller backup**: the code replaces the program
  module declaring `main` (else the one named like the program module);
  the motion task's other program modules leave the copy, files and their
  lines in `BACKINFO/backinfo.txt`; the whole task must build first.
  **A37 — ASSUMPTION**: a controller loads, for a task, exactly the modules
  its backup index lists (so dropping a module's line and file removes it
  from the restored task). Not verified on a controller; restore on a
  virtual controller first (with A29).
- `backup::tar::build` (was test-only) writes a new archive: RobotStudio's
  space-padded dialect when every path fits 100 bytes, else ustar; longer
  names are refused, never truncated.
- New station is empty by default (no table), per the user's flow.

## Program package export, tidier panels — 2026-12-08 (2)

- The user asked for a `.tar` without an old backup. OpenStation writes a
  **program package**, not a system backup: a controller backup also holds
  the controller's own identity and system files, which a new station does
  not have and which OpenStation must not invent. Contents: `<stem>/`
  `README.txt`, `BACKINFO/backinfo.txt` (comment lines saying what it is,
  RobotWare version, robot type, task T_ROB1 and its module — so
  OpenStation opens it again), `RAPID/TASK1/PROGMOD/<Module>.mod` (CRLF,
  ISO 8859-1), `RAPID/TASK1/PROGMOD/<Module>.pgf`.
  **A38 — ASSUMPTION**: the RobotWare 6 program file is the small XML list
  `<?xml …?><Program><Module>X.mod</Module></Program>` that the
  FlexPendant's Load Program reads; not verified against an ABB manual.
  The code must build before anything is written.
- Panels: the Paths tab and the Browser show one line per move; the
  selected move is edited in a form below the list. The toolbar holds
  tools, space/snap, undo/redo, Fit + a View menu, and Run/Play.

## Orientation optimizer, 3-point work object, modern look — 2026-12-08 (3)

- User: implement the features RobotMaster has, and a more modern, tidy
  UI. Chosen: RobotMaster's signature **orientation optimization** (turn
  map + automatic smooth turn), a **3-point work-object calibration**, and
  a visual refresh.
- Optimizer (`optimize.rs`): turns about the tool's Z only (position and
  approach axis kept); IK `nearest_to_seed`, chained along the path per
  turn; cells rated by OpenStation's margins (10° from any limit, |A5| ≥
  10°); dynamic programming cost = per-cell penalties (up to 4 each) + 0.02
  per step of turn change + 0.5 × the largest axis change / flip threshold
  + 50 for a flip (> 45°) + a slight preference for the turn as written.
  These numbers are ours, not ABB's. Backup apply writes orientation and
  robconf in one patch set (`set_targets_world_conf`); a station target's
  configuration is still computed at RAPID generation (IK chained from
  home), which can differ from the plan's when several exist.
- 3 points: X toward the second point, Y in the plane toward the third, Z
  = X × Y; refused when the points are within 1 mm of one line. Backup:
  `TASK PERS wobjdata` with ufprog TRUE, the layout the toolchain reads.
- Look: `ui/kit.rs` (card, segmented, primary, group, legend); theme
  layers and spacing in `ui/keys.rs`. No new dependency.

## Ribbon interface, Code tab with IntelliSense, Controller tab — 2026-12-09

- User: it should look like finished end-user software, with a ribbon-like menu
  for Home, Geometry, Controller and Code and IntelliSense, plus at least four
  or five more useful features. Chosen: a five-tab ribbon (Home, Geometry,
  Simulation, Controller, Code) in place of the Edit / View / Tools / Path
  / Simulation menus and the toolbar; File stays a menu. The ribbon calls
  the same `Command` dispatch as the shortcuts, so it is a view over the
  existing actions, not a second implementation.
- Icons are painted with egui shapes (`ui/icons.rs`): no icon font, no
  image files, no new dependency; they follow the theme and accent.
- IntelliSense (`codeassist.rs`) is a token-level index, not a second
  parser: declarations at bracket depth 0 (PROC / FUNC / TRAP; VAR / PERS
  / CONST type name) across every module of the task. RAPID's own names
  come from rapid-core's RobotWare 6 catalogue through
  `target::rw6_catalog()`, a read-only view of the table the target
  checks already use: no new RAPID facts. Order: declared names first,
  then RAPID's, shorter names first. Templates (`MoveL ToPoint, v100, z10,
  tool0;` …) are written in the form OpenStation's RAPID generator already
  emits; their values are ordinary predefined data the user types over.
  Check builds a clone of the backup with the edited modules; Apply goes
  through `set_module_text` (one undo step per module).
- Controller tab: motors, Auto/Manual, speed override, program pointer
  and event log belong to OpenStation's virtual controller, and the panel
  says so. Manual caps the speed override at 25 % as OpenStation's
  stand-in for reduced speed — not ABB's manual-mode TCP speed limit.
- Tool collisions (`collision.rs`): the segment from the flange to 5 mm
  short of the TCP (tool0: a 50 mm stub), sampled along the last run (at
  most 2000 samples), ray-tested against visible parts, fixtures and
  obstacles (`viewport::pick::ray_mesh`); first hit per stretch, at most
  50 listed. The arm's links are not checked (said in the panel). The 5 mm
  and 50 mm are OpenStation's choices.
- Measure snaps like target placement; Save view image crops the 3D view
  from egui's screenshot and writes it with OpenStation's own
  `shot::write_png`. No new dependency in this change.

## Launcher: sources put back with older dates — 2026-12-09

- Incident: `openstation.cmd` failed with E0432/E0433 (`curves`,
  `toolpath`, `shapes` not found in `station_model`, `edges` not in
  `viewport`) while the same checkout built in other build folders. Cargo
  1.100 listed station-model and viewport as Fresh and passed rustc
  artifacts built at 08:48 that morning from older files: station-model's
  dep-info names no curves.rs, shapes.rs or toolpath.rs, like the
  station-model in the untracked `crates.zip` of 2026-12-07, and the
  viewport artifact had no `edges` module (E0433). The current
  files are dated 2026-12-07/08, older than that build, so cargo, which
  compares dates, kept the old code. Fixed by `cargo clean -p` of the ten
  workspace members in the launcher's debug folder (third-party crates
  kept).
- Guard (`scripts/openstation.ps1`): after every build attempt of `build`,
  `run`, `smoke`, `test` and `check` the launcher writes
  `<target>/<triple>/<profile>/.openstation-sources`: a line
  `openstation-sources 1`, the attempt's start (UTC ticks), then
  `<sha256> <path>` for every file under `crates/`. Before the next
  attempt, a file whose hash differs from the record while its date is not
  newer than the record's start marks its workspace package (the longest
  manifest folder from `cargo metadata` containing it), and
  `cargo clean -p <name> --target <triple>` (with `--release` for the
  release record) removes that package's compiled code for that profile.
- The record is written after every attempt, not only after successful
  ones. A build that compiles and then fails (the exe locked by a running
  app) leaves code compiled from the files as they were; a record written
  only on success then hid a later restore. That first design failed the
  test and was changed before commit. Hashes are taken after the attempt,
  with its start time, so edits made during a build are left to cargo's own
  date check. No record is written when the check could not run or a clean
  failed, so the next run looks again.
- `cargo clean -p` rather than new dates on the files: the guard never
  changes the user's source files (they live in OneDrive); the cost is
  recompiling that package and what depends on it, only when it triggers.
  Package names, not package IDs: cargo 1.100 warns that the URL part of an
  ID is ignored ("cleaning all versions of `station-model`"); each member
  name occurs once in Cargo.lock, and a same-named dependency added later
  would only be compiled again too.
- Not chosen: cargo's own content-hash freshness (`-Zchecksum-freshness`)
  is unstable and needs nightly; the pinned toolchain is stable.
- `check` uses the debug record even with `--release`: its steps build in
  the debug profile.
- Gap: `openstation.sh` (Linux/macOS) has no such guard yet; there is no
  POSIX shell on this machine to test one. The guide says what to do there.

## ADR-012: the system clipboard on Windows without eframe's clipboard feature — 2026-12-09

Status: accepted (user request 2026-12-09: copy and paste must
work everywhere; the user has told me not to wait for permission on such
work). Found: the app was built with eframe's default features off and
without `clipboard`, so egui-winit used its in-process fallback — text
copied in OpenStation never reached other programs and text copied
elsewhere could not be pasted into its fields.

- **Not chosen: eframe's `clipboard` feature.** It brings `arboard`, which
  on Windows depends on `clipboard-win` and `error-code`, both **BSL-1.0**;
  `docs/conventions.md` allows only MIT / Apache-2.0 / BSD / ISC / Zlib.
  (It would also bring `image` with PNG/JPEG decoders for image
  clipboards, which OpenStation does not need.)
- **Chosen: `osclip`, the Win32 clipboard through `windows-sys` 0.61**
  (MIT OR Apache-2.0, already in the build through winit and wgpu; new
  direct dependency on Windows only, features `Win32_Foundation`,
  `Win32_System_DataExchange`, `Win32_System_Memory`, `Win32_System_Ole`;
  Cargo.lock gains no package). `get_text` / `set_text` of
  `CF_UNICODETEXT`, CRLF out and LF in. This is the project's **first
  `unsafe` code**: one module with `#[allow(unsafe_code)]`, a `// SAFETY:`
  line at each call, and a unit test that round-trips Unicode text through
  the real clipboard and puts the user's text back (it leaves a clipboard
  holding an image or files alone and only checks reading then).
- **How egui gets it.** egui-winit turns Ctrl+C/X/V into `Copy` / `Cut` /
  `Paste(text)` events and emits no `Paste` when its own clipboard is
  empty. So the app puts an invisible primer (U+200B) on egui's clipboard
  in the first frame, replaces every `Paste` event's text with the system
  clipboard's in `raw_input_hook` (text fields then paste text from other
  programs), and sends every `CopyText` a frame produced to the system
  clipboard (never the primer). Verification runs (`--smoke`,
  `--smoke-shot`) do none of this: they must not touch the user's
  clipboard.
- **macOS / Linux**: copy and paste stay inside OpenStation —
  **[UNVERIFIED] / not built**. Options for later: approve BSL-1.0 (and
  enable eframe's feature), or bridge NSPasteboard / X11+Wayland the same
  way.

## Clipboard, calls between paths, drag and drop, reach check, dialogs, unsaved work — 2026-12-09 (c)

Status: accepted (user requests 2026-12-09: copy and paste of paths,
targets and any objects; drag and drop of process and path shortcuts
into each other in the Program section; file dialogs instead of typed
paths; theming and a tidy UI; features an industrial user needs; and
an automatic check, in the simulation phase, that the robot can reach and
follow a path with the best configurations, trying earlier targets'
configurations and suggesting suitable ones). No new crate; one new dependency (ADR-012).

- **Clipboard model** (`openstation_app::clipboard`). A copy is a `Clip`:
  objects (with their mesh and exact circles and world pose), targets
  (with their world pose and work-object name), whole paths, or a path's
  steps, plus the targets those use, plus the RAPID text for the system
  clipboard. Pasted into the station it came from (a per-state
  `StationUid`) it shares meshes and targets; into another station it
  brings them (targets at the same world pose, in a work object of the
  same name when there is one, else the world). Names: `<name>_2`, `_3`, …
  cut to RAPID's 32 characters. One undo step per paste (`Step::Batch` of
  the program and the made targets/objects). The robot, its links and its
  tool are not copied. A backup's moves, routines and targets are copied
  and pasted as RAPID text (`ImportedCell::{moves_text, insert_lines,
  routine_text, paste_routine, target_text, paste_target}`), indented like
  their new neighbours with the module's line ends, refused with nothing
  changed when the program would stop building (the same rule as every
  backup edit); RAPID from other programs pastes the same way (a text with
  a `PROC`/`FUNC`/`TRAP` line is a routine, one `… robtarget …` line a
  target, anything else instruction lines).
- **Calls between paths** (`program::PathCall`). A path keeps its moves
  (`rows`) and, separately, calls placed by the number of moves before
  them (`at`); `ProgramPath::order` merges them (calls before move `k`
  first, in list order). This keeps every row-index-based feature
  (editor, optimizer, edges, archive) unchanged. Edits that move steps work
  on the merged list (`steps` / `set_steps`); removing a move keeps the
  calls between the other moves; swapping moves keeps calls between them.
  Reversing a path keeps each call at the target where it runs (a call
  after move i−1 goes after move n−i+1 of the reversed path; one before
  the first move closes it) — OpenStation's rule. A call that would make a
  path run itself again is refused with the loop (`Program::call_problem`,
  `call_cycle`) and generation refuses such a program too. Renaming a
  path renames its calls; deleting it removes them. RAPID: a call is the
  callee's name and `;` (ProcCall, 3HAC050917-001 p. 552 in the RW 6
  catalogue, as `main` already used).
- **`.ostation` format 4**: `program.paths[].calls[]` (`at`, `path`) and
  `program.confs[]` (`target`, `conf` [cf1, cf4, cf6, cfx]). Written only
  when there are calls or given configurations — other stations stay
  version 3 byte for byte — so an older build refuses such a file instead
  of dropping them. Versions 1–3 still load.
- **Drag and drop** (egui's `DragAndDrop` payloads; a drag-only
  `interact` over each row so clicks still reach the row underneath).
  Station tree: a path onto a path or a step → `add_call` there; steps →
  `move_steps` (Ctrl: copy); a target → a move (MoveJ into an empty path,
  else MoveL, the default speeds). Backup tree: a routine onto a routine
  or move → `insert_call` (not onto itself); moves → `move_moves` (one
  edit: removals and the insertion in one patch set; Ctrl: their text is
  inserted); a target → `backup_add_move` written like its neighbour. The
  path editor's rows drag to reorder. A label at the pointer says what
  letting go does; Esc cancels (egui). Verified with real pointer events
  (`--demo-menu dragcall`: press on a path's name, 10 moves, release on
  another's; the status and tree show the call).
- **Reach and configuration check** (`openstation_app::reach`). The
  program is walked in the order it runs (main's paths, calls expanded,
  16 deep at most). Joint moves: a given configuration if the target has
  one, else the previous target's arm configuration (cfx) when the target
  can be reached in it (nearest such solution), else an earlier target's
  ("earlier configuration"), else the nearest solution ("arm turns over"
  when cfx changes, informational). Linear and circular moves are followed
  from the robot's axes along the executor's own segment geometry
  (`kine::path::Segment`) in steps of at most 5 mm / 2°, nearest IK
  solution each step; a step that turns an arm axis more than 10° or a
  wrist axis more than 30°, a step out of reach, or a change of cfx breaks
  the move. Then every IK solution at the stretch's start target (its
  MoveJ) is tried for the whole stretch; the one nearest to the axes
  before that MoveJ is suggested, the others listed. A target no
  configuration reaches gets the smallest tool turn about its axis that
  reaches it (15° steps, up to ±180°). These steps and thresholds are
  OpenStation's choices, not ABB values.
  - **ConfL, VERIFIED**: "Monitoring of the configuration (ConfL \On) is
    active by default"; with it "program execution stops as soon as there
    is a risk that the configuration of the programmed position will not
    be attained from the current position" (3HAC050917-001 rev AC §1.55,
    pp. 160–161); for 6-axis serial link robots "the configuration
    supervision will check that axes 1, 4, and 6 will not move more than
    180 degrees, and that the ordered movement does not require a change
    in cfx" (§3.20 confdata, p. 1651). The check applies exactly that to
    each linear/circular move's written configuration.
  - **A39 — ASSUMPTION**: the "programmed position" the supervision
    compares with is taken as the IK solution with the written confdata
    nearest the move's start (A31's reading of "close", the same
    `solve_with_conf`). The manual says the decision "varies between robot
    types" and gives the 6-axis rule, not how the programmed axes are
    chosen.
  - **The written robconf changed**: `generate_source` writes, per target,
    the configuration given to it (`Program::confs`, set by Apply), else
    the one the robot arrives in when the same walk runs from the home
    position (`reach::written_confs`; paths `main` does not call are
    walked after it), else the old declaration-order IK chain. Before,
    every target was chained through IK in declaration order from home,
    which could disagree with the order the program runs. All 627 tests
    pass unchanged (the demo and edge programs write the same confs).
  - Applying a suggestion pins the configuration on the target (one undo
    step); a target never pinned stays the walk's.
  - With a backup open the check made with each run (and on Reach check /
    Preflight) is `ImportedCell::auto_configure` for the entry and every
    routine it calls (directly or through others) — the existing walk —
    shown per routine with its rows and "leaves the reach" moves, and one
    write of the pre-selected rows (`set_target_confs`).
- **File dialogs**: the backup Export tab (Save `.tar` / folder / changed
  modules folder), the Export window (base and destination chosen, Write
  asks for a destination when none is chosen), Open path (Choose a file…,
  Choose a folder…, a pasted path still works), Save view image (Save
  dialog), File ▸ Export geometry (STL/OBJ: `station_model::export`,
  binary STL and OBJ in world mm, read back by the station's importer in a
  unit test), Code ▸ Open module… / Save module as… (RAPID files read as
  UTF-8, else ISO-8859-1).
- **Unsaved work** (`openstation_app::recovery`, `ui::guard`). The
  journal counts every change, undo and redo (`Journal::generation`);
  the state is unsaved while it differs from the count at the last save,
  open or backup write. The title shows `*`. Quit (the window's close
  request is cancelled and asked about), New station, Open (a station or
  backup — after its dialog), Open recent, drag-drop of a station or
  backup, Sample cell and Close backup ask Save / Don't save / Cancel;
  Save writes a station (Save as when it has no file) or a backup to a
  `.tar` chosen in a dialog. Autosave: every 2 minutes while a station
  has unsaved changes, `<settings folder>/autosave/<pid>.ostation`
  (written to a temporary file, then renamed); each run holds
  `<pid>.lock` open. On Windows the lock is opened without sharing
  (`OpenOptionsExt::share_mode(0)`), so a second run tells a running one's
  copy from one left behind; elsewhere a copy counts as left behind after
  an hour **[UNVERIFIED]**. The next start offers the newest one left
  behind (Open, Throw away, Not now). Backups are not autosaved (their
  edits are text patches; write the backup). Verification runs neither ask
  nor autosave.
- **Look**: a View ribbon tab (themes as pictures, accent swatches, size,
  panels, gradient or plain 3D background, display modes, views,
  Preferences, Shortcuts); a theme button and Preferences at the right of
  the menu row; Undo/Redo icons; segmented tabs always one line (a size
  smaller when narrow, then shared out evenly and shortened, full name on
  hover); the Home ribbon fits a 1280-pixel window (Freehand as an icon
  grid, Reach check in Program) and keeps one height with a backup open;
  a vertical gradient behind the 3D scene (an egui mesh under the scene
  callback, which does not clear colour), per theme.
- Verification: unit tests per module; E2E SC-M7-10; screenshots of the
  tree after a scripted drag (dark, light), the reach card (station, and a
  backup's Run tab), the View tab, the unsaved-changes question and a
  copy-paste of a part. Not covered by tests: a person dragging with the
  mouse (the scripted drag uses the same events), the native dialogs (they
  need a person), the system clipboard with other programs beyond the
  osclip round trip.

## Code to station, align to a frame, the snap preview — 2026-12-09 (d)

Status: accepted (user request 2026-12-09: sync from the Code side to the
station side; move or align geometry relative to a custom coordinate system,
such as a target or a work object, in both orientation and position, with the
same feature for moving and orienting paths; and see, before clicking, exactly
where the object will snap). No new crate, no new
dependency.

- **Code to station** (`openstation_app::codesync`). The code is built by
  the backup toolchain (`imported::build_texts`, the same parse, check,
  lower and placement as an opened backup's task), so it takes exactly
  what the simulator runs. Mapping: fixed `wobjdata` (not `robhold`, with
  `ufprog`) → station work object of that name at `uframe ∘ oframe`
  (matched by name, case-insensitively, as RAPID compares names; moved or
  added); `robtarget` with a static value → station target of that name
  in the work object of its first use (one no move uses keeps a station
  target's work object), at the written pose; the tool most taken moves
  use → robot tool with `tload`'s mass and centre of gravity in the layout
  `ToolDef::rapid_decl` writes (`tool0` → none; a stationary tool keeps
  the robot's); every procedure without parameters except `main` → a path
  from `CellRoutine::order` (moves and calls in written order; new in the
  build); `main` with only calls of paths, each once → those paths called
  from main in that order, else a path `MainPath` (free name) holding
  main's moves and calls, which main calls. Poses compare as RAPID writes
  them (6 decimals, `q` and `−q` one orientation), so taking the
  station's own code changes nothing and records no undo step.
  Configurations: pinned (`Program::confs`) where Synchronize to RAPID
  would write another one (`program::written_target_confs`, the same
  function `generate_source` now uses), repeated until nothing differs.
  Speed or zone data the code declares itself (the station writes only
  predefined data) → the nearest predefined one by TCP speed / zone radius
  read from the executor's predefined table (`sysdata`), ties to the slower
  / smaller; a speed computed at run time → v200 (the speed Teach gives);
  a zone not known → `fine` (a stop point, never a corner the user did
  not write). Each such substitution is named in the report — these
  choices are OpenStation's, not ABB's.
- **Status**: `RapidCode::station_from` keeps the code text the station
  was last taken from; while the code is that text and the station did not
  change, the status is in sync even where the code holds more than the
  station writes (comments, I/O, other instructions). Saved as an optional
  `rapid.station_from` key (readers that do not know it ignore it; the
  file version is unchanged).
- **Conflicts ask (M5 scope "never a silent overwrite")**: Synchronize to
  RAPID over a hand-edited code and To station over a station changed
  since the code was written open a question — the code, the station, or
  cancel — instead of overwriting.
- **Align to a frame** (`openstation_app::align`). `D = dest ∘ from⁻¹`
  with `dest = to ∘ Tz(offset) ∘ Rz(turn) ∘ [Rx(π) when flipped]`
  (position only: a translation; orientation only: the turn about
  `from`'s origin). Parts take `D ∘ world`; a station path's targets each
  take `D ∘ world`, kept in their work object (one `Step::Batch` of
  `TargetPose`); a backup routine uses `backup_transform_routine`
  (unchanged). Flip, turn and offset work in the destination frame. A
  picked point's axes: the subject's own, the surface's (the snap's
  approach frame, Z into the face — the existing `viewport::snap`
  convention) or the world's.
- **Snap preview**: the snap a click would make is computed when the
  pointer moves (and the mode changes) while a point is picked — not each
  frame — with `viewport::snap::{face_outline, snapped_circle}` (new,
  read-only: the outline the corner/edge snaps choose from, the rim a
  circle-centre snap takes) and the cached face index.
- **Interface glyphs**: egui's bundled fonts have no `▸`, `→` or `●`
  (U+25B8, U+2192, U+25CF) in the proportional face; such texts drew a
  box. A unit test checks every character of `i18n.rs` (and the
  characters the UI code writes) against the bundled fonts; menu paths in
  messages use `>`.
- **Geometry ribbon**: its View group keeps Fit only (display modes and
  views are on the View tab and the 3D right-click menu) so the tab fits
  1280 points with Align.
- Verification: unit tests (codesync 6, align 5, viewport snap 1, glyphs
  1), E2E SC-M7-11 and SC-M5-02 (M5 acceptance 1 ticked), screenshots with
  scripted pointer events. A person picking and applying with the mouse is
  [UNVERIFIED] (the scripted runs hover only).

## Offset in a chosen frame, orthographic view, process templates, one-click plate programs; A40 — 2026-12-11

Status: accepted (user request 2026-12-11: offset targets by typed values
in a chosen coordinate system — local, one of the work objects, or even
another selected target; switch to an orthographic view; items in the left
pane could not be expanded; define and use templates that set the speed
for specific sections of the program; create the same program for another
plate with a single click). No new crate, no new dependency.

- **Offset in a frame** (`align::{OffsetFrame, offset_in_frame,
  relative_to}`, `AppState::offset_targets`). Typed values `d` (mm) and a
  turn `R` (Rz·Ry·Rx, degrees) are given in the axes `A` of the frame the
  user chooses — each target's work object (the default), the world, the
  target's own tool axes, or any frame of the scene (another target, a work
  object, a part): `t' = t + A·d`, `r' = (A·R·A⁻¹)·r` (the turn about the
  target's own origin, axes of the frame). The card shows the single
  target's pose in that frame, `frame⁻¹ ∘ world`. Several targets: one
  `Step::Batch` of `TargetPose`, one undo step. A backup target goes
  through `ImportedCell::transform_targets` (the minimal text patch).
- **Orthographic view** (`viewport::camera::Camera::orthographic`). Half
  the view height is `distance · tan(fov/2)`, so the target's depth looks
  the same size in both projections and switching does not jump; near is
  `distance − 1.5 R` (may be negative: an orthographic camera sees behind
  its eye point), depth 0..1 as the perspective matrix. Rays are parallel
  to the view direction, from the pixel's point on the near plane.
- **Tree rows click and drag**: in egui 0.38 a drag-only widget over a
  clickable row takes a click from neither (the hit test prefers the
  drag widget, which ignores clicks). Rows now sense click-and-drag on one
  response: a click on the triangle area (or a double click) expands or
  collapses, a click elsewhere selects, a drag moves.
- **Sections** (`ProgramPath::section_of`): the moves between two
  instructions or calls of a path (an I/O switch, a wait, a call ends a
  section). "Speed for this section" gives each of them one speed; the
  moves of other sections keep theirs.
- **Process templates** (`openstation_app::process`). A template holds a
  speed and zone per section role (`toolpath::Role`: Approach, Lead-in,
  Process, Lead-out, Depart), the leads, overlap, approach/depart
  distances, the outline's and the holes' directions, holes first or not,
  instructions at the hook points, and a cut-speed table by thickness.
  The library is a JSON file beside the settings (`processes.json`, the
  same `jsonio`); verification runs keep it in memory. A path made with a
  template carries a tag (template name, the role of every move, the plate
  thickness; `.ostation` 4 key `process`, readers that do not know it
  ignore it), so "Apply to its paths" re-applies changed section speeds;
  stops and path ends keep `fine`.
- **One-click plate** (`AppState::{plate_features, program_plate}`). The
  face under the click: every edge curve of the part lying in the clicked
  plane (within 0.05 mm + 10⁻⁵ of the thickness) is chained into closed
  loops (`edge_loop`); the
  largest loop by area is the outline, the others are holes; the
  thickness is the part's extent along the face normal. Order: from the
  robot's TCP, the nearest loop each time (holes first by default, so the
  part does not move while its holes are cut), each loop started at its
  point nearest where the last ended; leads on the scrap side (inside a
  hole, outside the outline). After creating, the reach check runs and its
  configuration suggestions are pinned (as Apply on the reach card). With
  a controller backup open the same plan becomes a routine of the
  backup's most used module, tool and work object (the Edges tool's
  `create_multi_edge_path_in_backup`), the custom speed declared beside it
  unless the task already has that name.
- **Custom speeds**: a table speed that is not a predefined `vN` is written
  as `CONST speeddata vCut<mm/s>[_<tenth>] := [v_tcp, v_ori, v_leax,
  v_reax]` with `v_ori`, `v_leax`, `v_reax` copied from the predefined
  `v100` of the RW 6 sysdata the simulator uses (only the TCP speed is
  the table's). Code → Station keeps a declared speeddata's name and value
  (`Program::speeds`) instead of the nearest predefined speed.
- **A40 — ASSUMPTION**: the example plasma template's numbers — travel
  v1000/z20, lead-in/out v20/z1, process v50/z1, arc lead-in 5 mm, line
  lead-out 3 mm, 2 mm overlap, 30 mm approach/depart, outline clockwise and
  holes counter-clockwise, `Set doTorch;` + `WaitTime 0.5;` before the
  lead-in, `Reset doTorch;` after the lead-out, and the cut table 3 mm →
  60, 6 → 40, 12 → 25, 25 → 12 mm/s — are placeholders chosen to make a
  plausible program, NOT a cutter manufacturer's chart; the window says so
  and the user is expected to put their cutter's values in. `doTorch` is a
  name, not a signal of the user's I/O configuration. Clockwise outline /
  counter-clockwise holes (seen from above the face) keeps the part on the
  right of travel, the side usually given as the better cut edge with a
  clockwise gas swirl — a common shop convention, not verified against a
  cutter's manual here; it is a setting. Removal: a
  user's cutter chart replaces the table (no code change needed).
- Verification: unit tests (camera 10, align 6, process 6, codesync 6),
  E2E SC-M2-12, screenshots with scripted pointer events (`--demo-menu
  plate`: the window and a real click programming the STEP plate;
  `platemenu`; `ortho`; `treetoggle`). A person using the mouse is
  [UNVERIFIED] beyond the scripted events.

## Tree selection, the Move window with previews, configuration previews, the Simulations manager, trace modes — 2026-12-14

- **One selection for every tree** (`selection::{SelKey, tree_click}`,
  `ui/treesel.rs`). The trees used to keep two selections (`tree_pick` for
  the highlighted step, `AppState::selection` for Properties and 3D), and
  only Ctrl worked on some rows. Now every row is a `SelKey` (object,
  target, path, station move, backup routine, backup move, backup target);
  each tree reports its rows in drawing order every frame, and the next
  frame's click uses them: plain click = that row (the anchor), Ctrl =
  toggle (the anchor moves), Shift = the rows between the anchor and the
  click (the anchor stays), Ctrl+Shift = that range added. A range keeps
  to the clicked row's kind (a Shift+click on a target does not take the
  moves in between). A plain click on a move still focuses its target for
  the gizmo; the selection is the move.
- **Properties of everything selected**: a path or routine selected stands
  for all its moves (`station_moves`, `backup_moves`) and targets (a
  MoveC's circle point included). Speed, zone and MoveJ/MoveL go to all at
  once; a combo shows the shared value or "(mixed)". A backup's J↔L change
  is one minimal patch of the instruction keyword per move
  (`ImportedCell::set_moves_kind`; MoveC and MoveAbsJ are left: their
  arguments differ). MoveC rows of a station path keep their type (setting
  a kind would drop the circle point).
- **The Move window** (`align::{MoveItem, MoveChange, plan_move,
  apply_move}`, `ui/movewin.rs`) replaces the target Position & offset
  card, the multi-selection's world-offset grid and its tool-axis buttons,
  and the backup target's pose fields and nudges; the Align window became
  its second tab (with "the selection" as one more subject). The preview
  and Apply run the same `plan_move`, so what the see-through copies show
  is what Apply writes (SC-M7-12 asserts it). Station items are one
  `Step::Batch`; backup targets are grouped by equal world motion, one
  `transform_targets` edit per group (one for a rigid motion or an offset
  in a shared frame). Parts keep their live placement fields in
  Properties.
- **See-through previews**: moved parts are drawn again at their new pose
  with a translucent fill (the renderer's transparent pass; lines have no
  alpha, so they are a light blue), with what hangs on them; targets get a
  triad and a line from where they are. The preview robot draws each link
  mesh at `base ∘ fk::link_transforms(joints)` and the tool on link 6, in
  green; a configuration under the pointer sets it for the frame (panels
  in separate OS windows draw after the 3D view, so last frame's value is
  kept one more frame and a repaint asked). The station's
  `station_conf_joints` solves the configuration nearest the current axes
  (exact confdata match only). Auto-configure rows carry the axes they
  arrive with (`arrives_joints`) and, when the model can stand so, the
  written configuration's (`programmed_joints`).
- **Simulations manager** (`ui/simman.rs`). One run plays at a time (one
  robot): the active run is `last_sim` + `play_t`; up to six others wait
  with their own position and rate, and a backup run's insights go with
  it (activated again through `record_run`). Backup runs are computed on
  threads, up to three at once (each job owns a snapshot of the build).
  **Stop** of a computation drops its handle: the thread runs to its own
  end (bounded by the run's instruction and time limits) and its result is
  discarded — the virtual controller has no cancel hook, and adding one to
  `virtual-controller::exec` crosses a crate boundary (CLAUDE.md: ask
  first). A run finishing while another plays waits in the list.
- **Trace modes** (`settings::TraceMode`, `trace = stay|fade|until_cleared`,
  `trace_fade_s`): Stays (today's look), Fades (only the last N seconds
  behind the tool, coloured toward the 3D background — lines have no
  alpha), Until cleared (where the tool went is kept as world segments
  across runs, at most 400 000). Clear trace: nothing drawn so far stays;
  the trace starts again from the tool's time (in Stays: hidden until the
  next run). A station edit still drops the active run (its trace no
  longer matches) but keeps what Until cleared holds.
- **Small details**: the glyph test now also reads every string literal of
  the UI code (it found two "→" and a "✕" that showed as boxes; now "–"
  and "×"); the backup ribbon's Auto-configure button reads "Configure"
  (tooltip unchanged) so Export .tar is no longer cut off at 1600 px; the
  plate tool draws the face's outline and numbered holes under the
  pointer before the click.
- No new dependency, no new domain assumption.
- Verification: unit tests (selection 2, align 1, settings 1, simman 1,
  imported 1 extended, i18n glyph test extended), E2E SC-M7-12, screenshots
  (`--demo-menu movewin|confghost|treeshift|simman`, `--sample-cell --tab
  run`). Hover previews and Shift/Ctrl clicks by a person's mouse are
  [UNVERIFIED] (driven programmatically).

## The OpenStation API (command engine), per-kind menus, background edits, arithmetic in fields — 2026-12-14 (b)

- **One command engine** (`openstation_app::api`): a command is a `Call`
  — a name and `key=value` arguments with a text form a person types
  (`moves.set moves=Seam_1:2-5 speed=v500`). Each command is a `Spec`
  (name, one line of help, its `Param`s, a handler) in one table
  (`api/commands.rs`); `run` checks the arguments (unknown key, missing
  value) before the handler runs, and the handler calls the same
  `AppState` / `ImportedCell` functions the windows call, so every change
  is one undo step as before. Names (`api/refs.rs`) are the station's or,
  with a backup open, the backup's: lists, `*` wildcards, `@sel`, `@all`,
  `path:…`, `wobj:…`, moves as `Path:2-5`. Values take arithmetic
  (`calc`). Chosen over a typed Rust enum per command: one place lists a
  command with its help and completion, adding one is one table entry,
  and the text form is the same for the Command line, scripts and what
  the windows log. Rust callers use `api::run` on an `AppAutomation`.
- **The windows run commands too**: the right-click menus, the
  multi-selection Properties, Repeat path, Duplicate and the Move
  window's Apply build `Call`s and run them through `run_call` (shown in
  the Command line); what a command cannot name (a point picked in 3D) is
  applied directly as before. Not every older panel button goes through
  the engine yet (the single-item editors call `AppState` directly); every
  change they make has an engine command with the same effect except the
  ones listed as open in progress.md.
- **Window commands** (open a dialog, change the view) stay the shell's
  `Command`s; the Command line runs them by their shortcut ids
  (`view.top`; `ui.` prefix when an engine command shares the name).
  Headless (`--script`, `--exec`) has no window: only engine commands.
- **No socket server**: an API other processes can call while the window
  is open (localhost) was not added — it needs a decision on who may
  connect; scripts and the CLI cover automation for now.
- **Background work** (`jobs::Progress`, `ui/tasks.rs`): a task runs on a
  thread and returns a closure the window runs when it is done. A backup
  command that can be long runs on a **clone** of the `ImportedCell`
  (with the selection and the robot's axes) in a temporary `AppState`;
  the clone takes the backup's place only when the backup's revision is
  unchanged (else the result is dropped and the status says so). Other
  backup commands wait (refused with "Wait for …", queued from the
  Command line). Progress comes from `ImportedCell::set_progress`: the
  target loops report steps, a rebuild reports its phase; Cancel is
  checked between steps (nothing has changed then). Opening a backup and
  reading a part file run in the background too; verification runs
  (`--smoke`) do it at once.
- **One edit for many backup targets**: `apply_move` used to group
  targets by equal world motion — a turn about each target's own axes
  gave one group (one patch set and one build) per target: 6.7 s for 100
  targets in a release build. Now targets that share one motion are one
  `transform_targets`, all others one `set_targets_world` (one patch set,
  one build): 71 ms for 100, 0.5 s for 1200 in a debug test build.
- **Repeat path for a backup** (`ImportedCell::repeat_routine`): the
  routine's text and its targets' declarations copied with whole-word
  renames (outside strings and comments), new names none of the words
  written in any module; written in one patch set (declarations after the
  module's robtargets, routines after the original, calls after the
  original's in `main`), then the copies' poses in a second (their
  declarations exist only then); the two history entries are squashed
  into one undo step (`squash_history`). Duplicate with new targets is a
  repeat of 2 at zero offset, not called anywhere; with the same targets
  it is the routine pasted after itself. The station's Duplicate kept its
  meaning (shared targets); "new targets" is a pattern of 2 at zero
  offset.
- **One menu per kind** (`ui/objmenu.rs`): path, move, target, work
  object, part, module; used by both trees, the Browser and the 3D view
  (`menu_for_keys` picks the menu when everything selected is of one
  kind). A menu on a selected row acts on the selection of its kind.
- **Align picks targets and work objects** under the pointer (10 px)
  before a surface point, the station's and the backup's; the snap
  preview rings it with its name.
- **Arithmetic** (`calc`, own parser, no dependency): + − × ÷ % ^,
  parentheses, `pi`, `e`, sqrt/abs/round/floor/ceil/min/max/hypot/exp and
  trigonometry in degrees (the unit of every angle field); a unit after a
  number (`mm`, `deg`, `°`) is ignored; nesting is limited (64) so a
  pathological paste cannot exhaust the stack. Every `DragValue`/`Slider`
  is made by `kit::num`/`kit::slider` with it as the parser; a test fails
  when one is made directly.
- No new dependency, no new assumption, no RAPID fact.

## Speed: optimized launcher build, one edit for many, all cores; delete questions, Paste placed, plate alignment — 2026-12-15

User: still too slow; deleting more than 50 targets took over two
minutes, plate programs took long; progress for long work; delete of a
path main calls should ask about its calls, the path and its targets;
select a path's targets and the paths using a target; copy and paste
everything, asking where it goes; plate programs with optional target
alignment; every new feature in the command engine.

- **Measured before changing** (throwaway probes, not committed; the
  user's large backup, 996 targets, 240 KB of RAPID): a backup rebuild
  is 0.46 s in the debug build the launcher ran and 0.06 s optimized —
  the parser (chumsky) is ~30 ms of it optimized. Deleting 50 used
  targets one at a time (each its own build): 22.8 s debug, 2.7 s
  optimized; in one patch set: 0.46 s / 0.055 s. With the backup open no
  frame of the optimized window took 12 ms (`--perf-log`); debug frames
  12–40 ms, mostly the trees.
- **The launcher starts the app optimized** (`openstation.cmd`,
  `openstation.sh`: no command, `start`, `run` imply `--release`;
  `--debug` opts out; build/test/check/smoke stay debug). A build
  setting, no dependency. The first optimized build takes minutes
  (dependencies), later ones under a minute (53 s here).
- **One edit for many** (`imported/delete.rs`): `delete_targets(list,
  with_moves)`, `delete_routines(list, calls, targets)`,
  `remove_calls_to`, `reverse_routines` — one patch set, one build, one
  undo step; `delete_target`/`delete_routine` are the one-item case.
  A routine's "own" targets are those its moves use whose names appear
  nowhere else in the task (word counts outside strings and comments:
  the declaration only, besides the routine) — anything else named
  elsewhere stays. Calls are the outline's call steps (`inspect::Step::
  Call` spans), removed only when they have their lines to themselves.
  The station's twins (`bulk.rs`): `delete_targets(ids, with_moves)`,
  `delete_paths(list, calls, targets)` (main's call goes with a path;
  other paths' calls only with `calls`), `remove_calls_to`,
  `delete_objects` — one journal step each.
- **Every backup edit command runs in the background** (`ui/tasks.rs`):
  instead of a list of "long" commands, every command with `edits` runs
  on the backup's clone except those that need the window or the
  station (open, save, import, export, undo/redo, robot, selection,
  object, simulate, paste, plate.program).
- **All cores without a dependency**: `jobs::par_map` (std scoped
  threads, results in order, a panicking chunk redone on the caller) for
  the optimizer's turn map (one chained row per spin; 1200 points × 72
  spins: 36 ms optimized on 12 cores) and the reach pre-check (one solve
  per target). rayon was not added (it would be a new top-level
  dependency; std covers it).
- **`--perf-log file`** (`perf.rs`): named spans per frame (input,
  menu+ribbon, panels by kind, viewport parts, windows); frames ≥ 12 ms
  written with their parts. Off unless asked (one atomic load per span).
- **Delete questions** (`ui/delete.rs`): a path with callers or own
  targets asks three ticks (calls, path, own targets); a called path
  cannot go while its calls stay; targets used by moves ask "with those
  moves" or "only the unused ones". The answer is an engine command.
- **What uses what**: `using:` in path and move references
  (`select paths=using:pEdge`, `moves=using:@sel`); menus: Select its
  targets (paths), Select paths / moves using it (targets).
- **Paste placed** (`clipboard::PasteOptions`, `ui/pastewin.rs`): new or
  shared targets; a world motion (identity; `to ∘ from⁻¹` for "from one
  frame onto another"; `F ∘ offset ∘ F⁻¹` for an offset in frame F); new
  station targets go into the "to" work object. Shared targets never
  move (refused). A backup's targets are copied with the world pose of
  the work object their moves use, so a pasted (not yet used, so written
  in the world) declaration moves as it stood there; a routine with new
  targets is the duplicate-with-new-targets of the routine of that name
  in this backup, then its targets moved — squashed into one undo step.
  The clip lives in `AppAutomation` (commands `copy`, `paste`), so it
  outlives the station it came from. Ctrl+V opens the window (Enter
  pastes; it remembers the answer); a backup's instruction lines paste
  at once.
- **Plate alignment** (`process::{TargetAlign, AlignX}`,
  `program_plate_aligned`): tool X by the planner's orientation (along
  the path, a fixed world direction, toward/away from the robot base
  projected on the face), then a turn about each target's own Z, Y, X —
  before the reach check pins configurations; the journal steps are
  joined (`Journal::join_last`), a backup's edits squashed
  (`ImportedCell::join_edits_since`). Geometry only: no claim about push
  or drag angles of any process (the sign is stated as a turn about
  tool Y).
- Command engine: `copy`, `paste`, `path.uncall`, `plate.program`;
  `target.delete … moves=`, `path.delete … calls= targets=` (backup
  too), `path.reverse` of several backup routines in one edit,
  `object.delete` one undo step.
- No new dependency, no new assumption, no RAPID fact.

## Stopping simulations, the local API, a self-contained Windows program, the transfer archive — 2026-12-15 (b)

User (to the two open questions — a cancel hook inside the virtual
controller, and an API other programs can call while the window is
open): the choice was left to us; the main aim is to make creating
programs for the robot as easy as possible for the user, without
limiting the features the user can control.
Also: after each successful build, put the most updated version of
everything in an archive to move to another system and run it,
cross-platform. Both questions are approved by this answer (it crosses
into `virtual-controller`, a crate boundary CLAUDE.md asks about).

- **Stop and progress in the virtual controller**
  (`virtual_controller::exec::ExecOptions::{stop, progress_ms}`,
  `exec::STOPPED`): an `Arc<AtomicBool>` checked at every instruction (in
  the existing instruction budget) ends the run with the error `stopped`,
  the report holding what ran; an `Arc<AtomicU64>` gets the virtual time
  in ms. Both `None` by default: nothing changes for other callers. Used
  by backup runs (`SimJob::{stop_flag, progress}`: Simulations ▸ Stop and
  Stop all end the computation instead of abandoning it; each row shows
  the robot time reached) and by the station's Simulate, which now runs in
  the background (`program::run_source` with `RunControls`; the task bar
  shows the robot time, Cancel stops it). A long motion plan between two
  instructions is not interruptible (rare; the next instruction stops it).
- **The local API** (`openstation_app::server`): TCP on 127.0.0.1 only
  (non-loopback peers closed), a line protocol — first line `token <key>`,
  then one line of commands in the API's text form per request, one JSON
  line back (`ok`, `message`, `rows`). Off by default (Edit ▸ Preferences ▸
  Automation; port 47815, kept in settings). The key: 128 bits from the
  standard library's randomly keyed hasher (OS-seeded) + time + pid, new
  each start, compared in constant time; written with the port to
  `api.txt` beside the settings (removed when the server stops). Why a
  key: localhost is reachable by every local process and by web pages in
  a browser (they can POST to 127.0.0.1); an HTTP request's first line is
  never the key, so it is turned away before anything runs (tested). Why
  not HTTP/JSON-RPC: no dependency, trivially scriptable (Python
  `socket`), one command language with the Command line. Commands run on
  the window's thread through `run_call` (shown in the Command line, one
  undo step); headless `openstation-app --serve [port]` serves an empty
  station. Client: `scripts/openstation_client.py` (standard library
  only). No new dependency.
- **A self-contained Windows program**: `.cargo/config.toml` in the
  checkout links the C runtime statically for `x86_64-pc-windows-msvc`
  (`-C target-feature=+crt-static`). Before, the optimized exe imported
  `VCRUNTIME140.dll`, which a fresh Windows PC may not have; now it needs
  nothing installed. Cargo merges this with the linker settings setup
  writes in `~/.cargo/config.toml` (the xwin kit has `libcmt.lib`,
  `libvcruntime.lib`, `libucrt.lib`; Visual Studio Build Tools have them
  too). One full rebuild of both profiles after the change. Other targets
  are untouched.
- **The transfer archive** (`openstation.cmd pack`, `openstation.sh
  pack`, and automatically after every successful build of the app —
  start, run, build, smoke; `OPENSTATION_NO_PACK=1` skips):
  `dist/OpenStation-transfer.zip` on Windows (.NET `ZipArchive`: forward
  slashes, `.sh`/`.py` with LF; Windows PowerShell 5.1's
  `Compress-Archive` writes backslashes, which other systems read as file
  names) and `.tar.gz` from `openstation.sh` (keeps exec bits). Contents:
  what git tracks plus new files it does not ignore (private samples,
  build output, archives excluded), the optimized program of the building
  system under `bin/<system>/`, and a generated `TRANSFER.md` (version,
  commit, how to run on each system). Skipped when nothing is newer than
  the archive. `--offline-sources` adds `cargo vendor` output (measured:
  429 crates, 22 k files, 468 MB) and a `.cargo/config.toml` that uses it,
  for computers without internet — not by default (size, time).
- `--api PORT` / `--api-file PATH` (verification): the window serves the
  API for one run without changing the preference; a `--smoke-shot`
  waits until a client's commands are done.
- No new dependency, no new assumption, no RAPID fact.

## Everything selected acted on, patterns with copies left out, one Rename, mouse modes, tidier Properties — 2026-12-17

User: right-click ▸ Select its targets must really select them so their
properties can be changed (they could only be edited after a box
selection); Repeat path should let copies be left out, seen from above;
a unified rename for paths, targets and the rest; dragging several paths
onto main made one call; such mistakes must never happen for other
features either; every feature in the command engine (a rule); more panning /
zooming / turning modes, choosing the best; a tidier right pane without
losing features.

- **Selection after a command**: `select …` now ends in the same
  synchronisation a box selection uses (`apply_selection_sync`), so one
  thing is focused and several are the multi-selection Properties edits.
  The old path focused the first target only.
- **Lists everywhere, one edit**: drags carry every selected path, target
  or move (`TreeDrag::{Paths, Targets}`, `CellDrag::{Routines, Targets}`,
  ordered as the tree shows them) and run engine commands; `path.call
  to=` and `path.add target=` take lists (station: one
  `insert_steps`, one undo step; backup: `insert_calls` /
  `insert_target_moves`, one patch and one build); new `steps.move` and
  `moves.move` (move or copy); several backup routines copy and paste as
  `CellClip::Routines` (pasted one after another, joined into one undo
  step, all taken back if one fails). A command that needs one thing
  (`robot.to`) refuses a list naming several. A path is never made to
  call itself (left out, reported).
- **Pattern copies left out**: `workflow::Pattern::skip` (0-based `(a,
  b)`; the original always stays), `path.repeat … skip=a:b,…` (1-based,
  within the box). The Repeat window draws the instances from above
  (step A and B's X/Y; a schematic grid when they coincide from above);
  a click toggles a copy.
- **Rename** (`openstation_app::rename`, `ui/rename.rs`, F2, command
  `rename name= to=`): a station path (`rename_path`, its calls follow),
  target and work object (RAPID identifier rules, unique), part or
  obstacle (any non-empty unique name) — new journal steps
  `TargetName` / `ObjectName`; a backup's routine, target or work object
  renamed as a whole word in every module (`ImportedCell::rename`;
  strings and `!` comments untouched; identifier check; name in use
  refused), one apply and one build. RAPID's identifier rule is the one
  already verified (A2).
- **Mouse modes** (`settings::NavMode`, `ui/navigation.rs`): Standard
  (unchanged default), Middle button turns (SolidWorks style), Ctrl and
  Ctrl+Shift with the left button, Middle button turns with Shift+middle
  panning, Alt with the mouse buttons; turning about the point under the
  pointer (`Camera::orbit_about`, the point stays on its pixel —
  unit-tested; marked while turning), zoom toward the pointer, inverted
  wheel; `settings.navigation`. The SolidWorks mapping was checked against
  SolidWorks' own online help (middle-drag rotates, Ctrl+middle pans,
  Shift+middle zooms). **No preset is named after RobotStudio**: ABB's
  documentation could not be fetched here (403) and no reliable second
  source was found, so its mapping is not claimed; the modes are named by
  their buttons. The best default, as asked: Standard stays (no user's habits
  broken); turning about the pointer is on by default because it keeps
  the part under the cursor in view.
- **Tidier Properties**: cards (kind, name, Rename… on top; a short
  property table; actions) for backup targets, routines, work objects and
  moves and for station parts and targets; less used sections
  (configurations, holes, display, auto-configure) start closed with
  their explanation on the header's hover; Scale presets moved into a
  Units menu; Delete… on a station target always asks. The 3D part menu
  lost its repeated entries (one Program a plate, on the face clicked).
  Preferences scrolls (`min_scrolled_height`) and puts short choices in
  rows.
- No new dependency, no new assumption, no RAPID fact beyond A2.

## Clear 3D lines and a measuring tool — 2026-12-17 (b)

User: lines, targets and paths were hard to see — make every 3D line's
stroke customizable in Preferences, with preset thicknesses and colours on
the View tab, the selected thing bold; and a fully fledged measuring
tool: units switched by hotkeys, measurements relative to any user frame
(default: the station's own), scaling relative to a frame's axes, impressive overall.

- **Why the lines were hard to see**: they were drawn with wgpu's
  `LineList` topology, which is always one pixel wide (wide lines are not
  portable in WebGPU). Now every line is an instanced screen-space band
  (two triangles per segment, `render/mod.rs`, `scene.wgsl`), as wide as
  its **pen** says, with an optional outline (halo) drawn under it and a
  separate pass for what lies behind solids (hidden / dimmed / shown per
  pen). No new dependency.
- **Pens and roles** (`openstation_app::look`): 14 pens set the width and
  "behind solids" (Grid, World axes, Frames, Targets, Paths, Selected,
  Under the pointer, Previews, Tool trace, Measurements, Reach and boxes,
  Check marks, Tool and running move, Part edges); 18 colour roles set the
  colour (MoveJ/L/C, trace, axes, grid …). A weight (0.7×, 1×, 1.5×, 2.2×)
  multiplies every width; widths are clamped to 0.5–12 screen points.
  Colour sets: Standard (the default), Vivid, Colour-blind safe
  (the Okabe–Ito palette: Okabe & Ito, "Color Universal Design",
  2002/2008), Print (darker, for the light theme; Auto picks it there).
  The selected path/target/frame uses the Selected pen (3.8 pt default)
  and is drawn after the rest. Kept in the per-user settings file as
  `lines.*` lines; one global (`look::sync` each frame, a generation
  counter) feeds the renderer and the overlays.
- **Measuring** (`openstation_app::measure`, `ui/measurewin.rs`): seven
  kinds (distance, chain, angle, circle, point, frame to frame,
  clearance). Points are anchored — a free point, a point on a part (kept
  in the part's frame so it follows the part), or a whole frame (target,
  work object, part, robot base, TCP) — so kept measurements are read
  again from the live station every frame. Readings are in a chosen frame:
  `measure.frame` (none → the station's **work frame**, new
  `AppState::work_frame`, the frame teaching already used — one default
  for both, as the user asked). Frame to frame gives the turn as Z-Y-X
  Euler angles (glam's `EulerRot::ZYX`) and the total turn.
  Clearance is the nearest point over the part's triangles (Ericson,
  "Real-Time Collision Detection", §5.1.5), cached per frame in the
  window. A closed chain's area is Newell's (half the length of the sum
  of edge cross products: right for any planar polygon, a best-fit for a
  bent one). A circle through three points is the circumcircle; an exact
  hole is the CAD circle (STEP/SAT) nearest the click.
- **Units**: mm, cm, m, in (25.4 mm exactly), ft (304.8 mm exactly), µm;
  degrees or radians; decimals per unit unless set. Only the display
  changes: typed numbers in the rest of the program stay millimetres and
  degrees (the engine's contract). Kept in the settings as `measure.*`.
- **Scaling** (`AppState::scale_items`, command `scale`): about a fixed
  point along a frame's axes. A part's mesh is scaled in its own frame:
  per-axis factors only when its axes lie along the frame's (otherwise
  the result would be sheared, which a part pose cannot hold) — refused
  with the reason, uniform always allowed. Exact circles are kept when
  they stay circles (`CircleFeature::scaled`) and dropped otherwise
  (reported). Work objects and targets move (their orientation kept);
  parents before children so nothing moves twice; one `Step::Batch`. A
  backup's targets: one `set_targets_world` edit, one build.
- **Saved with the station**: optional keys `work_frame`, `measures`
  (each kept measurement as its `measure` command text) and
  `measure_frame` in the `.ostation`; older files read unchanged, no
  version bump (a newer file opened by an older build ignores them).
- **UI rules kept**: every window action runs an engine command
  (`view.lines`, `measure`, `measure.*`, `frame.work`, `scale`); the
  Preferences sliders keep a draft while dragged and commit through the
  engine on release (one settings write). `#` starts a comment in a
  command, so colours are typed `ff8800` or quoted.
- **Ribbon room**: the Geometry tab overflowed at 1600 px with the new
  group, so its View group left (the View tab has it) and Measure is one
  large button; the kinds are in the window and in the 3D right-click
  ▸ Measure menu.
- No new dependency, no RAPID or robot fact.

## Rename in place and many at once, with the targets of the paths — 2026-12-18

User: rename by a slow second click on a tree row's name; rename many
selected things at once from a template with prefixes and suffixes,
iterating through them; rename sub-items too (several paths, and the move
instructions inside them); research it; keep the command engine complete.

- **Research** (how others do it):
  - Windows Explorer's slow click: a click on an item that is already
    selected starts renaming only when no other click comes within the
    double-click time (Raymond Chen, *The Old New Thing*,
    devblogs.microsoft.com/oldnewthing); Tab / Shift+Tab while renaming
    commits and moves to the next / previous file (winaero.com, "Rename
    files consecutively with Tab key in File Explorer").
  - PowerToys PowerRename (learn.microsoft.com/windows/powertoys/
    powerrename): find/replace on names, a counter with start, increment
    and padding.
  - RobotStudio: users ask for renaming targets with a start number and
    increment and find it limited (forums.robotstudio.com "small feature
    request"; tech-community.robotics.abb.com "Rename targets in one
    rutine"); a known add-in renames a path's `Target_xxx` to `pxxx`
    ("Puime's AddIn 4.0"). Renaming targets *through* the paths that use
    them is the missing piece; we do that.
- **In place** (`ui/inline_rename.rs`): the trees call one hook after each
  renamable row. A plain click on the name of the row(s) standing for the
  one selected thing starts a wait of egui's double-click time
  (`InputOptions::max_double_click_delay`, 0.3 s, at least 0.25 s); any
  other press, a drag, or a selection change cancels it; a double-click
  never starts it. The field is drawn over the label on the row that was
  clicked (its egui id: a path shown both at its place and as a call opens
  where it was clicked). Esc is handled before the keyboard shortcuts and
  consumed (egui drops a field's focus on Esc at the start of the frame,
  so the shortcut for Esc would otherwise also clear the selection). Focus
  is followed by the field's id in egui's memory, not `Response::
  has_focus`, which in egui 0.38 is also false while the OS window lacks
  the keyboard (found with the scripted run: Tab was missed). Commits run
  the engine's `rename` through the command queue (a backup's in the
  background, queued behind a running edit).
- **A move is renamed by its target**: a RAPID move instruction has no
  name of its own (`MoveL p10, v100, z1, tool0`); what the tree shows for
  a move is its target. Renaming a move renames that target, and every
  move to it follows. A backup move without a named target (an inline
  expression) has nothing to rename and says so.
- **One check for every way in** (`rename::name_problem`): empty; a RAPID
  name (letter, then letters/digits/`_`, at most 32 — the existing
  `program::check_ident`); not a reserved word (`rapid_core::lexer::Kw`,
  verified list); not the name of a RobotWare 6 instruction, function or
  data type (`rapid_core::target::rw6_catalog`, manual 3HAC050917-001) —
  **an OpenStation choice, not a cited RAPID rule**, so a target is never
  called `MoveL` or `Offs`; paths and routines are not called `main`, and
  a backup's `main` keeps its name; not in use (a station's paths, targets
  and objects; a backup's every word, as before) unless this batch renames
  that name away; not given twice in the batch. The single `rename
  name= to=` now goes through the same plan (before, a path could be
  renamed to `MoveL`).
- **Many at once** (`rename::{Pattern, Batch, Plan}`): Find/Replace on the
  name first (ASCII capitals ignored unless asked), then the template's
  tokens `{name}` `{num}` (the digits the name ends with) `{n}` `{n:K}`
  (K ≤ 12) `{path}` (a path's own new name; a target's: the new name of
  the path it is renamed for) `{wobj}`, then prefix and suffix; an unknown
  token or an unclosed brace is an error before anything is planned.
  Targets of the paths named: in the order their moves first use them,
  each once (the first path wins), the counter starting again in each
  path unless asked (`each=false`); the preview notes the other paths that
  use a renamed target (their moves follow).
- **Applying**: nothing changes while any row has a problem. A station's
  renames are simultaneous — path names by index and calls remapped
  through one old→new map, so swaps work — recorded as one `Step::Batch`
  (the program before, then each target's and object's old name). A
  backup's: `ImportedCell::rename_many` validates all pairs, builds one
  whole-word map and patches every module in one pass (one edit, one
  build, one undo step); `rename` is now that with one pair. 1 200 targets
  of a routine: 0.96 s in the debug test build, 0.117 s optimized, one build.
- **Engine**: `rename` takes `name=` lists, `*` patterns, `@sel`, moves
  (`Path:1-3`), `path:P` / `wobj:W` (their targets); `to=A,B,C` or
  `template=` `prefix=` `suffix=` `find=` `replace=` `case=` `start=`
  `step=` `digits=`; `targets=` `tstart=` `tstep=` `tdigits=` `each=`;
  `dry=true` lists `old -> new` rows with problems and notes. The Rename
  window's preview is `api::rename_preview` on the very call the window
  sends (with the names in use gathered once per program state), so the
  window and the command can never disagree.
- No new dependency.

## ADR-013: AI assistant, MCP server and extensions (M8) — 2026-12-21

**Status:** approved by the user on 2026-12-21: the scope, the crate-map change and the acceptance criteria in [milestones/m8-ai.md](milestones/m8-ai.md). architecture.md is updated to match.

**Context.** The user asked for three things:
- a harness that connects OpenStation to any LLM provider, with conventional and modern authentication, compaction, context control and usage control;
- a way for users to develop the features they need inside OpenStation, in a Developer section switched on in Preferences;
- an MCP server so other AI apps can build robot programs in the station, fully practical and asking the user when input is needed.

**Decisions (the user's answers, 2026-12-21).**
- **Building features**: extensions first, then a source mode.
- **Extension language**: Python. The user asked for the easiest option for extension authors and lifted the constraints of this build PC.
  - Engineers and AI models know Python best, and its libraries (numpy, scipy, openpyxl) are what extension authors want. It is also the norm for CAD and robotics extensibility (Blender, FreeCAD, RoboDK, Rhino).
  - Extensions run as separate processes speaking JSON-RPC to OpenStation through an SDK, so a crash cannot take OpenStation down. KiCad's move to an out-of-process plugin API was for the same reason.
  - Considered and set aside:
    - Rhai: AI models write it less reliably.
    - JavaScript (Boa): larger, and less familiar to robot engineers than Python.
    - Starlark: not real Python, so no libraries.
    - CPython embedded in the process: no sandbox, a crash takes the app down, and it ties OpenStation to one Python version.
- **Python runtime**: managed by OpenStation with `uv`. The user approved the PSF licence of the runtime, which is outside the MIT/Apache/BSD/ISC/Zlib list. It is not linked; it is downloaded like the build tools.
- **MCP**:
  - It works on the open window, else a headless instance.
  - This computer only: stdio, and loopback HTTP with the local-API key and an `Origin` check.
  - Both spec generations: 2026-07-28 (stateless) and 2025-06-18 / 2025-11-25 (`initialize`).
  - Questions go through the client's input request, then the window, then text.
- **Providers**: all kinds. **Secrets**: the OS credential store.
- **Permissions**: Plan / Ask / Auto, default Ask, with an always-ask list. The same rules cover the assistant, MCP clients and extensions.
- **Data to cloud providers**: sent freely (the user's decision), with a per-chat sent-data log.
- **Usage**: token and money budgets, with a dated, editable price table. No IT policy file.
- **Placement**: new milestone M8, worked now while the M2–M7 open items stay open. The user approved working it out of roadmap order.

**Architecture (approved).**
- Two new UI-agnostic crates, with no rendering dependency:
  - `ai-core`: providers, wire formats, authentication, HTTP, streaming, context, compaction, usage, secrets.
  - `mcp`: JSON-RPC 2.0, MCP server and client, transports.
- The station tool layer, the assistant session and the extension host live in `openstation-app`, which owns `AppState` and the command engine. Dependency direction is unchanged.
- **Offline-first**: network is also used for AI providers, but only when the user switches the assistant on. With it and MCP off, OpenStation opens no network connection, and that is tested.

**Dependencies (planned; a justification line is added when each is added).**
- `serde_json` (MIT/Apache), direct.
- **Windows HTTPS through WinHTTP** in the existing `windows-sys`. There is no new crate, and company proxies (PAC/WPAD, NTLM/Kerberos proxy sign-in) and company root certificates work as they do in the browser. A Rust TLS stack would not handle authenticated proxies.
- **macOS/Linux HTTPS**: `ureq` + `rustls` + `rustls-platform-verifier`.
- **Secrets**: `keyring` for macOS/Linux; Windows Credential Manager through `windows-sys`.
- **Not taken**:
  - `tokio`/`rmcp`: OpenStation runs on std threads, and an own MCP layer keeps both spec generations.
  - Markdown or tokenizer crates.
  - An RSA crate: Google service accounts go through a token helper.

**Facts to verify when building** (references.md policy):
- every provider endpoint and field, every auth flow, and the MCP spec text;
- Sign in with ChatGPT eligibility for an open-source desktop app (documented for open-source apps; untried);
- that Claude subscription sign-in is reserved for Anthropic's own apps (reported February 2026), checked on Anthropic's page before the UI says so;
- prices and context windows, shipped dated with sources.

**Sources.**
- MCP changelog 2026-07-28: https://github.com/modelcontextprotocol/modelcontextprotocol/blob/main/docs/specification/2026-07-28/changelog.mdx
- Sign in with ChatGPT: https://developers.openai.com/siwc/quickstart
- Claude subscription sign-in in third-party apps (reported): https://winbuzzer.com/2026/02/19/anthropic-bans-claude-subscription-oauth-in-third-party-apps-xcxwbn/

## M8 stage 1: the station tool layer and the MCP server — 2026-12-21

Built to ADR-013, verified against the MCP specification texts of 2026-07-28 and 2025-11-25 (pages read 2026-12-21; see the sources in [milestones/m8-ai.md](milestones/m8-ai.md)).

- **New crate `mcp`** (UI-agnostic; depends only on `serde_json`). It holds JSON-RPC, the protocol for both generations, the stdio and HTTP transports, base64, and SHA-256/HMAC.
  - **Dependency: `serde_json`** (MIT OR Apache-2.0), direct in `mcp` and `openstation-app`. MCP and AI applications' settings files are deep, varied JSON. It was already in the build through gltf. No new crate entered `Cargo.lock`.
- **Versions.** 2026-07-28 requests are recognised by `_meta["io.modelcontextprotocol/protocolVersion"]`. Anything else belongs to the 2025 handshake.
  - `initialize` answers the client's version when it is 2025-11-25, 2025-06-18 or 2025-03-26, and otherwise the newest of those (the 2025 specs: answer another version, not an error).
  - `server/discover` lists only 2026-07-28 in `supportedVersions`. The −32022 error lists all four.
- **Questions across rounds.** A 2026 client retrying after `input_required` sends only that round's `inputResponses`, so the answers of earlier rounds go back as `requestState`.
  - The spec says the server must check it, so it is HMAC-SHA-256 signed, under a key made fresh each run.
  - SHA-256 is written again in `mcp` (the `backup` crate has its own): a UI-agnostic protocol crate does not depend on the backup crate. Both are checked against FIPS 180-4 vectors.
- **Tool names.** Engine commands become tools with `.` and `-` turned into `_` (`path.from-targets` → `path_from_targets`). Dots are allowed by MCP, but AI providers' tool APIs commonly allow only letters, digits, `_` and `-`.
  - Every tool has an output schema, so every result carries `structuredContent`: `ok`, `command`, `message`, `rows`, `changes`, `applied`, `preview`.
  - `mcp.*` commands are not offered, so a client cannot raise its own permissions.
- **Changes are tried on a copy.** `AppState::scratch` copies the station, program, backup and journal (`RobotInstance` became `Clone`). The difference is listed: moves grouped by the same offset and turn, new and deleted things, paths, module texts, the robot. It does not touch the user's redo history, unlike running and undoing the change.
  - A preview kept for `apply` carries a fingerprint of the station. If the station changed since, `apply` refuses.
  - In headless Ask mode, calling `apply` on a preview is the user's consent: the client showed the preview first.
- **Always asks, in every mode:** `open`, `save`, `import`, `station.new`, `export.*`, `measure.export`. They are not tried on a copy. Plan refuses them.
- **Unknown names.** The engine's `ApiError` gained `unknown`, set where a name names nothing. The tool layer turns it into "which did you mean?", with the names alike, ranked by `agent::fuzzy`:
  - the same letters and digits;
  - one name containing the other;
  - shared words, split at case, digits and punctuation;
  - edit distance with neighbour swaps (optimal string alignment).
- **Face frames** (`faces.rs`). `Part.top`, `Part.bottom`, `Part.±x`, `Part.±y`, `Part.center`, `Part.largest` are frames computed from the part's mesh in world coordinates.
  - A side is the outermost flat region facing that world direction: normals within ~5°, on the farthest plane within max(0.5 mm, 1e-4 × the part's diagonal).
  - The frame sits at the area-weighted centre, Z along the outward normal, X along the part's X laid onto the face.
  - `refs::frame` accepts them wherever a frame is taken (`align to=`, `place frame=`, `move frame=`). An exact name always wins, so a name with a dot still works.
- **The window's port.** MCP shares the local API's port and key.
  - A connection that sends `mcp` after the key speaks MCP over lines: that is what `openstation-app --mcp` forwards to.
  - `POST /mcp` with `Authorization: Bearer <key>` is Streamable HTTP.
  - Behaviour change: any other HTTP request on the port now gets an HTTP 404, where it used to get a JSON line. Nothing reaches the window either way (`local_api_stop.rs` checks both, with MCP off and on).
  - Turning MCP on starts the local API server if it was off. The line commands then also answer holders of the key, which is the same trust: the key file.
- **Questions to a 2025 client over HTTP** are not carried: there is no server stream, and the spec's server-to-client requests travel on SSE. The window asks instead, or the text fallback does. On stdio, 2025 clients get `elicitation/create` (form mode named only for 2025-11-25).
- **`view`** crops the window's screenshot to the 3D view and shrinks it to at most 1 024 px (mean of the covered pixels).
  - It is encoded by a new compressing PNG writer (`shot::encode_png_small`): rows filtered None/Sub/Up, then fixed-Huffman deflate with LZ77 (RFC 1951). A 760 × 801 view went from 2.4 MB to 235 KB.
  - A test inflates it back to the pixels.
  - Headless has no renderer, so `view` says so (an offscreen render is open work).
- **Adding OpenStation to AI applications** (`mcp.setup`). Formats were read from each application's documentation on 2026-12-21:
  - Claude Code: `claude mcp add --transport stdio --scope user openstation -- <exe> --mcp`, shown to run.
  - Claude Desktop: `claude_desktop_config.json`, under `mcpServers`.
  - VS Code with GitHub Copilot: `~/.copilot/mcp-config.json` (or `$COPILOT_HOME`), under `mcpServers` with `type: stdio`.
  - Codex: `~/.codex/config.toml`, `[mcp_servers.openstation]`.
  - Cursor: its documentation URL redirected to an unrelated host, so its entry is shown, not written [UNVERIFIED].
  - Writing keeps every other setting. It is two clicks (*Write its settings*, then confirm) and is never offered to AI clients.
- **Sources read 2026-12-21:**
  - https://code.claude.com/docs/en/mcp
  - https://modelcontextprotocol.io/docs/develop/connect-local-servers
  - https://code.visualstudio.com/docs/agents/reference/mcp-configuration
  - https://learn.chatgpt.com/docs/extend/mcp?surface=cli (the Codex MCP page's redirect)

## Microsoft Copilot as an MCP client — 2026-12-21

The user asked for a Microsoft Copilot section. Microsoft's pages, read 2026-12-21, show several routes, and only some reach a local stdio server.

- **GitHub Copilot, VS Code and CLI**: `~/.copilot/mcp-config.json` (or `$COPILOT_HOME`), under `mcpServers`, `type: stdio`. This was already offered as "VS Code (GitHub Copilot)"; it is now listed as "GitHub Copilot (VS Code, CLI)" (id `github-copilot`, `vscode` still accepted).
- **GitHub Copilot in Visual Studio** (2026, or 2022 17.14+): `%USERPROFILE%\.mcp.json`, under `servers`. Microsoft's page shows `servers`, but its text also speaks of "an array of server objects … `transport`", which contradicts the example. The entry follows the example: `{"type": "stdio", "command", "args"}` [UNVERIFIED in Visual Studio].
- **Windows on-device agent registry (ODR).**
  - Hosts listed by Microsoft: GitHub Copilot agent mode in Visual Studio and VS Code, Windows' Settings and File Explorer connectors, Microsoft Agent Framework. Microsoft Copilot and Microsoft 365 Copilot are not listed.
  - A local server is registered with `odr.exe mcp add <MCPB manifest.json>`. It needs Windows build 26220.7262 or later, and the pages mark it pre-release.
  - Directly installed (unpackaged) servers run only when the user turns on Settings > System > Advanced > AI components > *Reduce protections for agent connectors*. Contained servers must be MSIX-packaged.
  - Windows needs `_meta["com.microsoft.windows"].static_responses` with `initialize` and `tools/list`, and the manifest's `name` and `version` must match the server's answers.
  - OpenStation therefore writes an MCPB 0.3 binary manifest (`server.mcp_config.command` = the program's absolute path, `args: ["--mcp"]`) beside its settings (`mcp-bundle\manifest.json`). It fills `static_responses` with the server's own answers, produced by the same protocol code, so they match. On the user's confirming click it runs `odr.exe mcp add`.
  - The MCPB spec gives no rule on an absolute command path outside a bundle, so this is an ASSUMPTION. `odr.exe` is not on this PC, so registration is [UNVERIFIED]. Whether a contained or unprotected ODR server can reach the window's 127.0.0.1 port is not stated by Microsoft [UNVERIFIED]; headless mode works without it.
- **Microsoft 365 Copilot and Copilot Studio**: "a working MCP server with a publicly accessible HTTPS endpoint"; Copilot Studio takes a server URL, Streamable HTTP. OpenStation's MCP stays on this computer (the user's decision, ADR-013), so these are shown with why, not offered.
- **Consumer Microsoft Copilot**: no official page found that lets users add their own MCP servers. It is not offered.
- **Sources (read 2026-12-21):**
  - https://learn.microsoft.com/en-us/windows/ai/mcp/overview
  - https://learn.microsoft.com/en-us/windows/ai/mcp/odr-tool
  - https://learn.microsoft.com/en-us/windows/ai/mcp/servers/mcp-manual
  - https://learn.microsoft.com/en-us/windows/ai/mcp/servers/mcp-server-overview
  - https://learn.microsoft.com/en-us/windows/ai/mcp/servers/mcp-containment
  - https://learn.microsoft.com/en-us/windows/ai/mcp/servers/mcp-mcpb
  - https://github.com/modelcontextprotocol/mcpb/blob/main/MANIFEST.md
  - https://learn.microsoft.com/en-us/visualstudio/ide/mcp-servers
  - https://learn.microsoft.com/en-us/microsoft-copilot-studio/mcp-add-existing-server-to-agent
  - https://learn.microsoft.com/en-us/microsoft-365/copilot/extensibility/plugin-type-mcp-servers
  - https://learn.microsoft.com/en-us/microsoft-365/copilot/extensibility/configure-plugin-mcp-servers
- **Update, same day: Microsoft 365 Copilot and Copilot Studio removed.** The user asked to remove them unless there is a workaround. The only one is to expose OpenStation's MCP server on the internet through a tunnel (dev tunnels and the like), with a published Microsoft 365 plugin or agent pointing at it. That contradicts the user's ADR-013 decision to keep the server on this computer only, so the entry is gone. `mcp.setup client=microsoft-365` no longer exists.

## M8 stage 2: the assistant and its providers — 2026-12-21

Built to ADR-013 on the user's request to continue developing the harness and the assistant integration, researching and choosing the best approaches.

- **New crate `ai-core`** (UI-agnostic): wire formats, streaming (SSE), sign-in, keys, retries, context estimates, compaction requests, usage, prices and budgets.
  - **Dependencies:** `serde_json` (already in the build) and, on Windows, the `windows-sys` 0.61 the app already uses (ADR-012) with the features `Win32_Networking_WinHttp` and `Win32_Security_Credentials`. No new crate entered `Cargo.lock`.
  - **`unsafe`:** the WinHTTP and Credential Manager calls are FFI. Each block has a `SAFETY:` note (buffers sized by the API's own answer, handles closed by a guard).
- **Our own wire formats, no SDKs.** There is no official Rust SDK for any of these providers, and a C compiler is not available on this PC. Four formats cover every preset:
  - Anthropic Messages (`anthropic-version: 2026-10-21`): adaptive thinking shown as summaries, `output_config.effort`, top-level `cache_control`, `eager_input_streaming` on tools, and server-side `fallbacks: "default"` with the `server-side-fallback-2026-07-01` beta for the models that take it. No `temperature` (refused on this API version) and no forced `tool_choice` (refused by the current models).
  - OpenAI Responses (`store: false`): stateless; reasoning items come back with `encrypted_content` and are sent back as they came.
  - OpenAI Chat Completions: for OpenAI-compatible servers (Ollama, LM Studio, OpenRouter, company gateways). `max_completion_tokens` for OpenAI itself, `max_tokens` for the rest. A tool result's picture goes in a user message after it, because tool messages are text only.
  - Gemini `streamGenerateContent?alt=sse`: `thoughtSignature` stays in the part it came with. Google now recommends its Interactions API for new work, but `generateContent` is still supported and its function-calling replay is documented, so stage 2 uses it.
- **HTTPS through WinHTTP.** Windows handles the proxy, PAC files, company proxies that sign in, and company root certificates. Local servers (`localhost`, `127.0.0.1`, `::1`) skip the proxy. macOS and Linux get a transport in stage 3; until then `ai_core::http::system()` there answers "not available on this system".
- **Keys:** in Windows Credential Manager (generic credentials, `OpenStation/ai/<provider>`, kept on this computer), from an environment variable, or from a token command whose answer is kept for its time-to-live. For example, `ant auth print-credentials --access-token` signs in with the Claude Console without a key. A command's token is forgotten after a 401 or 403.
  - Keys are never in settings, chats, logs or the transfer archive. `key=`, `token=`, `secret=`, `password=` and `api_key=` show as `••••` in the Command line and its history.
- **Retries:** at most 4, for 408, 409, 429, 500, 502, 503, 504, 529, a dropped connection or an "overloaded" event, and only before anything was shown.
  - The wait is OpenAI's `Retry-After-Ms`, else `Retry-After` (at most 60 s), else 1, 2, 4, 8 s.
  - `x-should-retry: false` and money 429s (quota, billing, credit) are not retried.
- **The chat (`assistant::Session`).**
  - One model turn at a time runs on a worker thread, so the window never waits. Stop drops the turn at once (the thread ends by itself), and tool calls not run yet are answered "stopped".
  - Tool calls go through the same tool layer and cards as MCP clients. The window runs them with its change and question cards; `ai.ask` and scripts run them at once.
  - Its system prompt and tools are fixed when the chat starts. Its history is append-only until a compaction. Anthropic's preserved thinking and every provider's prompt cache need an unchanged prefix.
  - Words typed after a stopped round, or after a summary, join that user message rather than starting a second user message in a row.
  - 40 turns in a row without the user pause the chat and ask how to go on: an OpenStation choice, a guard against loops.
- **Modes.** The assistant has its own Plan / Ask / Auto (`ai.mode`, kept in `ai.json`, default Ask), apart from what MCP clients may do (`mcp.mode`): two kinds of trust. Without a window, Ask works as Plan because nobody is there to approve. The always-ask list (opening, saving, importing, new station, exports) holds in every mode, as for MCP.
- **AI clients get no `ai.*` command.** Over MCP, an AI cannot read keys, raise a budget, or change the assistant's mode.
- **Compaction: the "simple" shape**, which keeps preserved thinking valid.
  - The conversation becomes one message: the summary, then the last two requests and the answers since, word for word, then the pinned notes.
  - It never happens in the middle of a tool round. Automatically, it happens when the context passes its share (default 80 %) and the messages hold enough to be worth it (a quarter of that share, at most 4 000 tokens). Instructions and tool definitions are not counted there, because a summary cannot shrink them.
  - The summarizer gets the transcript without what the user left out, and the focus they gave (`ai.compact focus=`). The transcript the user sees keeps everything, with a marker where it was summarized.
- **Context estimates:** 3.6 characters a token and 1 600 tokens a picture, corrected after each turn by what the provider counted. The meter shows the parts (instructions, tools, messages, pictures).
- **Usage and budgets.**
  - Every turn goes to `ai-usage.jsonl` beside the settings, with its cost when the model is priced (`ai.usage path=` writes CSV).
  - Budgets per chat, day and month, in money and tokens. Near the budget (80 %) the panel warns. At 100 % nothing is sent until the user says go on for this chat (`ai.continue`).
  - The prices are a dated catalog (US$ per million tokens, read 2026-12-21) that the user can override with `prices.json` (`ai.prices path=` writes a template). A gateway's `provider/model` name finds the model's price.
- **Not done in stage 2** (unticked in the milestone): budgets per provider; tool search (the small tool set — `command` with `help` — stands in for models with little context); per-message cost shown in the chat (it is in the ledger); a live check with a real provider.
- **ASSUMPTIONS:** the OpenRouter preset's model `openrouter/auto` and the Ollama preset's `qwen3` are names from those services' documentation pages as read, not checked against a running server. The price catalog is as read on 2026-12-21 and can be wrong later, which is why it is editable.
- **Chats** are kept in `ai-chats/<id>.json` beside the settings, pictures included as base64 (a `view` is about 200–300 KB). Verification runs keep everything in memory: settings, keys, chats and the ledger.
- **Command names:** `ai.continue` (not `ai.go_on`): engine names are lowercase letters, `.` and `-`.
- **Sources (read 2026-12-21):**
  - Anthropic: the claude-api reference bundled with Claude Code (Messages API, adaptive thinking, effort, prompt caching, refusals and fallbacks, preserved thinking, compaction guidance); https://platform.claude.com/docs/en/build-with-claude/refusals-and-fallback
  - OpenAI: https://developers.openai.com/api/reference/resources/responses/methods/create.md · https://developers.openai.com/api/reference/resources/responses/streaming-events.md · https://developers.openai.com/api/reference/resources/chat/subresources/completions/methods/create.md · https://developers.openai.com/api/reference/resources/chat/subresources/completions/streaming-events.md · https://developers.openai.com/api/docs/guides/function-calling.md · https://developers.openai.com/api/docs/guides/images-vision.md · https://developers.openai.com/api/docs/guides/reasoning.md · https://developers.openai.com/api/docs/guides/rate-limits.md · https://developers.openai.com/api/docs/guides/error-codes.md · https://developers.openai.com/api/docs/models.md · https://developers.openai.com/api/docs/pricing.md
  - Gemini: the Gemini API documentation (generateContent, function calling, thinking and thought signatures, pricing), read by a research agent; its page addresses were not recorded.
  - Local servers: https://docs.ollama.com/api/openai-compatibility · https://docs.ollama.com/capabilities/tool-calling · https://lmstudio.ai/docs/developer/openai-compat

---

## Publication and the plan to finish — 2026-12-23

**The plan.** The user asked for a plan to finish every milestone, research into the best way to do it, and then the work. The result is [completion-plan.md](completion-plan.md): 198 work packages, each with a brief in `docs/plan/`.
- **Method.** One researcher per area wrote a brief with sourced facts. A second agent re-checked each brief against its sources (about 480 facts confirmed, about 160 corrected). A critic compared the briefs and found 26 conflicts and 11 items no brief covered. Each brief was then brought in line with one list of decisions.
- **The decisions** are in [plan/README.md](plan/README.md) (D1–D31 and the lead notes). Each becomes an entry here when its package is built. Those that change the crate map, an earlier ADR, the licence list or the reading of an acceptance box wait for the user and are listed in completion-plan.md, "Decisions waiting for the user".

**The remote.** The user gave a GitHub repository for CI and decided, asked directly:
- the repository will be public;
- commits carry the GitHub no-reply address, set for this repository only;
- the history is published as one new commit made from the checked files; the local history before it stays offline and is never pushed (it still holds the text redacted on 2026-12-04);
- licence texts `LICENSE-MIT` and `LICENSE-APACHE` are added, with the copyright holder "The OpenStation Authors".

**Before publication.** Every tracked file was read in full by auditing agents (about 165,000 lines in two passes, the second because two groups of files had only been pattern-scanned), and the whole tree was swept with patterns. Changed as a result:
- the reference log of the user's cell sample: the part's dimensions, a detail of the cell, the controller's full option list and the exact build numbers are generalised, and the default module name of the user's program is no longer written out;
- word-for-word quotations of the user's chat messages in this log, in progress.md and in one milestone file are replaced by paraphrases that keep each decision and its date;
- one nickname of a real backup in progress.md;
- the notes about the history rewrite, now done;
- `README.md` describes the program (it still described the original documentation pack); `.gitignore` also keeps local archives and per-user tool settings out.

This is a privacy redaction to an otherwise append-only log, like the one of 2026-12-04. Nothing technical was removed: counts, timings and the facts each ADR rests on are unchanged.

**A licence finding to settle.** The allowed list is MIT / Apache-2.0 / BSD / ISC / Zlib (conventions.md). Since ADR-001 the UI library has brought in, through its text rendering:
- `epaint_default_fonts 0.38.0`: `(MIT OR Apache-2.0) AND OFL-1.1 AND Ubuntu-font-1.0` (its fonts are compiled into the program);
- `yoke`, `zerofrom`: `Unicode-3.0`; `unicode-properties`: `(MIT OR Apache-2.0) AND Unicode-3.0`.

These are permissive licences for fonts and Unicode data, but they are outside the list, and nothing recorded an exception. Accepting them (with their texts in the third-party notices that the release packages add) is the user's decision and is asked for. The alternative is replacing the UI library's fonts and text shaping.

---

## Wave 1 of the completion plan — 2026-12-23

Sixteen packages of [completion-plan.md](completion-plan.md) were built, each in its own checkout, reviewed by a second agent, fixed, and integrated into `main` on 2026-12-23: ENG-1, M1-a1, M1-a4, M2-a1, M2-a2, M2-c1, M2-c2, M2-d1, M2-d2, M3-a1, M3-c1, M3-c2, M6-a1a, M6-a1b, M8-3b-1, M8-5b3a. This entry holds their decisions, assumptions and sources as each package recorded them.

**Plan decisions now implemented** ([plan/README.md](plan/README.md)):
- **D4** (robot descriptions and their link shells live in `station-model`; `kine` builds its model from a description): implemented by M2-d1 (the catalog, `RobotModel::from_description`) and M2-d2 (`shells`, `shell_pieces`).
- **D11** (shared primitives as small private modules until a `codec` crate is decided): implemented by M6-a1a (`controller-comms/src/hash.rs`), M6-a1b (HTTP head and chunked reading, marked as candidates) and M8-3b-1 (`ai-core/src/crypto.rs`). Each carries `// Shared-primitive candidate: see docs/completion-plan.md (codec)` and the standard test vectors. The `codec` crate itself still waits for the user.
- **D15** (`api::Spec` gains an explicit kind; lead note L2): implemented by ENG-1. M2-a2 sets the kind of the four commands it adds.
- **D31** (one span stripper, one signature table; lead note L4): implemented by M1-a1 (`rapid_core::ast::normalize`) and M1-a4 (the RobotWare 6 signature table and its generator).
- Also: D18 (golden files and `compare_or_bless`) for `rapid-core`, by M1-a1. D6 (`netguard`) is still pending; M6-a1b builds its fallback shape, a gate the application hands in.

**Assumption ids.** A41 takes the next free number (the code already names it A41). The other new assumptions keep the ids their `// ASSUMPTION:` comments use: A-sig and A-sig-modes (M1-a4); A-M3-1, A-M3-2, A-M3-3, A-M3-11 and A-M3-13 (the M3 brief's numbering, A-M3-13 new); the "STEP splines" U-numbers of [plan/m2-step.md](plan/m2-step.md) (M2-c1, M2-c2); the R-numbers of [plan/m6-rws.md](plan/m6-rws.md) (M6-a1a, M6-a1b); A1 of [plan/m2-display-snap.md](plan/m2-display-snap.md) (M2-a2). Several notes asked for A-numbers at integration. Giving them here without changing the code comments would put this log out of step with the code, so plain A-numbers are left for a later change that renames both.

### Engine: the kind of a command (ENG-1)

All of this follows decision D15 and lead note L2.

1. **`api::CmdKind` and `api::Spec::kind`.** `pub enum CmdKind { Read, Edit, Setting, File, Controller }` in `crates/openstation-app/src/api.rs`; `Spec` has the field `pub kind: CmdKind`. It has no default, so a command without a kind does not compile. The type is not named `Kind` (that is the kind of a parameter).
2. **The kinds of the 99 commands of that day** (set in `api/commands.rs`, with a comment wherever the choice was not obvious):
   - `Read` (11): help, list, get, program.check, measure.list, overview, find, describe, rapid.read, ai.provider.list, ai.chat.list.
   - `Edit` (39): undo, redo, move, place, align, target.create, target.flip, target.spin, target.standoff, target.delete, target.conf, path.new, path.add, path.repeat, path.duplicate, path.reverse, path.delete, path.uncall, plate.program, steps.move, moves.move, rename, paste, path.rename, path.main, path.call, path.orient, path.from-targets, moves.set, moves.delete, shape, workobject.create, object.delete, program.sync, reach.check, autoconf, scale, rapid.write, apply.
   - `Setting` (37): select, select.clear, copy, object.hide, object.show, settings.trace, settings.navigation, view.lines, measure, measure.delete, measure.show, measure.frame, measure.units, frame.work, preview, mcp.serve, mcp.mode, mcp.setup, and every `ai.*` command but the two lists.
   - `File` (8): station.new, open, save, import, export.backup, export.program, export.geometry, measure.export.
   - `Controller` (4): robot.to, simulate, robot.joints, robot.home.
   - After M2-a2 (below) the engine has 103 commands: Read 12, Edit 43, Setting 36, File 8, Controller 4 (`object.hide` and `object.show` became `Edit`).
3. **Deviation from the brief: `edits` and the kind agree except for three File commands.** The brief asks for `edits == (kind == Edit)` for every command, and also says that a command with `edits: true` is `Edit` and that the always-ask commands are `File`. `station.new`, `open` and `import` are both: they have `edits: true` and they always ask. They are `File` (so they still ask in every mode and are never tried on a copy) and keep `edits: true` (the window's background-task rule and the wording of `preview`'s refusals read that flag). The rule that is tested: an `Edit` command has `edits: true`; a `Read`, `Setting` or `Controller` command has `edits: false`; the `File` commands with `edits: true` are exactly `station.new`, `open`, `import`. This matches the rule M8-ev1 plans ("a command with `edits: true` is `Edit`, `File` or `Controller`"). The `edits` field stays; it was not turned into a method.
4. **`agent::always_asks` takes the command, not its name.** It was `always_asks(command: &str)` over a fixed list; it is now `always_asks(spec: &Spec)`, true for `CmdKind::File`. Briefs that write `always_asks(spec.name)` or `always_asks("import.check")` pass the `Spec` instead (`api::find(name)` gives it).
5. **Two new rules in `agent.rs`.** `is_reading(spec)`: the kind is `Read` and the command is offered to AI clients (not `mcp.*` / `ai.*`). `tried_on_copy(spec)`: the kind is `Edit`; the tool call path, the tool descriptions and the change cards use it in place of the `edits` flag. `hidden` and `destructive` are still rules on the name, each with a comment that it is a candidate for a declared flag.
6. **Commands that report but can also change something are not `Read`.** `measure` (keep=true adds a kept measurement), `preview` (it keeps a pending change for `apply`), `copy` (it fills the clipboard), `ai.usage` and `ai.prices` (path= writes a file) are `Setting`; `reach.check` and `autoconf` (apply=true writes configurations) stay `Edit`. A later package that wants a read-only caller to measure or to preview needs a per-call rule (for example "no keep="), not a change of kind.
7. **Commands hidden from AI clients that write a file are `Setting`, not `File`.** `mcp.setup write=`, `ai.chat.export`, `ai.usage path=` and `ai.prices path=` write a file the user names, and `ai.test` / `ai.ask` reach a provider. The brief's test fixes the `File` set to the eight commands that always asked, so these stay out of it; AI clients are never offered them. If a later package offers any of them to AI clients or extensions, their kind has to be looked at again first.
8. **`readOnlyHint` is unchanged, and is wider than `is_reading`.** The MCP tool annotation keeps its old meaning (not an undo step and not a file command), so `select`, `simulate`, `robot.home` and the other `Setting` and `Controller` tools still carry `readOnlyHint: true`. Narrowing it to `is_reading` would change what AI clients are told. A candidate for the package that reviews the tool list (M8-ev1).
9. **Open point between two briefs: `simulate` is not reading.** The ENG-1 brief makes `simulate` a `Controller` command, so `is_reading` is false for it. The stage 5 brief (`m8-s5-extras.md`, test `is_reading_matches_the_known_lists`) expects `is_reading` to be true for `simulate`. One of the two has to change before M8-5b1 lands; ENG-1 followed its own brief and the rule "when unsure, not Read". The check behind it: with `simulate` marked `Read`, `reading_commands_change_nothing` failed, because the run replaced the last simulation and changed the station snapshot (the robot's axes are part of it).

No `// ASSUMPTION:` was added: the package uses no RAPID, RWS, robot or file-format fact.

### M1: RAPID toolchain

#### The span stripper, diagnostic hygiene and the whole-corpus round trip (M1-a1)

No `// ASSUMPTION:`, no new RAPID, RWS or robot fact, no new crate.

1. **One span stripper, public, spans only (D31).** `rapid_core::ast::normalize::{strip_spans, normalized}` replaces the private copy in `tests/format_roundtrip.rs`.
   - It zeroes every `Span` (the spans of recovered `Error` nodes included) and changes nothing else: names keep their spelling, numbers and strings their values, `Expr::Paren` and the compact form of IF stay.
   - Every pattern in the walk names every field of its node and no match has a catch-all arm, so adding a field or a variant to the AST stops the file from compiling until the stripper is updated.
   - Widening the normalization (folding identifier case, dropping parentheses) changes what the M5 and north-star comparisons prove and needs its own entry.
   - `normalized` returns `None` when the parse reports any error or yields no module; warnings do not refuse the text.
   - The walk is recursive, as the checker and lowering are, and runs on the caller's stack. The parser's nesting guard (`MAX_NESTING_DEPTH`, 512) bounds delimiters, block statements and runs of prefix operators, but not chains: `a + a + …`, `a.b.b…` and `a{1}{1}…` nest one level per link (pinned by the unit test `chains_nest_deeper_than_the_parsers_nesting_guard`: 520 links parse clean into a tree more than 512 deep). `strip_spans` was not made non-recursive, because comparing (`==`) and dropping the tree recurse the same way; the module docs say what a caller on hostile input has to do.
   - **Note for M1-a2b (the fuzzer's oracle):** bound operator and postfix chains in generated or mutated input, or run the oracle on a thread with a stack sized for them; how long a chain a default stack takes was not measured. Whether the parser's guard should bound chains too is a parser decision outside this package.
2. **The reading of "round-trip over the whole corpus" — pending the user's OK** (Question 3 of the brief). `whole_corpus_round_trips` asserts, for every corpus file and every target it names:
   - a file that lexes clean (no error token): the tree of the formatted text equals the tree of the source after `strip_spans`, compared as `Option<Module>` so recovered trees with `Error` nodes count; the parse diagnostics (severity and message, as a multiset) are the same; a source that parses without an error still does after formatting; the formatted text is a fixpoint of the formatter;
   - the one exemption: the RobotWare 8 rule that a PERS declaration stands alone on its line (kernel 3HAC098388-001 rev C §2.23, p. 48, as `src/target.rs` cites it). Formatting puts each declaration on its own line, so that diagnostic goes away; the test also asserts it **is** gone from the formatted text. It is recognised by the phrase "sharing its line with other code";
   - a file with a lexical error (the six files of `LEX_INVALID`): the formatted text still has an error and is a fixpoint. Its trees are not compared, because an unterminated string legally takes the rest of its line (the formatter contract already in this log).
   - Which files get the weaker property is pinned by name: the test fails for a file on the wrong side of `LEX_INVALID`, so a file cannot drop to the weaker property unnoticed.
3. **A parse message must not depend on what the formatter rewrites — found and fixed, exemption not widened.** The first run of the property failed on corpus file 108 for both of its targets: the hint for `\Continue` under RobotWare 8 words quoted the word as written, and the formatter upper-cases reserved words, so the message changed from `'\Continue' …` to `'\CONTINUE' …`. Fixed in the message (`check_reserved_switches` in `src/target.rs`): it names the reserved word in a fixed spelling (`\Break`, `\Continue`), as the parser's own "found 'CONTINUE'" messages already do; the caret snippet shows the letters as written. Unit test `reserved_switch_message_does_not_depend_on_letter_case`. The formatter was left alone (it upper-cases every reserved word, as documented).
4. **Caret line of `Diagnostic::render`.** The pad before the caret repeats each tab of the source line and puts a space under any other character; the pad has exactly `column - 1` characters, the same slice `LineIndex::line_col` counts. The run after the caret counts the characters of the span on its first line (the line terminator excluded), at least one. Rendering stays total: a span outside the text or inside a character still gives three lines. Not handled: a tab or a double-width character **inside** the underlined span is underlined by one `~`.
5. **Golden files: `compare_or_bless(path, text)`** in `crates/rapid-core/tests/common/mod.rs` (D18). It rewrites the file only when `OPENSTATION_BLESS` is exactly `1`, compares line by line (so a checkout with other line endings agrees, and white space at a line's end counts), and fails with `<path>: first difference at line N:` / `want:` / `got:` / `(rerun with OPENSTATION_BLESS=1 after a deliberate change)`. Note for the other crates' copies: the two older tests in `station-model` bless on any value of the variable.
6. **Snapshot blessed once** (the note docs/testing.md asks for): `tests/golden/invalid-diagnostics.txt` was created with `OPENSTATION_BLESS=1` and read entry by entry (52 files, 53 runs, 71 diagnostics): each position, caret and message was checked against its source line. Files with a problem in more than one stage show one diagnostic per stage (for example 60, 68, 72, 81, 82: the checker's and lowering's). M1-a4 re-blessed it later for its eight new files (below).
- **Deviations from the brief**, each the smallest that kept its intent:
  - `src/target.rs` and `src/parser.rs` are touched (not in the brief's file list) for decision 3; the brief's Approach 2 asks for exactly this fix when a message embeds layout. `check_reserved_switches` is crate-private; it lost its unused `source` parameter.
  - `LEX_INVALID` moved from `tests/corpus_lex.rs` to `tests/common/mod.rs`, so the lexer tests and the round-trip test share one list.
  - The brief's test text says "the optional comma after a switch". In the grammar the optional comma is the one **before** an optional argument (`v1000 \V:=1200` and `v1000, \V:=1200`; a required argument after a switch needs its comma). `strip_spans_ignores_layout_comments_and_keyword_case` tests that one.
  - The parse diagnostics are compared as severity plus message, not message alone (stricter).
  - New `crates/rapid-core/tests/normalize.rs` (not in the brief's file list): the three tests that ask "is any span left after stripping?" live there, so the reader of the trees' `Debug` text exists once (`spans_left` in `tests/common/mod.rs`). The brief's three named unit tests stay in `src/ast/normalize.rs`.
  - `crates/rapid-core/tests/corpus/README.md` gained a paragraph on the snapshot and on `LEX_INVALID`.
- **Public API:** added `rapid_core::ast::normalize` (`strip_spans`, `normalized`). Nothing public was removed or changed in signature. `Diagnostic::render` gives a different caret line only on lines with tabs before the span or with characters beyond ASCII in the span.
- **For the briefs:** M5-a1 is done in M1-a1 (lead note L4).

#### Builtin argument checks: the single signature table (M1-a4)

1. **One signature table, generated, public (D31, L4).** `crates/rapid-core/src/target/rw6_signatures.rs` is generated by `tools/gen_rw6_signatures.py` from the text of 3HAC050917-001 rev AC (the public PDF: 16,120,263 bytes, SHA-256 `0B027A9D7C569407EDD3C74D0789E0FC97B688672B9E80B261878D775EDA06B1`, 1,848 pages; fetched from ABB's library through the search.abb.com link in `tools/README.md`, kept outside the repository).
   - The types are declared once in `src/target.rs`: `BuiltinSignature { name, key, kind, page, params }`, `SignatureParam { name, alias, optional, group, mode, ty, dims }`, `SigMode { In, Var, Pers, Inout, Ref, Switch, Unknown }`.
   - `rw6_signature(name, kind)` and `rw6_signatures()` answer whatever the target; `Target::builtin_signature` answers only for RobotWare 6 below 6.16.05, and the checker uses only that one.
   - No other signature type or table exists in rapid-core; `lower.rs` keeps its own ten required-name lists (the brief leaves them; M5-b1 tests that they agree).
2. **Generator result:** `blocks: 588 rows: 500 skipped: 88 (data-type blocks left out: 8; Syntax headings outside a catalog section: 3)`. A second run reproduces the committed file byte for byte. A section gets a row only when:
   - its Syntax block reads completely (the manual's quoting and spacing slips are survived; four typo kinds are repaired and named in the review dump: a bracket closed before its type as on p. 404, a stray `]` as on p. 1040, a nested bracket around alternatives as on p. 317, a function without `'('` as on p. 1498);
   - nothing but the expected prose follows the block's end (three blocks end too early and are dropped this way: WaitWObj p. 1092, STIsClosed p. 1486, STIsOpen p. 1489);
   - the block agrees with the section's **Arguments list**: the short form under the heading has the same number, order and optionality of parameters, and each argument's own entry gives the same data type. This second reading is not in the brief; it was added because the blocks turned out to be wrong in ways that still parse: WZBoxDef orders `LowPoint, Shape` in the block and `Shape LowPoint` in the Arguments list (p. 1120); ContactL prints `\DesiredTorque` as a switch while its entry says "Data type: num" (p. 169); TriggAbsJ's block has two arguments its Arguments list lacks (p. 893). 9 sections are dropped by the data-type comparison, 4 by the short form. (A description that says "signalxx" where the block says `anytype` counts as agreeing: AliasIO p. 39.);
   - the comparison also holds the other way round (added after review): every argument entry with its own "Data type:" line names a parameter of the block or of the short form. 3 sections are dropped by it (`arguments-name`): **CapAPTrSetupAI** and **CapAPTrSetupAO** print `\MaxIncrCorr` in the block and the short form (pp. 85-86, 88-89) and `MaxIncCorr` in the argument's entry and three times in the prose; **CamLoadJob** prints `JobName` in the block and the short form (pp. 61-62) and `Name` in the entry (p. 61). The pages do not say which spelling a controller takes, so neither is faulted. A placeholder for numbered parameters is no stranger (`TPFKx` for `TPFK1` to `TPFK5`, TPReadFK p. 874). An entry whose name line the generator cannot read is not compared (five such entries in rows that stay: in ReadErrData, SetAllDataVal, SetDataSearch twice, and UIListView; for example `[ \Str1 ] ... [ \Str5 ]`).
   - Where only a spelling differs between block and short form (TPWrite: `TPText` in the block on p. 885, `String` in the Arguments list on p. 884; 8 parameters in all), the row keeps both names (`alias`) and the checker accepts either. A `|` between optional parameters counts only where both the block and the Arguments list print it (5 rows lose an exclusion this way, for example IsFile and SystemStopAction).
3. **The manual's own examples were run against the table** (`tools/manual_examples.py`, then `rapid_check --robotware 6.16.04`): 1,205 example statements, 1,104 of them without any error. Before the corrections below, 16 diagnostics contained "syntax p."; after them exactly one is left, `SetupCyclicBool m1, 5;`, which the manual itself introduces with "This condition is wrong" (p. 721). What the 16 led to, each with page and reason in the generator:
   - `NO_ROW` (an example contradicts both block and Arguments list, and the pages do not say which is right): **CopyRawBytes** (p. 172 passes five positional arguments; block p. 173 has four and `\NoOfBytes`), **WaitLoad** (p. 1066 writes `\File:=`; block p. 1067 has `\UnloadFile`), **StrFormat** (the examples on p. 1498 use `\Remaining` and `\SmartTruncate`; neither the block nor the Arguments list has them).
   - `UNCLEAR_MODES` (an example passes a literal where the block prints `variable (VAR) of num`; the row stays, that parameter's mode is `Unknown` and is not judged): `MovePnP \PnPTriggOption` (p. 495), `AxisNo` of ResetAxisDistance (p. 615), ResetAxisMoveTime (p. 617), GetAxisDistance (p. 1287) and GetAxisMoveTime (p. 1289).
   - ContactL (three of the 16) is now dropped by the data-type comparison of entry 2.
   - `OVERRIDES` (a corrected block read in place of the manual's) is empty.
4. **Rows checked by hand** against the PDF pages (the review dump's block text beside the page text, 2026-12-23), all pinned by unit tests in `src/target.rs`: MoveL p. 466, MoveJ p. 442, MoveC p. 412, MoveAbsJ p. 404, TPWrite p. 885, WaitDI pp. 1040-1041, WaitTime p. 1081, SetDO p. 709, ConfJ p. 159, Incr p. 264, Offs p. 1388, RelTool p. 1453, EulerZYX pp. 1271-1272, Round p. 1461, StrPart p. 1509, RaiseToUser p. 585, ISignalAI p. 317. **StrFormat p. 1498** was checked too: its block reads as the brief quotes it, but it gets no row (entry 3). Also read: the rows of every palette instruction M5-b1 names (its Facts 1-17 and 21): MoveJ, MoveL, MoveC, MoveAbsJ, Set p. 694, Reset p. 613, InvertDO p. 287, SetDO, PulseDO p. 579, WaitDI, WaitDO p. 1046, WaitTime, WaitUntil p. 1089, ISignalDI p. 324, ISignalDO p. 327, ITimer p. 337, TPWrite, ErrWrite p. 209, ConfJ, ConfL p. 162, SingArea p. 735, AccSet p. 28, VelSet p. 1023, Stop p. 821, StopMove p. 826, StartMove p. 797, Incr, IDelete p. 255, IDisable p. 256. All have rows; none needed an override.
5. **What the checker does with a row** (`src/check.rs`, `builtin_callee` and the generalised `check_call`). The rules are the ones already applied to routines of the same module (kernel 3HAC098388-001 rev C §3.11 and §5.2, as logged under "M1 verification log — RAPID kernel"); the parameter list is the manual's.
   - Messages end with `(instructions manual 3HAC050917-001 rev AC, syntax p. N)`, or `(kernel §3.11; instructions manual …, syntax p. N)` where the rule is a kernel rule. Every one contains "syntax p." and is an error.
   - Not judged: a name the module or the calling routine declares (A9); a builtin the target's release lacks (it keeps its one existing error); an optional argument the revision table dates (`ARG_ROWS`: it keeps its version diagnostic and is never called unknown, so RaiseToUser `\Resume` under RobotWare 6 stays one error); the access mode of a parameter printed as `reference (REF)` or with words and letters that disagree (`variable (IN)`, `expression (PERS)`, …: 9 rows), and of a required position whose alternatives differ in mode.
   - Types are compared only where the argument's type is trivially known and the parameter is a scalar num, dnum, bool or string, by the rule assignments already use (a numeric literal serves num and dnum).
6. **A-sig — ASSUMPTION:** the Syntax blocks of rev AC hold for every RobotWare 6 release up to 6.16.04, apart from the arguments its revision table dates (`ARG_ROWS`, A13). An argument an older 6.x release had and a later one removed would be called unknown. Why it cannot be verified: no older revision of 3HAC050917-001 is on file. How to retire it: compare with an older revision, or have a RobotWare 6.10 controller accept the programs. In code: `// ASSUMPTION:` at `Target::builtin_signature` (`src/target.rs`).
7. **A-sig-modes — ASSUMPTION:** where no example of the manual contradicts it, the access mode a Syntax block prints (`variable (VAR)`, `persistent (PERS)`, `variable or persistent (INOUT)`) is the builtin's real one. Entry 3 found five parameters where it is not, so others without a telling example may exist; such a row gives a false "is VAR - the argument must be a variable" error for a literal. Mitigation: every message names the page; a wrong mode is fixed with one `UNCLEAR_MODES` line. How to retire it: real RobotWare 6 programs staying clean, or a controller. In code: `// ASSUMPTION:` at `sig_param_mode` (`src/check.rs`), the one place a row's mode becomes the mode arguments are checked against.
   - **Evidence at integration (2026-12-23), for A-sig and A-sig-modes, not a retirement:** the checker for RobotWare 6.10.01 over the private real programs (counts only): 18 files in two samples, 0 errors, 0 warnings, 0 format failures, and no line from the new builtin-argument check. No controller was asked.
8. **Finding, not fixed here:** the section *CamWaitLoadJob* prints its running header with an en dash, so `manual_index.py` does not see it and it is missing from `rw6_catalog.rs` (the catalog's 690 sections). Its Syntax heading (p. 76) and those of `":="` (p. 44) and *Compact IF* (p. 157) lie on pages whose header is not `<number> <name> - <title>`; the signature generator reads the same header form on purpose, so the table covers the catalog's sections and no other. The brief's Fact 18 ("five sections with two Syntax blocks") came from a prototype that attributed these three headings to the section before; read by running header, no section has two blocks.
- **Deviations from the brief**, each the smallest that kept its intent:
  - `SignatureParam` has one field more than the brief's listing: `alias` (and a method `is_named`). Without it TPWrite, a palette instruction, would have had no row or a named first argument could be faulted wrongly.
  - The generator has the Arguments-list comparison and the tables `NO_ROW` and `UNCLEAR_MODES` besides `OVERRIDES`, and a second script `tools/manual_examples.py` (not in the brief's file list), for entries 2 and 3.
  - StrFormat has no row although the brief lists it for the hand check (entry 3). The brief's test `arg_rows_still_answer_versions` keeps the StrFormat lines (`\Arg3` under 6.11 gives its version error and nothing else), but without a row they cannot reach the checker's "dated, so not unknown" rule. That rule is reached by the RaiseToUser `\Resume` lines of the same test (the row on p. 585 lacks `\Resume`); TextGet (row p. 1533, the same dated `\Arg3`) shows a row applied beside a dated argument. The "builtin missing from the release" part of that test uses Rand (arrives in 6.12, p. 1427).
  - `ParamInfo` has `checked_ty: Option<&'static str>` in place of the brief's `ty: Option<String>` plus `dims` (the dimension test is folded into it); `CalleeOrigin::SameModule` carries the routine kind.
  - `builtin_callee` also leaves alone a name the calling routine declares (a parameter or routine variable), not only module-level names.
  - `Target::notes()` says for RobotWare 6 up to 6.16.04 that the arguments of 500 builtins are covered (the text `rapid_check` prints beside the target). 31 rows carry a typo repair; the `--tsv` dump names each.
  - `tests/corpus/README.md` gained a section on the new test; `tests/corpus_parse.rs` allows `print_stdout` for the count line.
  - The diagnostics snapshot was re-blessed (`OPENSTATION_BLESS=1`): 43 added lines, the eight new files' entries, read one by one; no existing entry changed. File 116 shows two diagnostics because the snapshot runs every stage.
- **Public API (rapid-core).** Added: `target::{BuiltinSignature, SignatureParam, SigMode, rw6_signature, rw6_signatures}`, `Target::builtin_signature`, `SignatureParam::is_named`. Nothing removed, no signature changed. Behaviour: `check_module_for` gives new errors under RobotWare 6 targets up to 6.16.04; `Target::notes()` has a longer second line for those targets.

### M2: 3D station

#### Vertex and Edge-midpoint snaps use the face outline (M2-a1)

- **`AppState::snap_hit` gives the face index to Vertex, Edge midpoint and Face origin.** `viewport::snap` documents that Vertex and Edge midpoint work on the outline of the planar face under the hit (the hit triangle plus every coplanar triangle joined to it by an edge) and fall back to the hit triangle alone when no `FaceIndex` is passed. The app passed the index only for Face origin, so the two other modes always ran the fallback. It now passes the cached index for all three; Circle centre and Free do not look at the face and get none. The index is the one `snap_face_outline` already builds and caches per mesh for the preview, so the window does no extra work.
  - Callers that change with it: `click_place_target` (Place tool), `backup_place_click` (backup Place tool), Measure, Place point to point, Align's point picks, and the snap preview.
  - For m2-perf (M2-b2, M2-b3): the rework of `FaceIndex` and of picking must keep the package's four `state::tests` unchanged (same hit triangle, same outline).
- Points for later packages: the doc comment on `viewport::snap::snap` still says the index is needed "for `SnapMode::FaceOrigin`" (the `SnapMode` type's own comment states the rule for all three modes correctly); the next package that edits `crates/viewport/src/snap.rs` (M2-b3) can widen it. No engine command was added: `snap.mode` and `target.snap` belong to M2-a3 (D28).
- No `// ASSUMPTION:`. The geometry the tests rely on is the brief's Fact 9 (`Mesh::cuboid` splits the top face along the diagonal from local (0, 0) to (300, 200)), and the first test checks that itself by asking `viewport::snap::snap` for the triangle-only answer.

#### Display modes through the engine (M2-a2)

1. **Display through the engine; a part's display is undoable, the global mode is a view setting** (the lead's answers to the brief's questions 1 and 3).
   - A part's display (mode, shown or hidden, opacity, colour) changes only through `AppState::set_display_all` (`crates/openstation-app/src/display.rs`): one undo step (`journal::Step::ObjectDisplay` in one `Step::Batch`) for all the objects given, and unsaved work. Objects that already look so are skipped; when none changes nothing is recorded.
   - `Station::global_mode` is set by `AppState::set_global_display`. It is saved in the station file but is not journaled and does not make the station unsaved.
   - The Display Modes surface is the ribbon's list (View tab), the menu bar's View menu and Properties ▸ Display; there is no separate panel.
   - No `.ostation` format change.
2. **One render plan** (`crates/openstation-app/src/render/plan.rs`, no GPU types). `passes(mode)`, `edge_look(mode, selected, hovered, outlined)` and `object_draw(station, id, selected, hovered, outlined)` decide what is drawn; the window's draw loop and the renderer's passes both call them, and `TRANSPARENT_BELOW` (0.999) is the one transparency threshold. The bounding box's line colour is unchanged.
3. **Command kinds** (D15): `display.set`, `display.show-only`, `object.hide`, `object.show` are `Edit` (`edits: true`); `display.global` is `Setting`; `display.list` is `Read`. `object.hide` and `object.show` were `Setting` in ENG-1's list.
4. **Mode words.** The commands use the station file's words (`archive::mode_name` / `mode_from_name`, now `pub(crate)`): `shaded`, `shaded_edges`, `wireframe`, `points`, `bounding_box`; `own` is the engine's word for the window's "As set". A test pins the Choice lists to the file's words.
5. **ASSUMPTION (A1 of the m2-display-snap brief): colours typed as `rrggbb` are sRGB and become the stored linear colour with a plain 2.2 power**, the approximation the line pens already used (`ui.rs`, `linear`), not the piecewise sRGB transfer curve. `render::plan::linear_from_srgb` / `srgb_from_linear` hold it (the `// ASSUMPTION:` comment is there); `display.list` prints the inverse, rounded. Verified by `srgb_linear_round_trip_every_channel`: every 0..255 channel value comes back. Source for the stored colour being linear: egui 0.38 `color_edit_button_rgb` ("The given color is in linear RGB space", fact 1 of the brief). Colours typed as hex may therefore differ slightly from other tools' conversion.
6. **Deviations from the brief**, each the smallest that kept its intent:
   - *An AI client's display change is shown on the change card* (`agent/changes.rs`). The station snapshot that a change is compared against now holds every object's display, and the difference is reported as rows such as `Plate: hidden` or `2 parts drawn wireframe (was shaded): Plate, Table`. Without it, making the display commands `Edit` would have let them run unasked in Plan and Ask modes, because a change the snapshot cannot see counts as "nothing changes, run it" (`agent::call`). The display is recorded by name and id, so of two objects with one name each is compared with itself.
   - *`AppState::set_display_all(ids, &[DisplayEdit], merge)`* exists beside the brief's `set_display(ids, DisplayEdit, merge)`, because `display.set` changes several properties in one undo step.
   - *`ObjectDraw::BoundingBox` is reported for any object with a mesh in bounding-box mode*, without checking that the mesh has vertices, so the bounds are computed once a frame, not twice. A mesh without vertices draws nothing either way.
   - *`render::plan` has more than the brief lists:* `EdgeLook` and `edge_look`, `outlined(mesh)` (the "outline or at most 400 triangles" rule, for M2-a3's probe), `is_transparent`, `hex_from_linear`, `srgb_from_hex`.
   - *A drag records every listed object's first state*, so a part that the first value does not change still comes back on undo (test `opacity_drag_merges_until_sealed`).
   - *The opacity slider and the colour picker build one command a drag.* While the pointer is down the values go to `AppState::set_display` with a merge key, so the parts follow live. The frame after the button comes up (and no value is being typed in the slider's box) the window takes the drag's step back (`AppState::take_back_merged`) and runs one `display.set objects=… opacity=…` or `color=…` through the engine (`ui/displayview.rs`: `drag_command`, `settle_display_drag`): one line in the Command line, one undo step. The command carries the opacity rounded to three decimals and the colour as sRGB `rrggbb` (the colour moves by less than one 8-bit step when the button comes up). If something else changed the station after the drag's last value, the drag is left as the undo step it already is and no line is written. Any other command the window runs writes a waiting drag first, so the Command line keeps the order.
   - *Properties ▸ Display with several parts selected shows what they share* (`shared_display`): "(mixed)" and a half-ticked Visible box where the parts differ, and a choice is sent whenever a part does not have it yet.
   - *The menu bar had no View menu* (the brief assumed one). It is added after Edit and holds only the "Display modes" list. *The ribbon's control is a ComboBox* under a small "Display modes" caption.
   - *Hiding deselects, `display.set visible=false` does not*, so the Visible box can be ticked again.
   - *`objects=` takes `id:<n>`, and the window names parts so that exactly they are meant* (`api/refs.rs`: `objects`, `object_entry`, `object_list`). Names are not unique, so the display controls write `@sel` when the parts are exactly the selection, else each part's name when that reads back as this part alone, else `id:<n>`. An id no object has is refused.
   - *`hide_objects` moved* from `selection.rs` to `display.rs`; `show_only` takes `&[ObjectId]` and returns how many it hid.
   - *`--demo-menu hide` (dev flag) fixed* (it now selects the plate and sets the selection filter to 3D shapes); `--demo-menu context` still lands on a move when every kind is selectable, and M2-a5 should aim it the same way. *`--demo-menu opacity`* added for M2-a5's "one command a drag" check.
7. **For the next packages.** M2-a3's hook: `SetDisplay` maps to `AppState::set_display`, `SetGlobalDisplay` to `AppState::set_global_display`; `Probe::Display` fills `DrawnAs` from `render::plan::object_draw(station, id, selected, false, outlined)` with `outlined = render::plan::outlined(mesh)`, `bounding_box` from `ObjectDraw::BoundingBox`, `transparent` from `render::plan::is_transparent(opacity)`. `DisplayEdit::Color` takes an `Rgba`. M2-a5 writes `display_mode_change_reaches_the_frame`.
- **Still open** (as before this package, outside its files): Delete from a part's right-click menu and of the selection still names parts by plain name (`object.delete objects=<names>`), so with two parts of one name deleting one deletes both (`crate::api::object_list` is there for them); the change snapshot's pose maps (`agent/changes.rs`) are keyed by name alone, so a move of one of two same-named parts by an AI client can go unseen.

#### STEP: complex instances, the spline core and spline edges (M2-c1, M2-c2)

For the entry "STEP B-spline faces and assembly placements (ADR-010 follow-up)" that M2-c6 writes; recorded here as the two packages gave it.

**Sources** (all as quoted in [plan/m2-step.md](plan/m2-step.md), opened 2026-12-23):
- Attribute orders of `b_spline_curve`, `b_spline_curve_with_knots`, `rational_b_spline_curve`, `b_spline_surface`, `b_spline_surface_with_knots`, `rational_b_spline_surface`: STEP Tools merged AP schema pages `https://www.steptools.com/stds/stp_aim/html/t_<entity>.html` (brief Facts 1-4). The outer control-point list of a surface runs in u.
- Knot array, multiplicity limits, the sum rule (multiplicities add up to control points + degree + 1), the curve and surface equations, control points ordered P00, P01, ...: ISO 10303-42 4.5.34 and 4.5.72, SMRL page `https://www.steptools.com/stds/smrl/data/resource_docs/geometric_and_topological_representation/sys/4_schema.htm` (Facts 5, 6).
- Weights greater than zero: 4.5.77 WR2 (Fact 3).
- The closed and form flags are informational, the data takes precedence: 4.5.34 and 4.5.72 (Fact 7). The spline core takes no flag at all; the reader keeps the flags only as data for later notes.
- Default knots of the uniform, quasi-uniform and Bezier subtypes: 4.5.36, 4.5.38, 4.5.74 - 4.5.76 (Fact 8).
- Complex instances hold one partial record per entity, each with only its own attributes: Wikipedia "ISO 10303-21" plus the instance observed in a public NIST file (Fact 18). The accessors find records by name and do not depend on their order.
- A `b_spline_surface` must also be one of the four knot subtypes: AIM `t_b_spline_surface` WR1, as quoted in the brief's Section 1. An instance without a knot record is reported ("it carries no knots ...").
- Basis recurrence: Cox-de Boor / de Boor's algorithm, `https://en.wikipedia.org/wiki/De_Boor%27s_algorithm` (Fact 29).
- Surface curves: `surface_curve`, `seam_curve`, `intersection_curve`, `bounded_surface_curve` have name, curve_3d, associated_geometry, master_representation (Fact 16); `trimmed_curve`: name, basis_curve, ... (Fact 17). All are read as the 3D curve they carry; the vertices trim it. With Fact 18 the 3D curve of a complex instance is the first attribute of its `SURFACE_CURVE` record. No public exporter file seen writes a surface curve at all (Fact 30), so the reader tests' own instances are the only evidence; the two attributes after curve_3d are not read.
- Polyline: attributes name, points; parameter 0 at the first point and one more at each next point: ISO 10303-42 4.5.33 (Fact 14).
- **Edge direction (retires the edge-sense part of A35; the brief's U8):** ISO 10303-42 5.5.5 edge_curve (Fact 11): "The sense of an edge is from the edge start vertex to the edge end vertex; the sense of a curve is in the direction of increasing parameter", and the curve "is implicitly trimmed by the vertices of the edge". The code comment on `Reader::edge` now quotes this in place of "ASSUMPTION (A35)".

**Assumptions** (each marked `ASSUMPTION (STEP splines, U<n> in docs/plan/m2-step.md)` in the code, or as noted):
- **U4, OpenStation's numbers, not from a standard.** Spline core (M2-c1): degree cap 15; Newton stop at a step under 1e-10 mm or a distance under 1e-9 mm, 25 iterations; two points coincide within 1e-9 x (1 + size of the control net); seed grid of min(64, 4 x spans + 1) samples per direction. "Size" is the diagonal of the bounds of the control points. A stalled nearest-point search looks around at the seed spacing halved 1 to 20 times; it counts as stalled on a vanishing derivative when the derivative's length times one seed spacing is no more than the distance still left. Edges (M2-c2): a piece is halved at most 12 times; an edge has at most 4096 points; the existing chord tolerance of 0.05 mm; samples of one B-spline or polyline edge closer together than 0.001 mm (a fiftieth of the chord tolerance) are one sample (the vertices themselves are never removed); a polyline counts as closed when its last point is within 1e-9 x (1 + its distance from the origin) of its first.
- **U5:** the default knot vectors are built from the prose of the clauses above; the schema's own knot functions were not opened. Also assumed: the uniform, quasi-uniform and Bezier subtypes add no attribute of their own, so a simple instance holds the name and the `b_spline_*` attributes and a complex instance holds an empty record of that name. No public exporter file seen uses these subtypes; the tests are the only evidence.
- **U6:** the rational quadratic circle (weights 1, cos 45°, 1 per quarter; nine points for a full circle) is textbook geometry, not from an opened source. It is used by the tests and, since M2-c2, written by the public sample (`HoleStyle::SplineRims`, `Writer::spline_circle`). The tests check every evaluated point against the radius (1e-12), the tangent against the radius and the curvature against 1/r.
- **U9, derived, not quoted:** the first and second derivative formulas of the basis functions and the quotient rule for rational derivatives. Each is compared with central finite differences (and, for the basis values, with the recurrence written out as its definition).
- **Closure and poles (M2-c1, derived):** tested at 2d + 1 parameters per knot span (both ends and 2d - 1 points between, the midpoint among them), because two rational pieces of degree d that agree at 2d + 1 places agree everywhere. A test builds a surface whose two boundaries meet only at the knots and the midpoint and checks it is not called closed.
- **Round edge (M2-c2):** a round edge is recognised for the note by `curve_form = .CIRCULAR_ARC.` on a rational curve of degree 2. The spelling is the one the brief's Section 3 uses; the enumeration's own text was not opened. The form only words the note and never decides geometry: no circle is taken from it.
- **Sample writer (M2-c2):** a rational B-spline curve is written as the records BOUNDED_CURVE, B_SPLINE_CURVE, B_SPLINE_CURVE_WITH_KNOTS, CURVE, GEOMETRIC_REPRESENTATION_ITEM, RATIONAL_B_SPLINE_CURVE, REPRESENTATION_ITEM, by analogy with the rational surface observed in a public file (Fact 18). No public file's rational curve was looked at. The reader finds records by name and reads none of the four surrounding ones.
- **Halving test (M2-c2, derived):** it looks at three places of a piece (a quarter, a half, three quarters). For an arc the largest gap is at the middle, so the tolerance holds; a piece shaped like an S can exceed it between those places by a few percent (2.6 % for a cubic whose gap is purely antisymmetric). It is a display tolerance; the test curve with single and double knots stays within 0.0498 mm of its samples (measured at 40 000 places).

**Deviations from the brief** (each the smallest change that keeps its intent):
- M2-c1:
  1. `Knots::quasi_uniform`, `uniform` and `bezier` all return `Result`: degree and control-point count come from the file, and a degree of 0 or too few control points must be an error.
  2. Closure and pole sampling uses the 2d + 1 points per span above, a superset of the brief's "knot values and span midpoints" (which would call the test surface closed). The brief's fast path is built (`NurbsSurface::end_rows_match`): on knots clamped at both ends of a direction, equal first and last control rows with equal weights mean closed. It is exact equality, so it never answers differently from evaluation.
  3. The Newton search halves a step that does not come closer (up to 8 times, accepting "not farther" within 16 machine epsilons) and stops when it is held at an end of an open direction. Where Newton stops short and a derivative has all but vanished (two equal control points at an end, a corner of equal control points, a pole), the search looks around (the seed spacing halved 1 to 20 times; to both sides of a curve; along u, v and both diagonals of a surface; and near a pole, the same distances away from the pole at every seed parameter along it), takes the nearest point found when it is closer by more than rounding, and goes on with Newton from there. Where the curve or surface moves normally nothing is looked at; measured locally in a debug build, 8 000 inversions of points 1e-6 mm off a bicubic patch took 0.235 s, against 2.75 s with the look-around forced on for every one.
  4. The items that only tests call until M2-c2 / M2-c3 carry `#[cfg_attr(not(test), expect(dead_code, reason = "…"))]` one by one (no module-wide attribute); `Knots::expanded` is `#[cfg(test)]`. See the rule below.
  5. Added beside the brief's list, all crate-private: `KnotData`, `CurveData` / `SurfaceData` with `nurbs(id)` (errors prefixed with `B-spline #id:`), `NurbsCurve::new`, `NurbsSurface::new`, read-only accessors, and `complex_kind`.
  6. Messages for a surface name the direction after the instance: `B-spline #12: in u, its knot multiplicities add up to 5, not 6 (3 control points + degree 2 + 1)`. For a curve the Bezier message is exactly the brief's.
  7. `Reader::curve` and `Reader::surface` dispatch on `inst(id)`: a simple instance by its name; a complex instance with a `SURFACE_CURVE` record is unwrapped to its 3D curve (four deep); any other complex instance is refused by kind in the existing wording (a complex instance that is no spline lists its record names joined by "+").
  8. Without weights the evaluation does not divide by the weight sum; `eval` and the value in `d2` use the same operations in the same order and give the same bits.
- M2-c2:
  1. `Curve::BSpline` has a third field, `round: bool`, beside the brief's `c` and `id`: `Reader::curve` takes `&self`, so the "round edge" count is taken in `Reader::edge` from that field.
  2. `sample_edge` takes `&Curve` (the type is no longer `Copy`) and returns `Result<Vec<DVec3>, String>`: only a B-spline curve or a polyline can refuse an edge. The SAT reader's one call site passes the reference and maps the error to "edge N ..."; SAT never builds either kind.
  3. The message is "edge #40 runs against its curve #33" (the curve's number added; a polyline has no id in the type, so its message ends at "its curve"). One more case is told apart: "edge #n has both its ends at one place on its curve #m".
  4. A closed edge on a curve that closes runs from its vertex's parameter round to it again, across the place where the curve starts and ends (the brief says "the whole domain", the same only when the vertex sits at the curve's start). On a curve that does not close, a closed edge is the whole domain and the vertex is not searched for.
  5. The cap of 4096 points: the edge is first sampled as finely as the tolerance asks; when that needs more points, one halving less is allowed, and so on. If a stretch has more knots than an edge may have points, even steps are used instead of the knots. Both are silent, like the existing cap of a circular arc.
  6. Sample writer: `Writer::bspline_curve(degree, points, weights, mults, knots)`, plus `Writer::bspline_curve_form(form, ...)` and `Writer::spline_circle(centre, r)`. The closed flag is written `.T.` when the first and last control points are equal.
  7. Three assertions of M2-c1's `curves_and_surfaces_dispatch_on_simple_and_complex_instances` said a spline curve is "not supported"; they now check that it reads.
  8. A simple `B_SPLINE_CURVE` or `RATIONAL_B_SPLINE_CURVE` instance (no knot record; not valid STEP) is reported as "B-spline #n: it carries no knots (...)".
  9. The note has a singular form: "1 round edge is a B-spline curve; its centre is not a snap point".
  10. Size: about 1 330 lines of Rust against the brief's estimate of about 450 (reader and sampler about 390, the tests and their helpers about 810, the sample writer about 130).

**The `expect(dead_code)` rule** (M2-c1, for this entry): until the spline edges (M2-c2) and faces (M2-c3) call them, these items carry `expect(dead_code)` outside test builds. Each attribute is deleted by the package that first calls the item; the build fails on an attribute that is no longer needed. After M2-c3 none may remain: an item still carrying one then has no user and is removed or given one.
- Removed by M2-c2 (done): `Reader::is_a`, `Reader::bspline_curve_data`, `CurveData::nurbs`, `Knots::degree`, `Knots::interior_knots`, `NurbsCurve::knots`, `NurbsCurve::closed`, `NurbsCurve::invert`. M2-c2 added one on `Writer::bspline_curve`, to be deleted by M2-c3.
- To be removed by M2-c3 (faces): `Reader::bspline_surface_data`, `SurfaceData::nurbs` (`step/mod.rs`); `NurbsSurface::knots`, `NurbsSurface::closed`, `NurbsSurface::poles`, `NurbsSurface::invert`, `NurbsSurface::transposed` (`step/nurbs.rs`).
- `CurveData::form` is now read by the reader; `CurveData::closed_flag` and `SurfaceData::form`, `closed_flags` are read only by tests, and the compiler does not report them now. If it reports one once M2-c3 builds the structs from live code, that package reads it or removes it.

**Public API:** `station_model::step::part21::Exchange::ids_with` (M2-c1); `station_model::step::sample::HoleStyle::SplineRims`, written by `plate_step` (M2-c2; additive, but an exhaustive `match` on `HoleStyle` outside the crate would stop compiling, and a search found none). Crate-private: `Curve` lost `Copy` and gained two variants; `NurbsCurve` derives `PartialEq`. The committed `e2e/samples/plasma-plate.step` is unchanged.

**Open points for M2-c3:** an edge's vertices are placed on a B-spline curve by a nearest-point search and not checked against the curve (no tolerance exists yet; M2-c3 brings the one from the file's uncertainty); the search is local. A closed edge on a curve whose ends miss each other by more than 1e-9 x (1 + size) is drawn from the curve's start, not from the vertex; when the vertex sits elsewhere on such a curve the drawn rim gets two extra chords and the outline can cross itself (review finding, left open on purpose). For M2-c3: compare the vertex with both ends of the curve and refuse the edge with a named reason when it is farther than the tolerance, or, when the ends meet within the tolerance, run the edge from the vertex round the curve.

#### Robot descriptions live in station-model (plan decision D4; M2-d1)

The catalog of verified robot models is plain data in `station_model::robots`; `kine` builds its model from a description (`RobotModel::from_description`). Reason: docs/milestones/m3-kinematics.md, Scope, says robot descriptions are "consumed from `station-model`", and a station file and the engine must be able to name a robot without depending on the kinematics crate. `kine` already depended on `station-model` (for `Pose`), so no crate edge is added. The approximate link shells follow in the same module (M2-d2). Rejected: a data file read at run time (six verified entries with citations must not be editable into "verified"; user-defined robots are a separate feature).

##### Reference log — IRB 1200 product specification 3HAC046982-001 rev V (M2-d1)

Source: *Product specification - IRB 1200*, 3HAC046982-001 revision V (title page "IRB 1200-5/0.9, IRB 1200-7/0.7, IRC5"), the official ABB PDF from ABB's public library (ABB Library search "3HAC046982" finds it). It was fetched for the plan's research, not supplied by the user; it is not committed to the repository. Page numbers of the PDF equal the printed ones. How it was read: by the two research passes of docs/plan/m2-robots.md, tables from the text layer confirmed against rendered page images (pp. 23, 25, 41, 56, 57, 60), then the text layer re-read in a second pass. The text layer lists table columns right to left, so column order was taken from the images and from the header lines. **M2-d1 did not open the PDF again**: it took the numbers from that brief's fact list and checks them against each other in tests.
- Controller line (pp. 7, 13): the specification covers the manipulator on IRC5 (IRC5 Compact or single cabinet).
- Variants (p. 65, "Manipulator variant [435]"): 0.7 m / 7 kg and 0.9 m / 5 kg. An IRB 1200-7/0.9 is named (pp. 12, 39, 40) without dimensions, ranges, speeds or acceleration.
- IRB 1200-7/0.7 links (p. 23, drawing xx1300000366): 399.1 floor to axis 2; axis 2 on the axis-1 centre line (a1 = 0); 350 axis 2 to axis 3; 42 axis 3 up to the axis-4 line; 351 to the wrist centre; 82 wrist centre to flange face. Cosmetic: overall height 869, 530 from the rear of the upper-arm housing to the flange, base 269 deep with its front 105 ahead of the axis-1 line, 210 wide.
- IRB 1200-5/0.9 links (p. 25, drawing xx1400000339): 399.1; a1 = 0; 448; 42; 451; 82. Cosmetic: 967 high, 613 housing rear to flange, same base.
- d6 = 82 independently (p. 39): the axis-5 load formula uses "(Z + 0.082)".
- Working ranges (p. 56): axis 1 ±170°; axis 2 +135° to −100° (7/0.7), +130° to −100° (5/0.9); axis 3 +70° to −200°; axis 4 ±270°; axis 5 ±130° (not Hygienic); axis 6 ±400° by default.
- Working-range tables (p. 57 for 7/0.7, p. 58 for 5/0.9): wrist-centre X and Z for ten postures each. They are the independent cross-check of the link lengths and of the positive directions of axes 2 and 3: the model reproduces all 20 rows within 3 mm (about 1 mm except the rows printed at the rounded "stretched" axis-3 angle, −83° for exact −83.18° and −85° for exact −84.68°, up to 2.6 mm). Test: `kine` `fk::tests::irb1200_working_range_tables`.
- Zero position (pp. 57, 58, row Pos0; drawings pp. 23, 25): lower arm vertical, upper arm horizontal; wrist centre (351, 0, 791.1) and (451, 0, 889.1). Test: `fk::tests::irb1200_zero_and_stretched_reach`.
- Axis speeds (p. 60, 3-phase power supply), both variants: 288, 240, 297, 400, 405, 600 °/s. Single-phase supply (IRC5 Compact): axis 4 378 (7/0.7) or 376 (5/0.9), axis 5 405 or 399.
- Maximum TCP acceleration (p. 41, controlled motion at nominal load): 68 m/s² (7/0.7), 79 m/s² (5/0.9).

##### Reference log — IRB 4600 variants (3HAC032885-001 rev AK) (M2-d1)

Same document as the existing IRB 4600 logs; read the same way as the entry above, and again not re-opened by M2-d1.
- Variants (p. 15): -60/2.05, -45/2.05, -40/2.55, -20/2.50.
- Links for 60/2.05, 45/2.05, 40/2.55 (p. 16, drawing xx0800000430): 495, 175 (axis-1 line to axis 2), 175 (axis 3 to the axis-4 line), 135 (wrist centre to flange); per variant D (axis 2 to axis 3) and F (to the wrist centre): 900 and 960 for the two 2.05 variants, 1095 and 1270 for the 40/2.55. Cosmetic: overall height C 1727 / 1922, housing rear to flange E 1276 / 1586, base 676 deep with its front 275 ahead of the axis-1 line, 255.7 to each side.
- Links for 20/2.50 (p. 17, drawing xx0800000428): 495, 175, 1095, 175, 1230.5 to the wrist centre, 85 wrist centre to flange. Cosmetic: 1922 high, 1496.5 housing rear to flange.
- d6 independently (p. 48, axis-5 load formulas): "(Z + 0,135)" for 60/2.05, 45/2.05 and 40/2.55; "(Z + 0,085)" for the 20/2.50.
- Working-range table (p. 63), positions A, E, F: 2371, 1701, 2051 (both 2.05 variants); 2872, 2202, 2552 (40/2.55); 2833, 2163, 2513 (20/2.50). The link lengths reproduce them within 0.5 mm. Test: `kine` `model::tests::irb4600_variants_match_working_range_table`.
- Axis ranges (p. 62): as already logged; footnote b: axis 5 is ±120° on the 20/2.50.
- Axis speeds (p. 65): 175, 175, 175, 250, 250, 360 °/s for 60/2.05, 45/2.05, 40/2.55; 175, 175, 175, 360, 360, 500 °/s for the 20/2.50.
- Maximum TCP acceleration (p. 51, controlled motion): 35 (60/2.05), 35 (45/2.05), 49 (40/2.55), 65 (20/2.50) m/s².

##### Assumptions and decisions of the catalog (M2-d1)

- **A14, A16, A17, A25 now cover every catalog model.** The sign of axes 4 and 6, the flange (tool0) frame, the `cfx` front/behind mapping and the 0.25 s axis ramps were assumptions for the IRB 4600-40/2.55. All six catalog robots are built by the same constructor and inherit them. The PS IRB 4600 note "The positive direction is the same for all 6-axis robots" (p. 39) and the IRB 1200 working-range tables settle axes 2 and 3 only. Marked in `kine::model::RobotModel::from_description`. Verify on a controller (M6).
- **A41 — ASSUMPTION: how a backup's product line names a robot.** Backups seen so far name the IRB 4600-40/2.55 by its product-specification designation followed by a revision suffix ("IRB 4600-40/2.55 Type C"). That an IRB 1200 or another IRB 4600 variant appears the same way is not verified. `station_model::robots::for_product_line` therefore matches the designation as a substring (letter case as printed), the longest name winning; a line that matches nothing gives no robot. A Hygienic IRB 1200, if its product line contains the plain designation, would match the standard entry. Settle with an IRB 1200 backup from a RobotStudio virtual controller. `// ASSUMPTION:` on `for_product_line`.
- **Home position = all axes at 0 (OpenStation's convention).** Neither specification gives a numeric home position. Every entry carries `home_deg: [0; 6]`, the calibration posture of the dimension drawings. `// ASSUMPTION:` on `RobotDescription::home_deg`.
- **Shell envelopes are cosmetic.** `ShellSpec` carries the base footprint, housing height and housing rear read from the drawings (image-read only, not re-checked) and radii chosen by OpenStation. They never feed the kinematics. `// ASSUMPTION:` on `ShellSpec`.
- **IRB 1200-7/0.9 is not listed:** the specification names it but gives no data for it.
- **3-phase axis speeds; the Hygienic option and IRC5 Compact are not modelled.** A cell on an IRC5 Compact runs axes 4 and 5 a few °/s slower than the catalog says; simulated cycle times can be slightly short.
- **A const table, not a data file** (above). **Descriptions are compared by `id`**: `CATALOG` is a `const`, so two references to the same entry need not share an address.
- **IK: whole-turn shifts only where a range leaves ±180°.** In `solve_flange_seeded`, each raw solution's axes 1, 2, 3 and 5 are tried as they are and one whole turn either way, but only on an axis whose limit goes beyond ±180° (within 1e-9 rad). Why the guard: axis 1 comes out as exactly +180° for a wrist centre on the negative X axis; without the guard an IRB 4600 (axis 1 ±180°) would gain −180° as a second, physically identical solution, changing solution counts and nearest-solution ties. In the catalog only the IRB 1200's axis 3 is shifted. Axes 4 and 6 keep their existing handling. Small deviation from the brief: the private helper `turn_variants` returns up to three candidates (`[Option<f64>; 3]`), not two, so a range wider than 540° on one of these axes would lose nothing. No catalog robot has one.
- **[UNVERIFIED], not recorded as a fact:** the brief's risk list quotes a notice against reproduction from both product specifications, without a page. Nobody in this wave read that notice, so it is not stated here; the PDFs are simply not committed. Whoever adds the reason quotes the notice with its page.
- **Questions for the user** (none blocks the package): (1) The IRB 1200 specification was fetched from ABB's public library, not supplied by the user; docs/references.md says so in plain words; confirm it may be treated like the manuals on file. (2) IRB 1200 speeds: 3-phase values are used; say if the cell has an IRC5 Compact.

#### Robot link shapes are generated approximations (plan decision D4; M2-d2)

One generator serves every robot, beside the catalog in `station_model::robots`: it reads only `RobotDescription::links` and `RobotDescription::shell`, has no number that belongs to one model, and places 19 pieces per robot (6 boxes, 13 round pieces of 28 sides; 1 528 triangles by that count, the test only requires fewer than 12 000). The pieces stand at the zero pose in the robot's base frame, so the link transforms of `kine::fk::link_transforms` place them as they place today's hand-made shells. `shells` is only the merge of `shell_pieces`; there is no second copy of the placement.
- **What the shapes keep from the description**, each checked by a test for all six robots: the foot stands on z = 0; the rearmost point is the base's rear edge; the top is the drawing's overall height (`housing_top_z`); the upper-arm housing starts at the drawing's housing rear; the foremost point is the flange face at exactly a1 + d4 + d6; every joint lies inside the links it connects.
- **`// ASSUMPTION:` on `shell_pieces`:** the link shapes are OpenStation's approximations drawn from the overall dimensions of the product specifications' drawings; they are cosmetic, and a contact found against them is approximate. (The `// ASSUMPTION:` on `ShellSpec` already covers the radii and the image-read overall numbers.) No new domain fact: no number from a product specification is added.
- **Proportions OpenStation chose** (from the hand-made IRB 4600 shells in `openstation-app/src/robot.rs`, `link_shells`, turned into ratios): link 1 carrier box from -0.2 x turret radius to a1 + 0.9 x shoulder radius, half-width 1.18 x shoulder radius, z from 0.68 x shoulder radius below axis 2 to 0.64 x above it; link 2 hubs half-length 1.1 x shoulder radius (axis 2) and 1.23 x elbow radius (axis 3); link 3 elbow housing half-length 1.36 x elbow radius, the collar on the axis-4 line from a1 + 0.15 x d4 to 0.35 x forearm radius past the start of the rolling forearm, radius 1.03 x forearm radius; link 4 fork half-height 0.75 x wrist radius; link 6 hub from 0.8 x d6 to 0.9 x d6 with 0.72 x flange radius, flange disc from 0.9 x d6 to the flange face.
- **Deviation from the brief: link 4 has a fourth piece.** With the catalog's radii the forearm tube's end is thinner than the fork plates' distance from the axis (66 against 72 mm on the IRB 4600, 35 against 36 mm on the IRB 1200), so the plates would hang beside the tube. The generator adds one box, the back of the fork, across the end of the tube from the plates' rear edge to the tube's end, as wide as the plates' outer faces and as high as the plates. Every number of the brief is kept; the extra piece is convex. Test: `the_wrist_fork_is_joined_to_the_forearm`.
- **Descriptions that are not from the catalog** still give finite shells: a box corner that is not a finite `f32` becomes the origin; a round piece that comes out of `Mesh::capped_cylinder` with a non-finite vertex (finite input can still overflow inside it) is replaced by a 1 mm cylinder at the origin with the same number of vertices and triangles. Nobody can reach this from the window or the engine: every description in use is a catalog constant. `Mesh::capped_cylinder` itself was left as it is.
- **For M3-b3 (collisions):** shells of links that are not neighbours do not touch at the zero pose for any catalog robot, so its "touch at home" exclusions should come out empty for the robot's own links. But link 6 can reach link 4 near the ends of axis 5 on the IRB 4600 (a one-off sampling, not a test, code not committed; vertex-in-piece only, so the true angles can be slightly smaller): -60/2.05, -45/2.05, -40/2.55 from about 123.05° (so only between about -123° and -125°); -20/2.50 from about 119.2° on both sides (by hand: the disc's front rim is at 85 cos t - 62.5 sin t along the forearm, and the tube ends 96 mm behind the wrist centre); IRB 1200, no contact up to 131°. This is a property of approximate shapes, not of the robot; M3-b3 decides what to do with it.
- **What is expected to look odd** (for M2-d3's first look in 3D): on the IRB 1200 the pedestal (1.3 x turret radius = 123.5 mm) is wider than the foot plate (105 mm to each side and to the front), staying behind the base's rear edge so the overall bounds are right; its collar on the axis-4 line shows 4 mm below the housing box, because the forearm radius (45) is larger than the elbow offset a3 (42). At large axis-3 angles the upper-arm housing box cuts into the lower arm (neighbouring links; the real housing sits beside the arm). Cosmetic.

### M3: kinematics and motion

#### The IK acceptance proptest (M3-a1)

- **A17 stays an assumption; the test proves agreement, not ABB's numbering.** `tests/ik_conf.rs` shows that `ik::solve_with_conf` and `ik::conf_data` agree with each other on all six catalogue robots: a pose asked for with the `confdata` of the posture it was built from comes back as that posture, from any seed. Both sides use the same `cfx` mapping, so the test would pass just as well with the "front" and "behind" senses swapped. Whether `cfx` is numbered as the figures of 3HAC050917-001 §3.20 number it is still A17, to be settled on a controller (M6).
- **A-M3-11 — ASSUMPTION: the numerical floors of the IK branch tests, now measured.** Not from a source: derived from the solver's code and the precision of f64, then measured on the IRB 4600-40/2.55 (three tools, a far seed). `// ASSUMPTION: A-M3-11` is on `band()` in `tests/ik_conf.rs`.

  | Place | The solver changes branch at | Test band (what is still called regular lies outside it) | Measured at the band's edge |
  |---|---|---|---|
  | Wrist, axis 5 near 0° | the seed's axis 4 is used at abs(axis 5) = 1e-8 rad and below; not at 1e-7 | abs(sin axis 5) < 1e-7 | exact match, joints back within 3e-9 rad |
  | Elbow, arm near straight | one elbow solution listed up to 1e-8 rad from straight; two from 1e-7 | abs(sin(axis 3 + chi)) < 1e-6 | exact match, joints back within 3e-9 rad |
  | Shoulder, wrist centre near the axis-1 line | the seed's axis 1 is used below 1e-9 mm | distance < 1e-3 mm | axis 1 off by 2e-10 rad (4e-7 rad at 1e-6 mm, 5e-5 rad at 1e-8 mm, 5e-4 rad at 1e-9 mm) |
  | Quadrant boundary of axis 1, 4 or 6 | `ik::quadrant` counts 1e-9 of a quadrant below a boundary as on it | within 1e-8 of a quadrant | exact match |

  Inside the elbow band (measured over all six robots: 3000 postures at each of 27 distances from straight between 0 and 0.99e-6 rad, either side): the elbow angle is known to about 1e-7 rad. When the solver reports a match, axis 1 comes back within 1.5e-12 rad, axes 2, 3 and 5 within 1.2e-7 rad, and axes 4 and 6 within 6e-8 rad / sin(axis 5) (8.6e-5 rad at worst in the sample). The match was `Exact` in every such case, never `Arm`. On the side where the "behind the lower arm" bit is clear every case was a match; on the other side most cases within 3e-8 rad of straight were `Nearest` (1280 of 3000 at 6e-8 rad, 51 at 1e-7 rad, none from 3e-7 rad). The brief's reasoning is confirmed: the wrist switch is at about 1.5e-8 rad, not at the 1e-9 written in the code; a shoulder band of 1e-6 mm would have been too narrow; "outside the bands the request is met exactly" held in every run, and `just_outside_each_band_the_request_is_met_exactly` keeps it checked 1 % outside every band on all six robots. The measured numbers come from throw-away probes that are not committed; the committed tests check the band edges and the tolerances, not the measured values.
- **What a request does at a singular posture (found, not changed).** At a singular posture one bit of `cfx` is not defined. `solve_with_conf` compares all of `cfx`, so a request made there can name a configuration no solution has, and the answer is then the solution nearest the seed (`ConfMatch::Nearest`), which can be on another arm configuration. Measured on the IRB 4600-40/2.55 from a far seed: axis 5 between 0 and +1e-8 rad: the arm configuration is kept (`Arm`), axis 4 is the seed's, axis 4 + axis 6 is right; axis 5 between -1e-8 rad and 0: `Nearest`, another arm configuration (joints up to 4.7 rad away), the pose still right; arm within 1e-8 rad of straight on the side where the "behind the lower arm" bit is set: `Nearest` in the same way (on the other side an exact match); wrist centre on the axis-1 line: axis 1 is the seed's, so `cf1` of the request is usually not met (`Nearest`). The pose is honoured in every case, and the run log already says which kind of match was used. A program target taught with axis 5 at exactly 0° whose stored `cfx` has the axis-5 bit set would take this path. A possible follow-up, open and unowned because it changes the matching order of A31: when a solution is wrist-singular, accept either value of the axis-5 bit (and the same for the elbow bit on a single-elbow solution). The doc comment of `solve_with_conf` states today's behaviour.
- **Deviations from the brief** (each the smallest that keeps its intent):
  1. **What is asserted inside the singular bands.** The brief's rows compare configuration bits and some joints without condition; the solver does not behave that way (above). Inside a singular band the test asserts the pose and the limits always, and the joints the singularity leaves defined (Wrist: axes 1 to 3 and the sum of axes 4 and 6; Shoulder: axes 2 and 3; Elbow: all six) only when the solver reports a match (`Exact` or `Arm`). On a quadrant boundary of axis 4 or 6 the right posture must come back as `Exact` or `Arm`; on one of axis 1 the joints are compared only when the match is `Exact`. Outside the bands nothing is weakened: exact match, equal `confdata`, joints within 1e-6 rad. In the elbow band (changed after the review) a match must be the generating posture: axes 1, 2, 3 and 5 within 1e-6 rad and axes 4 and 6 within 1e-6 rad / sin(axis 5), not wrapped; `cf4 == want.cf4` is not asserted as such, because a target whose axis 4 or 6 lies within that tolerance of a quadrant boundary (but outside the quadrant band) can rightly come back as an `Arm` match.
  2. **`Band::Several`.** A posture in more than one band asserts only the pose.
  3. **The second property asks for more:** besides each listed solution's own `confdata`, one whole-turn variant of axes 4 and 6 per solution, and that the generating posture is among the listed solutions.
  4. **Four tests beyond the brief's six:** `a_far_seed_alone_picks_another_configuration` (the nearest solution has another configuration in 490 of 512 sampled cases, so the request, not the seed, picks the answer), `band_names_the_singular_postures`, `just_outside_each_band_the_request_is_met_exactly`, `inside_the_elbow_band_a_match_is_the_generating_posture` (a random posture lands in this band about once in ten million cases, so without it the band's assertions never run).
  5. **Shoulder search** uses the seeded solve (`solve_flange_seeded`), with the flange normal straight down, then straight up, written as exact quaternions so the wrist centre's x and y are exactly 0.
  6. **No regression files:** the properties run with `failure_persistence: None`; a failing case prints its smallest input, to be turned into a named test.
  7. **Angle between two orientations** from the vector part of the relative quaternion (`rotation_angle`), not an arc-cosine, which cannot resolve angles below about 3e-8 rad.
  8. **`ik.rs` doc text** also describes `solve_with_conf` at a singular posture.
- The two expectations the brief marked "reasoned, not run" both hold without any change to the solver: `wrist_singular` is set for the posture `[0.3, 0.2, 0.1, 0.4, 0.0, -0.2]`, and the stretched-elbow pose lists one elbow solution. No `// ASSUMPTION:` in non-test code; no dependency added.

#### Planner limits: exact sampler, local joint caps, curvature and reorientation caps (M3-c1)

No RAPID keyword, RWS endpoint or robot datum was added.
- **A-M3-1 — ASSUMPTION: total TCP acceleration bound** (`// ASSUMPTION:` in the module comment of `crates/kine/src/path.rs`, constant `NORMAL_SHARE`). The acceleration along the path and the acceleration toward the centre of a curve share the planning acceleration (A24) as a friction circle. At the curvature speed cap `sqrt(0.8 * a / curvature)` the turn uses 80 % and 60 % is left for speeding up and braking. Sources for what is documented: RAPID Instructions manual 3HAC050917-001 rev AC, MoveL p. 465 ("If it is not possible to attain the programmed velocity for the reorientation or for the external axes then the velocity of the TCP will be reduced") and the IRB 4600 product specification 3HAC032885-001 rev AK section 1.5.5 p. 51 (49 m/s²). ABB documents no corner or arc speed rule, so this is an OpenStation model. Verify against controller traces (M6).
- **A-M3-2 — ASSUMPTION: angular acceleration bound** (same comment). The tool's angular acceleration is bounded by the reorientation planning acceleration (A24): a cap `sqrt(0.8 * a_ori / change of the reorientation rate per mm)` and a shared budget in the passes. ABB publishes no reorientation acceleration. **Corrected by M3-c2** (below): the budget is a sum, not a circle.
- **A-M3-13 — ASSUMPTION: a zone on a straight reversal is a stop** (`// ASSUMPTION:` in the module comment and at the corner radii in `plan_path`). The corner blend (A26) runs from the zone's edge on the way in to the zone's edge on the way out. Where a move goes straight back along the one before it, those are the same point: the blend has no length and the TCP has to reverse. It is planned as a stop at the zone's edge, 20 mm before the programmed point for a z20 (the programmed point is not reached, as with any zone). When two such zones would take all of the move between them (out, back and out again on one line with zones of at least half its length), that move would never run and its turn of the tool would have no path; both points are then planned as stop points at the programmed positions, so every move runs in full. `PathPlan::stop_after` reports each such point and the run log prints "zone run as a stop point". No manual on file says what a controller does with a zone at a reversal; this follows from A26 and is not a statement about a controller. Verify against a controller (M6).
- **A15 is superseded** by A24 and A25 (there is an acceleration model since the trapezoid profiles; A15's "no acceleration model" is stale). Marked at A15.
- **Check grid for the axis-speed cap (deviation, for the speed budget).** The brief asked for joint angles every 2 mm or 0.5° of reorientation, at every corner grid point, bisected while an axis moves more than 0.5°; that cost 2.3 to 2.9 times the old planning time. Used: every 8 mm or 0.5° of reorientation, at least 4 per corner, at stops, bisected while an axis moves more than 1° (down to the 0.5 mm grid); each check interval also honours its two neighbours' joint rates. Raising the spacing further was measured and not taken.
- **What is left of the whole-path stretch (`RESIDUAL_STRETCH = 1.01`).** The brief expected it to stay within 1.001. Measured: within 1.006 while the caps hold, and much larger in two cases the 0.5 mm grid cannot follow (a pass closer than about 0.1° to the wrist singularity; a line that jumps to another configuration). `PathPlan::joint_speed_delay` therefore treats a stretch over 1.01 as "the whole path was slowed for an axis" and gives every move its share; below that, only a move with an axis-limited stretch of its own gets a delay.
- **Acceleration budget at the interval's higher speed** (tighter than the brief): the passes solve `x - y = 2 ds sqrt(a^2 - (curvature x)^2)` for the far speed in closed form, so the budget holds over the whole interval (the tight z10 corner at v2000 then reads 1.000 times the planning acceleration).
- **Corner arc length:** a 64-panel table of Simpson integrals of the corner's parameter speed and two Newton steps for the inverse, in place of the brief's 64 chord lengths with linear interpolation (same size, closer to the true arc length).
- **Change of the reorientation rate** is taken against both neighbouring intervals (the brief: the next one only) and not across a stop. Curvature is taken from tangents inside one piece of the path, so a sharp stop point is not seen as a curve.
- **Sample joint solutions** are seeded from the check grid's joint angles around the sample (the brief keeps chaining from the previous sample), so samples stay on the branch the caps were computed for.
- **Extra outputs beyond the brief:** `PathPlan::seg_joint_limited_s`, `PathPlan::joint_speed_delay(segment)`, `PathPlan::stop_after`, `ProfilePoint::limit`, `RESIDUAL_STRETCH`, `LinearPlan::{joint_limited_s, slow_spans}`. `SlowSpan::from` / `to` are fractions of the segment (as in `PathError`).
- **Log note:** printed with two decimals, only from 5 ms, for a move that has a stretch capped by an axis limit, and for every move when the whole path was slowed (stretch over 1.01). **A turn in place** (zero-length move) keeps its whole-move stretch and follows `Segment::accel_scale`.
- **The near-singular test chain** (back to the brief's recipe for SC-M3-10): posture `[-0.5, 0, -0.2, 2.6, 0.5°, 0.2]` rad, B from P - 100 mm to P + 100 mm along world x, A 600 mm arriving along world +y, C 600 mm leaving along world +y, one tool orientation, z10, v1000 (and v1500 in the kine test). Only B is capped by an axis. The recipe does not give this for every posture: of 4 716 chains tried (216 postures, A and C along the world axes), 31 have only B capped at v1000. M3-c7 should use this chain or check its own the same way.
- **One commit**, as the package rules ask (the brief suggested splitting past 1,500 lines).
- **Speed budget not met on a hairpin zig-zag** (2.55 times in release against "at most 2 times"; see progress.md, 2026-12-23 (b)). Raising the check spacing does not help. **Needs a decision:** read the target per sample, or waive it for paths the new caps make slower.

#### Reorientation zones (M3-c2)

Source for every quote: *Technical reference manual - RAPID Instructions, Functions and Data types*, 3HAC050917-001 rev AC, section 3.102 zonedata, pp. 1822-1826, as quoted in the brief (facts 9 to 15). No RAPID keyword, RWS endpoint or robot datum was added.

- **A-M3-3 — ASSUMPTION: how the tool turns through a fly-by point** (`// ASSUMPTION:` in the module comment of `crates/kine/src/path.rs`; constant `SMALL_MOVE_MM`). **It replaces A27** (which said the via orientation is reached at the corner apex). What the manual gives: the two zones (p. 1822), `pzone_ori` as "the distance of the TCP from the programmed point in mm" and `zone_ori` "in degrees" (p. 1826), "the smallest of the following relations determine the size": `pzone_ori` over the "length of movement P1 - P2" and `zone_ori` over the "angle of tool reorientation P1 - P2" (p. 1824), never smaller than the position zone, except with "no (or almost no) TCP position movement" (p. 1823). What OpenStation adds:
  - **Item 1, per side.** The size is worked out for each side of the point against that side's move: share = min(pzone_ori / length of the move, zone_ori / angle the tool turns on the move); size = share x length, at least the position zone, at most half the move. The manual does not say which of the two moves "P1 - P2" is. **The angle of a move** (`Segment::turned_angle`): on a MoveL the angle between the move's two programmed orientations; on a MoveC the turn the tool really performs, with the circle and relative to it together, which can be more than the angle between the two programmed orientations (a tool fixed to the path over a 270° arc turns 270° while its two orientations are 90° apart, so `zone_ori` = 7.5° allows 7.5/270 of the arc). Reason: `zone_ori` is an "angle zone, in degrees of tool reorientation" (p. 1823). The manual does not say how the angle of a circular move is counted. **Differs from the brief**, whose step uses `q_from.angle_between(q_to)` for every move; for MoveL the two are the same.
  - **Item 2, where the zone's edge is.** The size is measured along each move from the programmed point. On a line that is the manual's "distance of the TCP from the programmed point"; on an arc it is slightly more. **Differs from the brief's wording** ("path length from the apex"): read as path length from the middle of the corner blend, that wording would put the edge about 11 mm further out for a right-angle z50 corner and would not agree with the manual on lines, nor with scenario SC-M3-11 (samples from 77 mm on unchanged, a zone of 150 mm). The measure from the programmed point is what is built.
  - **Item 3, outside the zone** the tool follows the move's own interpolation at the TCP's place on the move. (Before, a move's reorientation was spread from corner middle to corner middle.)
  - **Item 4, inside the zone**, from its edge on the way in to its edge on the way out, the orientation is a cubic Hermite blend of the rotation vector relative to the orientation at the first edge. It meets both moves' orientations and turning rates at the edges, so the angular velocity has no jump. The end slope is mapped through the inverse right Jacobian of the rotation group; the brief's plain rotation of the rate into the start frame matches the rate only when the two rates share an axis (test `blend_meets_both_moves_with_their_rates` fails with the plain form).
  - **Item 5** (the quiet side) has its own entry below.
  - **Item 6, "almost no TCP position movement"** is a move shorter than 1 mm (`SMALL_MOVE_MM`; the manual gives no number). The position zone at either end of such a move is reduced to the reorientation zone worked out for that move; below 0.05 mm the point is a stop point, as any zone that small already was.
  - **Item 7, a zone that is run as a stop** (A-M3-13) has no reorientation zone: the move's reorientation is completed at the stop, so the tool has the programmed orientation there although the TCP stops at the zone's edge. For a stop point proper the manual says so: "finep ... The remaining components in the zone data are not used" (p. 1826).
  - **Item 8, more than half a turn inside one zone:** of the two ways round between the orientations at the zone's edges, the blend takes the one the two turning rates point to (it only matters for arcs with large zones).
  - **Item 9.** Verify against a controller (M6 traces). The RAPID Overview manual (3HAC050947-001, "Interpolation of corner paths") is not on file.
- **A-M3-3 item 5 — the quiet side is limited. Built; it differs from the manual's documented relation; THE USER IS ASKED (not yet answered).** Where one move turns the tool less than a third as fast as the other, its side of the zone is at most `2 b y / (b - 3 a)` (rates `a` quiet and `b` per mm, `y` the other side's size): twice the other side's size when the quiet move does not turn the tool at all; never below the position zone.
  - Why: a cubic stays monotone only while neither end slope exceeds three times the mean slope. Without the limit, a long move without reorientation followed by a 10 mm move that turns the tool 10° (z50 on both points) swings the tool about 8° the wrong way before the first point and past the end orientation after the second. A predefined zone on moves long enough for it is not affected (its two sides lie between `pzone_tcp` and `pzone_ori`, at most a factor of 1.6 apart). The rule is not in the brief.
  - How it differs from the manual: the rule makes the quiet side smaller than the manual's relations give (p. 1824: the smallest relation, never below the position zone). Worked by hand: a 400 mm MoveL without reorientation, then a 20 mm MoveL that turns the tool 10°, z50 on the point between them. The relations give 75 mm on the way in (`pzone_ori`); the way out is 10 mm (half the short move). The rule limits the way in to 2 x 10 = 20 mm, so the tool starts to turn 20 mm before the point, not 75 mm: inside the outer 55 mm of the documented zone the tool still follows the first move's own interpolation.
  - The question put to the user: "Next to a very short move, OpenStation starts turning the tool later than the reorientation zone's documented edge, so that the tool never swings the wrong way first. OK?" Not answered yet.
  - The other way, not built: keep the documented edge and use a blend shape that stays monotone whatever the end rates (the plain cubic does not; a limit on its end slopes would bring back the jump in the turning rate at the zone's edge). That is a new blend, with its own checks of the angular-acceleration budget.
- **A-M3-2, corrected: the budget of the tool's angular acceleration is a sum** (`reach_sq_sum` and `Grid::a_t_max` in `crates/kine/src/path.rs`; the `// ASSUMPTION:` text in the module comment is updated). M3-c1 combined the two shares (speeding up along the path times the turning rate; speed squared times the change of the turning rate along the path) as a circle, like the TCP acceleration. For the TCP that is right: the turn of a path is square to the direction of travel. For the tool's turning rate it is not: the rate can grow along its own axis, and then the two shares simply add. Measured with the apex jumps gone: up to 1.40 times the planning value on 42 of 96 random paths (and 28.2 rad/s² against 20 in the new test's path). The two shares are now added: `a_t * rate + v^2 * change <= a_ori`. The speed cap from the change of the rate stays at 80 % of the budget.
- **zonedata components** (`decode_zonedata`, `crates/virtual-controller/src/value.rs`): read by position, section 3.102 order `finep, pzone_tcp, pzone_ori, pzone_eax, zone_ori, zone_leax, zone_reax`. `pzone_ori` is raised to `pzone_tcp` ("If a lower value is specified, the size is automatically increased to make it the same as pzone_tcp", p. 1826). For a stop point every size reads 0. The external-axis components are not decoded (no external axes). A fly-by zone value with fewer than five components is now an error ("zonedata: missing pzone_ori"); before, two were enough.
- **Sizes that are no sizes in the planner:** `Segment::zone_ori_mm` or `zone_ori_rad` negative or NaN count as 0 (the reorientation zone is then the position zone), as a negative `zone_mm` already counted as 0. The virtual controller never passes such values: `decode_zonedata` refuses them with the component's name. **Segments built without a reorientation zone** (`Segment::line`, `Segment::arc`; the app's callers) get the position zone as reorientation zone and no limit by angle.
- **For later packages:** M3-c3 (`\Z`) replaces `pzone_tcp`, then keeps `pzone_ori >= pzone_tcp` (the rule lives in `decode_zonedata`; passing the new radius as the segment's `zone_mm` is enough). M3-c7 (SC-M3-11): on a right-angle z50 corner between a move without reorientation and one that turns the tool 30° over 400 mm, the tool has turned about 0.011° at 70 mm before the point (1.9e-4 rad) and exactly 0 at 75 mm and more; with the two moves in one line about 0.006° at 70 mm, both above the scenario's 1e-3° (worked out by hand, not measured; the tests assert more than 1e-4 rad at 70 mm on the right-angle corner and less than 1e-9 rad from 75 mm on). M3-a3: use the full zone rows through `Segment::with_reorientation_zone`. Orientations compared to 1e-9 rad use the rotation vector (`turn_between` in the `path.rs` tests), since `DQuat::angle_between` reads about 2e-8 rad for equal orientations.

### M6: groundwork for the RWS client

#### Primitives, form encoding, the XHTML reader, `RwsError` (M6-a1a)

**Reference log** (docs/references.md policy). Read on 2026-12-23: *Application manual - Robot Web Services*, 3HAC050973-001 rev M (released with RobotWare 6.16), at `https://developercenter.robotstudio.com/api/rwsApi/<page>.html`, pages `index`, `ctrl_identity_get_page`, `rwsystem_get_system`, `panel_ctrlstate_get_page`, `panel_opmode_get_page`, `panel_speedratio_get_page`, `rapid_execution_get_page`, `rapid_tasks_get_page`, `rapid_task_pcp_get_page`, `rapid_modules_get_page`, `user_rmmp_poll_page`, `user_rmmp_resource_page`, `ios_signal_get_page`, `elog_domain_get_page`, `msh_resources_page`, `rapid_execution_subscribe_page`, `rapid_pcp_subscribe_page`, `common_return_codes`.
- The example documents of those pages are the fixtures of the XHTML reader's tests (`crates/controller-comms/src/xhtml.rs`), kept as printed, with three stated changes: the identity example's controller name, id and MAC address are placeholders; the system example's option list is shortened (options 3 to 12 left out); the signal-list example, printed with a trailing "...", has its closing tags added.
- The 16 return codes of the brief's Fact 42 were compared against `common_return_codes` (name, number, description): all agree. They are `error::RETCODES`, pinned by `retcode_table_matches_the_manual`.
- The value lists of `OpMode` and `CtrlState` are those of `panel_opmode_get_page` and `panel_ctrlstate_get_page` (Facts 20 and 21). The `CtrlState` variants are documented by their wire words only; no meaning of a state is claimed.
- Answers are read as UTF-8 on the strength of the example documents' `encoding="UTF-8"` declarations and Fact 10 ("from UTF-8 to Latin1").
- The manual covers RobotWare 6.16; that the same shapes hold on 6.10 stays the brief's R1, verified only by the live checklist.

**Assumptions in code** (`// ASSUMPTION:`):
- **R13, form values** (`form.rs`, `encode_component`): only `%`, `&`, `=`, `+`, the space, control characters and non-ASCII bytes are percent-encoded; `/ ; $ : , - . _ ~`, letters and digits stay literal, copying `curl -d` in the manual's samples. That the controller decodes `%XX` in a form value is not stated in the manual. Settled only by the live checklist.
- **Non-ASCII form text** (`form.rs`, `encode_component`): a character outside ASCII is sent as the percent-encoded bytes of its UTF-8 form. The manual says only that the controller's text is ISO Latin-1 and that a character it cannot hold becomes '?' (Fact 10). Not verified against a controller.
- **R13, path segments** (`form.rs`, `path_segment`): letters, digits, `- . _ ~` and `$` stay literal (the manual writes `/fileservice/$home/test.txt`); every other byte is percent-encoded, so a segment cannot add a path level, a query or a `;` parameter. A segment that is exactly `.` or `..` (a dot segment, RFC 3986 section 5.2.4) is written `%2E` or `%2E%2E`, so no literal dot segment is ever sent; this is no guarantee against a server that decodes before it resolves, so callers must still refuse `.` and `..` as names. That the controller decodes `%XX` in a path is not stated in the manual.

**Design decisions:**
- **Shared primitives (D11).** `codec` does not exist, so MD5, SHA-1, SHA-256, hex and base64 are a private module `controller-comms/src/hash.rs` with the comment `// Shared-primitive candidate: see docs/completion-plan.md (codec)`. SHA-256's tables and round are a copy of `backup::sha256`. MD5 and SHA-1 are there only because HTTP digest (RFC 7616) and the WebSocket handshake (RFC 6455) name them. Vectors: RFC 1321 A.5 (all seven), RFC 3174 TEST1 and TEST2, FIPS 180-4 examples, RFC 4648 section 10, RFC 6455 section 1.3; the MD5 constant table is also recomputed from the sine rule of RFC 1321 section 3.4. The values of the 56-byte edge case were computed with a second implementation (.NET's `HashAlgorithm`).
- **`hash.rs` carries `#![cfg_attr(not(test), expect(dead_code, ...))]`**, not `allow`: once every function has a caller the compiler reports the expectation as unfulfilled and the line must go. After M6-a1b, MD5, SHA-256, hex and base64 have callers; SHA-1 and the base64 reader wait for M6-a3 and the mock.
- **No third-party crate.** Errors implement `Display` and `std::error::Error` by hand, as `backup` does (docs/conventions.md names `thiserror`; the crate stays dependency-free, as the brief requires).
- **The reader treats a cut document as an error.** `xhtml::parse` is tolerant of the manual's printed slips, but a document that stops before its elements close is `RwsError::Protocol`, never a shorter list. Limits: 8 MiB, 20 000 items (both from the brief), 200 000 properties and links counted together (`xhtml::MAX_PARTS`, an OpenStation guard: without it a document of nothing but short `<a>` tags took many times its own size in memory), and 64 levels of nesting (an OpenStation guard; the manual's deepest example is eight). The work is linear in the input.
- **`< a href=...>`.** The manual's event example prints one tag with a space after the `<`. The reader accepts white space before a tag name only in that shape: the name of an element it knows, then white space and at least one `name=`, and the closing `>` before any other `<`. Every other `<` followed by white space is text, so `value < limit` in a property stays a value. A `<` directly before a letter is read as a tag, as XML has it. An OpenStation choice, not a documented rule.
- **`simulated></span>`.** The manual's only WebSocket event example prints a stray `>` at the end of a value. The reader drops a `>` written as itself directly before `</span>`; `&gt;` is kept, and so is a `>` elsewhere. Cost: a real value ending in an unescaped `>` loses that character. An OpenStation choice, not a documented rule.
- **Bytes that are not UTF-8** in an answer become U+FFFD instead of failing the whole answer, so an error message still reaches the user.
- **Controller text is network input.** `RwsError::controller` strips control characters and line breaks from the controller's `msg` and cuts it at 600 characters with "..." (an OpenStation limit).

**Deviations from the brief** (smallest that keep its intent):
1. `RwsError::Controller` has one more field, `doing: Box<Doing>` (`LoadModule { module, task }` or `Request(String)`), because the brief's messages for a refused load and for other refusals need the module name and a phrase its fields cannot supply. Boxed because the inline form made `RwsError` 154 bytes and tripped `clippy::result_large_err`. Uploads are still recognised by the path (`/fileservice/...`).
2. `OpMode` and `CtrlState` are defined here (`error.rs`), because `NotAllowed::ManualMode(OpMode)` and `NotAllowed::MotorsOff(CtrlState)` name them; each has `from_wire` / `as_wire` and an `Unknown(String)` variant. M6-a2 should use these, not declare its own.
3. Message parts the brief left open are fixed and pinned by `error_messages_exact`: upload `{code_part}` is `, NAME (code)`, or `, code N` for a code without a name, or nothing; a refused load without any code ends in `(HTTP status).`; `(manual)` is printed only for `MANR` and `MANF`; `Refused` with an address that has no port ends "... is reachable there."; `Timeout` prints whole seconds as `10 s`, other waits of a second or more with one decimal (`1.5 s`), waits under a second in whole milliseconds (`30 ms`) and waits under a millisecond as `less than 1 ms`; texts for `Ipv6Only`, `NotAllowed::Running`, `NotLatin1`, `TooLarge`, `Protocol` ("Unexpected answer from the controller: ..."), `Tls`, `Cancelled`. `Denied` prints `why` as it is.
4. Additions beside the brief's API (all small, all tested): `form::decode`, `form::path`, `Item::link`, `Doc::item`, `Doc::items_of`, `Doc::link`, `RwsError::controller`, `error::RETCODES` / `retcode()` and one constant per code.
5. Size: about 1 750 lines without tests against the brief's "about 900" (doc comments, the return-code table with its constants, the message texts).

#### HTTP/1.1 transport, digest sign-in, cookies, the one place that opens sockets (M6-a1b)

**Reference log.**
- *Application manual - Robot Web Services*, 3HAC050973-001 rev M (RobotWare 6.16), index page, as quoted in the brief's Facts 3, 4, 5, 6, 12 and 16: digest is the default sign-in; a 401 asks for credentials; the session cookies are `-http-session-` and `ABBCX`; a request without the cookie is answered 503; "RequestTimeout is 25 minutes"; no IPv6. No other sentence of the manual is used.
- RFC 7616 section 3.4.1 (the digest answer) and section 3.9.1 (the example with two challenges; both printed answers are tests), RFC 2617 sections 3.2.2.1 and 3.5 (the answer without `qop`; the example's printed answer with `qop` is a test), RFC 7617 section 2 (Basic; the printed example is a test), RFC 9110 sections 5.6.2, 5.6.4 and 11.6.1 (tokens, quoted strings, challenge lists), RFC 9112 sections 2.2, 4, 5, 6.3, 7.1 and 9.3 (lines, status line, header lines, body framing, chunks, connection reuse), RFC 6265 sections 4.1.1 and 5.2 (cookie names, the `name=value` part of `Set-Cookie`).
- Values no RFC prints were computed with a second implementation (.NET's `MD5` and `SHA256`, `Convert.ToBase64String`) and are marked so in the tests: the digest answer without `qop` for RFC 2617's example inputs, the answer for `nc=00000002`, the answers for a user name and password outside ASCII, one answer for a `POST` target with a query, and one Basic header with UTF-8 bytes.

**Assumptions in code** (`// ASSUMPTION:`):
- **R3, the shape of a controller's digest challenge** (`digest.rs`, `DigestState::choose`): the manual shows no `WWW-Authenticate` value. The client reads every such header and every challenge in it, and picks, in this order: MD5 with `qop=auth`, SHA-256 with `qop=auth`, MD5 without `qop`. Anything else (`MD5-sess`, `SHA-256-sess`, `auth-int` only, `userhash=true`, another scheme) is refused with a message that names what was offered. Settled only by the live checklist.
- **R4, the cookie alone keeps the session** (`digest.rs`, `Session`): under digest sign-in no `Authorization` is sent ahead of a challenge; the cookies go with every request and only a 401 brings the credentials out again. The manual says a session "is maintained using cookies"; it shows no request sequence. Live checklist.
- **R19, a 503 inside a running session** (`digest.rs`, `Session`): treated as "the session is gone": the cookies are dropped and the request signs in anew, once; a second 503, or a 503 before any answer, is the session-limit message. The manual gives 503 both for a missing cookie and for a controller with no free session and does not say how to tell them apart.
- **Bytes of a user name and password in the digest hash** (`digest.rs`, `credential_bytes`): ISO Latin-1 when the text fits there, UTF-8 when it does not, and UTF-8 whenever the challenge says `charset=UTF-8` (RFC 7616 section 3.4). The manual says only that the controller's text is ISO Latin-1 (Fact 10). Not verified against a controller.
- **Bytes of a user name and password in Basic sign-in** (`digest.rs`, `basic_header`): UTF-8. RFC 7617 leaves the character set open and the RobotWare 7 documentation says only "Basic". Unverified until an OmniCore controller answers (M6-a4).

**Design decisions:**
- **One place opens sockets.** `net.rs` holds `connect` (the gate, the name lookup, IPv4 addresses only, a time limit), `reconnect` (the gate, then the IPv4 address an earlier connection reached, no lookup) and `listen_loopback` (127.0.0.1 only, for the mock of M6-b1). The test `only_net_rs_opens_sockets` scans `src/` and fails when another file names a call that opens a socket or looks a name up (comments count too), and checks that the scan sees those calls in `net.rs` itself.
- **The network guard (D6, pending): the fallback hook is built.** `pub type Gate = Arc<dyn Fn(&str, u16) -> Result<(), String> + Send + Sync>`, asked by `net::connect`, `net::reconnect` and `net::listen_loopback` before a name is looked up or a socket is opened, and handed in through `TcpTransport::with_gate`. The gate is always asked about the host as it was given and the port, on the first connection and on every later one; it never sees the IPv4 address a name resolved to in the name's place, so a guard that allows a controller by name keeps allowing it for the whole session. With no gate every reach is allowed (the brief's "no-op until M8-3c1"). A refusal becomes `RwsError::Denied { why }` (for a listener: an I/O error of kind `PermissionDenied` with the same sentence). If `netguard` is approved, M8-3c1 hands in a closure that calls it or replaces the body of `net::check`; either way the change stays in `net.rs`.
- **The first connection fixes the address.** `TcpTransport` remembers the IPv4 address its first connection reached and reconnects to that address without a new name lookup, so one session cannot move to another machine when a name starts to resolve elsewhere. The gate is asked again, about the host as given.
- **Reconnect once, and what is never repeated.** A kept connection that dies before any byte of the answer is replaced once and the request is sent again (the brief's rule). Two things narrow the risk of a request acting twice: a kept connection that the controller closed while idle is found out before anything is written (a non-blocking look at the socket), and a wait that runs out is never repeated. What remains: a controller that receives a request on a kept connection and then closes without a byte of answer gets it a second time (RFC 9112 section 9.3.1 warns about this for requests that are not idempotent). Stated in `TcpTransport`'s documentation.
- **Time limits are per phase** (connecting, each write, the head as a deadline, the body as a deadline); the error names the phase. A time above one hour is cut to one hour (the manual's own request limit is 25 minutes).
- **Limits on what a controller sends:** 64 KiB of head, 100 header lines, 32 MiB of body (the brief's numbers, `Limits`), 1 024 bytes for a chunk-size line and five interim (1xx) answers (OpenStation guards). A transfer coding other than `chunked` is refused; chunks win over a `Content-Length` and such a connection is not used again; two different lengths are refused.
- **A request cannot be split.** Before anything is sent, the method, the path (must start with `/`, visible ASCII only), the header names and values (no line break, no control character, ISO Latin-1 only) and the host are checked; a failure is `Not sent: ...` and nothing is connected. Header values go out and come in as ISO Latin-1 bytes, so a cookie returns byte for byte.
- **Nothing secret in a log line.** `Request::redacted()` shows the method, the target and the header names; `Authorization`, `Proxy-Authorization`, `Cookie` and `Set-Cookie` are followed by `••••` and no header value is shown at all. `Debug` of `Request` is that line, `Debug` of `Response` shows names and the body size only, `Debug` of `CookieJar` shows cookie names only, and `Secret` prints `••••`.
- **`Secret` is overwritten on drop without `unsafe`** (the workspace denies `unsafe`): the bytes are filled with zeros and passed through `std::hint::black_box`. A best effort: copies the allocator or the system made earlier are not reached. The temporary `user:realm:password` buffer of the digest hash is overwritten the same way.
- **The cnonce is not from a cryptographic generator** (the brief's choice): 16 bytes from the standard library's `RandomState` keys (seeded at random by the system for each process), mixed with the clock and a counter, as 32 hex digits. A cnonce only has to differ from answer to answer.
- **A wrong password goes out once per request.** `Session` answers a 401 once; a second 401 is the sign-in message even when the controller sends a fresh nonce with it. Only `stale=true` gets one more answer. This keeps a mistyped password from being tried in a loop against the controller's user list.
- **Cookies:** `name=value` of every `Set-Cookie`, attributes dropped, at most 16 cookies of at most 4 KiB each, names must be HTTP tokens; a value with a control character is left out (an OpenStation guard).

**Deviations from the brief** (smallest that keep its intent):
1. `net::connect` and `net::listen_loopback` take one more argument, `gate: Option<&Gate>`, and `net::reconnect(host, port, reached, timeout, gate)` is added.
2. `TransportError` has four more variants: `Protocol(String)`, `Ipv6Only { host }`, `Denied(String)` and `NotSent(String)`. `TransportError::into_rws(addr, doing)` turns each into the user's message. A connection that fails after it was made (`Io`) is shown with the "Nothing answers at ..." message.
3. `NotAllowed` has one more variant, `NotSent(String)`, a whole sentence shown as it is (a request that could not be written as HTTP; Basic sign-in over plain http).
4. `TcpTransport` holds the host, the port and the address it reached, not a resolved `SocketAddrV4` from the start: the name is looked up at the first request, inside `net::connect`, after the gate. It has no `host_header` field.
5. `Auth::Digest` holds `Option<DigestState>` (`None` until the controller has sent a challenge), and `DigestState` has four more private fields (the algorithm, whether the challenge named it, `charset=UTF-8`, `stale`).
6. `Session` is added: the exchange the brief describes (cookies on every request, answer a 401 once, `stale`, R19) over any `Transport`; `Rws` (M6-a2) should hold one. It takes the request by value so an upload's body is never copied.
7. Additions beside the brief's API, all small and tested: `Request::new` / `with_header` / `with_body`, `Response` and `Request` `Debug`, `TcpTransport::{new, with_limits, with_gate, address, is_connected, close}`, `Limits::default`, `CookieJar::{new, store, header, get, names, len, is_empty, clear}`, `Secret::{new, expose, is_empty}`, `DigestState::{choose, stale, realm}`, `basic_header`, `cnonce`, `error::tidy` made visible inside the crate.
8. Size: about 2 200 lines without tests against the brief's "about 800" (`Session`, the checks on outgoing requests, the error wording, doc comments).

**For the next M6 packages** (from both notes): M6-b1 (the mock) opens its listener with `net::listen_loopback(port, gate)`, reads request heads with `http::read_head` (`pub(crate)`) and bodies with `form::decode`, follows the printed examples in `xhtml.rs`'s tests, and can check sign-in as `digest::tests::signed` does (the client's tests use `Digest realm="validusers@robapi.abb", nonce=..., qop="auth", algorithm=MD5`). M6-a2 (the typed client): `Rws` holds a `Session` and a `Box<dyn Transport>`, sends with `session.send(...)`, turns a status outside 2xx into `RwsError::controller(...)`, decodes panel values with `OpMode::from_wire` / `CtrlState::from_wire`, keeps the 50 ms pause between requests, and passes `Config::gate` to `TcpTransport::with_gate`; the E2E texts to assert are those of `error_messages_exact`. M6-a3: `hash::{sha1, base64_encode}` give the WebSocket accept value (then the `expect(dead_code)` line in `hash.rs` goes); `stop_now` needs the worker's cookies on a second connection, so the jar `Session` owns today is shared there (`Arc<Mutex<CookieJar>>`); `ws.rs` opens its socket with `net::connect(host, port, timeout, gate)`. M8-3c1: the guard goes into `net::check` or a `Gate` closure; the source-scan row is `controller-comms/src/net.rs`, and the host it receives is the one the user entered, on reconnects too.

### M8: assistant groundwork

#### Primitives for the sign-ins: `crypto.rs`, `timefmt.rs`, `http::form_urlencode` (M8-3b-1)

For the entry "M8 stage 3: company clouds", primitives.
1. **`crates/ai-core/src/crypto.rs` is private to the crate** (`mod crypto;`, every function `pub(crate)`), as D11 asks until the shared `codec` crate is decided. It holds `sha256`, `hmac_sha256`, `sha1`, `crc32`, `hex`, `b64_encode`, `b64_decode`, and starts with `// Shared-primitive candidate: see docs/completion-plan.md (codec)`. No other crate can call it, so nothing starts to depend on `ai-core` for hashing.
2. **SHA-256 and HMAC-SHA-256 are the code of `crates/mcp/src/sign.rs`, written again** (a protocol or provider crate does not depend on another one for a hash). Two changes to the copy: the message padding is one function shared with SHA-1 (both use the padding of FIPS 180-4 §5.1.1), and the constant table is named `K256`. `mcp` itself is untouched.
3. **Test vectors and where they come from.** SHA-256: FIPS 180-4 examples "abc", the empty message, the 448-bit message and one million "a". HMAC-SHA-256: RFC 4231 test cases 1, 2, 3, 4, 6 and 7 (https://www.rfc-editor.org/rfc/rfc4231.txt, read 2026-12-23; case 5 is a truncated output and is left out). SHA-1: the values of fact 43 of the brief (FIPS 180-4 / RFC 3174 "abc" and 448-bit message, the empty message, and the three sign-in cache names), plus one million "a". CRC-32: the check value `0xCBF43926` for "123456789", and the two checksums inside the message AWS prints in the Amazon Transcribe guide (fact 29 of the brief: `0xf5447a58` over the first 8 bytes, `0xa7ea8ea2` over the first 79). Base64: RFC 4648 §10 (https://www.rfc-editor.org/rfc/rfc4648.txt, read 2026-12-23). Block-edge messages (55, 56, 63, 64, 65, 119, 120 bytes) and every value above were also computed with .NET's `SHA1`, `SHA256`, `HMACSHA256` and `Convert` classes: checks of the code, not domain facts.
4. **Base64 decoding rules (OpenStation's choice where the RFC leaves room).** Standard alphabet only. Padding may be left out; when present it must be the right one. A character outside the alphabet, white space included, makes the text refused (RFC 4648 §3.3: "Implementations MUST reject the encoded data if it contains characters outside the base alphabet"). The unused bits of the last character are not checked, like `mcp/src/b64.rs`. The URL-safe alphabet is not here: M8-3a1 adds `b64url_*`.
5. **None of the primitives is constant-time**, and none has to be: nothing in `ai-core` compares a secret with text an attacker chooses. If that changes, the comparison needs its own constant-time function (as `mcp::sign::open` has).
6. **`ai_core::timefmt` is public** (the release diagnostics and the `Retry-After` date parser reuse it): `parse_rfc3339(&str) -> Option<u64>`, `format_rfc3339(u64) -> String`, `amz_date(u64) -> (String, String)`, `days_from_civil(i32, u32, u32) -> Option<i64>`, `civil_from_days(i64) -> (i64, u32, u32)`.
   - RFC 3339 (https://www.rfc-editor.org/rfc/rfc3339.txt, read 2026-12-23): §5.6 grammar (four-digit year, `T`, seconds required, optional fraction, `Z` or `+hh:mm` / `-hh:mm` required; "the 'T' and 'Z' characters in this syntax may alternatively be lower case"; a space may stand for the `T`), §5.7 (days per month; "The grammar element time-second may have the value "60" at the end of months in which a leap second occurs"; hour 24 not allowed), §5.8 (the examples are in the tests).
   - OpenStation's choices: a time is whole seconds since 1970, so a fraction is dropped and a time before 1970 reads as `None`; a leap second `:60` reads as the second after `:59`; `:60` is accepted at any minute; an offset goes up to 23:59.
   - `format_rfc3339` writes `YYYY-MM-DDTHH:MM:SSZ`, the form botocore writes into the SSO cache file (fact 18 of the brief). `amz_date` returns `("20150830T123600Z", "20150830")` for 1440938160 (facts 6 and 43).
   - The day arithmetic is Howard Hinnant's `days_from_civil` / `civil_from_days`, the algorithm `usage::month_of` already uses. `days_from_civil` takes an `i32` year so it cannot overflow, and answers `None` for a date that does not exist.
7. **`ai_core::http::form_urlencode(&[(&str, &str)]) -> String`** writes `application/x-www-form-urlencoded` text as the URL Standard's form serializer does (https://url.spec.whatwg.org/#urlencoded-serializing, read 2026-12-23): the form percent-encode set "contains all code points, except the ASCII alphanumeric, U+002A (*), U+002D (-), U+002E (.), and U+005F (_)", and "If spaceAsPlus is true and byte is 0x20 (SP), then append U+002B (+) to output". So a space is `+`, `~` is `%7E`, and hex digits are uppercase. **ASSUMPTION** (marked on the function): the brief only says the function exists and quotes no encoding rule, so the choice of the URL Standard's serializer is this package's. The source can be added to the brief's facts and the marker dropped.
8. **The `dead_code` expectation on `mod crypto;`.** Nothing outside the tests calls the primitives yet (their callers are M8-3a1, M8-3b-2, M8-3b-3 and M8-3b-5b). `lib.rs` carries `#[cfg_attr(not(test), expect(dead_code, reason = "…"))]` on that one module; once every function has a caller the compiler reports it as unfulfilled and the package that sees it deletes the line.
- Left for a later package: `usage::month_of` still has its own copy of the civil-date arithmetic (public, used by the app); a package that edits `usage.rs` can make it call `timefmt::civil_from_days` (a test already checks the two agree).

#### The MCP client core over stdio (M8-5b3a)

For the entry "M8 stage 5: MCP client" (the HTTP half is added by M8-5b3b). Fact numbers are those of the brief; every page was opened by the brief's research on 2026-12-23.
1. **Where it lives.** `crates/mcp/src/client/mod.rs` (the protocol) and `conn.rs` (the connection), as ADR-013 assigns "MCP server and client, transports" to this crate. No new dependency. The crate starts no program: `StdioConn::from_child` takes a process the application has already started, and `StdioConn::from_pipes` takes two byte streams (tests). The test `crate_spawns_no_process` reads every source file of the crate and fails when one starts a program.
2. **Which generation a stdio server speaks** (Facts 31, 32; https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/stdio and .../basic/versioning). The client sends `server/discover` first.
   - A result with `supportedVersions`: a 2026 server; the version used is the first of ours the list holds.
   - Error `-32022`: a 2026 server ("Do **not** fall back to `initialize`"). Another 2026 version of ours named in `data.supported` is tried; when there is none the error reads "this server speaks MCP ...; OpenStation speaks ...". `initialize` is never sent in this case, also when the list holds a 2025 version. A `-32022` without a list is treated the same way.
   - Any other error, whatever its code, or no answer within the time: a 2025 server ("The fallback **MUST NOT** be keyed to one specific error code").
   - OpenStation's choice: a result without `supportedVersions` counts as "any other" answer, like the brief's HTTP rule A-S5-8.
   - OpenStation's choice: the unanswered `server/discover` is not cancelled; a silent server is taken for a 2025 server not yet greeted, and the 2025 rule forbids cancelling `initialize` (Fact 45). A late answer to it is passed over.
   - The generation holds for as long as the server runs (Fact 32). `Client::era()` gives it, and `Client::connect_legacy` (an addition) connects to a server already known to be a 2025 one without asking `server/discover` again.
3. **The 2025 handshake** (Facts 11, 12, 20; .../2025-11-25/basic/lifecycle). `initialize` with `protocolVersion: "2025-11-25"`, `capabilities: {"elicitation": {}}` and the client's name and version; a reply version outside `mcp::LEGACY` is an error and the connection is dropped; then `notifications/initialized`. When neither question is answered the error quotes what each got.
4. **2026-07-28 requests** (Fact 22) each carry `_meta` with the version, `clientCapabilities` `{"elicitation": {"form": {}}}` and `clientInfo`.
5. **Input required** (Fact 27; .../2026-07-28/basic/patterns/mrtr). For `tools/call` on a 2026 server, each `elicitation/create` of `inputRequests` goes to `AskUser`; the call is sent again with a new id, the whole original call, `inputResponses` under the server's own keys, and `requestState` exactly as received. No `requestState` received means none sent; no `inputRequests` means the call is sent again at once without answers. The state and the answers live inside one `call_tool`.
   - OpenStation's choices: at most 6 such rounds, then an error; a `requestState` of JSON `null` counts as none; an answer from `AskUser` that names none of `accept`, `decline`, `cancel` is sent as `cancel`.
   - A request the client never declared (sampling, roots, URL-mode elicitation) stops the call with "the server X asked for Y, which OpenStation does not offer" (Fact 27). All requests of a round are checked before the user is asked anything.
6. **Requests a 2025 server sends while a call is open** (Facts 16, 20, 21). `elicitation/create` in form mode or without a mode goes to `AskUser`; `mode: "url"` gets `-32602`; `ping` gets `{}`. OpenStation's choices: `sampling/createMessage`, `roots/list` and anything else get `-32601` "Method not found"; while the tool list is read there is nobody to ask, so a form then is answered `{"action": "cancel"}`.
7. **Requests a 2026 server sends on stdio** are not answered (Fact 31: the client must not write responses, the server must not write requests to `stdout`). OpenStation's choice: the call goes on, and if it then runs out of time the error names the requests that got no answer.
8. **Time limits and Stop** (Facts 13, 31, 45). A request not answered in time, or stopped by the user, is given up with `notifications/cancelled {requestId, reason}` in both generations on stdio; the connection stays usable and the late answer is passed over. Defaults: `CONNECT_TIMEOUT` 10 s, `CALL_TIMEOUT` 120 s (OpenStation's choices). The time the user takes over a 2025 server's form is not counted against the call. **Each page of `tools/list` gets the time given to `connect`** (OpenStation's choice); `Client::set_list_timeout` gives the list its own time, and M8-5b4a decides whether the per-server `timeout_s` sets it. The time limit and Stop also hold when the server is not reading its input (point 12).
9. **Tools** (Facts 17, 19, 44). `tools/list` follows `nextCursor`. `readOnlyHint` and `destructiveHint` are kept as given or absent (the application decides whether to believe them). A tool with `execution.taskSupport == "required"` is left out with a warning, in both generations (OpenStation offers no tasks); so is a tool without a name. On stdio an `x-mcp-header` annotation is ignored and left in the schema (Fact 29). OpenStation's choices: a list is given up when a cursor comes twice or after 500 pages. **ASSUMPTION** (marked in `Client::list_tools`): an empty `nextCursor` ends the list like a missing one; the brief quotes no rule for it.
10. **Results** (Facts 19, 26). A result without `resultType` is complete; a 2025 result is always complete; a type the client does not know is an error. A tool's own failure (`isError`) is a result, not an error.
11. **Changes of the tool list** (Facts 17, 24). `notifications/tools/list_changed` sets `Client::tools_changed`; `list_tools` clears it. Listening for changes on a 2026 server (`subscriptions/listen`) is deferred, as the brief decides: tools are fixed per chat, so the application lists them again when a chat starts and the list's `ttlMs` (`Client::tools_ttl_ms`, the shortest of the pages) has run out.
12. **The stdio connection** (Facts 14, 15, 31). One message per line. The server's error output is kept (the last 200 lines, 2 000 characters each) and is never a failure. Closing: the server's input is closed, the server gets 2 s, then the process is ended. OpenStation's choices: a line on standard output that is no JSON-RPC message is noted beside the error output and skipped; a message over 32 MB ends the connection; at most 1 024 messages are read ahead; a connection dropped without `close` ends its process at once. **Messages are written by a thread of their own:** `StdioConn::send` queues the line and returns, so a server that is not reading cannot hold the client where neither the time limit nor Stop is looked at. A message that cannot be written shows as the error of the wait for its answer or of the next `send` (`ClientError::Exited` for a closed input, else `ClientError::Io`); at most 64 messages wait, then `send` fails with "the server is not reading its input"; a request given up before the server read it still reaches the server later, followed by its `notifications/cancelled`; `close` lets the waiting messages be written, closes the input, and gives the server 2 s from the moment `close` was called. Known limit: with `from_pipes` there is no process to end, so a writing thread held by a reader that neither reads nor closes stays until that reader closes its end; `from_child` has no such case.
13. **Differences from the brief's interface sketch**, each the smallest that keeps its intent: `ServerAsk` has only `Form` (and is `#[non_exhaustive]`); `Client::era()` gives `&Era`, not an option, with the added accessors `capabilities`, `name` / `set_name`, `set_list_timeout`, `take_warnings`, `tools_ttl_ms`, `output_tail`, and `connect_legacy`; `StdioConn::from_child` and `from_pipes` return a `Result`; `Conn` has one more method with a default, `output_tail`, and `Conn::send` is expected not to wait for a slow server (M8-5b3b's HTTP connection keeps to that in its own way); `ClientError` is `#[non_exhaustive]` with `Exited`, `Io`, `Timeout`, `Cancelled`, `Rpc`, `Protocol` (M8-5b3b adds `Lost`); `crates/mcp/Cargo.toml`'s description now says "server and client".

---

## User decisions on the plan — 2026-12-23

Asked directly; these settle the items the completion plan listed as waiting.

1. **Four internal crates, approved** (none contains third-party code): `controller-api` (D1), `netguard` (D6), `codec` (D11), `fuzzkit` (D12). Each gets its crate-map row in architecture.md from the package that creates it.
2. **macOS and Linux use the systems' own programs** (D8): `curl` for HTTPS, `security` (macOS) and `secret-tool` (Linux) for keys. This replaces the lines of ADR-013's dependency plan that named `ureq`, `rustls`, `rustls-platform-verifier` and `keyring`.
3. **Logging through the `log` facade with OpenStation's own logger** (D17), in place of `tracing` named in conventions.md. conventions.md changes when the logging package (REL-a1) lands.
4. **Licences.**
   - Accepted: the fonts and Unicode data that the UI library ships (OFL-1.1, Ubuntu Font Licence 1.0, Unicode-3.0), and `libfuzzer-sys` (`(MIT OR Apache-2.0) AND NCSA`) for fuzz targets that run only in CI.
   - **The rule, as the user put it (paraphrased):** the software must be free of any future licensing cost. Everything used to create it must be free for commercial use, or written by the project. This covers linked code, data and fonts compiled into the program, and the tools, SDKs and libraries the build needs.
   - An audit against this rule is under way (every crate in the lock file, the Microsoft libraries the Windows build links, tools, fonts, planned additions). Its checked result goes to `docs/plan/licences.md`; anything that does not meet the rule is brought back to the user.
5. **Readings of acceptance text: left to the project's judgment**, with one requirement: the software must perform smoothly on every platform it runs on. Chosen:
   - M1, round trip over the whole corpus: every corpus file that parses round-trips to an identical tree; the six files with lexical errors keep their errors after formatting (they have no tree to compare). The box is ticked on that reading.
   - M3, IK honouring the configuration: inside the narrow singular bands where one configuration bit is undefined, the pose is checked and the configuration is not. The box stays ticked with that note.
   - M5, the north-star program built visually: the hand-written original is written in the shape the visual tools produce, as long as it stays a natural RAPID program.
   - M2, 60 fps at 1M triangles: judged on the optimized build with vsync off (95 % of frames within 16.7 ms) on a real GPU, **and** a budget for the per-frame work on the CPU side that is checked in CI on Windows, Linux and macOS. Frame rates on macOS and Linux GPUs stay [UNVERIFIED] until measured on real machines.
   - In general (D32 in plan/README.md): a performance budget is checked on every platform CI can run; where only a real machine can tell, the result stays [UNVERIFIED] for that platform.
6. **The tool's turn next to a very short move** (A-M3-3 item 5): kept as built. It stays an assumption until a controller's trace says otherwise.

**The remote.** The repository already held one commit made on GitHub (a `LICENSE` file with the Apache 2.0 text). It was kept: the local commits were placed on top of it and pushed as a fast-forward. Asked whether the project stays "MIT OR Apache-2.0" or becomes Apache-2.0 only, the user answered: **keep it dual-licensed, MIT or Apache-2.0** (Cargo.toml, `LICENSE-MIT`, `LICENSE-APACHE`). The bare `LICENSE` file from that first commit repeated the Apache 2.0 text and is removed, so the repository shows both licences.

---

## Licence audit against the "free for commercial use" rule — 2026-12-23

Full result with every quoted licence sentence: [plan/licences.md](plan/licences.md). It was researched by three agents and re-checked by a fourth against the licence texts and the vendors' terms pages. It reports what the texts say; it is not legal advice.

**What holds.** Cargo.lock lists 441 packages: 12 are this workspace's, 429 are third-party. No crate's only choice is a copyleft licence, and none carries a fee or a field-of-use limit; where an expression offers a choice (for example `Apache-2.0 OR GPL-2.0-only`), the permissive side is taken.

**Corrections to the exception recorded earlier today.** The first wording named OFL-1.1 fonts and "Unicode data". What is really compiled in:
- Ubuntu Light under the Ubuntu Font Licence 1.0; Hack under MIT plus the Bitstream Vera licence; the UI library's icon font under MIT. The OFL-1.1 font (Noto Emoji) is not compiled in with the features in use.
- Unicode-3.0 covers code as well as data: the crates `yoke` and `zerofrom`, and part of Rust's own standard library, so no Rust program can avoid it.

All of these allow commercial use at no cost with their notices; a font may not be sold by itself. **The user keeps them** (asked with the corrected facts). The texts go into the third-party notices (package REL-b1b), and the licence test (LIC-1) pins the embedded fonts by hash.

**The Windows build chain.** The Windows program is built for `x86_64-pc-windows-msvc` and statically links Microsoft's C runtime and Windows SDK libraries, fetched by `xwin`. Microsoft's terms tie using them to a Visual Studio licence. The free Community edition covers individuals and open-source projects; a company building a closed-source program would need a paid licence; and the texts do not clearly say the statically linked runtime may be shipped. A trial build for `x86_64-pc-windows-gnu` compiled and passed the tests of two crates, but the app crashed before `main` (the crash ADR-005 recorded).
- **The user's decision: move off Microsoft's libraries.** Package LIC-3 tries the LLVM/MinGW toolchain (`x86_64-pc-windows-gnullvm`, then the cause of the gnu crash). `rustup target add` for it is allowed.
- Until that works, the present build stays, on this recorded basis: OpenStation is open source (MIT or Apache-2.0), which the Community terms cover. LIC-2 records what remains.

**Linux.** The windowing library links bindings generated from a KDE protocol description marked LGPL-2.1-or-later, inside a crate that declares MIT. It costs nothing; whether the LGPL reaches generated bindings is a legal question the texts do not answer. **The user keeps Wayland**, with a requirement: it must not stop OpenStation running on any common Linux system. The one build carries both Wayland and X11 and chooses at start (lead note L17 in plan/README.md adds the fallback and a way to force one). Asking the library's maintainers to make that protocol optional is a public post under the user's account; it is drafted and shown to the user before it is sent.

**Applied without asking, because the rule decides them:**
- The Windows installer uses zlib compression, not NSIS's LZMA module (CPL-1.0).
- CI caches with `actions/cache` (MIT) in place of the earlier cache action (LGPL-3.0).
- The managed Python is downloaded on the user's machine and never redistributed by default: its build bundles components beyond the approved PSF licence (one with a source-offer condition on Linux). Carrying it in the transfer archive stays off until that list is approved.
- The UI library's default window icon (its own logo) is replaced by OpenStation's own in REL-b1a; the icon font's unused logo glyphs get a trademark line in the notices.

**Open for the user:** Linux packaging. An AppImage carries a runtime that statically links an LGPL-2 library; the alternative is to ship a `.deb` and a `.tar.gz` only (quality.md names "AppImage + deb"). Asked when the packaging package (REL-b2) comes up.

---

## Round 2 of the completion plan — 2026-12-23 (c)

Sixteen more packages of [completion-plan.md](completion-plan.md) were built, each checked and fixed, and integrated into `main` on 2026-12-23: M3-c3, M3-c4, M2-a3, M2-a6, M2-d3, M8-2a0, M8-2a1, REL-c1, M1-a6, M8-3a1, M8-5b3b, M8-3a2, M1-a5, M5-b1, M1-a2a, M4-c1. This entry holds their decisions, assumptions and sources as each package recorded them, and the lead's decisions taken at integration. Two packages carry an ADR for a new crate: ADR-014 (`fuzzkit`, M1-a2a) and ADR-015 (`controller-api`, M4-c1), below this entry.

**The lead's decisions at integration** (lead notes in [plan/README.md](plan/README.md)):
- **L18, ID-token audiences** (the point M8-3a1 left open). OpenStation trusts no audience but its own client id: `check_claims` is to refuse an ID token whose `aud` lists anything else, and when `azp` is present it must equal the client id. A profile may name further trusted audiences only with the provider's documentation as the source. M8-3a5 builds this and quotes OpenID Connect Core §3.1.3.7 steps 3 to 5 from the published text. Until then `check_claims` accepts a list that holds the client id beside other audiences (M8-3a1, decision 10). M8-3a1's two other points were settled by M8-3a2: a token type other than bearer is refused, and `OAuthError::Local` carries a failure on this computer.
- **L19, pages of `STATEMENT_ROWS`** (M5-b1). The page of a statement row is the page its Syntax block starts on, the rule `BuiltinSignature::page` follows for every form (RAISE 582, RETURN 626), not the first page of the manual's section. Confirmed; no longer pending.
- **L20, test-only crate edges.** A small crate may name another workspace crate under `[dev-dependencies]` when a brief asks its tests for it and nothing under `src/` uses it. The first case is `virtual-controller` → `rapid-core` (M3-c3), so that the engine's tests can run files of the RAPID corpus. Nothing under `src/` uses it; the engine still takes IR only ("the engine takes IR only" is a rule about `src/`); the application's dependency graph is unchanged (the app already depends on both); no third-party crate is added. The edge is listed in architecture.md's crate map. M3-c3's fallback (the test in `crates/openstation-app/tests/`) is not needed.
- **L21, CI actions.** Workflows use `actions/checkout@v7`, `dtolnay/rust-toolchain@stable` and `actions/cache@v6`, and nothing else without a licence check recorded in `docs/plan/licences.md` (`Swatinem/rust-cache` is LGPL-3.0 and is not used). A job that is added copies the cache step of the `check` job and gives it its own key. Applied at integration to M1-a5's `bench` job, which was written with `actions/checkout@v4` and `Swatinem/rust-cache`: it now uses `actions/checkout@v7` and `actions/cache@v6` with the key `cargo-bench-<os>-<hash of Cargo.lock>`.

**Plan decisions now implemented** ([plan/README.md](plan/README.md)):
- **D1** (`controller-api`): M4-c1, the main design (ADR-015), not the fallback.
- **D2** (one serial order for `exec.rs`): M3-c3, then M3-c4.
- **D9** (cross-target standard libraries on the development PC): REL-c1.
- **D10** (additive `automation-api` variants as an addendum to ADR-002): M2-a3, below.
- **D11** (shared primitives as private modules): `b64url_*` in `ai-core/src/crypto.rs` (M8-3a1); `oauth/http1.rs` marked as a candidate (M8-3a2).
- **D12** (`fuzzkit`): M1-a2a, the main design (ADR-014), not the fallback.
- **D15** (command kinds): `target.snap` is `Edit`, `snap.mode` is `Setting` (M2-a3); `robot.models` is `Read`, `station.new robot=` stays `File` (M2-d3).
- **D19** (`.ostation` versions allocated at integration): M2-d3 took version 5 and fixed the version-4 line.
- **D22** (ID-token signatures): M8-3a1 and M8-3a2 do not check the signature; M8-3a6 does, for ChatGPT.
- **D24 and L3** (VelSet, PathAccLim and SingArea \Wrist recorded, the run goes on at the defaults): M3-c3.
- **D28** (names owned by their package): `snap.mode`, `target.snap` (M2-a3).
- **D31 and L4** (one signature table): M5-b1 declares no signature type of its own and needed no `OVERRIDES` entry.

**Assumption ids.** As in wave 1, the new assumptions keep the ids their `// ASSUMPTION:` comments and log notes use, so this log stays in step with the code: A-M3-4, A-M3-5, A-M3-7, A-M3-9, A-M3-14 and A-M3-15, with A-M3-8 and A-M3-10 parked (M3-c3; the run log prints "A-M3-4", "A-M3-7" and "A-M3-14" and tests read them); A-M3-6 (M3-c4); A12 and A14 of [plan/m8-s2.md](plan/m8-s2.md) (M8-2a0); A5 and G4 of the same brief (M8-2a1); A-S5-8 of [plan/m8-s5-extras.md](plan/m8-s5-extras.md) (M8-5b3b); S8 of [plan/m4-services.md](plan/m4-services.md) (M4-c1). A41 (wave 1) is now applied in the app (M2-d3). Assumptions written without an id are named by their place in the code: `http::pct_decode` and `earliest_refresh_at` (M8-3a1), `oauth::browser::open_os` (M8-3a2), `modeling::table_layout` (M2-d3), `mirror`, `mirror_value`, `Reader::feed` and `initialize` in `mcp/src/client/http.rs` (M8-5b3b). Plain A-numbers are left for a later change that renames code and log together.

### M1: RAPID toolchain

#### Parse budget, the 20 % gate, the CI bench job, the coverage script (M1-a5)

No `// ASSUMPTION:`; no RAPID, RWS or robot fact; no third-party crate; no library code of rapid-core changed.
1. **The 20 % gate judges the lower bound, not the mean.** `bench_gate` fails only when the lower bound of the confidence interval (95 %, criterion's default) of the change in mean time is above +0.20, i.e. the parser is at least 20 % slower with that confidence. Reason: an unchanged-code comparison on the development PC already showed an interval reaching +15.9 % (brief, Assumptions), so a gate on the point estimate would flake on shared runners. Whether this is quiet enough on GitHub runners is measured by the first CI runs (brief, Assumptions: "A 20 % gate on shared CI runners"). Known risk: on the busy development PC the same unchanged code against the same saved baseline once gave criterion `change: [+39.162% +46.903% +55.032%]` and `result=REGRESSION`. The lower bound covers noise within one run, not a change of load between the base run and the head run, which is the CI situation. Mitigations for REL-b3 if false failures appear (not built): benchmark both sides once more and fail only when both comparisons say REGRESSION, or measure base and head alternately in several short rounds.
2. **The gate reads criterion's private file and fails loudly when it changes.** criterion documents its JSON files as private ("may change at any time without warning", brief Fact 4) and documents no non-zero exit on a regression (Fact 5). Observed: criterion 0.7.0 printed "Performance has regressed." for a +98.8 % change and exited 0, so its exit code cannot be the gate. `bench_gate` reads `parse/module_*_lines/change/estimates.json` with a small JSON reader of its own (rapid-core has no JSON crate); a missing member, a non-number, bounds the wrong way round, a change below -100 % or a confidence level outside (0, 1) is exit 2 with a message naming `read_change` as the place to update. It also refuses zero or several comparisons, and a comparison older than its `new/estimates.json` by more than 2 s (an earlier run's leftover). Source for that rule: criterion 0.7.0 `src/analysis/mod.rs` writes `new/estimates.json` (lines 174-180) before `compare::common` writes `change/estimates.json` (`src/analysis/compare.rs` lines 133-140), so in one run the comparison is never older than the measurement.
3. **Same text on both sides of a comparison.** The generated module moved to `crates/rapid-core/benches/gen_module.rs`, included by `benches/parse_bench.rs` and `examples/parse_budget.rs` (`#[path]`). The CI job skips the comparison, and says so in the job summary, when there is no base commit (all zeros), the base is not in the clone (rewritten history), the base has no `benches/parse_bench.rs`, or the base has `gen_module.rs` and it differs from the new commit's. The budget check runs in every case. `crates/rapid-core/Cargo.toml` sets `autobenches = false` (cargo would otherwise build `benches/gen_module.rs` as a benchmark of its own); `parse_bench` stays declared.
4. **`parse_budget` also has `test = true`** (the brief names only `bench_gate`): its unit tests, including `the_generated_module_stands_for_the_budget` (5,000+ lines, parses with no diagnostic), run in the `check` job on all three systems, so a generator that drifts fails on every push.
5. **coverage.ps1 deviates from the brief's command in three places, on purpose.**
   - The coverage flag is passed as `--config target.<triple>.rustflags=['-Cinstrument-coverage']`, not through `RUSTFLAGS`. Cargo joins `--config` arrays with the config files' entries (brief Fact 13), so the checkout's crt-static flags and the developer's own linker settings stay in force and the script needs no machine-specific library paths (the brief's version repeated one developer's library paths, which cannot go into a public file). Fact 13 called this form "documented, not tried"; it was tried and works. The script refuses to run when `RUSTFLAGS` or `CARGO_ENCODED_RUSTFLAGS` is set, because cargo then ignores configured rustflags and the flag would be lost.
   - `llvm-profdata.exe` and `llvm-cov.exe` are looked up under the toolchain's host triple (`rustc -vV`), not a hard-coded `x86_64-pc-windows-gnu`.
   - The percentage is added up from `llvm-cov export --summary-only` (JSON) over the files under `crates\<crate>\src`, not parsed from the table's TOTAL row, which also counted program-ir and a std file (brief, Assumptions). The export call takes no `--ignore-filename-regex`, so the number rests only on that path prefix. The table's ignore pattern names the checkout's folders starting from the checkout's own path (letters either case, each separator `\` or `/`), and the standard library as `/rustc/<40 hex digits>/`, so folders called `tests`, `benches`, `examples`, `rustc` or `crates` above the checkout hide nothing (found in checking).
   - Native programs run through a helper that keeps the error preference at `Continue`: Windows PowerShell 5.1 turns a program's error-output lines into error records when the caller redirects the script's output, and with `Stop` cargo's first progress line ended the script.
6. **"35 functions have mismatched data"** is printed by llvm-cov for rapid-core. Not investigated; the measured numbers are taken with it present.

#### The generic fuzz engine in `fuzzkit` (M1-a2a)

No `// ASSUMPTION:`; no RAPID, RWS, robot or provider fact. The crate decision is ADR-014 (below). Interface details beyond the brief (additions; nothing in the brief removed or renamed):
- `guard::Outcome` has a fourth variant `NotStarted(String)` for when the system refuses to start the thread; `guard::run_guarded_with_stack(f, timeout, stack_bytes)` exists beside `run_guarded`, for work that recurses deeply (the brief's risk note: checker, formatter and lowering run on the caller's stack).
- `crash::save` writes `.mod` as the brief says; `crash::save_as(..., extension)` lets other formats (REL-a3) choose theirs. Saving the same failure on the same input twice writes the same two files.
- `pool::serve` catches a panic in the work function and answers it as a failure record starting `panic: `, so a panicking worker shows up as `Verdict::Failed` with the message; an abort or a stack overflow still ends the process and shows up as `Verdict::Died`.
- `pool::Pool` has `run`, `run_batch`, `shutdown`, `starts`, `live_workers`. Verdict and answer variants are named `Clean` / `Novel` (not `Ok`). Frames are capped at 64 MiB (`pool::MAX_FRAME`); a longer length read from a stream is a broken stream, refused before allocating. An input longer than `MAX_FRAME` given to `run` or `run_batch` is an `io::ErrorKind::InvalidInput` error, checked before any worker is started or written to. Each worker has a writer thread beside its reader thread; the time-out counts from the hand-over of the framed request, so it covers the write, and a worker that never reads its input is killed and reported as `Verdict::Hang` instead of blocking the pool in a pipe write. A failed write is `Verdict::Died("it stopped reading input (...); ...")`. A time-out too large to add to the clock means no deadline. The selftest worker takes `--stall` for the pool test of this.
- `cli::parse` keeps unknown arguments in `Options::extra`, in order, so a fuzzer can add flags. `--secs` defaults to 60 (the milestone's run length; the brief gives no default). `cli::replay_files` lists the files `--replay` names.
- `bytes::apply` with `max_len` 0 applies nothing (so `mutate` returns `None`); a growing mutation at the cap applies and the end is cut.
- **Reference values used by tests** (generic algorithms, not domain facts): SplitMix64 with seed 0 gives `0xE220A8397B1DCDAF`, `0x6E789E6AA1B965F4`, `0x06C45D188009454F` (Vigna's public-domain reference `splitmix64.c`); FNV-1a 64 gives `0xcbf29ce484222325` for the empty input, `0xaf63dc4c8601ec8c` for `a`, `0x85944171f73967e8` for `foobar` (the FNV reference test values).

#### Scenario SC-M1-01 (M1-a6)

Nothing new decided; no `// ASSUMPTION:`. The test reads the page it expects (466) from rapid-core's generated table (`rw6_signature("MoveL", BuiltinKind::Instruction)`) and also pins it, so a regenerated table that moved MoveL's page shows up here; the rule itself is M1-a4's (3HAC050917-001 rev AC, p. 466).
- Deviations from the brief: the station's "`\ID` follows the target" step asserts the stronger form (`rapid.write` succeeds and `rapid.read` shows the line); the backup half writes the in-order line first and asserts no "syntax p." row before writing the module's original text back; extra assertions: the station's code and undo history are unchanged after the refusal, the backup's `program.check` report has exactly one row in total, and both RobotWare releases are checked to be ones whose builtin arguments are judged, so the scenario cannot pass vacuously.
- **Found, not fixed** (the package changes no app code): in a backup, `rapid.write` answers "module {m} written ({n} lines) and built" (`crates/openstation-app/src/api/inspect.rs`, `rapid_write`) even when the module does not build. Suggested: "written; does not build (N errors)".

### M2: 3D station

#### Hook display, snap and place-on-ray operations, snap commands, the trial copy (M2-a3)

1. **ADR-002 addendum: the automation-api M2 vocabulary** (D10, approved; ADR-002 says the v0 surface "is locked when its first real consumer lands (M2), and surface changes until then go through this log"). Added to `crates/automation-api/src/lib.rs`, all additive, no dependency, plain data:
   - types `DisplayStyle { Shaded, ShadedEdges, Wireframe, Points, BoundingBox }`, `DisplayChange { Mode, Visible, Opacity(f64), ColorRgbLinear([f64; 3]) }`, `SnapStyle { Vertex, EdgeMidpoint, FaceOrigin, CircleCentre, Free }` (all `#[non_exhaustive]`), `DrawnAs { hidden, fill, edges, points, bounding_box, transparent }`, `DisplayReport { own_mode, effective_mode, visible, opacity, color_rgb_linear, drawn }`;
   - `StationOp::SetDisplay { id, change }`, `SetGlobalDisplay { mode: Option<DisplayStyle> }`, `SetSnapMode { mode }`, `PlaceTargetOnRay { name, origin_mm, direction }`;
   - `Probe::Display(EntityId)`, `Probe::GlobalDisplay`; `ProbeValue::Display(DisplayReport)`, `ProbeValue::GlobalDisplay(Option<DisplayStyle>)`.
   The crate rule stands: `DrawnAs` is the render plan's draw decision (domain data), never pixels. A hook written before these variants compiles unchanged and answers `Unsupported` (`an_older_hook_answers_the_m2_vocabulary_without_a_change`). In the app (`hook.rs`): `SetDisplay` and `SetGlobalDisplay` call `AppState::set_display` / `set_global_display`; `SetSnapMode` sets the snap mode; `PlaceTargetOnRay` calls `AppState::place_target_on_ray`, which the Place tool's click also calls after casting the ray through its pixel. `Probe::Display` fills `drawn` from `render::plan::object_draw` with the selection outlined as the window outlines it. Each error is an `InvalidState` naming the object or the ray and why.
2. **`AppAutomation::trial_copy()`** is the one place that says what a copy for trying a command holds. It writes every field out (no `..Default::default()`), so a field added later does not compile until it is decided there. `agent::try_on_copy` and the tests in `agent/changes.rs` use it. *Deviation:* the brief says only `templates` and `clip` are copied; the kept AI previews are copied too, because `apply` is itself tried on a copy before the user decides, and on a copy without previews it would answer "no such preview". `last_sim` is not copied (a trial is not a run). Test: `hook::tests::trial_copy_carries_templates_clip_and_kept_previews_only` (renamed from the brief's `trial_copy_carries_templates_and_clip_only`), `agent::tests::an_apply_is_tried_on_a_copy_that_holds_the_kept_previews`.
3. **Command kinds (D15):** `target.snap` is `Edit` (`edits: true`; an AI client's call is tried on a copy); `snap.mode` is `Setting` (`edits: false`; not saved, not an undo step). Names as owned by M2-a3 (D28).
4. **The line of sight of `target.snap`** starts at `at - unit(dir) * (|at - centre| + radius + 1000 mm)`, centre and radius being the visible scene's bounding sphere (`AppState::scene_bounds`). *Deviation* from the brief's `scene radius * 2 + 1000 mm`, which misses the scene when `at` is given beyond it along `dir`. Test: `target_snap_places_station_and_backup_targets` places `pFarBelow` from z = -20000 (with the brief's distance it fails with "No surface there to put a target on").
5. **Smaller choices:**
   - `AppState::place_target_on_ray_in(ray, name, frame, mode)` and `AppState::backup_place_on_ray_as(ray, at, style, mode, name)` exist beside the brief's `place_target_on_ray(ray, name)` and `backup_place_on_ray(ray, at, style)` (which are thin wrappers and still serve the window's clicks), because `target.snap` takes `wobj=`, `mode=` and `name=`.
   - A placed target's name is checked with `rename::name_problem` (RAPID rules) against every name in use and the station's path names (a path is a PROC in the same module as the target's declaration). With a backup open the same check runs first (taken = a word the task's modules use, `ImportedCell::name_free`), so a reserved word or an RW6 instruction name is refused with the station's sentence even when no module contains it (found in checking: before, `name=WHILE` reached the build and came back as a compiler diagnostic).
   - On a station, `target.snap` refuses `path=`, `before=` and `after=` and says to place the target and then use `path.add`; with a backup it refuses `wobj=`.
   - The window's snap bar, ribbon snap buttons and the Geometry tab's Snap list run `snap.mode` through the engine (`ui/snapview.rs`: `set_snap_mode`; also `ui/ribbon.rs`, `ui/shapes.rs`, which the brief's file list did not name). The `--demo-*` dev flags still set the mode directly.
   - Circle centre on a part without exact circles is refused with its own sentence; `Probe::Display` and `SetDisplay` on a target answer `InvalidState` ("targets have no display mode, opacity or colour"), not `UnknownEntity`.
   - The hook checks `Opacity` and `ColorRgbLinear` values (0 to 1, NaN refused) before narrowing them to `f32`; `ColorRgbLinear` keeps the object's fourth colour channel.
   - The sentence `NoSurfaceHere` now reads "No surface there to put a target on (a hidden part is not hit)."
6. No `// ASSUMPTION:` was added. The orientation of a snapped target (tool Z into the surface, X = world X projected) is the existing OpenStation convention in `viewport::snap`. No RAPID, RWS or robot-model fact beyond the RAPID naming rules `rename::name_problem` already applies.

#### Mesh import scenario SC-M2-14 (M2-a6)

1. **The `import` command's error sentence is the window's** (`Text::StatusImportFailed`, "Import of {} failed: {}"), so a command line, script or AI client sees which file failed. The success sentence is unchanged.
2. **`i18n::fill(template, &[values])`** fills a template's `{}` slots in one pass, in order, so a value that contains `{}` (a file name may) is never taken for a later slot. Used in `ui.rs` (status bar) and `api/commands.rs` (`import`). Other `replacen("{}", ...)` chains in the crate (for example `cellpaths::fill`) are unchanged and can move to it later.
3. **Sample files written by hand** for SC-M2-14 (`e2e/samples/cube_stl.stl`, `cube_obj.obj`, `tri_gltf.gltf`); no third-party or private file. Their stems differ because a part takes its file's stem as its name and two parts of one name would make `display.set objects=<name>` ambiguous. `.gitattributes` already marks `*.stl` binary, so the ASCII STL is stored byte for byte.
4. **Sources:** glTF 2.0 specification, section 3.4 "Coordinate System and Units" ("glTF uses a right-handed coordinate system. glTF defines +Y as up, +Z as forward, and -X as right" and "The units for all linear distances are meters."), and section 2.4 (buffers "MAY also be embedded directly in JSON using Data URI"), https://registry.khronos.org/glTF/specs/2.0/glTF-2.0.html. STL and OBJ as millimetres, Z up, is the existing documented OpenStation default (`station_model::import`), not a format fact. No `// ASSUMPTION:`.

#### Every catalog robot in the app (M2-d3)

1. **`.ostation` version 5 (`archive::V_ROBOT_MODEL`): a robot other than the IRB 4600-40/2.55.** `robot.model` holds the catalog id (`irb1200-7-0.7`); the IRB 4600-40/2.55 keeps writing `IRB4600-40/2.55` (its catalog alias, the string every earlier file wrote), so its stations keep their version and bytes. The number was allocated by D19 (4 + 1). In code: `const V4: f64 = 4.0; pub const V_ROBOT_MODEL: f64 = 5.0; pub const VERSION: f64 = V_ROBOT_MODEL;`; the loader reads `READABLE_VERSIONS = [1.0, 2.0, 3.0, V4, V_ROBOT_MODEL]`. Version choice: `if other_robot { V_ROBOT_MODEL } else if v4_content { V4 } else { 3.0 }`; a later format change adds its condition above (highest first). A missing `robot.model` loads as the IRB 4600-40/2.55; an unknown one, or one that is not text, is a schema error.
2. **Fix of the version-4 line (D19).** `save_text` returned the constant `VERSION` for version-4 content; it now returns `V4`, so raising `VERSION` no longer moves those stations to the newest version. Test: `archive::tests::irb4600_40_255_station_still_writes_old_model_string`.
3. **New-station table layout per robot family (OpenStation's choice, not ABB data).** IRB 4600 family: unchanged, top centre (1600, 0, 720) relative to the base, 800 × 600 mm. IRB 1200 family: top centre (400, 0, 250), 300 × 400 mm (x 250..550, clear of the base front at 105 mm; top below the 399.1 mm shoulder). `modeling::tests::new_station_table_is_reachable_for_every_model` reaches the top centre of every robot's table, and the four top corners for both IRB 1200 variants, with the default 300 mm tool pointing down. `// ASSUMPTION:` on `modeling::table_layout`.
4. **Home position = all axes 0 (OpenStation convention).** `robot.home` and `AppState::robot_home` drive the robot to `description.home_deg` (all zero for every catalog entry). The catalog's `// ASSUMPTION:` (M2-d1) covers it.
5. **A41 applies in the app.** `ImportedCell::open` picks the robot with `robots::for_product_line` on the backup's robot line; a line that names no catalog robot keeps the IRB 4600-40/2.55 in 3D with `robot_modeled = false`; no line keeps today's note and the IRB 4600-40/2.55. `// ASSUMPTION: A41` at the match in `imported.rs`.
6. **A linked backup with another robot.** Loading a station whose `backup.origin` names a backup with another robot keeps the station's robot and adds a load note ("The station's robot is ABB <a>; the linked backup's robot is ABB <b>. The station's robot is kept."). The backup's own runs use the backup's robot. A linked backup whose robot line names no catalog robot always gets the note, with its own line marked not modelled.
   - **A backup robot that is not modelled is never shown as a catalog robot** (found in checking). `ImportedCell::robot_label()` is the catalog name when `robot_modeled`, else "<robot line> (not modelled; the virtual controller cannot run it)"; the Controller tab and the linked-backup note use it. `robot.models` marks no row current for such a backup (except a station robot that differs from the stand-in) and appends "; the open backup's robot <line> is none of them". New i18n strings `RobotModelsBackupOther`, `BackupRobotNotModelled`, `LinkedBackupOtherRobot`.
7. **Deviations from the brief:** the background copy of a backup edit (`ui/tasks.rs`) spawns the robot the window shows, not `cell.robot_desc` (a station linked to a backup with another robot keeps the station's robot); the Controller tab shows the backup's robot when a backup is open, else the station's; the robot's Properties card is `object_properties` in `ui/browser.rs`; `UnknownRobotModel` reads "robot model '<x>' is not one this build carries; it carries <ids> (the command robot.models lists them)" (the brief's "(Help: the robot models)" named no existing Help entry), used by the file loader and `station.new` (`archive::unknown_robot_model`); the window's Jog "Home" button (`ui.rs`, outside the package's files) still sets all axes to 0, which equals `home_deg` for every catalog robot; the backup test checks reach with `ik::solve_flange` on every named target's flange and with `preflight`, then simulates `main`, and also checks that the same program at the IRB 4600 table does not run on an IRB 1200.
8. **No new robot data.** Every robot number comes from `station_model::robots` (M2-d1, M2-d2) with its citations; the only new numbers are the IRB 1200 table layout (item 3).

### M3: kinematics and motion

#### Motion settings in the virtual controller: AccSet, `\V` `\T` `\Z`, ConfJ, and VelSet / PathAccLim / SingArea recorded (M3-c3)

Source for every quote: *Technical reference manual - RAPID Instructions, Functions and Data types*, 3HAC050917-001 rev AC, as quoted in the brief (facts 1 to 8, 14, 17 to 21). No RAPID keyword, RWS endpoint or robot datum was invented: the six instruction names, their arguments (`\FinePointRamp`, `\AccMax`, `\DecelMax`, `\Wrist`, `\LockAxis4`, `\Off`, `\On`) and `\V`, `\T`, `\Z` are the manual's.
- **A-M3-4 — ASSUMPTION: what AccSet scales** (module comment of `motion_settings.rs`). `Acc` scales all three planning accelerations (TCP, reorientation, axes): `Segment::accel_scale` for linear and circular moves, `JointMove::plan_scaled` for joint moves. "Normal values" are OpenStation's planning values (A24, A25). Below 20 it is 20 ("Input value < 20% gives 20% of maximum acceleration", p. 27). Added to the brief: a value above 100 is used as 100, with a note in the log; the manual says "100% corresponds to maximum acceleration" and does not say what a larger value does. `Ramp` (below 10 used as 10, above 100 kept as 100) and `\FinePointRamp` (must be above 0 and at most 100, else the run ends) are kept and not modelled: no jerk limit, and ABB's nominal jerk is not published.
- **A-M3-5 — ASSUMPTION: motion settings do not end a blend** (at `is_motion_setting` in `exec.rs`). The six instructions run between zoned moves without flushing the motion queue; queued moves keep the values they were queued with, the next move gets the new ones. A corner between two moves with different `AccSet` values uses the smaller acceleration (the planner's rule from M3-c1). Whether a real controller turns the point before such an instruction into a stop point is not documented.
- **A-M3-7 — ASSUMPTION: SingArea \Wrist and \LockAxis4 run as \Off** (module comment of `motion_settings.rs`). Recorded in `MotionSettings::sing`, one log note each; linear and circular moves keep the programmed orientation. The plan's decision (D24, L3). The motion queue already compares the singularity mode of a new move with the queued chain's and flushes on a change (`MotionSettings::sing_interpolation`, Off for every mode today), so a later model only has to return the real mode there.
- **A-M3-9 — ASSUMPTION: ConfJ \Off** (at `Engine::solve_keeping_the_arm` in `exec.rs`). "With ConfJ \Off, the robot cannot switch main axis configuration - it will search for a solution with the same main axis configuration as the current one, but it moves to the closest wrist configuration for axes 4 and 6" (pp. 158-159). The manual does not define "main axis configuration". Taken as the two arm bits of `cfx` as `ik::conf_data` numbers them (A17): wrist centre in front of or behind axis 1, and the elbow. Among the in-limit solutions that keep both, the one nearest the current axes is used (axes 4 and 6 also tried one whole turn either way; for axes 1, 2, 3 and 5 the solver lists a solution in each turn in the axis range, so an axis 1 that turns more than once is covered, shown by a test with a widened test model). When no solution keeps them, the nearest of all is used and the log says so once.
- **A-M3-14 — ASSUMPTION: `\Z` keeps a stop point a stop point, and the reorientation radius is raised after the substitution** (at `decode_zonedata_with_tcp_zone` in `value.rs`). (1) The manual does not say what `\Z` does with `fine`; with `finep` TRUE "the remaining components in the zone data are not used" (p. 1826), and `\Z` replaces one of those components, so the point stays a stop point; the log notes it once. (2) On a fly-by zone `\Z` replaces `pzone_tcp`, and `pzone_ori` is kept at or above the new radius; `zone_ori` stays. "If a lower value is specified, the size is automatically increased to make it the same as pzone_tcp" (p. 1826) does not say where the raise happens; read as where the data is used, after the substitution, starting from the `pzone_ori` the zone data writes. `[FALSE,25,5,5,10,35,5]` with `\Z:=10` has a reorientation radius of 10 mm (25 mm with the other reading). For the predefined zones the two readings differ only when `\Z` is larger than their `pzone_ori`, and then both give the new radius. `\Z:=0` on a fly-by zone leaves no zone: the point runs as a stop.
- **A-M3-15 — ASSUMPTION: ConfJ without an argument is \On** (in `Engine::exec_conf`). For ConfL the manual says "If the argument \On (or no argument) is used" (p. 160); the quoted pages do not say it for ConfJ. Read the same way.
- **A-M3-8 (parked), VelSet's Max default, and A-M3-10 (parked), PathAccLim details:** as written in the brief. Nothing of them is built: both instructions are recorded only (`MotionSettings::recorded`), their numbers are not range-checked, and `PathAccLim TRUE` without `\AccMax` is accepted.
- **`\T` and the run's speed override.** A time given with `\T` is divided by the run's speed override (at 50 % a `\T:=5` move takes 10 s plus its ramps). The manual's sentence on this is about `VelSet` ("The argument Override affects ... Timed movements", p. 1022), not about the operator's override; applying it to the run override is OpenStation's choice (the brief's rule).
- **What `\T` replaces.** "It is substituted for the corresponding speed data. The speed data is computed under the assumption that the speed is constant during the movement" (p. 463): for a linear or circular move the TCP speed becomes length / time and the reorientation speed the tool's turn / time (for a circular move the turn the tool really performs, `Segment::turned_angle`, as in M3-c2). A move without length keeps its TCP speed, a move without a turn its reorientation speed. A joint move is stretched to the time given when its axes could do it faster; the axis limits and `AccSet` keep the last word, so it can take longer, never shorter. `\V` replaces the TCP speed only; on a joint move it acts through the straight line between the end points, like the speed data (A20).
- **`\V` together with `\T` is an error.** The syntax is `Speed [\V] | [\T]` (p. 466).
- **A timed move beyond the run's time limit is refused before it is planned:** "virtual time limit exceeded (600 s): this move is timed to take ... s (\T)". Not in the brief; added because `\T` puts that time directly in the user's hands (without it a time of days would be sampled in full first). A move with speed data of almost zero is still planned and sampled in full before the limit is looked at (known, unchanged).
- **`PathAccLim FALSE, FALSE` gets no note** (the brief asks for one note per instruction): it is the default state, which is exactly what runs. Any form that asks for a limit gets the note; `VelSet` always does.
- **An argument a setting does not have ends the run** (`AccSet ... \Jerk:=3`, `SingArea \Elbow`, `ConfJ \On \Off`, a switch written with a value). These cannot come from code the frontend accepted for RobotWare 6, but the engine takes IR from any source.
- **The test-only dependency `virtual-controller` → `rapid-core`** (`[dev-dependencies]`) for `tests/corpus_motion_settings.rs`, which runs the corpus files `04-motion-basic`, `19-pick-place-cell` and `38-whole-cell-demo` through `execute`: accepted by the lead (L20, above).
- **Notes for later packages** (from the package): M4-c (program pointer) calls `MotionSettings::reset()` when the program pointer moves to main or to a routine (AccSet p. 28); a run start already does. M4-a2 (`rapid_sys.rs`) moves the six dispatch arms, `is_motion_setting` and the readers `exec_accset`, `exec_velset`, `exec_pathacclim`, `exec_singarea`, `exec_conf` together; `split_call_args`, `OptArg`, `OptValue`, `num_arg`, `bool_arg`, `opt_num`, `unknown_option` and `switch_only` are general readers. M3-c6: a joint move's pace is `JointPace::{Chord, Timed}`, its acceleration factor the `accel_scale` handed to `play_joint_move`, its zone after `\Z` in `zone` in `exec_motion`. M3-c7 (SC-M3-12), measured on a fine `MoveL` of 500 mm: `\T:=5` takes between 5.0 s and 5.03 s; `\V:=300` takes 500/300 + 300/15 000 s within 5 ms and holds 300 mm/s within 1 % in the middle half; `AccSet 50` doubles the ramp time within 2 %. A later follow-up can make the app's reach check read the program's `ConfL` (`MotionSettings::conf_linear`).

#### Singularity distances, per-move minima and run-log notes (M3-c4)

- **A-M3-6 — ASSUMPTION: singularity distances and report limits** (at `SingularityLimits` in `crates/kine/src/ik.rs`). Distances: wrist = |θ5| folded to [0°, 90°] from the nearer of 0° and 180°; shoulder = the wrist centre's distance from the axis-1 line (mm), the quantity the solver tests for its shoulder branch (`r_xy` in `solve_flange_seeded`); elbow = |θ3 + χ| folded to [0°, 90°] from the nearer of 0° and 180° (arm stretched or folded flat), the angle `conf_data` uses for its elbow bit. Report limits 2°, 50 mm, 2°: OpenStation's choice. ABB's own definitions of its singular areas are in the RAPID Overview manual (3HAC050947-001), which is not on file. ABB's "arm singularity" (motsetdata `sing.arm`, "(not implemented)", 3HAC050917-001 rev AC p. 1706, brief Fact 5) is not mapped to "shoulder" or to any one of these three. Source of the design: the brief, Approach 6 and A-M3-6. The distances use the model's existing link data (`offset_wrist_params`, χ = atan2(d4, a3)); no robot datum was invented.
- **Which move a sample belongs to.** The brief's sentence ("assign samples to segments with `seg_end_times`; corners belong to the segment they start in") disagrees with itself: `seg_end_times` are the corner apexes. The apex split is used, the same split the virtual controller uses for each move's time span (`ExecMark`, the log line's duration) and for `SlowSpan`, so a minimum's time always lies inside the span of the move it is reported for. A segment too short to hold one output sample is read at its start, middle and end, each posture interpolated linearly in the joints between the samples around that time (`kine::path::joints_at`); its minima stay inside its own span (fixed in checking).
- **Note wording.** The brief's wrist and shoulder texts are used. Deviations: the elbow text is "arm nearly stretched, 2.0° from straight" (comma, not nested parentheses); near 0° the wrist note gives axis 5 with its sign, no sign on a value that prints as 0.0; two variants the brief does not cover: "axis 5 1.2° from 180°" and "arm nearly folded flat, 1.2° from flat", chosen from the posture at the minimum's time. All texts are made in `singularity_text` in `exec.rs`, whose unit test checks every variant literally. Each note starts with `note: <MoveL|MoveC> <target>:` after the move's own log line; degrees with one decimal, millimetres without, time with three decimals.
- **`MoveClosest::span`** is the span of the whole move instruction, as the move's `ExecMark`. **A move without length** is a `MoveL` and is reported like any other.
- **Extra public helpers:** `SingularityKind::ALL`, `SingularityDistance::of`, `SingularityLimits::{of, is_near}`, `SegmentClosest::{FAR, of}`, `MoveClosest::of`, `ik::elbow_nearer_straight`, `path::joints_at`. M3-c8's `motion.singularities` can use `of` and `is_near` with the user's limits.
- **`IkSolutions::elbow_singular`** is set exactly where the solver gives a shoulder branch one elbow (`c0` within 1e-9 of 0 or π). Because `acos` has a floor of about 1.5e-8 rad near 1, a stretched posture built from joints can land just outside that test depending on the platform's rounding; the unit test moves the wrist centre about 3e-7 mm beyond the stretched reach, inside the solver's 1e-9 reach tolerance, so the flag fires on every platform. The flag is not used for reporting.
- **Found while testing, for M3-c8:** in the SC-M3-10 chain the third move also comes within 2° of the wrist singularity (1.7°, in the corner just after the middle move's apex); SC-M3-13 should use fine points at the ends of its far moves or compute the minima rather than assume "far".

### M4: virtual controller

#### The `controller-api` crate (M4-c1)

The crate decision is ADR-015 (below).
- **ASSUMPTION S8 (brief): RWS positions are 1-based.** RWS reports program-pointer positions as "line,column" (the `beginposition` sample "9,8" of `GET /rw/rapid/tasks/{task}/pcp`, Robot Web Services Application Manual 3HAC050973-001 rev M, https://developercenter.robotstudio.com/api/rwsApi/rapid_task_pcp_get_page.html); the page does not state the base. `controller_api::SourcePos` and `PointerPos` use 1-based lines and columns. `// ASSUMPTION:` on `SourcePos` in `crates/controller-api/src/lib.rs`. Verify against fixtures from a real controller in M6-b.
- **Facts used only as names in documentation comments** (no behaviour depends on them; sources as quoted in the brief, facts 1-3, 6-8, 10, 13, 20): the RWS start `execmode` values (`continue`, `stepin`, `stepover`, `stepout`, `stepmotion`, `stepback`, `steplast`) and `cycle` values (`once`, `forever`); the stop `stopmode` values (`stop` default, `qstop`, `instr`, `cycle`); `ctrlexecstate` `running | stopped`; `resetpp`, `set-pp-routine`, `set-pp-cursor`; the speed-ratio call's "Only supported in auto mode"; the step descriptions of the IRC5 operating manual 3HAC050941-001 rev G §3.5.5; OpMode's `OP_AUTO`, `OP_MAN_PROG`, `OP_MAN_TEST` (TRM 3HAC050917-001 rev AC p. 1389). `StepMode::Last` is documented only as "RWS `steplast`", since no source gives its meaning. `StopMode::Instruction` ("stop when the current instruction has finished") and `StopMode::Cycle` ("stop when main has ended") are documented as OpenStation's reading, not as sourced controller facts.
- **Contracts pinned in the documentation so the two implementations agree** (fixed in checking): `watch`: an unknown or unreadable symbol is always an `Err` value in its `WatchValue`, also when it is the only symbol asked; the call fails only when the controller cannot be asked at all (`NotLoaded`, `Unsupported`, `Connection`, `Auth`, `Timeout`, `Protocol`), never with `NotFound` for a symbol. `StopCause`: `User` follows `stop(Stop | Quick | Instruction)` (and a stop made at a real controller itself), `Cycle` follows `stop(Cycle)`, `Instruction` comes only from an instruction in the program (for example RAPID `Stop` or `Break`), `StepDone` after a `StartMode::Step`, `ProgramEnd` at the end of main in `RunMode::Once`.
- **Small choices inside the brief's design:** `SymbolRef::named(name)`, `ControllerError::new` / `with_controller_text`; blank controller text adds nothing to `Display`, and the text is trimmed; derives `Debug`, `Clone`, `PartialEq` on every type, `Eq` / `Hash` where no `f64` is involved, `Copy` on the unit enums, `Default` only on `ModuleSource`, `ProgramSource`, `LoadReport` and `Capabilities` (no invented default controller state); the trait has no `Send` supertrait (holders write `Box<dyn RobotController + Send>`); every vocabulary type is `Send + Sync` (checked in the test).

### M5: visual programming

#### Palette metadata on the one signature table (M5-b1)

1. **Palette metadata on the one signature table (D31, L4).** `crates/rapid-core/src/target/palette.rs` declares no signature, parameter or access type: forms read M1-a4's `BuiltinSignature` / `SignatureParam` / `SigMode` (`FormSig::Builtin`) or a user `PROC`'s `RoutineDecl` (`FormSig::Proc`), parameter by parameter through accessor methods (`len`, `param_name`, `is_optional`, `group`, `mode`, `ty`, `dims`, `field`). A procedure's access maps to `SigMode` as the brief says (none to `In`, `VAR`, `PERS`, `INOUT`, a `switch` parameter to `Switch`). No `OVERRIDES` entry was needed and `rw6_signatures.rs` is unchanged.
2. **Generator review.** The public manual 3HAC050917-001 rev AC was fetched from ABB's library into a folder outside the repository (16,120,263 bytes, SHA-256 `0B027A9D7C569407EDD3C74D0789E0FC97B688672B9E80B261878D775EDA06B1`, the value `tools/README.md` gives). `extract_pdf_text.py` printed `pages: 1848`; `gen_rw6_signatures.py <text> <out.rs> --tsv <review.tsv>` printed `blocks: 588 rows: 500 skipped: 88 (data-type blocks left out: 8; Syntax headings outside a catalog section: 3)` and wrote a file byte-identical to the committed `src/target/rw6_signatures.rs`. Every palette instruction's Syntax block, page and parse in the dump, compared with the brief's Facts 1-17 and 21 (all agree):

   | Instruction | Page | Parse in the dump | Fact |
   |---|---|---|---|
   | MoveJ | 442 | `\Conc; ToPoint; \ID; Speed; \V \| \T; Zone; \Z; \Inpos; Tool (PERS); \WObj (PERS); \TLoad (PERS)` | 1 |
   | MoveL | 466 | MoveJ's plus `\Corr` after `\WObj` and `\FollowConveyor` after `\TLoad` | 2 |
   | MoveC | 412 | `\Conc; CirPoint; ToPoint; \ID; …` MoveL tail without `\FollowConveyor` | 3 |
   | MoveAbsJ | 404 | `\Conc; ToJointPos (jointtarget); \ID; \NoEoffs; …` (repair: `\Z` type printed after its `]`) | 4 |
   | Set / Reset / InvertDO | 694 / 613 / 287 | `Signal: VAR signaldo` | 5 |
   | SetDO | 709 | `\SDelay (num) \| \Sync; Signal: VAR signaldo; Value: dionum` | 6 |
   | PulseDO | 579 | `\High; \PLength (num); Signal: VAR signaldo` | 7 |
   | WaitDI | 1040 | `Signal: VAR signaldi; Value: dionum; \MaxTime; \TimeFlag (VAR bool); \Visualize; \Header; \Message \| \MsgArray (string{*}); \Wrap; \Icon; \Image; \VisualizeTime; \UIActiveSignal; \ErrorNumber (INOUT errnum); \TimeOutSignal; \TimeOutGOSignal (VAR signalgo); \TimeOutGOValue (dnum)` (repair: a stray `]`; `'='` read as `':='`) | 8 |
   | WaitDO | 1046 | WaitDI's with `Signal: VAR signaldo` | 9 |
   | WaitTime | 1081 | `\InPos; Time: num` | 10 |
   | WaitUntil | 1089 | `\InPos; Cond: bool; \MaxTime; \TimeFlag; \PollRate; …` WaitDI's tail (repair: a stray `]`) | 10 |
   | ISignalDI / ISignalDO | 324 / 327 | `\Single \| \SingleSafe; Signal: VAR signaldi/signaldo; TriggValue: dionum; Interrupt: VAR intnum` | 11-12 |
   | ITimer | 337 | `\Single \| \SingleSafe; Time: num; Interrupt: VAR intnum` | 12 |
   | TPWrite | 885 | `TPText (= String in the Arguments list); \Num \| \Bool \| \Pos \| \Orient \| \Dnum` | 17 |
   | ErrWrite | 209 | `\W \| \I; Header; Reason; \RL2; \RL3; \RL4` | 17 |
   | ConfJ / ConfL | 159 / 162 | `\On \| \Off` | 17 |
   | SingArea | 735 | `\Wrist \| \LockAxis4 \| \Off` | 17 |
   | AccSet | 28 | `Acc; Ramp; \FinePointRamp` | 17 |
   | VelSet | 1023 | `Override; Max` | 17 |
   | Stop | 821 | `\NoRegain \| \AllMoveTasks` | 17 |
   | StopMove | 826 | `\Quick; \AllMotionTasks` (two positions) | 17 |
   | StartMove | 797 | `\AllMotionTasks` | 17 |
   | Incr | 264 | `Name: INOUT num \| Dname: INOUT dnum` | 17 |
   | IDelete | 255 | `Interrupt: VAR intnum` | 21 |
   | IDisable | 256 | no parameters | 21 |

   Statement keywords in the same dump: CONNECT p. 164 (skipped: `trailing`, a grammar rule, not a parameter list), RETRY p. 624 (row, no parameters), RAISE p. 582 (skipped: `shape`, `[<error number>]`), RETURN p. 626 (skipped: `shape`, `[<expression>]`), TRYNEXT p. 987 and EXIT p. 211 (rows, no parameters). They are palette rows of their own (`STATEMENT_ROWS`), not forms.
3. **Statement row pages are Syntax-block pages** (deviation from the brief's list, which gives RAISE 580 and asks for RETURN from `rw6_catalog.rs`, section start 625). One rule, the one `BuiltinSignature::page` follows: the page the keyword's Syntax block starts on, read in the dump and checked in the PDF text: CONNECT 164 (section starts 163), RETRY 624, RAISE 582 (section starts 580), RETURN 626 (section starts 625), TRYNEXT 987, EXIT 211. `every_palette_item_names_its_page` asserts each lies within four pages of its catalog section start. Confirmed by the lead (L19, above).
4. **Groups are OpenStation's choice**, not a manual fact: Motion (MoveJ, MoveL, MoveC, MoveAbsJ, StopMove, StartMove), Io (Set, Reset, InvertDO, SetDO, PulseDO), Wait (WaitDI, WaitDO, WaitTime, WaitUntil), Interrupt (CONNECT, ISignalDI, ISignalDO, ITimer, IDelete, IDisable), Flow (Stop, Incr, RETURN, EXIT), Error (RETRY, RAISE, TRYNEXT), Settings (ConfJ, ConfL, SingArea, AccSet, VelSet), Message (TPWrite, ErrWrite). `Group::key()` gives stable keys (`motion`, `io`, …) for M5-b2a's `instr.list group=`.
5. **When a call is form-editable** (`read_call`, an OpenStation rule so that a form never changes text the user did not touch): it refuses named required arguments and conditional arguments (the brief), and also optional arguments the signature lacks, optional argument names spelt otherwise than the signature spells them (`\v:=` for `\V`), a switch given a value, a valued parameter written as a bare `\Name`, two alternatives of one position, arguments out of the parameter order, and a wrong count of required arguments. `read_stmt` also refuses a callee spelt otherwise than the manual (`movel`). A required position with alternatives (Incr `Name | Dname`) cannot be told apart without types: its value goes to the first alternative, and the text written back is the same. `read_call` takes no target: a builtin is read against its whole row; `offered_indices(sig, target)` and `given_not_offered(sig, values, target)` let M5-b2b keep a statement that holds an argument the release lacks (6.10.01, `WaitDI di1, 1 \TimeOutSignal:=doX;`) as a text row (added in checking).
6. **Field kinds** follow the brief's table, with two variants added to `FieldKind`: `Switch` (the table's "check box, no field") and `Array { ty, dims }` (for `\MsgArray`). A value type passed by reference (`VAR bool` `\TimeFlag`, `INOUT num` of Incr, `PERS loaddata`) becomes `DeclaredOfType`, never an expression field.
7. **Assumptions used, none new:** the `'='` the manual prints for `\TimeOutSignal`, `\TimeOutGOSignal`, `\TimeOutGOValue` (WaitDI p. 1041, WaitDO pp. 1046-1047, WaitUntil p. 1089) is read as `':='` (the brief's Assumptions; the generator reads it so); `// ASSUMPTION:` at `palette::note`, and those arguments carry the note "manual prints '='". `Target::optional_argument` returning `None` keeps the argument (A13). The rev AC rows hold for RobotWare 6 up to 6.16.04 (M1-a4's A-sig).
8. **Escapes in written strings** (`rapid_string`): a quote doubled, a backslash doubled, a control character as `\xx` (VERIFIED: kernel §2.7 p. 27, the rule the lexer applies).
9. **Facts fixed for the palette window (M5-b2a / M5-b2b).** A form is offered only for a RobotWare 6 release up to 6.16.04; for "any RobotWare", RobotWare 7/8 and RobotWare 6 after 6.16.04 the instruction is a text row, checked like typed code. Optional arguments a release lacks are not offered; for 6.10.01 these are the WaitDI / WaitDO / WaitUntil time-out arguments, WaitUntil `\ErrorNumber` and MoveL `\FollowConveyor`. Help text: VelSet and SingArea `\Wrist` read "accepted and noted in the run log; the simulation runs at the default values" (lead note L3); the three Wait* time-out arguments read "manual prints '='" (item 7).
- **Deviations from the brief:** items beyond its listing (`Group::{ALL, key, from_key}`, `PaletteItem::page`, `offered_params` with `offered_indices` and `given_not_offered`, `Note` / `note`, `rapid_string`, `read_stmt`, `missing`, `Statement` / `write_statement` / `read_statement`); `FormSig` has accessor methods instead of returning a parameter list; `move_params_agree_with_lowering` is in `src/lower.rs`'s test module, because the lists it compares are private there (the lists are untouched).
- **Public API (rapid-core).** Added: the module `rapid_core::target::palette` with `Group`, `PaletteItem`, `palette`, `offered_params`, `offered_indices`, `given_not_offered`, `Note`, `note`, `SignalKind`, `FieldKind`, `field_kind`, `rapid_string`, `FormSig`, `FormValue`, `read_call`, `read_stmt`, `write_call`, `missing`, `StatementRow`, `STATEMENT_ROWS`, `Statement`, `write_statement`, `read_statement`. Nothing removed, no existing item changed.

### M8: the assistant

#### Refused turns and server-side fallback turns (M8-2a0)

For the entry "M8 stage 2: the assistant and its providers".
1. **A refused turn neither runs nor stays (every provider).** In `Session::done`, a turn with `Stop::Refusal` goes to `Session::refused`: its usage is recorded (ledger and chat cost), a `Shown::Notice` says "declined: <category or 'no category'>: <the first 300 characters of the partial text>" and what to do next, and that is all. `chat.take_turn` is not called and no tool call from the turn is handed out. Source: Anthropic's refusals reference (https://platform.claude.com/docs/en/build-with-claude/refusals-and-fallback/reference/responses, brief fact 27): "Don't run a tool call from a refused response. A refusal can come after a complete `tool_use` block, and it then replaces `stop_reason: "tool_use"`." and "Sending the same request to the same model usually returns another refusal. So does adding turns to a conversation that still holds the declined turn." Billing: "A refusal partway through is billed" (refusals page, Considerations). Applying the same rule to the other providers' refusals is OpenStation's choice, not a documented rule of those providers. So that a filtered turn holding a call is reported as a refusal, the three other decoders put the refusal before the calls: OpenAI Chat `finish_reason: "content_filter"`, Gemini `finishReason` `SAFETY` / `RECITATION` / `PROHIBITED_CONTENT` / `BLOCKLIST` / `SPII`, and an OpenAI Responses `refusal` content part (streamed as `response.refusal.delta` or only in the final output) give `Stop::Refusal` whatever calls the turn holds. Whether those providers ever send a call with such an ending is not documented; OpenStation takes the safe side (tests `a_filtered_turn_with_a_call_is_a_refusal`, `a_blocked_turn_with_a_call_is_a_refusal`, `a_refused_turn_with_a_call_is_a_refusal`).
2. **The declined request goes back to the user.** `send` records where the history stood (length, and the parts of the last message) before the words go in. When the request's first answer is declined, the words are taken out of the history again, the user's transcript line is added to `chat.excluded` and the words are put in `Session::declined`; the panel moves them into the input box, before anything typed since. Source: the refusals reference's first option, "Remove the turn that was declined, rephrase it, or clear the history." (fact 27). In the middle of a tool loop nothing is taken out: removing results would orphan their calls. When the context is full as the user sends, the automatic summary leaves the waiting request out and the request's parts follow the summary word for word; `asked` points at their new place, so a declined first answer takes them back out as without a summary (OpenStation's choice; test `a_request_declined_right_after_a_summary_comes_back`).
3. **A declined summary is no summary.** A summary request answered with `Stop::Refusal` leaves the history as it was, says so in a notice and, when a turn was waiting on it, the turn starts all the same. No automatic summary is asked for again in this chat until the user sends a message or asks for Compact (`Session::summary_declined`): "Sending the same request to the same model usually returns another refusal" (fact 27), and each try is billed. OpenStation's choice (test `a_declined_summary_is_not_asked_for_again_every_round`).
4. **`Stop::Refusal { category: Option<String>, recommended: Option<String> }`** replaces `Stop::Refusal(String)`. A `null` category is `None` ("`category` and `explanation` are both `null` when the refusal maps to no named category", fact 27). `recommended` is Anthropic's `stop_details.recommended_model`, read from the `delta` of `message_delta` ("In a stream, `stop_reason` and `stop_details` arrive in the `delta` of the `message_delta` event", fact 27). The other decoders give `recommended: None`; OpenAI Responses gives `category: None`.
5. **The decode-time filter for server-side fallback turns** (`anthropic::after_handover`, in `Stream::finish`). Before the last `fallback` block, `tool_use`, `thinking`, `redacted_thinking` and `connector_text` blocks are dropped, and a `server_tool_use` block is dropped unless its result block is in the turn; `text` blocks, the `fallback` blocks and everything after the last one stay. The parts (run and shown) and the native form (replayed) both come from what stays. Source: the server-side fallback responses page (https://platform.claude.com/docs/en/build-with-claude/refusals-and-fallback/server-side-fallback/responses, facts 4 and 26), table "Send the turn back": `tool_use` before the last `fallback` block "Leave it out and send no `tool_result` for it"; `thinking`, `redacted_thinking`, or `connector_text` before it "Leave it out".
6. **The answering model** is tracked as the streaming example does: "Start with the model in `message_start` and update it at each `fallback` block." (fact 25), from the block's `to.model`. A `tool_use` block still emits `Event::ToolCall` at its start; that event only feeds the live "calling" list, which the finished turn replaces, so a call dropped later is never run.
7. **Replay to any Claude model.** An assistant turn kept in Anthropic's form is sent back from `native.value` whatever model wrote it and whatever model is asked now. Source: "Keep passing thinking blocks back unchanged when you switch models - the API drops what the target can't read, unbilled, so there are no input tokens to save by stripping; removing blocks yourself can trigger ordering/signature 400s" (claude-api skill bundled with Claude Code 2.1.347, `shared/model-migration.md` line 1634, fact 5). OpenAI Responses and Gemini keep same-model native replay (brief A7).
8. **The beta follows the history.** `anthropic-beta: server-side-fallback-2026-07-01` goes with every request to `api.anthropic.com` whose history holds a `fallback` block, also to a model that does not take `fallbacks` (the field is then not sent). Source: "A `fallback` block is accepted only with a `server-side-fallback` beta, even on a request that doesn't set `fallbacks`." (fact 4).
9. **The models that take `fallbacks: "default"`** are the exact list of ten of the server-side fallback page (https://platform.claude.com/docs/en/build-with-claude/refusals-and-fallback/server-side-fallback, read 2026-12-23, fact 2): `claude-fable-5-2`, `claude-mythos-5-2`, `claude-fable-5-1`, `claude-mythos-5-1`, `claude-fable-5`, `claude-opus-5-6`, `claude-opus-5-5`, `claude-opus-5`, `claude-sonnet-5-6`, `claude-sonnet-5-5`. Matched exactly, never by prefix, because Claude Haiku 5.5 has none ("On Claude Haiku 5.5, only client-side fallback and your own retry work", refusals-and-fallback page footnote 1). Read the page again when a model ships.
- **A12 — ASSUMPTION** (marker on `request` in `providers/anthropic.rs`): only Anthropic's own API (`base_url` contains `api.anthropic.com`) is known to take the server-side fallback beta. Another server speaking this wire format gets neither `fallbacks` nor the beta nor `fallback` blocks. Not documented either way.
- **A14 — ASSUMPTION** (marker on `message`): when the request cannot carry the beta, stored `fallback` blocks are left out of the replayed turn. Whether the API accepts the turn without the block is not documented. Because of the decode-time filter no thinking from before the block is kept, so the rule that "a request that sends thinking from both sides is rejected if the block is missing or moved" (fact 26) cannot apply. Unit and E2E tests only; [UNVERIFIED] live.
- Left for later, as the brief assigns: `usage.iterations` (per-attempt usage) is M8-2a2; the client-side fallback chain and the hand-over after a refusal are M8-2a4a / M8-2a4b.

#### Parallel-call fixtures for all four wire formats; the Chat Completions decoder (M8-2a1)

1. **Parallel tool calls are tested from fixtures built from the documented shapes.** `crates/ai-core/tests/fixtures/*.sse` hold one stream each with two calls in one turn; each file's header comment names its source page and says it is constructed, not captured. Sources (brief facts 12 to 14): OpenAI's function-calling guide (https://developers.openai.com/api/docs/guides/function-calling.md: `response.output_item.added`, `response.function_call_arguments.delta` with `item_id`, `response.function_call_arguments.done`, `response.output_item.done` keyed by `output_index`; "If you continue the conversation, return a result for each call."), OpenAI's Chat Completions streaming reference (https://developers.openai.com/api/reference/resources/chat/subresources/completions/streaming-events.md: `choices[].delta.tool_calls[]` with `index`, `id`, `function.name`, `function.arguments`; usage only in the last chunk with `include_usage`), Ollama's tool-calling page (https://docs.ollama.com/capabilities/tool-calling: `{"type": "function", "function": {"index": 0, "name": ..., "arguments": {...}}}`), Gemini's thought signatures page (https://aistudio.google.com/docs/thought-signatures?generate-content=true: "the first function call part returned by the model response will have a thought signature."; "Subsequent `functionCall` parts in the same response will **not** contain a signature."; "the user response expected is "FC1+ signature, FC2, FR1, FR2""). None of these pages shows a stream with two calls (brief A3), so the fixtures put two `output_index` / `index` values into the documented per-event shapes.
2. **Chat Completions: which call a piece belongs to** (`openai_chat::Stream::call_for`, the brief's G4 fix). The place of a `delta.tool_calls[]` piece is its `index` (OpenAI), else `function.index` (Ollama's call shape, fact 13), else its position in the chunk's array. A piece with an `id` joins the call at that place with the same id, even when another call opened there since; else it joins the last call at the place when that call has no id yet; else it starts a new call there. A piece without an `id` joins the last call at its place. Calls at one place keep their arrival order. The name is set when the call has none and is otherwise appended only when the piece differs from the name so far.
- **A5 — ASSUMPTION (brief)** (marker on `Stream::call_for`): servers that leave out `index` send one whole call per chunk, each with its own `id` (a server that repeats the id in every piece may also interleave calls; those pieces still join their call by id). Whether Ollama's or LM Studio's OpenAI-compatible endpoints ever leave out `index` is not documented on the pages read; the guard is defensive.
- **G4 — ASSUMPTION, repeated names** (marker in `Stream::on_event`): a name piece equal to the whole name so far is a server repeating the full name, not a name made of the same word twice (a name streamed as `ab` + `ab` would be kept as `ab`). OpenAI's reference shows no repeated names; OpenStation's choice from the brief.
- Also [UNVERIFIED] (brief A3, A4): no captured multi-call stream from any provider; whether Gemini sends two parallel `functionCall` parts in one SSE chunk or in two (both are tested and give the same turn).

#### OAuth core: random, PKCE, base64url, form and query, token parsing, claim checks (M8-3a1)

For the entry "M8 stage 3: sign-in flows". Sources read on 2026-12-23 beyond the brief's facts: RFC 6749 §3.3, §5.1, §5.2, §7.1; RFC 7519 §2, §3, §4.1.3, §4.1.4; RFC 7515 §2, §7.1; RFC 7636 §4.1, §4.2, Appendix B; RFC 4648 §3.3, §5, §10; OpenID Connect Core §2 and §3.1.3.7; the URL Standard (https://url.spec.whatwg.org/, "percent-decode", "application/x-www-form-urlencoded parsing", the `URLSearchParams` constructor).
1. **One more `windows-sys` feature in `ai-core`: `Win32_Security_Cryptography`.** The crate `ai-core` already uses (ADR-012, ADR-013), version unchanged, linked through `windows-link` (raw-dylib): no new crate, no C compiler, no import library. Used for one function, `BCryptGenRandom`. Source: the brief's fact 20 (Microsoft's page: with `BCRYPT_USE_SYSTEM_PREFERRED_RNG` "The *hAlgorithm* parameter must be **NULL**"; success is `STATUS_SUCCESS`).
2. **`ai_core::oauth::random` is the project's source of unguessable bytes.** `fill(&mut [u8]) -> Result<(), String>` and `token(n_bytes) -> Result<String, String>` (base64url text). Windows: `BCryptGenRandom` with the system-preferred generator, in calls of at most 2^30 bytes. Other systems: exactly the asked bytes from `/dev/urandom`. A failure is an error; there is no fallback to anything weaker (`mcp`'s `random_hex` is not used). Other crates that need a secret random value may call it. One `unsafe` call in `ai-core`, with a `// SAFETY:` note and a test that runs it.
3. **`b64url_encode` / `b64url_decode` live in the crate-private `crypto.rs`** (D11). The two alphabets share one encoder and one decoder; `b64_encode` and `b64_decode` behave as before. Encoding never writes `=` (RFC 4648 §5: "if the data length is known implicitly, this can be avoided by skipping the padding"; RFC 7636 Appendix A; RFC 7515 §2: "with all trailing '=' characters omitted"). Decoding follows `b64_decode`'s rules with the other alphabet: padding normally absent, and when present it must be right; `+` and `/` are refused (OpenStation's choice where the RFC leaves room). The `dead_code` expectation on `mod crypto;` stays.
4. **The OAuth data and its error are in `ai_core::oauth` (`oauth/mod.rs`).** `OAuth { profile, client_id, scopes, resource, endpoints, redirect, place, device }`, `Profile { Oidc, Entra { tenant }, ChatGpt, OpenRouterKey }`, `Endpoints { Discover { issuer }, Fixed { authorize, token, device, revoke, issuer, jwks, iss_param } }`, `Redirect { host, path, preferred_port }`, `LoopHost { Ip4, Localhost }`, all `Debug, Clone, PartialEq, Eq`. Data only: the profiles' endpoints, scopes and presets are M8-3a5, the JSON form is M8-3a4.
5. **`oauth::OAuthError` and its texts** (the sixteen variants of the brief; M8-3a2 added a seventeenth). Rules, all OpenStation's own: `Display` is one English sentence that needs no provider (a test checks every variant has its own sentence; a new variant does not compile in the test until it is listed). A server's words enter a sentence as one sentence: the first line that is not empty, control characters as spaces, up to its first sentence end, at most 200 characters, no full stop of its own; words left out are marked ` [...]` (so Entra's `AADSTS90014: The required field 'code' is missing. Trace ID: ...` shows as `AADSTS90014: The required field 'code' is missing [...]`); an error value never carries a whole answer. `Browser(url)`: `Display` leaves the address out; `what_to_do` ends with the whole address and no full stop after it; `Debug` prints it with its secret parameters hidden (the address of a second ChatGPT sign-in holds `id_token_hint`, which OpenAI asks to keep out of logs, brief fact 18). `NotSignedIn(text)` shows the caller's sentence with a capital and a full stop. `what_to_do(provider, &OAuth)` adds what the provider's settings know: for Entra `InvalidClient` the brief's sentence with the client id and tenant (brief fact 14); for a generic OIDC server the client id and the redirect address it has to allow (public client, loopback address on any port: facts 4 and 5); for `Discovery` the issuer address; for errors that end with "sign in again", the provider id and `ai.provider.signin id=<provider>` (the command name the brief defines, owned by its brief under D28). `impl From<HttpError> for OAuthError`: `Cancelled` stays `Cancelled`, everything else is `Network`.
6. **`ai_core::http` additions:** `HttpRequest::post_form(url, &[(&str, &str)])` (body from `form_urlencode`, `Content-Type: application/x-www-form-urlencoded`), `pct_decode`, `parse_query`, `fetch(&dyn Transport, &HttpRequest, &AtomicBool) -> Result<(HttpHead, Vec<u8>), HttpError>`, `FETCH_LIMIT` (1 MiB). `fetch` collects a whole short answer and does not look at the status; a body over 1 MiB gives `HttpError::Io("the answer from <host> is longer than 1 MiB and was not read")` (the host only, never the address).
   - **ASSUMPTION** (on `http::pct_decode`): the brief names `pct_decode` and `parse_query` and quotes no decoding rule. They follow the URL Standard, the reading side of `form_urlencode`: percent-decode (a `%` not followed by two hex digits stays as it is), and form parsing ("Let sequences be the result of splitting input on 0x26 (&)"; "If bytes is the empty byte sequence, then continue"; the name ends at the first `=`; "Replace any 0x2B (+) in name and value with 0x20 (SP)"; "UTF-8 decode without BOM on the percent-decoding"). One leading `?` is dropped, as the `URLSearchParams` constructor does ("If init is a string and starts with U+003F (?), then remove the first code point from init"). Bytes that are not UTF-8 become U+FFFD; neither function can fail.
7. **What `HttpRequest::redacted()` hides now.** Headers as before. In the address (query and fragment), the value of every parameter whose name is `code` or `code_verifier`, ends in `_code` or `_hint`, or contains `key`, `token`, `secret` or `password` (compared after percent-decoding, without case): `code`, `refresh_token`, `id_token_hint`, `login_hint`, `device_code`, `user_code`, `access_token`, `client_secret`. `code_challenge`, `state`, `client_id` and `scope` stay readable. The old rule (nothing kept after `key=`) still applies to a `key=` outside the query. Beyond the brief: the same rule applies to a form body (a token request's body holds the code, the verifier and the refresh token). A JSON body is still not touched, so "never log a body" stands until M8-3c3's Redactor.
8. **`oauth::request` is the one constructor of sign-in requests.** `request(method, url)` (marked `// netguard: SignIn` for M8-3c1) and three helpers that all ask for JSON: `get(url)`, `form(url, pairs)`, `json(url, &Value)`, taking the body from `HttpRequest::post_form` / `post_json`. The test `oauth_builds_requests_only_through_request_rs` reads every `src/oauth/*.rs` but `request.rs` and fails on `HttpRequest {`, `post_json(` and `post_form(`.
9. **Reading a token endpoint's answer (`oauth/token.rs`).** `parse_token_response(status, body, now)`: the tokens when the status is 2xx, the body is a JSON object with no `error` member (a `null` one counts as none) and it has an `access_token`; unknown members are ignored (RFC 6749 §5.1: "The client MUST ignore unrecognized value names in the response"). `token_error(status, body)`: `invalid_grant` → `InvalidGrant`, `invalid_client` and `unauthorized_client` → `InvalidClient`, every other code stays in `Server { status, error, description }`. A body that is not JSON gives `Server` with no text: the body is never kept or shown. `token_request(t, endpoint, form, now, cancel)` posts through `oauth::request::form` and `http::fetch`. OpenStation's choices: `expires_in` from a JSON number (a fraction cut) or the same number as text, anything else is no lifetime; `scope` split at white space (RFC 6749 §3.3: "a list of space-delimited, case-sensitive strings"), an empty `scope` a grant of nothing, an absent one `None`; an empty `refresh_token` or `id_token` is `None`; `expires_at` cannot overflow; `TokenSet`'s and `Pkce`'s `Debug` texts do not print the tokens or the verifier.
   - **ASSUMPTION** (on `earliest_refresh_at` in `oauth/token.rs`): read as unix seconds when it is a JSON number and ignored in any other form, as the brief's assumptions list says (OpenAI's guide lists the member without its meaning or form).
10. **Identity-token claims (`oauth/jwt.rs`).** `claims(id_token)` reads the middle of the three parts (RFC 7515 §7.1). `check_claims(id_token, expected_issuer, client_id, nonce, now)` applies OpenID Connect Core §3.1.3.7 steps 2, 3, 9 and 11 (quoted at the top of the file): `iss` equal to the expected issuer, exactly, `None` skipping the check (Entra `organizations` / `common`, brief fact 15); `aud` is the client id or a list that holds it (RFC 7519 §4.1.3), an empty client id never an audience; `exp` is a number and `exp + 60 > now` (60 s is `jwt::CLOCK_LEEWAY_S`, OpenStation's choice; RFC 7519 §4.1.4 allows "some small leeway, usually no more than a few minutes"); when a nonce was sent the `nonce` claim must be there and equal. The signature is not checked (D22; step 6 quoted in the file). Every refusal is `OAuthError::IdToken` naming the claim; the token is never printed. Other audiences in a list are accepted for now; the lead decided they are to be refused (L18, above), built by M8-3a5.
- **Deviations from the brief:** `random::token` and `Pkce::new` return `Result<_, String>` (`fill` can fail); `token_request` takes `now` (`TokenSet.saved_at` needs it); `token_error` is public (the device flow and refresh need it); extra items `http::FETCH_LIMIT`, `oauth::random::STATE_BYTES` (16), `Pkce::METHOD` (`"S256"`), `jwt::CLOCK_LEEWAY_S`, `LoopHost::name()`, `oauth::request::{get, form, json}`, `impl std::error::Error for OAuthError`; `redacted()` also covers form bodies.
- **Points the package left to the lead, now settled:** no `OAuthError` variant fitted a failed random draw (settled by M8-3a2: `OAuthError::Local`); `token_type` was kept as written and not checked (settled by M8-3a2: only bearer is used); other audiences (settled by the lead, L18).

#### Browser sign-in: loopback listener, browser opener, discovery, mock authorization server (M8-3a2)

For the entry "M8 stage 3: sign-in flows". Sources read beyond the brief's facts: RFC 8414 §2, §3.1, §3.2 and §3.3 (fetched from rfc-editor.org on 2026-12-23: "any terminating "/" MUST be removed before inserting "/.well-known/" and the well-known URI suffix between the host component and the path component"; "A successful response MUST use the 200 OK HTTP status code"; "The "issuer" value returned MUST be identical to the authorization server's issuer identifier value into which the well-known URI string was inserted"; authorization_endpoint "is REQUIRED unless no grant types are supported that use the authorization endpoint", token_endpoint "is REQUIRED unless only the implicit grant type is supported"); RFC 9112 §2.1 and §6.3 (message head and Content-Length); RFC 8707 §2 (fetched on 2026-12-23: the error code `invalid_target`, "The requested resource is invalid, missing, unknown, or malformed.").
1. **Three more `windows-sys` features in `ai-core`: `Win32_System_Com`, `Win32_UI_Shell`, `Win32_UI_WindowsAndMessaging`.** Same crate and version (ADR-012, ADR-013), raw-dylib, no new crate, no C compiler. Used for `CoInitializeEx` / `CoUninitialize`, `ShellExecuteW` and `SW_SHOWNORMAL` (brief fact 20 and its "Crate placement").
2. **The loopback listener (`oauth/loopback.rs`).** `Loopback::bind(host, preferred_port, path)` listens on `127.0.0.1:<preferred>` and falls back to any free port when it is taken (RFC 8252 §7.3: any port must be allowed); `LoopHost::Localhost` also listens on `[::1]` on the same port when that works. Both binds go through one private `listen(addr)`, marked `// netguard: SignIn`. `redirect_uri()` gives `http://127.0.0.1:<port><path>` or `http://localhost:<port><path>`; an empty path means `/`. `wait` / `wait_with`: every listener and accepted connection is non-blocking and the loop polls every 50 ms, so Stop and the deadline are seen within about 50 ms (OpenStation's design: 5 s and 16 KiB for a connection's request head, at most 16 kept at once); another path or method gets 404 / 405 with the not-ours page and the wait goes on (favicon); another or no `state` gets 400 and the wait goes on, and at the deadline the error is `StateMismatch` when such an answer came, `TimedOut` when none did; RFC 9207: an `iss` that differs from the expected issuer fails with `IssuerMismatch`, a missing `iss` fails only when the server says it sends one, and with no known issuer `iss` is not looked at; an error with the right state: `access_denied` / `authorization_declined` give `Denied`, others `Server { status: 0 }` "as the sign-in page reported it" (RFC 9207 §2.4: the client "MUST NOT assume that the error originates from the intended authorization server"); every page is `text/html; charset=utf-8`, `Cache-Control: no-store`, `Connection: close`, with `Content-Length` and the caller's text HTML-escaped; the texts come from the caller (`Pages { ok, failed, not_ours }`).
3. **Opening the browser (`oauth/browser.rs`).** `trait Opener` and `SystemBrowser`. `check_url` lets through only `https://` with a host, or `http://` to `127.0.0.1`, `localhost` or `[::1]` (optionally with a port), and refuses user information (`@`, so `http://127.0.0.1@elsewhere/` cannot pass as local), spaces, control and non-ASCII characters and characters RFC 3986 never allows. Windows: a short thread (a thread the system refuses is an `Err`, never a panic) runs `CoInitializeEx(null, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE)`, `ShellExecuteW(null, "open", url, null, null, SW_SHOWNORMAL)` (success when the result is greater than 32) and `CoUninitialize` only when `CoInitializeEx` succeeded (fact 20). macOS `open`, Linux `xdg-open`, through `std::process::Command` with the address as one argument; the child is waited for on its own thread. Marked `// netguard: SignIn` (Reach::Spawn).
   - **ASSUMPTION** (on `open_os`): ShellExecuteW with "open" opens an `https://` address in the default browser; Microsoft's page speaks of a "file or object". Checked by hand only, as the brief says.
4. **Discovery (`oauth/discovery.rs`).** `discover(t, issuer, cancel)`: the OpenID Connect address (fact 9; one terminating `/` removed), and on 404 the RFC 8414 address (RFC 8414 §3.1). Anything but 200 is a `Discovery` error naming the host. `from_json` requires the issuer to be identical (fact 9, RFC 8414 §3.3) and the authorization and token endpoints (RFC 8414 §2); reads `device_authorization_endpoint`, `revocation_endpoint`, `jwks_uri`, `code_challenge_methods_supported` (kept as `None` when absent) and `authorization_response_iss_parameter_supported` (default false, fact 23). `Metadata::check_s256` refuses only a list that lacks S256 (facts 10, 15). **OpenStation's rule, not from a specification:** a code or token never goes over plain HTTP to another computer, and the addresses it goes to are never read over plain HTTP from another computer: `discovery::may_carry_secrets(url)` (`https://`, or `http://` to `localhost` or a loopback IP address written as one) is required of the issuer, of every endpoint the settings name, and of `Endpoints::Fixed` authorization and token endpoints. The host check is stricter than the shared `Url::is_local`, which takes any host starting with `127.` (so `127.evil.example`); `Url::is_local` itself is unchanged.
5. **The browser flow (`oauth/flow.rs`).** `sign_in_browser(&Ctx, &OAuth, &BrowserOpts, on)`, the brief's steps 1-5: endpoints, listener before the browser, fresh PKCE, `state` and `nonce` (16 random bytes each; the nonce only when `openid` is asked), the authorize address (`response_type`, `client_id`, `redirect_uri`, `scope` space-joined and left out when empty, `state`, `code_challenge`, `code_challenge_method=S256`, `nonce`, `resource`), the opener (on failure the `BrowserOpened` step carries the address and the reason and the flow keeps waiting), the wait, then the exchange (`grant_type=authorization_code`, `code`, the byte-identical `redirect_uri`, `client_id`, `code_verifier`, `resource`; never a client secret). After the exchange: **token type**: an answer whose `token_type` is neither empty nor `bearer` (any case) is refused (RFC 6749 §7.1 "The client MUST NOT use an access token if it does not understand the token type"); an empty type is taken as bearer. **Identity token**: `jwt::check_claims` with the expected issuer, the client id, the nonce and the clock; the account label is `email`, else `preferred_username`, else `name`; the subject is `sub`; no identity token although `openid` was asked is accepted without a label (OpenStation's leniency); the signature is not checked (D22). **The clock**: the flow adds the whole seconds it has run to `Ctx.now`. **The wait**: a deadline longer than `flow::MOST_WAIT` (a day, OpenStation's choice) is cut to it, computed with `Instant::checked_add`.
6. **`OAuthError::Local(String)`, a seventeenth variant** ("The sign-in could not be started on this computer: <why>."), for a failed random draw or a failed bind. No crate outside `ai-core` uses `OAuthError` yet; M8-3a4's mapping sends it to `Failed`.
7. **The mock authorization server (`oauth/mock.rs`), always compiled, std only, `127.0.0.1:0`.** `MockAuth::start(MockConfig) -> Result<MockAuth, String>` (a bind can fail and a release scene must not panic), `base`, `issuer()`, `requests() -> Vec<Seen { method, path, query, form, headers }>`. Dropping it stops the server. The bind is marked `// netguard: Mock`. Routes: the two well-known addresses; `GET /authorize` (checks `response_type=code`, the client id, a loopback `http://` redirect address, `code_challenge_method=S256` with a challenge, a `state`; answers `302` with `code&state[&client_id][&iss]` or `error=access_denied&error_description&state`); `POST /token` (`authorization_code` only: no `client_secret`, a known unused code (spent even when its exchange fails), the byte-identical `redirect_uri`, the right client, `b64url(sha256(verifier)) == challenge`, the same `resource` (else RFC 8707's `invalid_target`); answers tokens, `expires_in`, an unsigned (`alg` none) identity token, and `scope` when asked). `MockConfig` and `MockFail` hold this package's options and failures (`DenyConsent`, `WrongState`, `WrongIss`, `DropIss`, `DropClientId`, `OtherClientId`, `InvalidGrantExchange`, `Server500`, `IssuerMismatch`, `NoS256`, `SlowCallback`); the brief's others come with M8-3a3, M8-3a4 and M8-3a6.
8. **`PlainHttp` and `MockBrowser`.** `PlainHttp` (a `Transport`) speaks plain HTTP/1.1 to `http://` addresses on this computer only, one connection per request, body by `Content-Length` or to the end, Stop checked every 100 ms; a chunked answer is refused. The guarded site is `PlainHttp::send`; `MockBrowser`'s visits are not a guarded site (the real browser is guarded where it is started). `MockBrowser` applies the same `check_url`, follows up to 5 redirects on its own thread and records each visit; `fetching_first(path)`, `refusing()` and `wait_idle()` serve the tests.
9. **`oauth/http1.rs`** (private, with the comment `// Shared-primitive candidate: see docs/completion-plan.md (codec)`): head parsing, request and status lines, `Content-Length`, a response writer, HTML escaping, head and body readers; shared by the listener, the mock and `PlainHttp`.
- **Deviations from the brief:** `sign_in_browser(cx: &Ctx, o: &OAuth, opts: &BrowserOpts, on)` instead of eleven loose parameters (clippy's `too_many_arguments`); `prev` and `host_id` left out (only M8-3a5 uses them); `Record` defined in `oauth/flow.rs` and re-exported (M8-3a4 may move it to `store.rs`); `SignedIn::Tokens(Box<Record>)`; `Step` has only the browser steps (`failed` is new); `Loopback::wait` takes an `Instant` deadline and `wait_with` adds a countdown; extra items `Loopback::port()`, `Loopback::addresses()`, `loopback::DEFAULT_DEADLINE` (300 s), `flow::{resolve, authorize_url, Resolved, MOST_WAIT}`, `discovery::{oidc_url, rfc8414_url, from_json, may_carry_secrets}`, `browser::check_url`, `mock::OTHER_CLIENT_ID`; `sign_in_browser` refuses `Profile::ChatGpt` and `Profile::OpenRouterKey` with `OAuthError::Local("signing in to this provider in the browser is not built yet")` until M8-3a5.

#### The MCP client over Streamable HTTP (M8-5b3b)

The HTTP half of the entry "M8 stage 5: MCP client" (M8-5b3a wrote the first half, in wave 1). Fact numbers are those of the brief; its research opened every page on 2026-12-23.
1. **Who supplies the transport.** `crates/mcp/src/client/http.rs` and `sse.rs`. The crate has no HTTP client and does not depend on ai-core: the application hands `HttpConn::new(poster, url, headers)` an `Arc<dyn Poster>`. M8-5b4a writes that `Poster` over `ai_core::http::Transport`, with the network guard and the "https:// except this computer" rule. `HttpConn::new` only refuses an address that is not `http://` or `https://`. No new dependency.
2. **`Poster` also has `get`** (the brief's sketch had `post` and `delete`): the 2025 resumption rule (Fact 16) needs a GET with `Last-Event-ID`. All three stream the body to `on_data` and return status and headers when the body ends. `ai_core::http::Transport::send` returns `Err(HttpError::Cancelled)` when the sink returns `false` and an error when the body breaks off, losing status and headers in both cases; the connection copes, so an adapter may pass it through. What was read before an error still counts; a stream that broke before the answer is handled like one that ended (a 2026-07-28 request is sent again once with a new id; a 2025 one is resumed with `Last-Event-ID`), with a note in `output_tail`. Only an error before any byte, or a JSON body cut short, ends the request with `ClientError::Io`; the status is then taken as 200. **For M8-5b4a's adapter:** map `HttpError` to its words and hand over status and headers whenever the transport has them. The one gap: a 2025 server that answers `initialize` with an event stream; its `Mcp-Session-Id` is then not known and the connection says so. Closing it needs the head before the body (for example a head callback on `Transport` in ai-core), M8-5b4a's choice.
3. **`send` never waits for the server.** Each message goes to one posting thread, in order; a request starts a reading thread of its own; a notification or an answer to the server's question is POSTed by the posting thread and needs a 202, so `notifications/initialized` reaches the server before the next request (Fact 11). OpenStation's choices: at most 64 messages wait, then `send` fails with "the server is not taking messages"; a new request gives up the one before (its stream is closed); a failure of a request nobody waits for is dropped; closing or dropping the connection ends a POST the server still holds.
4. **Which generation an HTTP server speaks (A-S5-8, OpenStation's choice).** The answer to the first POST, `server/discover`, decides: **2026-07-28** for a 200 whose result has `supportedVersions`, or a 400 with JSON-RPC error `-32022` (another of our versions is tried, else "this server speaks MCP ..."); **2026-07-28 but refused** for a 400 with `-32020` or `-32021` ("the server speaks MCP 2026-07-28 but refused OpenStation's first question: ...", no fall-back); **2025** for everything else (a 200 carrying any JSON-RPC error, a 200 without `supportedVersions`, other 400 errors, an empty or non-JSON body, 404, 405), reported as the new `ClientError::Http`, and the client falls back to `initialize` (Fact 30); when that fails too the error quotes both answers. The probe carries `MCP-Protocol-Version: 2026-07-28` and `Mcp-Method: server/discover` (Fact 28).
5. **2026-07-28 headers** (Fact 28). Every POST carries `Accept: application/json, text/event-stream` and `Content-Type: application/json` (Fact 16), `MCP-Protocol-Version` and `Mcp-Method`; `tools/call`, `resources/read` and `prompts/get` also `Mcp-Name` (from `params.name`, else `params.uri`). A value travels as `=?base64?…?=` when it holds anything outside visible ASCII, space and tab, starts or ends with a space or tab, or looks like the sentinel itself (matched with case ignored: OpenStation's choice, harmless since the receiver decodes only the lowercase form). The caller's own headers go with every request, except one named like a header the connection sets.
6. **`x-mcp-header`** (Fact 29). `Conn` gains `check_tool` (default keeps every tool, so stdio ignores the marks). Over HTTP, `Client::list_tools` drops a tool whose marks break a rule, with a warning: the mark is empty, not text, or not an RFC 9110 token; used twice (case ignored); on a parameter whose `type` is not `string`, `integer` or `boolean`; or not reached from the root through `properties` alone (marks under `items`, `anyOf`/`oneOf`/`allOf`/`not`, `if`/`then`/`else`, `additionalProperties`, `$defs`, `definitions`, behind a `$ref`, or on the root are refused). Values under `enum`, `const`, `default`, `examples`, and a property merely named `x-mcp-header`, are not marks. A connection mirrors only tools it was told about, by `list_tools` or by `Client::know_tools(&[ServerTool])` (a kept list handed to a new connection, same checks). Mirrored as `Mcp-Param-{name}` on `tools/call`: a string as it is (base64 sentinel when needed), an integer in decimal, a boolean as `true` / `false`, no header for a missing or `null` argument.
   - **ASSUMPTION** (in `mirror`): a parameter's `type` must be exactly one of the three names; a list such as `["string", "null"]`, or no type, is refused.
   - **ASSUMPTION** (in `mirror_value`): an integer outside ±(2^53 − 1), a number with a fraction, an object or a list is not mirrored (the arguments still carry it). The base64 rule of Fact 28 applies to mirrored strings as to `Mcp-Name`.
7. **2025 sessions** (Fact 16). The `Mcp-Session-Id` of the answer to `initialize` is kept and goes with every later message with the agreed `MCP-Protocol-Version` (`initialize` carries neither). `Era::Legacy { session }` holds the session; `Conn` gains `session()` (default none). A 404 to a message that carried the session: the transport repeats the client's own `initialize` parameters under an id of its own, takes the new session, POSTs `notifications/initialized`, and sends the message again, once per message. Closing sends DELETE with the session and version; 405 or 404 counts as done.
8. **Answers as event streams.** `client::sse::Parser`: CRLF, LF or a lone CR, also split between pieces; a byte order mark at the start skipped; `:` comments skipped; `data:` lines joined with newlines; an event without data not handed out; `id:` (NUL refused, empty clears) and `retry:` (digits only) kept. Notifications and requests reach the client as they arrive; the matching response ends the stream. **Progress** goes to a callback (`Client::set_progress`, `mcp::client::Progress`): while one is set, every `tools/call` sends `_meta.progressToken` (the request's own id) and each matching `notifications/progress` goes to the callback as its `params`; without a callback no token is sent. Source: the Progress pages of both versions (`/specification/2025-11-25/basic/utilities/progress` and `/specification/2026-07-28/basic/utilities/progress` on modelcontextprotocol.io, opened 2026-12-23). A 2026-07-28 request sent again keeps its token. Works over stdio too.
   - **ASSUMPTION** (in `Reader::feed`): `Transport` returns the status and content type only when the body has ended, so the body's form is told from its first character that is not blank: `{` or `[` is one JSON object, read whole; anything else an event stream, read as it arrives. Status and content type are checked when the body ends.
9. **A stream that ends before the answer** (Facts 16, 23): 2026-07-28: sent again once with a new id of the connection's own, the answer mapped back; a second break is `ClientError::Lost`. 2025: never sent again; after the server's `retry` time a GET with `Accept: text/event-stream`, the session, the version and `Last-Event-ID`, at most 3 times; 404, 405 or a stream without an event id is `ClientError::Lost` ("the server dropped the answer to tools/call; it may or may not have run"). OpenStation's choices: 1 000 ms when the server gives no `retry`; a `retry` above 60 000 ms is treated as 60 000.
10. **A 2025 server's requests on the stream** (`elicitation/create`, `ping`) reach the client as on stdio, and its answer is POSTed as a separate message with the session and version headers (Fact 16, 202 expected) by the posting thread while the request's stream stays open. If the server does not take the answer, the call that was waiting ends at once ("the server did not take OpenStation's answer to its question: ..."); a request the client moved on to is not affected.
11. **Cancel** (Facts 13, 16, 28). 2025: `notifications/cancelled {requestId, reason}` as its own POST with the session headers, and the stream closed. 2026-07-28: closing the stream is the cancellation; the notification is for stdio only.
12. **The deprecated HTTP+SSE transport (2024-11-05) is not supported.** When a POSTed `initialize` gets a 4xx, the error adds that OpenStation does not support that deprecated transport. **ASSUMPTION** (in `initialize`): a 4xx is how such a server answers a POST; this comes from the backwards-compatibility notes of the 2025 transport pages, which the brief's facts do not quote.
13. **New public items** (all additions): `mcp::client::{HttpConn, Poster}` (re-exported as `mcp::HttpConn`, `mcp::Poster`); `ClientError::Http { status, said }` and `ClientError::Lost { method }` (the enum is `#[non_exhaustive]`); `Conn::session()` and `Conn::check_tool()` with defaults; `Client::set_progress`, `mcp::client::Progress`, `Client::know_tools`; `Era::Legacy.session` filled over HTTP. `openstation-app` uses none of `mcp::client` yet.
14. **Kept for later**, as the brief decides: listening for 2026-07-28 change notifications (`subscriptions/listen`); the HTTP integration test over the real transport is M8-5b4a's.

### Release

#### Cross-target clippy for Linux and macOS from the development PC (REL-c1)

- **Cross-target standard libraries installed on the development PC (D9).** `rustup target add x86_64-unknown-linux-gnu aarch64-apple-darwin` was run so that `cargo clippy --target <t> -- -D warnings` can check the Linux and macOS code paths (`cfg(not(windows))`, `cfg(unix)`, `cfg(target_os = ...)`) before a push. `rustup target add` installs only the standard library (https://rust-lang.github.io/rustup/cross-compilation.html: "`rustup target add` only installs the Rust standard library for a given target."), so this checks code but cannot link or run it; CI's native clippy and tests on `ubuntu-latest` / `macos-latest` stay the authoritative result. `x86_64-apple-darwin` is left out: it has the same crate set as `aarch64-apple-darwin` (xplat brief, What exists).
- **A-X1 (xplat brief): settled for the crates locked that day.** `cargo clippy` for both targets succeeds on the development PC with no C compiler: no locked crate's build script needed a C compiler, pkg-config or a system library (`wayland-backend`, `wayland-sys`, `x11-dl`, `smithay-client-toolkit`, `khronos-egl`, `objc-sys` and the rest ran their build scripts without one), and the `cfg(not(windows))` code had no warnings. REL-c2..c5 add no new dependency under D8, but the closing rerun confirms it.
- No `// ASSUMPTION:` (no code changed). Deviation: the brief names a build folder `%LOCALAPPDATA%\openstation-target-xcheck`; the run used the package's own build folder. The commands are otherwise the brief's.

---

## ADR-014: `fuzzkit`, a development-only crate — 2026-12-23

Status: accepted (decision D12, approved by the user 2026-12-23). Built by package M1-a2a.

**Context.** M1's fuzz box needs a fuzzer that runs on stable Rust on the development PC (cargo-fuzz needs nightly and a C++ compiler, brief Facts 7-8), and the release's malformed-input tests (REL-a3: import and backup fuzzing) need the same generic machinery for other formats. Writing it twice, or copying it per crate, would let the copies drift.

**Decision.** A workspace crate `crates/fuzzkit` holds the generic engine: `rng` (SplitMix64, seed from the command line or the clock), `bytes` (byte and line mutators, ISO-8859-1 fallback decoding as `rapid_check` does), `ddmin` (Zeller-Hildebrandt delta debugging with a candidate and time budget, default 400 candidates / 30 s), `guard` (`run_guarded`: a thread under `catch_unwind` with a time-out; never installs a process-wide panic hook), `pool` (parent/child worker processes over a length-prefixed framing on stdin/stdout; a worker that fails, dies or hangs is killed, waited for and restarted), `crash` (input plus `.txt` description, file name from a slug of the failure signature and FNV-1a 64 of the bytes), `cli` (common flags, summary line, exit codes 0/1/2). Format-specific parts stay with their format: the RAPID oracle, dictionary and token/structure mutators in `crates/rapid-core/tests/fuzz/` (M1-a2b).

**Rules.** Standard library only, no third-party crate; `publish = false`; used only under `[dev-dependencies]`, so it is never linked into the shipped program; the pool runs only the `Command` its caller builds, so fuzzkit's `src/` has no `Command::new` (netguard's later source scan of shipped crates has nothing to find here, and fuzzkit opens no network connection). Its one binary, `fuzzkit-selftest`, is a fixture for the pool's own tests. The first edge is `rapid-core` → `fuzzkit` under `[dev-dependencies]`; the root `Cargo.toml` is unchanged (`members = ["crates/*"]`).

**Rejected.** proptest as the engine (no time budget, no saved crash files, shrinking tied to strategies rather than bytes); the fallback (engine under `rapid-core/tests/fuzz/`, a copy per crate for REL-a3), declined in favour of one shared crate.

**Consequences.** The crate map gains a row (architecture.md, with the test-only edge).

---

## ADR-015: `controller-api` crate — the controller services trait — 2026-12-23

Status: accepted (decision D1, approved by the user 2026-12-23). Built by package M4-c1.

**Context.** M4 requires the execution services "exposed via a trait" that M6's RWS client also implements (m4-virtual-controller.md scope; m6-controller-comms.md: "Define the `RobotController` trait (M4's services) and implement it twice"). Putting the trait in either implementation crate couples the offline engine to the network crate or the network client to the interpreter and kinematics. Changing the crate map requires an ADR (architecture.md).

**Decision.** Add the UI-agnostic, zero-dependency crate `controller-api` holding the `RobotController` trait and its vocabulary (state, events, errors, capabilities, positions, symbol references, signal values). `virtual-controller` and `controller-comms` depend on it and implement it (M4-c5 and M6-a3); the app depends on it and drives controllers only through it; `controller-api` depends on nothing in or outside the workspace. Types are controller-neutral where a neutral concept exists; values are carried as the controller language's literal text with a type name, positions as module/line/column (the form RWS uses).

**Consequences.** The crate map gains one row (architecture.md updated in the same change). No new external dependency. The trait is poll-based (no async runtime, consistent with std threads only); a real controller's subscription stream is drained by `update`. The mock RWS server can be backed by any `RobotController` (D21). Enums expected to grow (`ErrorKind`, `StopCause`, `ControllerEvent`) are `#[non_exhaustive]`; structs are plain so each implementation builds them with struct literals. `Capabilities::default()` switches everything off: an implementation turns on exactly what it supports and refuses the rest with `ErrorKind::Unsupported`. `ControllerError`'s `Display` is OpenStation's message, followed by ` (controller: <text>)` when the controller sent non-blank text (trimmed). Until M4-c5 nothing implements or uses the trait.

**Alternatives rejected** (brief, Approach 3): the trait in `virtual-controller` (the RWS client would compile the interpreter, kine, station-model and glam), in `controller-comms` (the offline engine would depend on the network crate), in the app (headless tests of the services would need the whole app). The fallback (trait in `virtual-controller::services`, RWS adapter in the app) was not taken.

---

## CI on three systems, M0 complete, two questions settled — 2026-12-23 (c)

Written by the lead at the integration of round 2. Run numbers are the ids GitHub shows.

**The runs.**

- **Run 3** (51475565364, commit 8fcb641) was the first green one on Windows, Linux and macOS: the format check, clippy with warnings denied, the build and the tests (1 221 passed on Windows, 1 217 on Linux, 1 217 on macOS; 0 failed), and SC-M0-01 on each ("smoke: window opened and closed cleanly"; Linux under a virtual X display with Mesa's software Vulkan driver). **Both open M0 boxes are ticked on this run, so M0 is complete.** A real Linux desktop session (X11 or Wayland) stays [UNVERIFIED] until the Linux packages (lead note L17).
- **Run 4** (51480583233, commit b011917) held the first run of the `bench` job: `parse_budget: lines=5023 median=19.22ms min=18.67ms max=26.47ms budget=100ms` and `bench_gate: parse/module_5023_lines mean=+1.01% lower_bound=-0.99% confidence=95% limit=+20% result=ok`. **The M1 benchmark box is ticked on this run.** Tests: 1 505 passed on Windows, 1 500 on macOS, 0 failed. On Linux every step up to and including the tests succeeded; then the job failed while the build folder was packed for the cache: "No space left on device". Its log was lost, and the smoke jobs, which depended on it, did not start.
- **Run 5** (51483455368, commit 3416011), the first with the workflow as decided below: green. 1 505 passed on Windows, 1 500 on Linux, 1 500 on macOS, 0 failed; "smoke: window opened and closed cleanly" on each; `parse_budget: … median=14.73ms …`, `bench_gate: … mean=+0.27% lower_bound=-0.27% … result=ok`.

**Decision: what CI keeps and where the smoke run lives (lead note L22).**

- Only what cargo downloads is cached, never a build folder.
- Jobs build with `CARGO_INCREMENTAL=0` and line-table debug information.
- The app smoke run is the last steps of the `check` job, after the tests, on the program that job built. The separate smoke job is gone.
- Why: the build folder is several gigabytes and grows with every test file of the app, because each links the whole app. Packing it filled the Linux runner's disk and took most of the Windows job's 18 minutes. The second job per system built the app again only to open its window. With the new shape the three jobs took 11, 13 and 7 minutes.
- Rejected: caching the build folder with the workspace's own artefacts pruned (what the cache action dropped in the licence audit did; more script to maintain for a few minutes saved); freeing disk space on the runner (treats the symptom, and the folder keeps growing).
- No check was removed: the same commands run on the same three systems.

**Two questions from wave 1 are settled.** The wave 1 entry above still shows them as asked; this log is append-only.

- *The quiet side of a reorientation zone (A-M3-3 item 5).* Kept as built: the user's decision 6 in "User decisions on the plan" above. It stays an assumption until a controller's trace says otherwise.
- *The speed budget on a hairpin zig-zag (M3-c1).* The planning-time target of the M3 brief ("at most twice the old planner") is read per sample (lead note L15). Paths that the new caps make slower take more samples and may take longer in total; the measured worst case is 24 ms for a 200-segment path. It is a target of the plan's brief, not an acceptance box, and the user left such readings to the project (decision 5 above).

**Still asked of the user** (nothing waits for these):

- May two small STEP files from NIST go into the repository? Until then M2-c7 reads them from a git-ignored folder and the check does not run in CI.
- May the IRB 1200 specification, fetched from ABB's public library, be treated like the manuals on file; and does an IRB 1200 cell use an IRC5 Compact (M2-d1)?
- When does the repository become public? While it is private, CI draws on a monthly allowance, and a macOS minute costs about ten times a Linux minute (GitHub's runner pricing, read 2026-12-23). Pushes are batched until then.

**Cross-target clippy at integration.** The lead ran REL-c1's two lines again on commit b011917 (`x86_64-unknown-linux-gnu` and `aarch64-apple-darwin`, the whole workspace, every target, warnings denied): both exit 0. That covers the `cfg(not(windows))` code this round added after REL-c1's own run.

---

## Round 3 of the completion plan — 2026-12-23 (d)

Thirteen more packages of [completion-plan.md](completion-plan.md) were built, each checked and fixed, and integrated into `main` on 2026-12-23: M2-c3, M6-b1, M6-a2, M8-3a3, M8-3a6, M1-a2b, M2-a5, M3-c7, M3-c8, M3-a3, M3-b1a, M3-b1b, ENG-2a. (M2-c3, M6-b1 and M6-a2 were on `main` already at the end of round 2; their decisions are recorded here.) This entry holds their decisions, assumptions and sources as each package recorded them, and the lead's decisions taken at integration. One package carries an ADR for a new crate: ADR-016 (`codec`, ENG-2a), below this entry.

**The lead's decisions at integration** (lead notes in [plan/README.md](plan/README.md)):
- **L23, the triangle BVH as built** (M3-b1a): `station_model::bvh::Bvh` with `build`, `node_count`, `query_aabb` and `for_each_near(start_best, bound, visit)`, cached on a mesh through `Mesh::bvh()` and `Mesh::bvh_if_built()`. Where a brief shows an older signature (plan/m2-perf.md section 2: `for_each_near` without `start_best`, a public `Node`), the built one stands. The ray query with its bit-identical rule is still M2-b2's to add. The collision shapes over the tree are `kine::collide` (M3-b1b).
- **L24, the planner defect M3-a3 found** (the tool's angular acceleration near a reversal, up to 1.94 times the planning value; M3-a3 decision 4 below) is fixed by a new package, M3-c10 ([plan/m3-tests-motion.md](plan/m3-tests-motion.md)), after M3-c6. The M3 box "Property test: blended paths never exceed programmed speed/acceleration limits" is ticked there, not by M3-a3, and M3-a2's golden trajectories are blessed after it. The exception is not put to the user as something to accept (M3-a3's notes had asked for that; the lead decided to fix the planner instead).
- **L25, copies of shared primitives outside ENG-2a's files:** `mcp/src/b64.rs`, `backup/src/sha256.rs`, the PNG checksums in the app's `shot.rs`, and a Base64 test helper in `station-model/src/import.rs`. ENG-2c takes all four. `codec::base64` has two standard decoders because the old copies differed: `decode` (strict: padding required, unused bits zero) and `decode_lenient` (padding optional); a new caller takes the strict one unless a protocol says otherwise.
- **The marker on ai-core's RSA code removed.** RSA stays in `ai-core/src/oauth/rsa.rs` (decision 5 of [plan/eng-2.md](plan/eng-2.md)), so its line `// Shared-primitive candidate: see docs/completion-plan.md (codec)` was settled; the lead deleted it at integration (ENG-2a was kept out of that file). The markers in `ai-core/src/oauth/http1.rs` and `controller-comms/src/http.rs` stay: they belong to ENG-2b (one HTTP/1.1 reader).

**Plan decisions now implemented** ([plan/README.md](plan/README.md)):
- **D5** (one BVH, in `station-model`, cached on `Mesh`): M3-b1a builds it with the box and nearest queries; M3-b1b's `TriMesh` uses the mesh's own tree, with no second tree or mesh copy in `kine`. The ray query is M2-b2's (L23).
- **D11** (shared primitives): ENG-2a, the main design (ADR-016). `ai-core`, `controller-comms` and `mcp` take hashes and encodings from `codec`. M8-3a6's RSA arithmetic is not a codec primitive (it has one user and must never meet a private key).
- **D12** (`fuzzkit`): its first user, the RAPID fuzzer (M1-a2b).
- **D22** (ID-token signatures): the condition holds for Sign in with ChatGPT, so M8-3a6 built the RS256 check; Entra ID and generic OpenID Connect servers rely on TLS as OpenID Connect Core §3.1.3.7 step 6 allows.
- **L7** (sign-in code in ai-core): M8-3a6 lands before M8-3a5; `rsa.rs` is crate-private.

**Assumption ids.** As in rounds 1 and 2, the new assumptions keep the ids their `// ASSUMPTION:` comments use, so this log stays in step with the code: U4, U9 and the derived pole rule of [plan/m2-step.md](plan/m2-step.md) (M2-c3; the code marks them "ASSUMPTION (STEP splines, …)"); R2, R5, R6, R7, R9, R12, R14, R15 and R17 of [plan/m6-rws.md](plan/m6-rws.md) (M6-b1, M6-a2). Assumptions written without an id are named by their place in the code: `POLE_NEARER` / `told_from_pole`, the pole-entry gap in `pole_entries` and `STRAIGHT` in `step/triangulate.rs` (M2-c3); the panel event shape, `SIGNALS_PAGE`, `rmmp_poll`, `SIGNAL_STATE`, `JOINTTARGET` / `BASEFRAME` and `elog_doc` in the mock, `ask_code` / `RETCODE`, `pp_to_routine`, `read_pointer`, `events_of`, `subscribe`, `elog`, `TaskInfo::is_motion_task` and `MAX_FORM_BYTES` / `MAX_UPLOAD_BYTES` in the client (M6-b1, M6-a2); the constants of `kine/src/collide/gjk.rs` and the inside-test margins of `kine/src/collide/trimesh.rs` (M3-b1b). The notes asked for plain A-numbers at integration; as before, those are left for a later change that renames code and log together. **A35 items 1 and 2** (the face-sense conventions of STEP read only in summary) are retired by M2-c3: the two code comments that said "ASSUMPTION (A35)" for them now quote ISO 10303-42 5.5.19 and 5.5.20 (with the brief's U8); the history above stays.

### M1: RAPID toolchain

#### Own RAPID fuzzer on stable Rust, and four crashes it found (M1-a2b)

No `// ASSUMPTION:` was added, and no RAPID, RWS or robot fact is used: the fuzzer judges only OpenStation's own invariants. Brief: [plan/m1-toolchain.md](plan/m1-toolchain.md), section M1-a2b and Approach 3.
1. **Own RAPID fuzzer on stable Rust.**
   - *Why.* M1 asks for fuzzing of the lexer and parser with a 60 s clean run. cargo-fuzz needs nightly and a C++ compiler, which the development PC lacks (brief Facts 7-8), so OpenStation has its own fuzzer on stable Rust, built on `fuzzkit` (D12); the cargo-fuzz targets follow in nightly CI (M1-a3).
   - *What it is.* A grammar-aware blind fuzzer with diagnostic-shape feedback (`crates/rapid-core/tests/fuzz/`, the example `rapid_fuzz`). Seeds: every `.mod` of `tests/corpus/{valid,invalid,fuzz}` and `tests/golden`. Mutations (one to eight per input, by weight): fuzzkit's byte and line mutators with a RAPID dictionary (the 59 reserved words, operators, number and string forms, comments and line ends, every name of the RobotWare 6 catalogue); token delete / duplicate / swap / replace on the lossless token stream; splices of declarations, statements and routine bodies taken from the seeds' syntax trees; nesting in N `IF TRUE THEN ... ENDIF` blocks or N parentheses, N up to 600, around the parser's 512-level guard. Inputs are capped at 64 KiB; targets rotate per input (any RobotWare, 6.10.01, 8.3). An input joins the corpus when it shows a diagnostic shape (the message with names, numbers and quoted text replaced) or a parse outcome not seen before.
   - *Invariants* (`tests/fuzz/oracle.rs`): I1 the tokens tile the input; I2 every stage returns (panics caught by `fuzzkit::guard` in-process; aborts, stack overflows and hangs by the worker pool); I3 every parse, check and lowering diagnostic has a span of whole characters inside the input, is not an internal error ("internal parser failure", "internal checker failure", "internal lowering error"), has a one-line message without trailing white space, and renders as three lines; I4 the round-trip property of M1-a1 (every input: the formatted text is a fixpoint of the formatter, as `whole_corpus_round_trips` asks of the corpus's lex-error files; lex-clean: same stripped tree, same parse messages except the RobotWare 8 one-PERS-per-line rule, no new error; lex error: the formatted text still has an error); I5 IR from lowering passes `program_ir::validate`; I6 the task merge returns and each segment copies the input's text. Lowering runs on every tree the parse gives, recovered ones included (lowering promises totality there).
   - *What it is not.* Not libFuzzer and not coverage-guided: it covers what its mutators reach. A crash is shrunk (ddmin over lines, then tokens, then characters) while it keeps the same signature (the failure's first line with numbers, names and quoted text reduced), and saved with fuzzkit's crash writer.
   - *Worker stack.* A worker process serves its inputs on a thread with a 64 MiB stack (the size of rapid-core's parse and stage threads), not on the main thread (1 MiB on Windows): the oracle's own helpers (`strip_spans`, the AST's derived `Clone` / `PartialEq`) recurse once per nesting level and in a debug build overflow 1 MiB at 500 levels, which would be reported as a rapid-core crash. So a debug build of the example judges only rapid-core's own recursion, like a release build.
2. **Checking and lowering run on a large-stack thread (fix).** `check_module`, `check_module_for` and `lower_module` run their work on a scoped thread with a 64 MiB stack (crate-private `src/stack.rs`, the parser's size), falling back to the caller's thread when the system refuses a thread, exactly as the parser does. Reason: the parser lets through 512 levels of nesting, and in a debug build lowering 500 nested IF blocks needed more than 2 MiB (the checker and `strip_spans` more than 1 MiB); a release build fitted 1 MiB. Signatures are unchanged, so no caller changes. A panic inside (a bug) becomes one diagnostic, "internal checker failure on this file ..." or "internal lowering error: lowering stopped on this file ...", instead of ending the program. Cost: one thread start per call, as the parse already pays. Not changed: `ast::normalize::strip_spans` and the derived `Clone` / `PartialEq` of the AST still recurse on the caller's stack (test and comparison helpers); in a debug build they need more than 1 MiB at 500 levels.
3. **Formatter merge guard widened (fix).** A number right after a dot is always separated by a space, not only when a number precedes the dot: `p. 2` used to become `p.2`, which re-lexes as `p` and the number `.2` (the formatter's contract is that it never changes the token sequence). A broken number (the lexer's malformed-number, bad-radix, number-runs-into-name and out-of-range errors) counts as a number on both sides of the dot: `p. 2P` used to become `p.2P`, which re-lexes as `p` and `.2P`, and the next format wrote `p .2P`. Valid RAPID never puts a number next to a component-access dot, so no valid text changes.
4. **The formatter keeps the line end after an unterminated string (fix).** The formatter breaks lines only at structural points (`;`, block keywords), so after a string with no closing quote (whose `;` is inside the string) it joined the next line on, where re-lexing reads it into the string; a second format then joined the line after that. It now always ends the line after an unterminated string, so the token sequence after it is kept and the formatted text is a fixpoint. Only text with this lexical error changes. Found once I4 asked for the fixpoint on lex-error inputs too. The earlier contract wording "formatting may change what follows" an unterminated string no longer describes what the formatter does, but the round-trip test still does not compare trees for lex-error files.
5. **Deviations from the brief** (smallest change that keeps its intent):
   - `fixed_seed_smoke` runs **500** mutated inputs, not 3,000: the brief asks for a count that keeps the test near 10 s in debug; measured on the development PC with other builds running, 500 took 10.4 s and 1,000 took 27.1 s. It skips the seed phase (`Engine::mutations_only`), because `oracle_accepts_every_corpus_file` already runs every seed for every target. `FUZZ_SMOKE_ITERATIONS` overrides the count for a longer local run.
   - The minimiser's last level shrinks **characters**, not bytes, so every candidate stays the text it was (a byte cut inside a UTF-8 character would make the ISO-8859-1 fallback re-read the whole input).
   - Minimisation reuses one worker process for passing candidates and starts a fresh one after every failing candidate (the pool kills a worker that fails); workers keep no state that affects a failure, only the novelty set.
   - In the input being mutated, "a statement" for the splice-replace and depth mutations is found from tokens (a `;` with what precedes it on its line), not by parsing: a parse per mutation costs a thread start. Donor pieces do come from the seeds' syntax trees.
   - The hang check (`--worker-sleep`) is a manual run of the example, not an automated test: integration tests cannot start an example binary, and fuzzkit's own `tests/pool.rs` covers the pool's hang path.
   - The oracle also checks diagnostic messages (empty, line break, trailing white space), and I6 checks the segment table, not only that `merge` returns.
   - The 500-level lowering overflow was found by the in-process depth test (`deep_nesting_inside_and_beyond_the_guard`, the brief's 500/600 check), not by the 60 s run, which ran in release, where the stack fitted.
- **The fuzz box.** The package claims no box. The user approved `libfuzzer-sys` for CI-only fuzzing (D12 and the licence exceptions in "User decisions on the plan"), so the brief's Question 1 (whether the box may be ticked on the stable fuzzer alone) does not arise: "Fuzz targets run clean for 60 s" closes with M1-a3's nightly CI jobs.

### M2: 3D station

#### B-spline faces in the tessellator (M2-c3)

The part of the coming entry "STEP B-spline faces and assembly placements (ADR-010 follow-up)" that M2-c3 contributes (M2-c6 completes that entry). Library only (`station-model`: `src/step/` and two call sites in `src/sat/`).

**Sources** (as quoted in [plan/m2-step.md](plan/m2-step.md), opened 2026-12-23):
- B-spline surface attribute orders, the rational form as a complex instance: STEP Tools merged AP schema pages (Facts 1-3, 18). The sample writer's `Writer::bspline_surface` writes the complex layout observed in a public exporter file (Fact 18).
- Closed and form flags are for information only; the data decides: ISO 10303-42 4.5.72 (Fact 7).
- Surface normal along ∂u × ∂v, extended by continuity at singular points: ISO 10303-42 4.5.57 and 4.5.86 (Fact 9).
- A face lies to the left of its loop seen from its front; `same_sense` false means the face's normal opposes the surface's: ISO 10303-42 5.5.19 `face` and 5.5.20 `face_surface` (Fact 10). This retires A35 items 1 and 2 (above).
- `uncertainty_measure_with_unit`: value_component, unit_component, name, description; `global_uncertainty_assigned_context`: its `uncertainty` set (Fact 26).

**Assumptions** (each marked `ASSUMPTION` in the code):
- **U4 — OpenStation's numbers, not from a standard.** A boundary point is on its B-spline surface (and a vertex on its B-spline curve or polyline) within the largest of 0.01 mm, twice the file's stated distance uncertainty (that product at most 1 mm) and a millionth of the part's size. The brief's "2 x the uncertainty capped at 1 mm" is read as: the product is capped. "Part size" is the diagonal of the bounds of every `CARTESIAN_POINT` in the file. One context that lists several length uncertainties states the smallest of them (brief Section 5, step 6). Across contexts the most lenient one is used for the whole file, and a context that holds no geometry (a presentation context) counts like any other: the reader does not know yet which context a face belongs to. Known weakness until M2-c5 brings per-context units and passes each shape its own number: a file whose B-rep context states 0.001 mm and whose other context states 0.5 mm is read with a tolerance of 1 mm.
- **Which boundary points stand for a pole (`told_from_pole`, `POLE_NEARER`; OpenStation's rule and numbers).** The brief says "a point equal (U4) to a pole" and does not say how near equal is. A point within the boundary tolerance of a pole is the pole, unless the nearest-point search finds a place of the surface that is clearly nearer than the pole: less than half as far away, and nearer by more than 0.01 mm (next to a pole the search also runs from scratch and the nearer result counts). In doubt it is the pole, because that mistake is the mild one: the point moves by less than the tolerance, or the loop is one point and the face is named. A vertex loop is still matched to its pole within the whole tolerance. Why neither the whole tolerance nor exact equality: with the whole tolerance (up to 1 mm), a small rim round a tip (radius 0.3 mm on the test cone, in a file stating 0.3 mm) was taken for the tip point by point and the face was left out as "a boundary loop lies in one point of its surface"; with exact equality (1e-9), a tip vertex written 5 µm beside the surface's tip is a place beside the pole, the boundary loses its collapsed side, and the face comes out torn with nothing said (31 open edges and no skip).
- **U9 — textbook, not from an opened source.** The pillow sample places its control points at the Greville abscissae so that x = 100 u and y = 100 v, and the test's exact volume uses the integral of a basis function, (t[i+d+1] - t[i]) / (d+1). The test checks both independently: every mesh vertex is the surface's point above its own (x, y), and the formula's volume is compared with the surface's height summed over a 400 by 400 grid.
- **The pole rule, derived here.** Where a face boundary passes a pole of a surface that closes round that pole, the parameter along the collapsed side is known only up to whole turns; the way round is taken from Fact 10 (a face of the surface's own sense passes the sides of its parameter range counter-clockwise). The same rule picks the pole a one-loop face closes at, and the side on which the second loop of a band lies on a surface that closes both ways. A boundary that leaves a pole where it arrived counts as once round (the pole lies inside the face, on its seam). In the code: `ParamSurface::after_pole`, `pole_row` and the band's second-loop block in `tessellate`.
- **Small numbers, OpenStation's.** In the ear clipping a ring vertex whose turn has a sine under 1e-9 counts as straight through (`STRAIGHT`); pole entries closer together than 1/4096 of their stretch are one (`pole_entries`); a boundary that leaves a pole within a millionth of the period of where it arrived has gone once round.

**Deviations from the brief** (smallest change that keeps its intent):
1. How far an interior edge may leave the surface is measured along the surface's normal, not as the whole distance to the chord. The surface point at the middle of an edge's parameters also lies a little to the side of the chord wherever a parameter does not run at an even speed (a rational circle), and counting that splits edges already within the tolerance: a hole wall of the plate came out with 764 triangles instead of 78, the whole plate with 3 396 instead of 652. With the normal measure the spline plate has exactly the 652 triangles of the plate with cylinder walls.
2. A boundary point at a pole gets an entry at each end of its stretch of the collapsed side, as the brief says, and one more above every other boundary point between them. With only the two, every triangle near the pole slants across the surface and is split again and again (the cone with a seam came out with 624 triangles, seen from inside with 1 534); now each is a fan of 36.
3. `unwrap_loop` also takes the face's `sense` (for the pole rule).
4. Ear clipping (`step/triangulate.rs`): a vertex that is straight through but for rounding is no ear. Boundary samples on a line of constant parameter of a spline surface come out a rounding error off the line; cut off as ears they left slivers (the cone seen from inside: area 514.8 mm² for 490.7). Exactly straight vertices were never ears, so analytic surfaces behave as before (the committed plate still has its 652 triangles).
5. A triangle with two corners at one pole has no area and is left out, on parametric surfaces only (the analytic cone and sphere still emit theirs). Without them the mesh of a closed spline solid passes the strict "every edge is shared by exactly two triangles" check.
6. `flip_to_delaunay` works through its edges in one fixed order. It used the order a hash map hands out, which differs on every run; where four points lie on one circle the order decides which diagonal stays, and on a spline face that changed which edges were split (the pillow read with 2 086 or 2 088 triangles). This also makes curved analytic faces the same on every import.
7. Edges (the point M2-c2 left open): `sample_edge` takes the tolerance. A closed edge on a curve whose ends are farther apart than the tolerance is refused with the gap; when they meet within it, the edge runs from its own vertex round the curve, wherever the vertex is. A vertex farther than the tolerance from its B-spline curve or polyline is refused with the distance. `edge_range` no longer has the "closed edge on a curve that does not close" case. Lines, circles and ellipses are untouched.
8. On a parametric surface that closes both ways, holes are also shifted by whole turns in v, and the second loop of a band is put on the face's side of the first. A face that goes round v only is refused with its own message ("... the second direction of a surface that closes in both ..."); the brief's table has only the "both directions" row.
9. Beyond the brief's list: `Surface::is_flat`, `Surface::split_edge(a, b, steps)`, `ParamSurface::{place_loop, after_pole, pole_entries, pole_row, middle}`, `told_from_pole`, `EdgeFault`, `boundary_tolerance` with `stated_uncertainty` and `part_size`; in the sample writer `Writer::{product, solid, curve_edge, point_grid, bspline_surface, spline_wall}`, the pillow's numbers as constants, and `real` made crate-visible for the tests. `plate_step` writes the same text as before.
10. Existing tests changed because what they looked at changed: `unsupported_faces_are_reported_never_guessed` (a swept and an offset surface stand for "not supported"), `curves_and_surfaces_dispatch_on_simple_and_complex_instances` (spline surfaces now read; the disc on a quarter wall is refused as off its surface), `edge_against_its_curve_is_reported` (two `edge_range` cases removed, one added), `spline_edge_samples_respect_the_chord_tolerance` (the ring with a gap).
11. Size: about 2 660 added and 340 removed lines of Rust against the brief's estimate of about 1 300, plus about 260 for the fixes found in checking, most of them tests. One commit.
- **The `expect(dead_code)` list M2-c1 started is empty:** this package deleted the last of them (`Reader::bspline_surface_data`, `SurfaceData::nurbs`, `NurbsSurface::{knots, closed, poles, invert, transposed}`, `Writer::bspline_curve`). `NurbsSurface::place` became crate-visible (the tessellator evaluates a face unrolled past the seam).
- **Public API:** additive only. `station_model::step::sample::HoleStyle` gains `SplineSeam` and `SplineBand`; `station_model::step::sample::pillow_step` is new. What changes for callers of `step::read`: faces on B-spline surfaces that were in `CadPart::skipped` are now in the mesh, and the skip reasons for the cases above are new.

#### Headless window harness, hide/show and hover in the window, Open recent through the engine (M2-a5)

No `// ASSUMPTION:` was added; no RAPID, RWS, robot-model or file-format fact is used.
1. **Headless window harness (`ui::testkit::Headless`).** Window tests drive the real `OpenStationApp` frame by frame with eframe's hidden test constructors, with no new dependency (decided by the lead for this package: the hidden constructors are acceptable; screenshots stay the fallback where the harness cannot reach).
   - Sources: eframe 0.38 `src/epi.rs:128-150` ("Create a new empty [CreationContext] for testing [App]s in kittest. #[doc(hidden)] pub fn _new_kittest(egui_ctx: egui::Context) -> Self", no wgpu state, no window) and `:813-838` (`Frame::_new_kittest`); egui 0.38 `context.rs:978` (`run_ui`); egui's default `embed_viewports: true` (`context.rs:825`, `:4566-4569`), so undocked sections draw as windows inside the root. The harness calls `raw_input_hook`, then `logic` and `ui` inside `run_ui`, as eframe's loop does (eframe 0.38 `native/epi_integration.rs:344-363`, `:419-431`), and clears the frame's texture uploads (no painter takes them; egui panics on a dropped `TexturesDelta` in debug builds otherwise).
   - Risk: both constructors are `#[doc(hidden)]`; an eframe upgrade may change them. `tests/ui_headless.rs` is the first place it would show.
   - The app runs as the new `SmokeMode::Headless`: like every verification run, settings, Open recent and process templates in memory; no autosave or recovery, no system clipboard, no local API or MCP server, no file dialogs; the app never asks to close or takes a screenshot.
   - Later packages (M4-e1, REL-a7, M3-b4, the M8-2a and M8-5 cards, M2-a8's window playback) drive the window through it and add small methods to `Headless` rather than a second harness. Its surface: `new`, `frames`, `run_demo`, `run`, `status`, `hovered_name`, `pointer_in_view`, `scene_frame`, `texts`, `SIZE` and the `app` field (M3-c8 added `set_size`, `show_run_tab` and `call`).
   - The 3D view has no renderer under the harness: it paints "renderer missing" after its picking, hover, menus and scripted-pointer marks, so pixels stay screenshot-verified.
2. **Open recent belongs to the engine.** The list moved from the window into `AppAutomation::recent` (in memory by default; only the window run loads the user's file, the existing rule). `recent.list`, `recent.open` and `recent.clear` are `CmdKind::File` (lead decision: `recent.list` asks before an AI client sees the paths, which can name customers or projects); `always_asks` derives from the kind, `destructive` names `recent.open` (it replaces the station, as `open`). The window intercepts `recent.open` in `run_call` as it intercepts `open`: the engine's `path_to_open` picks the file (and handles a missing one), then the window's `open_any` opens it. `AppAutomation::trial_copy` gives a copy an empty in-memory list.
   - Fix found in checking: the window's `open` and `recent.open` used to answer Ok with the status bar's sentence even when the file failed to load, while the engine headless refused the same call. `open_any` (and `load_station_file`, `open_backup`, `import_file` under it) now return whether nothing failed at once, and both intercepts share `open_in_window`: a load that failed is refused with the status bar's sentence, as headless. A read started in the background (the window's normal run) and the unsaved-work question still answer Ok with what the status bar says then; the background read's own failure shows in the status bar when it finishes.
3. **Deviations from the brief:**
   - `recent.open` has `edits: true` (the brief says false for all three): `api::Spec` documents `edits` as true for the File commands that replace or add to the station, and `api::tests::every_command_has_a_deliberate_kind` enforces it. The list of such commands in that test is now `station.new, open, import, recent.open`; the test checks `recent.*` as File before its rule that every `*.list` command is Read.
   - `import` as a command also puts its part file on top of Open recent, and `recent.open` on a part file imports it (the brief names only `open` and `save`): the window's File ▸ Import already listed part files and File ▸ Open recent imported them, so a part on the list would otherwise fail headless with a station-file error. Same order of checks as the window (`is_backup_path`, then `station_model::import::Format::from_path`).
   - The brief's `#[doc(hidden)] pub fn testkit_build_frame` and the `status()` / `hovered_name()` accessors on `OpenStationApp` are methods of `Headless` instead (`scene_frame`, `status`, `hovered_name`): `ui::testkit` is a child module of `ui`, so it reaches the app's private fields and `build_frame` without widening the app's public surface. `scene_frame` returns the whole `SceneFrame`.
   - Added to the brief's harness surface: `run(line)` (a command as the window runs it, through `run_call`), `pointer_in_view()`, `texts()`, `SIZE`.
   - `run_demo(menu, max_frames)` always plays the script from its first step; the scene a `--demo-menu` flag sets up comes from `Startup::demo_menu` given to `Headless::new`.
   - A list that could not be saved after `recent.clear` is said in its message, not an error (as after `open`, `save` and `import`).
   - `docs/testing.md` names the harness as the window-test level before screenshots.
4. **A6 settled for the demo:** with the robot at [-90,0,0,0,0,0], the `--demo-menu hover` pointer rests on the Table (seen once with a temporary print, then removed); the test compares with `hit_at` and does not hard-code the name.

### M3: kinematics and motion

#### Property test: blended paths respect speed and acceleration limits (M3-a3)

Test design only: no RAPID keyword, RWS endpoint or robot datum was added and no `// ASSUMPTION:`. The only domain values used are the predefined speed data v50 to v2000 with 500°/s and the zone rows fine, z1 to z100 of 3HAC050917-001 rev AC §3.75 and §3.102 (as held in `virtual_controller::sysdata`), and the robot's verified 49 m/s² from `kine`'s model. File: `crates/kine/tests/motion_limits.rs`.
1. **Assertion 7, fly-by distance: the brief's bound tapers for shallow corners (deviation).** The brief asks "every fly-by via point never attained (closest > 0.2·r_tcp)". The planner's corner (A26) is a cubic from the point `r` before the fly-by point to the point `r` after it with end tangents as long as its chord; between two lines that turn by θ it passes the point at `r · sin(θ/2) · (1 − cos(θ/2)/2)` (from the cubic at its middle; 0.46 r at 90°, about 0.5 r sin(θ/2) for a shallow corner), so a nearly straight corner cannot stay 0.2 r away. This is why M3-c1 and M3-c2 recorded assertion 7 failing "on some seeds". The bound used is `r · min(0.2, 0.4 · sin(θ/2))`: four fifths of the planner's distance for a shallow corner and the brief's 0.2 r from 60° on. The smallest clearance over 9 638 corners between lines (8 000 random paths) was 1.250 of it, the 5/4 the formula predicts.
   - Next to a circular move no bound from θ alone is sound: inside the zone the arc can bend back toward the line's direction, so the corner passes close to the point whatever θ is. (A first version used half the line value there, "measured, not derived"; it failed once in about 38 000 random paths, at 0.28 of the line value, and was withdrawn.) The bound next to an arc is `min(line value, 0.8 · g)`, where `g` is how close the planner's own geometry comes to the point: the A26 cubic rebuilt in the test from `p0 = before.point(1 − r/len)`, `p2 = after.point(r/len)` and the moves' unit tangents there times the chord, with the moves outside it and the blends at their other ends (a superset of the searched path; between two samples the sampled path can come closer by at most `a·dt²/8` ≈ 0.03 mm). So the test asks that the path follows its planned corner within a fifth and never attains the point. `fly_by_next_to_an_arc_that_bends_back` holds a case found by a search of the A26 geometry alone (a z100 point after a `MoveC`, tangents turning 21.9°, passed at 1.371 mm where the old bound asked 3.804 mm). Over eight release runs of 5 000 paths (about 37 000 arc corners) the sampled path was at 1.000 of `g` at its closest. **This check rebuilds A26 from its definition in `kine::path`: a planner package that changes how the corner blend is built must change the arc-corner bound (and `Run::blend`) with it.**
2. **Assertion 7, zones run as stops.** A fly-by zone the planner runs as a stop (`stop_after`) is accepted only where the path turns straight back (corner chord at most 1e-6 mm; A-M3-13). Without this check a planner that ran every zone as a stop passed every assertion.
3. **Assertion 1 at corners.** The profile's speed cap must be at most the smaller programmed speed of the two moves on every stretch that lies on the corner blend: within half the blend's path length of the corner's middle (the plan puts the end of the move's time span at the corner's middle by path length). The length is the rebuilt A26 cubic's, by Simpson's rule over the planner's 64 panels. The sample check uses the same smaller speed for every 4 ms step within the blend's time span.
4. **Known open in the planner: the tool's angular acceleration near a reversal** (to be fixed by M3-c10, lead note L24 above). At a fly-by point where the path turns nearly straight back the corner is short (chord `2 r cos(θ/2)`), and the reorientation zone then spans only a few 0.5 mm steps of the planning grid while the tool still has to make up the turn of both zone edges. The grid's estimate of how fast the turning rate changes (`lambda`, from differences of interval averages) is too low there, and so is the speed cap from it.
   - Smallest reproduction (`known_open_near_reversal_reproduction`; shrunk by proptest from `PROPTEST_RNG_SEED=17236560706213122840 PROPTEST_CASES=3000`): IRB 4600-40/2.55, tool (0, 0, 200) mm, 4 ms samples, start at (1627.150, 421.961, 1314.766) mm, a 384 mm `MoveL` at v50 to a z5 point at (1580.366, 489.689, 939.227) mm, then a 308 mm `MoveC` at v50 to a stop point at (1604.819, 363.606, 855.334) mm. The path turns 173.1° at the z5 point; inside a reorientation window about 1.8 mm long the tool reaches 26.203 rad/s², 1.310 times the planning value (20 rad/s²), at about 19.3 mm/s, where about 15 mm/s would hold the budget.
   - Worst case seen (`known_open_near_reversal_worst_seen`, from `PROPTEST_RNG_SEED=8 PROPTEST_CASES=5000`, release, not shrunk): five moves; next to the z10 point after a `MoveC` at v1500, where the path turns 175.0°, 38.706 rad/s², **1.935 times** the planning value.
   - Frequency: eight release runs of 5 000 random paths (seeds 1 to 8): samples over the bound in this region on 14 of the 40 000 paths (about 1 in 2 900), in six of the eight runs, every one at a fly-by point turning 169.3° or more. Per run (seed: samples over / paths / largest share of the planning value): 1: 5 / 2 / 1.593; 2: 0 / 0 / 1.089; 3: 0 / 0 / 1.136; 4: 8 / 3 / 1.660; 5: 3 / 2 / 1.251; 6: 1 / 1 / 1.183; 7: 7 / 3 / 1.711; 8: 11 / 3 / 1.935.
   - In the committed test: while `KNOWN_OPEN_SHORT_REORIENTATION_ZONE` is `true`, assertion 6 leaves out the samples within the reorientation zone (straight distance at most `max(pzone_ori, zone)`) of a fly-by point whose moves turn by more than 150° (`KNOWN_OPEN_MIN_TURN_DEG`), and the run's report counts them. The two `known_open_*` tests fail as soon as the flag no longer matches the planner (each asserts the violation while the flag is set, and the bound once it is cleared), so the exemption cannot outlive the bug. Possible fixes, for M3-c10: refine the grid inside reorientation windows shorter than a few grid steps, or take the change of the turning rate from the blend's own cubic instead of from grid differences.
5. **Known open, already recorded by M3-c1: whole-path slow-down.** Fixed seed 71 (and about 0.5 % of random paths: 39 of 8 000) is slowed as a whole by an axis speed limit (`time_scale` about 240) where the joint solution jumps to another configuration. Every limit still holds. The fixed-seed test asserts "no whole-path slow-down" for every seed except those in `KNOWN_OPEN_WHOLE_PATH_SLOW_DOWN` (= [71]); the random property does not assert it.
6. **Out of the strategy by design:** moves under 1 mm (`kine::path::SMALL_MOVE_MM` changes the zones; under 0.01 mm the planner refuses a move in a chain). Arcs never have collinear or closer-than-0.1 mm points (circle point 30 to 150 mm off the chord). Only `Unreachable` / `NoInLimitSolution` (and a start pose without an in-limit solution) are rejected and counted; any other error fails the test. The share of out-of-reach cases is asserted to stay small.
7. **What the test does not tell apart.** Planning with every reorientation zone cut to the position zone passes too: the assertions are about limits, not where the tool turns (the zone semantics are covered by M3-c2's unit tests and SC-M3-11). The test bounds from above; it does not prove that the planner uses what it may (the joint-move property does check that a move not slowed down reaches its axis acceleration).

#### Motion scenarios through the app: SC-M3-10, SC-M3-11, SC-M3-12 (M3-c7)

No new assumption and no `// ASSUMPTION:`. The scenarios rest on what M3-c1, M3-c2 and M3-c3 recorded (A-M3-1, A-M3-2, A-M3-3, A-M3-4, A24) and on the zonedata, AccSet and MoveL pages the brief quotes (3HAC050917-001 rev AC: §3.102 pp. 1822-1826, AccSet pp. 27-28, MoveL p. 463). No source file of any crate changed; the scenarios drive `open`, `rapid.read`, `rapid.write`, `program.check` and `simulate`.
1. **Backup runs sample every 20 ms, not 4 ms** (`ImportedCell::job` runs with `sample_dt: 0.02`; a station run uses `ExecOptions::default()`, also 0.02 s). The brief's SC-M3-11 note "v100 gives samples 0.4 mm apart" therefore reads 2 mm apart; the 77 mm and 70 mm bounds keep their meaning (the first sample at 70 mm or nearer was at 68.5 mm).
2. **A backup run keeps its report too.** The brief says `app.last_sim` is station-only; in the code `AppAutomation::simulate_cell` also stores the backup run's `Simulation` there. The backup scenarios read the run log from it and the timing from `ImportedCell::insights`.
3. **SC-M3-10 compares more than the brief asks:** C's middle 80 % reaches 1000 mm/s within 1 % as A's does, both corners are fly-by points, B's middle runs below 990 mm/s, and the smallest |axis 5| inside B's span must be 0.5° or less (0.4255° here).
4. **SC-M3-12 runs three times, not twice** (without AccSet, with it, without it again). A backup run starts where the robot stands and leaves the robot at its end, so the brief's first two runs would start their `MoveJ` from different places; the extra first run puts the robot at the same place. Two more checks follow from it: the `MoveJ` before `AccSet` takes the same time in both runs, and the run after the AccSet run moves exactly as the run before it (settings back at their defaults when a run starts, AccSet p. 28). The brief's numbers are kept: the timed move 5.0 s to 5.2 s, the `\V` move at 300 mm/s within 1 % in the middle half, and the `\V` move longer after AccSet 50 (checked as 0.01 s to 0.03 s around the expected 0.02 s); the timed move must be longer after AccSet too.
5. **Routines go into the module `Seams`** of the sample, because `rapid.write` in a backup replaces an existing module and `main` calls `Seam_1`, which must stay.
6. **Moves use `tool0`**, so the TCP is the flange; targets are worked out in the robot's base frame and written in world coordinates through the cell's (and the station's) base pose.
7. **SC-M3-10: B's two ends are not in one configuration; the test checks the controller's rule instead.** On M3-c1's chain, passing the wrist singularity with one orientation turns axis 4 by 163.8° and axis 6 by 164.6° along B, so its ends lie in different cf4/cf6 quadrants. The test asserts the verified ConfL\On rule (3HAC050917-001 rev AC §1.55 pp. 160-161, §3.20 p. 1651, as `reach::confl_allows` applies it): cfx stays the same and axes 1, 4 and 6 turn less than 170° from B's start to its end. The virtual controller does not supervise the configuration of linear moves, so this is a check on the program, not something the run depends on.
- SC-M3-11 uses the tool-down orientation `[0, 0, 1, 0]` for P1 and P2, because the station writes its program with six decimals and that orientation is exact there. Small angles are read from the vector part of the relative quaternion, never with `DQuat::angle_between` (testing.md, "Tests that must agree on every platform").

#### Singularity reporting in the app: both Run tabs, `motion.singularities`, SC-M3-13 (M3-c8)

No new `// ASSUMPTION:` and no new domain fact. The distances and default limits are A-M3-6 (M3-c4, `kine::ik::SingularityLimits`); this package filters and words the minima the virtual controller reports.
1. **SC-M3-13's program puts a MoveJ before each MoveL.** The brief's four MoveLs follow one another, so the third would start where the near-wrist second ends, and M3-c4 found that such a move comes within 2° of the wrist singularity in its first millimetres. A joint move to each linear move's start keeps the four apart (joint moves are not reported). The far moves measure far (A: wrist 61.8°, shoulder 1200 mm, elbow 60.5°; C: wrist 87.7°, shoulder 1000 mm, elbow 72.1°).
2. **The shoulder minimum is asserted between 30 mm and 30.5 mm**, not at most 30 mm + 1e-6: the minimum is read from the run's samples (20 ms apart, at most 10 mm at v500); a sample 5 mm from the closest point reads sqrt(30² + 5²) = 30.41 mm. It read 30.011 mm.
3. **The near-shoulder line is built with the tool pointing down.** The wrist centre is placed at x = 30 mm, y = 0 at the first height from 1600 mm down (50 mm steps) where the arm reaches it with axis 5 and the elbow more than 10° from singular, and the 200 mm line runs along y, so its middle is its closest point to axis 1. With the tool down, a turn of axis 1 along the line is a spin about the tool axis, so axis 5 stays away from 0°.
4. **A station run's motions for the shared statistics.** A station run has no build that knows which instruction is a move. `imported::station_motions` takes every instruction that took time as a motion of one tool and marks it linear or circular when the virtual controller reported its closest approaches (`RunReport::closest` holds one entry per executed MoveL/MoveC, with the move's span). A program written in the RAPID tab that changes tools between back-to-back moves would show the tool change as a speed in the station's peak speed row (written in the function's doc comment). The station's statistics are computed in the robot's base frame.
5. **Wording.** Per-move rows and the limits in the window go through `i18n.rs` ("MoveL pM313B: wrist, A5 0.43° from 0° or 180°"; `CellText::NearLimits`); the command's rows use the engine's English (`LimitsAsTyped::text`); both come from the one function `singularities::near_singularities` at the same default limits.
6. **A station run keeps its own statistics** (`Simulation::path_stats`, a `OnceLock` inside the `Simulation`, filled the first time the Run tab draws), so a new or re-activated run can never show an earlier run's numbers. (A first version cached them in the window keyed on the run's cycle time and counts, which two different runs can share; fixed.) `Simulation` is built through `Simulation::new`. A backup's are computed once with its run (`RunInsights::path`).
7. **`PathStats::wrist` keeps its meaning** (smallest |axis 5| in MoveL/MoveC); `shoulder` and `elbow` use `ik::singularity_distance` on the same samples. Rows are highlighted under the default report limits (50 mm, 2°); axis 5 and the joint limits keep their 5° display threshold.
8. **Stale backup runs** are listed with " — the backup changed since this run; simulate again for current values" after the summary. A station run has no revision; the window drops it when the station changes, as before.
9. **The window check** uses `ui::testkit::Headless` (M2-a5), which gained `set_size` (a 4000-px-tall window lays the whole Run tab out), `show_run_tab` and `call` (a call with a multi-line value).
- `motion.singularities` is `CmdKind::Read`, `edits: false`; a negative, non-numeric or non-finite limit is refused naming the argument.

#### One BVH in station-model with box and nearest queries, cached on `Mesh` (M3-b1a)

No `// ASSUMPTION:`: no RAPID rule, RWS endpoint, robot datum or file format is used. Brief: [plan/m3-collision.md](plan/m3-collision.md); build rule from [plan/m2-perf.md](plan/m2-perf.md) section 2; decision D5.
1. One BVH in station-model, shared by picking and collisions (D5); AABB and nearest queries added by M3-b1a.
2. **Build rule as m2-perf section 2 specifies it:** centroid median split on the longest axis of the centroid bounds (`select_nth_unstable_by` with `f32::total_cmp`), a leaf at 4 triangles or fewer or at depth 48, iterative with an explicit stack, node boxes the exact `f32` min/max of their triangles' vertices. The tests check each property on the built tree (`check_structure`).
3. **`Mesh` equality and `Debug` ignore the cache.** `PartialEq` compares positions, triangles and outline; `Debug` prints what the derived impl printed before. Clones share a built tree (`Arc`). `append_transformed` resets the cache on success and leaves it on failure (the mesh is unchanged then). `scaled` goes through `Mesh::new`, so it starts with no tree; `with_outline` keeps the tree.
4. **Input a `Mesh` never has is left out, never a panic:** `Bvh::build` is public and takes raw slices, so a triangle that names a missing vertex or has a non-finite corner is left out, and so are triangles past index 2^31 - 1 (every index fits a `u32`). No triangles give an empty tree that answers every query with nothing.
5. **`for_each_near` follows the newer brief** (m3-collision: `for_each_near(start_best: f64, lower_bound: impl FnMut, visit: impl FnMut)`), not m2-perf's older shape. `best` becomes the value `visit` returns (not the minimum of it), which the ray-parity walk of M3-b1b needs (its visitor always returns `+inf`). A NaN bound never prunes. Settled by the lead (L23).
6. **`Node` stays private** (m2-perf shows a public `Node`); nothing outside the module needs it, and M2-b2's `ray_nearest` lives in the same module.
7. **Not in this package (M2-b2's, as both briefs say):** `ray_nearest` and the picking switch, the `bounds` and `edges` caches on `Mesh`, `Arc<Mesh>` in `Station` and `Station::mesh_arc`.

#### `kine::collide`: convex shapes, signed-volumes GJK, triangle meshes over the shared BVH (M3-b1b)

No RAPID rule, RWS endpoint, robot datum or file format is used; no crate added.
1. **Collision tolerances are OpenStation's choices** (`// ASSUMPTION:` at the constants in `kine/src/collide/gjk.rs` and `kine/src/collide/trimesh.rs`; the one collision assumption the brief asks for).
   - GJK: `EPS_TOL` = 1e-14, `EPS_REL` = 1e-6, at most 64 support evaluations (`MAX_ITERATIONS`). Source for the tests: Montanari, Petrinic, Barbieri, "Improving the GJK algorithm for faster and more reliable distance queries between convex objects", ACM TOG 36(3) 2017, p. 4, eq. 9 and 10, which gives only the usual range of eq. 9's tolerance ("within 10^-8 and machine precision"); the numbers are the brief's.
   - In millimetres: eq. 9 reports contact when `|v| <= 1e-7 x` the largest `|w|` of the simplex, so two shapes spread over 1 m count as touching below about 1e-4 mm, 100 times under the brief's contact tolerance of 0.01 mm.
   - Inside test: hits nearer than 1e-9 mm are the point on the surface (not counted); a ray within 1e-9 mm of a triangle edge is not trusted (both from the brief). Added: the same margin as a share of the triangle (1e-9 of a barycentric weight), a ray within a sine of 1e-12 of a triangle's plane counts as parallel (in the plane: not trusted; beside it: a miss), and four fixed cast directions.
   - `F32_PAD_MM` = 1e-3 mm at every f32/f64 crossing, from the brief.
2. **The sub-algorithm is the brief's generalisation of the paper, not the paper's pseudo-code** (brief Fact 16): every facet or edge whose sign test is not a strict match is searched, the one without the newest vertex included, and the nearest candidate wins. The formulas are derived from barycentric coordinates and checked by the oracle tests; the module comment warns against narrowing the loops (the S3D test fails when the facet without the newest vertex is left out).
3. **GJK starts from a one-vertex simplex**, the difference of the two shapes' `any_point`, with weight 1, so that an exit on the first support evaluation has witness points.
4. **`GjkResult::lower_bound` is not always within 1e-12 of `distance`.** It is on an eq. 10 exit. Very near contact (shapes 0.15 mm apart, 300 mm across) the walk can end on the duplicate-vertex exit a little earlier: the worst case in the test battery is 1.4e-9 relative. After the monotonicity guard or the iteration cap it can be lower still. It is always a valid lower bound. For M3-b2: step conservative advancement by `lower_bound` and do not assume the two bounds are equal.
5. **`TriMesh::distance_to` finds a triangle only when it is nearer than `upper`** (strictly; the brief writes "<= upper"). At exactly `upper` it returns `upper` with `MeshDistance::NO_TRIANGLE` and NaN witness points, so a caller that forgets to check `found()` cannot use them silently. A NaN `upper` means no limit; a negative one is taken as 0.
6. **Closed means every undirected edge, by vertex index, is used by exactly two triangles** (as the brief says). A triangle that names a vertex twice makes the mesh open. For M3-b3: a part whose triangles do not share their vertices counts as open, so a piece wholly inside it is not reported. The generated shapes (`Mesh::cuboid`, `Mesh::capped_cylinder`) share vertices; whether an imported part does depends on its importer and was not checked.
7. **The inside test gives up as "outside" when all four casts pass at an edge**; built on purpose in `contains_gives_up_as_outside_when_every_cast_is_unsure`. The directions are short binary fractions (exact in f32) near the corners of a tetrahedron, in place of the brief's example "(0.5773, 0.5774, 0.5775)", so a test can put mesh corners exactly on the rays. A point on the surface may come out either way; the in-contact rule pairs the test with a distance.
8. **Padding at the f32/f64 boundary.** The brief's 1e-3 mm is applied to query boxes and node boxes. The conversions are already safe without it (f32 widens to f64 exactly; narrowing rounds to the nearest f32, which never moves a value across an f32 it was on the right side of), so the broad-phase property test cannot be made to fail by removing the padding; it fails when the query box is shrunk by 1e-4 mm.
9. **`Aabb::inflate` takes a negative or NaN radius as 0**, so a box is never inside-out.
10. **`ConvexPolytope::from_mesh` takes every vertex of the mesh**, widened from f32. For the generated primitives this hull differs from the drawn mesh by rounding only (one distance moved by 6e-7 mm in a test).
11. **One test-only file beyond the brief's list:** `collide/testkit.rs` (`#[cfg(test)]`), the brute-force oracle shared by the GJK and mesh tests. It shares no code with GJK.
- **The band of the oracle comparison, where it differs from the brief's "1e-6 mm":** GJK reports contact below 1e-7 of the shapes' spread, so the brief's 1e-6 mm band is used with coordinates within ±2.5 mm; the same test runs every case scaled by 400 with the band scaled by 400, and the tests with poses use 4e-6 mm. Outside the band the answers must agree (apart: distance within 1e-9 mm times the scale; overlap: intersecting); inside it only the distance has to agree, within twice the band.
- **Public items added** (nothing changed or removed): `kine::collide::{Aabb, F32_PAD_MM, ConvexPolytope, Support, Placed, Tri, GjkResult, distance, TriMesh, MeshDistance}` and their methods, `gjk::{EPS_TOL, EPS_REL, MAX_ITERATIONS, iteration_cap_hits}`.

### M6: real controller communication

#### Mock RWS controller: digest, state machine, fixtures, failure injection (M6-b1)

Crate `controller-comms` only; no engine command, window or scenario (the app's E2E against the mock is M6-c2). Assumption names are the R-numbers of [plan/m6-rws.md](plan/m6-rws.md).

**Reference log** ([references.md](references.md) policy):
- *Application manual - Robot Web Services*, 3HAC050973-001 rev M (RobotWare 6.16), as quoted in the brief's Facts 3-42, 58, 61-65. Each route of the mock names its page in a doc comment; each fixture in `mock/fixtures.rs` names the page whose example document it follows. The fixtures match the example documents pinned in `xhtml.rs` (M6-a1a), with white space between tags left out and each value a placeholder.
- Fact 41 quotes only the class and property names of `jointtarget` and `baseframe`, not an example document; those two fixtures say so, follow the general pattern of the index page ("Representation"), and mark the rest `// ASSUMPTION:`. The same for the `;state` read of a signal (Fact 36).
- RFC 6455 sections 1.3, 4.2, 5.1, 5.2, 5.7 and 7.4.1 for the WebSocket handshake, framing, masking and close codes (the section 5.7 examples are a unit test, `frames_of_rfc6455_examples`). RFC 7616 section 3.4.1 for the server's side of the digest check.

**R12, the mock's values are invented:** the realm `validusers@robapi.abb` (R3), the cookie values and their `path=/` attribute, the controller name `OpenStation-Mock`, `ctrl-type` "Virtual Controller" (the manual's example says "Real Controller"), `rwversion` 6.10.0100 and `rwversionname` 6.10.01.00 (in the form of the documented 6.05.0047), the all-zero `sysid` and MAC address, `buildtag`, dates, and every `msg` text (each ends in "(mock)"). They prove that the client reads the documented shapes, nothing about a controller.

**R15, behaviour the manual does not document** ("OpenStation mock choice" in `mock/state.rs`; the tests that exercise them say they prove the mock's behaviour only):
- 503 for a third HTTP connection of one session, and for a second WebSocket of one session (the manual gives the limits, Fact 4, not the answer).
- 403 + `SYS_CTRL_E_MASTER_REJECT` for `loadmod` / `unloadmod` without rapid mastership.
- 400 + `SYS_CTRL_E_EXEC_STATE` for a start with the motors off; a start while running changes nothing (not even the `cycle` that `GET /rw/rapid/execution` reports); a run ends when the motors go off.
- Every run ends after `run_ms`, `cycle=forever` included; with `forever` the program pointer goes back to main's first line after its last one meanwhile, with `once` / `asis` it stays on the last line.
- 403 + `SYS_CTRL_E_MODE_REJECT` for the speed ratio and for `set-pp-routine` outside AUTO, and for a mastership request in manual mode before remote access is granted.
- 400 + `SYS_CTRL_E_RESOURCE_NOT_HELD` for releasing mastership the client does not hold; 403 + `SYS_CTRL_E_RESOURCE_HELD` for a second client's request for remote access; 400 + `SYS_CTRL_E_NO_SUCH_REQUEST` for a cancel with nothing to cancel; 403 for registering a local user; 400 + `SYS_CTRL_E_MAX_LIMIT_REACHED` for a third subscription group.
- Which documented task words the task shows when (`taskstate` linked; `excstate` ready / started / stopped); a `.sys` file loads as `SysMod`, any other as `ProgMod`; a program pointer that is not set has empty properties; a pending `exec` request reads `pending exec` (the manual lists `pending modify` only); the "empty initial event" of a pointer subscription is a pointer event with empty properties.
- An upload is 201 for a new file and 200 over an existing one (both documented success codes; which when is HTTP's meaning). `$home` and `$HOME` name the same folder (R5) in a file-service path and in a `modulepath` alike.
- In a subscription body every field named by a number is a resource and `N-p` its priority (the manual's sample has one resource).
- The mock answers `jointtarget` and `baseframe` for any mechanical unit name. A session does not expire after five minutes of inactivity (not modelled).

**Assumptions in code** (`// ASSUMPTION:`, all for the live controller checklist):
- **R6, subscription keep-alive** (`mock.rs`, `websocket`): the mock answers RFC 6455 ping control frames with pongs. The manual speaks of "a custom ping/pong protocol" of "messages" (Fact 15) without naming frames.
- **Panel event shape** (`mock/fixtures.rs`, `EVENT_PANEL`): `pnl-ctrlstate-ev`, `pnl-opmode-ev` and `pnl-speedratio-ev` carry a title, a self link to their resource and one property named like the resource. The class names are documented (RWPanelSubscriber.py) and RobotWare 7 shows `pnl-speedratio-ev` with `speedratio`; the other two property names and the title are by analogy (Fact 39).
- **Default page size of the signal list** (`mock/state.rs`, `SIGNALS_PAGE`): 200, the size of the manual's example link (`signals?start=200&limit=200`, Fact 63); no default is stated.
- **The RMMP poll while pending or granted** (`mock/state.rs`, `rmmp_poll`): `SYS_CTRL_S_PENDING` / "PENDING" and `SYS_CTRL_S_GRANTED` / "GRANTED". The codes are in the return code table (Fact 42); that the poll sends them, and the texts, are not documented (Fact 62, R14). The client reads the grant from `GET /users/rmmp`, as R14 says.
- **Signal value read** (`mock/fixtures.rs`, `SIGNAL_STATE`): `GET /rw/iosystem/signals/{network}/{unit}/{signal};state` "will return only the IO signal value" (Fact 36), but no document is printed. The mock answers the general pattern with one item of class `ios-signalstate`, titled with the signal's path, holding `lvalue` and `lstate`, by analogy with the event `ios-signalstate-ev`.
- **Joint target and base frame documents** (`JOINTTARGET`, `BASEFRAME`): Fact 41 gives only the class and property names; the `<title>` ("motionsystem"), the self link, an item without a title, and `eax_a`-`eax_f` fixed at 0 are guesses.
- **Event log query** (`mock/state.rs`, `elog_doc`): `elogseqnum=N` returns the messages after number N, newest first by default (as the page's example lists 5, 4, 3). The page names the parameters without saying what they do (Fact 38).

**Design decisions:**
- **The mock is plain data behind one lock.** `mock/state.rs` holds the whole state and answers a request as a function of the request and the time handed in; `mock.rs` is the server (listener, one thread per connection, keep-alive, WebSocket pump). The rules are unit-tested without sockets or waiting.
- **The mock checks the digest answer itself** (RFC 7616 MD5 with `qop=auth`, its own nonces only, the `uri` equal to the request target), so a client that signs wrongly is refused as a controller would refuse it.
- **The listener goes through `net::listen_loopback`** (127.0.0.1 only), so the gate of M6-a1b, and later netguard (D6), sees it. `MockOptions::gate` is the brief's fallback hook.
- **Nothing secret is kept.** The exchange log keeps the method, target, status and decoded form fields, never a header; `MockOptions`'s `Debug` masks the password.
- **Bounded:** 64 connections, 64 MiB request bodies, 100 KB form data (Fact 6), 4 096 queued events per subscription, 20 000 log lines, 256 live nonces, 64 KiB client WebSocket frames.
- **A connection is forgotten before it is closed**, so a client that sees the end and reconnects at once is not refused with the 503 for a second WebSocket.
- **Dropping the mock ends it**: the listener stops, every connection is shut, and every thread is joined.

**Deviations from the brief:**
1. `MockOptions` has no `dialect`, `backend` or `signal_unit` yet: `Dialect` came with M6-a2 (Rw6) and the RobotWare 7 routes come with M6-a4; the controller backend (D21) and its signal unit (R21) are M6-b2. `MockOptions` is built from `Default`, so those packages add fields without breaking callers. It has `rwversionname`, `ctrl_name`, `rmmp` and `gate` beside the brief's fields.
2. Additions beside the brief's `MockController` API, all used by the tests: `port`, `exchanges` (the log with connection numbers and form fields), `set_rmmp`, `speed_ratio`, `is_running`, `sessions`, `mastership_held`, `add_signal`, `signal`, `push_elog`, `set_joints`, `set_base_frame`; types `Exchange`, `ElogRow`, `RmmpState`.
3. `Fault` is `#[non_exhaustive]` so later packages can add faults.
4. `GET /rw/retcode?code=` (Fact 8) was left to M6-a2, which added it with an assumption for its shape (below).
5. Crate-internal visibility: `digest::{challenges, Challenge, Challenge::param, credential_bytes}` became `pub(crate)` so the mock reads a client's `Authorization` with the client's own parser. No public item changed.
6. Size: about 3 400 lines without tests against the brief's "about 900" (a doc comment naming the manual page per route, the WebSocket framing, the RMMP and run clocks, the bounds).
- **Notes for the next packages.** M6-a3: `RmmpScript::NeverAnswer` with opmode `MANR` holds a load in its RMMP wait, for `stop_now_while_load_waits_for_rmmp`; `Exchange::connection` shows that the stop came on a second connection; `Fault::DropWebSocket` drives `watch_falls_back_to_polling_when_ws_dropped`; a start ends after `run_ms` whatever its `cycle`, so `watch_gets_exec_running_then_stopped` (run_ms 400) sees "stopped" with the client's default start fields too. M6-b2: route the program and run state through the new `backend` in `mock/state.rs`.

#### Typed RWS 6 client with one test per endpoint and its failure messages (M6-a2)

Crate `controller-comms` only; no engine command, window or scenario (the app's commands and the E2E against the mock are M6-c).

**Reference log:**
- *Application manual - Robot Web Services*, 3HAC050973-001 rev M (RobotWare 6.16), as quoted in the brief's Facts 1-43 and 58-65. Each function of `Rws` and each path of `dialect.rs` names its page in a doc comment; `rw6_paths_are_the_manuals` pins every path letter for letter. The decoders are tested against the manual's example documents pinned in `xhtml.rs` (`decoders_read_the_manuals_examples`, `events_are_read_from_documents_and_fragments`).
- Fact 8, `/rw/retcode`: the brief quotes the two sentences about the service and no document. A look at the manual's index page ("Error handling") and its `common_return_codes` page on 2026-12-23 found no example of the answer either, so its shape is an assumption (below).

**Assumptions in code** (`// ASSUMPTION:`, all for the live controller checklist):
- **R2, mastership for start, resetpp and set-pp-routine** (`client.rs`, `with_mastership_if_asked`): they are sent without mastership; when the controller answers `SYS_CTRL_E_MASTER_REJECT` or `SYS_CTRL_E_RESOURCE_NOT_HELD` (the two codes of Fact 42 that say the caller does not hold it; the manual does not say which a controller sends here, if any), or 403 without any code, the client takes `rapid` mastership, sends the request once more and releases. Narrower than the brief's "on HTTP 403 or MASTER_REJECT": a 403 with another code (wrong mode, mastership held elsewhere) has its own reason and is reported as it is.
- **R5, upload content type and the home folder** (`dialect.rs`): `Content-Type: text/plain` for an upload; `$home` in a file path and `$HOME` in a module path, each as its own page writes it, taken to be the same folder.
- **R7, the WebSocket address** (`location_path`): only the path of the controller's `Location` is kept; events are fetched from the address the session was made with.
- **R9, registering before remote access** (`gain_remote_access`): the session registers as a remote user (`POST /users`, free text "OpenStation") once before its first request for remote access; a session the controller replaced (other cookies) registers again.
- **R14, how a grant is read** (`remote_access`): `privilege` of `GET /users/rmmp` decides: `modify` / `exec` held by this client is a grant, `pending ...` is open, `none` after a request is "denied or ran out". A privilege word OpenStation does not know is never a grant.
- **R17, a load that answers 204** (`upload_and_load`): the task's module list is read after the load and must show the module's name (compared without regard to case). It finds a module that was not loaded, not one that loaded with errors.
- **The `/rw/retcode` answer** (`ask_code`; the mock's `RETCODES`, `RETCODE`): an item that holds the code's number as the property `code` (or as its title) and its text as `description`. An answer of another shape is ignored, so a wrong guess costs the description and nothing else.
- **`userlevel` of set-pp-routine** (`pp_to_routine`): not sent. The page does not mark it Required and does not say what it does (its sample sends `userlevel=true`).
- **A pointer that is not set** (`read_pointer`): all of its places, module and routine empty or absent. The manual shows only a pointer that is set.
- **Panel events** (`events_of`): `pnl-ctrlstate-ev` and `pnl-opmode-ev` carry their value in a property named like their resource; only `pnl-speedratio-ev` is shown in the manual (Fact 39).
- **Several resources in one subscription** (`subscribe`): each under its own number N as `resources=N`, `N=<resource>`, `N-p=<priority>`; the manual's body has one.
- **`elogseqnum`** (`elog`): sent for "from message N on"; the client also filters and orders the answer itself, so the result does not depend on how a controller reads the parameter.
- **`motiontask`** (`TaskInfo::is_motion_task`): "TRUE", the example's value, marks a motion task (Fact 64 lists no values).
- **Sizes** (`MAX_FORM_BYTES`, `MAX_UPLOAD_BYTES`): the manual's "100KB" and "800MB" are read as 100 000 and 800 000 000 bytes, the smaller reading.

**Mock behaviour added** (each marked "OpenStation mock choice"; adds to R15):
- `GET /rw/retcode` and `GET /rw/retcode?code=`: the codes of the manual's table and those a test adds (`MockController::add_retcode`); 400 + `SYS_CTRL_E_INVALIDARG` for a code it does not know.
- `MockController::end_sessions`: ends every session as the controller does after five minutes without a request; from then on the cookies of an ended session are answered 503 (R19: the manual gives 503 for a missing cookie and does not say what a removed session's cookie gets).
- `Fault::ExecutionNeedsMastership`: start, resetpp and set-pp-routine answer 403 + `SYS_CTRL_E_MASTER_REJECT` without `rapid` mastership (for R2's test).
- `Fault::LoadDropsModule`: `loadmod` answers 204 and keeps nothing (for R17's test).
- `Fault::RefuseRelease`: a mastership release answers 403 + `SYS_CTRL_E_MODE_REJECT` and the mastership stays with its holder (Fact 33 lists 403 among the errors of request and release and not when it comes).

**Design decisions:**
- **Pace.** At least 50 ms from one request to the next (Fact 6), kept by a wrapper around the transport, so the two requests of a sign-in are paced too. **A stop is the exception: it goes out at once.**
- **`Rws::start` is the request as documented, without OpenStation's own checks** (automatic mode, motors on, speed cap). The brief places those in the controller adapter and the app (M6-a3, M6-c1a); `NotAllowed::ManualMode` and `MotorsOff` are still unused.
- **Remote access is kept after a load.** In manual mode the upload flow asks once; access this client already has is reused by the next module and ends with the session (Fact 65). Cancel, denial and the 120 s limit withdraw the request (`POST /users/rmmp?action=cancel`).
- **Mastership never outlives its use.** `MastershipGuard` releases when released, when dropped and when an error leaves through `?`. **A refused release is never the result:** in the upload flow what is reported is what became of the module (the load's error, then a module missing from the list, otherwise success); in the R2 retry it is the action's own result. A release the controller refuses is left to the end of the session, so a load or a start that worked never reads as failed (a caller told otherwise would send the module again). If the live check shows a controller that refuses a release, M6-a3 can carry it as a warning in its `LoadReport`; `upload_and_load` would then have to return it beside the success, which it does not do today.
- **Denial and timeout of remote access are `RwsError::Controller`** with the poll's code and status text. Their wording is OpenStation's: "The controller refused remote access in manual mode: it was denied on the FlexPendant, or nobody answered there in time (HTTP 200): ..." and "... nobody allowed it on the FlexPendant within 120 s (HTTP 200): ...".
- **A looked-up return code fills the description only** (`RwsError::Controller::name` is `&'static str`), so the message reads "code N: description".
- **A clock is handed in** (`Clock`, `Rws::connect_with_clock`): tests of the pace, the 20 s keep-alive and the 120 s wait take no time.
- **A failed connect logs out** when a session was made on the way (a controller allows few sessions per address). `Rws` has no `Drop` that talks to the network; `logout` is explicit.
- **A subscription whose answer cannot be read is ended again**, so it does not use up one of the client's two groups.
- **Event log:** a message without its number in the title is `RwsError::Protocol`, not skipped: without it "newer than N" cannot be told.
- **Signals keep their place as the controller wrote it** (`Signal::path`, the item's title); `SignalPath::parse` makes it an address of three parts. A signal whose title is not `network/unit/name` is listed but cannot be addressed (the manual documents only the three-part form).

**Deviations from the brief:**
1. Size: `client.rs` about 1 930 lines of code and 870 of doc comments before its tests, `dialect.rs` about 290 and 140, against the brief's "about 1 400". One package and one commit, with every endpoint's test.
2. `Config` has no `pin` and is built with `Config::new` (`#[non_exhaustive]`): the certificate pin belongs to the HTTPS session of M6-a4, which adds the field with its check.
3. `Dialect` has only `Rw6` (`#[non_exhaustive]`). An `https` transport is refused before any request. The guess for an address without a scheme (http, then https) needs two transports and is left to the owner of the transport factory (M6-a3's `Link`, M6-a4); `Address::parse`, `Dialect::for_scheme` and `Dialect::for_rwversion` are its parts.
4. Mock files changed (`mock.rs`, `mock/state.rs`, `mock/fixtures.rs`) beyond the brief's two files: the additions above, which M6-b1 had left to this package.
5. `xhtml.rs`: its test module and its `FIXTURES` list are `pub(crate)` (test builds only), so the client's decoders are tested against the same example documents.
6. `upload_and_load` takes the module's name beside the file (`ModuleLoad`): the R17 check and the refusal message need it, and the client does not read RAPID to find it. **`ModuleLoad::replace` is the caller's**, where the brief's upload flow (step 5) writes `loadmod replace=true`: the brief's own callers pass it (`RwsController::load_with` and `load_files` take `replace: bool`; `controller.load` has `replace`, default true). With `replace: false` and the module loaded, the controller's refusal is the result (the mock: 400 + `SYS_CTRL_E_INVALIDARG`), and the mastership is released.
7. `signals(start, limit)` returns one page with where the list goes on; `all_signals()` follows every `rel="next"` link.
8. `EventKind` and the event decoder (`events_of`, `decode_events`) live in `client.rs`, because `subscribe` returns the first values. `EventKind` is `#[non_exhaustive]`: M6-a3 adds the stream's own kinds.
9. `rmmp_poll` makes both requests of R14 (the poll, then `GET /users/rmmp`) and returns what they add up to.
10. Tests added beside the brief's list: `subscribe_and_unsubscribe`, and unit tests in `client.rs` and `dialect.rs`.
- **Notes for the next packages.** M6-a3: `Rws::session()` gives the cookies for the WebSocket handshake, `Subscription::ws_path` its path, `Dialect::ws_protocol()` its subprotocol, `decode_events` reads each message; `upload_and_load` takes the cancel flag; `Rws` is `Send`; the start checks and the Latin-1 encoding of module text are still to be written; `stop_now` on a second connection needs the session's cookies while the worker owns the `Session` (`Session` keeps its jar by value, so sharing it is a change in `digest.rs`); the brief's facts name no mechanical unit for `joints` / `base_frame`, so the caller supplies one. M6-a4: add `Dialect::Rw7`, `Config::pin`, and lift the `https` refusal. M6-b2: add `backend` and `signal_unit` to `MockOptions`; the client reads no `os-vtime` yet.

### M8: the assistant

#### Sign-in with a code: the device authorization grant (M8-3a3)

For the entry "M8 stage 3: sign-in flows". No `// ASSUMPTION:`: every protocol rule used is one the brief quotes (facts 6, 7 and 14 of [plan/m8-s3-oauth.md](plan/m8-s3-oauth.md); RFC 8628). The choices below are OpenStation's own and the code says so.
1. **The device flow** (`oauth/flow.rs`, `sign_in_device(&Ctx, &OAuth, &DeviceOpts, on)`), with the same `Ctx { transport, now, cancel }` as the browser flow.
   - Endpoints (`resolve_device`): `Endpoints::Fixed` needs its `device` endpoint (else a `Discovery` error "no device code endpoint is given for a sign-in with a code"), and the device and token endpoints must be `https://` or on this computer (`discovery::may_carry_secrets`, M8-3a2's rule). `Endpoints::Discover` reads `device_authorization_endpoint` from the published settings (RFC 8628 §4, fact 7); none is a `Discovery` error. The settings' PKCE method list is not checked: a code sign-in sends no PKCE.
   - The request (fact 6): a form `POST` with `client_id` and `scope` (space-joined, left out when empty), built through `oauth::request::form`, so it carries the netguard `SignIn` mark with every other sign-in request.
   - The answer (`parse_device_response`, fact 6): `device_code`, `user_code`, `verification_uri` and `expires_in` are required ("REQUIRED" in RFC 8628 §3.2); a 2xx answer without one is a `Server` error naming it. `verification_uri_complete`, `interval` and Entra's `message` (fact 14) are optional. An error answer is read like a token endpoint's (RFC 6749 §5.2), so `invalid_client` / `unauthorized_client` become `InvalidClient` and Entra's `what_to_do` names the "Allow public client flows" setting. The message is kept as one line of at most 500 characters (`flow::MESSAGE_MAX`, OpenStation's choice); `DeviceAuth`'s `Debug` hides the device code.
   - `Step::Device { user_code, verification_uri, complete, message, expires_in }` once, then `Step::Polling { left_s }` each time the whole seconds left change (RFC 8628 §3.3: the client "displays or otherwise communicates the "user_code" and the "verification_uri"").
   - Polling (fact 7): wait first, then poll with `grant_type=urn:ietf:params:oauth:grant-type:device_code` (`flow::DEVICE_GRANT`), `device_code` and `client_id`. The first wait is `max(interval or 5 s, opts.min_interval)` (§3.2: "If no value is provided, clients MUST use 5 as the default"). Waits run in 50 ms steps that look at Stop and at the code's end.
   - Answers (`poll_next`, facts 7 and 14): `authorization_pending` polls again; `slow_down` adds `opts.slow_down_step` (5 s) to the wait for this and every later poll; `access_denied` and Entra's `authorization_declined` stop with `Denied` (the server's description kept); `expired_token` stops with `Expired`; any other error code (Entra's `bad_verification_code` among them) stops with the error as it is ("If the client receives an error response with any other error code, it MUST stop polling"). A poll without an answer stops with `Network`. The code's lifetime (`expires_in`, capped at `flow::MOST_WAIT`) ending before the tokens come is `Expired`.
   - After the tokens: the browser flow's checks (one shared private `finish`): only bearer tokens (RFC 6749 §7.1), and when `openid` was asked and an identity token came, `jwt::check_claims` with the issuer, the client id and the clock but **no nonce** (none is sent; OpenID Connect Core §3.1.3.7 step 11 asks for one only "If a nonce value was sent"). Checking the identity token's claims after a code sign-in is OpenStation's choice: the account label is read from that token.
   - `Profile::ChatGpt` and `Profile::OpenRouterKey` are refused with `OAuthError::Local("this provider offers no sign-in with a code")`: the brief says no device flow is documented for either. Whether to offer "Sign in with a code" is the app's (M8-3a7).
   - `DeviceOpts { slow_down_step, min_interval }` with `Default` = 5 s and zero; only tests change it.
2. **The mock's device routes** (`oauth/mock.rs`). `POST /device` (refuses a client secret and an unknown client with `invalid_client`; answers a random `device_code`, `user_code` `WDJB-MJHT` (`mock::MOCK_USER_CODE`), `verification_uri` `<base>/device-page`, `verification_uri_complete` unless `device_complete` is false, `expires_in`, `interval: 0` and a `message`); the settings document names `device_authorization_endpoint` and the device grant type. The device grant on `POST /token`: unknown or spent device codes and another client get `invalid_grant`; polls are numbered from 0 per device code; polls listed in `device_slow_down_on` answer `slow_down`, polls below `device_pending` answer `authorization_pending`, then the tokens once. `MockFail::{DeviceExpired, DeviceDenied, DeviceDeclined, DeviceBadCode}`. Every request the mock sees carries its arrival time (`Seen::at`). The mock's `/token` refuses a client secret before it looks at the grant type.
- **Deviations from the brief:** `sign_in_device(cx: &Ctx, o, opts, on)` in place of loose parameters; `MockFail` gains `DeviceDeclined` and `DeviceBadCode`; `MockConfig` gains `device_expires_in` (default 900) and `device_complete` (default true); `device_slow_down_on` is a `Vec<u32>` (default empty) in place of the brief's `Option<u32>`, so a test can have the server answer `slow_down` twice and check that the steps add up; extra public items `flow::{DEVICE_GRANT, DEFAULT_INTERVAL, SLOW_DOWN_STEP, MESSAGE_MAX, DeviceAuth, parse_device_response, DeviceEnds, resolve_device, PollNext, poll_next}`, `mock::MOCK_USER_CODE`, re-exported `DeviceOpts`, `device_wait`, `sign_in_device`; `oauth::token::{text, seconds}` became `pub(crate)`; `Step` gains `Device` and `Polling`. The client-side expiry is tested with `expires_in: 0`; the expiry during a wait by the unit test `pauses_end_on_time_on_stop_and_at_the_codes_end`.

#### The RS256 signature of identity tokens, own RSA arithmetic, key-set fetch (M8-3a6)

For the entry "M8 stage 3: sign-in flows". No `// ASSUMPTION:`: every protocol rule used is quoted from its source in the code. The sources were read again on 2026-12-23: RFC 7515, 7517, 7518, 8017 and 9111 (text from rfc-editor.org); OpenAI's guide (`https://developers.openai.com/siwc/llms-full.txt`).
1. **D22 holds for Sign in with ChatGPT, so the check is built.** OpenAI's guide (the "Validate the ID token" paragraph of the open-source flow): "Verify its signature against OpenAI's published JWKS." On fetching the keys: "Fetch signing keys from the configured OpenAI JWKS endpoint (`https://auth.openai.com/.well-known/jwks.json`) and support key rotation. Never use a key URL supplied in the token." Microsoft Entra ID and generic OpenID Connect servers are not checked (D22: OpenID Connect Core §3.1.3.7 step 6 lets TLS validation stand in when the token comes straight from the token endpoint); the check exists and can be turned on for them later.
2. **No RSA crate** (ADR-013's "no RSA dependency" stays true for third-party code). `ai-core/src/oauth/rsa.rs` holds the arithmetic: whole numbers as 64-bit limbs, Montgomery multiplication, square-and-multiply; crate-private (`mod rsa`, `pub(crate)` items).
   - **Only public values pass through it** (a server's published key, a token's signature, the mock's published test key), so it is not constant time and does not have to be. **It must never be given a real private key**; the file says so at its top and on `sign_sha256`.
   - The check follows RFC 8017 §8.2.2 step by step: the signature has to be exactly k octets (k = the modulus's length); its number has to be below the modulus (§5.2.2); `m = s^e mod n`; then the encoded message this side builds itself (§9.2: `00 01 FF..FF 00 || T || H`, at least 8 `FF` octets, T the SHA-256 DigestInfo octets the RFC prints) is **compared whole** with the one in the signature. The padding of the signer's message is never read apart.
3. **Bounds on what a key set may cost** (each refusal a sentence that names what was wrong): the key set's text at most 1 MiB (`jwt::JWKS_MAX_BYTES` = `http::FETCH_LIMIT`; OpenAI's Go example reads at most `1<<20` too); at most 32 keys (`jwt::JWKS_MAX_KEYS`, OpenStation's limit; a longer list is refused, not cut); one key tried per token, never one after another; the modulus 2048 to 4096 bits (the lower bound is RFC 7518 §3.3, "A key of size 2048 bits or larger MUST be used with these algorithms"; the upper is OpenStation's), looked at before any arithmetic; the public exponent 65537 only (the brief's choice; RFC 7518 §6.3.1.2 writes it as "the three octets [1, 0, 1]"); an even modulus is refused.
4. **Which token is accepted** (`jwt::verify_rs256`, `jwt::verify_signature`): `alg` exactly `RS256` (RFC 7515 §4.1.1: case-sensitive, "MUST be present and MUST be understood and processed"); `none` and every other name refused before any key is asked for. A header with `crit` is refused (RFC 7515 §4.1.11). What is checked is the text as received up to the second period (RFC 7515 Appendix A.2.2), never encoded again. `jku`, `jwk` and `x5u` in a token's header are not read (OpenAI: "Never use a key URL supplied in the token").
5. **Which key is used:** the one the token names (`kid`, RFC 7517 §4.5). It has to be an RSA key (`kty`), and where the key says what it is for, that has to be this: `use` = `sig` (§4.2), `key_ops` with `verify` (§4.3), `alg` = `RS256` (§4.4). Keys of other types may share the name (§4.5 allows it); two RSA keys under one name are refused. A `kid` that is there but cannot be used is refused before any key is looked for: "the name of its key (kid) is empty" for `""`, "the name of its key (kid) is not text" for a number, a list or `null`. **OpenStation's choice:** a token that names no key is checked only against a key set of exactly one key (RFC 7515's own example token names none). OpenAI's examples refuse a token without `kid` outright; the difference weakens nothing, because the signature is still checked against the server's only published key.
6. **Fetching the keys** (`jwt::verify_signature(transport, jwks_uri, id_token, cancel)`): through `oauth::request::get`, like every other sign-in request (the request-builder scan test also lists `rsa.rs`). The address has to be `https://` or on this computer (`discovery::may_carry_secrets`). The token is read first, so one that is not RS256 costs no request. The keys are asked for once; when the token names a key the answer does not hold, once more with `Cache-Control: no-cache` (RFC 9111 §5.2.1.4: "the client prefers a stored response not be used to satisfy the request without successful validation on the origin server"), and never a third time. **OpenStation's choice:** the keys are not kept between sign-ins.
7. **The mock sign-in server signs its identity tokens** (`MockConfig::sign_id_token`, default true) with the RSA key RFC 7515 Appendix A.2 prints in full, private exponent included, under the name `mock-key-1` (`MOCK_KEY_ID`, or `MockConfig::key_id`), and publishes the public part at `GET /jwks.json`. Its settings document names `jwks_uri` and `id_token_signing_alg_values_supported`. `MockFail::BadSignature` changes the token's account after signing; `MockFail::StaleKeys` makes the first answer of `/jwks.json` name the key the old way.
- **Deviations from the brief:** the fetching check is its own function, `jwt::verify_signature`, beside the brief's `jwt::verify_rs256(token, jwks_json)`; constants `jwt::JWKS_MAX_BYTES` and `jwt::JWKS_MAX_KEYS`; `MockConfig` gains `key_id` and `MockFail` gains `StaleKeys` (for the brief's `wrong_kid_refetches_once`); new `MOCK_KEY_ID`, `MOCK_INTRUDER`, `MockAuth::jwks_uri()`. Because `sign_id_token` defaults to true, every identity token the mock issues is signed; the earlier flow tests read only its claims and pass unchanged. `flow.rs` is not touched: the call from the ChatGPT profile is M8-3a5's, which calls `jwt::verify_signature(cx.transport, <jwks address>, id_token, cx.cancel)` after `jwt::check_claims`, with the address from `Endpoints::Fixed { jwks }` or the settings' `jwks_uri`.

### Shared primitives

#### The `codec` crate (ENG-2a)

The crate decision is ADR-016 (below). Brief: [plan/eng-2.md](plan/eng-2.md); decision D11. No `// ASSUMPTION:`: every constant and rule is the replaced code's, with the standards it already cited (RFC 1321, RFC 3174, FIPS 180-4, RFC 2104, RFC 4231, RFC 4648, RFC 7636, RFC 1950 for Adler-32). The block-edge reference values of SHA-1 and SHA-256 were computed with .NET by the packages that wrote the copies (the comments say so); they are checks of the code, not facts.
1. **Difference list** (the brief's Decision 3), worked out from the copies before the code. The hashes and encoders were the same in output in every copy: SHA-256 (`ai-core/src/crypto.rs`, `controller-comms/src/hash.rs`, `mcp/src/sign.rs`; `codec` takes the `controller-comms` form, which pads only the last one or two blocks instead of copying the message), HMAC-SHA-256 (`ai-core`, `mcp`, word for word), SHA-1 (`ai-core`, `controller-comms`), MD5 (`controller-comms` only), CRC-32 (`ai-core`; the app's bit-at-a-time copy is ENG-2c's, and `codec` has `crc32_iter` for its chained input), hex (lowercase, two digits a byte), Base64 standard encoding, Base64url (`ai-core` only). **The standard Base64 decoders differed in two ways:** (1) padding: `controller-comms` required the text length to be a multiple of four; `ai-core` accepted the padding left out (`Zg`, `Zm9`) and, when present, required it to fill the last group; (2) unused bits of the last character: `controller-comms` refused them when not zero (`Zh==`, `Zm9=`); `ai-core` ignored them. Both refuse white space, characters outside the alphabet, more than two `=`, `=` in the middle, and a lone character in the last group.
2. **Two standard decoders.** The stricter `controller-comms` behaviour could not become the only one, because `ai-core`'s test `base64_round_trip_and_rfc4648_vectors` decodes text without padding. `decode` is strict (used by `controller-comms` as `hash::base64_decode`: the mock's WebSocket key check, Basic sign-in, the handshake test); `decode_lenient` keeps the `ai-core` rules (used as `crypto::b64_decode`). `decode_url` keeps the `ai-core` base64url rules. `decode_refuses_what_decode_lenient_forgives` and `standard_decoders_refuse_what_is_not_base64` pin each difference input by input. A new caller takes the strict one unless a protocol says otherwise (L25).
3. **Copies left outside this package's files**, found by a search for the tables' constants (ENG-2c takes them, L25): `mcp/src/b64.rs` (a third standard Base64 copy used by `mcp::sign::seal` / `open` and the MCP transports; its decoder is laxer than both above: it strips any number of trailing `=`, accepts a lone character and padding that does not fill the group; moving it means a third named decoder or a decision that the strict one is enough for every MCP caller), `backup/src/sha256.rs` (a fourth SHA-256 copy, public), `openstation-app/src/shot.rs` (`crc32`, `adler32`) and the Base64 test helper in `station-model/src/import.rs`.
4. **Deviations from the brief:**
   - `ai-core/src/crypto.rs` keeps one-line functions, not `pub(crate) use` re-exports (the brief's Decision 2 shows a `use`): `ai-core/src/lib.rs` puts `#[cfg_attr(not(test), expect(dead_code, ...))]` on `mod crypto` until the next sign-in packages call the remaining names, and unused `use` re-exports raise `unused_imports`, not `dead_code`, so the expectation would go unfulfilled and clippy with `-D warnings` would fail. The module has `#![cfg_attr(test, allow(dead_code, reason = ...))]` because its test build no longer calls `hmac_sha256` and `b64_encode` (their tests moved to `codec`). `controller-comms/src/hash.rs` uses `pub(crate) use` as the brief says.
   - `adler32` is in `codec::checksum` already; ENG-2c only switches the app over.
   - Protocol-level tests stay in the door modules (Decision 4): `ai-core` keeps `crc32_matches_the_published_event_stream_message` and `sha1_names_of_a_sign_in_cache` (split out of the old `sha1_known_values`); `controller-comms` keeps `ws_accept_rfc6455_sample`; `mcp` keeps both of its tests.
5. **Tests before and after:** `ai-core/src/crypto.rs` 13 → 2, `controller-comms/src/hash.rs` 8 → 1, `mcp/src/sign.rs` 2 → 2, `codec` 22 new: 23 before, 27 after, every assertion kept. Moved under their names: `sha256_fips_vectors`, `sha256_at_the_block_edges`, `hmac_sha256_rfc4231_vectors`, `sha1_at_the_block_edges`, `crc32_check_value`, `hex_is_two_lowercase_digits_a_byte`, `b64url_rfc4648_vectors`, `b64url_refuses_what_is_not_base64url`, `md5_rfc1321_vectors`, `md5_table_follows_the_sine_rule`, `padding_edges_give_distinct_digests`, `base64_rfc4648_vectors`; merged: `sha256_abc` into `sha256_fips_vectors`; `sha1_rfc3174_abc` and the standards part of `sha1_known_values` into `sha1_rfc3174_vectors`; the Base64 round trips into `round_trips_at_every_length` and `round_trips_from_every_start_byte_up_to_64`; the refusals into the two decoder tests above. New: `crc32_table_agrees_with_the_bitwise_rule`, `crc32_iter_equals_crc32_over_every_split`, `adler32_check_value`, `adler32_long_input_agrees_with_the_plain_rule`, `hex_equals_the_formatter_for_every_byte`, `round_trips_from_every_start_byte_up_to_64`.
6. **Nothing in `codec` is constant-time.** Today's comparisons of its outputs: `mcp/src/sign.rs` `open` compares the request state's MAC with an XOR fold over every byte (no early exit), the one comparison of a secret-derived value in shipped code, unchanged; the digest check of the mock RWS server (`param("response") == want`) and the PKCE challenge in the mock authorization server (`!=`) are test-only servers.

---

## ADR-016: `codec`, one crate for the shared primitives — 2026-12-23

Status: accepted (decision D11, approved by the user 2026-12-23). Built by package ENG-2a.

**Context.** Until D11 was decided, each package that needed a hash or an encoding wrote it as a private module: SHA-256 three times, SHA-1, hex and Base64 two or three times, HMAC-SHA-256 twice, CRC-32 twice. Every later package (request signing, the token store, the OmniCore client, the extension host) would have added another copy, and the copies had already drifted in what their Base64 decoders accept.

**Decision.** A workspace crate `crates/codec`: no dependencies, standard library only, no `unsafe`, `publish = false`. It holds `hash` (sha256, hmac_sha256, sha1, md5; one-shot), `checksum` (crc32, crc32_iter, adler32), `hex` (encode) and `base64` (encode, decode, decode_lenient, encode_url, decode_url); ENG-2b adds an HTTP/1.1 head and body reader. Every function is pinned by its standard's published vectors. Crates keep their private door modules (`ai-core::crypto`, `controller-comms::hash`) so call sites do not change; a package that needs one of these primitives takes it from `codec` and writes no new copy.

**What it refuses to hold.** Anything with a key pair (RSA stays in `ai-core/src/oauth/rsa.rs`, its one user, which must never meet a private key), random numbers, streaming hash types until a caller needs one, and anything needing a third-party crate. MD5 and SHA-1 are there only for protocols that name them (RWS 6 digest sign-in, the WebSocket handshake, file names other programs build with SHA-1); nothing is constant-time, so new code does not compare secret-derived outputs with `==` without a note.

**Consequences.** Two standard Base64 decoders exist on purpose (strict `decode` for the RWS client, `decode_lenient` for the sign-in code) because the replaced copies differed and their callers' tests rely on each behaviour; the difference list is in "Round 3 of the completion plan" above. `mcp/src/b64.rs`, `backup/src/sha256.rs`, the app's PNG checksums and a Base64 test helper in `station-model` are copies still to be moved (ENG-2c, lead note L25). The crate map gains one row (architecture.md). No new external dependency.

---

## Round 4 of the completion plan — 2026-12-23 (e)

Fifteen more packages of [completion-plan.md](completion-plan.md) were built, each checked and fixed, and integrated into `main` on 2026-12-23: M1-a3, M1-a7, M3-c6, M3-c10, M3-a2, M3-b2, M4-a1, M6-a3, M6-b2, M2-c5, M2-c7, REL-a3a, LIC-3, LIC-1, ENG-2b. (M3-c6, M4-a1, M1-a3, M6-a3 and M6-b2 were on `main` already at the end of round 3; their decisions are recorded here.) This entry holds their decisions, assumptions and sources as each package recorded them, and the lead's decisions taken at integration. One package carries a full ADR: ADR-017 (M4-a1, decision D3), below this entry. LIC-3's correction of ADR-005 is the entry after ADR-017.

**The lead's decisions at integration:**
- **M1 is complete: the fuzz box is ticked on CI evidence** (M1-a3, M1-a7). (a) Nightly run 51493109484 (started by hand): the stable fuzzer ran clean for 60 s on Linux, `rapid_fuzz: seed=8907229416494252845 secs=60.0 execs=54108 (902/s) jobs=2 corpus=1095 crashes=0 hangs=0 max_len=45579`, and on Windows, `rapid_fuzz: seed=16020676128681156869 secs=60.0 execs=44214 (737/s) jobs=2 corpus=1034 crashes=0 hangs=0 max_len=41968`; its cargo-fuzz job did not build (the repository pins the stable toolchain; fixed by asking for nightly in the two commands). (b) Run 51496045080: the cargo-fuzz targets built; `lex` ran clean ("Done 40251 runs in 61 second(s)"); LeakSanitizer stopped `parse` ("SUMMARY: AddressSanitizer: 17352 byte(s) leaked in 72 allocation(s)") and `roundtrip` ("34704 byte(s) leaked in 144 allocation(s)"): a real leak of about 1.9 KB on every parse call, which is M1-a7's subject. (c) Run 51505601905 (commit 5a434d5, with M1-a7's fix), job "cargo-fuzz rapid-core (ubuntu-latest)": success; `lex` "Done 33149 runs in 61 second(s)" (seed 1269796869), `parse` "Done 3976 runs in 61 second(s)" (seed 2470510040), `roundtrip` "Done 2410 runs in 61 second(s)" (seed 3834552991), each started from 114 seed files, under AddressSanitizer and LeakSanitizer. The box is ticked on (c) together with (a).
- **M1-a7's leak is a fix users notice** and is in the CHANGELOG under Fixed: every parse (each build of each module, each check in the editor) lost about 2 KB of memory until the program was closed.
- **The M3 limits box is ticked on M3-c10.** Its notes claim the box with no region left out, and the tests are in the code (`crates/kine/tests/motion_limits.rs`). The release soak lines below were run in the package's lane. **Lead note L24 is thereby closed**; round 3's entry still shows the box open (append-only).
- **The M3 golden box stays open** (M3-a2): it is ticked when the first CI run on Windows, Linux and macOS shows `golden_trajectories` green on all three (decision 2 of M3-a2 below says why). The lead ticks it by hand if that run is green.
- **M3-b2's finding stays visible:** conservative advancement gives up on rare slow approaches; those events are marked approximate and counted (2 of 300 battery cases), and "never late" holds for the events not marked approximate. The M3 collision box is closed through the app, by M3-b3 and M3-b4a.
- **LIC-3 is an experiment with a result, not a switch.** The workspace builds for `x86_64-pc-windows-gnullvm` with no Microsoft library linked, the app starts, the tests pass, and the optimized program is 32.1 MB against 27.2 MB (32 081 408 and 27 150 336 bytes). No default changed: the launchers, CI and every build still use `x86_64-pc-windows-msvc`. The switch waits for three answers from the user (an exception for the MinGW-w64 runtime's ZPL-2.1 licence, the 18 % larger program, debugging with DWARF symbols instead of PDB files) and for a frame-time comparison of the two optimized programs (completion-plan.md, "Still open for the user"). LIC-2 is not done and has not started.
- **LIC-1 read the real fuzz workspace at integration.** The lead fetched the fuzz workspace's crates so that `licence_rule.rs` judges `crates/rapid-core/fuzz/` with scope ci: 16 tests passed.
- **ENG-2b found a third HTTP/1.1 reader**, in `mcp/src/http.rs` (the local MCP server over HTTP). ENG-2c takes it, together with the copies lead note L25 lists.
- **M2-c7's NIST check runs only where the two files are present** (the git-ignored folder `e2e/external/`); in CI it prints "NIST check did not run", and that passing line is not evidence. The package found and fixed cone faces through the apex, and found torus fillets refined far beyond the tolerance, which the new package M2-c8 (running now) fixes. The question to the user about committing the two files stays open.
- **M6-a3 and M6-b2 are libraries.** Every statement about a real controller stays [UNVERIFIED]; no M6 box is ticked. M4-a1 and M3-c6 are in the virtual controller; M3-c6's end-to-end scenario is M3-c9's (not done).
- **CI since round 3:** run 8 (51496026919, commit 605c338) was green on all three systems: 1 750 tests passed on Windows, 1 745 on Linux, 1 745 on macOS, 0 failed, "smoke: window opened and closed cleanly" on each; `bench_gate` "mean=+6.05% lower_bound=+3.02% ... result=ok", `parse_budget` "median=15.05ms". That run holds every package of round 3, so round 3's "macOS [UNVERIFIED]" remarks are settled by it.
- **Rows added to packages.tsv since round 3:** M1-a7 (in this round) and M2-c8 (running).
- **Still asked of the user** (nothing waits for them, except the Windows switch, which waits for its three answers): the NIST sample files (M2-c7), the IRB 1200 specification and the IRC5 Compact (M2-d1), making the repository public (CI allowance), the Windows build without Microsoft libraries (LIC-3's three points), Linux packaging and installer names (unchanged).

**Plan decisions now implemented** ([plan/README.md](plan/README.md)):
- **D3** (I/O, wait, error and interrupt instructions stay in the virtual controller): M4-a1 builds `faults.rs` and `rapid_sys.rs` and writes the ADR (ADR-017).
- **D11** (shared primitives): ENG-2b adds `codec::http1` (the addendum to ADR-016 is under ENG-2b below).
- **D12** (fuzzing): the cargo-fuzz targets with `libfuzzer-sys`, in a workspace of their own, run only in CI (M1-a3).
- **D18** (golden files): kine's `compare_or_bless` helper and its first fixtures (M3-a2).
- **D21** (the mock backed by any `RobotController`): the mock part, M6-b2. The virtual controller behind the mock is M6-c2's.
- **D26** (fly-by on joint moves before the north-star golden files): M3-c6; mixed joint/linear corners stay stop points with a note.
- **L1** (CI files): M1-a3 created `.github/workflows/nightly.yml`; REL-a3c adds its rows in the matrix shape described below.
- **L20** (test-only edges): `station-model` → `fuzzkit` and `backup` → `fuzzkit` under `[dev-dependencies]` (REL-a3a); architecture.md lists them.
- **L21** (CI actions): M1-a3 uses no artifact upload (deviation below).

**Assumption ids.** As in rounds 1 to 3, the new assumptions keep the ids their `// ASSUMPTION:` comments use, so this log stays in step with the code: A-M3-12 and A-M3-16 (M3-c6); A-M4-U1, A-M4-U4, A-M4-U16, A-M4-U21 and A-M4-U22 (M4-a1: the brief's U-numbers with the prefix A-M4-, as M3 used A-M3-n); R6 for the WebSocket keep-alive (M6-a3) and R20, R21 (M6-b2) of [plan/m6-rws.md](plan/m6-rws.md); U1, U2, U3, U4 and U7 of [plan/m2-step.md](plan/m2-step.md) (M2-c5). Assumptions written without an id are named by their place in the code: `ELOG_DOMAIN` and `ELOG_LANG` in `watch.rs` (M6-a3); `shells_of_item`, `Graph::unplaced_occurrences` and the reading of mapped items (M2-c5); `through_apex` in `step/mod.rs` (M2-c7); `MAX_REFINED_TRIANGLES`, `MAX_COORD_MM` and the sparse glTF limit in `import.rs` (REL-a3a); `CONTACT_TOL_MM` in `collide/scene.rs` and the constants of `collide/sweep.rs` (M3-b2); `load` in `licence_rule.rs` (LIC-1). As before, plain A-numbers are left for a later change that renames code and log together.

**Earlier entries this round changes** (the entries above stay as written):
- **A18** is replaced, for corners between two joint moves, by A-M3-12 (M3-c6). What is left of A18: a zone between a joint move and a linear or circular move runs as a stop point (D26), with the note "note: a zone between a joint move and a linear or circular move runs as a stop point (OpenStation does not blend mixed corners)".
- **A19** has a new text (M4-a1): "Runtime faults that the errnum table names raise their `ERR_*` error and are handler-recoverable (M4-a1): division by zero (`/`, DIV, MOD) -> ERR_DIVZERO; DIV/MOD on non-integers -> ERR_NOTINTVAL; an array index below 1 or past the end -> ERR_OUTOFBND; an absent optional parameter, read or assigned -> ERR_NOTPRES; a function without RETURN -> ERR_FNCNORET; RAISE outside 1..90 and not booked -> ERR_ILLRAISE. Every other fault (unreachable targets, unsupported instructions, type errors, a non-integer array index) still ends the run, because no error constant documents it. The numbers are OpenStation's (A-M4-U1)." (`faults.rs`, `rapid_sys.rs`, the fault sites in `exec.rs`.)
- **A20** stays; it is now marked at `Engine::joint_move_time` in `virtual-controller/src/exec.rs` (it named `joint_motion_duration`).
- **A-M3-2** (the tool's angular acceleration stays within the reorientation planning acceleration) is now kept at near reversals too; the 150° of M3-c10 (`NEAR_REVERSAL_TURN` in `kine::path`) is OpenStation's own number.
- **A35**: its second retirement condition ("a part exported by a commercial CAD system ... imports watertight, outward and with its holes at the CAD's coordinates") is half met by the NIST check of M2-c7 (watertight and outward, run locally on 2026-12-23); the holes half stays open (no hole position was read off the NIST drawing).
- **ADR-005**: its sentence on the windows-gnu crash is corrected in the entry after ADR-017.
- **[plan/licences.md](plan/licences.md)** gained a section "Since the audit" with LIC-3's and LIC-1's corrections and M1-a3's CI-only crates.

### M1: RAPID toolchain

#### Nightly CI fuzzing: the stable-fuzz job and the cargo-fuzz targets (M1-a3)

Brief: [plan/m1-toolchain.md](plan/m1-toolchain.md), section M1-a3 and Approach 3. Built on M1-a2b. No `// ASSUMPTION:` was added; no RAPID, RWS or robot fact is used. Files: `.github/workflows/nightly.yml`; `crates/rapid-core/fuzz/` (`Cargo.toml`, `Cargo.lock`, `.gitignore`, `README.md`, `dict/rapid.dict`, `fuzz_targets/{common,lex,parse,roundtrip}.rs`); in rapid-core's tests the stage functions `oracle::run_lex` and `oracle::run_parse` (`run_one` now calls them, results unchanged), `dict::{libfuzzer_dictionary, libfuzzer_entry, LIBFUZZER_DICT}` and three tests in `tests/fuzz_smoke.rs`. No `src/` file, root `Cargo.toml`, root `Cargo.lock` or public item changed.

**Sources** (read 2026-12-23):
- libfuzzer-sys 0.4.13 `Cargo.toml` (https://raw.githubusercontent.com/rust-fuzz/libfuzzer/main/Cargo.toml): `edition = "2018"`, `license = "(MIT OR Apache-2.0) AND NCSA"`, `[dependencies] arbitrary = "1"`, `[build-dependencies] cc = { version = "1.0.83", features = ["parallel"] }`.
- libfuzzer-sys `src/lib.rs` (same repository): `initialize` installs a panic hook that runs the default hook and then `std::process::abort()`; `test_input_wrap` wraps the target in `catch_unwind` and calls `::std::process::abort()` on a panic; the target function is emitted with a plain `#[no_mangle]`.
- The libFuzzer dictionary format and flags (https://llvm.org/docs/LibFuzzer.html): "Lines starting with '#' and empty lines are ignored.", "Use \\ for backslash and \" for quotes.", "Use \xAB for hex values", "the name of the keyword followed by '=' may be omitted:"; `-max_total_time`, `-timeout` ("Timeout in seconds, default 1200. If an input takes longer than this timeout, the process is treated as a failure case."), `-dict`.
- cargo-fuzz (https://raw.githubusercontent.com/rust-fuzz/cargo-fuzz/main/src/options.rs, `options/run.rs`, `project.rs`): `BuildOptions` has no `--locked`; `run` takes `--fuzz-dir`, the target, corpus folders and libFuzzer arguments after `--`; a given `--fuzz-dir` is used as given, and the fuzz binary inherits the folder cargo-fuzz was started in. crates.io (https://crates.io/api/v1/crates/cargo-fuzz): newest version 0.13.2, `"license": "MIT OR Apache-2.0"`.
- Scheduled runs (release brief Fact 24, https://docs.github.com/en/actions/reference/workflows-and-actions/events-that-trigger-workflows): run on the latest commit of the default branch, may be delayed, and are switched off after 60 days without activity in a public repository (noted in the workflow's header).

1. **Dependency: libfuzzer-sys in `crates/rapid-core/fuzz/` only.** `libfuzzer-sys = "0.4"` (locked at 0.4.13), licence "(MIT OR Apache-2.0) AND NCSA", accepted by the user for fuzz targets that run only in CI. Used only by the fuzz workspace `crates/rapid-core/fuzz/` (`[workspace] members = ["."]`), which the root workspace (`members = ["crates/*"]`) does not reach: `cargo metadata --offline --format-version 1 --no-deps` at the root lists 14 packages and no fuzz package, the full root resolve has no libfuzzer-sys, and the root `Cargo.lock` holds no `libfuzzer-sys`, `arbitrary` or `rapid-core-fuzz` (checked by the package). Never shipped. Tool: cargo-fuzz 0.13.2 ("MIT OR Apache-2.0" on crates.io), installed in the CI job with `cargo install --locked`, pinned by version.
2. **The fuzz workspace's own `Cargo.lock`** is created with `cargo generate-lockfile` (index read, nothing built) and committed, so the nightly job builds a known set; the job checks it with `cargo fetch --locked`, because cargo-fuzz has no `--locked`. Its 29 packages: `rapid-core-fuzz` 0.0.0, `rapid-core` 0.0.1 and `program-ir` 0.0.1 (this project, "MIT OR Apache-2.0"), and 26 from crates.io, every one free for commercial use (licence fields read from the crates' own `Cargo.toml` in the local cargo registry where that exact version was there, otherwise from crates.io's API for that version): aho-corasick 1.1.5 (Unlicense OR MIT), allocator-api2 0.2.22, arbitrary 1.5.0, cc 1.15.0, cfg-if 1.0.5 (each MIT OR Apache-2.0), chumsky 0.14.2 (MIT), equivalent 1.0.3 (Apache-2.0 OR MIT), find-msvc-tools 0.1.18 (MIT OR Apache-2.0), foldhash 0.2.0 (Zlib), getrandom 0.4.4, hashbrown 0.16.1, jobserver 0.1.36, libc 0.2.192 (each MIT OR Apache-2.0), libfuzzer-sys 0.4.13 ((MIT OR Apache-2.0) AND NCSA, the approved exception, CI only), memchr 2.8.4 (Unlicense OR MIT), proc-macro2 1.0.107, quote 1.0.47 (MIT OR Apache-2.0), r-efi 7.2.0 (MIT OR Apache-2.0 OR LGPL-2.1-or-later; permissive side taken; UEFI targets only, as licences.md says for 5.3.0 / 6.0.0), regex-automata 0.4.19, regex-syntax 0.8.12, serde, serde_core and serde_derive 1.0.230, shlex 2.0.1, syn 3.0.10 (each MIT OR Apache-2.0), unicode-ident 1.0.27 ((MIT OR Apache-2.0) AND Unicode-3.0, the recorded Unicode-3.0 exception), unicode-segmentation 1.14.0 (MIT OR Apache-2.0). Versions differ from the root lock where crates.io has newer compatible releases (cc 1.15.0 here, 1.12.0 at the root; serde 1.0.230 here because the root's 1.0.229 is now yanked); the two workspaces are resolved separately.
3. **Deviations from the brief** (smallest change that keeps its intent):
   - **No artifact upload.** The brief uploads crash folders with `actions/upload-artifact`; lead note L21 allows only `actions/checkout@v7`, `dtolnay/rust-toolchain` and `actions/cache@v6`. On failure both jobs print every saved input in base64 (and `rapid_fuzz`'s `.txt` descriptions in full) into the job log, so a crash can be decoded and replayed from the log.
   - **One `fuzz` job per crate, the three targets in a loop**, not a matrix row per target: the nightly toolchain, `cargo install cargo-fuzz` and the instrumented build are paid once instead of three times (the repository draws on a monthly allowance). A failing target does not stop the next one; the job fails at the end. The matrix is `include:` rows of `crate`, `targets`, `seeds`, `dict`, `timeout` (libFuzzer's `-timeout` in seconds; rapid-core's row sets 1), so REL-a3c adds one row per crate in that shape without editing the steps (its station-model and backup rows set `timeout: 2`, as [plan/release.md](plan/release.md) H.5 says), instead of H.5's one row per (crate, target).
   - **Three distinct targets.** The brief has all three call `run_one`. Here `lex` checks `oracle::run_lex` (I1), `parse` `oracle::run_parse` (I1, I2, I3, I5) and `roundtrip` `oracle::run_one` (I1 to I6), so the lexer and parser targets spend their 60 s on the lexer and parser. `run_one` is `run_parse`'s front end plus the round trip and the task merge, with unchanged results (`oracle_stages_are_parts_of_the_whole`).
   - **Every input is checked for all three RobotWare targets** (any RobotWare, 6.10.01, 8.3) instead of choosing one per input, so a saved crash reproduces without knowing which target found it; the failure record names the target.
   - **Each input runs on a thread with a 64 MiB stack** (the size of rapid-core's parse threads and of `rapid_fuzz`'s workers): the oracle's helpers recurse once per nesting level on the caller's stack. There is still no `catch_unwind`: libfuzzer-sys's panic hook aborts on a panic in any thread (source above).
   - **`fuzz/Cargo.lock` is committed**, not ignored; `.gitignore` ignores `corpus/`, `artifacts/`, `coverage/`, `target/`.
   - **Absolute `--fuzz-dir` and `-dict=` paths** in the job (`$PWD/fuzz`, `$PWD/fuzz/dict/rapid.dict`), which removes the brief's open question about cargo-fuzz's working folder; the corpus is in `$RUNNER_TEMP`.
   - **More seeds:** the scratch corpus also takes `tests/corpus/fuzz/*.mod` and `tests/golden/*.mod`, the same set as the stable fuzzer's.
   - **The fuzz crate uses edition 2024** (rapid-core's), because the targets include `tests/fuzz/oracle.rs`. libfuzzer-sys emits a plain `#[no_mangle]`, which edition 2024 rejects when written directly; a local probe on the stable toolchain showed that a 2018-edition macro emitting it compiles inside an edition-2024 crate (the attribute keeps the macro's edition), while the same attribute written directly fails with "unsafe attribute used without unsafe".
   - **Extra CI steps:** `cargo fmt --manifest-path fuzz/Cargo.toml --check`, the lock-file check, a separate build step, `timeout-minutes` per job (30 and 45), and `concurrency`, so a run started by hand replaces one in progress.
- **The fix after the first nightly run** (lead): `rust-toolchain.toml` pins stable for every cargo call inside the checkout, so the two cargo-fuzz commands now ask for nightly (`cargo +nightly fuzz build`, `cargo +nightly fuzz run`).

#### The parser's grammar must not hold itself alive (M1-a7)

Brief: [plan/m1-toolchain.md](plan/m1-toolchain.md), section M1-a7 (added by the lead). No `// ASSUMPTION:` was added; no RAPID, RWS or robot fact is used. No public item, dependency, golden file, snapshot or corpus file changed.
- *Evidence.* Nightly run 51496045080 (the first with the cargo-fuzz targets built): `lex` "Done 40251 runs in 61 second(s)"; `parse` "ERROR: LeakSanitizer: detected memory leaks" and "SUMMARY: AddressSanitizer: 17352 byte(s) leaked in 72 allocation(s)"; `roundtrip` "SUMMARY: AddressSanitizer: 34704 byte(s) leaked in 144 allocation(s)". Eight allocation sites with nine objects each (libFuzzer ran the first input three times, three RobotWare targets each); the traces were not symbolized. 72 / 9 = 8 allocations per parse, about 1.9 KB.
- *Cause, confirmed in chumsky's source* (0.14.2, the version in `Cargo.lock`, `src/recursive.rs`). A recursive parser is `RecursiveInner::Owned(Rc<T>)` or `RecursiveInner::Unowned(rc::Weak<T>)`. `Recursive::declare()` makes an owned (strong) one, and every clone of it is strong too (`RecursiveInner::Owned(x) => RecursiveInner::Owned(x.clone())`); `define` stores the parser in that cell. `recursive(f)` instead hands `f` a weak handle (`Rc::new_cyclic`, `RecursiveInner::Unowned(rc.clone())`) and keeps the only strong one outside. (chumsky marks the enum `// TODO: Ensure that this doesn't produce leaks`.) In `parser.rs` the call-argument parser was declared before the expression grammar, a strong clone of it was used inside `recursive(|expr| …)` for function calls, and after the expression grammar it was defined as the argument list built over `expr`. The cycle: the declared cell holds the argument list, which holds the expression grammar's strong `Rc`, which holds the function-call parser, which holds a strong clone of the declared cell. No count reaches zero, so the whole grammar (built anew on every parse) was never freed.
- *Proof before the change.* `tests/parse_no_leak.rs` on the unchanged code: "1600 allocation(s) stayed alive over 200 more runs of parse, check and lowering (about 8 per run; one run left 8 behind)", the same eight per parse the sanitizer counted.
- *Fix.* The argument-list grammar is a private helper, `call_args_parser(ident, expr)`, built twice: inside `recursive(|expr| …)` over the weak handle (function calls) and after it over the finished expression grammar (procedure calls). No parser is declared and defined later any more. Both copies are the same grammar over the same expression parser, so the language accepted, the diagnostics and the spans are unchanged: every existing rapid-core test passes unchanged, and no golden file or snapshot was rewritten.
- *Guards.* `parse_no_leak.rs` counts live heap allocations with a counting global allocator; `parser_source_declares_no_recursive_parser` (in `tests/parser_properties.rs`) fails when `src/parser.rs` contains `Recursive::declare`.
- *`unsafe` in a test* ([conventions.md](conventions.md)). The counting allocator needs `unsafe` (`unsafe impl GlobalAlloc`, calls on to `std::alloc::System`). It is allowed in that one file only (`#![allow(unsafe_code)]` with its reason at the top), each block carries a `// SAFETY:` comment, and it is exercised by every run of that test. Nothing under `src/` gained `unsafe`.
- *Why the count is process-wide and the test sits alone in its binary.* The parser runs on a thread of its own (its large fixed stack), so a per-thread count would miss the grammar; a second test in the same binary would disturb a process-wide count. The source guard therefore lives in `parser_properties.rs`.
- *Cost.* Parse benchmark (local, other builds running): before `parse/module_5023_lines time: [22.990 ms 24.002 ms 25.205 ms]`; after `time: [24.055 ms 25.346 ms 26.556 ms]`, `change: [−1.6213% +3.3604% +8.5984%] (p = 0.20 > 0.05)` "No change in performance detected."; the gate: `bench_gate: parse/module_5023_lines mean=+3.36% lower_bound=-1.62% confidence=95% limit=+20% result=ok`. A first run after the change read `[27.663 ms 33.921 ms 44.430 ms]`, `change: [+19.804% +35.557% +54.633%]` with two outliers; the repeat run, with nothing changed in between, read +3.4 %, so the first is taken as noise from the other builds. The CI `bench` job is the measurement that counts.

### M2: 3D station

#### Assembly placements read and applied in station-model (M2-c5)

The part of the coming entry "STEP B-spline faces and assembly placements (ADR-010 follow-up)" that M2-c5 contributes (M2-c6 completes that entry). Library only (`station-model`: new `src/step/assembly.rs`, changes in `src/step/mod.rs` and `src/step/sample.rs`).

**Sources** (as quoted in [plan/m2-step.md](plan/m2-step.md), opened 2026-12-23): product structure attribute orders (Fact 19: `product`, `product_definition_formation`, `product_definition`, `product_definition_shape`, `shape_definition_representation`, `next_assembly_usage_occurrence`, `representation`); relationship attribute orders (Fact 20: `representation_relationship`, `..._with_transformation`, `item_defined_transformation`, `context_dependent_shape_representation`, `mapped_item`, `representation_map`); assembly roles, rep_1 = component, rep_2 = assembly, transform_item_1 in the component, transform_item_2 in the assembly (Fact 21, ISO/TS 10303-1345 F.2.3); the transformation derived from two items (Fact 22, ISO 10303-43 4.4.10); mapped items, origin in the mapped representation's context, target in the holding one's, same instance = identity (Fact 23, F.2.2); occurrences tied through the context-dependent shape representation, and the mapped-item layout with a shape representation of its own per occurrence (Fact 24); no meaning in the order of a plain relationship (Fact 25, ISO 10303-43 4.4.20 NOTE 5); `global_unit_assigned_context`, `global_uncertainty_assigned_context`, `uncertainty_measure_with_unit` (Fact 26); `cartesian_transformation_operator_3d` attribute order, used only by the test that writes one (Fact 27); RRWT WR1/WR2, every product's representation with a context of its own in the samples (Fact 31); item 1 = source, item 2 = target (Fact 32, ISO/TS 10303-1027).

**Assumptions** (each marked `ASSUMPTION` in the code):
- **U1** (`Placement::between`): T = M(target) * M(source)^-1, so R = R_t * R_s^T and t = o_t - R * o_s. Derived from Facts 21-23 and 32; no text opened prints the matrix. Not checked against an assembly from a commercial CAD system (none public, Fact 34). If the direction were the inverse, every turned part would land mirrored about its placement; the tests cannot tell, because the samples are written with the same reading.
- **U2** (`Graph::join`): a plain `SHAPE_REPRESENTATION_RELATIONSHIP` / `REPRESENTATION_RELATIONSHIP` ties two representations of one shape, in either order. Followed only when both use one context or contexts with the same length unit; never between two groups that are the two ends of a placement (a relationship with transformation or a mapped item), nor between groups that are each the shape of different product definitions (checked on the groups, so a chain of links cannot get round it). Narrowed beyond the brief: a complex relationship instance counts as plain only when its records are those two and nothing else.
- **U3** (`Graph::name_of`, `unique_name`): a part's name is its PRODUCT.name, else PRODUCT.id, else the occurrence's name, else its id, else the representation's name, else "Part"; repeated names get " 2", " 3" in the order the parts are met. `path` is the names of the assemblies a part sits in, outermost first. Notes name parts by the name before " 2" is added.
- **U7** (`Graph::placed`): a `CARTESIAN_TRANSFORMATION_OPERATOR_3D` as a transformation or as a mapping target is not applied (its derived base axes were not read); the part is shown in its assembly's coordinates with a note.
- **`shells_of_item`** (new): the shells of `MANIFOLD_SOLID_BREP`, `FACETED_BREP`, `BREP_WITH_VOIDS` and `SHELL_BASED_SURFACE_MODEL` are found among all their references, not by attribute position (those attribute orders were not opened); an `ORIENTED_CLOSED_SHELL` / `ORIENTED_OPEN_SHELL` among them stands for the shell it refers to, read as written.
- **`Graph::unplaced_occurrences`** (new): a placement tied to its occurrence (context-dependent shape representation, or the occurrence's own shape for a mapped item) counts for that occurrence; a placement tied to none counts for one occurrence (in id order) whose component it reaches. An occurrence nothing placed is shown at its assembly's origin with a note.
- **The reading of F.2.2** (new): a mapped item is followed when it is an item of a representation reached from a product's shape, or an item of a shape representation that is the shape of one of the current product's occurrences. Mapped items of other representations (draughting models) are never looked at. A mapped item whose mapped representation is in the same shape group as the representation holding it is a view of that shape, not a part, and is skipped.
- **OpenStation's choices** (new): a product definition is a `PRODUCT_DEFINITION` record or anything an occurrence names as relating or related; a shape definition is `PRODUCT_DEFINITION_SHAPE` or `PROPERTY_DEFINITION` (same attributes, Fact 19); a component reached through one representation also gets the other shape representations of its product definition at the same placement; nesting deeper than 32 levels is cut with a note of its own (the brief's number; the brief gives the "refers to itself" note for both cases, which would be wrong for a deep but sound assembly); at most 100 000 parts and sub-assemblies are entered in one file (`MAX_PLACED`: every use of a sub-assembly is walked again, so a few-KB file could otherwise describe 2^32 uses), the rest left out with a note; shells no part reaches are drawn as one more part "Unplaced shapes" at the file's own coordinates with the file-wide units and tolerance.
- **U4** (lead note for this package, `Graph::emit`): each shape is read with the stated distance uncertainty of the contexts of the representations that hold its shells (of several, the most lenient), no longer the loosest number of the whole file. When none of those contexts states one, the most lenient number stated by another representation of the same shape group counts, else the file's most lenient number, else the 0.01 mm floor. This closes the M2-c3 open point "the uncertainty of a context that holds no geometry widens the tolerance of the whole file". The part-size term of the tolerance is the spread of the shape's own points, no longer the spread of the whole file. A shape is keyed by its shells, units and the uncertainty used, so one shell set reached with two different stated accuracies is read twice. Files read without their product structure, and "Unplaced shapes", keep the file-wide numbers.

**Deviations from the brief:**
1. `CadPart::transformed` and `merge_parts` return `Result<CadPart, MeshError>`: building a `Mesh` can fail (a non-finite moved position, more vertices than a `u32` index), and a file the user opens must not panic. `CadPart::transformed` lives in `assembly.rs` beside `Placement`.
2. `context_units(ex, ctx)` returns `ContextUnits { mm, rad, uncertainty_mm }`, each an `Option`: a context can declare a length unit without an angle unit; the caller fills what is missing from the file-wide `units()`.
3. `CadAssembly` gains `mm_per_unit` (the root context's) and `into_part()`, which `read` uses: one instance at no placement returns that shape unchanged; otherwise every instance is moved and merged, with the note "N parts merged with their assembly placements" ("the part is shown at its assembly placement" for one). **For M2-c6:** the signature is `merge_parts(parts, notes, mm_per_unit) -> Result<CadPart, MeshError>`, because no part can tell the root context's units.
4. The file-wide "N different length units" / "no length unit" notes are emitted on the fallback path and also whenever a shape is read with the file-wide units.
5. `Writer::product(name)` now returns `Product { pd, pds }` as the brief says, writes the application contexts only with the file's first product, and the old behaviour is `Writer::part`; beside the brief's writers: `Writer::{brep, place, plate_part, plate_faces, mm_context_stating}`, `Component`, and `faces_of_plate`. `plate_step` writes the same text as before.
6. `assembly_step(layout)` takes `AssemblyLayout::{Placed, Mapped, Nested, MixedUnits}` and is public in `step::sample`; the other test files are written inside the tests.
7. Eight tests beyond the brief's list: `each_shape_reads_with_its_own_contexts_uncertainty`, `shape_stating_no_uncertainty_takes_its_groups_then_the_files`, `shape_spread_measures_the_shape_alone`, `shells_no_product_places_stay_visible_with_a_note`, `merge_parts_keeps_the_given_units`, `nesting_deeper_than_the_limit_is_cut_with_a_note`, `doubling_chain_is_capped_with_a_note` (17 levels each placing the next twice: 2^17 brackets from a file under 64 KB), `unreadable_placement_is_identity_with_a_note`.
8. The occurrence of a component with no shape in the file gets the note "X has no shape in this file; parts kept in other files are not read".
9. Size: `assembly.rs` is about 2 480 lines (about 1 630 of module code and documentation, 850 of tests) against the brief's 1 300, plus about 330 net lines in `sample.rs` and 130 in `mod.rs`.
- **Not done, and where it belongs:** the brief's "What stays out" table asks the `StepError::NoShapes` text to say when a file holds only tessellated shapes. It is in no package's file list and changes a public error's text; left for M2-c6 or a later package.
- **Public API:** additive only. New: `station_model::step::assembly` with `Placement` (`IDENTITY`, `is_identity`, `point`, `vector`, `compose`), `CadInstance`, `CadAssembly` (`into_part`), `read_assembly`, `merge_parts(parts, notes, mm_per_unit)`, `CadPart::transformed`; `station_model::step::sample::{AssemblyLayout, assembly_step}`. Callers of `step::read` (today `import.rs`) receive an assembly merged with its placements applied, and the note "the file is an assembly: its parts are shown in their own coordinates (assembly placements are not applied yet)" no longer appears.

#### Public NIST exporter files as regression evidence; cone faces through the apex (M2-c7)

Library only (`station-model`: new test module `src/step/nist.rs`, one fix in `src/step/mod.rs`). Built as the brief's **"without approval" variant** (Question 2 of the brief is open with the user): the two NIST files are not committed; they are read from the git-ignored folder `e2e/external/` (its committed `README.md` says where to fetch them), and the test returns early with a printed reason when they are absent. No `#[ignore]`. For the coming entry "STEP B-spline faces and assembly placements" and for A35 (above).

**Sources:**
- NIST, "MBE PMI validation and conformance testing", https://www.nist.gov/el/systems-integration-division-73400/mbe-pmi-validation-and-conformance-testing/download-free-cad (Fact 28 of the brief): "The test cases, CAD models, and STEP files can be used without any restrictions." and an acknowledgement is requested. Archive https://www.nist.gov/document/nist-pmi-step-files, fetched 2026-12-23: 13 976 599 bytes. Files used, from its folder `NIST-PMI-STEP-Files/AP203 geometry only/`: `nist_ftc_11_asme1_rb.stp` (7 634 bytes, SHA-256 A5ABFEA460499DC31BC812ACA68917948A117565FEA4F5A080E36EB32F39650D) and `nist_ctc_05_asme1_rd.stp` (326 817 bytes, SHA-256 5140B8F41FA1D0A069EA978E28C92A597F47220D0A11E667B79FF5F7C7243B86). The test checks the byte size (another revision or changed line ends is refused with a message), not the hash.
- Text scan of the two files (the counts the test asserts): ftc_11 has 6 `ADVANCED_FACE`s in one `CLOSED_SHELL`, two millimetre contexts; ctc_05 has 209, 208 in its `CLOSED_SHELL` and 1 in an `OPEN_SHELL` (a `SHELL_BASED_SURFACE_MODEL`), inch length unit. Its two `COMPOSITE_CURVE`s sit in the geometric set of a `GEOMETRICALLY_BOUNDED_SURFACE_SHAPE_REPRESENTATION`, not in any face boundary (the brief's open point: no named skip resulted).

**Assumption** (marked `ASSUMPTION` at `through_apex` in `step/mod.rs`): a loop on an analytic cone that passes through the apex as a vertex: its other points are unrolled in order from the one after the apex, and the apex becomes a stretch of the line v = apex from where the boundary arrives to where it leaves, so the polygon makes no turn round the axis. A loop point counts as the apex when it lies within the face's boundary tolerance (U4: at least 0.01 mm) of the apex computed from the surface. OpenStation's own reading of a boundary through a cone's tip, not a sentence of ISO 10303-42; checked by the synthetic half cones and seam cone and by the 3 such faces of NIST ctc_05. Only cones: a sphere face whose boundary passes through a pole is unchanged (no file seen has one).

**Deviations from the brief:**
1. The brief's test asks for "no `forced` notes". With the reader as M2-c3 left it, ctc_05 read with no skipped face but with the note "3 face(s) have degenerate boundaries" (faces #5135, #5187, #5239: half cones bounded by two lines to the tip and a half circle). The expectation was kept and the reader fixed instead: `through_apex` for loops through a cone's apex, and triangles with two corners at one exact 3D point are now left out on every surface, not only on B-spline surfaces (the triangle's other two sides are one segment, so the mesh stays closed without it). The shared stretch code moved out of `ParamSurface::pole_entries` into a free function `stretch` (no change for spline poles). The six plate hole styles have no such triangle before the change, so their meshes are unchanged (SC-M2-03's plate is one of them); in ctc_05 the change removes 360 zero-area triangles.
2. A synthetic test beyond the brief, `analytic_cone_boundary_through_its_apex_reads_cleanly`: the spline cone written as a `CONICAL_SURFACE`, tip written four ways (bare, vertex loop, seam line, two halves), as a solid and seen from inside. Without the fix it fails (bare: 36 open edges from kept zero-area triangles; seam: 113 open edges). It runs in CI, where the NIST files are absent.
3. "Every closed shell's mesh watertight": `step::read` merges ctc_05's open-shell face into the same mesh, which is then not closed. The test reads each `CLOSED_SHELL` on its own (its faces in id order, through `read_shape` with the file's units and tolerance) and checks that mesh, plus the merged read for skips, face count and unit, and every face of every shell for forced triangles, counted directly from each face's `FaceMesh::forced`, so rewording the note cannot silence the check.
4. The test helpers `assert_watertight` and `signed_volume` became `pub(super)`; the cone fixture `cone_with_tip_at` calls `cone_file(surface, ...)`, which takes the surface writer.
- **Found, not fixed (outside this package):** torus faces are refined far beyond the chord tolerance. In ftc_11 one ring-torus fillet (major 30 mm, minor 1.5 mm, face #175) becomes 65 842 triangles in 4.5 s (debug), the other (17.5 / 1.5, face #187) 42 050; the four other faces together 386. In ctc_05 the largest torus faces have 12 604 triangles each. Likely cause, not confirmed: a torus face bounded by two loops round the axis is unrolled along a cut line whose two copies are boundary edges the refinement never splits, yet they are longer in v than the torus's v step, so the edges next to them split again on every one of the 12 passes. The lead made it the package M2-c8 (running now).

### M3: kinematics and motion

#### Fly-by on joint moves: `plan_joint_chain` in kine and a joint queue in the virtual controller (M3-c6)

Brief: [plan/m3-tests-motion.md](plan/m3-tests-motion.md), section M3-c6 and Approach 8; decision D26. Files: `kine/src/motion.rs`, `kine/src/lib.rs` (one sentence), `virtual-controller/src/exec.rs`, `virtual-controller/src/lib.rs` (one sentence), `openstation-app/src/program.rs` (the doc comment of `ZONES` only). Source for the quotes: *Technical reference manual - RAPID Instructions, Functions and Data types*, 3HAC050917-001 rev AC, as quoted in the brief (facts 9, 14 and 17): "A fly-by point means that the programmed position is never attained. Instead, the direction of motion is changed before the position is reached" and "A corner path is generated as soon as the edge of the corner zone is reached" (p. 1822); `pzone_tcp`: "The size (the radius) of the TCP zone in mm" (p. 1826); `\T`: "If the robot cannot keep this speed during the whole movement ... the actual movement time will be larger than the programmed time" (p. 463). No RAPID keyword, RWS endpoint or robot datum was added.
- **A-M3-12 — ASSUMPTION: how a zone between two joint moves is rounded** (module comment of `kine/src/motion.rs`). The manual gives the zone's size, not the corner of a joint move.
  1. The corner starts where the TCP, on the move toward the point, comes within the zone radius of the point's TCP position, and ends where the TCP is that far away again on the move after it. Of several such places the one nearest the point counts (searched from the point outward, in steps of at most 0.5° of the axis that moves most, then by bisection).
  2. The radius is `pzone_tcp`, capped at half the TCP chord of each of the two moves (A26's rule applied to joint moves). A corner never takes more than half of a move measured in the joints, so the two corners of one move cannot overlap. Where the TCP is still inside the capped zone at the middle of a move, the corner starts or ends there; `JointChain::zone_used_mm` reports the radius.
  3. A radius below 0.05 mm after the cap is no zone: the point is a stop (the floor of the linear corner zones). **Not modelled:** the reorientation part of the zone (`zone_ori`, and the manual's rule that with almost no TCP movement the reorientation zone counts): a joint move that only turns the tool about its TCP has no corner.
  4. Inside the corner the axes follow a parabola: constant axis accelerations, within the axis planning accelerations (A25) times the acceleration setting, the smaller one when the two moves have different settings (A-M3-5). The corner meets both moves with their own axis speeds, so no axis speed jumps.
  5. **A corner is passed at one pace** (follows from 1 and 4). A parabola between two fixed points ties its entry speed to its exit speed: the brief's "matching both joint velocities" can only be met with one common pace. Of two moves that ask for different paces the slower sets the corner's; a controller may change speed inside the zone. Measured: v1000 into v100 over 1.3 m and 1.7 m with z200: the fast move takes 2.49 s where its speed data asks for 1.34 s; with z50 it takes 1.34 s.
  6. Verify against a controller (M6 traces). The RAPID Overview manual (3HAC050947-001, "Interpolation of corner paths") is not on file.
- **A-M3-16 (new) — ASSUMPTION: the time of a joint move in a chain** (module comment of `kine/src/motion.rs`; referenced at `Engine::joint_move_time`). The least time of a joint move is what its speed data asks for over the straight line between its end points (A20), or the `\T` time. In a chain of zoned joint moves that holds for each move, counted from the middle of the corner before it to the middle of the corner after it.
  - Consequence 1: a zone between joint moves that the speed data paces changes the path, not the time (a kine test and a virtual-controller test pin this). Time is saved only where the axes are the limit.
  - Consequence 2: a `\T` move between two fly-by points takes its time exactly (`timed_movej_in_a_chain_keeps_its_time`).
  - How it is built: the chain is planned at the axis limits first; a move that is to take longer is slowed in two steps (its corners no faster than its own mean pace, or both slowed by its own factor where it passed them faster; then its straight part holds the pace that makes it take its time). A move never runs faster than as a single move between two stops; when a corner it shares with a slower move costs it more, it takes longer than its time.
  - The other reading, not built: keep each move's cruise speed as between stops and let the zone save the ramps. A zoned move would then take less than "line over speed", that is, run above its programmed TCP speed on average (up to twice for short moves), and a `\T` move in a chain would take less than its time.
  - How a controller paces zoned joint moves is not in the manual pages on file. Verify against a controller (M6).
- **Not changed, on purpose:** `Engine::joint_move_time` measures the straight line and the turn at the flange, as before (A20 says "TCP chord"); a tool with a long offset is paced by its flange.
- **Deviations from the brief:**
  1. `plan_joint_chain(model, from, legs, tcp_offset, sample_dt)` has no chain-wide `accel_scale`; `JointLeg` has an `accel_scale` field (motion settings between zoned moves do not end a blend, and a new `AccSet` holds from the next move, A-M3-5).
  2. `JointChain::samples` is `Vec<LinearSample>`; `JointChain` has `stop_after` and `zone_used_mm` beyond the brief; `JointLeg::new(to)` makes a move at the axis limits that ends in a stop.
  3. "The end of the routine" is read as the end of the program: a `RETURN` and a call into the module do not play the queue (as for linear moves, A28), so a zone is flown across a routine boundary.
  4. A chain of joint moves shares one tool; another tool plays the queue first. The 50-move look-ahead holds for the joint queue too.
  5. A leg between two stops is exactly the `JointMove` of before, so programs without a zone between joint moves give the same trajectory, bit for bit. The start time of a joint move's mark is now "start of the chain" (it was "end minus duration"; the same number up to rounding in the last digit).
  6. The mixed-corner note is the brief's text. A zoned joint move that is the last of its chain gets no suffix in its log line, as a zoned linear move in that place gets none.
  7. `openstation-app/src/program.rs`: the doc comment of `ZONES` is corrected (comment only).
  8. The early refusal of a `\T` move the run's time limit cannot hold (M3-c3) counts the queued joint moves' least times, so three zoned moves timed to 250 s each are refused at the third without a 1 000 s chain being planned first.
- **Notes for later packages:** M3-c9 (SC-M3-15): "the first run's cycle time is shorter" holds only where the axes, not v1000, set the time; use moves with large wrist turns (verified postures in rad: `p1 = [0.0, 0.3, -0.2, 0.0, 0.5, 0.0]`, `p2 = [0.3, 0.3, -0.2, 1.4, -0.6, -1.2]`, `p3 = [0.3, 0.6, -0.5, -0.2, 0.7, 0.9]`, flange chords 497 mm and 370 mm; with z50 at p2 the closest approach is 15.6 mm and the run takes 1.549 s, with `fine` 1.588 s; at v200 the same time to 1e-9 s; a pure "axis 1 then axis 1" chain passes within 4 mm although it flies by). M3-a2 (golden `movej-flyby-z50`): call `plan_joint_chain(&model, &from, &[JointLeg { zone_mm: 50.0, ..JointLeg::new(via) }, JointLeg::new(to)], tool_translation, 0.01)`. M3-a3: second differences are valid only inside one stretch between stops. M4-c2: the joint queue is `Engine::pending_joints` with `flush_joints`; `flush_motion` plays both queues, and at most one holds moves. A possible follow-up, not asked for: a corner that changes pace inside the zone (gives up constant joint acceleration in the corner; needs its own decision).
- **Seen, not changed** (older, outside the brief): a joint move paced by its speed data is planned and sampled in full before the run's time limit is looked at; a speed of 0.001 mm/s over half a metre asks for some 10^8 samples first. An early refusal like the one for `\T` would close it; it needs its own decision on the message.

#### The tool's angular acceleration near a reversal (M3-c10)

Brief: [plan/m3-tests-motion.md](plan/m3-tests-motion.md), section M3-c10; lead note L24. Files: `kine/src/path.rs`, `kine/tests/motion_limits.rs`. No public item changed; `plan_path` keeps its signature. No RAPID rule, RWS endpoint or robot datum was added and no new `// ASSUMPTION:`: the change makes the planner keep its own model (A-M3-2). The one new number, the 150° of decision 3, is OpenStation's own choice (`NEAR_REVERSAL_TURN` in `kine::path`).
1. **What was wrong (measured first).** The planner reads how fast the tool turns per mm of path, and how fast that rate changes, from the tool's orientation at the two ends of each grid interval (0.5 mm on ordinary paths; at least 16 intervals inside a corner blend). At a fly-by point where the path turns nearly straight back the corner blend is short (chord `2 r cos(turn/2)`), and on that short way the reorientation zone still has to make up the turn of both zone edges, so the turning rate rises and falls steeply, most steeply at the zone's two edges. A zone edge lies inside one 0.5 mm interval of the move's body, and that interval's average hides it. In the two cases M3-a3 recorded, in the interval that holds the zone's edge: smallest case (173.1°, z5, v50; zone 1.72 mm): change of the rate 0.0429 (grid) against 0.0791 rad/mm² (blend), 1.84 times, rate 0.0114 against 0.0252 rad/mm; worst seen (175.0°, z10, v1500; zone 1.37 mm): 0.0603 against 0.1605 rad/mm² (2.66 times), rate 0.0245 against 0.0487 rad/mm. Inside the blend the grid and the blend's formula agree to six digits away from its two ends, so the defect is the interval at the zone's edge, not the corner itself, nor the number of grid steps in the zone (both zones hold 18 intervals).
2. **What was tried, and what was chosen** (largest angular acceleration over the whole path as a share of the planning value; before: 1.310 and 1.935). *Approach 1, the blend's own formula:* 0.989 and 1.000. *Approach 2, a finer grid* (tried as the whole grid at 0.1 mm and 0.05 mm): 0.998 and 1.000, 0.999 and 1.000. Approach 1 was built: exact instead of "fine enough", it leaves the grid, the joint checks and the sample seeds where they are, and it costs less. The turning rate and its change are worked out from the blend's cubic in the rotation vector (`OriBlend::turning_at`: the right Jacobian of the rotation group applied to the cubic's first derivative, and the derivative of that), read at both ends of each interval's part of the zone and in between at least every 1/32 of the zone (`OriBlend::steepest`). In the zone of a near reversal each interval takes the larger of the grid's reading and the formula's, for the rate and for its change, so a plan can only get slower.
3. **Where the rule applies: fly-by points turning by more than 150°** (the angle between the two moves' directions at the point). Deviation from the brief's wording ("in windows that span fewer than a set number of grid steps"): the lead note sets the boundary at "a fly-by point whose path turns by more than about 150 degrees", and a count of grid steps does not separate the cases. Measured with the grid alone on a z5 point (10 placements on the grid each, v50 and v200): at most 1.05 times the planning value at 165°, 1.18 at 170°, 1.33 at 173°, 1.58 at 176°. Over 19 911 fixed-seed paths nine were over 1.15 before, their sharpest turns between 167.3° and 178.3°; M3-a3's 40 000 random paths had them at 169.3° to 178.9°. 150° is the value M3-a3's test used for the region it left out. Not applied to every reorientation zone: the formula everywhere changes 4 331 of 4 983 fixed-seed paths (2 644 of them without any turn over 150°), and nothing in those paths was over the limit.
4. **The rate as well as its change.** The rate itself is low in the same interval and sets the cap from the programmed reorientation speed. With the predefined 500°/s it never bound; with a low programmed reorientation speed (0.2 rad/s on the 176° case) the tool turned at 1.038 to 1.039 times the programmed speed. With the largest rate from the formula it reads 1.000 (`a_near_reversal_keeps_the_reorientation_speed`).
5. **Must not change: the proof.** Every existing test of `kine` and `virtual-controller` passes with its assertions unchanged (132 kine unit tests, 10 of `ik_conf`, the tests of `motion_limits` other than the two rewritten; 119 + 4 + 7 of virtual-controller). One existing unit test's text was edited mechanically: `blend_meets_both_moves_with_their_rates` passes `0` for the new seventh argument of the private `OriBlend::new` (`junction`), which `q_at` does not use. Fixed-seed report lines for assertions 1 to 5 and 7 are identical before and after; the first line changes as it must (`271276 samples, 5456.4 s of path` before, `271286 samples, 5457.1 s` after; 32 of the 96 paths have a near reversal, 31 changed). Bit for bit on 20 000 fixed-seed paths (a temporary test hashed every sample): of 12 905 paths without a blended fly-by point over 150°, all identical; of 7 006 with one, 6 410 changed and 596 did not. `the_near_reversal_rule_leaves_other_paths_as_they_are` keeps this in the code (30°, 90°, 120°, 149° and a corner into an arc, with and without the rule; 151° differs). The 8 x 5 000 soak's lines for assertions 1 to 5 and 7 are the same before and after except two expected values (seed 3 reorientation speed 0.879762 → 0.879717; seed 7 stop points within 0.0299 mm → 0.0282 mm).
6. **How much slower.** No path got faster. Over the 6 410 changed paths: +25.2 s on 135 196.366 s (+0.019 %); per path +1.2 ms median, +4.4 ms at the 90th percentile, +9.3 ms at the 99th; the largest share +0.58 % (a 1.29 s path, +7.5 ms); the largest in seconds, +2.63 s, on a path the known-open whole-path slow-down already stretches to 6 848 s.
7. **Planning time.** The hairpin zig-zag of lead note L15 (200 moves of 40.3 mm, z10, v500, 199 fly-by points of 165.8°), release, best of 40, rule on against rule out of reach in one binary: 28.4 / 27.7 ms, 29.7 / 29.1, 28.9 / 28.0; per sample 6.1 to 6.4 µs against 6.0 to 6.3, inside L15's per-sample target (at most twice the old planner's 4.05 µs). With the tool turned 0.3 rad at every other point: 59.7 to 62.8 ms against 58.8 to 61.9 ms.
8. **The flag is gone, not `false`** (small deviation): `KNOWN_OPEN_SHORT_REORIENTATION_ZONE` is removed; `KNOWN_OPEN_MIN_TURN_DEG` became `NEAR_REVERSAL_MIN_TURN_DEG`, used only to report (every run prints how many fly-by points turn by more than 150° and the largest angular acceleration in their zones). The two reproduction tests are `near_reversal_reproduction_keeps_the_angular_acceleration` and `near_reversal_worst_seen_keeps_the_angular_acceleration`; each asserts the 1.15 bound over the whole path, that its point is still a blended near reversal, and all seven assertions. `KNOWN_OPEN_WHOLE_PATH_SLOW_DOWN` (seed 71, M3-c1's matter) is untouched.
9. **For the packages around it.** A program's trajectory changes only if it has a fly-by point between two `MoveL`/`MoveC` moves that turns by more than 150° and whose reorientation zone turns the tool; joint moves (M3-c6) are untouched. The tolerances hold on any system (the property bound is 1.15 where the planner reads 1.000).

#### Golden trajectory fixtures, blessed with `OPENSTATION_BLESS` (M3-a2)

Brief: [plan/m3-tests-motion.md](plan/m3-tests-motion.md), section M3-a2 and Approach 2; D18; L24 (blessed after M3-c10). Files: `kine/tests/golden_trajectories.rs`, `kine/tests/common/{mod,golden}.rs`, `kine/tests/golden/*.traj` (8). No source file, `Cargo.toml` or public item changed. No RAPID rule, RWS endpoint or robot datum was added and no `// ASSUMPTION:`. The data used is in the repository with its source: the reorientation speed 500°/s of every predefined `vN` speed data (3HAC050917-001 rev AC §3.75, `virtual_controller::sysdata`), the zone rows z50 (50 mm, 75 mm, 7.5°) and z20 (20 mm, 30 mm, 3°) (§3.102 p. 1825, `sysdata::ZONES`), and the IRB 4600-40/2.55 from the robot catalogue.
1. **The comparison and its tolerance (the brief's).** Per sample: the same line count, `|t - t_golden| <= 1e-9 s` (plus 1e-12 s for reading two decimal numbers back into binary), the TCP pose (forward kinematics of the joints, then the tool) within 0.01 mm and 0.01°, and the same `confdata` except where `|sin θ5| < 1e-6`. Header lines must be equal. The pose is compared, not the joint numbers.
2. **What difference between maths libraries the tolerance allows.** Windows (the MSVC runtime), Linux (glibc) and macOS each have their own `sin`, `cos`, `atan2`, `acos`, which need not round correctly, so results can differ in the last bit; `sqrt` and the four arithmetic operations are exact IEEE operations on all three. The tolerance lets a last-bit difference grow to 0.01 mm at the TCP, about 4e-6 of the robot's 2.55 m reach. Measured on the development PC, the nearest stand-in: the optimized build differs from the debug build in the last bits; blessed with `--release` and compared with the debug files, four cases are identical byte for byte, three differ only in the sign of a zero, and `blended-corner-z50` differs by up to 2.7e-9 rad in the joints over 40 samples (about 4e-6 mm at the TCP, at most 5e-5 mm), some 2 000 times inside the tolerance. The release build passes against the debug fixtures. What the three systems really do is shown by the first CI run; that is why the box waits for it.
3. **No fragile sample counts.** A stretch whose length lies within 1e-6 s of a whole number of sample steps is refused with a message (on every run, not only when blessing). The shortest last step among the eight cases is 1 ms (`fine-junction`).
4. **The cases keep clear of numerically delicate places.** Each Cartesian case must stop and fly by exactly where it intends (`plan.stop_after`), must not come within 2° of the wrist singularity, and must not be slowed as a whole by an axis limit; the joint fly-by must be flown with the whole z50 zone. Otherwise the test fails with the reason before any comparison.
5. **Inputs the brief left open** (all with the 200 mm tool along the flange normal; start joints of a Cartesian case by `ik::nearest_to_seed` next to `[0, 0.3, -0.2, 0, 0.6, 0]`): `movej-flyby-z50` with M3-c6's three postures; `movel-reorient` from (1250, -200, 1050) to (1250, 200, 1050) mm, tool down, turning 40° about (0.6, 0, 0.8) of the tool frame; `movec-quarter` centre (1200, 0, 1000) mm, -90° to 0° through -45°, tool down and spun 0.3 rad, turning with the circle; `blended-corner-z50` (1100, -350, 950) → (1500, -350, 950) → (1500, 150, 1150) → (1100, 150, 1150) mm, the tool turning 20° about world X on the middle line (the brief's "20° reorientation at the middle point" read for three lines with two corners); `blended-line-arc-z20` a line at v1000 into a quarter circle at v300 (centre (1300, -100, 1000), radius 300) and a line at v1000 to (1450, 300, 900) (the brief gives no speed); `fine-junction` (1200, -300, 900) → (1200, 100, 900) → (1500, 100, 1200) mm at v800 with a stop point between. A lone `JointMove` is sampled as `plan_joint_chain` samples a stretch between two stops.
6. **The helper** (`tests/common/golden.rs`, D18's shape for kine): `compare_or_bless`, `compare_or_bless_with` and `compare_or_bless_impl` (with `bless` as a parameter, so the self-tests never touch the environment), returning `Result<(), String>`; rapid-core's helper panics instead, and each crate keeps its own, as D18 says. The comparator sees every common line, so the message names the largest difference and the number of offending samples; messages are on one line.
- docs/testing.md names kine's bless command (added at integration).

#### Collision scene, matrix, contact time by conservative advancement, the scripted interference scene (M3-b2)

Brief: [plan/m3-collision.md](plan/m3-collision.md). Files: new `kine/src/collide/scene.rs`, `kine/src/collide/sweep.rs`, `kine/tests/collide_scene.rs`, `kine/examples/collide_bench.rs`; changed `collide/mod.rs`, `collide/trimesh.rs` (one new method), `collide/testkit.rs`, `lib.rs` (one sentence). Nothing in `path.rs`, `motion.rs`, `ik.rs` or the virtual controller; no crate added; no RAPID rule, RWS endpoint, robot datum or file format used. The brief asks for one collision assumption entry; points 1 to 3 belong to it (its A-number is left, as above).
1. **Tolerances and limits are OpenStation's choices** (`// ASSUMPTION:` at `CONTACT_TOL_MM` in `scene.rs` and at the constants of `sweep.rs`). From the brief: contact tolerance 0.01 mm, exit tolerance 1e-4 s, at most 200 events, 256 jumps of the advancement per pair and interval, then 64 sampling steps bisected to 1e-6 of the interval. Added: at most 8 stretches of one pair inside one interval, an exit bisection never finer than 1e-6 of the interval, a margin of 1e-6 mm in the box test and of 1e-9 mm on a box gap measured in a piece's own frame. A tolerance or clearance that is not a positive number is the default or none; the smallest contact tolerance used is 1e-6 mm.
2. **The motion checked is the straight line in joint space between two samples** (what playback shows). Contact times are exact for that motion, not for the controller's own path inside a sample.
3. **Default exclusions:** link k and link k+1, link 6 and the tool, and every other pair of robot bodies in contact at the all-zero pose by the in-contact rule with the 0.01 mm tolerance. A robot body against a part is never off by default. `CollisionScene::new` starts the matrix at these defaults; `scene.matrix = scene.default_matrix()` is the reset.
4. **Source of the method:** Zhang, Redon, Lee, Kim, "Continuous Collision Detection for Articulated Models using Taylor Models and Temporal Culling", SIGGRAPH 2007, section 3.4 (advance by distance over a motion bound) and section 6 (the bound for a link of a chain), as quoted in the brief's Facts 11 and 12. The lever table is the brief's formula; `scene.rs` states it and why it holds.
5. **A contact inside a clearance stretch is found by advancement** (new field `Event::t_contact`), not by the distance at samples (a tool through a wall between two samples would otherwise read as a near miss). `contact` is `t_contact.is_some()`, `t_contact` is never late in the same sense as `t_enter`; with no clearance `t_contact == t_enter`.
6. **The broad phase is a bound, not a swept box**: the gap between the boxes at the two ends and the most the pair can move give a lower bound of the distance over the interval (`interval_floor`). The brief's "no triangle in the swept box: skip" would skip a piece wholly inside a closed part. In the narrow phase the nearest-triangle search is cut off at what the remaining motion can reach.
7. **The last sample of a range is tested on its own** (no interval follows it).
8. **The same answer for a sample whoever asks:** every use of the in-contact rule goes through `contact_at` with the same arguments, and the joints at the ends of an interval are the samples bit for bit; that makes a chunked run equal to a single run (the tests compare whole reports with `==`).
9. **Chunks.** A chunk keeps every event that begins at its first sample and the earliest `max_events` of the others; the merge sorts by time and pair and keeps the earliest `max_events`. `Chunk` has `continued`, `truncated`, `intervals`, `invalid_intervals`, `ca_fallbacks` beyond the brief, `SweepReport` `invalid_intervals` and `ca_fallbacks`. A stopped chunk ends the report. **What a chunk cannot know** (`Chunk::continued`, type `Continued`): a stretch that has touched is not searched for a touch again; a chunk does not know whether its first sample's stretch touched in an earlier chunk, so it searches and keeps, for each event beginning at its first sample, the figures without that search; the merge takes them when the earlier event is a contact and the event's own figures when not. (A first merge dropped the mark whenever the earlier event was a contact; always taking the later event's mark gives the opposite error; the tests show both.)
10. **Exits.** `t_exit` is the clear end of the bisection. A pair back within the exit tolerance continues the same stretch; a later return is a new event.
11. **A ninth stretch of one pair in one interval is not followed**: the last event is marked approximate and counted.
12. **`ca_fallbacks`** counts how often advancement gave up and sampling took over, also when sampling found nothing (then nothing is marked, but a touch shorter than a sampling step could have been missed). A near miss whose search for a touch had to sample is marked approximate.
13. **Samples that are not a number** are skipped interval by interval and counted (`invalid_intervals`); `check_pose` returns nothing for such joints; no panic; nothing is assumed across such a sample. A stretch that lasts up to the last sample before it ends there (`t_exit` is then that sample's time, the one case in which the pair is not clear at `t_exit`). The virtual controller's samples are finite, so none of this is reached today.
14. **Bodies on link 0**: the brief's "the base is never paired with static bodies" applies to every body carried by link 0, and two bodies on link 0 are not paired with each other. The lever table is a row per moving body, so a scene may hold any number of bodies.
15. **`TriMesh::distance_to_placed`** (beside `distance_to`, same contract) also leaves out mesh parts further than the best distance from the piece's own box in the piece's frame; the bench's heavy scene took 34.0 s on one thread with `distance_to` and 5.0 s with this.
16. **Helpers beyond the brief:** `MovingBody::link`, `MovingBody::tool`, `Matrix::new`, `Matrix::reason`, `BodyKey::is_robot`, `CollisionScene::{model, base_world, moving, statics}`, `CONTACT_TOL_MM`. A link number above 6 is taken as 6.
- **Public items added** (nothing changed or removed): `kine::collide::{scene, sweep}` and, re-exported, `BodyKey`, `MovingBody`, `StaticBody`, `OffReason`, `Matrix`, `PairHit`, `CollisionScene`, `CONTACT_TOL_MM`, `Sample`, `SweepOptions`, `Event`, `Chunk`, `Continued`, `SweepReport`, `chunk_ranges`, `merge_chunks`; `TriMesh::distance_to_placed`.
- **What the method cannot do, measured.** Conservative advancement with the brief's motion bound is slow when a pair closes much more slowly than the bound allows: about (bound / real closing speed) x ln(start distance / tolerance) jumps. The bound adds up every joint's largest possible effect on any point, so it is far above the real closing speed when the wrist turns a lot while the tool creeps towards a part, or when a body slides along a surface. Above a ratio of about 30 the 256 jumps are used up, the rest of the interval is sampled, and the event is marked approximate (it can then be late if a touch shorter than a sampling step came first). The property test found such a case at once (pinned as `a_slow_approach_under_much_joint_motion_is_sampled_and_says_so`: 34 mm of approach under a bound of 1192 mm); in the fixed battery of 300 random cases 2 end that way (`ca_battery_is_mostly_exact_and_often_hits`: 298 exact); in the bench 0 times in 56 267 pair-intervals with no clearance and 2 in 62 662 with 5 mm, no approximate event; a body skimming 0.02 mm from a surface over a whole interval always ends that way (`cap_fallback_marks_the_event_approximate`). **"Never late" holds for every event that is not marked approximate**, and a report with `ca_fallbacks == 0` is a proof for the motion checked. A sharper method exists (a bound along the direction of the nearest points per convex pair, with a second-order term); it is not the brief's method and is not started. The window should show `approximate` and a non-zero `ca_fallbacks`.
- **`ca_is_never_late` was made able to fail:** with one box on the tool (a loose bound, 3.5 m per radian of axis 1 against a real lever of 1.9 m) the test still passed with every jump doubled; it now also draws a cube on link 1 whose bound is tight (1010.1 against 1010.05 mm per radian).
- **Performance against the brief's targets** (estimates, not yet budgets; the brief's question 4 asks the user whether they go into quality.md), optimized, other builds running, in the package's lane: full check of a 300 s run against 10 parts of 195 200 triangles on 12 threads 0.84 to 1.29 s with no clearance and 1.27 to 1.84 s with 5 mm (target 1.5 s; the heavy scene ploughs the arm through plates for most of the run), 0.07 s with the parts out of reach; one pose 0.15 ms (target 1 ms); triangle tree for 195 200 triangles 45.8 ms (target 100 ms).
- **Notes for M3-b3:** the base is `MovingBody::link(0, pieces)`, links `MovingBody::link(k, ...)` from `shell_pieces`, the tool `MovingBody::tool(&model, &pieces_in_the_flange_frame)`; a run is `&[kine::collide::Sample]`; `chunk_ranges`, `scene.sweep_range` per range on `jobs::par_map`, `merge_chunks(chunks, max_events)` with the chunks as returned; the collision time is `t_contact`; show `approximate`, `ca_fallbacks` and `invalid_intervals`; `scene.matrix` starts at the defaults and the user's overrides go through `matrix.set`.

### M4: virtual controller

#### Error model: the ERR table, faults a handler can catch, the retry limit, TPWrite format (M4-a1)

The ADR is ADR-017 (below). Brief: [plan/m4-signals-interrupts.md](plan/m4-signals-interrupts.md), section M4-a1, Approaches A and E; D2 and D3. Files: new `virtual-controller/src/faults.rs`, `rapid_sys.rs`, `tests/error_model.rs`; changed `exec.rs`, `lib.rs`; `openstation-app/src/imported.rs` (one line: the `ExecOptions` literal ends in `..ExecOptions::default()`). Sources (as quoted in the brief, facts 13-16, 30, 33, 40): *Technical reference manual - RAPID Instructions, Functions and Data types*, 3HAC050917-001 rev AC ("Instr"), *Technical reference manual - RAPID kernel*, 3HAC050946-001 rev L ("Kernel"), *Technical reference manual - System parameters*, 3HAC050948-001 rev AD ("SysPar"). No RWS endpoint or robot datum was added. A19's new text is above.
- **A-M4-U1 — ASSUMPTION: the numbers of the ERR_* constants and of BookErrNo** (`ERR_TABLE`, `FIRST_BOOKED_ERRNO` in `rapid_sys.rs`; the -1 check in `Engine::exec_bookerrno`). ABB's numeric values are in no manual on file (Instr pp. 1665-1672 give names and causes only; Kernel p. 137 likewise). OpenStation numbers the 182 names of Instr pp. 1665-1672 in the manual's order 1001..1182 and `ERR_MAXINTVAL` (Kernel p. 137) 1183, written out literally. `LONG_JMP_ALL_ERR` gets no number: it is a filter word (Kernel p. 101); reading it is an honest "not supported yet" error. `BookErrNo` books 20001, 20002, ... in execution order per run (Instr p. 51 says only that the variable must start at -1); a variable that does not hold -1 stops the run with "BookErrNo needs an errnum variable that holds -1 (it holds N); declare it as VAR errnum name := -1". A program that compares `ERRNO` with a name behaves as on a controller; one that prints or stores the number sees OpenStation's. Verify: read the values from a controller (M6) or a RobotStudio VC's event log, then replace the table.
- **A-M4-U4 — ASSUMPTION: when the system retry counter resets** (`retried_pc` in `Engine::run_routine`; the module comment of `exec.rs`). Instr p. 620: "For every RETRY made from an error handler an internal system counter will check that the maximum number of retries ... isn't exceeded. Executing the instruction ResetRetryCount will reset the counter"; "The internal system retry counter is reset before trying the next instruction (even if this is done by the system at TRYNEXT)". Instr p. 624: "If the maximum number of retries (4 retries) is exceeded then the program execution stops with an error message"; errnum table p. 1667: ERR_EXCRTYMAX "Maximum number of retries exceeded. RAISE or TRYNEXT can be used to handle this error." OpenStation's reading: (1) one counter per run (`Engine::retries`), starting at 0; (2) it resets when execution moves past the instruction that failed (the retried instruction completes, TRYNEXT, a RETURN from the handler) and at `ResetRetryCount`, else a loop that retries once per pass would stop after four passes; (3) a RETRY at the limit does not run the instruction again: the failed instruction raises ERR_EXCRTYMAX, looked up like any error; a RETRY while handling ERR_EXCRTYMAX, or the handler falling off its end, stops the run ("more than 4 RETRYs (ERR_EXCRTYMAX): the system error handler stops execution"); (4) the limit is `ExecOptions::max_retries`, default 4 (Instr p. 624); on a controller it is the General RAPID parameter `NoOfRetry` (SysPar p. 156, 0 to 1000; no default printed there), not read from a backup; (5) long jumps (which per Kernel p. 101 do not reset the counter) are not modelled. Verify on a controller.
- **A-M4-U16 — ASSUMPTION: RETRY after a RAISE in the same routine** (the `Step::Retry` arm of `Engine::run_routine`). Instr p. 624: "If the error was created using a RAISE instruction then program execution cannot be restarted with a RETRY instruction. Then the instruction TRYNEXT should be used." What happens if a program does it anyway is not stated. OpenStation runs the `RAISE` again, so the handler is entered again until the retry limit raises ERR_EXCRTYMAX (`retry_of_a_raise_in_the_same_routine_reaches_the_retry_limit`). A RETRY in a caller after the error was passed up re-executes the call and is legal (Kernel p. 100 example; `retry_in_the_caller_after_a_propagated_raise_reexecutes_the_call`). Verify on a controller.
- **A-M4-U21 (new) — ASSUMPTION: the TPWrite number format beyond the manual's rule** (`fmt_rapid_num` in `rapid_sys.rs`). Instr p. 885: "The value is converted to a string with standard RAPID format. This means, in principle, 6 significant digits. If the decimal part is less than 0.000005 or greater than 0.999995 then the number is rounded to an integer." OpenStation prints without an exponent, drops trailing zeros after the point, prints a number with six or more integer digits and a decimal part rounded to an integer, and rounds half away from zero on the shortest decimal text of the number (`1234.125` prints "1234.13", `123456.5` prints "123457"). How a controller rounds a tie is not stated. Only `\Num` uses this format; `\Dnum`, `\Bool`, `\Pos` and `\Orient` are printed as before, now without the space.
- **A-M4-U22 (new) — ASSUMPTION: where ERR_FNCNORET is raised** (`Engine::eval`, `ExprIr::CallFunction`): at the call, in the caller, where the missing value is needed; the function's own handler does not see it. The manual does not say whose handler sees it. Verify on a controller.
- **Kept as they were:** A22 (copy-in/copy-out; not observable through this package), A30, A34.
- **Deviations from the brief:**
  1. `rapid_sys.rs` holds the RAPID names, the table, the lookups, the formats and the messages and log lines of the four system procedures; their bodies are `Engine` methods in `exec.rs` (`Engine::call_sys_proc`, `Engine::exec_bookerrno`), because `Engine` is private to `exec.rs`. `exec.rs` asks `rapid_sys::sys_proc(name)` and takes every text from `rapid_sys`. Making `Engine` crate-visible is M4-c2's restructuring; the bodies can move then.
  2. The message of an unhandled fault names the constant and what it means: "unhandled error ERR_DIVZERO (division by zero)". One existing test's expected text is updated (`logic_keeps_a_joint_corner_and_a_signal_stops_it`). The descriptions (`rapid_sys::fault_text`) follow the errnum table's causes.
  3. A non-integer array index stays a fatal error ("array index must be a positive integer, got 1.5"); only an index below 1 or past the end raises ERR_OUTOFBND (no constant is documented for a non-integer index).
  4. A projection step that is a record component out of range stays fatal; only array indices raise ERR_OUTOFBND.
  5. A RAISE with a number inside a handler has its own message ("RAISE with an error number (6) inside the error handler of sub: such a RAISE must not appear in an error handler; the system error handler stops execution", Kernel p. 74); when that RAISE itself fails, the message names the failure. Every other error in a handler: "error ERR_DIVZERO (division by zero) inside the error handler of main reached the system error handler (an error in an error handler cannot be recovered)" (Kernel p. 98).
  6. `ResetRetryCount` and `BookErrNo` flush the motion queue like every other external procedure (A28's rule).
  7. `Fault::ALL` is added for the reverse lookup; `faults` is a public module, `rapid_sys` a private one.
  8. An integration test from RAPID text (`tests/error_model.rs`, seven tests) proves that the declarations, `BookErrNo`, `ResetRetryCount`, `ERROR (ERR_..., ...)`, `RAISE ERR_MINE`, `ELSEIF ERRNO = ...` and `TPWrite "..."\Num:=...` arrive from the frontend in the shape the engine reads.
  9. **TRYNEXT after an error in a condition stops the run.** Lowering turns `IF`/`ELSEIF`/`WHILE`/`FOR`/`TEST` into a `JumpIfNot` followed by the body, and `FOR`/`TEST` into compiler slots set first, so "the next instruction" after a failed condition is the first of a branch whose condition was never true. Where a controller continues then is not documented, and no statement-end marker can be derived without an IR change, so `run_routine` refuses with `rapid_sys::TRYNEXT_IN_CONDITION` when the failed instruction is a `JumpIfNot` or a write to a `LoopCounter`/`Temp` slot (`is_compound_head`). `RETRY` of the condition is unchanged.
  10. `errnum` and `dionum` default to 0 (`rapid_sys::num_alias`, used by `Engine::default_for_named`); `intnum` is left to M4-b1a.
  11. An assignment to a whole optional parameter that was not passed raises ERR_NOTPRES (before, `opt := 5` made it present).
- **Notes for later packages:** M4-c2: the retry counter is `Engine::retries` (engine level), the booked-number counter `Engine::next_booked`; the per-routine state the machine's `Activation` must carry is `in_handler`, `failed_pc`, `errno`, `retried_pc` and `carried`; the handled-error line is written with `log.push` when a handler is entered (M4-c3 converts it to `LogKind::Error`); keep the `is_compound_head` check and its message in the machine; the counter resets at a RETURN from a handler (pinned by two tests). M4-a2a/a2b: `raise(Fault::WaitTimeout, span)` gives ERR_WAIT_MAXTIME; `rapid_sys::predefined` answers `high`/`low`/`edge`, signal names go after it in `read_place`. `Fault::ArgumentValue`, `AnalogLimit`, `GroupLimit` and the interrupt faults have their constants mapped and tested but no site yet. The pre-existing difference in the handler search (routine by routine up the chain, Kernel p. 100) is unchanged; its decisions entry is M4-b1b's.

### M6: real controller communication

#### WebSocket streaming, polling fallback, the Link worker, `stop_now`, `RwsController` (M6-a3)

Crate `controller-comms` only (plus its path dependency on `controller-api`, D1); no engine command, window or scenario. Assumption numbers are the brief's R-numbers where it has one.

**Reference log** ([references.md](references.md) policy): RFC 6455 (https://www.rfc-editor.org/rfc/rfc6455.txt): section 1.3 (the handshake's key and accept value; the sample key `dGhlIHNhbXBsZSBub25jZQ==` gives `s3pPLMBiTxaQ9kYGzzhZRbK+xOo=`, pinned in `ws_handshake_checks_accept`), section 4.1 (what a client checks in the answer), sections 5.1 to 5.5 (masking, framing, fragments, control frames of at most 125 bytes that are never fragmented), section 5.7 (the "Hello" examples, used as test vectors), section 7.4.1 (status 1000); the brief quotes 1.3 and 5.1 (Fact 55), the rest was read from the RFC for this package. *Application manual - Robot Web Services*, 3HAC050973-001 rev M, as quoted in the brief: Fact 4 (two HTTP connections and one WebSocket per session), Fact 7 (keep-alive), Fact 14 (subscriptions, priorities, 64 resources at high priority, cookies and subprotocol of the WebSocket), Fact 15 (ping and pong), Facts 22, 24, 25, 28 (speed ratio, start, stop, pointers), Facts 36 and 37 (signals), Fact 38 (event log), Fact 39 (events and their resources).

**Assumptions in code** (`// ASSUMPTION:`, all for the live controller checklist):
- **R6, the WebSocket keep-alive** (`watch.rs`, `PING_EVERY`, `PONG_WITHIN`): RFC 6455 ping control frames every 25 seconds; a pong that does not come within one second means the stream is lost and the state is read by asking. The manual speaks of "a custom ping/pong protocol" of "messages" (Fact 15) without saying whether those are control frames or text.
- **The event log's domain** (`watch.rs`, `ELOG_DOMAIN`): domain 0, the domain of the manual's one example (`/rw/elog/0`, Fact 38).
- **The event log's language** (`watch.rs`, `ELOG_LANG`): `lang=en`. Fact 38 names the parameter and gives no value. With a value the controller does not know, titles and descriptions would not arrive. The checklist has to read one message with a title.

**OpenStation choices** (not facts about a controller):
- **Start is checked here:** `Ask::Start` reads the panel and refuses before anything is sent unless the operating mode is exactly `AUTO`, the controller state is `motoron`, and the speed ratio is at or below the cap set with `Link::set_speed_cap` (none by default; the app sets it). The messages are M6-a1a's `Start refused: ...` sentences and, for the cap, "Not sent: the speed is N %, above the M % set as this controller's limit in OpenStation. Lower the speed to M % or less, then start again."
- **Program pointer to a routine is refused in a manual mode** before it is sent (the page: "Controller needs to be in auto mode.").
- **Withheld:** stepping, program pointer to a cursor, the operating mode, the variable watch, an execution log and virtual time; `capabilities()` is the brief's table, pinned by `controller_trait_maps`.
- **Operating mode shown:** `AUTO` automatic, `MANF` manual at full speed; every other word (`MANR`, `INIT`, `AUTO_CH`, `MANF_CH`, `UNDEF`, unknown) manual at reduced speed, in which nothing is started from here. The controller's own word stays in `RwsController::panel()`.
- **Why a program stopped:** RWS, as far as the brief's facts go, does not say. `ControllerState::cause` is `User` or `Cycle` when the stop was asked for through this value while there was a run for it to end; otherwise `None`, never guessed. A stop pressed through a `Stopper` from another thread is not known to this value. One case is left open: while the state is read by asking, a run started here that begins and ends inside one round (about three quarters of a second) is never seen; over the WebSocket the case does not exist.
- A module of a `ProgramSource` is sent as `<name>.mod`; `load_files` sends file names as given. Text and binary messages are both read as an event document. An event that cannot be read ends the stream, and the state is read by asking from then on.
- **What has no event is sampled** while a watched program runs: the motion pointer twice a second, the six axes every 200 ms when a mechanical unit is named, the event log every two seconds. While the state is read by asking, a round is five requests, the next due half a second after the last ended; the pointers are read once a round. In all at most about 12 requests a second while a program runs; one connection never sends more than the manual's 20 a second (the 50 ms between requests is kept by the client).

**Design decisions:**
- **`stop_now` (the safety path)** runs on the calling thread, on its own transport from the factory (made with the first stop, then kept), without the 50 ms pace, and never touches the worker's queue. It carries the session's cookies, which the worker's client publishes after every request into a shared jar (`Rws::share_cookies`, one direction). If the controller no longer knows that session (503 or 401), the stop signs in for itself and still goes out. No mastership is taken (Facts 25, 47).
- **A start asked before a stop is not carried out after it:** (1) before the stop is sent, every earlier ask becomes void (a counter); an ask that waits is never carried out; a start the worker has begun looks for a stop or cancel at the last moment before the start request goes out, after the wait between requests and before a repeat under mastership (`Rws::start_if`, crate-private), and answers `Cancelled`; (2) the stop is sent; (3) after the stop's answer, the ask in progress is cancelled where it can be (not before: the worker would withdraw a pending request for remote access while the stop is on its way).
- **A start that crosses a stop on the way** (asked after the worker's last look, both requests in flight on two connections): the worker sees it when the start is answered and sends the same stop once more, on its own connection without the wait; the end state is as if the stop had arrived after the start. `Link::cancel` is not a stop and sends none.
- **The order in which the worker takes an ask up:** it publishes the ask's cancel flag first and looks at the stop-and-cancel counter second; a stop or cancel raises the counter first and sets the flag second. No test can hit the gap this closes; the order is argued in a comment in `Worker::serve`.
- **What a stop can wait for:** only another stop on the same connection, and four locks held for memory operations only. After the link has logged out, a stop is refused with a sentence.
- **`Link::ask` and time:** a caller waits at most the time it names; an ask it gave up on before the worker began it is never carried out. **`Link::ask_cancellable`:** a cancelled ask that waits answers `Cancelled` at once (within 50 ms); one in progress is cancelled where it can be and the caller waits for the real outcome. **Patience never overflows** (`Duration::MAX` gives the longest wait; `patience_is_never_an_overflow`).
- **`Stopper`**, a cloneable handle for `stop_now` and `cancel`, so the app's Stop works from another thread while the owner of the `RwsController` is inside a load.
- **A refused release of mastership is passed on:** `Rws::upload_and_load_reporting` (beside `upload_and_load`) returns `LoadOutcome { release_refused }`; `RwsController` puts it into `LoadReport::diagnostics` as a warning, and the worker tries the release once more before it logs out.
- **Falling back to asking is one way;** `Ask::Watch { on: true, .. }` tries the WebSocket again. Signals are followed only over the WebSocket. **A refused subscription and a refused WebSocket are told apart** (`watch::NoStream`).
- **Traffic lines** (`Link::traffic`): the last 200 exchanges, each "`<redacted request>` -> `<status>` in `<n>` ms", no header value and no body. Events are kept until taken, in order, without a bound. Dropping a `Link` logs out in the background.
- **Random values:** the WebSocket key and frame masks come from the digest cnonce's source (`digest::random_bytes`), not a cryptographic generator, as decided for the cnonce (D11, S7).
- **Deviations from the brief:** (1) about 3 400 lines of code and doc comments (`ws.rs` 450, `watch.rs` 520, `link.rs` 1 460, `controller.rs` 950) against the brief's 1 300, and about 2 800 lines of tests; (2) `Ask::Upload` carries the file name, the module's name and `replace`, `Joints` and `BaseFrame` the mechanical unit, `Tasks` is added, no `Ask::Stop`; (3) the mechanical unit is not guessed (`LinkOptions::with_mechunit`, `set_mechunit`; M6-c1a supplies it); (4) `Link::spawn_with` and `LinkOptions` (clock, WebSocket gate, switch, mechanical unit); (5) `EventKind` stays in `client.rs` with `Lost`, `Polling` and `Log` added; `Event { kind, vtime }` in `watch.rs`; (6) `RwsController::load` adds or replaces the given modules and does not move the program pointer, following the brief's mapping table, while the trait says a load replaces the program and puts the pointer on main: the trait's sentence may want a qualifier for real controllers; (7) `ControllerError` from `RwsError` (`message` is the client's whole sentence, `controller_text` the controller's message), so the trait's `Display` shows the controller's words twice: M6-c1a should show `message` for errors of a real controller, or the trait's `Display` be told apart; (8) additions in `client.rs` and `digest.rs` with no public item of M6-a2 changed; (9) tests in a new file, `tests/rws6_link.rs`.
- **Changes considered and not made, with the reason:** cancelling the ask in progress on `disconnect` or drop (the state cannot be reached: `disconnect` takes the link by value; what is left is one request, which ends within the request timeout); cancelling the ask in progress before the stop is sent (nothing gained for the start, and it would withdraw a pending remote-access request against the order the brief's test asks); forgetting a stop's cause when a run is seen to begin (a stop right after a start would lose its cause; the cause is recorded only when there is a run for it).
- **For the next packages:** M6-b2 fills `Event::vtime`; M6-a4: the WebSocket is opened only for an `http` transport, and `StopLine::new` has one arm per dialect; M6-c1a: `RwsController::stopper()` for `controller.stop`, `set_speed_cap`, name the mechanical unit, show `ControllerError::message`, `encode_latin1` is public, `Link::traffic()` for the log; M8-3c1 (netguard): the WebSocket's socket goes through `net::connect` with `LinkOptions::gate`.

#### The mock backed by any RobotController; `os-vtime` read by the client (M6-b2)

Crate `controller-comms` only; D21 (main design), R20, R21. **Reference log:** *Application manual - Robot Web Services*, 3HAC050973-001 rev M, as quoted in the brief: Fact 14 (the subscription sample's signal path `/rw/iosystem/signals/Virtual1/Board1/do1;state`, the default place of a backend's signals), Fact 24 (start `cycle={forever | asis | once}`), Fact 25 (`stopmode={cycle | instr | stop | qstop} (default: stop)`), Fact 39 (the event classes `rap-ctrlexecstate-ev`, `rap-pp-ev`, `pnl-*-ev`, `ios-signalstate-ev`), Fact 42 (the return codes `SYS_CTRL_E_RAPID_SYNTAX_ERROR` -1073442803, `SYS_CTRL_E_INVALIDARG` -1073445879, `SYS_CTRL_E_EXEC_STATE` -1073442809). No new RWS fact was used.
- **R20, the OpenStation mock extension:** `<span class="os-vtime">S.UUUUUU</span>` in each event item the mock sends while a controller stands behind it (seconds of the backend's virtual time, six decimals). Not part of RWS: no documented RWS event carries a time. Marked "OpenStation mock extension, not part of RWS" in `mock/backend.rs`, `mock/state.rs` and `watch.rs`. The client reads it item by item into `Event::vtime`; a span that is not a non-negative number of seconds is a protocol error. The span also appears in the answer to a subscription, but the client reads that answer as RWS documents it (`Subscription::initial` stays `Vec<EventKind>`), so those first values carry no time. The mock run by its own script sends no span.
- **`RwsController` and virtual time:** `ControllerState::virtual_time_s` takes the time of each timed event and keeps the last one; it stays `None` against a real controller. `capabilities().virtual_time` is `true` once a timed event has arrived and `false` before, so it stays `false` against a real controller, as R20 says (the brief's mapping table has a constant `false`; R20 asks for the distinction). A change of the virtual time alone raises no `ControllerEvent::State`; each signal carries its own time.
- **R21, where a backend's signals are served:** under one network and device, `MockOptions::signal_unit`, default `("Virtual1", "Board1")`. The mock's own default signals are replaced by the backend's `signals()`, read again before every `/rw/iosystem/...` and `/subscription...` request and after every load.
- **Mock choices** (not facts about a controller), each commented in the code: *Load*: the mock's checks stay; then the backend gets `load(ProgramSource { task, modules })` with every module of the task now loaded (stored files decoded as Latin-1, R10); a `ControllerError` of kind `Program` answers 400 with `SYS_CTRL_E_RAPID_SYNTAX_ERROR`, any other kind 400 with `SYS_CTRL_E_INVALIDARG`; a refused load leaves the module list as it was. *Unload*: the backend gets the modules that stay (with none left, it keeps the program it had). *Other requests* (resetpp, set-pp-routine, start, stop, setspeedratio, setctrlstate, signal `action=set`) answer 204 when done, else 400 with `SYS_CTRL_E_EXEC_STATE` for kind `InvalidState`, `SYS_CTRL_E_RAPID_SYNTAX_ERROR` for `Program`, `SYS_CTRL_E_INVALIDARG` otherwise. *What stays the mock's*: sign-in, cookies, sessions, mastership, RMMP, the faults, the operating mode, "speed ratio only in AUTO" and "set-pp-routine only in AUTO"; a start goes to the backend without the mock's own motors check; `cycle=asis` keeps the backend's run mode. *Motors at the start*: `MockOptions::ctrlstate` is handed to `set_motors`. *The pump*: a thread calls `update` every 2 ms with the measured wall time, and every request moves the backend on first; each returned event becomes the documented event documents for the subscriptions that watch its resource (a `State` updates controller state, speed ratio, program pointer, then execution state, each only when changed; a `Signal` becomes `ios-signalstate-ev`; a `Message` is not sent, RWS has no documented place for it). *GETs answer from `c.state()`* through the mock's copy, taken after every pump, so the axes during one long move or motors switched off by the controller are current (`backend_state_is_read_without_an_event`); the backend runs while the mock's lock is held. *No event is dropped* unless a client never reads its WebSocket (up to 262 144 queued events per subscription in this mode, 4 096 for the script). *Errors outside a request* are kept (`MockController::backend_error()`).
- **Design decisions:** `MockBackend::Controller(Box<dyn RobotController + Send>)`; `MockOptions` is no longer `Clone` (nothing cloned it). `controller-comms` still does not depend on `virtual-controller`; the tests put a small scripted `FakeController` behind the mock.
- **A risk for M6-c2:** each `loadmod` hands the backend only the modules loaded so far, and `RwsController::load_with` uploads and loads a `ProgramSource` one module at a time; a backend that builds on load (as the virtual controller is meant to) can refuse the first, incomplete program, and the refusal ends the client's whole load. Not tested here (the fake does not build). Ways out: load in dependency order, or let the backend refuse only at start.

### Release

#### Malformed-input harness: fuzzkit generators, station-model and backup tests, examples (REL-a3a)

Brief: [plan/release.md](plan/release.md). No dependency was added or changed.
- **Guards in front of the gltf and tobj crates.** The gltf 1.4.1 / gltf-json 1.4.1 / tobj 4.0.5 sources were read (registry copies) and these unchecked operations found, each reachable from an imported file: gltf-json's `primitive_validate_hook` indexes `root.accessors[...]` unchecked; gltf's `Scheme::parse` calls `urlencoding::decode(uri).unwrap()`; `Glb::from_slice` computes `header.length - 12` unchecked; `accessor::util::Iter::new` computes `offset + stride * (count - 1) + size` unchecked and `debug_assert`s element size and stride; `Reader::read_indices` has `unreachable!()` for non-unsigned index types; tobj's `add_vertex` computes `vt * 2 + 1` and `vn * 3 + 2` unchecked on indices that may have wrapped. `station_model::import` now reads glTF with `Gltf::from_slice_without_validation`, checks the document (`check_position_accessors`, `check_gltf_document`, `check_glb_header`), then validates with `Document::from_json`; OBJ text is checked by `check_obj_indices` before tobj runs. Every check refuses only what glTF 2.0 / OBJ semantics make invalid anyway, except the assumption below.
- **glTF 2.0 facts used** (the glTF 2.0 specification; the same values in gltf-json 1.4.1 `buffer.rs` `MIN_BYTE_STRIDE`/`MAX_BYTE_STRIDE` and `binary.rs` `Header::size_of() == 12`): the GLB header is 12 bytes (magic, version, total length); accessor `count` and sparse `count` are at least 1; POSITION is VEC3 of FLOAT; indices are SCALAR of unsigned byte/short/int; a buffer view's byteStride is at least the element size.
- **OBJ:** stricter than tobj in one corner: a relative (negative) index that reaches before the first element of its kind, or a positive index larger than the file's line count, is refused even for a kind the file has none of.
- **Assumptions** (`// ASSUMPTION:`): `MAX_REFINED_TRIANGLES = 1 << 17` in `step/mod.rs` (refinement stops before one face passes this many triangles; a face that needs more is drawn coarser; OpenStation's number); `MAX_COORD_MM = 1e9` in `step/mod.rs` (a face boundary point, a STEP `CARTESIAN_POINT`, or an analytic surface's placement or radius farther than 1 000 km from the origin is refused; no robot-cell part is that large, and beyond it squared distances lose precision; 1e308 overflowed them); in `import.rs` a sparse glTF accessor without a buffer view is refused when `count * element size` exceeds the total bytes of the file's buffers (OpenStation's limit, not a glTF rule).
- **Other design points:** the generators sit at the end of `fuzzkit/src/bytes.rs`, before its test module; seeds and the oracle are shared between each crate's `tests/malformed.rs` and its example through `tests/malformed_inputs/mod.rs`; `ImportError::NoTriangles` and `ImportError::Mesh` do not name the format (no public item was changed to add it), the oracle requires the format name on every `Parse` error, and for the third-party readers (stl_io, tobj, gltf) only the format name; a Part 21 error must name its line, every other STEP and SAT error must be of a kind listed in `OWN_READER_ERRORS` (`station-model/tests/malformed_inputs/mod.rs`) and say where, so a new error text has to be added there; exempt as facts about the whole file: no body / no shell, an unsupported SAT version, the 32-bit vertex limit, "no face is in the supported subset". Seeds differ from the brief in two places: the small plates of `step::sample` / `sat::sample` stand in for `e2e/samples/plasma-plate.*` (a debug import of the full plate is too slow for 16 truncations and 32 mutations per seed), and a synthetic backup written with `backup::tar::build` stands in for `write_sample_backup`, which lives in the app. `Irc5Backup::open` on a folder and `package::{verify, restore}` work on files on disk, so they are covered by `tests/malformed.rs`, not by `backup_fuzz`, whose worker protocol carries bytes; the package oracle also requires that `restore` agrees with `verify` and that a refused restore leaves no destination (nor `.partial`) behind. `backup_fuzz` also accepts `--format backinfo`. The SAT records reader gained a private `base` offset so its counted-string errors name the byte of the file.

### Licences

#### LIC-1: the licence rule as a test

Brief: [plan/licences.md](plan/licences.md), section "LIC-1". It reports what the licence texts and cargo say; it is not legal advice. No new crate: `serde_json` (already a dependency) reads cargo's JSON, `mcp::sign::sha256` hashes.
1. **The policy file** `packaging/licence-policy.txt` is a line format (its header explains every row): `allow`, `with`, `except`, `choice`, `content`, `feature-off`. REL-b1b's notices script reads the same file.
   - The test (`crates/openstation-app/tests/licence_rule.rs`) runs `cargo metadata --format-version 1 --locked --filter-platform <triple>` for `x86_64-pc-windows-msvc`, `x86_64-unknown-linux-gnu` and `aarch64-apple-darwin`, with `--offline` when `CARGO_NET_OFFLINE` is set, through the `CARGO` the test runs under; `--filter-platform` does not need the target installed, so every CI runner checks all three systems.
   - How a crate is used (an `except` row's scope): `linked` (reached from a workspace crate along normal edges), `build` (build-dependency or procedural macro), `dev` (dev-dependency of a workspace crate), `ci` (a fuzz workspace). An exception reaches only as far as its scope.
   - An expression is met when one of its sides consists of licences on the list, `X WITH LLVM-exception` with X on the list, and licences an `except` row accepts for that crate within its scope. The old `/` is read as OR.
   - **The side taken:** where several sides are allowed, the side whose licences come first in the `allow` rows (MIT, Apache-2.0, BSD-3-Clause, BSD-2-Clause, ISC, Zlib). Where an expression also offers a side outside the policy, a `choice` row names the crate, the expression and the side taken, and fails when the expression changes: self_cell (Apache-2.0, not GPL-2.0-only), adler2 (MIT, not 0BSD), aho-corasick, byteorder, byteorder-lite, memchr, termcolor, winapi-util, same-file, walkdir (MIT, not the Unlicense). On this tree: MIT for 323 crates, Apache-2.0 for 15, ISC 1, Zlib 1, Apache-2.0 AND MIT 1 (`dpi`), MIT AND Unicode-3.0 2, Unicode-3.0 4, MIT AND OFL-1.1 AND Ubuntu-font-1.0 1 (`epaint_default_fonts`).
   - Exceptions written, exactly the owner's ("User decisions on the plan" and "Licence audit", 2026-12-23): Unicode-3.0 for yoke, zerofrom, unicode-ident, unicode-properties (scope linked) and yoke-derive, zerofrom-derive (scope build); Ubuntu-font-1.0 and OFL-1.1 for epaint_default_fonts (OFL-1.1 only because the crate's expression names it; its font stays out, see `feature-off`); NCSA for libfuzzer-sys, scope ci. `with LLVM-exception` (rustix, linux-raw-sys on Linux) follows licences.md.
   - Pinned by SHA-256 (`content` rows), each checked against the file in the crate folder cargo reports: `epaint_default_fonts@0.38.0` `fonts/Ubuntu-Light.ttf`, `fonts/UFL.txt`, `fonts/Hack-Regular.ttf`, `fonts/Hack-Regular.txt`, `fonts/egui-icons.ttf`, `fonts/egui-icons.txt`, `fonts/emoji-icon-font-mit-license.txt`; `wayland-protocols-plasma@0.3.12` `plasma-wayland-protocols/src/protocols/blur.xml` (LGPL-2.1-or-later marking, kept by the owner). The three fonts are the ones epaint compiles in (`EGUI_ICONS`, `HACK_REGULAR`, `UBUNTU_LIGHT` in `epaint-0.38.0/src/text/font_definitions.rs`). A new version of the crate, or a changed file, fails the test until a person reads the file again.
   - `feature-off epaint_default_fonts/monochrome_emoji_fonts`: that feature compiles in Noto Emoji (OFL-1.1) and the whole emoji-icon-font (`epaint_default_fonts-0.38.0/src/lib.rs`), beyond the three fonts the owner kept.
   - Two versions of one crate: every version of a crate with `content` rows needs rows of its own; a row whose version left the build is reported for removal; a crate may have one `choice` row per expression; an empty `key=` is refused.
   - Rows the brief did not list, each the smallest addition that keeps its intent: `with`, `choice`, `feature-off`, and `content` rows for the declared fonts and licence texts too. The Unicode-3.0 exception is two rows, so the procedural macros carry scope build.
2. **`cargo metadata` lists optional dependencies that cargo does not build.** Observed with cargo 1.100.1: egui-winit's `wayland` feature names `"arboard?/wayland-data-control"` (a weak dependency feature); with OpenStation's features, `resolve` lists arboard (and through it the BSL-1.0 crates clipboard-win and error-code) under egui-winit on Windows, while `cargo tree -i clipboard-win --target x86_64-pc-windows-msvc -e all` prints "nothing to print". The walk counts an optional dependency only when a resolved feature turns it on: the implicit feature, `dep:<name>`, or `<name>/<feature>` without `?`. (Assumption-level: these are the three ways cargo's feature syntax turns an optional dependency on; the Cargo reference was not re-opened. `an_optional_crate_counts_only_when_a_feature_turns_it_on` pins the rule, and on the real tree it agrees with `cargo tree`; `the_lock_only_crates_stay_out` guards licences.md's finding that clipboard-win and error-code are never built.)
3. **Feature unification makes the walk cautious:** `resolve` gives each crate one set of features for all uses, so the walk may reach a few more crates as linked than a build does (151 on Windows, 212 on Linux, 162 on macOS, against licences.md's 145, 207 and 147). An error in that direction only makes the check stricter.
4. **The fuzz workspaces:** the test looks for `crates/*/fuzz/Cargo.toml` and checks each with scope ci, for `x86_64-unknown-linux-gnu` only (the `fuzz` job runs on ubuntu-latest). `// ASSUMPTION:` in `load`: when `CARGO_NET_OFFLINE` is set and cargo cannot resolve a fuzz workspace (its crates never downloaded), the workspace is noted, not failed, and the ci rows are not judged; CI runs online, where a failure to resolve fails the test. If a fuzz package declares no `license`, the test fails with a message that names the form to add (`license = "MIT OR Apache-2.0"`, since a fuzz workspace is its own root). At integration the lead fetched the fuzz workspace's crates and the test read the real workspace: 16 passed.
5. **A correction to licences.md:** `unicode-ident-1.0.27/LICENSE-UNICODE` is not byte-identical to yoke's and zerofrom's `LICENSE` (SHA-256 prefixes F7DB8105 and F367C1B8); each is headed "UNICODE LICENSE V3", as is unicode-properties' `LICENSE-UNICODE`. The policy's source field says so, and licences.md now records it.

#### LIC-3 result: OpenStation can be built for Windows without Microsoft's libraries

Brief: [plan/licences.md](plan/licences.md), sections "LIC-3" and "The Windows build chain". An experiment; no default changed. It reports what was built, run and read; it is not legal advice. No `// ASSUMPTION:` was added. `.cargo/config.toml` carries a comment that names "package LIC-3 of docs/plan/licences.md" and the entry "Licence audit"; this entry keeps "LIC-3" in its title so a search finds it.
1. **Result.** The whole workspace builds for `x86_64-pc-windows-gnullvm` (Rust tier 2 with host tools) with no Microsoft C runtime and no Windows SDK library linked in. The rustc book: "Building those targets requires an LLVM-based C toolchain, for example, llvm-mingw or MSYS2 with CLANG* environment, with static libunwind library available." (https://doc.rust-lang.org/rustc/platform-support/windows-gnullvm.html). The program starts (`--version` "openstation 0.0.1", `--smoke` "smoke: window opened and closed cleanly"), every workspace test passed in the package's lane (1 225 with llvm-mingw's clang driver as the linker; 1 227 with rust-lld after two tests were added), clippy with warnings denied is clean, it imports only DLLs that are part of Windows, it starts as fast as the msvc build (`--version` median 79 ms both; `--smoke` 676 against 658 ms, steady state), and its CPU work is as fast (parse benchmark median 23.9 ms msvc against 23.4 ms gnullvm; four optimized test binaries equal or a little faster). The optimized program is 32 081 408 bytes against 27 150 336 (18 % larger); the gnullvm release program has no debug sections, a gnullvm debug build is 222 814 208 bytes with its debug information inside.
   - **Linker:** llvm-mingw's clang driver (`x86_64-w64-mingw32-clang`, the target's default linker name), which runs llvm-mingw's own LLD. It is named per machine (`CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_LINKER` or the user's own cargo configuration), never by PATH: with llvm-mingw's `bin` first on PATH, a link for the windows-gnu host fails with `lld: error: unable to find library -lgcc_eh`, and build scripts are linked for the host. rust-lld works too (the whole workspace was built and tested that way), with four flags, two of them carrying a machine path, so the clang driver is the simpler setting. No rustflags are needed with the clang driver; `-C target-feature=+crt-static` changes nothing for this target; rustc passes `--unwindlib=libunwind -static-libgcc`, so the unwinder is linked statically. `-C link-self-contained=yes` with llvm-mingw's libraries fails (rust-std's `crt2.o` does not fit them).
   - **Tool chain on the development PC:** `rustup target add x86_64-pc-windows-gnullvm` (rust-std 1.100.1, 142 MB; allowed by the owner's decision in "Licence audit"; SHA-256 of the archive in the channel manifest, checked by rustup); llvm-mingw 20261215 (LLVM 23.1.8; MinGW-w64 at commit `6bbf64ca2c67b4571e8bd46024f6cdfe2f9c4875`), archive `llvm-mingw-20261215-ucrt-x86_64.zip`, 190 743 735 bytes, SHA-256 `3a8a99a53ba23f48e8f9c41214e3170a97aeb1b0b7d9dd2eb4e2c514669a2797` (the digest GitHub publishes, equal to the downloaded file), unpacked into a folder of its own, not on PATH (allowed by the lead's note for the package). The crate sets of the two targets differ in one crate: `windows_x86_64_gnullvm` 0.52.6 in place of `windows_x86_64_msvc` 0.52.6; `Cargo.lock` unchanged.
   - **The imports:** 30 DLLs: 20 Windows system DLLs (the same 20 the msvc program imports) and the Universal C Runtime through 10 `api-ms-win-crt-*-l1-1-0` API sets; no `libunwind.dll`, `libc++.dll`, `libwinpthread-1.dll` or Visual C++ runtime DLL. Each named system DLL carries the product name "Microsoft® Windows® Operating System" on the test PC. Microsoft: "The Universal CRT (UCRT) is a Microsoft Windows operating system component. It's included as part of the operating system in Windows 10 or later, and Windows Server 2016 or later." (https://learn.microsoft.com/en-us/cpp/windows/universal-crt-deployment). `api-ms-win-core-synch-l1-2-0.dll` (WaitOnAddress and the wake calls): minimum supported client "Windows 8" (https://learn.microsoft.com/en-us/windows/win32/api/synchapi/nf-synchapi-waitonaddress). An API set name identifies a contract, not a file, and "The loader assigns no significance to the prefix ... Don't infer availability from the prefix." (https://learn.microsoft.com/en-us/windows/win32/apiindex/windows-apisets), so the eleven API sets are accepted by their full names only.
   - **The test that keeps it so:** `crates/openstation-app/tests/windows_imports.rs` (Windows only, std only, 6 tests) reads the import table and the delay-load table of the program cargo built for the target under test and accepts only the 19 DLLs and the 11 API sets above, each by its full name; build-chain run-time DLLs (`vcruntime*`, `msvcp1*`, `ucrtbased`, `libunwind`, `libc++`, `libstdc++`, `libwinpthread`, `libgcc_s`) are refused with a message that says what to do; any other API set or new name is refused with a message that says where its list is. It passes on both targets; taking `winhttp.dll` out of the list made it fail, as did three changes to the delay-load reader.
   - **What is linked from llvm-mingw** (link map of the optimized program): 41 objects: the MinGW-w64 start-up objects `crt2.o`, `crtbegin.o`, `crtend.o`; 12 members of `libmingw32.a`; 12 of `libmingwex.a` (among them the gdtoa number conversion, `hypotf`, `mingw_pformat`); 9 of the UCRT flavour of `libmsvcrt.a`; LLVM libunwind (5 objects). Not linked: winpthreads, libc++, compiler-rt builtins, libgcc, anything from Visual Studio or the Windows SDK. Needed at run time, not shipped: the Universal C Runtime of Windows 10 and 11.
2. **Licences of what is now linked:** LLVM libunwind, Apache-2.0 WITH LLVM-exception (on the list); `windows_x86_64_gnullvm`, MIT OR Apache-2.0 (on the list); Rust's standard library for this target, the msvc set plus `addr2line`, `gimli`, `object`, `memchr`, `miniz_oxide`, `adler2`, `libc`, each with an MIT or Apache side (the exact versions of `addr2line`, `object`, `miniz_oxide` and `adler2` are [UNVERIFIED]: the tool chain's `COPYRIGHT-library.html` does not list them); clang, LLD and llvm-mingw's wrappers are only run (Apache-2.0 WITH LLVM-exception, ISC; the archive's GPL programs are not run). **The MinGW-w64 runtime (36 objects) is under the Zope Public License 2.1**, with many files placed in the public domain and gdtoa and the printf formatter under their own permissive notices. ZPL-2.1 is not on the project's list; it allows commercial use and distribution at no cost, on condition that the notice goes with the program ("in the documentation and/or other materials provided with the distribution"). The notice file the project asks to ship (`COPYING.MinGW-w64-runtime.txt`) contains the paragraph "FIXME: Cephes math lib / Copyright (C) 1984-1998 Stephen L. Moshier" with no explicit licence; the source of each of the 36 linked objects was opened at the pinned commit and none comes from a Cephes file. Recommendation (the user decides): record ZPL-2.1 (MinGW-w64 runtime) as an exception with scope `linked`, and ship `COPYING.MinGW-w64-runtime.txt` and LLVM's `LICENSE.TXT` in the third-party notices (REL-b1b).
3. **The second data point, `x86_64-pc-windows-gnu`:** the cause of its crash, the correction of ADR-005, is the next entry but one. The gnu target starts with GNU dlltool (all workspace tests but the import list passed in the package's lane: 1 226 passed, 1 failed, the expected refusal of its five extra imports `msvcrt.dll`, `userenv.dll`, `rpcrt4.dll`, `propsys.dll` and `api-ms-win-core-winrt-error-l1-1-0.dll`) or with rust-lld, and needs no download for its libraries. It stays the second choice: it links libgcc (GPL with the GCC Runtime Library Exception, outside the list), uses the old `msvcrt.dll` and links 57 MinGW-w64 math objects whose sources were not checked (the Cephes question is open for them), its import list has five names nobody has reviewed, and the working GNU dlltool needs an assembler the Rust tool chain does not ship. It must never be built with an llvm-dlltool and GNU ld together.
4. **Deviations from the brief:** the first full build and test run used llvm-mingw's clang driver (the route Rust documents) rather than rust-lld, then rust-lld was used too; one test file and a comment in `.cargo/config.toml` are committed (the lead note asked for the minimal repository changes with tests), no build setting changed; the brief's per-frame budget was not compared, because the package ran the app only with `--version` and `--smoke`: start-up and CPU work were measured instead; step 3 (written for a gnullvm crash) was done all the same as the second data point.
5. **Not decided here: the switch of the default Windows target.** It needs the user's three answers (the ZPL-2.1 exception with the notice file shipped as it is, Cephes paragraph included; an optimized program 18 % larger; DWARF debugging with lldb or gdb instead of PDB files with Visual Studio or WinDbg) and a frame-time comparison of both optimized programs (`--smoke-shot shot.png --perf-log frames.txt`, then a heavy station), and its own package (the package also recommends running the program once on a second PC and on Windows 10 before the switch), LIC-2 in its "switch the default Windows target" form: a launcher route that downloads the pinned llvm-mingw archive and writes the linker into the user's cargo configuration without touching PATH (the xwin route and the Microsoft licence prompt go), `$Triple`, CI `--target`, `pack` and the docs, the notices, the ZPL-2.1 row in the licence policy, and `windows_imports.rs` kept. To try first, with the owner's OK: the `rust-mingw` component for gnullvm with rust-lld, which needs no download from outside the Rust project.

### Shared primitives

#### `codec::http1`: one HTTP/1.1 head and body reader (ENG-2b)

Brief: [plan/eng-2.md](plan/eng-2.md), Decision 6; on top of ENG-2a. No `// ASSUMPTION:` was added. The rules are the replaced code's, with the sections it cited; the quotations in the new comments were read in the published texts (rfc-editor.org, 2026-12-23): RFC 9112 section 2.2 ("a recipient MAY recognize a single LF as a line terminator and ignore any preceding CR"), section 3 ("request-line = method SP request-target SP HTTP-version"), section 4 ("status-line = HTTP-version SP status-code SP [ reason-phrase ]"), section 5.2 (a folded line end is replaced with one or more spaces), section 6.3 ("the Transfer-Encoding overrides the Content-Length"), section 7.1 ("chunked-body = *chunk last-chunk trailer-section CRLF", "chunk-size = 1*HEXDIG"), section 7.1.1 ("A recipient MUST ignore unrecognized chunk extensions."); RFC 9110 section 8.6 ("A server MUST NOT send a Content-Length header field in any response with a status code of 1xx (Informational) or 204 (No Content)"), section 5.6.2 (token characters), section 15 (reason phrases).

**Addendum to ADR-016 (accepted 2026-12-23).** *Context.* Two crates read HTTP/1.1 heads with code of their own: the Robot Web Services transport (with its mock controller and the WebSocket handshake) and the sign-in code (the loopback listener, the mock sign-in server). The two took different input, in both directions. *Decision.* `codec::http1` reads a message head, decides how an answer's body ends, reads bodies by length, in chunks and to the end of the connection, and writes answers for servers on this computer. It reads by one of two named sets of rules: `Rules::Strict` (RFC 9112 as a careful reader applies it; every new caller) and `Rules::Loose` (what the sign-in's local servers have always taken; kept so that nothing they accept or refuse changes). Its errors say what was wrong with the bytes and carry no sentence; each crate maps them to its own messages. It opens no socket and waits for nothing: readers, deadlines, patience and stop flags stay with the callers. *Consequences.* A change to what a reader accepts is made in one place and shows in one table. `mcp/src/http.rs` is a third reader still to be moved (ENG-2c, with the copies of L25). The WebSocket handshake reads its status word by a rule of its own.

1. **The two readers differed in both directions** (worked out, row by row, before any code; 23 rows): A (`controller-comms/src/http.rs`: `TcpTransport`, the mock controller's `read_request`, `WsClient::upgrade`) takes a bare LF, bytes over 127 (as Latin-1) and an empty start line, and refuses field names that are not tokens, lines without a colon, a folded first line and control characters in a value; B (`ai-core/src/oauth/http1.rs`: the loopback listener, the mock sign-in server, `PlainHttp`) needs CRLF and UTF-8 and takes any name, lines without a colon (left out), folded lines and control characters. A reads `Content-Length` strictly (every line and list item, digits only, all equal) and chunked bodies with trailers; B reads the first `Content-Length` by Rust's number rule and no chunks. Limits: A counts the head (64 KiB), header lines (100) and the body (32 MiB) exactly on the wire; B looks between reads (listener 16 KiB, mock and `PlainHttp` 64 KiB) and counts no lines. So neither can stand in for the other: one reader with two named rule sets, each caller passing the one it had (deviation from Decision 6, which takes the RWS reader as "the stricter one"; the lead note forbids making either side stricter or laxer). The mock controller answers any refused request head with its own 400 "the request is not HTTP the mock reads (mock)", as before.
2. **What `codec::http1` holds:** `Limits { head_bytes, headers, body_bytes }` (with the transport's defaults), `Rules::{Strict, Loose}`, `Part`, `Error` (one variant per refusal: `Closed`, `Io`, `TooLong { part, limit }`, `TooManyFields { part, limit }`, `NoColon`, `FieldName`, `FoldedFirst`, `ControlCharacter`, `NotText`, `NoStartLine`, `LengthNotANumber`, `TwoLengths`, `Coding`, `BodyTooLarge { limit }`, `ChunkSize`, `ChunkOverrun`); `Head { start, headers }` with `header`, `request_line`, `status_line(rules)`, `content_length(rules)` (its `Debug` prints header names and the start line's size, never a value); `read_head`, `head_end`, `parse_head`; `plan`, `read_body`, `read_chunked`, `read_exactly`; `reason`, `is_bodiless`, `response(status, headers, body, close)`. Waiting, limits between reads, patience, the stop flag and interim answers stay with the callers. `Limits::headers` is counted under `Rules::Strict` only.
3. **How each caller keeps its behaviour:** `TcpTransport` reads by `Strict` with its own limits and maps every finding to its old sentence (`impl From<codec::http1::Error> for Broken`); the WebSocket handshake (`ws.rs`, not edited) reads through `http::read_head` (strict) and keeps its own reading of the status word; the mock controller takes `request_line()`, "the target starts with `/`" and `content_length(Loose)` (the first line, as before); the loopback listener (`loopback.rs`, not edited) and the mock sign-in server and `PlainHttp` read through the door `ai-core/src/oauth/http1.rs` by `Loose`, which keeps the waiting loops and the page helpers.
4. **What differs from before** (nothing a user can see): reason phrases come from one table (the mock controller would now write `Found`, `Method Not Allowed` and `Internal Server Error` for 302, 405 and 500, which it never sends by itself); no `Content-Length` and no body for any 1xx and for 204 (RFC 9110 section 8.6); `Debug` of a head prints no value (the sign-in's old `Head` printed the request target with its sign-in code); the sign-in door's `parse_head` wants the empty line (both callers pass bytes up to `head_end`); `controller_comms::Limits` is the re-export of `codec::http1::Limits`; `Broken` maps the two loose-only findings to "the head of the answer is not HTTP.".
5. **No test assertion changed:** the same 364 tests of `ai-core` and `controller-comms` passed in the package's lane at the base commit and after the change, with identical names.
6. **Deviations from the brief:** two named rule sets (1 above); `loopback.rs` not edited; the waiting loops stay in `ai-core`; `ws.rs` keeps its own reading of the status word (changing it would turn some refusals from "the controller answered 99" into "not HTTP"; left for the lead to decide); the response writer takes a `close` flag; `controller-comms/src/cookies.rs` keeps `is_token_byte` (`http.rs` still needs `is_token` for writing requests).
7. **Copies outside the package's files:** `mcp/src/http.rs`, a third request reader and answer writer (neither rule set; its row has to be added to the table before it moves: ENG-2c, lead decision above); hand-written heads in test code (`ws.rs`, `watch.rs`, `ai-core/tests/winhttp_local.rs`) stay test code. No `Shared-primitive candidate` marker is left in `crates/`.

---

## ADR-017: RAPID I/O, wait, error and interrupt instructions are interpreted inside the virtual controller — 2026-12-23

Status: accepted (decision of record D3, 2026-12-23). Written by package M4-a1.

**Context.** architecture.md says the interpreter consumes IR only and that later frontends must be addable without touching it. M4 needs SetDO, PulseDO, SetAO, SetGO, WaitUntil, DInput/DOutput/AInput/AOutput/GInput/GOutput, ISignalDI/ISignalDO, ITimer, IDelete, ISleep, IWatch, IDisable, IEnable, ResetRetryCount, BookErrNo, ErrWrite, Break, the `ERR_*` constants and `INTNO`. ADR-006 already lowers brand-specific instructions to `CallProcedure External(name)` and lets the VC resolve a few RAPID names.

**Decision.** `program-ir` is unchanged. The VC interprets these instructions as RAPID system procedures and functions. Their neutral semantics live in `io.rs` (signals, scripted inputs, events), `interrupts.rs` and `faults.rs`; every RAPID spelling added by M4 lives in `rapid_sys.rs`. `sysdata.rs` keeps its existing RAPID names (ADR-006 debt). M4-a1 built `faults.rs` and `rapid_sys.rs` (the `ERR_*` table, `high`/`low`/`edge`, the alias types `errnum`/`dionum`, the names `TPWrite`, `Stop`, `ResetRetryCount`, `BookErrNo`, their messages and log lines, and the TPWrite number format); `io.rs` and `interrupts.rs` come with M4-a2a and M4-b1a. Known RAPID knowledge still in `exec.rs`, to move when `Engine` becomes crate-visible (M4-c2): the bodies of the four system procedures (`Engine::call_sys_proc`, `Engine::exec_bookerrno`, which call `rapid_sys` for every name and text), the argument shape `BookErrNo` reads, and the handler messages that use the keywords `RETRY`, `TRYNEXT` and `RAISE` ("RETRY outside an error handler", "TRYNEXT outside an error handler", "more than N RETRYs (...)", "RAISE with an error number (...) inside the error handler of ...", "a RAISE with an error number inside the error handler of ... failed with error ...", "error ... not recovered: ..."); the motion-setting names (`accset` ...) predate M4.

**Neutral IR kinds a second frontend would need** (to add when one starts; `rapid_sys.rs` then maps onto them): `SetSignal { signal, value, delay: Option<Expr>, wait_physical: bool }` (generalising today's SetSignal), `PulseSignal { signal, length: Option<Expr>, force_high: bool }`, `ReadSignal { signal }` (value context), `WaitCondition { cond: Expr, max_time: Option<Expr>, poll: Option<Expr>, on_timeout: TimeoutAction { Raise, Flag(Place), Code(Place) }, timeout_signal: Option<SignalRef> }` (also covering WaitSignal's options), `Interrupt(InterruptOp)` with ops `Connect { var, handler }`, `OnSignal { signal, edge: Rising|Falling|Both, once, safe, var }`, `Timer { period, once, safe, var }`, `Delete`, `Sleep`, `Watch`, `DisableAll`, `EnableAll`, an `ErrorCode(Fault)` constant expression, `ResetRetries`, `ReserveErrorNumber { var }`.

**Consequences.** The interpreter has RAPID knowledge in one file plus `sysdata.rs`; a second frontend costs one IR change plus moving `rapid_sys.rs`'s dispatch onto the kinds above. No new crate, no new dependency.

---

## ADR-005 correction: the cause of the windows-gnu crash (LIC-3) — 2026-12-23

ADR-005 (2026-12-03) says that on the `x86_64-pc-windows-gnu` toolchain "any binary linking `wgpu 30` dies pre-main with STATUS_ACCESS_VIOLATION", "reproduced in debug/release, GNU ld and lld", and its resolution calls the crash "toolchain-specific". The licence audit kept the cause as a hypothesis (the fault address lies in the import table). LIC-3 found and confirmed the cause; ADR-005 stays as written above, and this entry corrects it.

- **The crash comes from the program's import table, not from the code of wgpu.** The program calls a Windows function through an import slot that the Windows loader never filled in, and jumps to a meaningless address. lldb (from llvm-mingw, running `--version`): "Exception 0xc0000005 encountered at address 0x5ff4378: User-mode data execution prevention (DEP) violation"; `0x5FF4378` is, relative to the image, the hint/name entry of `GetCurrentThreadId` inside `.idata`, the value an import slot holds in the file before the loader replaces it. The import directory has 32 descriptors; three runs of import slots (9, 8 and 22 slots) lie between the descriptors' ranges and belong to none: 39 imports of several DLLs, among them `GetLastError`, `LoadLibraryExW`, `GetProcAddress`, `HeapAlloc`, `QueryPerformanceCounter`, `GetCurrentThreadId`, `TlsGetValue`, `OleInitialize`. The loader only fills slots that a descriptor names.
- **The cause is the pair "import libraries made by an llvm-dlltool" and "GNU ld".** Three builds of the same sources, all linked by GNU ld 2.44, differing only in the dlltool: the stand-in (the Rust tool chain's `llvm-ar.exe`, LLVM 23.1.5, which runs as llvm-dlltool): 32 import descriptors, `--version` exits `0xC0000005` with no output; llvm-mingw's `llvm-dlltool.exe` (LLVM 23.1.8): 32 descriptors, the same crash; GNU dlltool 2.44 (in the Rust tool chain's `rust-mingw` component, with llvm-mingw's clang as its assembler through a small forwarding program): 43 descriptors, `openstation 0.0.1`, exit 0, and `--smoke` passes. An llvm-dlltool names the symbols of a library after the DLL (`__IMPORT_DESCRIPTOR_kernel32`), so the import libraries of several crates (eleven rlibs carry such members; five looked into each define `__IMPORT_DESCRIPTOR_kernel32`, `__NULL_IMPORT_DESCRIPTOR` and `kernel32_NULL_THUNK_DATA`) define the same symbol; GNU dlltool names them after the library file (`_head_<path of the library>`), different for every crate (and carrying the build folder's path into the objects). With an llvm-dlltool the program has 11 descriptors fewer (kernel32 3 instead of 8, oleaut32 1 instead of 4, user32 2 instead of 3, combase and ole32 1 instead of 2). GNU ld itself was not traced, so how it comes to drop the descriptors is [UNVERIFIED]; the dlltool comparison confirms the cause.
- **The other way out is the linker:** with the stand-in's libraries, rust-lld instead of GNU ld (`-C linker=rust-lld -C linker-flavor=ld.lld -C link-self-contained=yes`; linker-version field 14.0 instead of 2.44) gives a program that prints `openstation 0.0.1` and passes `--smoke`.
- **On ADR-005's "and lld":** `-C link-arg=-fuse-ld=lld` does not change the linker here (the program's linker-version field stays 2.44, GNU ld, and the program still crashes), so an lld attempt made that way would have tested GNU ld again. How ADR-005's attempt was made is not recorded.
- **Consequences.** `x86_64-pc-windows-gnu` is a known fallback, not the choice; it must never be built with an llvm-dlltool and GNU ld together. The "Unverified" line of [plan/licences.md](plan/licences.md) on this cause is settled (its section "Since the audit"). Nothing in the build changed: every build still uses `x86_64-pc-windows-msvc`.

---

## Round 5 of the completion plan — 2026-12-24 (a)

Fourteen more packages of [completion-plan.md](completion-plan.md) were built, each checked and fixed, and integrated into `main` on 2026-12-23 and 2026-12-24: M8-3b-2, M8-2a2, M2-b1, REL-a3c, M2-a4, M7-a4, M7-a1, M4-c2, M4-c3, M2-c8, M8-3b-5a, M8-3b-5b, M8-3b-3, M8-3b-7. (M8-3b-2, M8-2a2, M2-b1 and REL-a3c were on `main` already at the end of round 4; their decisions are recorded here.) This entry holds their decisions, assumptions and sources as each package recorded them, and the lead's decisions taken at integration. No package of this round adds a crate, so there is no new ADR; M4-c2's correction of one sentence of ADR-017 is under "Earlier entries this round changes". Package commits: M8-3b-2 `21bb246`, M8-2a2 `0900942`, M2-b1 `bb1ea90`, REL-a3c `edf44fa`, M2-a4 `17bc55c`, M7-a4 `dc51f4c`, M7-a1 `9ff8bbd`, M4-c2 `bf5a3a8`, M4-c3 `111f3f8`, M2-c8 `1f28b0e`, M8-3b-5a `3f130cb`, M8-3b-5b `cff212d`, M8-3b-3 `29361be`, M8-3b-7 `316dc0e`; the lead's fix below `e1c4a7d`.

**The lead's decisions at integration:**
- **The speed of the resumable machine and the execution log on real programs** (M4-c2, M4-c3; M4-c2's brief leaves the application's measurement to the integrator). Measured by the lead: open and simulate through the headless engine with the optimized program, on two real controller backups that are not in the repository (one program of 3 001.6 s of robot time and one of 317.6 s), five runs at a time, before and after in turns, other builds running on the PC. The long program: medians 0.964 s and 0.928 s before, 1.034 s and 0.969 s after, about 5 % slower. The short one: 0.14 to 0.17 s before and after, no difference outside the noise. So the resumable machine and the execution log together stay at the edge of M4-c2's budget of 5 % on real programs. **Not settled by this:** the cost M4-c3 measured on a pure logic loop (about +25 % per interpreted instruction, and up to about 56 MB per kept report at the default cap of 1 000 000 statement records). M4-c5 decides the cap for background and replayed runs, with a measurement.
- **Package refusals name the entry and stay short** (the lead's fix at integration, commit `e1c4a7d`). The extraction hardening (M7-a1) words a refused path as `entry "<name>" is not a safe file name here (why)`, and the malformed-input harness (REL-a3a) only took the older wordings as saying where, so two of its package tests failed once both were on `main`. The harness now takes a refusal that names the entry and refuses any package error longer than 600 characters; a refused name or a bad manifest line longer than 96 characters is shown by its start and its length (a path 10 000 folders deep gave a sentence of 20 000 characters).
- **REL-a3c's nightly rows ran for the first time** in the nightly workflow's fourth run (51513292585, started by hand on commit 6df98fa). Stable fuzzers, 60 s each, clean: rapid-core on Linux `rapid_fuzz: seed=15312518158475022592 secs=60.0 execs=47352 (789/s) jobs=2 corpus=999 crashes=0 hangs=0 max_len=34535` and on Windows `rapid_fuzz: seed=12240637475276906264 secs=60.0 execs=41138 (686/s) jobs=2 corpus=960 crashes=0 hangs=0 max_len=37831`; station-model `import_fuzz: seed=1309599780100791409 secs=60.0 execs=392996 (6550/s) jobs=2 corpus=18 crashes=0 hangs=0 max_len=10072`; backup `backup_fuzz: seed=13388275227304809981 secs=60.0 execs=1445254 (24088/s) jobs=2 corpus=6 crashes=0 hangs=0 max_len=11037`. cargo-fuzz, 60 s per target: rapid-core `lex` 31 064, `parse` 4 152, `roundtrip` 2 356 runs, clean; backup `irc5_from_tar` 715 765 and `cfg_parse` 1 248 853 runs, clean; station-model `import_step` 80 967, `import_sat` 42 496, `import_obj` 1 161 446, `import_gltf` 1 473 699 runs, clean. **`import_stl` was stopped by the harness's own rule:** for a damaged ASCII STL the import error carries a debug print of the file's tokens. That is a real fault (an error a user reads must be a sentence) and is the subject of the new package REL-a3d (running now). So REL-a3c's nightly rows are verified in CI except `import_stl`, which found a fault.
- **Two ways to run a program with a time limit and an output cap** (M8-3b-5a and M8-3b-7, built side by side). M8-3b-5a put `SystemEnv::run` behind `auth/process.rs` (`process::run_limited`, `RUN_LIMIT` 60 s, `OUTPUT_CAP` 64 KiB); M8-3b-7 added `Env::run_limited` with `RunLimits` in `auth/mod.rs` (`SystemEnv::run_limited` through `run_within`). Both are on `main` and tested; the lead resolved the overlap in `auth/mod.rs` by keeping both, and the new package M8-3b-5c (running now) makes them one with a single place that starts a program. (Where each package starts its programs, and what that means for netguard, is in the M8-3b-5a and M8-3b-7 entries below, from their notes.)
- **The cloud sign-in packages are building blocks without live calls** (M8-3b-2, M8-3b-3, M8-3b-5a, M8-3b-5b, M8-3b-7). Every statement about AWS or Azure services stays [UNVERIFIED]. An M8 stage 3 box is ticked only where a package claims the whole box and names its tests; none does this round.
- **M2-c8's numbers on the two NIST files come from the package's own run**, where the files are present (the git-ignored `e2e/external/`); in CI that check does not run. **M2-b1 is the performance harness**: its baseline figures were taken with other builds running and are a baseline, not an acceptance result; the M2 performance box stays open until M2-b5.
- **A32 is narrowed, not retired** (M7-a4): the robot base of an opened backup is now read from the backup's motion configuration when it is there; what remains assumed is A-moc (the attribute names for ABB's own robots, the first robot under MultiMove) and A32 for the case where MOC.cfg sets no base. No value from a real backup appears in any document.
- **LIC-2** (the switch of the Windows build) is marked `with-user` in packages.tsv.
- **CI since round 4:** run 11 (51513274831, commit 6df98fa, with M8-3b-2, M8-2a2, M2-b1 and REL-a3c) was green on all three systems: 2 023 tests passed on Windows, 2 012 on Linux, 2 012 on macOS, 0 failed, "smoke: window opened and closed cleanly" on each; `bench_gate` "parse/module_5023_lines mean=+3.32% lower_bound=+0.93% confidence=95% limit=+20% result=ok", `parse_budget` "lines=5023 median=12.24ms min=11.95ms max=13.58ms budget=100ms". The run that holds the other ten packages, 51520280677 (commit 46b8cde), failed. Windows: 2 152 passed, 17 failed; Linux: 2 123 passed, 35 failed; macOS: no runner was assigned; the parse benchmark job passed; the app's smoke steps did not run (they come after the tests). All 52 failures have one cause: M4-c2's golden files pin every number of a run to the last bit, and another machine's C library rounds `sin`, `cos` and `atan2` differently (16 unit tests of `exec.rs` and the golden programs test on Windows, 34 and that test on Linux). The Windows runner differed from the development PC in the fingerprints of sampled traces only; Linux also in the last digits of cycle times and final joints, and in one run in the seventh digit of a cycle time (3.105425265 s against 3.105424999 s). Everything else the ten packages brought passed on both systems. This is the case M4-c2 recorded as [UNVERIFIED]; the entry "Golden files across machines" after this one settles it.
- **Integration run on `main` with this round's fourteen packages** (Windows, the development PC): `cargo fmt --all --check` and `cargo clippy --workspace --all-targets -- -D warnings` clean; `cargo test --workspace --no-fail-fast`: 2 169 passed, 0 failed, 75 suites. `openstation.cmd smoke` printed "smoke: window opened and closed cleanly" and "smoke run passed"; `openstation.cmd doctor` reported every row ok ("everything needed to build and run is in place").
- **Rows added to packages.tsv since round 4:** REL-a3d (import errors without raw dumps) and M8-3b-5c (one way to run a program for credentials), both running now.
- **Still asked of the user** (nothing waits for them, except the Windows switch): the NIST sample files (M2-c7), the IRB 1200 specification and the IRC5 Compact (M2-d1), making the repository public (CI allowance), the Windows build without Microsoft libraries (LIC-3's three points), Linux packaging and installer names (unchanged). One point of this round's packages is for the user too: whether OpenStation may write a renewed IAM Identity Center token back into the AWS CLI's cache (the brief's Question 1; M8-3b-5b, decision 6: built on, with a one-line switch to the in-memory fallback). Nothing waits for it.

**Boxes this round.** No acceptance box is ticked: no package claims a whole box. M8-2a2 adds the "rate limits" part of the stage 2 wire-formats box and the "cost per message" part of the usage box; the usage box waits for budgets per provider (M8-2a3), and the wire-formats box is ticked once every part of it is recorded in the milestone file with its tests (the parts done on 2026-12-21 are recorded there without test names). M8-3b-2 completes the SigV4 half of the stage 3 sub-line "SigV4 and PKCE are checked against the published test vectors" (`sigv4_vectors::sigv4_official_vectors`); the "Flows" box needs the remaining M8-3a and M8-3b packages.

**Plan decisions now implemented** ([plan/README.md](plan/README.md)):
- **D2** (one serial order for `exec.rs`): M4-c2 (golden capture, then the resumable machine with an explicit stack) and M4-c3 land in that order; M4-a2 and M4-b1 are written on the machine.
- **D3** (RAPID spelling in `rapid_sys.rs`): M4-c2 moves the bodies of the four system procedures and the handler messages there (ADR-017's sentence, below).
- **D11** (shared primitives): M8-3b-2 takes SHA-256 and HMAC-SHA-256, M8-3b-3 CRC-32 and M8-3b-5b SHA-1 from `codec` through ai-core's door `crate::crypto`; no new copy.
- **D12** (fuzzing): libfuzzer-sys in two more CI-only fuzz workspaces (REL-a3c).
- **D18** (golden files): the virtual controller's 99 golden files and `tests/common/golden.rs` (M4-c2); the fuzz seeds and dictionaries of station-model and backup, rewritten with `OPENSTATION_BLESS=1` (REL-a3c).
- **L1** (CI files): REL-a3c extends `nightly.yml` with matrix rows, as M1-a3 shaped it.
- **L7** (sign-in code in ai-core): M8-3b-2 creates the named `Helpers` struct and the single sign-in step `auth::apply(p, &mut HttpRequest, &AuthCtx)`; `SignInError` is ai-core's one sign-in error, M8-3a4 writes `From<oauth::OAuthError>`.
- **L8** (netguard): the program-start sites moved (M8-3b-5a, M8-3b-7; the lead's decision above).
- **L16** (smooth on every platform): M2-b1 builds the harness; the per-frame CPU budget test belongs to M2-b5.
- **L21** (CI actions): REL-a3c adds no artifact upload.

**Assumption ids.** As in rounds 1 to 4, new assumptions keep the ids their `// ASSUMPTION:` comments use: S10 (M4-c2: the brief's S-number, kept so this log stays in step with the code), A-M4-c3-1 (M4-c3), A-moc (M7-a4), A-c7 (the brief's id for the refresh margins, used by M8-3b-2, M8-3b-5b and M8-3b-7). Assumptions written without an id are named by their place in the code: `auth::REFRESH_MARGIN_S`, `auth::aws_from_store` (M8-3b-2); `retry_after_at`, `rate_limits`, `take_usage` (M8-2a2); `ini::parse`, `split_command`, `from_cli`, `process::RUN_LIMIT` and `OUTPUT_CAP` (M8-3b-5a); `REFRESH_WINDOW_S`, `Profile::plan` (M8-3b-5b); `azure::RUN_TIMEOUT`, `MAX_OUTPUT`, `NO_EXPIRY_S`, `parse_answer`, `run_within` (M8-3b-7); `MAX_CUT_PIECES`, `seed_lattice`, `off_allowed`, the distance-test rounding allowance and the test thresholds `GRID_FACTOR`, `MOST_TORUS_TRIANGLES` (M2-c8); `Limits::DEFAULT` in `safe_path.rs` and `MAX_LOAD_BYTES` in `archive.rs` (M7-a1).

**Earlier entries this round changes** (the entries above stay as written):
- **A32** is narrowed (M7-a4): it now covers only the case where MOC.cfg sets no base frame (base = world, the default per System parameters pp. 34-35 and 478). The old note "the base frame in MOC.cfg is not read" is gone. Retire A32 for that case when a virtual controller or a manual shows it explicitly. The reading of MOC.cfg itself is assumption A-moc (below).
- **ADR-017**, the sentence "Known RAPID knowledge still in `exec.rs`, to move when `Engine` becomes crate-visible (M4-c2): ... the motion-setting names (`accset` ...) predate M4." now reads (M4-c2): "M4-c2 made `Engine` crate-visible and moved into `rapid_sys.rs`: the bodies of the four system procedures (`Engine::call_sys_proc`, `Engine::exec_bookerrno`, an `impl Engine` block there), the argument shape `BookErrNo` reads, and the handler messages that use the keywords `RETRY`, `TRYNEXT` and `RAISE` (`RETRY_OUTSIDE_HANDLER`, `TRYNEXT_OUTSIDE_HANDLER`, `retry_limit_exceeded`, `handler_reached_its_end`, `coded_raise_in_handler`, `failed_coded_raise_in_handler`). Left in `exec.rs`: the motion-setting names (`accset` ...), which predate M4. `machine.rs` has no RAPID name in its code or its messages; its comments cite the manual's rules by their keywords." The comments of A-M4-U4 and A-M4-U16 moved with their code from `exec.rs` to `machine.rs`, A-M4-U1's (the -1 rule of `BookErrNo`) to `rapid_sys.rs`.
- **The M8 stage 2 entry** ("M8 stage 2: the assistant and its providers") gains M8-2a2's decisions below: a date `Retry-After` is honoured now (the client used to ignore it), and a turn is billed per attempt.
- **`secrets::headers`** is gone (M8-3b-2): `auth::apply` replaces it.

### M2: 3D station

#### The performance harness: generated torus, vsync-off orbit, perf commands, launcher `perf` (M2-b1)

Brief: [plan/m2-perf.md](plan/m2-perf.md). No `// ASSUMPTION:` was added; no RAPID, RWS or robot-model fact is used.
1. **Vsync off only during a perf run.** The perf orbit switches the present mode to `AutoNoVsync` at run time through `eframe::Frame::set_wgpu_surface_config` and puts the saved configuration back at the end and on Esc; `NativeOptions` is unchanged, so the user's window keeps vsync at every other time, and the same code serves `--perf-check` and `perf.orbit` typed in the user's window.
   - Sources (brief Facts 6 and 7, checked again in the local registry copies): eframe 0.38.0 `src/epi.rs:1006` `pub fn wgpu_surface_config(&self) -> Option<egui_wgpu::SurfaceConfig>` and `:1019` `pub fn set_wgpu_surface_config(&mut self, config: egui_wgpu::SurfaceConfig)` ("The config might not take effect if the surface does not support the requested present mode."); eframe 0.38.0 `src/lib.rs:162` re-exports `egui_wgpu::SurfaceConfig` and `egui_wgpu::wgpu`; egui-wgpu 0.38.0 `src/lib.rs` `SurfaceConfig { present_mode, desired_maximum_frame_latency }` derives `Clone, Copy, Debug, PartialEq, Eq, Hash`; wgpu-types 30.0.2 `src/surface.rs:37-44` (`AutoNoVsync`: "Chooses the first supported mode out of: 1. Immediate 2. Mailbox 3. Fifo ... supported everywhere").
   - wgpu does not report the mode its fallback chose, so the result says "AutoNoVsync (requested)"; the empty-scene floor detects a cap: within 10 % of 16.7, 31.2 or 33.3 ms the run is "capped" and never passes (brief, Approach 5).
   - Not a cargo test: timing in a debug build on a shared machine or CI runner would be flaky; no `#[ignore]`; `criterion` is not added (a new dependency, and it does not measure the window). `cargo test` covers the structure (generator, percentiles, capped floor, the surface-config state machine, the orbit step through the headless harness, the engine commands); the timing claim comes from `openstation.cmd perf` on the optimized build, quoted with the adapter line.
   - Not run in CI: CI runners have no real GPU and are shared. Every structural test runs in CI on Windows, Linux and macOS. Under D32 / lead note L16 the per-frame CPU budget test belongs to M2-b5.
2. **The generated model** (`station_model::gltf_sample`): torus R = 0.4 m, r = 0.1 m, axis glTF +Y, `n` the smallest multiple of 4 with `2n² ≥ triangles`; written with the `gltf` crate's own GLB writer (`gltf::Glb::to_vec`, gltf 1.4.1 `src/binary.rs`, already a dependency). glTF facts as the brief sources them (Facts 1-5: metres, +Y up, unindexed primitives legal, POSITION `min`/`max` required). Enumeration values are the reader's own constants, gltf-json 1.4.1: `src/accessor.rs:58` `UNSIGNED_INT: u32 = 5125`, `:61` `FLOAT: u32 = 5126`; `src/buffer.rs:9` `ARRAY_BUFFER: u32 = 34_962`, `:12` `ELEMENT_ARRAY_BUFFER: u32 = 34_963`; `src/mesh.rs:23` `TRIANGLES: u32 = 4`. A size that would pass the GLB 32-bit length is refused before anything is allocated; every byte count is computed with checked arithmetic, so any `n` up to `u32::MAX` is refused as too large rather than overflowing, and `torus_counts` saturates `2n²` at `u64::MAX`.
3. **Deviations from the brief**, each the smallest that kept its intent:
   - Load phases: the brief's `ImportTiming` (read / parse / weld / convert inside the reader) is M2-b3's `import_file_timed`. M2-b1 times what the window can see without touching the reader: `read` (read, parse and convert on the background thread), `add` (into the station on the window's thread) and `draw` (until the renderer held the mesh: the frames in between, `build_frame`'s copies and edge extraction, the GPU upload). Every import is timed, not only the check's.
   - The state-machine tests live in the new module `ui/perfrun.rs` (`perf_run_restores_the_surface_config`, `a_run_counts_each_stage_after_the_skipped_frames`), not in `ui::tests`.
   - `SmokeMode::PerfCheck` is a unit variant; what it runs (`CheckSpec`: triangles, indexed, out) is `Startup::perf_check`.
   - "The torus hidden" for the empty-scene floor is the 3D view drawing no part for that stage (a flag in the window), not a hide in the station: no undo step, no unsaved work, the selection kept. While the flag is set the scene's per-frame vertex scans wait too: the scripted-pointer marks (with the focused part's exact bounds), the scene radius and the Properties size row. The rest of `ui()` still runs, so the floor detects a cap only while that remaining work is well under a refresh period; a floor near 16.7 ms with a `ui p50` near the floor itself is CPU-bound, not capped, and the summary line shows both.
   - Every stage (the floor and each mode) skips its first 10 frames, because a mode change rebuilds what is drawn.
   - Each stage's length is counted in egui time (wall time in the window; 1/60 s per frame in the headless harness, so the harness test counts exactly 30 frames); intervals are always wall time (`Instant`).
   - `Step::Orbit` also carries the keys to hold, sent as egui `ModifiersChanged` events (egui 0.38 takes held keys only from those events), because two of the five navigation modes turn with a key held (Ctrl+Shift+left, Alt+left). `ui::navigation::orbit_input` picks the button and keys from `drag_action` for the user's mode.
   - The window size recorded is the window's content area (`Context::content_rect`). "The last pick" is the hover pick and the orbit-pivot pick (both timed). A run started from the Code ribbon tab switches the ribbon to Home first, so the orbit turns the 3D view.
   - `openstation.cmd` itself is unchanged (its help is the `.ps1`'s `Show-Help`, which lists `perf`). Both launchers run both models even when the first fails, warn per failing run and exit 1 if either failed; both remind that a running OpenStation from the same build folder blocks the link step. Under `xvfb-run` the `.sh` warns that the figures say nothing about a GPU.
   - `SceneRenderer::upload_mesh` returns whether it uploaded; `SceneFrame` has a `frame_no`; the renderer stores `render::resident_stamp(frame_no)` = `frame_no + 1` of the last uploading frame in `resident_frame()` (0: none yet), and `ui::perfrun::load_settled(stamp, added_frame)` decides when an import is drawn (a stamp equal to the import's frame is an earlier upload: not drawn).
   - `PerfResults::last_station_load` exists but nothing fills it until M2-b6.
   - Engine commands and kinds: `perf.model` (File), `perf.orbit` (Setting), `perf.report` (Read); `agent.rs`'s `FILE_COMMANDS` test list gains `perf.model`.
4. **The brief's assumptions, as found on the development PC** (Windows, measured while other builds ran): A-P9 (eframe fills `cpu_usage` on Windows native) holds: every stage reports a CPU median. A-P3: the result names the adapter wgpu picked (a discrete GPU, Vulkan backend; its name is left out of this public file). A-P2: with vsync off the optimized floor was 14.2 ms, below the 60 Hz period, so the present-mode switch took effect and the run was not capped (that floor still held the scene's vertex scans; the floor without them was not measured). A-P4 partly: read against add against draw (progress.md). A-P8 answered for the baseline: the optimized frame's `ui()` time is the per-frame vertex scans (the scripted-pointer marks with `exact_world_bounds` of the focused torus, the scene radius, the Properties size row), in every display mode; this is what M2-b4 removes. The first-frame hitch: in the debug indexed run the frame after the import took 4.49 s, of which `vp.build_frame` 4.35 s (edge extraction and copies on the window's thread; M2-b4's lazy edges). A-P5: the pick time is recorded by `perf.report`; it was not quoted for the 1M torus.

#### The station's target RobotWare editable after creation (M2-a4)

Brief: [plan/m2-display-snap.md](plan/m2-display-snap.md). ADR-009 rollout step 2, "the target field and selector". No `// ASSUMPTION:` was added. No `.ostation` format change (the field was already saved). No new dependency.
- **`AppState::set_robotware`** (in `paths.rs`, beside `record_program`) checks the text with `rapid_core::target::Target::parse` (RobotWare lines 5 to 8, `crates/rapid-core/src/target.rs`, `RobotWareLine::of`), refuses with a backup open, records nothing for an unchanged version, else records one `Step::Program` undo step (the program snapshot already holds `robotware`). The engine command `station.robotware version=` (kind Edit, `edits: true`) is the only way the window changes it; it answers with `Target::notes()` as rows (ADR-009 user experience: "It is shown with its verification status"). It runs on the window's thread even with a backup open (`ui/tasks.rs` `ON_THE_WINDOW`): it never edits a backup and is refused at once there. Source for the requirement: ADR-009, "It can be changed later, which re-checks everything."; rollout step 2.
- **Versions stored as the manuals write releases, compared as versions.** Both `set_robotware` and `AppState::new_station` store `Target::version().to_string()` (`RobotWareVersion`'s `Display`: two-digit parts up to RobotWare 6, plain numbers from 7 on, as many parts as written). Whether a call changes anything is decided by `RobotWareVersion`'s numeric comparison, not by the text: `6.16.3` and `6.16.03` are the same release, so the second call records nothing, and a station file written by hand with another spelling (it still loads as written) keeps its text when the same release is given. The card's field shows the station's stored text again after every accepted Apply. OpenStation's choice, not an ABB rule beyond the version comparison rapid-core already makes.
- **"Re-checks everything."** Nothing is cached per version in the station: every build (`program::build`, simulate, export, the RAPID and Code tabs) reads `program.robotware`. The one cache that named a version, the RAPID tab's last Check result, now keeps the RobotWare it was built for and is dropped when the station's differs (`ui.rs`, `rapid_check`). The Code tab's problem list does not name a version and is left as it is.
- **A backup's RobotWare is not edited here.** The backup's index names it (`ImportedCell::robotware`, `RobotWare Version:` line); the card shows it read-only with the same verification lines, so the window is the same for both sources. Changing a backup's RobotWare would change what the backup is.
- **Headless harness additions:** `ui::testkit::Headless::type_into(id, text)` (focus a field, Ctrl+A / Cmd+A, the text, Enter, as egui events), `Headless::click_text(text)` (pointer move, press, release on the middle of the one drawn text that reads `text`; false when none or several do), `show_controller_tab()`, `show_rapid_tab()`, `robotware_field()`. The field has a fixed egui id (`ui::controller::robotware_field`). Later packages can type into any field with a fixed id, and click any button whose caption is drawn once, the same way.

#### Round faces refined to the tolerance, not beyond (M2-c8)

Brief: [plan/m2-step.md](plan/m2-step.md), section M2-c8. Library only (`station-model`: `step/mod.rs`, `step/sample.rs`, `step/nist.rs`). No public item changed, no dependency added. No external source was needed: everything below is OpenStation's own measurement, rule and derivation.
- **The cause, measured** (the brief's suspected cause was a guess). On the NIST file `nist_ftc_11_asme1_rb.stp`, face #175 (ring torus R 30 mm, r 1.5 mm, a band round the axis, v from 0 to 163.5°), with temporary per-pass counters: pass 0 110 → 328 triangles (109 edges split, 2 of them touching the long cut edge), 1 328 → 984 (328, 5), 2 984 → 2 956 (986, 8), 3 2 956 → 9 316 (3 180, 13), 4 9 316 → 30 824 (10 754, 16), 5 30 824 → 58 936 (14 056, 8), then the triangle budget (`MAX_REFINED_TRIANGLES / 4`, REL-a3a) stopped it. Experiments, one change at a time: (1) cut line given points of its own only: still budget-capped at 58 522; (2) plus Delaunay flips measured in the surface's steps instead of millimetres: 20 800 (the ctc_05 torus face #6027, not a band: 12 604 → 6 078); (3) plus a lattice of interior points about one step apart: 2 184, but 0.0538 mm off the surface at a triangle's middle; (4) plus the rule that triangle and edge middles lie within the tolerance: 2 968, 0.0496 mm off (kept); (5) lattice without the cut-line points: 4 010 triangles and 1.29 mm off.
- **Three causes:** (a) two rules fighting: an analytic surface's interior edge is split while it spans more than one step in u or v (`Surface::max_step`: on a torus `arc_step(R + r)` round the axis, `arc_step(r)` round the tube), while the Delaunay flips judged shapes in millimetres; on a thin torus one step round the axis is many times longer than one round the tube (3.55 mm against 0.26 mm on the NIST fillet), so the flips kept making triangles several tube-steps tall and the splits cut them until the budget stopped it; (b) strips: the first triangulation of a band runs from rim to rim, and halving the strips fills rows round the axis while the tube direction is still being halved; (c) the cut line: a face that winds round its axis is opened along a line between its two boundary loops; that line is no edge of the part, so nothing sampled it, and its two copies were straight chords across the surface (1.29 mm off on the NIST fillet, 2.93 mm on a hemisphere cap, 5 mm on the sphere-zone sample).
- **The rule** (`step/mod.rs`): the cut line is sampled like an edge (`with_cut_lines`, `cut_line`): as many equal parts as `split_edge` asks of an interior edge, each point evaluated once and both copies carrying the same 3D point, so they match vertex for vertex; on every surface kind (on a cylinder or cone the cut runs along the straight direction and needs no point, so those meshes are unchanged). On spheres and tori (both steps finite): the flips measure in steps (`Surface::flip_scale`); before refinement the face is filled with a lattice (`seed_lattice`: rows along u, equilateral in steps, spacing at most one step, points within half a spacing of the boundary left out, inserted coarsest level first with flips after each level); an edge is also split when the middle of its chord lies off the surface by more than the allowance, and a triangle whose middle (the mean of its corners) lies off by more has its longest interior edge split (`middles_off`). Distances are closed-form distances to the sphere or torus (`Surface::distance`). The allowance (`Surface::off_allowed`) is the chord tolerance 0.05 mm or, where a step is held at the 2° floor of `arc_step` (radius above about 330 mm), 4/3 of that floor step's sagitta. Cylinders, cones, planes and B-spline surfaces keep their refinement (cylinder and cone steps exist round the axis only, measured within 0.0499 mm in ctc_05; a B-spline surface is split by a chord test already measured in millimetres).
- **Assumptions** (each marked `ASSUMPTION` in the code): `MAX_CUT_PIECES = 4096`, the most parts a cut line is divided into (the cap of one sampled edge); the lattice's shape, its spacing f = min(1, sqrt(0.95 x 1.5 x allowance / (eu + ev))) of a step (eu, ev the sagittas of one step each way; an equilateral lattice triangle's middle lies off by (2/3) f² (eu + ev) to second order, with 5 % to spare) and the half-spacing margin at the boundary; the triangle-middle rule and the 4/3 in `off_allowed` (a flat triangle's middle lies off a surface of one curvature k by (k/18) times the sum of its squared edge lengths, 4/9 of its three edges' sagittas together, 4/3 of one when all three are equal: the error of linear interpolation of a quadratic at the centroid; OpenStation's derivation, checked by the measured distances in the tests); a rounding allowance of 1e-9 (relative) in the two distance tests; the test thresholds `GRID_FACTOR` (a round band may have at most 2.5 times the triangles of a uniform grid at the tolerance) and `MOST_TORUS_TRIANGLES` (a torus face of the NIST parts at most 4 000 triangles, the brief's "a few thousand").
- **Deviations from the brief:** (1) the suspected cause was not the main one; the fix covers the three causes found. (2) Sphere faces changed as well as torus faces (the same two-rule fight, milder, and the same cut-line chord): the NIST spheres went from 216 / 199 triangles to 146 / 123, the hemisphere test part from 6 130 to 1 224, each within 0.05 mm at every triangle and edge middle. (3) The sphere and torus rule is stricter than before: an edge one step long both ways used to be allowed and a triangle's middle could lie up to 4/3 of the tolerance off; both now meet the tolerance. (4) A spline torus band test part (`a_spline_surface_closed_both_ways_is_unrolled_round_u_only`) changed through the cut-line points: 2 751 triangles and 1.46 mm off → 2 533 and 0.0529 mm off; its B-spline rule (per-edge chord test, M2-c3) is unchanged, so on a spline face curved both ways a triangle's middle can still lie up to 4/3 of the tolerance off, and the test asserts that bound. Changing the B-spline rule would change spline meshes that did not have this fault (the pillow); left as a possible follow-up.
- **What stayed bit for bit** (a temporary per-face hash dump, removed again): the plate in all six hole styles, `e2e/samples/plasma-plate.step` and `.sat`, the pillow, the four assembly samples, the cone frustum and tip parts, every plane, cylinder, cone and B-spline face of the two NIST parts (321 of 336 faces); of the 54 library tests that mesh faces, 51 give the same faces bit for bit and the 3 that differ are the NIST check, the torus / hemisphere test part and the spline torus band; the 6 malformed-input tests (1 475 faces) are bit-identical, and so are the closed spline parts other than the spline torus band.
- **Not done, on purpose:** a sphere or torus face whose lattice would pass the face's triangle budget (only very large tori with both steps at the 2° floor and a face covering nearly the whole torus) gets no lattice and is refined as before, bounded by the budget.

### M4: virtual controller

#### Golden capture, then the resumable machine with an explicit stack (M4-c2)

Brief: [plan/m4-services.md](plan/m4-services.md), section M4-c2 and Approach 1; plan decisions D2, D3, D18. Files: `crates/virtual-controller/src/machine.rs` (new), `exec.rs`, `rapid_sys.rs`, `lib.rs`, `tests/machine.rs` (new), `tests/common/` (new), `tests/golden/` (99 files), `examples/exec_timing.rs` (new). No other crate is touched; nothing public was removed or changed (`ExecOptions` and `RunReport` keep every field and its meaning).

**Assumption (one, from the brief):**
- **S10 — a function called inside an expression runs to its return without a pause point** (`// ASSUMPTION: S10` in the module comment of `machine.rs`; built in `Engine::call_function`). Motion inside such a function advances the interpreter's clock and is logged at its virtual time, but the instruction that holds the expression is one step: the run cannot be seen, stopped or stepped inside it. Pausing there would need the partial evaluation of the expression as data. Test: `nested_function_with_motion_completes_atomically`. Source: the brief (no manual states how a controller steps through a function in an expression).

**Decisions** (a deviation from the brief where marked; the smallest that kept its intent):
1. **One commit**, with the brief's order of work kept: the golden files were written by the engine as it was, their hashes taken then, the machine came after.
2. **(deviation) A function in an expression runs on a stack of its own**, not on the machine's. `Engine::eval` runs deep inside an instruction with the running activation's frame borrowed, so `Engine::call_function` steps the function on a stack taken from the engine's spares (`Engine::spare_stacks`), with the same step function. The order of everything is the same; `Machine::call_depth` never counts such a function.
3. **(deviation) The instruction dispatch does not enter a routine itself.** For a call into the module `Engine::exec_instr` binds the arguments and returns `Step::Call { routine, params, writebacks }`; the step function enters the routine and pushes the activation. The brief's `prepare_call` is these two halves (`Engine::bind_call` in `exec.rs`, `Engine::enter_routine` in `machine.rs`).
4. **(deviation) An instruction is counted before its motion queue is played, once.** The engine counted the instruction and looked at the stop flag and the two limits before it played the queue; doing that afterwards would let the limits see the clock after the moves, and a run at its time limit would stop one instruction earlier. So the step counts, plays the queue and returns; the next step runs the instruction without counting again (`Activation::flushed`).
5. **(deviation) The end of a run waits for the robot, and the observer's end time is rounded up.** A program that has ended is `MachineState::Ended` only when the observer's clock has reached the end of the moves planned before the end; until then it is `Running`, and a failed program's `error:` line is not in the log yet. `now_us` at the end is the first whole microsecond at or after the end (`first_micro_at_or_after`), never past the time the observer asked for: rounding to the nearest would put `now` up to half a microsecond before the last events, and an observer showing "the signals up to now" would miss the last one in half of all programs (found by `set_after_zoned_chain_happens_at_arrival_for_every_chunking`).
6. **`exec::execute_shared` is added now** (the brief adds it "if the copy exceeds 2 % of a run"). `execute` copies the program and the robot model once (a machine owns what it runs): measured 0.02 ms for the largest hand-built program (0.4 % of its 5 ms run) and 0.008 ms for a 48-instruction program (a quarter of that program's run). If `SimJob` should share its module, the function is there and `exec.rs` need not be opened again (D2).
7. **The golden text holds more than the brief lists:** besides log, I/O trace, cycle time, final joints and the lengths of trajectory and marks, the error with its span, the instruction count, every mark and every singularity minimum in full, the length of the TCP trace, and a 64-bit FNV-1a fingerprint over the bits of every sample of the trajectory and the TCP trace (twelve lines in the test helper; not one of D11's primitives). Without the fingerprints a sample could move and no file would notice.
8. **Golden files of the unit tests are filed by test name.** Every `execute` of a unit test of `exec.rs` goes through a function in the test module that stands in front of the engine's and compares the report with `tests/golden/exec/<test>.txt`, run by run; the running test's name is the name the harness gives its thread, and `runs_of_these_tests_are_pinned_by_golden_files` fails if that stops being so. No existing test was edited.
9. **Three kinds of runs have no golden text** (`NOT_PINNED` in `tests/common/golden.rs`): `a_zone_on_a_straight_reversal_is_logged_as_a_stop` and the fourth program of `movej_then_movel_corner_is_a_stop_point_with_a_note` (zoned points where linear moves turn by 180° and 153°, where M3-c10 changed the planner; **now that M3-c10 has landed, remove the two entries and bless those two files**); `a_run_stops_when_asked` (its run ends when another thread says so); the tests that drive `Engine` directly (`settings_after`, `defaults_reset_at_run_start`) make no report.
10. **The golden files hold for debug builds.** An optimized build of the engine as it was computes some motion a last bit differently from its debug build (a move of 1.1006384771867426 s takes 1.1006384771867428 s), and near a singularity that bit grows into the fifth digit of a move's time (2.622363537803407 s against 2.622480070367187 s in `a_move_near_the_shoulder_singularity_logs_its_note`); with the comparison on, 32 unit tests and the golden programs' test fail in an optimized build. This is the engine and `kine` as they were: the standard library leaves the precision of `powi`, `sin`, `cos` and the like unspecified, and the motion code uses them (which call was not traced). So `cargo test --release` compares nothing with the files and refuses to bless (`golden::pinned_build`); the tests that compare two runs in one process run in both builds. **For the plan:** whatever is to be byte-identical (the execution-log hashes of M7, the north-star goldens) is so per build kind, as it is per operating system; "identical headless and in the window" is the same program and is not touched by this.
11. **The two tests that read an engine after a run keep their text.** `Engine::new(&module, &robot, &opts)` still takes references (it copies); `Engine::run` is a few lines in the test module.
12. **`examples/exec_timing.rs`** measures the speed budget, as `rapid-core/examples/parse_budget.rs` does; it judges nothing.
13. **The retry-limit constant is looked up when needed**, not at every routine entry: no behaviour in it; it is why a debug build runs logic faster now.
14. **`u64::MAX` as an observer time means "to the end".** `advance_to_end` is `advance_to_us(u64::MAX)`. Taken as an instant, `u64::MAX` microseconds is about 1.8e13 s, and a run whose clock passed it (`WaitTime 1E14`, which the engine accepts) stopped there for good without an error and without its last line. Now the interpreter's clock is compared with a horizon in seconds (`horizon_s`: infinite for `u64::MAX`, the instant otherwise) by `may_run`, which also lets a clock that is not a number through, so it cannot hold a run back (and `WaitTime`, the simulated response time and `\T` check that their time is finite). At `u64::MAX - 1` such a wait is still running, as it should be. `now_us` of a run that ends past the clock's range is `u64::MAX`; the end time is never before where the observer was. After `advance_to_end` the machine is always `Ended`.
15. **Whether a unit test makes every run of its golden file is checked by a second run of the tests.** `exec::tests::every_run_of_a_golden_file_is_made_by_its_test` starts the unit-test program once more as a process of its own, with `OPENSTATION_GOLDEN_RUNS_MADE` naming a file in the temporary folder; every `check_unit_run` appends its test and run number there; afterwards the highest number of each test is compared with the last run of its file. A test that failed in that run is left out; a golden file whose test did not run at all is reported (so a file left behind by a deleted test is found), and so is a change in the harness's output lines. It costs the unit tests once more (about a second); not done while blessing or in an optimized build.
- **Golden files** (99 files, 156 242 bytes; the lead's rule: blessed by the engine unchanged, hashes taken at that moment, never re-blessed). First moment, before any change to the engine: the 83 files of `tests/golden/exec/` and seven programs (`calls-and-handlers`, `error-with-queued-moves`, `function-with-motion`, `logic-loop`, `waits-loop-and-joints`, `zoned-chain`, `zoned-chain-half-speed`), written twice into an empty folder with the same 90 hashes. Second moment, eight programs about calls, errors and limits (`budget-in-a-function`, `calls-that-fail`, `error-in-a-handler-call`, `handler-end-in-a-callee`, `recursion-in-a-function`, `recursion-in-a-procedure`, `stop-inside-a-function`, `time-limit`), added when a mutation showed that the unit tests leave gaps around calls; written by the base engine with `exec.rs`, `lib.rs` and `rapid_sys.rs` put back to the base commit; seven by its debug build, `recursion-in-a-function` by its optimized build because its debug build overflows the stack on that program (it has no motion, so the build kind cannot move it). Third moment, `retry-of-a-call-that-fails` (added to pin that the retry counter is not started again when a retried call is entered), the same way. The machine matched all 99 without a change to it. The SHA-256 of every file as blessed is listed in the package's notes in git history (`git show bf5a3a8:docs/plan/notes/M4-c2.md`) and equals the committed files.
- **Found, not changed** (older than this package): (a) **a function that calls itself very deep in expressions can overflow the thread's stack in a debug build.** The call depth limit is 128; each function call in an expression nests the interpreter once on the Rust stack. Measured on Windows x86-64 with `FUNC num Deeper(num k) RETURN Deeper(k + 1);`: about 340 KiB of stack for the whole depth in an optimized build, about 2.2 MiB in a debug build; the engine before the machine overflowed a 2 MiB test-thread stack in its debug build as well. The optimized application has room on a 1 MiB stack; a debug build ends the process instead of reporting "call depth exceeded 128". Procedures that call themselves no longer use the Rust stack at all (256 KiB is enough for the full depth in every build; `deep_function_recursion_ends_with_an_error`). A fix needs a decision: run expressions without recursion (S10 would go with it), continue deep nests on a thread with a large stack, or lower the limit for nested functions. (b) Debug and optimized builds differ in the last bits of motion (decision 10).
- **The contract for the packages that come next on `exec.rs` and `machine.rs`** (the brief's "Contract for M4-a2 and M4-b1" holds; names as built): `Machine { module: Arc<ModuleIr>, core: Engine, stack: Vec<Activation>, state, ending, now_us }` (the brief's `robot` and `opts` are in `core`; `motion_marks` is `Engine::motion_marks`, read through `Machine::motion_marks`). `Activation` has three fields more than the brief's sketch: `retried_pc` (A-M4-U4), `carried` (an error the instruction at `pc` fails with without being run) and `flushed` (decision 4). `OnReturn` is `Entry` or `Procedure { writebacks, call_span }`. One step is `Engine::step_once(&mut self, module: &ModuleIr, stack: &mut Vec<Activation>) -> Result<Progress, Flow>` with `Progress::{Ran, Flushed, Finished { value, params }}`; `Machine::step` is the place for the event pump ("before each `step_once`"); the observer's gate is the loop of `Machine::advance_to_us`: `while Running && may_run(core.clock, t)` with `t = horizon_s(t_us)` (keep `u64::MAX` as "to the end" when M4-a2's grid arrives). A blocked wait is a new field of `Activation` that `step_once` looks at first. The end: `Machine::ending` (`Some(None)` clean, `Some(Some(error))` failed) until the observer is at the clock; `Machine::finish` writes the last lines. A new unit test that calls `execute` needs its golden file: `OPENSTATION_BLESS=1 cargo test -p virtual-controller exec::tests::<name>` (a debug build) writes that test's file only; a new program for `tests/machine.rs` goes into `common::main_programs` or `common::edge_programs`, blessed the same way, saying which engine wrote it; a unit test that makes fewer runs than before needs its file blessed again (decision 15 finds it). A package that changes what the engine does on purpose blesses the files it changes and says why; a file that changes without that intent is a bug. If CI differs on another system, the brief's rule applies: record the output and ask, no blessing per system.

#### The execution log: integer-microsecond times and a source map (M4-c3)

Brief: [plan/m4-services.md](plan/m4-services.md), section M4-c3 and Approach 2; plan decisions D2, D18. Files: `crates/virtual-controller/src/execlog.rs` (new), `exec.rs`, `machine.rs`, `rapid_sys.rs`, `lib.rs`, `tests/execlog.rs` (new), `examples/exec_timing.rs`. No other crate is touched; no golden file changed.

**Assumption (one, new):**
- **A-M4-c3-1 — columns in `Module:line:col` count bytes, not characters** (`// ASSUMPTION: A-M4-c3-1` on `SourceMap` in `execlog.rs`). OpenStation's choice; RAPID text is ASCII as a rule, so the two agree for almost every program. RWS also names positions by line and column (brief fact 5, assumption S8: 1-based); whether a controller counts characters or bytes is settled with M6's fixtures from a real controller. Test: `source_map_locates_and_inverts` (a two-byte character takes two columns).

**Decisions** (a deviation from the brief where marked):
1. **(deviation) `Engine::record(kind, text)` takes the routine and the span from a record context**, not from a parameter (most sites that write a line do not have the instruction's span or routine at hand). The engine keeps `Engine::at: RecordAt { routine, span, t }`: the routine loop sets it to the instruction it runs (`step_once`), a planned chain sets it to each move while it writes that move's records, and a function called in an expression puts the caller's back when it returns. `Engine::record_at_span` writes a record at a given span (the error that ends a run) and finds its routine from the routine spans; `Engine::record_exec` writes the statement record.
2. **The time of a record:** a statement at the clock when it starts; a move's record (and the notes about that move: singularity approaches, a collinear `MoveC`, the circle-point warnings) at the move's end (the time in its text); a wait's record at its end; everything else at the interpreter's clock. With this rule the times of a log never go back (checked on every run of the unit tests and the golden programs). The end is also what a later PP move needs (M4-c4 removes records with `t_us > now_us`).
3. **Microseconds round to the nearest** (`execlog::micros_of`, the brief's `(t * 1e6).round()`): a negative time or one that is not a number gives 0, one past the counter `u64::MAX`.
4. **(deviation) The cap note is in the execution log only.** If it went into `RunReport::log`, the report log of a long run would change, which the lead's rule for this package forbids. So the report log is "the records that are not statements, without the cap note"; the note sits where the first statement was left out. Test: `exec_record_cap_is_deterministic`.
5. **The end record** ("program ended ...") belongs to where the program ended: after a return from the entry routine, the routine's span (its start is the `PROC` line); after `EXIT` or `Stop`, that instruction. A run's final error points at the error's own span.
6. **Kinds of the existing lines:** `Start` "program started"; `Move` the move lines; `Io` "Set ..."; `Wait` "WaitTime ..." and the simulated-input "WaitSignal ..."; `Print` "TPWrite: ..."; `Note` every "note: ..." line; `Error` "error ... handled in ..." and the closing "error: ..."; `End` "EXIT", "Stop" and "program ended ...". `Control` exists (brief) and no run writes it yet (M4-c4). `LogKind` is `#[non_exhaustive]` because M4-b1 adds `Trap`.
7. **Control characters in a record's text are written as `\xNN` in a canonical line, and a backslash as `\\`**, so a record is always one line and the escaping can be undone (test `a_backslash_cannot_pass_for_an_escape`). The text in `RunReport::log` is not changed.
8. **`RunReport::overrides` is not added here**: the package list gives it and the override records to M4-c4, which owns the speed override.
9. **Also public, beyond the brief's sketch:** `execlog::line_starts(text)` (for the app's task images in M4-c5), `execlog::micros_of`, `execlog::DEFAULT_MAX_EXEC_RECORDS`, `ExecLog::{len, is_empty, exec_dropped}` (and `exec_kept` beside `exec_cap`), `LogKind::as_str`, `Machine::exec_log`.
10. **`SourceMap::locate` and `offset_of` use checked arithmetic**, and a segment whose range is reversed holds no offset (it used to match through the end-of-segment rule and overflow, a panic in a debug build while the canonical text was printed). The fields stay public for M4-c5's builder; a builder's mistake gives `@<byte>` instead of a panic. Test: `a_reversed_segment_locates_nothing`.
- **Memory and speed, measured by the package** (Windows x86-64, optimized, `exec_timing`, hand-built programs; other builds may have been running): a record takes 56 bytes (`a_record_takes_56_bytes` pins it on 64-bit systems); a statement record has no text of its own; at the default cap the statement records of one run take about 56 MB; logic-loop (800 002 instructions) writes 700 005 records, 39 200 280 bytes; the motion programs write 40 to 68 records. Time, base commit then this package: logic-loop 103.0 ms → 128.3 ms median (128.8 → 160.4 ns per interpreted instruction, about +25 %); zoned-chain 5.09 ms → 4.96 ms; calls-and-handlers 0.033 ms → 0.034 ms. The app keeps several finished runs at once (the Simulations manager: the active run, up to 6 parked runs, up to 3 backup computations; a backup run is computed twice for the warm start), and each `RunReport` now carries its log. The brief's default (1 000 000) is kept; the lead's measurement on real backups is above; whether background or replay-only runs pass a lower `max_exec_records`, drop the log, or make statement records cheaper is M4-c5's decision with a measurement.
- **For the packages that come next** (M4-a2, M4-b1, M4-c4, M4-c5): every line of the report log goes through `Engine::record(LogKind::..., text)` or `record_at_span`; nothing may push to `Engine::log` directly (a line pushed past `record` breaks `report_log_is_the_non_exec_records_in_order` and the check in every unit-test run of `exec.rs`). Records written while a chain is planned take their time and place from `Engine::at`; a new kind of planned motion sets `at` per move as `flush_joints` and `flush_cartesian` do, and puts the old context back. The canonical text needs the `ModuleIr` for routine names and a `SourceMap` for positions; for a backup the map comes from `rapid_core::task::TaskImage::segments` plus `execlog::line_starts` of each module's text (M4-c5). The SHA-256 of `canonical_text` is computed in the app (through `codec`). M4-c2's decision 10 applies to the canonical text too: byte-identical logs are per build kind as they are per operating system.

### M7: backups and portability

#### Extraction hardening: one path checker, caps, unique staging, `write_atomic` (M7-a1)

Brief: [plan/m7-backup.md](plan/m7-backup.md). No engine command (nothing new is user-triggered: the checks run inside the existing `export.backup`, `open` and File menu paths) and no scenario file (hardening of existing flows, covered by unit tests and the existing SC-M7-01 / SC-M7-02 runs).
- **One checker for every write of an archive or manifest path** (`backup::safe_path`, new): `Limits` (`DEFAULT`: 1 GiB archive, file and total; 50 000 entries; 240-byte paths; depth 32), `PathProblem`, `check(rel, &Limits)`, `check_all(paths, &Limits)`, `message(path, problem)`. Reading archives into memory stays tolerant (real controller backups keep opening); the checker runs before any write to disk, the same on every platform so archives stay portable. Used by `Irc5Backup::export_dir` (before staging), `package::create` and `package::verify` (every manifest path).
- **Sources for the Windows rules:** Microsoft Learn, "Naming Files, Paths, and Namespaces" (https://learn.microsoft.com/en-us/windows/win32/fileio/naming-a-file): reserved characters `< > : " / \ | ? *`, NUL and 1-31; reserved names CON, PRN, AUX, NUL, COM1-9, LPT1-9 and COM/LPT with the ISO 8859-1 superscript digits one, two and three, also followed by an extension; no trailing space or period; do not assume case sensitivity. The superscripts are written as escapes (`\u{b9}`, `\u{b2}`, `\u{b3}`) in the source.
- **Rules as built, where the brief left room:** `check_all` tells files from folders by a trailing `/` (as tar members name folders). Exact duplicate files and files differing only in case are refused (`Duplicate`); a folder entry and a file of the same name, or a file that is the parent folder of another path, is `FileAndFolder`. Two folders that differ only in case are allowed, implied or explicit (`HOME/`, `Home/`, or the same `d/` twice, as `irc5::export_dir` passes every folder): on a case-insensitive disk they merge and their files are still compared one by one. `.` and `..` parts are both `Parent`; an empty part is `Empty`; `X:` at the start is `Drive`, a `:` elsewhere `Colon`. Case is compared with `str::to_lowercase`, a close stand-in for NTFS's own upcase table (it may refuse a few pairs NTFS accepts, the safe direction, and may miss exotic pairs); not verified against NTFS.
- **`// ASSUMPTION:` (`crates/backup/src/safe_path.rs`, `Limits::DEFAULT`):** the 240-byte path and 32-level depth caps are OpenStation choices (room for a destination folder under the classic 260-character Windows path limit), not a documented rule. Consequence: writing a controller backup into a folder refuses a backup holding a longer path, with the path named; writing it as a `.tar` is unaffected.
- **`// ASSUMPTION:` (`crates/openstation-app/src/archive.rs`, `MAX_LOAD_BYTES`):** the 1 GiB cap on `.ostation` loads is an OpenStation choice, the same as the controller-backup cap, not a format rule. `load_file` reads through `load_file_capped`, which checks the size reported first and then counts the bytes actually read (`take(cap + 1)`).
- **Unique staging, never deleting what was there.** `safe_path::create_staging_dir` and `create_staging_file` take `.<name>.partial-<pid>-<n>` (n = 0..999) with `create_dir` / `create_new`; a name that exists is skipped. Used by `irc5::export_dir`, `irc5::write_atomically` (the `.tar` export) and `package::restore`. Only the fresh stage is removed on failure; `package::restore` no longer deletes a pre-existing `<dest>.partial` (M7-a3 replaces its copy with the atomic restore engine).
- **Windows answers "access denied", not "already exists", when a file is created with `create_new` over an existing folder** (seen in the package's first test run on Windows 11: `Os { code: 5, kind: PermissionDenied }`). So a create that fails counts the name as taken when anything exists there (`symlink_metadata` succeeds); a real permission problem on a free name is still returned. The same rule in `fsutil::write_atomic`.
- **`fsutil::write_atomic(path, bytes) -> io::Result<()>`** (new, `crates/openstation-app/src/fsutil.rs`; the shared item S16 with the signature M2-b4 expects): temporary sibling `.<name>.ostmp-<pid>-<n>` opened with `create_new` (n incremented on a taken name), `write_all`, `sync_all`, `rename` onto `path` (replaces an existing file; std `fs::rename` docs, brief Fact 18); on failure only its own temporary file is removed; the parent folder must exist. Used by `write_program_tar` (which still refuses an existing destination first). The backup crate cannot depend on the app, so `irc5::write_atomically` keeps its own staging (through `safe_path`).
- **Missing parent folders.** `irc5::export_dir` and `irc5::write_atomically` run `create_dir_all` on the destination's parent (when it is not empty) after the path checks and before staging, as `package::restore` does; `create_staging_dir` itself uses `create_dir` so it never takes an existing name.
- **Links in packages.** `package::verify` uses `symlink_metadata` on the manifest, on every folder of every listed path, on the file and on the label (`PACKAGE.txt`), and refuses a symbolic link, a junction (std reports name-surrogate reparse points such as junctions as links; brief Fact 19), or anything that is neither a plain file nor a plain folder (a label that is a plain folder is skipped, as before: it is informative; `copy_tree` copies the label only when the same check finds a plain file). The manifest read is capped at `max_entries x (64 + 2 + max_path_bytes + 2)` bytes, then the line count at `max_entries`; files are read with `take`, so the caps hold even if a file grows.
- **Caps on controller backups.** `TarArchive::parse_limited(bytes, &Limits)` refuses more than `max_entries` members (`TarError::TooManyEntries`); `parse` is `parse_limited(.., &Limits::DEFAULT)`. `Irc5Backup::from_tar_bytes` checks the byte length against `max_archive_bytes`. `read_tree_limited` (was `read_tree`) counts folders and files against `max_entries` and the bytes really read against `max_file_bytes` and `max_total_bytes`. Messages name the defaults ("folder larger than 1 GiB", "more than 50 000 files and folders").
- **New public items:** `backup::safe_path`, `TarArchive::parse_limited`, `TarError::TooManyEntries`, `Irc5Error::UnsafePath { path, problem }`, `PackageError::{PathRefused, Link, TooLarge}`, `openstation_app::fsutil::write_atomic`, `openstation_app::archive::MAX_LOAD_BYTES`. `PackageError::UnsafePath` now means only "one of the package's own file names" (MANIFEST.sha256, PACKAGE.txt, compared without case), also when a manifest lists one.
- **Deviations from the brief:** the two staging helpers live in `safe_path.rs` so `irc5.rs` and `package.rs` share one implementation; `check` accepts one trailing `/` (a folder entry); `package::create` runs the same `check_all` as `verify`, so it cannot write a package `verify` would refuse; `irc5::write_tree` writes each file with `create_new`, so even a collision the checker missed cannot overwrite a file; tests added beyond the brief (`staging_names_skip_existing_paths`, `archive_caps_apply_to_tar_bytes`, `verify_applies_size_and_count_limits`, `write_atomic_failure_removes_only_its_own_temp`, `export_into_missing_parent_folder`, `export_merges_folders_differing_in_case`, `verify_refuses_linked_label` (Windows, junction), `verify_refuses_symlinked_label` (unix)). `irc5::tests::folder_caps_count_bytes_and_folders` pins the byte-cap boundaries and the folder count only: a file that grows between the listing and the read cannot be simulated portably, so that the count comes from the bytes read rests on code reading (`take(cap + 1)` and `data.len()`).

#### Robot base frame from MOC.cfg; A32 narrowed; A-moc (M7-a4)

Brief: [plan/m7-backup.md](plan/m7-backup.md). No engine command: the base is read by the existing `open` (and every other way a backup opens), and the existing `overview` already reports "robot: ..., base at (x, y, z)", which SC-M7-22 asserts.
- **What is read.** `backup::cfg::robot_base_frames(&CfgFile)` (new module `crates/backup/src/cfg/moc.rs`, re-exported from `backup::cfg`): per `ROBOT` instance, `robot` = `-name`; position `base_frame_pos_x|y|z`, else `base_frame_x|y|z`, in metres, a missing axis reads 0; orientation `base_frame_orient_u0..u3` as (w, x, y, z), a missing component reads 0, all four missing means (1, 0, 0, 0); each position in [-1000, 1000] m and each component in [-1, 1], else `OutOfRange(attr)`; a value that is not a finite number, or an attribute written without a value, is `NotFinite(attr)`; the norm of the four components must be within 1e-3 of 1 (else `BadQuaternion { norm }`), then it is normalized; `base_frame_moved_by` is reported; other `base_frame*` attributes, and the second spelling of a position written beside the first, are listed in `unread`; `written` says whether the instance writes any position or orientation attribute. Attribute names are compared without case (as `CfgInstance::get`). MOC.cfg is never written.
- **Sources.** System parameters 3HAC050948-001 rev AD (RobotWare 6.16.03): p. 478 (the base frame is a parameter of type Robot in topic Motion: Base Frame x, y, z, q1-q4, Moved by; normally it coincides with the world frame; programmed positions are always related to the world frame; the figure's floor mount `1,0,0,0` makes q1 the scalar), p. 811 (Base Frame x in metres, -1000 to 1000), p. 812 (q1, -1 to 1), p. 813 (Moved by), pp. 805-806 (at most 8 Robot instances; Name), pp. 34-35 (parameters at their default value are not written in the file). Application manual - Additional axes and standalone controller 3HAC051016-001 rev N, sec. 8.18 "Robot", pp. 138-139 (cfg names `base_frame_pos_x|y|z`, `base_frame_orient_u0..u3` for q1..q4, `base_frame_moved_by`; "Default=0" in the `base_frame_pos_x` and `base_frame_orient_u0` rows, the other numeric components read the same way (A-moc), no default taken for `base_frame_moved_by`; table headed "Parameters for non-ABB robots"), p. 74 (ABB's `moc.cfg` layout: `ROBOT:` type line, `-name "..."`, `\` continuation). Product manual FlexMT 3HAC051768-001, p. 62 (`base_frame_x, base_frame_y, base_frame_z`, the second spelling). This log's entry on orient §3.50 (q1 is the scalar part of a RAPID orient).
- **In the app.** `ImportedCell::from_backup` reads `SYSPAR/MOC.cfg` (case-insensitive, like EIO.cfg) through `robot_base`: no file, no `ROBOT`, nothing written, or an error leaves `Pose::IDENTITY` with a note; otherwise the base is `translation = pos_m * 1000` mm, `rotation = DQuat::from_xyzw(u1, u2, u3, u0)`. The notes are i18n `WorkText` keys `BaseNoMoc`, `BaseNoRobot`, `BaseDefault`, `BaseFromMoc`, `BaseFromMocNoTurn` (a base with a position only, or a turn below the note's 0.005° display step, says "not turned"; the angle is `2 atan2(|xyz|, |w|)`), `BaseUnusable`, `BaseSeveralRobots`, `BaseMovedBy`, `BaseUnread`. The base is threaded through `build(.., base)` and `Placing::base`, so the MoveAbsJ end pose is `base * fk(j) * tframe`; auto-configure's start of a followed MoveL is `base * fk(p) * tframe`, because `follow_path` takes world poses. `build_texts` (the station's own code, used only by Code to Station, which leaves MoveAbsJ in the code) passes the identity. The other sites (`collision.rs`, `reach.rs`, `robot.rs`, `ui/movewin.rs`, `workflow.rs`, `cellpaths.rs`, `edgepath.rs`, `optimize.rs`, insights, `ui/simman.rs`, robot spawn) already composed the base; the relative angle in `slow_moves` does not depend on the base.
- **Assumption A-moc** (`// ASSUMPTION: A-moc` in `crates/backup/src/cfg/moc.rs`, module docs, at `UNIT_TOLERANCE`, and at `robot_base` in `imported.rs`): that ABB robots' `ROBOT` instances use the cfg names of the "non-ABB robots" table (same type Robot; the FlexMT manual uses the same `base_frame_orient_u*` names for an ABB robot); the reading of "Default=0" (stated for `base_frame_pos_x` and `base_frame_orient_u0`, applied to the other components): a missing component is 0, all four missing is no rotation (the manual says the base normally coincides with the world, and (0,0,0,0) is not a rotation), so `-base_frame_orient_u3 1` alone is 180° about Z, and a file whose u0 default were really 1 would fail the norm check and be reported, never guessed; the unit-norm tolerance 1e-3 is OpenStation's (room for components rounded to about 7 digits; how many digits a real MOC.cfg writes is not sourced); with several `ROBOT` instances the first is used and the note lists them (the MultiMove chain from task to mechanical unit group to robot was not read: its cfg spellings were not found); a base with `base_frame_moved_by` is placed where MOC.cfg puts it and does not follow the unit (no track model). How to verify: the attribute names (no values) from the MOC.cfg of a cell whose base is moved, or a RobotStudio virtual controller with a moved base.
- **A32 narrowed, not retired** (see "Earlier entries this round changes"). The UI hints that said "base at the world origin, A32" (`ConfsHint`, `ConfArrivesNear`, `AutoModelWarn`) now say the base is read from MOC.cfg and unverified (A-moc, A32).
- **Observation for a later motion package (not fixed here).** Turned 90°, the test twin's targets differ from the plain ones by rounding only (about 1e-13 mm in the robot's base frame), yet the virtual controller's MoveL after the first MoveJ of the test routine (into a stop point, after the note that a MoveJ target's programmed configuration has no in-limit solution) starts about 4e-4 mm apart and lasts about 4 microseconds longer; logs (3 decimals) and final joints (1e-9 rad) still agree. The 1e-6 mm trace comparison therefore runs on a base turned 180° (`-base_frame_orient_u3 1`), whose arithmetic is exact. Something in the planner amplifies input noise by about 1e9 there; worth a look in the motion work.
- **Deviations from the brief:** the reader is a child module `backup::cfg::moc`, re-exported as `backup::cfg::{BaseFrame, BaseFrameError, robot_base_frames}` (test names `cfg::moc::tests::*`); `BaseFrame` has one more field, `written: bool`, so the "default" note is given only when nothing is written (an explicit `0` is "placed from MOC.cfg"); `BaseFrameError` implements `Display`, and values that do not parse map to `NotFinite`; no `MOC_CFG` writer in `write_sample_backup` (tests write the sample, then overwrite `SYSPAR/MOC.cfg`; `MOC_CFG` is a private const in `imported.rs`); the 90° twin checks everything but the 1e-6 mm world trace, which runs on the 180° twin.

### M8: the assistant

#### Cost per message, per-attempt usage, rate-limit headers, HTTP-date `Retry-After` (M8-2a2)

Brief: [plan/m8-s2.md](plan/m8-s2.md). Belongs with the M8 stage 2 entry.
1. **Cost per attempt.** A `Turn` carries `served {provider, model}`, `attempts` (provider, model, usage, outcome Answered / Refused / Failed) and `limits`. The Anthropic decoder fills the attempts from `usage.iterations`: one attempt per entry, keys `type`, `model`, `input_tokens`, `output_tokens`, `cache_read_input_tokens`, `cache_creation_input_tokens`. Every attempt but the last is Refused, because server-side fallback "runs only on safety declines"; the last is Answered unless the turn ends with `stop_reason: refusal` ("It answered when `stop_reason` isn't `refusal`"). The other decoders give none, and `Client::turn` settles every turn with one answering attempt at the turn's own usage. `assistant::record_turn` writes one ledger entry per attempt that used tokens, each at its own model ("Each attempt is billed at its own model's prices"), and at least one entry, so a turn with no reported tokens still counts. The returned cost is `None` when an entry's model has no price. The chat's token count is the sum of the attempts (`Turn::billed`). The context meter is still calibrated with the top-level usage, because "top-level `usage` covers only the attempt that produced the returned message". Sources: brief Facts 1, 3, 4 and 6 (Anthropic server-side fallback pages, claude-api skill `shared/model-migration.md` line 1444), read 2026-12-23 by the brief.
2. **Cost per message.** `Shown::Assistant` gains `meta: Option<TurnMeta>` (`provider`, `model`, `usage`, `cost`, `fallback_from`, `ms`, plus `attempts` when more than one model ran); in the chat JSON it is the key `"meta"`; chats saved before load as `None`. `fallback_from` holds the model that declined when a server-side fallback answered; the line then adds "(fallback from <model>: declined)" (M8-2a4b widens it for client-side fallbacks). A turn of tool calls only still pushes an Assistant entry (empty text plus its meta), placed before its tool rows; that entry has no Copy or Pin, and `ai.pin` refuses an empty or blank `text=`. The words of the line are templates (`assistant::MetaWords`): the panel takes them from `i18n.rs` (`AssistMetaTokens`, `AssistMetaFallback`, `AssistMetaAttempt`, `AssistMetaAnswered`, `AssistMetaRefused` "declined", `AssistMetaFailed`); the Markdown export keeps the fixed English `MetaWords::EXPORT`, whose outcome words are the ids a saved chat keeps.
3. **Rate limits.** `ai_core::client::rate_limits(kind, head)`. Anthropic: `anthropic-ratelimit-{requests,tokens,input-tokens,output-tokens}-{limit,remaining,reset}` (brief Fact 16). OpenAI Responses and Chat Completions, and servers that copy them: `x-ratelimit-{limit,remaining,reset}-{requests,tokens}` (brief Fact 17). Gemini: none. A limit is read only when its limit and remaining are both whole numbers. The reset is kept as sent and only shown: "Don't use `x-ratelimit-reset-*` to schedule a retry" (Fact 33). The session keeps each provider's last limits for the header tooltip and writes them to `ai-limits.json` beside the settings (in-memory runs write no file), and `ai.usage` reads that file. On a 429 whose headers show a limit at 0, the retry notice and the final error add "used up: <limit> (resets <time>)".
4. **HTTP-date `Retry-After`.** `ai_core::timefmt::parse_http_date` / `parse_http_date_at(text, now)` read all three forms of RFC 9110 §5.6.7, which says: "A recipient that parses a timestamp value in an HTTP field MUST accept all three HTTP-date formats". From its grammar: `IMF-fixdate = day-name "," SP date1 SP time-of-day SP GMT`; `rfc850-date = day-name-l "," SP date2 SP time-of-day SP GMT` with a two-digit year, where a year that "appears to be more than 50 years in the future" is read as the most recent past year with the same last two digits; `asctime-date = day-name SP date3 SP time-of-day SP year`; "HTTP-date is case sensitive." (RFC text read at rfc-editor.org.) The brief asked only for IMF-fixdate; the two obsolete forms were added because of that MUST (a small widening). `client::retry_after` reads seconds first, then an HTTP date relative to this computer's clock, capped at 60 s (OpenAI: "`Retry-After` in seconds or as an HTTP date", Fact 33). A date at or before now gives `None`, so the caller's own backoff (1, 2, 4, 8 s) applies; `retry_after_at(value, now)` makes it testable.
5. **Catalogue rows:** `claude-opus-5-6` = `anthropic(4.0, 0.20, 20.0)` and `claude-sonnet-5-6` = `anthropic(2.0, 0.10, 10.0)`, 1 000 000 context, 128 000 output. Source: "Anthropic pricing and models overview, read 2026-12-23" (brief Facts 20 and 31; the 5-minute cache write is the catalogue's 1.25x rule).
6. **`Ledger::totals_for(chat, provider, at)`** (the exact signature the brief gives M8-2a3) and **`Ledger::per_day(at, days, provider)`** serve `ai.usage provider= days=`; `totals` calls `totals_for` with no provider.
7. **`// ASSUMPTION:`** in `ai-core/src/client.rs` `retry_after_at`: a date at or before now is read as this computer's clock running ahead of the server's (no page read says what a past date asks for), so it asks for no wait and the client's own backoff applies; retrying at once would send every retry back to back; a date in the future is trusted against this computer's clock. In `client.rs` `rate_limits`: Gemini documents no rate-limit headers on the pages read (brief A6). In `providers/anthropic.rs` `take_usage`: `usage.iterations` is also read from `message_start`, defensively (brief A8; documented only in the final `message_delta`).
8. **Internal:** `session::Msg::Done` boxes its `Result<Turn, TurnError>` (clippy's `large_enum_variant`, because the turn grew).
- **Deviations from the brief:** the per-day rows of `ai.usage` show only days with spending ("no spending in the last n day(s)" when there is none); the cap is 400 days (the ledger keeps 400) and `days=0` lists no rows; an unknown `provider=` is refused with the hint `ai.provider.list`. `ai.usage` reads the limits from `ai-limits.json`, not from the open chat's session (the engine command runs on the settings, not a session); in memory only the header tooltip shows them. HTTP dates: all three forms. The screenshot scene `--demo-menu assistant` was not run; the window test `sc_m8_02_each_answer_shows_its_cost_in_the_panel_for_every_source` drives the same scene through `ui::testkit::Headless` with the demo station and with a backup open (plan rule S12), with two new `Headless` methods, `start_assistant_demo` and `assistant_settling`.

#### AWS Signature Version 4 and the single sign-in step `auth::apply` (M8-3b-2)

Brief: [plan/m8-s3-clouds.md](plan/m8-s3-clouds.md) §0, §3, §4 (facts numbered as there). Lead note L7.
1. **One sign-in step.** `ai_core::auth::apply(p, &mut HttpRequest, &AuthCtx) -> Result<(), SignInError>` replaces `secrets::headers` (removed; its test moved to `auth::tests::keys_come_from_where_the_provider_says`). `Client::turn` builds the request with the wire format and the provider's own headers, then calls `apply`, then sends: an AWS signature covers every header, so it must come last (brief §0). `AuthCtx { secrets, helpers, transport, env, now, cancel }`. `SignInError { Missing(String), Expired { what, fix }, Failed(String) }` is the only sign-in error of ai-core; M8-3a4 writes `From<oauth::OAuthError>`. `TurnError::SignIn` carries its sentence.
2. **One retry rule.** After a 401, and after a 403 when the provider signs for AWS (where an expired token answers 403), the client calls `auth::forget` and, when it dropped a cached credential whose source can give a different one, signs and sends the request once more without counting an attempt. A refusal after that one retry still drops the cached credential but sends nothing more. `StoredKey`, `EnvKey` and AWS keys read from the environment or the store are never retried. Behaviour change: a token command's token was dropped after a 401 or a 403 and the turn ended; now it is dropped after a 401 only, and the request is tried once more with a new token (brief §0).
3. **`Helpers` is a named struct:** `tokens` (the command cache, private) and `pub creds: CredCache` (credentials with an expiry; an entry inside its margin counts as missing). `token()` and `forget()` stay; `forget` now says whether a token was kept. Its `Debug` text shows how many entries are kept, never their values. M8-3a4 adds `pub oauth`.
4. **The environment is injected.** `ai_core::auth::Env` (variables, home folder, files, atomic write, running a program) with `SystemEnv` (the real one) and `MapEnv` (in memory; `MapEnv::empty()` has no home and no variables and refuses every program with "commands are not run in verification runs"). `SystemEnv::home` reads `HOME`, then on Windows only `USERPROFILE`, then `HOMEDRIVE` + `HOMEPATH` (fact 12 marks those two "(Windows platforms)"). `Auth::EnvKey` reads through it. `Client` gains `env`. App: `AiSettings::env()` returns `MapEnv::empty()` when the settings are kept in memory (the same test as `AiSettings::secrets()`, `in_memory_only()`; M8-3c3 switches both to `keys_in_memory()`), `SystemEnv` otherwise; `Session::new` / `resume` take it, `Session::with_env` replaces it; `ai.test` and the window's Test use it. `SystemEnv::write_atomic` (temporary file in the same folder, then `std::fs::rename`, fact 50) is ai-core's own copy of the atomic-write algorithm (brief S16; M8-3b-5b changed it, below). `SystemEnv::run` is the one place ai-core's cloud sources start a program (for netguard, brief §3a); `Helpers::token` stays the token commands' own site.
5. **AWS Signature Version 4** (`auth/sigv4.rs`, facts 1 to 10, 48, 49): canonical request, string to sign, signing key and `Authorization` header as AWS's "Create a signed AWS API request" page describes; the path encoded once more as botocore's `SigV4Auth` does (`%3A` on the wire is signed as `%253A`, fact 8), `.`/`..` segments and repeated slashes removed when `normalize_path`; the query decoded, encoded again and sorted after encoding; every header signed except `Authorization` and the union of the hop-by-hop list of fact 4 and botocore's `SIGNED_HEADERS_BLACKLIST` (fact 49); `host` taken from the request when it names one, else from the address with the port only when it is not the scheme's own; the session token signed (`X-Amz-Security-Token`, the "before" form of fact 7). SHA-256 and HMAC-SHA-256 come from `crate::crypto`, ai-core's door to `codec` (D11, L25).
6. **Test vectors:** 16 cases of the `aws-c-auth` suite (Apache-2.0) copied into `crates/ai-core/tests/fixtures/sigv4/` from commit `24bae874ee6964b56f1ccc9aac6cae220f699907`, with a README naming the source, the commit, the licence and the NOTICE text. `get-header-value-multiline` (folded header lines) and `post-sts-header-after` (session token left out of the signature) are not copied.
7. **AWS sign-in in the provider model:** `Auth::AwsSigV4 { source: AwsSource, region, service }`, JSON `{"type": "aws", "source": "default" | "env" | "profile:<name>" | "aws-cli:<name>" | "stored", "region", "service"}`; `AwsSource::{id, from_id}`. A source name OpenStation does not know (written by a later version), or a missing one, reads back as `AwsSource::Unknown(text)`: written back as it was, and `apply` answers `SignInError::Missing` ("the AWS source … is not known to this version", or "no AWS source is set") without signing, as an unknown auth `type` reads back as `None`; it never falls back to the default chain, which could sign with another account's keys in the environment. An empty region is refused with a sentence (fact 14: no default). (M8-3b-5a and M8-3b-5b resolve the other sources, below.)
- **`// ASSUMPTION:`** `auth::REFRESH_MARGIN_S` (5 minutes): OpenStation's refresh margin for cached cloud credentials, not an AWS rule (brief A-c7). `auth::aws_from_store`: the JSON shape of a stored AWS key pair (`{"access_key_id", "secret_access_key", "session_token"?}`) is OpenStation's own (brief §5, `Stored`); no AWS tool reads it.
- **Deviations from the brief:** `sigv4::sign` returns `Result<Signed, String>` (`Signed { canonical_request, string_to_sign, signature }`), so the vector test compares what the signer really built; it also refuses a header holding a line break and an empty region or service. `auth::forget` returns `bool`, so the client retries only when it can help. The `MapEnv` builder methods are `with_var`, `with_home`, `with_file` and `answer_run` (the brief's names would hide the `Env` methods of the same names); `MapEnv::ran()` lists the programs asked for. The credential kept by `CredCache` is `auth::Cred { Aws(AwsCredentials), Token(String) }`; `Cached { value, expires_at, from_cache_source }`; `CredCache::remove` added for `forget`. Adding `Auth::AwsSigV4` needed an arm in `ai.provider.list` ("signed for AWS (source, region r)") and in Preferences ▸ AI providers (i18n `AiPrefAwsSigned`), plus the app test `assistant::tests::in_memory_runs_sign_in_from_an_empty_environment`.

#### The AWS binary event stream and the client's framing choice (M8-3b-3)

Brief: [plan/m8-s3-clouds.md](plan/m8-s3-clouds.md) §6. No `// ASSUMPTION:` was added: every rule used is sourced below; the 64 MiB guard and the read-on-for-an-error-body rule are OpenStation choices recorded here.
- **Own decoder, no crate.** `crates/ai-core/src/eventstream.rs`: `Parser::feed/finish`, `Message`, `Value` (the ten header types), `FrameError`, `to_sse`, `encode` (public for tests and the app's recorded E2E streams). CRC-32 from `crate::crypto::crc32` (D11, L25). `aws-smithy-eventstream` stays rejected (it brings the AWS SDK runtime).
- **Sources** (quoted in the brief, facts 27-29, re-read 2026-12-23 at https://smithy.io/2.0/aws/amazon-eventstream.html): message layout: total length (4, counts itself), headers length (4), prelude CRC (4, over the first 8 bytes), headers, payload, message CRC (4, over everything before it); big-endian; CRC-32 as gzip; 16 bytes overhead (Transcribe guide "Event stream encoding"; Smithy). Header: name length 1 byte ("Header names MUST be at least one byte long"), UTF-8 name, type byte, value; types 0 true, 1 false, 2 byte, 3 short, 4 integer, 5 long (signed int8/16/32/64), 6 byte array and 7 string (2-byte length prefix), 8 timestamp (8 bytes of milliseconds; Smithy's table says "unsigned", its structure says `int64`: read as `i64`), 9 UUID (16 bytes). "Any given header name MUST only appear once in a message": a repeated name is refused as a damaged message (beyond the brief's check list; checked with a hash set, so linear: 200 000 distinct names in a 1 MB block read in well under a second in a debug build, where a scan over the earlier headers took 577 s). "If either checksum is invalid, the stream MUST be terminated": after the first error the parser returns the same error for every later call. "Services MUST validate these additional size restrictions. Clients MUST NOT validate them.": the 24 MiB payload and 128 KiB header limits are not checked. The published Transcribe message (fact 29) is the decoding test vector.
- **Order of checks on untrusted bytes:** as soon as 12 bytes are there, the prelude CRC (so a damaged length is never used), then total ≥ 16, then headers length ≤ total - 16, then the memory guard; only then does the parser wait for the rest. The buffer grows only with bytes that arrived, never by an announced length. After the message CRC, every header length is checked against the header block before it is read. Every failure is a `FrameError` naming the problem and the byte offset of the message. A stream that ends inside a message reports the message's total length (`Truncated.need`) only once all 12 prelude bytes arrived and their checksum held.
- **Memory guard (OpenStation's choice):** `eventstream::MAX_MESSAGE` = 64 MiB; a message announcing more is `FrameError::TooLarge`; above both service limits together, so no message a service may send is refused.
- **`to_sse` mapping** (brief §6): `event` → the `:event-type` event with the payload as data; `exception` → an `exception` event, payload object plus `"__type": <:exception-type>` (a payload that is not a JSON object becomes `"message"`); `error` → an `exception` event `{"__type": <:error-code>, "message": <:error-message>}`; any other or a missing `:message-type` → an event with an empty name, which no decoder reads. A non-UTF-8 payload is converted lossily.
- **Framing choice in the client:** `client::Framing { Sse, EventStream }`; `providers::framing(p)` picks it (an exhaustive match on `Kind`, every kind `Sse` for now, so M8-3b-4's new kinds must decide there). `Client::turn` calls `turn_framed(p, providers::framing(p), ..)`; `turn_framed` is crate-private so tests can read a turn as an event stream before any provider uses one.
- **A damaged frame in a turn** is a retryable stream error: tried again only when nothing was shown yet (brief §6), otherwise `TurnError::Stream` with the decoder's reason. Because the HTTP status is known only after the body, a frame error on the very first message does not stop the reading: the body may be the JSON error body of a refused request (Bedrock errors before the stream are JSON, brief A-c9); reading goes on (no more parsing) up to the 1 MiB the client keeps of a body; a non-200 answer then shows the provider's message as before, a 200 answer is the stream error. A frame error after a good message stops the reading at once.
- **Deviations from the brief:** `encode` returns `Result<Vec<u8>, EncodeError>` (a name over 255 bytes, a value over 65 535 bytes or a message over `MAX_MESSAGE` cannot be framed, and the crate allows no panic); `Parser::feed` returns the messages complete before a damaged one in the same chunk, and the error comes with the next `feed` or `finish`; the reader that runs either framing (`eventstream::Frames`, crate-private) lives in `eventstream.rs`; three client tests added (`client_framing::*`). For the malformed-input harness: the entry point is `Parser::feed` / `finish`; it allocates only what was fed and returns `FrameError` for any malformed input.

#### AWS profiles, static keys, `credential_process`, the AWS CLI source and the stored pair (M8-3b-5a)

Brief: [plan/m8-s3-clouds.md](plan/m8-s3-clouds.md) §5.
1. **AWS credential sources** (`ai_core::auth::aws`). `AwsSource::Default` uses the environment pair when both `AWS_ACCESS_KEY_ID` and `AWS_SECRET_ACCESS_KEY` are set, else the profile `AWS_PROFILE` names, else `default` (facts 11, 13). `Profile(name)` merges the profile from both files, the `credentials` file's settings winning (fact 13), and uses the first of: both static keys (with `aws_session_token`), `credential_process`, IAM Identity Center (`sso_session`, its synonym `sso-session`, or `sso_start_url`; M8-3b-5b), a role (`role_arn`, `credential_source`, `web_identity_token_file`) or `login_session` (`Missing` pointing to `aws-cli:<name>`, fact 22). Files: `AWS_CONFIG_FILE` / `AWS_SHARED_CREDENTIALS_FILE`, else `<home>/.aws/config` and `<home>/.aws/credentials` (fact 12). In a `config` file profiles are `[default]` and `[profile name]`; in a `credentials` file `[default]` and `[name]` ("profile sections don't begin with the word `profile`", fact 13), so a `[profile x]` section there is not profile x. A profile in neither file answers "no AWS profile <name> was found in <config> or <credentials>" (or, with no home folder and no override variables, says so); for `Default` the sentence starts "no AWS credentials were found: AWS_ACCESS_KEY_ID and AWS_SECRET_ACCESS_KEY are not set, and …". Environment, files and the key store are read on every request; credentials from `credential_process` and the AWS CLI are kept in `Helpers::creds` until `REFRESH_MARGIN_S` (5 minutes, A-c7) before their `Expiration`, or with no expiry when the output has none (fact 15: "long-term credentials that don't refresh"), and are forgotten after a refusal so the program is asked again.
2. **`credential_process`** (fact 15): the line is split by AWS's quoting rules (elements separated by spaces, an element with a space in double quotation marks; AWS's Windows example gives three elements). The output must be a JSON object with `Version` the number 1, `AccessKeyId` and `SecretAccessKey`; `SessionToken` and `Expiration` (RFC 3339, read by `timefmt::parse_rfc3339`) are optional. Credentials whose `Expiration` has passed are refused. A line starting with `~` is refused with AWS's own rule ("Don't specify the home folder as ~").
3. **The AWS CLI source** runs `aws configure export-credentials --profile <p> --format process` (fact 22) and reads its output as `credential_process` output. A profile name starting with `-` is refused (the CLI would read it as an option).
4. **Programs run for credentials:** `SystemEnv::run`, still the one place ai-core's cloud sources start a program (brief §3a), runs through `auth/process.rs`: stdin closed, standard output and standard error read on two threads, at most 64 KiB each (`process::OUTPUT_CAP`), stopped after 60 seconds (`process::RUN_LIMIT`), and stopped at once when a stream goes past the cap. Its errors name the program and never quote its output. (M8-3b-7's `run_limited` beside it: the lead's decision above.)
5. **What reaches an error message:** error texts name the profile, the program's file name (not its path or arguments, which may carry secrets) and what to do; they never quote what a program printed. `from_process` puts only the file name in place of `argv[0]` ("… program get-creds of AWS profile p could not be run: get-creds could not start: …"). This is stricter than the brief (§5 shows "the first stderr line"): the lead's rule for the package says a program's output never reaches a log or an error message, and fact 15 warns that tools may write secrets to standard error. So a failed `credential_process` reads "the credential_process program <file> of AWS profile <p> reported an error. Run it in a terminal to see its message", and a failed CLI call "the AWS CLI could not give credentials for profile <p>. Run `aws configure export-credentials --profile <p>` in a terminal to see why".
6. **`ai_core::auth::ini`**, the reader of the AWS INI files (fact 13): `#` comments, `key = value` split at the first `=` and trimmed, `[default]` / `[profile x]` / `[sso-session x]` / `[services x]` / `[x]` headings, indented sub-settings under a setting with no value kept as `parent.sub`.
7. **`aws::profiles(env)`** lists every profile of both files (config first) with how it signs in (`keys`, `process`, `role (through AWS CLI)`, `aws login (through AWS CLI)`, `unknown`; M8-3b-5b adds the IAM Identity Center rows) and its `config` region; it holds no secret and runs nothing. `ProfileHow` is `#[non_exhaustive]`. **`aws::region_for(env, source)`** fills a region from the profile's `region` in the `config` file, then `AWS_REGION`, then `AWS_DEFAULT_REGION`, else `None` (fact 14: no default); `apply` still signs only with the provider's own region.
- **`// ASSUMPTION:`** `auth/ini.rs` `parse`: an indented line under a setting that has a value is read as a setting of its own (the page documents indentation only for sub-settings under an empty value); also undocumented leniencies, stated in its documentation: `;` comment lines, lines without `=` and lines before the first section are skipped, a byte-order mark is dropped, a setting given twice reads as the last. `auth/aws.rs` `split_command`: a backslash is kept as written (AWS's Windows example path has them) and there is no way to put a quotation mark inside an element (AWS documents none). `auth/aws.rs` `from_cli`: the AWS CLI starts as the program `aws` found on PATH (on Windows an `aws.exe`), started directly, without a shell. `auth/process.rs` `RUN_LIMIT` (60 s) and `OUTPUT_CAP` (64 KiB): OpenStation's choices; AWS documents no time limit or size for `credential_process`.
- **Deviations from the brief:** no `cmd /C` for a `.cmd`/`.bat` `credential_process` (brief A-c11): such programs start without a shell, the split argv straight to `std::process::Command`; on Windows the Rust standard library itself starts a `.bat`/`.cmd` program through `cmd.exe` with its own argument escaping (not run, [UNVERIFIED]). The first stderr line is not shown (5 above). **The spawn site moved:** brief §3a and `m8-s6-everywhere.md` (row 191, lead note L8, M8-3c1's `network_sites.rs` rows) name `ai-core/src/auth/mod.rs: Command::new -> TokenHelper`; the `Command::new` calls are now in `crates/ai-core/src/auth/process.rs` (`run_limited`: one for `cmd /C`, one direct), `SystemEnv::run` is still their only caller, so the network guard can stay there, but the allow-list row must name `ai-core/src/auth/process.rs: Command::new -> TokenHelper`. The whole source match moved from `auth/mod.rs` into `aws::resolve`; `mod.rs` keeps the cache lookup, `aws_from_env` and `aws_from_store`; the test `aws_sources_not_built_yet_say_what_to_do` became `aws_sources_without_credentials_say_what_to_do`.

#### AWS IAM Identity Center: cache file, refresh, write-back, portal credentials (M8-3b-5b)

Brief: [plan/m8-s3-clouds.md](plan/m8-s3-clouds.md) §5, facts 16-21.
1. **IAM Identity Center profiles** (`ai_core::auth::aws::sso`). A profile with `sso_session` (or its synonym `sso-session`) uses the `config` file's `[sso-session N]` section for `sso_start_url` and `sso_region`; a profile with `sso_start_url` and no session is the legacy form with all four settings in the profile; both need `sso_account_id` and `sso_role_name`. A missing section or setting is named ("AWS profile a signs in with IAM Identity Center but lacks sso_start_url (in [sso-session s]), sso_account_id. Add them to the AWS config file"). `sso_region` must be a region name (lowercase letters, digits, hyphens): it becomes part of the host names `oidc.<region>.amazonaws.com` and `portal.sso.<region>.amazonaws.com` (A-c12: `amazonaws.com` only).
2. **The cache file** is `<home>/.aws/sso/cache/<lowercase hex SHA-1 of the session name, or of the start URL in the legacy form>.json` (fact 17; checked against fact 43's values for `my-sso` and the example start URL). `AWS_CONFIG_FILE` does not move it (fact 17 joins the home folder). Its fields are read whatever their case. No file: "no AWS sign-in (IAM Identity Center) was found for profile p on this computer: run `aws sso login --profile p`, then try again"; a file that is not the JSON the tools write: "the AWS sign-in cache of profile p cannot be read: run `aws sso login --profile p`, then try again". The file's content never reaches an error, a log or a `Debug` text.
3. **Refresh** (facts 18-19), session form only (fact 16: the legacy session "cannot be refreshed automatically"). When less than 15 minutes are left (`REFRESH_WINDOW_S`, botocore's `_REFRESH_WINDOW = 15 * 60`; A-c7) and `refreshToken`, `clientId`, `clientSecret` are present and `registrationExpiresAt` lies ahead, OpenStation sends `POST https://oidc.<sso_region>.amazonaws.com/token` with `Content-Type: application/json` and exactly `{"clientId","clientSecret","grantType":"refresh_token","refreshToken"}`, unsigned, built by `auth::token_request` (the one place for netguard's SignIn purpose, brief §3a). A token that has already run out is refreshed too while its registration holds (as botocore does). `expiresIn` is read as a number or as numeric text. On any failure the old token is used while it is still valid ("The cached token may still be valid even if refresh fails", botocore); a token that has run out then gives the expired error. Stop during the refresh ends the sign-in ("signing in to AWS was stopped").
4. **Write-back** (fact 18, A-c6): after a successful refresh the file is replaced with exactly the fields botocore writes: `startUrl` and `region` (from the config), `accessToken`, `expiresAt` = now + `expiresIn` as `YYYY-MM-DDTHH:MM:SSZ`, `clientId`, `clientSecret`, `registrationExpiresAt` (kept as written) and `refreshToken`; other fields are not kept (botocore writes a new dictionary too). **Deviation from botocore, following brief §5:** when the answer has no `refreshToken`, the old one is kept (OAuth lets the old refresh token stand when no new one is issued).
5. **How the file is replaced.** `SystemEnv::write_atomic` now follows botocore's `utils.py` `JSONFileCache.__setitem__` (read on `develop` 2026-12-24: `tempfile.mkstemp(dir=self._working_dir, suffix='.tmp')`, write, flush, `os.fsync`, `os.replace(temp_path, full_key)`): a sibling temporary file `.<name>.openstation-<pid>-<n>.tmp` created new (`create_new`, never an existing file or link), on Unix with mode 0600 (Python's `mkstemp` documentation: "The file is readable and writable only by the creating user ID"; the rename gives the file this mode, so a 0644 file becomes 0600), flushed (`sync_all`), then `std::fs::rename` over the file (fact 50). On any failure the temporary file is removed and the old file stays. On Windows the new file takes the folder's inherited permissions. The error names the file and the system's reason, never the content. This changes every caller of `SystemEnv::write_atomic` (there is no other yet).
6. **The fallback of the brief's Question 1 is built beside the write-back.** The user has not answered Question 1 (may OpenStation write into the AWS CLI's cache?). The lead's note for the package asks for the write-back, so it is on; one constant (`WRITE_BACK` in `auth/aws/sso.rs`) switches to the fallback, in which the refreshed token is kept in memory only. The same memory copy is used when the write fails (a file in use, no permission): the request goes on with the new token; a failed write is not an error. The memory copy (in `Helpers::creds`, under the cache file's path) is used when its `expiresAt` is later than the file's, so a new `aws sso login` wins again; it keeps a rotated refresh token usable after its access token ran out. Tests for both paths: `sso_token_near_expiry_is_refreshed_in_memory_when_not_written_back`, `a_failed_write_keeps_the_refreshed_token_in_memory`. **For the user:** Question 1 stays open; if the answer is no, `WRITE_BACK` becomes `false` (and the brief's test is renamed as it says).
7. **Role credentials** (fact 20): `GET https://portal.sso.<sso_region>.amazonaws.com/federation/credentials?account_id=<id>&role_name=<role>` (both values encoded with SigV4's `uri_encode`, fact 2), header `x-amz-sso_bearer_token`, unsigned, built by `auth::token_request`. `roleCredentials.expiration` is milliseconds (divided by 1000; botocore: "milliseconds / 1000 = seconds"); credentials that have run out are refused. They are kept in `Helpers::creds` until 5 minutes before they run out (`REFRESH_MARGIN_S`), and forgotten after a 401/403 from the model provider. 401 gives the expired error (fact 20: "an invalid access token"); 429 "the AWS sign-in portal is asked too often (HTTP 429) for profile p: try again in a moment"; any other status "the AWS sign-in portal gave no role credentials for profile p (HTTP n): check that its sso_account_id and sso_role_name name an account and a role you are assigned to". No answer body is ever quoted.
8. **The expired sign-in** reads "The AWS sign-in (IAM Identity Center) for profile p has expired. Run `aws sso login --profile p`, then try again." (brief §3, wording after fact 21).
9. **`aws::profiles`** lists IAM Identity Center profiles as `sso-session N` (`ProfileHow::SsoSession(N)`) and `sso (legacy)` (`ProfileHow::SsoLegacy`). `ProfileHow::label` now returns `String` (it was `&'static str`); no other crate uses it.
- **`// ASSUMPTION:`** `auth/aws/sso.rs` `REFRESH_WINDOW_S`: botocore's 15-minute window; AWS states no rule for other programs (A-c7). `auth/aws.rs` `Profile::plan`: a profile naming an sso-session uses that section even when it also has a legacy `sso_start_url` of its own (AWS's page shows the two forms apart and says nothing about both at once; botocore refuses some such mixes, OpenStation does not check them).
- **Deviations from the brief:** the SSO code is in `crates/ai-core/src/auth/aws/sso.rs`, a private child module of `auth/aws.rs` (which was 1 350 lines), sharing its private `Files`, `Profile` and `keep`; `refreshToken` is kept when the answer has none (4); the refreshed token is kept in memory also when the write-back fails (6).

#### Azure CLI token source and the Azure OpenAI and Foundry presets (M8-3b-7)

Brief: [plan/m8-s3-clouds.md](plan/m8-s3-clouds.md) §9, §10.
1. **Azure CLI token source** (`ai_core::auth::azure`). `Auth::AzureCli { resource }`, JSON `{"type": "azure-cli", "resource": …}`. The command is `az account get-access-token --resource <resource> -o json` (fact 41: Anthropic's Foundry page uses `az account get-access-token --resource https://ai.azure.com --query accessToken -o tsv`; JSON output instead so the expiry can be read too; fact 42: `--output` defaults to `json`). From the answer `accessToken` and `expires_on` are read (fact 42: "It is recommended for downstream applications to use `expires_on` because it is in UTC."). The token goes into `Authorization: Bearer` (facts 40, 41) and into `CredCache` under `azure-cli:<provider>:<resource>`, used while more than `auth::REFRESH_MARGIN_S` (5 minutes, A-c7) is left; `auth::forget` drops it after a 401, so the client's one retry asks the CLI again.
2. **Running the CLI** (the lead's rule for the package wins over the brief's "shell, because `az` is `az.cmd`"): new `Env::run_limited(argv, &RunLimits { timeout, max_output, cancel })`; `SystemEnv` starts the program directly with `std::process::Command` (no `cmd /C`, no `sh -c`), stdin null, each output read by its own thread up to the cap, the end awaited up to the time limit, Stop honoured; on a limit or Stop the program is killed and the error names only the program and the limit. On Windows a program named without an extension that is not found as an `.exe` is started as `<name>.cmd`; Rust's standard library runs a `.cmd` through `cmd.exe` with its arguments quoted for it. The default method (used by `MapEnv`) answers as `Env::run` without a shell. `SystemEnv::run` is unchanged (the AWS sources keep it; the lead's decision above).
3. **The resource is checked before anything starts:** an `https://` address of letters, digits and `- . _ ~ : /` only, with a host (stricter than the brief's "no spaces or quotes", because a `.cmd` program still passes through `cmd.exe`, where `%`, `&`, `|`, `^` matter). Resource names for the addresses: lower-case letters, digits and hyphens (brief §10).
4. **Stop while the CLI runs is a stop.** The run gets the turn's Stop flag (`RunLimits::cancel`); when Stop ends it, `Client::turn` returns `TurnError::Cancelled` ("stopped"), not a sign-in failure telling the user to run `az login`: any sign-in error that comes back while the Stop flag is set is reported as stopped (one line in `client.rs` after `auth::apply`; it serves every sign-in source that waits, the AWS ones too).
5. **Nothing the CLI prints reaches an error message or a log** (the lead's rule; the brief's message quoted the first line of stderr). A failed run says "Azure CLI sign-in failed for <resource> (az ended with an error; what it printed is not shown). Run `az login`, then try again." (`SignInError::Expired`); an answer that is not the expected JSON says what is missing ("it is not JSON", "it holds no accessToken", "its accessToken is not a single word") without quoting it. A token with a control character or a space is refused (it would go into a header).
6. **Presets** (brief §10, facts 40, 41): `azure-openai` = OpenAI Responses at `https://my-resource.openai.azure.com/openai/v1` (requests to `/openai/v1/responses`, no `api-version`: "`api-version` is no longer a required parameter with the v1 GA API"), model `my-deployment`, `StoredKey(Header("api-key"))`; `foundry-claude` = Anthropic Messages at `https://my-resource.services.ai.azure.com/anthropic` (requests to `/anthropic/v1/messages`, `anthropic-version: 2026-10-21`, no `fallbacks` because the address is not `api.anthropic.com`; Foundry does not support them, fact 41), model `claude-opus-5-5`, `StoredKey(XApiKey)`. `auth::azure::openai_base_url(name)` and `foundry_base_url(name)` build the addresses from a resource name; `auth::azure::AI_RESOURCE` = `https://ai.azure.com` (facts 40, 41).
- **`// ASSUMPTION:`** `auth::azure::RUN_TIMEOUT` (60 s): OpenStation's choice; Microsoft documents no answer time. `auth::azure::MAX_OUTPUT` (64 KiB per output): OpenStation's choice, far above an answer's size. `auth::azure::NO_EXPIRY_S` (5 minutes when `expires_on` is missing or unreadable; brief A-c17): with the 5-minute margin such a token serves one request and the CLI is asked again for the next. `auth::azure::parse_answer`: `expires_on` read as a number or a string of digits (A-c17: Microsoft's page does not say which). `auth::run_within`: the Azure CLI's Windows entry point is `az.cmd` (brief §9; not checked against Microsoft's install pages).
- **Deviations from the brief:** `Preset::fields` and `Preset::build` (brief §10) are not added (M8-3b-4 adds the first field-driven presets); the two presets hold the example resource `my-resource`, and the address builders with the name check are in `auth::azure` for M8-3b-8 (or M8-3b-4) to call from `build`. **For that package:** until then `ai.provider.add preset=azure-openai` / `preset=foundry-claude` without `url=` makes a provider at `my-resource…`, whose requests fail with a network or 401 error that does not say the resource name is missing; `build` must route these two presets through `openai_base_url` / `foundry_base_url` and refuse a missing resource name. The CLI is started without a shell and with limits through `Env::run_limited`, not through `Env::run(argv, shell = true)`. Adding `Auth::AzureCli` needed an arm in `ai.provider.list` ("token from the Azure CLI (<resource>)") and in Preferences ▸ AI providers (i18n `AiPrefAzureCli`). For netguard (M8-3c1, §3a): `auth/mod.rs` has a `Command::new` site in `run_within` (behind `SystemEnv::run_limited`) beside the one `SystemEnv::run` reaches; each needs the `TokenHelper` guard and a row in the source-scan list (M8-3b-5c makes the two ways to run a program one; the lead's decision above).

### Release

#### cargo-fuzz workspaces for station-model and backup, and the nightly rows (REL-a3c)

Brief: [plan/release.md](plan/release.md), section REL-a3c, Approach C step 4 / H.5. Built on REL-a3a and M1-a3. No `// ASSUMPTION:` was added; no RAPID, RWS, robot or file-format fact is used beyond what REL-a3a's harness holds. No `src/` file of station-model or backup, no root `Cargo.toml` or root `Cargo.lock`, and no existing public item changed.
- **Facts used:** the libFuzzer dictionary format (https://llvm.org/docs/LibFuzzer.html, "Dictionaries", as quoted for M1-a3): `#` lines are comments, `\\` for backslash, `\"` for quotes, `\xAB` for hex bytes; `fuzzkit::libfuzzer::dictionary_entry` writes that form, and its test reads every entry back with a reader written apart from the writer. libfuzzer-sys 0.4.13 (`Cargo.toml` licence field in the local registry copy: "(MIT OR Apache-2.0) AND NCSA"); its panic hook aborts on any panic (M1-a3's reading of `src/lib.rs`). GitHub Actions expressions: a matrix property a row does not set reads as empty, and `||` gives the fallback (`${{ matrix.seed_files || '*.mod' }}`); taken from GitHub's expression syntax as M1-a3's workflow already relies on matrix fields (it worked in nightly run 51513292585, above).
1. **Dependency: libfuzzer-sys in `crates/station-model/fuzz/` and `crates/backup/fuzz/`.** `libfuzzer-sys = "0.4"` (locked at 0.4.13), licence "(MIT OR Apache-2.0) AND NCSA", the user's approval for CI-only fuzz targets (D12). Used only by the two fuzz workspaces (`[workspace] members = ["."]`), which the root workspace (`members = ["crates/*"]`) does not reach: `cargo metadata --offline --format-version 1 --no-deps` at the root lists `ai-core, automation-api, backup, codec, controller-api, controller-comms, fuzzkit, kine, mcp, openstation-app, program-ir, rapid-core, station-model, viewport, virtual-controller` (15, no fuzz package), and the root `Cargo.lock` is unchanged and names no libfuzzer-sys. `packaging/licence-policy.txt` already accepts NCSA for libfuzzer-sys with scope `ci`; no policy row was added. Never shipped.
2. **The fuzz workspaces' own `Cargo.lock` files**, seeded from the root `Cargo.lock` (a plain `cargo generate-lockfile` had resolved the crates shared with the program to newer versions than the root ships, glam 0.34.4 against 0.34.3 and serde_json 1.0.157 against 1.0.154 among them, so the nightly job would have fuzzed another dependency set than the program's). Made by copying the root `Cargo.lock` into each fuzz folder and resolving with `cargo metadata --offline --format-version 1 --manifest-path <fuzz>/Cargo.toml` (cached index, nothing built, no network): each printed "Locking 2 packages to highest Rust 1.100.1 compatible versions / Adding arbitrary v1.5.0 / Adding libfuzzer-sys v0.4.13" and dropped the root packages the fuzz workspace does not use. station-model's file holds 66 entries (64 from crates.io), backup's 12 (10 from crates.io). Every registry package in them except `arbitrary` and `libfuzzer-sys` is a (name, version) the root lock ships, so its licence is covered by the root's licence check; `fuzz_lock_uses_the_root_lock_versions` in each crate's `tests/fuzz_files.rs` keeps it so. The fuzzer's own two crates (licences read from each crate's `Cargo.toml` in the local registry), both versions the rapid-core fuzz lock already has: arbitrary 1.5.0 (MIT OR Apache-2.0) and libfuzzer-sys 0.4.13 ((MIT OR Apache-2.0) AND NCSA, the approved exception, scope ci). libfuzzer-sys's build dependency `cc` resolved to the root's cc 1.12.0 (with jobserver 0.1.35, find-msvc-tools 0.1.16, shlex), not to the cc 1.15.0 of the rapid-core fuzz lock; the resolution accepted it. Nothing new for [plan/licences.md](plan/licences.md). The licence test `crates/openstation-app/tests/licence_rule.rs` reads both new workspaces (it finds every `crates/*/fuzz/Cargo.toml`).
3. **Deviations from the brief and the lead's note** (smallest change that keeps the intent):
   - **Seven targets, not eight.** The brief lists `tar_parse`, `irc5_from_tar`, `cfg_parse`; the lead's note asks for as few targets as cover REL-a3a's entry points. `Irc5Backup::from_tar_bytes` starts with `TarArchive::parse` and reads every file entry's data and the backup index (`BackInfo::parse`), so `irc5_from_tar` covers the tar reader and the index; `tar_parse` and a backinfo target were left out. So libFuzzer can insert the index's structure into the index file inside a tar, `irc5_from_tar.dict` is the harness's archive tokens followed by its backup-index tokens (`>>TASK1: (`, `>>EOF:`, ` @ `, `PROGMOD\`, ...), each once (`irc5_from_tar_dictionary_has_the_index_tokens`). The `*.cfg` tokens are not in it (`from_tar_bytes` does not parse the `*.cfg` files). Part 21 has no target of its own: `import_step` parses every input with it first. The folder and transfer-package entry points read files on disk and stay with `tests/malformed.rs`.
   - **Stable rows on Linux only.** The brief has `import_fuzz` and `backup_fuzz` on ubuntu and windows, one run per format; the lead's note asks for 60 s per target on Linux only. Each example runs once for 60 s with all its formats on ubuntu-latest, so each format gets about 60 s divided by the number of formats (6 readers for `import_fuzz`, 4 for `backup_fuzz`); every part format and the backup readers still get their own 60 s in the cargo-fuzz rows. The brief's shape, once the CI allowance permits, is a `format` matrix field per row and a windows row per example. `stable-fuzz` became a matrix of `include:` rows (crate, example, os) with the rapid-core rows unchanged in effect; its crash-printing step prints every saved input in base64 whatever its ending, and the `.txt` descriptions in full.
   - **Two small step changes in `fuzz`:** the new rows set `seed_files: '*'` (the rapid-core row keeps the default `*.mod`), and `{target}` in `seeds` and `dict` stands for the target being run, because each part format has its own seeds and tokens.
   - **No artifact upload** (lead note L21): crash inputs are printed in base64 into the job log.
   - **Generated seed and dictionary files, with a drift test.** libFuzzer reads seeds and dictionaries from disk, but REL-a3a's seeds are built in code; they are written to `fuzz/seeds/<target>/` and `fuzz/dict/<target>.dict` by `tests/fuzz_files.rs` under `OPENSTATION_BLESS=1` (D18) and compared byte for byte otherwise. The same test checks that `fuzz/Cargo.toml` declares exactly the targets, that each target file runs its own reader and no other, that the `targets:` of the crate's cargo-fuzz row in `nightly.yml` list exactly those targets (`nightly_workflow_runs_every_fuzz_target`, so a renamed target fails locally and not in the next nightly run), and that the fuzz lock keeps the root lock's versions. Seed files are marked `binary` in a `.gitattributes` in each fuzz folder, because the root `* text=auto eol=lf` would turn the CRLF line ends of the synthetic backup text into LF.
   - **A new fuzzkit module.** The dictionary writer and the folder compare/write helpers went into `fuzzkit::libfuzzer` (`dictionary_entry`, `dictionary`, `compare_files`, `write_files`, and the readers `workflow_targets`, `lock_registry_packages`, `versions_differing_from_root`, all additive) instead of a copy in each crate's tests. rapid-core keeps its own dictionary writer (`tests/fuzz/dict.rs`).
   - **Inputs run on libFuzzer's thread.** rapid-core's targets use a 64 MiB thread for the oracle's recursion; the part and backup oracles have none. Under the address sanitizer frames are larger, so the cargo-fuzz targets do not impose the app's 2 MiB background-thread stack (said in each `common.rs`).
   - **libFuzzer `-timeout=2`** for the new rows, as the brief's H.5 says.

## Golden files across machines — 2026-12-24 (b)

The lead's decision, inside the tests of one crate (`virtual-controller`); no acceptance criterion changes. Files: `crates/virtual-controller/tests/common/golden.rs`, `tests/golden_rules.rs` (new), `tests/golden/machine.txt` (new), the 99 golden files, `.github/workflows/ci.yml`, `docs/testing.md`.

**What happened.** CI run 51520280677 (commit 46b8cde) failed in 52 tests, 17 on Windows and 35 on Linux, all of them a report of the virtual controller compared with its golden file (M4-c2). The files pinned every number to the last bit, and the numbers of a run depend on the platform's C library: the Rust standard library leaves the rounding of `sin`, `cos`, `atan2`, `powi` and their like unspecified. Seen in that run: the Windows runner gave other fingerprints of sampled traces than the development PC (another version of the same system's library); Linux also gave other last digits of cycle times and final joints (1.1006384771867426 s against 1.1006384771867428 s), a few more near a singularity (2.622363537803407 s against 2.6223635378033983 s), one zero that is -3.6e-15 there, and in one run the seventh digit of a cycle time (3.105425265145147 s against 3.105424999470314 s). M4-c2 had recorded this as [UNVERIFIED] and had found the same between a debug and an optimized build on one machine.

**Decision.**
1. **Two holds.** On the machine that wrote the files, in a debug build, a report must equal its golden text character for character (the exact hold): this is what pins the engine through a change that must not move anything. On every other machine and in an optimized build it must be close (the close hold): text and whole numbers agree; a number with a decimal point may differ by 0.002 plus 0.1 % of its size; a sampled trace may be one sample longer or shorter; fingerprints are not compared.
2. **Which machine wrote the files** is recorded in `tests/golden/machine.txt` as a fingerprint of its floating-point library: FNV-1a over the bits of 26 results per round (`sin`, `cos`, `tan`, `sin_cos`, `asin`, `acos`, `atan`, `atan2`, `hypot`, `ln`, `log10`, `exp`, `powf`, `cbrt`, `powi`) for 4 096 rounds of fixed inputs from SplitMix64, in the ranges the motion code uses. A machine with the recorded fingerprint takes the exact hold with nothing set; the engine's code has no part in the fingerprint. `OPENSTATION_GOLDEN_EXACT=1` demands the exact hold and fails with the reason where it cannot be had (for the development PC, whose C library a system update can change); `=0` takes the close hold anywhere. Blessing is refused on a machine with another fingerprint; moving the files is three written steps (run the tests there, delete `machine.txt`, bless every test in one run, and read that only last digits, fingerprints and `machine.txt` changed).
3. **No golden file per system, and never a file blessed from a CI result** (M4-c2's rule, kept): one machine writes, the others compare within the tolerance.
4. **A summary under each trace**, so that another machine checks the path and not only its length: per axis (or TCP coordinate) the lowest and the highest sample and the travel (the sum of the steps from sample to sample). These hardly move when a run takes a last bit longer or has one sample more. The 99 files were written again for it by today's engine on the machine that wrote them first; `git diff` shows 1 182 added lines (six per run: 181 runs of unit tests and 16 programs), every one a summary line, and no line removed or changed. So the files without their summaries are byte for byte the files whose SHA-256 M4-c2 recorded.
5. **The tolerance is far above what was seen, on purpose.** The widest difference between systems so far is 2.7e-7 s of a cycle time (0.005 % of what the close hold allows); between a debug and an optimized build on the development PC it is 1.2e-4 s near the shoulder singularity (2.5 %), then 0.2 %, and below 2e-9 for the other 195 runs. A run that takes another path or another time on some system differs by far more than 2 ms or 0.1 %, and a tolerance near the seen differences would fail CI whenever a runner's C library changes. A changed last bit is the exact hold's to find, on the development PC.
6. **Numbers the run printed** (the error line and the log) were rounded for a reader, so each may also differ by one of its last printed place (a time of 2.6235 s is "2.623 s" on one machine and "2.624 s" on the next). A number printed without decimals ("30 mm") is a whole number and must agree.
7. **Of a singularity minimum the distance is compared, not the time** (close hold only). Found by the optimized build: in six runs a move holds its minimum for a while (the wrist centre stays 1 365 mm from axis 1 through a vertical move), and the reported time is that of whichever sample rounds lowest, 0.02 to 0.37 s apart between the two builds. This is a finding about the engine, not about the tests: the "Closest approaches" list shows such a time. New package M3-c11 makes it the first moment the minimum is reached; the close hold can compare the times again after it.
8. **An optimized test run compares now** (close hold) where it compared nothing before, and the check that every test makes every run of its file runs there too.
9. **CI shows how far each system is from the files.** The Test step sets `OPENSTATION_GOLDEN_DEVIATIONS`; each compared run appends the share of the tolerance its most different number used; a step after the tests prints the widest twelve. A system that drifts is seen before a test fails.
10. **Working rule 11 and lead note L28** (docs/plan/README.md) carry the general rule to every package: a test never compares a computed floating-point result with a stored value bit for bit, as text with all its digits, or through a hash.

**For the user (reported, not hidden; the M4 brief asks for that).** The same program gives the same result on every computer to about a millionth of a second, not to the last bit, and a canonical execution log can differ between two systems where a time falls on the edge of a microsecond. Runs that are identical bit for bit on every system would need OpenStation's own versions of these functions in the motion code (a package of medium size, slower by a measured amount); it is not planned unless asked for.

**Checked (the development PC, Windows x86-64).** `cargo test -p virtual-controller` with `OPENSTATION_GOLDEN_EXACT=1`: 129, 4, 7, 9, 11 and 14 passed (174), 0 failed. `cargo test --release -p virtual-controller`: the same 174 passed, 0 failed; its deviations file has 197 runs: 83 the same to the last character, 3 that differ in fingerprints only, 111 with a number that differs, none beyond the tolerance. `tests/golden_rules.rs` (11 tests) pins the rules with the differences CI showed, and shows that a degree on one sample is seen by both holds and a last bit by the exact hold only. clippy with warnings denied is clean for the Windows, Linux and macOS targets; the format check is clean.

**[UNVERIFIED]** until the CI run after this change: the close hold on the Linux and Windows runners beyond each failing run's first difference (the failed run printed one line per test), and on macOS, which that run did not reach.

## Round 6 of the completion plan — 2026-12-24 (c)

Ten more packages of [completion-plan.md](completion-plan.md) were built, each checked and fixed, and integrated into `main` on 2026-12-24: REL-a3d, M8-3b-5c, M7-a3, M7-a2, M8-2a4a, M8-2a3, M8-2a4b, M2-b2, M2-b3, M2-a8. This entry holds their decisions, assumptions and sources as each package recorded them, and the lead's decisions taken at integration. No package of this round adds a crate, so there is no new ADR. Package commits: REL-a3d `bcb0973`, M8-3b-5c `815f347`, M7-a3 `ced83ec`, M7-a2 `7374989`, M8-2a4a `eddfcab`, M8-2a3 `ba3457d`, M8-2a4b `de880ee`, M2-b2 `0f9d024`, M2-b3 `9ef0d39`, M2-a8 `2fe07ff`. The entry "Golden files across machines" just above, working rule 11 and lead note L28 hold for every package from this round on; they are not repeated here.

**The lead's decisions at integration:**
- **Three places where two packages met** (lead note L27: both kept working on `main` first, with the smallest change):
  1. `crates/ai-core/src/client.rs`. The event-stream framing (M8-3b-3, on `main` since round 5) and the fallback chain (M8-2a4a) both changed how one turn is read. Now `Client::turn` calls `turn_framed`, which calls the chain's `turn_of` with the framing; `turn_chain` asks every entry in its own provider's framing. A Stop pressed during a sign-in that runs a program stays a stop inside the chain's error type and never starts a fallback. A damaged or cut-off frame at the end of a stream is a stream error, which a fallback may follow only when nothing of the answer was shown.
  2. `crates/openstation-app/src/ui/testkit.rs`. Typed keys (M2-a4's `frame_with`) and queued pointer events (M8-2a4b's `click_at` and `type_text`) are both kept: each frame takes the events queued for it.
  3. `crates/openstation-app/src/i18n.rs` and `tests/ui_headless.rs`. The strings and tests of M8-2a3, M8-2a4b and M2-a8 are all kept.
- **The speed figures of M2-b2 and M2-b3** were taken with other builds running on the development PC and are recorded with that caveat, as the packages say; they are not an acceptance result. The M2 performance box (a 1M-triangle glTF loads in under 5 s and orbits at 60 fps) stays open until M2-b5 judges it.
- **REL-a3d fixes the fault the nightly run found** in the STL reader's error text (nightly run 51513292585, round 5). Its nightly rows (the five station-model cargo-fuzz targets with the stricter oracle) cannot be built on the development PC; the lead starts the nightly fuzz job by hand after the push. Result: run 51531575974 (commit 5332c81, started by hand with `jobs=fuzz`) was clean, 60 s per target: station-model `import_step` 77 215, `import_sat` 61 365, `import_stl` 890 273, `import_obj` 968 457, `import_gltf` 1 217 098 runs; backup `irc5_from_tar` 1 021 474, `cfg_parse` 1 832 070, `osbackup_open` 885 500 runs (M7-a2's new target, built and run for the first time); rapid-core `lex` 53 791, `parse` 6 041, `roundtrip` 4 108 runs.
- **M7-a2 and M7-a3 are libraries.** Nothing in the window or the engine uses the station backup format (`.osbackup`, version 1) or the restore engine for station backups yet; M7-a5 and M7-a7 do. The format is frozen: its version rule is under M7-a2 below, and every frozen byte is pinned by a hand-written fixture (`osbackup::tests::format_1_bytes_are_frozen`). The codec row of docs/architecture.md gains `backup` as a user of `codec`. A controller restoring anything stays [UNVERIFIED] (A29).
- **M8-2a4a, M8-2a3 and M8-2a4b are checked against scripted providers only.** A live refusal, overload, quota answer and hand-over stay [UNVERIFIED] (M8-live).
- **M8-3b-5c makes the two ways to run a program for credentials one** (`crates/ai-core/src/auth/process.rs`). With it, the question round 5 recorded for M8-3c1 (which files start programs) has its answer: one file. The source-scan row for netguard is `ai-core/src/auth/process.rs: Command::new -> TokenHelper`; the guard belongs in `process::run`, which both `SystemEnv` methods call. Lead note L8 in plan/README.md still names `SystemEnv::run` in `ai-core/src/auth/mod.rs`; the briefs m8-s3-clouds §3a and m8-s6-everywhere already name `auth/process.rs`.
- **Integration run on `main` with this round's ten packages** (Windows, the development PC): `cargo fmt --all --check` and `cargo clippy --workspace --all-targets -- -D warnings` clean; `cargo test --workspace --no-fail-fast` with `OPENSTATION_GOLDEN_EXACT=1` (the virtual controller's golden files held exactly): 2 320 passed, 0 failed, 0 ignored, 76 suites. `openstation.cmd smoke` printed "smoke: window opened and closed cleanly" and "smoke run passed"; `openstation.cmd doctor` reported every row ok ("everything needed to build and run is in place").
- **CI.** Run 51528508218 (commit 388d151: round 5's docs and the golden-file change; the first run of the close hold on the runners): Linux 2 169 passed, Windows 2 180 passed, 0 failed, "smoke: window opened and closed cleanly" on both; macOS was given no runner, and for that alone the run counts as failed. The golden files on the runners: on Linux 77 of 197 runs equal the files to the last character and the widest run used 0.009 % of the tolerance (2.7e-7 s of a mark's time); on Windows 155 of 197, the widest at 3e-10 %. The run that holds this round's ten packages, 51531555720 (commit 5332c81), was green on all three systems: Windows 2 320, Linux 2 308, macOS 2 308 passed, 0 failed, "smoke: window opened and closed cleanly" on each; `bench_gate` "parse/module_5023_lines mean=-1.02% lower_bound=-2.68% confidence=95% limit=+20% result=ok", `parse_budget` "lines=5023 median=11.43ms min=11.20ms max=16.23ms budget=100ms". It is the first run of the golden files on macOS: 76 of 199 runs equal to the last character, the widest at 0.2 % of the tolerance (7e-6 s of a cycle time near a singularity); Linux 77 of 199 and 0.009 %; Windows 156 of 199. This settles the [UNVERIFIED] line of "Golden files across machines": the close hold passes on the Linux, Windows and macOS runners.
- **Rows added to packages.tsv since round 5:** M3-c11 (the time of a singularity minimum that a move holds is the first moment it is reached) and M4-c7 (a deep recursion of functions in expressions ends with its error in every build), both open.
- **Still asked of the user** (nothing waits for them, except the Windows switch): the NIST sample files (M2-c7), the IRB 1200 specification and the IRC5 Compact (M2-d1), making the repository public (CI allowance), the Windows build without Microsoft libraries (LIC-3's three points), Linux packaging and installer names, whether a renewed IAM Identity Center token may be written back into the AWS CLI's cache (M8-3b-5b), and, new from the golden-file change: whether runs should be identical bit for bit on every computer. They agree to about a millionth of a second today; bit-identical runs need OpenStation's own versions of the math functions in the motion code, a package of medium size, not planned unless asked for.

**Boxes this round.** No acceptance box is ticked. M8-2a3 delivers the last open part of the stage 2 usage box ("per provider"), and M8-2a4a with M8-2a4b the last open part of the stage 2 chat box ("a fallback model"). Both boxes stay open for the reason round 5 left the wire-formats box open: the parts done on 2026-12-21 are recorded in the milestone file without the tests that prove them (usage: budgets per chat, day and month in total, the warning at 80 %, the question at 100 %, the dated price table, the CSV; chat: streaming with Stop, retries with backoff, tools through the tool layer, Plan/Ask/Auto with change cards and 3D previews, the always-ask list). Each is ticked once those parts are recorded with their tests, with output from an integration run; a live refusal and hand-over stay [UNVERIFIED] either way. M7-a2's `every_single_flipped_byte_is_rejected` and `each_region_gives_its_message` are the unit-level proof of the M7 tamper box, which SC-M7-20 ticks (M7-a5, M7-a6). M2-b2 and M2-b3 serve the M2 performance box, judged by M2-b5. M7-a3's engine serves the M7 scope's "restore is atomic"; SC-M7-21 (M7-a5) drives its faults. REL-a3d serves the charter's "no known crash-level bugs" release box (ticked only at release) and the rule that errors are actionable messages.

**Plan decisions now implemented** ([plan/README.md](plan/README.md)):
- **D5** (one BVH): M2-b2 adds the ray query to the shared tree in `station-model`; picking, hover, the box selection's centre ray, the orbit pivot and the tool collisions use it through `viewport::pick::ray_mesh`. No second tree.
- **D11** (shared primitives) and **L25**: M7-a2 takes SHA-256 and hex from `codec`; the backup crate's private `sha256.rs` is untouched (ENG-2c removes it).
- **D12** (fuzzing): a new cargo-fuzz target `osbackup_open` in backup's CI-only fuzz workspace (M7-a2).
- **D16** (secrets in tests) and **L9**: `AiSettings::with_store` and `keys_in_memory` do not exist yet (M8-3c3 has not landed); M8-2a3 uses the brief's fallback, `AiSettings::in_memory()` and JSON text, so no test reads or writes a real setting, provider or key.
- **D18** (golden files): the seed and dictionary of `osbackup_open` are written by `tests/fuzz_files.rs` under `OPENSTATION_BLESS=1` (M7-a2).
- **D19** (`.ostation` versions) does not apply to the station backup format, which has its own version sequence (M7-a2).
- **D28** (command names): `playback.seek|play|pause|rewind` built by their owner, M2-a8; `ai.fallback` built by M8-2a4b.
- **L8** (netguard): one spawn site for credentials, `auth/process.rs` (M8-3b-5c; the lead's decision above).
- **L14** (command kinds): the four `playback.*` commands are `CmdKind::Setting`, not `Read` (M2-a8).
- **L23** (the BVH as built): the ray query with its bit-identical rule is added (M2-b2); the build was checked against the brief and not changed.
- **L27** (packages that meet): three places resolved by the lead (above); M8-3b-5c is the follow-up package that makes round 5's two program runners one.

**Assumption ids.** One new assumption: A-rename (M7-a3, `crates/backup/src/restore.rs`, `RENAME_WAITS_MS`). M8-3b-5c added none and moved one: "the Azure CLI's Windows entry point is `az.cmd`" (M8-3b-7, brief §9) moved from `auth::run_within` in `auth/mod.rs` to the `.cmd` lookup in `process::run`. `process::RUN_LIMIT` (60 s) and `process::OUTPUT_CAP` (64 KiB) were already in `process.rs` and stay there as OpenStation's choices (M8-3b-5a).

**Earlier entries this round changes** (the entries above stay as written):
- **Round 5, the lead's decision "Two ways to run a program with a time limit and an output cap", and the M8-3b-5a and M8-3b-7 entries:** made one by M8-3b-5c (below). `process::run_limited`, `auth::run_within`, its `watch`, `read_capped` and the `Output` type are gone. `Env::run(argv, shell = true)` on `SystemEnv` no longer runs `cmd /C`. The messages read the same for every source; three wordings changed (M8-3b-5c, below).
- **The M8 stage 2 entry** ("M8 stage 2: the assistant and its providers") gains the client-side fallback chain (M8-2a4a, M8-2a4b) and budgets per provider (M8-2a3) below. Before, only Anthropic's server-side `fallbacks` was sent, and budgets counted all providers together.
- **Round 5, M7-a1:** "`package::restore` ... (M7-a3 replaces its copy with the atomic restore engine)" is done: a package restore and a controller backup written as a folder go through `backup::restore`. `safe_path::create_staging_dir` stays public but is no longer used inside the crate.
- **Round 5, M2-b1, deviation "Load phases":** the window's import is now timed as `read`, `parse`, `weld`, `convert`, `add`, `draw` (M2-b3's `import_file_timed`), no longer `read`, `add`, `draw`.
- **Lead note L23** ("The ray query with its bit-identical rule is still M2-b2's to add"): added (M2-b2).

### M2: 3D station

#### Mesh caches, sort-based edges, the ray query on the shared BVH, shared meshes (M2-b2)

Brief: [plan/m2-perf.md](plan/m2-perf.md). No `// ASSUMPTION:` was added. No RAPID, RWS or robot-model fact is used. No new dependency, no network or process site (decision D6), no `.ostation` format change.
1. **Ray query added to the shared BVH** (under decision D5). `station_model::bvh::Bvh::ray_nearest(origin, dir, hit) -> Option<(triangle, t, u, v)>`, with the caller's triangle test as `hit`. Its result is bit-identical to testing every triangle in index order and keeping the first strict minimum `t`. Rules: (a) node boxes are widened by a pad of `1e-6 x max(1 mm, the tree's largest coordinate, the ray origin's largest coordinate)`; (b) the slab test is the viewport's (`viewport::pick::ray_aabb`; a direction component under 1e-12 counts as parallel); (c) the nearer child first; (d) a node is skipped only when its widened entry `t` is strictly greater than the best `t`; (e) a hit replaces the best when `t < best_t`, or `t == best_t` with a lower triangle index. `viewport::pick::ray_mesh` keeps its signature and its mesh-level box reject first, then uses the tree when the mesh has more than `BVH_PICK_MIN_TRIANGLES` = 2048 triangles; smaller meshes stay linear (the old loop is kept as `ray_mesh_linear`). Every caller (picking, hover, the box selection's centre ray, the orbit pivot, tool collisions) gains without change. Source: the brief's Approach 2; the threshold 2048 is the brief's OpenStation choice, not a measured optimum.
2. **The BVH build rule was checked against the brief before the query was added** (brief, "Who writes what": verify, do not change silently). `bvh.rs` as built by M3-b1a matches: a centroid median split on the longest axis of the centroid bounds with `select_nth_unstable_by` and `f32::total_cmp`, a leaf at 4 triangles or fewer or at depth 48, an explicit stack, node boxes the exact `f32` minimum and maximum of their triangles' vertices. Nothing to raise; the build was not changed. `kine::collide`'s tests pass unchanged.
3. **Mesh caches.** `Mesh` gains `bounds: Option<Aabb>` (computed by every constructor through one private `Mesh::assemble`, and by `append_transformed` as the union of the old box and the moved part's box, so appending many parts stays linear) and `edges: OnceLock<Arc<[[u32; 2]]>>` (built on first use, shared by clones, reset by `with_outline` and `append_transformed`, shared by `scaled` because the vertex pairs are the same). `PartialEq` and `Debug` stay hand-written and ignore the caches. `Mesh::prewarm()` builds the edges and the tree (for M2-b3's background thread). `unique_edges` packs each pair into one `u64` (`low << 32 | high`), sorts and removes duplicates: the same edges in the same order as the old set-and-sort (a property test against a copy of the old code).
4. **Shared meshes.** `Station::meshes` is `Vec<Arc<Mesh>>`; `add_mesh(Mesh)` wraps it; `mesh(id) -> Option<&Mesh>` is unchanged; new `mesh_arc(id) -> Option<Arc<Mesh>>` for holders that outlive a borrow (background threads, the renderer, a collision scene). Undo snapshots, trial copies and background edits no longer copy every vertex.
5. **Deviations from the brief**, each the smallest that kept its intent:
   - `display_edges()` keeps its `Vec<[u32; 2]>` return type (now a copy of the cache), and the zero-copy form is the new `display_edges_shared() -> Arc<[[u32; 2]]>`. Reason: `crates/station-model/src/step/assembly.rs` calls `display_edges().into_iter()`; with an `Arc<[..]>` return that still compiles, but clippy's `into_iter_on_ref` fails with warnings denied, and another package was changing that folder at the time. The render call site (`render/geometry.rs`) and `append_transformed` use the shared form. When the STEP work has landed, a later package may switch `merge_parts` to `display_edges_shared()` and then `display_edges()` to the `Arc` return.
   - The pad's scale is the tree's largest coordinate and the ray origin's largest coordinate (at least 1 mm), computed once per query, not a per-node extent: the rounding in a Moller-Trumbore test grows with the distance from the ray origin to the triangle, which a node's own size does not bound. It only adds work.
   - The brief's test `build_respects_leaf_size_and_depth_cap` is written (a 20 000-triangle soup: leaves of 1 to 4 triangles, depth at most 14, the cap constant 48); M3-b1a's `bvh_leaves_hold_at_most_four_triangles_and_every_triangle_once` stays. The brief's `empty_and_degenerate_inputs` was M3-b1a's to write (`empty_and_invalid_input_build_without_panicking`); the empty case of the ray query is in `ray_nearest_prunes_and_breaks_ties_by_the_lowest_index`.
   - `append_transformed_resets_the_caches` is a new test beside M3-b1a's `append_transformed_resets_the_bvh` (kept).
6. **Known limits, recorded rather than hidden.** (i) The tree leaves out triangles past index 2^31 - 1 (M3-b1a's bound, so that every index fits a `u32`); a mesh that large (over 24 GB of indices) cannot be loaded in practice, so the promise "identical to the linear loop" is stated for the triangles the tree holds. (ii) The identity also needs the caller's triangle test to place each hit point within the pad of its triangle's box. Two-sided Moller-Trumbore (`viewport::pick::ray_triangle`, parallel threshold `|det| < 1e-12 |e1| |e2|`) has a rounding error in `t`, `u`, `v` that grows with 1 / |det|: for a ray within about 1e-10 rad of a triangle's plane, a few metres away, the reported point can lie up to about 1e-4 times the origin's distance outside the triangle, while the pad is 1e-6 times the scale. If that triangle lies on a face of its leaf box, the tree can then return another triangle than the every-triangle loop. No test case found one (64 x 48 adversarial rays per run, plus 1 000 rays on the torus), and a camera pick practically never meets it; rays closer than the threshold are rejected as parallel by both paths. `Bvh::ray_nearest`'s doc comment states this condition. A pad growing with 1 / |det| would close it; not done, because the brief's rule needs no change for this package. (iii) Rule (d) (the strict skip) cannot be told apart from a non-strict skip by any test while the pad is on (the padded entry is always below the hit's `t`); it is kept as the brief states it. The pad itself is proved necessary: with the pad set to zero, `ray_nearest_equals_brute_force` fails.
7. **Speed** (the development PC, Windows, a discrete GPU, Vulkan backend, window 1280x800, the optimized program run with `--perf-check` and `--perf-check --unindexed`, "before" built from the package's base commit, "after" from the package; more other builds ran during the "before" runs than during the "after" runs, so part of the gain may be the lighter load: the lead's caveat above). The generated 1M-triangle torus (1 002 528 triangles): indexed, median frame 12.4 to 13.9 ms before and 7.7 to 8.2 ms after, load 0.364 s before and 0.254 s after, every mode passing both times; unindexed, median frame 62.6 to 71.3 ms before and 36.3 to 36.9 ms after (every mode still misses), load 0.921 s before and 0.656 s after. The empty-scene floor in all four runs: p50 1.6 to 1.8 ms, not capped. What is left per frame is mostly the focused part's exact world bounds (an f64 transform of every vertex) and the scripted-pointer marks, which M2-b4 removes. The time of one pick on the 1M torus was not quoted (`perf.report` holds it; `--perf-check` does not print it).

#### Import path: exact weld, one transform, timing, background prewarm, CSR adjacency (M2-b3)

Brief: [plan/m2-perf.md](plan/m2-perf.md). No `// ASSUMPTION:` was added: the package uses no RAPID, RWS or robot fact; the glTF rule it relies on is quoted below.
- **Exact weld of unindexed glTF primitives.** Only primitives without `indices` are welded (legal per glTF 2.0 §3.7.2.1: "When `indices` property is not defined, attribute accessors' `count` indicates the number of vertices to render."); indexed primitives keep the file's vertices. Key: the bits of `p + 0.0` (folds -0.0 into +0.0, changes nothing else); one sort of `(key, index)`; each group keeps its first vertex's own value (bit-identical to the file); groups are numbered in order of first occurrence, so a primitive without repeats keeps its order. Strips and fans use the remapped indices. A non-finite coordinate is refused before the weld, so the error names the vertex as the file counts it. This follows the brief's recommendation (plan/m2-perf.md, question 2, part of the critic's Q22). The package found no recorded answer of the user to that question and asked for confirmation that the weld is approved. The user's decision 5 in "User decisions on the plan" (readings of acceptance text left to the project) settles the M2 60 fps reading of Q22; it does not name the weld. The question was put to the lead at integration: whether it is the project's to settle or the user's to answer.
- **One transform for glTF.** `read_gltf` appends each primitive with `ImportOptions::transform() * world` (one transform and one copy); `import_bytes` no longer transforms glTF a second time. STL, OBJ, STEP and SAT are unchanged (their bit-exact tests untouched). glTF results change by `f32` rounding only; every glTF test uses a tolerance or compares against the composed matrix.
- **Import timing.** `station_model::import::{ImportTiming, import_file_timed}` (`read`, `parse`, `weld`, `convert` as plain `Instant` stamps); `import_file` and `import_bytes` keep their signatures. `parse` is the reader's time minus the weld and the conversion it did. `state::read_part_timed` is the app's sibling of `read_part`; the window's import uses it, and `perf.report` lists the phases.
- **Background prewarm.** `AppState::prewarm_in_background(MeshId) -> Option<JoinHandle<()>>` builds `Mesh::prewarm()` (display edges and BVH) on a named std thread for meshes above `viewport::pick::BVH_PICK_MIN_TRIANGLES` (2048, the pick threshold M2-b2 set); `prewarm_all_in_background() -> Option<JoinHandle<()>>` builds every such mesh in turn on one thread (one thread per mesh would start a burst of threads when a station of many parts opens). `prewarm_in_background` is called after every import (`add_imported`), `prewarm_all_in_background` after every station load. The thread is started with `std::thread::Builder` (no panic when no thread can be started: the caches are then built on first use, as before). It is not a window task (no progress bar, nothing to cancel): the work is silent, and a pick that comes first simply waits for the build (`OnceLock::get_or_init`). No network, no child process.
- **Deviation: prewarm after load sits in `archive::load_file`** (one line), not in `state.rs` as the brief's file list suggests, so every load path gets it: the window's Open, the engine and hook `open`, and the recovery restore. `load_text` (used by in-memory round trips) does not prewarm.
- **Deviation: `FaceIndex` as CSR over edges.** Built from one sort of `(edge key, triangle)` pairs into two compressed lists: the triangles of each edge side by side (`edge_tris`, `edge_start`) and the edges of each triangle (`tri_edges`, `tri_start`). The neighbours of a triangle are read from these on demand instead of being stored as one list per triangle, so memory stays linear in the triangles even where many triangles share one edge (stored neighbour lists grow with the square of that number, as the old hash-map version did). The neighbour multisets are exactly the old ones (a property test against the old version). Public API kept (`FaceIndex::build`, `snap`, `face_outline`). OpenStation's limit: at most `u32::MAX / 3` triangles are covered (three pairs each must count in a `u32`); triangles beyond have no neighbours. No real part comes near it.
- **Deviation: the perf phases of the window's import.** The phases M2-b1 recorded were `read` (read, parse and convert together), `add`, `draw`; they are now `read`, `parse`, `weld`, `convert`, `add`, `draw`. M2-b1's test `tests/ui_headless.rs::an_import_in_the_window_is_timed_for_perf_report` follows the new list and also asserts that an indexed file's `weld` is 0 and its `read`, `parse` and `convert` are above 0.

#### Viewport playback commands `playback.seek|play|pause|rewind` (M2-a8)

Brief: [plan/m2-display-snap.md](plan/m2-display-snap.md), section 8; decision D28 (the names belong to M2-a8). No `// ASSUMPTION:` was added: the package uses no RAPID, RWS, robot-model or file-format fact.
- **Playback state belongs to the facade.** The window's three fields (`play_t`, `playing`, `play_rate`) moved into `AppAutomation::playback: hook::Playback { t, playing, rate }` (default 0, false, 1.0), so the engine, the hook and the window read and write one position. `AppAutomation::seek(t)` clamps `t` to the run, stores it and sets the robot to `program::joints_at(trajectory, t)`; the window's `apply_playback` and the commands call it. `trial_copy` gives a stopped default (a copy has no run).
- **Kinds.** All four commands are `CmdKind::Setting`, `edits: false`: a view of the last run, as the Run panels' slider (brief section 8). `api::tests::every_command_has_a_deliberate_kind` lists `playback.*` under Setting. They move the shown robot as `robot.joints` does (Controller, lead note L14), but L14 is about not counting robot moves as Read; Setting is not Read, and the brief names Setting.
- **Refusal order.** Without a run, every command answers `there is no run to play back — simulate first (simulate, or Simulate in the window)` (`hook::PLAYBACK_NO_RUN`), with or without a window. `playback.play` then checks `rate=` (a number above 0), then the window (`ctx.settings` is `None` → "playback runs in the OpenStation window; use playback.seek here …", the pattern of `perf.orbit`), then that the run recorded motion (two samples or more).
- **A run made outside the window leaves playback at its end.** The hook's `simulate` (station and backup), and so the engine's `simulate`, leave the robot at the run's final joints; playback now records that position (`t = cycle`, paused), so a `playback.play` afterwards starts from the beginning, as the Play button does at the end. Loading a station or a backup through the facade, and `station.new`, rewind playback (paused at 0, the rate kept). The window keeps its own rule (a finished run starts playing at 0, `install_run`).
- **Deviation: slider drags.** The brief says the slider builds `playback.seek t=`. Running the command on every frame of a drag would put dozens of lines in the Command line per scrub, so while the slider is dragged the robot follows through `AppAutomation::seek` directly (the code the command runs), and one `playback.seek t=<value>` is run when the slider is let go, clicked or moved by a key. One shared function (`ui::simman::play_row`) draws the Play/Pause button and the slider for the station's Run panel and the backup's Run tab.
- **Deviation (additive): Go buttons and Resume.** The closest-approach Go buttons (station and backup) also run `playback.seek t=`, and the Simulations card's Resume/Toggle runs `playback.play|pause` (through the same `toggle_play`). The collision list's Show button, Stop, Pause all and the controller card still set the fields directly (they are not in the brief's list); they read and write the same `AppAutomation::playback`.
- **Commands that change nothing keep a backup's typed fields.** Once Play/Pause, Rewind, the slider and the Go buttons ran through `run_call`, its `after_call` reset an opened backup's RAPID text tab and move form (`CellUi::after_edit`) after each of them, so RAPID typed but not applied was lost on a Play click. `after_call` now calls `after_edit` only for a command whose spec has `edits: true` (or a name the engine does not know: the window's own, taken as a change); every other command only keeps the selection valid (`CellUi::after_command`). The text tab and the move form already reload when the backup's revision moves, so an edit still refreshes them. This also stops `select`, views and other non-editing commands typed in the Command line from discarding the typed text.
- **`run_call` already passes the window's settings** (`ui/console.rs`: `Ctx { settings: Some(&mut self.settings) }` for every command it does not intercept), so `playback.play` from the window, the Command line and the window's buttons reaches its handler with a window; nothing had to change there.

### M7: backups and portability

#### Station backup format 1: strict tar, canonical headers, frozen manifest (M7-a2)

Brief: [plan/m7-backup.md](plan/m7-backup.md). A library (`backup::osbackup`: `create`, `open`, `open_file`); the commands `backup.create|verify|restore` come with M7-a5. No `// ASSUMPTION:` was added: the package uses no RAPID, RWS or robot fact; the tar layout is the crate's existing writer and the Windows name rules are M7-a1's (`safe_path`).
- **The format, as frozen by the tests.** `osbackup::tests::format_1_bytes_are_frozen` holds a hand-written five-member backup, byte for byte; its SHA-256 values and tar header checksums were computed with .NET's SHA256 class and a separate byte sum, not with the crate.
  - One uncompressed tar file, always the ustar dialect of the crate's single tar writer (`tar::testkit::archive(.., Dialect::Ustar)`), in one canonical header form: the name (and for paths over 100 bytes the prefix field, split at the last `/`), mode `0000644\0`, owner and group `0000000\0`, size `%011o\0`, the fixed time field `15304621247\0` (no real time stamp: the same content gives the same bytes), checksum `%06o\0 `, type `'0'` (file) or `'5'` (folder, size 0, name ending in `/`), magic `ustar\0` and version `00`, every other byte zero. Data padded with zeros to 512 bytes.
  - Members: `OSBACKUP.txt` first; payload files and folders sorted by stored name in byte order; `MANIFEST.sha256` last; then exactly two 512-byte zero blocks and the end of the file.
  - Stored names: only bytes 0x20-0x7E; every byte of the UTF-8 path outside that range, and `%`, is `%XX` in upper-case hex; nothing else is escaped, so each path has exactly one stored form (a lower-case or unneeded escape is refused when read). A path whose stored form does not fit ustar's prefix (155) and name (100) fields is refused by `create` (`NameTooLong`).
  - `OSBACKUP.txt`: UTF-8 `key: value` lines ended by LF, in this order: `format: openstation-station-backup`, `version: 1`, `created-by: <value>`, `robotware: <value>` (only when given), `station: <file name>`, `note: This is an OpenStation station backup, not a RobotWare backup. It cannot be restored on a controller.` Unknown keys and lines without `: ` are ignored when read; a known key given twice is refused.
  - `MANIFEST.sha256`: one `<64 lower-case hex>  <stored name>\n` line per file member including `OSBACKUP.txt` (folders are not listed), sorted by stored name in byte order, each once; then `<hex>  MANIFEST.sha256\n`, the SHA-256 of every manifest byte before that line. No blank lines, no other whitespace; upper-case hex is refused.
  - Files under `geometry/` are named `geometry/<SHA-256 of the file>.json` (`create` refuses another name; `open` reports `GeometryName`).
- **Version rule** (stated in the module documentation). The format version is its own sequence starting at 1, separate from the `.ostation` `VERSION` (decision D19 does not apply). Frozen for every future version: the container rules, the name escaping, `OSBACKUP.txt` first with its `format:` and `version:` lines, and the manifest's syntax and last place, so that a reader checks integrity before it reads the version. A later version may add members and keys and change the payload; it raises the number. A reader refuses a higher version (`NewerFormat`) after the integrity checks and reads every version up to its own.
- **One verification path, in the brief's order:** the size cap; the first name; `parse_strict` (checksum, then the header byte for byte against the writer's header for its name, size and type; zero padding; the entry cap); the manifest last, followed by exactly 1 024 zero bytes and the end; the manifest's syntax and its own checksum; every listed file's hash, then missing and unlisted files; `OSBACKUP.txt` first, this format, a version this program reads; decoded names through `safe_path::check_all`; geometry names.
- **Choices where the brief left room:**
  - `parse_strict` returns its own error type, `tar::StrictError` (with `tar::HeaderFault`), so that `TarError`, which the controller-backup reader wraps, is unchanged. Every variant carries the entry and a byte offset; for a header that is not canonical the offset is the first byte that differs.
  - The strict reader accepts only names of printable ASCII that are plain relative paths (no `..`, `.`, `\`, empty part, leading `/` or drive), a file name not ending in `/` and a folder name ending in exactly one `/`. `create` refuses a file path ending in `/` (`BadInput`) before `safe_path`, which would read it as a folder, so that the writer never makes a backup the reader refuses.
  - A file whose first 13 bytes are more than one byte away from the name `OSBACKUP.txt\0` is refused at once as "not an OpenStation station backup" (a controller backup `.tar`, a zip, a text file). One byte off is read on as a damaged backup, so a single flipped byte in the first header still gets the header message.
  - A failed manifest self-check names no line (`line: None`): which line changed cannot be known; the message gives where the manifest starts.
  - The same file member twice in the archive is refused (`UnsafePath`, `Duplicate`) before any hash is trusted, so a second copy can never slip past the manifest.
  - The order of the payload members between the first and the last is not checked when reading: every byte is still covered by the header checks, the manifest and the padding rule.
  - Error variants and fields beyond the brief's list, so that every refusal says where: `BadName`, `GeometryName`, `NameTooLong`, `BadInput` (things `create` cannot write); offsets on `Tampered`, `Unlisted`, `Missing`, `ManifestDamaged` (with a short reason), `NotABackup` (with the reason), `UnsafePath` (an offset when reading) and the `HeaderFault` on `HeaderDamaged`.
  - Names in messages are shown decoded and, past 96 characters, by their start and length (`safe_path::shown`, new; the rule `safe_path::message` already used).
- **SHA-256 from `codec`** (decision D11, lead note L25): the backup crate depends on the workspace crate `codec` for `codec::hash::sha256` and `codec::hex::encode`. No streaming hasher was needed (`open_file` checks the size, reads at most the cap plus one byte, then calls `open`), so none was added. The private `backup/src/sha256.rs` is untouched (ENG-2c removes it). docs/architecture.md: the `codec` row gains `backup`.
- **Fix found on the way.** `tar::build` and the ustar header writer split a path over 100 bytes with `path[..path.len() - 1]`, which panics when the last character is not ASCII. The split now works on bytes (`tar::ustar_split`, shared by `build`, the writer, `parse_strict` and `osbackup::create`); the writer's field copy no longer panics on text that does not fit (callers check first). Pinned by `tar::tests::ustar_split_cuts_at_a_slash_and_never_inside_a_character`.
- **Malformed-input harness.** A fifth target `Osbackup` (tag 4, name and file ending `osbackup`) runs `osbackup::open`, so every input also goes through `parse_strict`; its oracle wants "station backup" and "byte" in every refusal and at most 400 characters. A new cargo-fuzz target `osbackup_open` (nightly CI only, `nightly.yml` row `crate: backup`), its seed and dictionary generated by `tests/fuzz_files.rs`; the fuzz workspace's `Cargo.lock` gains `codec`.
- **New public items** (all additive; no existing public item changed): `backup::osbackup` (`FORMAT`, `VERSION`, `EXTENSION`, `HEADER_FILE`, `MANIFEST_FILE`, `GEOMETRY_DIR`, `NOTE`, `Header` with `Header::new`, `BackupError`, `Verified` with `header`, `files`, `dirs`, `into_parts`, `create`, `open`, `open_file`); `backup::tar::{StrictError, HeaderFault}`, `TarArchive::{parse_strict, tail, tail_offset}`, `TarEntry::{header_offset, data_offset}`; `backup::safe_path::shown`. The module documentation pointed to the package's notes for the format's decisions; with this entry it points here (a comment-only change made with this round's documentation).

#### Atomic restore engine: marker rule, journal recovery, fault injection (M7-a3)

Brief: [plan/m7-backup.md](plan/m7-backup.md).
- **One folder-level atomic writer** (`backup::restore`, new; the brief's Approach C): `restore_tree(tree, dest, Existing, &Limits, Fault) -> Result<RestoreReport, RestoreError>`, `create_tree(tree, dest, &Limits, Fault)` (no marker, refuse only), `recover(dest) -> Result<Option<String>, RestoreError>`, `MARKER = ".openstation-restore"`. `package::restore` and `Irc5Backup::export_dir` now write through it. Files go through the app's `fsutil::write_atomic`; folders through this engine.
- **Steps.** Paths go through `safe_path::check_all` plus the size and count caps, and a tree holding the marker's name at its top is refused, all before anything is written; a file or a link at the destination is refused; parent folders are created; `recover(dest)`; the destination is classified (missing / empty / marked; with `Replace` a non-empty folder without a plain-file marker is refused: "OpenStation only replaces a folder it restored itself"); the stage `.<name>.osrestore-<pid>-<n>` is made with `create_dir` (a taken name is skipped, never reused or deleted); every file `create_new` + `write_all` + `sync_all`, then the marker, then every file and the marker read back and compared; a missing destination is one rename; an existing one is swapped under a journal.
- **Swap with a holder folder** (a deviation from the brief, same intent). The brief renames the old destination to `.<name>.osold-<pid>-<n>` after checking that the name is free. Here that name is a holder folder made fresh with `create_dir`, and the old destination is renamed into `holder/<name>`, so the rename's target certainly does not exist (no window between check and use). The journal `.<name>.osrestore.journal` (`create_new`, synced) holds three lines: `openstation-restore-journal 1`, `stage: <name>`, `old: <holder name>`.
- **An empty destination is swapped like a marked one** (a deviation). The brief removes an empty destination with `remove_dir` just before the final rename. Here it is moved into the holder under the journal and removed after the swap, so a crash in that window cannot lose the empty folder either. Source: `std::fs::rename` documentation (the brief's Fact 18): on Unix the target may be an empty folder, on Windows only where the file system supports the newer rename; never renaming onto an existing folder makes all systems behave alike.
- **An empty destination is never removed with content.** It is judged empty once, before the stage is written and read back, which can take long; a program may save into it meanwhile. So it is looked at again just before it is moved aside (content found: the restore is refused with "not empty", the file stays, nothing is left beside it), and after the swap it is removed with `remove_dir` (the brief's call: it refuses a folder with content), then the holder. If it gained a file in the instant between that look and the move, the restore is still complete and the holder is kept and reported (`leftover`, with the note "check it before deleting it"). Only a folder classified as marked and still holding the marker is removed with `remove_dir_all`. `recover` does the same when it finishes an interrupted swap: `remove_dir_all` only when the old folder holds the marker, otherwise `remove_dir`, and a folder that is not empty is kept and its place named in the message.
- **Rollback.** A failed rename of the stage into place moves the old folder back at once; if that also fails, the journal and the stage stay and the error (`RollbackFailed`) says where the old folder is; `recover` moves it back later. After a successful swap the journal is removed, then the holder (for a marked folder `remove_dir_all`, which does not follow links: the brief's Fact 20; for an empty one `remove_dir`, above); a holder that cannot be removed is reported (`leftover`, and a note), and the restore is still complete. A journal that cannot be removed after a successful swap is a note, and the next `recover` finishes it.
- **`recover` acts only on what the journal names**, and only when both names have the exact form a restore into this destination gives them (`.<name>.osrestore-<digits>-<digits>`, `.<name>.osold-<digits>-<digits>`) and are plain folders. Destination missing and old folder present: moved back (undone). Destination present, stage gone, old present: old removed (finished). Destination present, stage present, old gone: stage removed. Ambiguous states (destination, stage and old all present; or neither destination nor old) change nothing and return an error saying what to do; a restore does not go on while such a journal is there. Stage or holder folders without a journal (a crash before the journal was written) are listed in the report's notes and never deleted.
- **Rule for deletion:** a restore deletes only what it created in this run (its stage, its holder, its journal), plus what an interrupted restore's journal names, as above.
- **Controller backups get no marker** (`create_tree`): a folder export must hold the backup's files only (the existing E2E SC-M7-02 compares the exported file set with the original's). Such a folder cannot be replaced later.
- **A package restore reads once.** `package::read_verified` reads the manifest once, every listed file once (capped, hashed) and the label (capped like one file, not counted in the listed files' total), and hands those bytes to `restore_tree`; `verify` runs the same function and drops the bytes. Before, a package was checked and then its files copied again, so a file changed in between was restored unchecked. Two edges where `verify` and `restore` could disagree were closed: a manifest may not list `.openstation-restore` nor any path under a folder of that name, ignoring ASCII case (refused like the package's own file names, by `verify`, `restore` and `create` alike; the engine refuses both too); and `package::restore` hands the engine caps raised by the label and the manifest it adds (one entry each, their bytes on the total, the file cap at least the manifest's size), because `read_verified` applies the caps to the listed files only. A test restores at exactly the caps `verify` accepts and checks that one byte or one file less makes both refuse. `package::restore` keeps refusing a file or a folder with content as `DestinationExists`; an empty folder is now accepted.
- **`Tree` gains `replaced: Option<&BTreeMap<String, Vec<u8>>>`** (an addition to the brief's struct) and a constructor `Tree::new(files, dirs)`: a controller backup export writes its edited modules without copying every file in memory. A replaced key that is not in `files` is refused.
- **Fault injection** (`#[doc(hidden)] Fault`; each variant is documented as "error", where the step fails and the restore cleans up, or "crash", where nothing is cleaned up and `recover` deals with it): `AfterFiles(k)`, `AlterStagedFile` (a staged file changes before the read-back), `CrashAfterStaging`, `BeforeSwap`, `BetweenRenames`, `SecondRename`, `AfterSwap`, `RemoveOld`; `Fault::every(n)` lists them all. Two more simulate another program, not a failing step, and are not in `every`: `DestGainsFile` (a file saved into the destination before the swap looks at it again) and `OldGainsFile` (a file saved into the old folder as it is moved aside); they write `SAVED_MEANWHILE` (`#[doc(hidden)]`). The brief named `None`, `AfterFiles`, `BeforeSwap` and `BetweenRenames`; the others were added so that every step is covered.
- **`RestoreReport` gains `notes: Vec<String>`** (an addition): sentences about an undone or finished earlier restore, leftovers, a journal that could not be removed.
- **New public items:** the module `backup::restore` (`Existing`, `Tree`, `Fault`, `RestoreReport`, `RestoreError`, `MARKER`, `restore_tree`, `create_tree`, `recover`; `#[doc(hidden)]` `SAVED_MEANWHILE` for the two race faults); `PackageError::Restore(RestoreError)`; `Irc5Error::Write(RestoreError)`. Nothing removed. `safe_path::create_staging_dir` stays public but is no longer used inside the crate.
- **`// ASSUMPTION:` A-rename** (`crates/backup/src/restore.rs`, `RENAME_WAITS_MS`): a failed folder rename is retried after 50, 100, 200, 400 and 800 ms when the error is "access denied" or, on Windows, a sharing violation (Win32 error 32), before giving up and rolling back. A defensive choice for virus scanners, indexers and sync clients that hold a handle for a moment, not from a Microsoft source (as the brief says). Seen on the development PC: a folder holding a file opened with `share_mode(0)` cannot be moved on Windows 11 ("Access is denied. (os error 5)"), and the restore refuses after the retries with "a program may have a file in it open: close it and try again". That refusal (`InUse`) is given only on Windows and only for "access denied" or a sharing violation; any other failure of the move aside (and every one on Unix, where an open file does not stop a move) is `Io` with the action "move aside". Both name the folder once (an `Io` whose path is the destination says "it was left as it was"), so a long path keeps the message short.
- **Known limit, stated in the module documentation:** two programs restoring into the same folder at the same time are not coordinated (the journal of a running restore would be read as an interrupted one).
- **Not synced:** directory entries are not synced after a rename (std has no portable way to open a folder for syncing on Windows); a power loss right after a rename may in principle lose the rename itself, which `recover` then sees as an earlier state. Not tested.

### M8: the assistant

#### The fallback chain in ai-core (M8-2a4a)

Brief: [plan/m8-s2.md](plan/m8-s2.md) (facts numbered as there). Belongs with the M8 stage 2 entry. No `// ASSUMPTION:` was added; the readings of the brief's table that are not provider facts are recorded here.
1. **Data model.** `ai_core::providers::FallbackTarget { provider: Option<String>, model: String }` (`None`: the same provider) and `Provider.fallbacks: Vec<FallbackTarget>`, at most `MAX_FALLBACKS` = 3. JSON: `{"provider": id, "model": m}`, or `{"model": m}` for the same provider; an entry without a model is left out, an empty provider is the same provider, entries past the third are not read, a missing or non-list `fallbacks` reads as none (old files load). `Provider.timeout_s` from the brief's struct sketch is M8-2a6's and is not added here.
2. **The chain.** `Client::turn_chain(&self, chain: &[Provider], req, cancel, on_event) -> Result<Turn, TurnError>`; the first entry is the primary and is asked exactly as `req` says, each fallback with its own model, `max_output` and `effort`. Every entry runs through `Client::turn`'s own code (retries, `auth::apply`, the one sign-in again after a refused cached credential), so the chain adds no retry and no sign-in of its own (the M8-3b-2 retry is not doubled). Internally `Client::turn` became `turn_of`, which returns the error plus whether a chain may go on; `turn`'s signature and behaviour are unchanged. (How the framing joins in: the lead's decision above.)
3. **When the chain goes on** (`ai_core::client::FallbackReason`, the table of brief Approach 1). Errors count only after the provider's own retries and only when nothing of the answer was shown; a decline counts even after its words were shown.
   - 429 rate limit or ramp limit: `RateLimited`, any next entry.
   - 429 about money (`quota()`'s keywords, among them `spend_limit`, which matches the spend cap's `enforced_spend_limit_reached`, Fact 34) and Anthropic's 400 whose message starts with "You have reached your specified API usage limits" (Fact 16): `Quota`, only an entry of another provider id.
   - 500, 502, 503, 504, 529: `Overloaded { code }`; a retryable error inside the stream that retries could not cure (overloaded, server error, an answer cut off): `Overloaded { code: None }`.
   - A connection that failed after its retries (`HttpError::Io`): `Network`, only an entry of another provider id at another address (an entry on this computer qualifies as any other). Telling a missing name from a refused connection or a time-out needs the WinHTTP codes of M8-2a6; until then every `Io` failure is `Network`.
   - 404: `NotFound`, any next entry.
   - A decline (`Stop::Refusal`): `Refused { category }`, except `reasoning_extraction` (Fact 27: "A `reasoning_extraction` refusal takes the first option only", which is removing or rephrasing the declined turn) and `general_harms` (Fact 28: server-side fallback "never retries a `general_harms` or `reasoning_extraction` refusal" on the 5.6 models; OpenStation does not route around that on any provider). When the declined request carried Anthropic's server-side `fallbacks` (new `providers::anthropic::server_fallbacks(p, model)`, the same rule `request` uses), the server already tried: the chain goes on only when the decline names `recommended_model` (Fact 4, "When no fallback runs ... The fallback model is rate limited or overloaded"), and then asks that model on the same provider first, then the configured chain.
   - Never: other 400s, 401, 403, other statuses (408, 409, 413, 422, 501, ...), a failed sign-in (`TurnError::SignIn`), Stop, an address that cannot be read, and a system without HTTPS (setup errors a fallback would hide; brief "Rejected (b)").
4. **What a chain returns.** An entry already asked for the same (provider, model) is not asked again. Each switch sends `Event::Fallback { from: (id, model), to: (id, model), reason }` (the reason in words, `FallbackReason::words`, for example "was overloaded (HTTP 529)") and then an `Event::Notice` with `client::fallback_words`: "claude-opus-5-5 (anthropic) was overloaded (HTTP 529); asking gpt-6.2-sol (openai) instead". The returned turn carries every entry's attempts in order: a declined entry's attempts with their tokens (billed, Fact 6), a failed entry as one `AttemptOutcome::Failed` attempt with no tokens, then the answering entry's. When no entry answers, the last decline is returned as it came (the caller already keeps a declined turn out of the history, M8-2a0) with the last error as a notice; else the last error. An empty chain is `TurnError::SignIn("no provider is set up for the assistant")`.
5. **App, mechanical only.** `fallbacks: Vec::new()` in the provider `ai.provider.add` builds; the session's event match shows `Event::Fallback` as its notice text. (M8-2a4b switches the session to the chain.)
6. `lib.rs` was not touched (two other packages edited ai-core at the same time): the new names are reached as `ai_core::client::{FallbackReason, fallback_words}` and `ai_core::providers::{FallbackTarget, MAX_FALLBACKS}`.
- **Readings of the table that are not provider facts** (OpenStation's): "only to a different provider, or a local one" (network) is read as another provider id at another address; a provider on this computer is another provider like any other. Leaving out the same address too is OpenStation's choice (two provider ids on one server cannot reach it either). 408 and 409 are retried by `Client::turn` but are not in the brief's table, so they never fall back. A stream that was cut off without an error event ("the answer ended before it was complete", retryable) counts with "overloaded in stream".
- **Deviations from the brief:** `turn_chain` takes the conversation as a `ChatRequest` for the primary and builds the fallbacks' requests from it (model, `max_output`, `effort` of the entry); the brief's signature names only `req`. The test list gained `fallback_statuses_follow_the_table`, `unreachable_providers_are_left_out_by_id_and_address`, `unreachable_provider_falls_back_past_its_address`, `overload_in_the_stream_falls_back_only_before_text`, `backoff_is_one_two_four_eight_seconds` and `stop_during_a_chain_stays_a_stop`. Dropped connections and stream errors are retried after the fixed 1, 2, 4, 8 s backoff (no `Retry-After` applies to them), so the backoff moved into a private `backoff(attempt)` that a unit test can turn off for its own thread (`tests::no_backoff`, a `#[cfg(test)]` thread-local; the program itself always waits 1, 2, 4, 8 s, which `backoff_is_one_two_four_eight_seconds` checks). What a failed entry leaves out for the rest of the chain is the private `ruled_out_by(reason, provider)`, tested directly and through the chain.

#### Budgets per provider, with the scope combo, bars and footer (M8-2a3)

Brief: [plan/m8-s2.md](plan/m8-s2.md). Belongs with the M8 stage 2 entry. No `// ASSUMPTION:` was added: nothing here rests on a provider API or another outside fact.
1. **Budgets per provider.** `ai_core::usage::Budgets { total: Budget, per_provider: BTreeMap<String, Budget> }` (brief section 3). `ai.json` keeps the total under the old key `"budget"` and the providers' limits under `"budgets": {"<provider id>": {…}}`; a file without `"budgets"` loads with the total only, and an entry with no limit in it is not kept. Provider ids are matched ignoring case, as `AiSettings::provider` does.
2. **Which limit decides.** `Budgets::check(ledger, chat, provider, at)` measures every limit set: the total's against all providers' spending, the provider's own against that provider's spending only (`Ledger::totals_for`, M8-2a2). The limit with the largest share used decides (the state only grows with the share, so this is "the worse of the two" of the brief, and between two of the same kind the nearer one). Its words name the scope: "today: $3.90 of $3.00" for the total, "anthropic today: $0.90 of $0.50" for a provider. Inside one `Budget` the same rule now applies (before, the last limit checked of the same kind won); the old tests still hold.
3. **The session checks the provider that serves the next request** (M8-2a4b adds the sticky fallback provider and filters the fallback chain with the same `Budgets::check`). The open chat takes changed limits at once: the panel calls `Session::retune` every frame and before `ai.ask` and `ai.continue`, so an `ai.budget` typed in the Command line counts for the next request.
4. **`ai.budget provider=<id>`** names a provider that is set up (refused otherwise, with the hint `ai.provider.list`); `clear=true` empties the scope before any value given in the same call is set, so `ai.budget provider=x clear=true day_usd=1` leaves only the day limit. `ai.provider.remove` also removes that provider's own limits, as it removes its key. `compact_at` stays one setting for all providers. The command keeps `CmdKind::Setting`.
5. **Preferences' scope combo is a view choice**, not a setting: it picks which limits the fields edit and is not saved; every change of a limit is an `ai.budget` call (with `provider=` when a provider is picked), applied quietly as before because a drag changes the value on every step. The fields' drag ranges ($0 to $100 000, 0 to 1 000 000 000 tokens) do not clamp a saved value: `ai.budget` takes any limit, and a larger one is shown as it is instead of being lowered (and saved lower) on the first frame Preferences draws it (`clamp_existing_to_range(false)`).
6. **The footer** shows the day's limit of the serving provider when it has one, else the total's day limit, else today's spending with no limit (tokens when nothing was priced, for example a local model); the chat's cost likewise. Its colour follows `Session::budget_state()` (the same check that stops requests).
7. **`Session::with_ledger` and `Session::ledger`**: a session can be given the ledger it measures against (the tests and the verification scene give one with earlier turns), and the panel's footer and Preferences' bars read the open chat's ledger. With no chat open, Preferences read `ai-usage.jsonl` again at most every 5 s.
- **Deviations from the brief:** the brief's `AiSettings::to_json` / `from_json` did not exist; they were added (load and save go through them) so that `budgets_round_trip_in_ai_json` runs on JSON text with no folder, as the brief's section 7 asks. The token limits got fields in Preferences (before, only the three dollar fields were in the window). `AiSettings::with_store` and `keys_in_memory` do not exist yet (D16, above). Besides the brief's tests, the window test `sc_m8_02_budget_footer_and_bars_for_every_source` drives the footer and the bars through `ui::testkit::Headless` with the demo station and with an opened backup (the plan's rule S12); `Headless` gained `show_ai_preferences(scope)`.

#### Fallback models in the assistant (M8-2a4b)

Brief: [plan/m8-s2.md](plan/m8-s2.md) (facts numbered as there). Belongs with the M8 stage 2 entry. No `// ASSUMPTION:` was added (no provider fact beyond those M8-2a0 and M8-2a4a already source).
1. **Client-side fallback in the assistant.** Every turn of a chat runs through `ai_core::Client::turn_chain` (M8-2a4a) over the chain `assistant::chain` / `chain_in` builds: the provider that serves the request first, then its fallback models (a target on the same provider is that provider with the target's model; a target on another provider is that provider as set up, with the target's model; a fallback's own fallbacks are not followed). A target whose provider is not set up, or whose provider is over its budget (`Budgets::check` is `Over`), is left out before the worker starts; the worker never reads the ledger. The transcript names what was left out once per request ("left out of the fallback models: gpt-6.2-sol (openai): its budget is reached"). After the user pressed **Go on** past a budget (this chat), the serving provider stays in and only a provider's own limits leave a fallback out (the total is what the user went past).
2. **Stickiness** (brief section 1). Kept as (provider id, model as asked), not as an index into the chain: an index goes stale when the user edits the chain.
   - After the chain moved on and no attempt of the answering turn was a decline (overload, rate limit, network, 404): `Session::request_sticky`, cleared by the next `send`. Reason (brief): flipping back and forth inside a tool loop pays a cold cache each time (caches are per model).
   - After a decline (any attempt of the answering turn has `AttemptOutcome::Refused`): `Chat.sticky`, saved in the chat JSON as `"sticky": {"provider", "model"}` (absent in older chats: none), because Anthropic says to "keep the conversation on the model that answered" (Fact 27, refusals reference). The header shows it with **Back to `<primary>`**, which runs `ai.fallback reset=true` (`Session::reset_fallback`, which also writes "back to `<model>` (`<provider>`)" in the transcript and saves the chat).
   - The chain of a sticky request starts at the sticky entry (it and the fallbacks after it); a sticky model the chain does not list (a recommended model, a fallback since removed) is asked on its provider, then the fallbacks; a sticky provider that is no longer set up clears the stickiness.
   - `Session::serving()` names the provider the next request goes to first; the budget check before a request (`budget_state`) and the panel's footer measure against it.
3. **Hand-over after a decline.** The chain itself moves on inside the worker (M8-2a4a); `Session` sees `Event::Fallback`, moves what the declined model had written out of the live answer into a transcript notice ("…; not kept from the first answer: …"), and when the turn ends adds only the answering turn to the history (the declined turn never enters it, M8-2a0). When every entry declines, the existing declined path runs (the words go back to the input on a first answer).
4. **Summaries** go to the serving model alone (no chain): a summary request is not worth a second provider's cold cache, and a declined summary already keeps the history (M8-2a0).
5. **`ai.fallback`** (owned by this brief, decision D28), `CmdKind::Setting`, hidden from AI clients like every `ai.*`. Items: `model` for the same provider or `provider:model`; an item is `provider:model` only when the part before its first `:` is the id of a provider set up or the provider's own id (so `ai.provider.add id=x fallbacks=x:model` reads like the list `ai.fallback` prints, though `x` is not set up yet), so model names with a `:` stay whole. The window writes every item with its provider named, so the list reads back unambiguously. Refused: more than three, the provider's own model, a provider id that is not set up (`provider=`), `reset=true` without a window or together with `models=`. `ai.provider.remove` removes the provider from the other providers' fallback lists (as it removes its key and limits).
6. **The line under an answer** (`TurnMeta`): `fallback_from` is the first attempt that declined or failed on another model or provider than the one that answered; the new `fallback_failed` (JSON `"fallback_failed": true`, absent in older chats) picks "fallback from {}: could not answer" over "fallback from {}: declined".
7. **Fallback credit tokens are not used** (brief "Rejected (c)"): a cost optimisation with exact-body rules, and "A request can't combine `fallbacks` with batch processing, a fallback credit token, or the client-side fallback middleware" (Fact 29, server-side fallback page). The header name of that beta was not read; it is not named here.
8. **Presets ship with no fallback** (the brief's Question 2, its recommendation: start empty). No preset was changed; the one-click "Add a fallback" suggestion is not built.
- **Deviations from the brief:** `assistant::chain(ai, p, allowed)` exists as the brief names it; the session calls `assistant::chain_in(providers, p, allowed)`, the same function over the providers list it keeps (refreshed by `Session::retune`, which also takes the chat's provider's changed fallbacks at once). Stickiness by (provider, model), not `Option<(usize, Scope)>` (2). The refusal hand-over is in the worker (M8-2a4a's `turn_chain`), not in `Session::done`; `done` decides the stickiness (3). The transcript notices are English text built in `assistant.rs`, like the other transcript notices (they are kept in the chat file); the window's own strings (header line, button, Preferences rows, the line under an answer) are `i18n.rs` keys. The notice does not say "after 5 attempts": the chain does not report how many tries an entry took. In Preferences an entry is not edited in place; a new one is added with the combo and the model field, and entries are reordered or removed; each provider keeps its own add row (what is picked and typed), since every provider's row is drawn each frame. The brief words `refusal_switch_sticks_for_the_chat_until_reset` and `a_decline_moves_the_chat_to_the_fallback` as ending with `ai.fallback reset=true`; those tests run a `Session` without a window, where the engine refuses `reset=true`, so they call `Session::reset_fallback()`, which is all the window's `ai.fallback reset=true` branch runs (the save is inside `reset_fallback`; the reload test checks it). The command itself runs in the window test `sc_m8_03_fallback_header_and_preferences_for_every_source` (its message, and the header line and button gone afterwards); the headless window keeps its settings in memory and writes no chat file, so the save is not checked there. Tests added beyond the brief's: `chain_follows_the_fallback_models`, `fallback_lists_read_and_write`, `sticky_chats_round_trip_and_old_chats_have_none` (unit), `the_fallback_command_sets_lists_and_clears` (engine), and the window tests `sc_m8_03_fallback_header_and_preferences_for_every_source` and `sc_m8_03_preferences_add_fallback_rows_by_pointer` (the plan's rule S12: `ui::testkit::Headless` gained `use_assistant_transport`, `text_centres`, `click_at` and `type_text`).

#### One way to run a program for credentials (M8-3b-5c)

Brief: [plan/m8-s3-clouds.md](plan/m8-s3-clouds.md) (package added by the lead on 2026-12-24). Belongs with the M8 stage 3 decisions. The two implementations before the change, compared before any code was changed ("5a" is `auth/process.rs` `run_limited(argv, shell, limit, cap)` behind `SystemEnv::run`, M8-3b-5a, used by `credential_process` and the AWS CLI; "7" is `run_within` / `watch` / `read_capped` in `auth/mod.rs` behind `SystemEnv::run_limited(argv, &RunLimits)`, M8-3b-7, used by the Azure CLI):

| Case | 5a (`process::run_limited`) | 7 (`run_within`) |
|---|---|---|
| Start | `shell` and Windows: `cmd /C argv…` (a shell); otherwise argv[0] directly. No `.cmd` lookup. Two `Command::new`. | Always argv[0] directly. On Windows, a name without extension that is not found is started again as `<name>.cmd`. One `Command::new` (called once or twice). |
| Start failure | "`<program>` could not start: `<system reason>`" | the same sentence (for the `.cmd` retry, the retry's reason) |
| Reader threads | `thread::Builder::spawn`; if a thread cannot start, the program is killed and waited for: "the output of `<program>` cannot be read" | `std::thread::spawn`, which panics when a thread cannot start |
| Channel | sender dropped after the readers start: a closed channel means both readers are done | the caller keeps a sender, so the channel never closes; `watch` treats "closed" like "nothing yet" (it would spin if it ever closed) |
| Time-out | one deadline over both phases (running, then waiting for the outputs); killed and waited for: "`<program>` did not finish within `<s>` second(s) and was stopped" (whole seconds, at least 1) | elapsed time checked every 10 ms; then killed and waited for by the caller: "`<program>` did not finish within `<Duration as Debug>`" (for example "60s", "60ms") |
| Too much output | the reader reads cap + 1 bytes at most; killed and waited for at once: "`<program>` printed more than `<cap/1024>` KiB to its standard output / standard error and was stopped" (a cap under 1 KiB reads "0 KiB") | the same reader rule; killed and waited for: "`<program>` printed more than `<cap>` bytes" |
| Stop | not supported (no flag) | the flag is read every 10 ms in both phases; killed and waited for: "`<program>` was stopped" |
| Ended, but a child keeps the pipes open | waits for the outputs until the deadline, then the time-out sentence; the program is not stopped again (it has ended) | the same wait and sentence; the caller calls kill and wait anyway (harmless on an ended program) |
| Too much output after the end | the too-much sentence, no stop | the too-much sentence, kill and wait |
| Watch failure (`try_wait` error) | killed and waited for: "`<program>` cannot be watched: `<reason>`" | killed and waited for: "`<program>` could not be watched: `<reason>`" |
| Empty argv | "no program to run" | "no program to run" |
| What it printed | never in an error; `CmdOut { status_ok, stdout, stderr_first_line }` | the same |
| Tests | the watch over a fake program with a `stop()` it records (`Running` trait); the reader over in-memory streams | the watch over a closure (`exited`); the reader; `MapEnv` answering a limited run |

1. **One place starts a program.** `process::run(argv, &RunLimits, Lookup)` in `ai-core/src/auth/process.rs` is the only code under `ai-core/src/auth/` that starts a program; the test `auth::process::tests::one_place_starts_a_program_in_auth` reads every source file under `src/auth/` (subfolders too) and finds exactly one `Command::new`, in `process.rs`. `SystemEnv::run(argv, shell)` calls it with `process::PLAIN` (60 s, 64 KiB, no Stop flag: `Env::run` has none); `SystemEnv::run_limited(argv, limits)` with the caller's limits. `MapEnv` answers both as before (`run_limited` through the trait's default, which answers as `run`).
   - Rules kept from M8-3b-5a and M8-3b-7: no shell; stdin closed; each output read on its own thread, at most the cap (the reader reads cap + 1 bytes to tell "exactly the cap" from "more"); the time limit covers the whole run, including the wait for outputs that a program's own child keeps open; Stop is read every 15 ms in every phase; every give-up (time limit, too much output, Stop, a failed look at the program, a reader thread that cannot start) kills the program and waits for it, in one place (`watch`); what it printed is returned to the caller only and never put into an error; errors name the program as written (`argv[0]`) and never its arguments.
   - **Which watch loop was kept:** M8-3b-5a's (the `Running` trait, a closed channel ending the wait, reader threads that cannot panic, sentences that say what happened and that the program "was stopped"), with M8-3b-7's Stop flag read in every phase, its `.cmd` lookup for `run_limited` callers, and its rule that every give-up kills and waits (in one place, after the watch, so no path can forget it). Reasons: M8-3b-5a's watch can be tested for the kill itself (the fake records `stop()`), never spins on a closed channel and has no panicking thread start; M8-3b-7 brought what it lacked (Stop, `az.cmd`). Killing a program that has already ended does no harm: on Unix the standard library sends no signal once it holds the exit status (so no other process that got the same number is hit), any error of the kill is ignored, and the wait returns the kept status.
   - **The `.cmd` lookup** (M8-3b-7): on Windows a name without an extension that is not found is started again as `<name>.cmd`, which the standard library runs through `cmd.exe` with its arguments quoted for it. It applies to `run_limited` (the Azure CLI, as before) and to `run(argv, shell = true)`; `run(argv, false)` (the AWS sources) looks for the name as written only, as before.
   - **Behaviour change:** `Env::run(argv, shell = true)` on `SystemEnv` no longer runs `cmd /C argv…`; it starts the program directly with the `.cmd` lookup (the rule "no shell"). No caller in ai-core passes `true` (the AWS sources pass `false`, the Azure source uses `run_limited`), and no other crate calls `Env::run`.
   - **One wording for both callers** (each sentence names the program as written): "`<program>` could not start: `<system reason>`"; "the output of `<program>` could not be read"; "`<program>` did not finish within `<limit>` and was stopped" (`<limit>`: "60 seconds", "1 second", or milliseconds such as "80 ms" for a limit that is not whole seconds); "`<program>` printed more than `<cap>` to its standard output|standard error and was stopped" (`<cap>`: "64 KiB" for a whole number of KiB, otherwise "`<n>` bytes"); "`<program>` was stopped"; "`<program>` could not be watched: `<reason>`"; "no program to run". Three assertions changed for it: `a_program_that_runs_too_long_is_stopped` ("within 1 second" became "within 80 ms": the old text rounded a limit of 80 ms up to a second), `limited_runs_stop_at_the_time_the_cap_and_stop` ("az did not finish within 60ms" became "… within 60 ms and was stopped"; "az printed more than 8 bytes" became "… 8 bytes to its standard output and was stopped"; the answers are compared as `CmdOut`), and `streams_held_open_after_the_end_still_meet_the_deadline` (the exact sentence and the kill are now asserted).
2. **Public API unchanged:** `Env`, `RunLimits`, `CmdOut`, `SystemEnv`, `MapEnv` keep their items and signatures. New inside the private module: `Lookup { AsWritten, OrCmd }`, `PLAIN`; `run_limited(argv, shell, limit, cap)` removed.
3. **For netguard (M8-3c1):** the one spawn site is `process::run` (the lead's decision above). Three tests start a real program: `a_real_program_is_answered_stopped_or_capped` starts the ai-core test binary itself, `a_cmd_program_named_without_its_extension_starts_only_through_the_cmd_door` (Windows) starts a `.cmd` program it writes into a temporary folder, and `a_program_that_is_not_there_could_not_start_through_both_doors` tries to start a program that does not exist; once netguard counts spawns, they need its test permit.

### Release

#### Import errors without raw dumps (REL-a3d)

Brief: [plan/release.md](plan/release.md), section REL-a3d (added by the lead on 2026-12-24). Built on REL-a3a (the malformed-input harness, `tests/malformed_inputs/mod.rs`, `examples/import_fuzz.rs`) and REL-a3c (the cargo-fuzz targets, whose `fuzz_targets/common.rs` panics with the harness's oracle). No `// ASSUMPTION:` was added. No public item changed or was added (the new functions are `pub(crate)` or private). Files: new `crates/station-model/src/import/reasons.rs` (OpenStation's sentences for STL, OBJ and glTF refusals) and `src/step/shown.rs` (how a message shows file text, numbers and lists of reasons); `src/import.rs`, `src/step/mod.rs`, `src/step/part21.rs`, `src/sat/mod.rs`, `tests/malformed_inputs/mod.rs`, `tests/malformed.rs`, `tests/corpus/malformed/stl/` (the nightly input and its note), the OBJ corpus note, a doc comment in `fuzz/fuzz_targets/common.rs`.

**Facts used, with their sources** (read from the crates' sources in the local cargo registry, the versions the root `Cargo.lock` ships):
- stl_io 0.11.1, `src/lib.rs` `create_stl_reader`: a file is binary when its length is exactly `84 + 50 * count` (`BinaryStlReader::probe`, `get_num_faces`: an 80-byte header and a little-endian `u32` count); otherwise ASCII when the first line, read with `read_line` (so it must be UTF-8), starts with `solid ` (`AsciiStlReader::probe`); otherwise binary again. `src/binary_reader.rs` `next_face`: 50 bytes per triangle. `src/ascii_reader.rs` `next_face`, `expect_static`, `tokens_to_f32`: lines split at white space, blank lines skipped, `facet normal x y z` (exactly five words), `outer loop`, three `vertex x y z` (exactly four words), `endloop`, `endfacet`, until a line starting with `endsolid`; numbers parsed as `f32` and required finite. Its errors print the line's words with `{:?}` (`invalid facet header: {face_header:?}`, `expected {expectation:?}, got {line:?}`), which is the dump the nightly job found.
- tobj 4.0.5, `src/lib.rs`: `LoadError` (18 variants, not `non_exhaustive`) and its fixed texts; `load_obj_buf` stops at the first line that fails (`parse_obj_line`); `parse_floatn` takes the first n words as numbers (`Float` is `f32` without the `use_f64` feature); the `v` checks in order (three numbers, then one weight that must parse and not be 0, or exactly three colour values); a line that is not UTF-8 is `ReadError`.
- gltf 1.4.1, `src/lib.rs` `Error` (with the default `import` feature) and `src/binary.rs` `binary::Error`, `ChunkType`; in `binary.rs` the one `Io` variant comes from `Header::from_reader` (the 12-byte file header) and from `ChunkHeader::from_reader` (an 8-byte chunk header), which `split_binary_gltf` calls for the JSON chunk right after the file header and for a BIN chunk only when bytes follow the JSON chunk, so OpenStation tells them apart by the file's length; gltf-json 1.4.1 `validation::Error` (five variants), `Path` (`field`, `index`, and `key`, which writes `["key"]` with the file's key), and `pub use serde_json::Error`, whose `line`, `column`, `is_eof`, `is_syntax`, `is_data` OpenStation calls (no new dependency: the type comes through gltf).

1. **Import errors are OpenStation's sentences, never a reader's raw text.** The nightly cargo-fuzz job (run 51513292585, target `import_stl`, the first run of the station-model targets) stopped on a 106-byte ASCII STL whose error was stl_io's `invalid facet header: [...]` with the file's tokens printed as a Rust debug list. The STL reader is a dependency that stays (no update, no replacement), so OpenStation shapes what reaches the user: when stl_io refuses a file, `import::reasons::stl` works out why from the bytes alone, walking stl_io's own decision (binary when the length fits the stated count, else ASCII when the first line is UTF-8 text starting with `solid `, else binary) and its ASCII grammar, and names the first line that breaks it, or, for binary, the stated count, the bytes it needs, the file's length and where the file ends (inside triangle k+1, or after triangle k when it stops exactly on a triangle boundary, "before the first triangle" for k = 0). Nothing is matched on a third-party error's English text: OBJ refusals are described from tobj's `LoadError` variant, with the line found by OpenStation's own reading for the kinds it can find exactly (`v`, `vn`, `vt` statements, lines that are not text), and glTF refusals from `gltf::Error`'s variant (JSON line and column through serde_json's accessors, the buffer, the binary chunk, the first validation problem and its path with file keys shown only when they are plain words). A binary glTF refused with gltf's `Io` error is described from the file's length: under 12 bytes "ends inside its 12-byte header", exactly 12 "ends right after its 12-byte header, before the 8-byte header of its JSON chunk", 13 to 19 "inside the 8-byte header of its JSON chunk", longer "after its JSON chunk it ends inside the 8-byte header of a BIN chunk". Every message names the format in its own words ("the ASCII STL file", "the OBJ file"). The guards REL-a3a put in front of the OBJ and glTF readers stay. The OBJ face and index errors (`FaceParseError`, `...OutOfBounds`, `InvalidPolygon`) are described without a line: finding their line exactly would mean re-implementing tobj's face parser, so the message says what is wrong and that it is the OBJ file.
2. **The oracle refuses escaped dumps.** The malformed-input harness's rule for error texts (shared by `tests/malformed.rs`, `examples/import_fuzz.rs` and the cargo-fuzz targets) also refuses a message that holds `\u{`, `\0`, `["` or `", "` (Rust's escapes and the brackets and separators of a printed list), or that is longer than 300 characters ("a few hundred" in the brief; 300 chosen). Part 21 messages fall under the same rule. The stricter rule, run over the existing test sets before any fix, found three more kinds in OpenStation's own readers, all fixed through one small helper module `step::shown` used by Part 21, SAT and the importer: numbers printed in full (`the number 79769313486231570000...`, 372 and 402 characters), the "no face is in the supported subset" list joining every reason (384 characters for the SAT corpus file), and file words quoted as they are (a word may hold quotes or be any length). A message now quotes file text only when it is at most 60 characters of printable ASCII without `"` or `\`; otherwise it says what it is ("a word of 412 characters", "a name that is not plain text"); numbers longer than 24 characters are shown in exponent form; reasons are listed up to about 160 characters, at least one, then "and N other reasons". The full reason list is still in `SatError::NoSupportedFaces` / `StepError::NoSupportedFaces` for code that reads it.
3. **Deviation: one corpus expectation changed.** `corpus_findings_are_refused_with_where` (REL-a3a) looked for "the coedges of loop 59 do not close" in the SAT message; it is the fifth of seven reasons and is no longer in the shortened message. The test now checks the message's first reason and "; and 3 other reasons", and checks the full list from `station_model::sat::read` for that reason with its loop and coedge.
4. **Deviation: OBJ messages from OpenStation's own index check now say "of the OBJ file"** (`line 11 of the OBJ file: the index -129 in '3/3/-129' ...`), so that every OBJ refusal carries the words the new test checks; the corpus note was reworded to match, and the existing assertions ("line 11", "line 5") still hold.
5. **Not changed:** the backup crate's malformed-input oracle (its own harness, not in this package's brief); STEP entity names quoted in STEP reasons (`surface OFFSET_SURFACE is not supported`): the Part 21 lexer limits keywords to plain characters, so they cannot hold a dump mark, and the 60 s run found no long one. The import row's form (SC-M2-14: "a malformed STL is refused with `Import of <path> failed: <reason>`", prefix "invalid Stl file") is unchanged; only the reason's text is OpenStation's own.

## Round 7 of the completion plan — 2026-12-24 (d)

Six more packages of [completion-plan.md](completion-plan.md) were built, each checked and fixed, and integrated into `main` on 2026-12-24: M3-c11, M4-a2a, M4-a2b, M3-c9, M2-a7, M8-3a4. This entry holds their decisions, assumptions and sources as each package recorded them, and the lead's decisions taken at integration. No package of this round adds a crate, so there is no new ADR. Package commits: M3-c11 `e5c68bb`, M4-a2a `b3ebf8a`, M4-a2b `83562fc`, M3-c9 `04a88fb`, M2-a7 `ff2d8de`, M8-3a4 `7487035`. "Golden files across machines", working rule 11 and lead note L28 hold for every package of this round.

**The lead's decisions at integration:**
- **M3-c11 settles point 7 of "Golden files across machines"** (that entry stays as written): the close hold compares the times of singularity minima again, and the optimized build agrees with the files. M3-c11 was added to the plan by the lead after the golden-file change. At integration one more golden line moved the same way: the fourth run of `movej_then_movel_corner_is_a_stop_point_with_a_note`, pinned by the lead after the package had branched (the commit "the two runs left without golden text are pinned"), now times its minima of `MoveL pB` at 1.5999 s instead of 1.6013 s; the distances are as they were.
- **M4-a2a's three golden files were written again on `main`**, where each trace has its summary lines (lead note L28, point 3). Against `main` they differ by the package's changes only (the new tail of the unmet wait's message, one more mark for `InvertDO`, three more in the program `waits-loop-and-joints`); against the package's own files by the summary lines and one earlier time of a held minimum (M3-c11).
- **M4-a2a's test that runs every golden program with a queued input** (`tests/io.rs`, `motion_and_waittime_without_events_keep_the_m4_c2_goldens`) read the golden files itself and compared them bit for bit in every debug build; on another machine that fails, as the CI run of 2026-12-24 did. It now compares through the helper: new `golden::compare` in `crates/virtual-controller/tests/common/golden.rs`, which holds a file as the machine holds it (exactly on the machine that wrote the files, closely elsewhere) and never writes. Working rule 11 and lead note L29, point 5 carry the rule.
- **The times of the execution log can go back** (M4-a2a, decision 9; lead note L29, point 3). A record without a time of its own is stamped at the planned end of the motion and an event's records at the clock, so an event during a move is recorded after the move's record with an earlier time. This is against M4-c3's statement that the times of a log never go back (below, "Earlier entries this round changes"). M4-c4 settles the rule (a later program-pointer move removes records by time, so the order must be defined), and M4-b1a says what a TRAP's records do.
- **`ExecOptions::simulated_input_s` is replaced by `ExecOptions::io`** (M4-a2a). The app's one changed line (`crates/openstation-app/src/imported.rs`, the backup run) built and passed at integration. Programs that use `SetDO`, `PulseDO`, `SetAO`, `SetGO`, `ErrWrite` or `Break` in a station's hook instructions or process templates used to stop with "not available" and now run (CHANGELOG). The brief asked for SC-M7-02's backup cycle times before and after this change; neither the package nor the integration measured them: [UNVERIFIED].
- **Two packages appended to the same test files.** M3-c9 writes SC-M3-15 and M2-a7 writes SC-M2-17 and the engine commands `path.teach` and `path.order`; at integration both packages' tests and M2-a8's playback tests (round 6) were all kept in `tests/api_engine.rs` and `tests/e2e_scenarios.rs`. M2-a7 left the i18n text `StatusTaught` without a user; the next package that edits `i18n.rs` for the Paths & targets tree removes it (lead note L29, point 2).
- **M8-3a4 is a library package checked against the mock sign-in server only.** No live provider has renewed or revoked a token, and two real OpenStation programs were never run side by side: both stay [UNVERIFIED]. It adds the CI job `credential-store (windows-latest)`, the only place where a test uses the real Windows Credential Manager (decision D16, lead note L10); its first run is part of the CI run below. Its three app lines (an `Auth::OAuth` arm in two matches and one text) built and passed at integration.
- **Integration run on `main` with this round's six packages** (Windows, the development PC): `cargo fmt --all --check` and `cargo clippy --workspace --all-targets -- -D warnings` clean; `cargo test --workspace --no-fail-fast` with `OPENSTATION_GOLDEN_EXACT=1` (the virtual controller's golden files held exactly): 2 427 passed, 0 failed, 0 ignored, 79 suites; `cargo test --release -p virtual-controller -p kine` (the close hold of the golden files, as another machine takes it): 450 passed, 0 failed, 15 suites, 215 golden comparisons, the widest at 2.5 % of the tolerance. `openstation.cmd smoke` printed "smoke: window opened and closed cleanly" and "smoke run passed"; `openstation.cmd doctor` reported every row ok ("everything needed to build and run is in place").
- **CI.** The run that holds this round's six packages, 51536392947 (commit 54b107a), was green in every job: Windows 2 427, Linux 2 415, macOS 2 415 passed, 0 failed, "smoke: window opened and closed cleanly" on each; the new `credential-store` job on windows-latest ran `secrets::tests::credential_manager_round_trip_when_asked ... ok` (one test, passed: the real Credential Manager took the test credential and the 6 KB value in parts); `bench_gate` "parse/module_5023_lines mean=+2.98% lower_bound=-1.05% confidence=95% limit=+20% result=ok", `parse_budget` "lines=5023 median=19.45ms min=18.63ms max=27.77ms budget=100ms". The golden files with the times of minima compared again (M3-c11): 215 comparisons per system, the widest at 0.009 % of the tolerance on Linux, 0.2 % on macOS and 3e-10 % on Windows; 87, 86 and 168 of them equal to the last character.
- **Rows added to packages.tsv since round 6:** none (211 rows).
- **Still asked of the user** (nothing waits for them, except the Windows switch), unchanged since round 6: the NIST sample files (M2-c7), the IRB 1200 specification and the IRC5 Compact (M2-d1), making the repository public (CI allowance), the Windows build without Microsoft libraries (LIC-3's three points), Linux packaging and installer names, whether a renewed IAM Identity Center token may be written back into the AWS CLI's cache (M8-3b-5b), and whether runs should be identical bit for bit on every computer.

**Boxes this round.** No acceptance box is ticked. In M8 stage 3, M8-3a4 completes two lines under the **Flows.** box: "Tokens refresh before they expire" (the OAuth refresh: `oauth_tokens::refresh_before_expiry_inside_apply`, with `concurrent_turns_refresh_once` and `two_caches_one_lock_dir_refresh_once`) and "The flows are tested against a mock authorization server" (the refresh: `oauth_tokens::rotated_refresh_token_replaces_old`, `reused_refresh_token_ends_sign_in`, `unauthorized_forces_one_refresh_then_retries`, `signout_revokes_and_clears_keeps_client_id`; all in `crates/ai-core/tests/oauth_tokens.rs`). The **Flows.** box stays open (M8-3a5, M8-3a7 and the rest of M8-3b). M4-a2a and M4-a2b deliver parts of the M4 scope lines "Simulated I/O: configurable signal matrix (digital/analog), settable from the UI and from test scripts" (the engine side; the UI and the commands are M4-a3) and "Interrupts and `TRAP`s; error handlers (`ERROR`, `RETRY`, `RAISE`); `WaitTime`; `WaitDI` handshake semantics" (the waits and their time-outs), and are preconditions of M4 box 1 (the north-star demo, with its `WaitDI ... \MaxTime` and a RETRY handler), closed by M4-d. M3-c9 closes M3-c6's end-to-end scenario (M3 has no acceptance box for fly-by on joint moves). M2-a7's SC-M2-17 maps one of the roadmap's "Still unmapped" features; it is not an acceptance box.

**Plan decisions now implemented** ([plan/README.md](plan/README.md)):
- **D2** (the order of the `exec.rs` packages, waits on the machine): M4-a2a makes a wait and the robot finishing a path blocked states of the routine activation (`Blocked`, `WaitKind { Motion, Time, Signal }`), and M4-a2b adds `WaitKind::Until`; no nested run.
- **D3** (I/O and waits inside the virtual controller, no IR change; ADR-017): the neutral types are in the new `io.rs`, the RAPID names in `rapid_sys.rs`. With the IR unchanged, one wait stands for `WaitDI` and `WaitDO`, so the engine accepts a digital input or output there (M4-a2a, decision 10).
- **D16** and **L10** (secrets in tests): no default test touches the real credential store; the opt-in test of the real Windows Credential Manager runs only in the new CI job `credential-store` (M8-3a4).
- **D18** and **L28** (golden files): M4-a2a's three changed files were blessed in a debug build on the machine that wrote the files, read line by line, and written again on `main` with their summaries; M3-c11 blessed 12 files the same way (26 lines, each a time under `closest:`); a test that runs a pinned golden program compares through `golden::compare` (L29, point 5).
- **D28** (command names): `path.teach` built by its owner, M2-a7; `path.order` built by M2-a7 with the name and shape of M8-ev3a's table (plan/m8-s6-everywhere.md, row "Path order in main"), so M8-ev3a only checks its row.
- **L7** and **L9** (sign-in code in ai-core, the order of the secrets work): M8-3a4 adds only the `oauth` field of `Helpers` and the OAuth arm of `auth::apply`, and writes `impl From<OAuthError> for auth::SignInError`; it lands after M8-3b-2 and before M8-3c3, whose Redactor registration points it marks.
- **L28, point 5:** done by M3-c11 (above).

**Assumption ids.** The new assumptions keep the ids their `// ASSUMPTION:` comments use: A-M4-U2, A-M4-U5, A-M4-U6, A-M4-U7, A-M4-U13, A-M4-U14, A-M4-U20 and the new A-M4-a2a-1 (M4-a2a); A-M4-U3, A-M4-U9, A-M4-U19 and the new A-M4-a2b-1 and A-M4-a2b-2 (M4-a2b): the brief's U-numbers with the prefix A-M4-, as M4-a1 began. A-M4-U12 has no comment in the code (nothing reads EIO.cfg in M4-a2a); it is recorded under M4-a2a below because the brief lists it there, and belongs to M4-a3a. A30 is updated (M4-a2a). Assumptions written without an id are named by their place in the code: `HELD_WRIST_RAD` in `crates/kine/src/path.rs` (M3-c11); `needs_refresh` and `take_lock` in `crates/ai-core/src/oauth/cache.rs` (M8-3a4). M3-c9 and M2-a7 added none.

**Earlier entries this round changes** (the entries above stay as written):
- **"Golden files across machines", point 7** ("Of a singularity minimum the distance is compared, not the time"): settled by M3-c11. The close hold compares the times again; `Kind::Minima` and its branch are gone from `tests/common/golden.rs`, and docs/testing.md says so.
- **Round 5, M4-c3, "the times of a log never go back":** no longer true once an event happens during motion (M4-a2a, decision 9; the lead's decision above). For a run without events during motion it still holds. M4-c4 settles the rule.
- **A30** ("Task images, simulated inputs, programmed configurations"): the automatic answer to a wait is now `IoSetup::auto_answer_s` (was `ExecOptions::simulated_input_s`), an event of the queue at the wait's start plus the answer time, with two new rules (M4-a2a, A30 update below).
- **The M8 stage 3 entries of rounds 2 and 3** (M8-3a1, M8-3a2, M8-3a3): the refresh, the token store and the sign-out they left to M8-3a4 are built (below).

### M2: 3D station

#### Paths & targets tree menus as mappers, `path.teach` and `path.order` (M2-a7)

Brief: [plan/m2-display-snap.md](plan/m2-display-snap.md); decision D28 (`path.teach` belongs to M2-a7). No `// ASSUMPTION:` was added: no RAPID, RWS or robot fact is new here (the robtarget writing, configuration and tool frame are the existing `backup_teach` path). No `.ostation` format change. No new dependency.
- **Tree menus are pure mappers.** `ui/objmenu.rs` has `PathEntry`, `MoveEntry`, `TargetEntry` (one variant per entry, in menu order) and `path_entry_act`, `move_entry_act`, `target_entry_act`: what an entry asks for (`MenuAct`), `None` when it is disabled or not offered. The drawn menus call them for every entry (enabled = `Some`), so a click and a test get the same answer. Deviation from the brief (section 8): the brief proposed a separate `PathMenuInfo` (`PathMenu` without the borrowed speed and zone lists); the mappers take `PathMenu` itself, which tests build with empty lists, and `OpenStationApp::path_menu_info(keys)` builds it (lists empty) for the Browser / 3D menu and the headless harness. The two trees still build their `PathMenu` inline, with the same fields.
- **`path.order` is built here, with the name and shape M8-ev3a's table gives** (plan/m8-s6-everywhere.md, row "Path order in main": `path.order paths= up=|down=|to=`, kind Edit). The lead note for M2-a7 requires every menu action to run through the engine, and SC-M2-17 runs "earlier/later in main" through the engine, while the earlier/later entries called `AppState::move_path` directly and no command existed. M8-ev3a finds the command built and only checks its row. Behaviour (an OpenStation choice): up/down move each path named one place, past the next path that does not move; a path already at the end, or behind one that cannot move, stays; `to=k` puts the paths together, in their order, from place k (1 first) of the order without them; nothing moved is refused naming the paths; the selection's path and move indices follow the paths; a backup is refused (its routines run in the order its main calls them).
- **Earlier / Later act on every selected path** (they were disabled for several), as the house rule asks of every action that is not about one thing. Simulate, Repeat path, the optimizer, Auto-configure, Robot to target, Configurations and Add to path stay one-thing entries, disabled for several; `path.teach path=` refuses a list ("name one").
- **`path.reverse` and `path.main` on several station paths are one undo step** (`AppState::reverse_paths`, `AppState::set_paths_in_main`), so a menu entry on several paths is one undo step on a station as on a backup.
- **`path.teach` parameters beyond the brief:** `speed=`, `zone=`, `tool=` and `step=`/`before=` besides `after=`. The backup panel's style editor (kind, speed, zone, tool, work object of new moves) and the keys must keep working through the engine, so the window passes the panel's style explicitly and the Command line shows it. `wobj=` works on both sources (a station's work object, `world`/`wobj0` for the world; a backup's work object, `wobj0` for the world). On a station an object's own name (exact, one object) comes before the frame words `wobj0`/`world`/`own`/`tool`/`wobj`, so a work object named `World` is that work object; a name two station objects share is refused ("more than one station object is named …"). The station's Teach buttons and keys pass no `wobj=` at all: the engine's default is the work frame itself (by id), so no name is resolved a second time (in an earlier version the window passed the work object's name and a work object named `World` taught into the world). Default kind is MoveL on both sources (the brief's default); the station keeps `default_motion` (v1000 z50 MoveJ, v200 z1 MoveL), the backup takes speed, zone, tool and work object from the move it goes next to (as `path.add` and `target.snap` do). `tool=` on a station is refused (a station teaches with the robot's own tool).
- **Names:** a taught target's name gets the check every new target's name gets: `AppState::target_name_problem` (station: a free RAPID name no part, target or path has; now also used by `place_target_on_ray_in`) and `backup_target_name_problem` (backup: RAPID name, no reserved word or RW6 instruction, no word the task's modules use; now shared with `backup_place_on_ray_as`).
- **After a teach** (in the window or in the background) the window selects what it made: the station's new target, or the backup's new move (`OpenStationApp::after_teach`, called from `after_call` for `path.teach`). The status bar shows the engine's sentence ("taught Target_50 where the robot's TCP is, in wobj_plate: a MoveJ v1000 z50 in Path_10"); the old i18n text `StatusTaught` is no longer used (left in `i18n.rs`; lead note L29, point 2).
- **No `ui/keys.rs` change:** the ids `path.teach_l` / `path.teach_j` still name `Command::TeachL` / `TeachJ`; those commands now build the `path.teach` call (`ui/work.rs` for a station, `ui/cell/path.rs` for a backup). `PathOp::Teach` is gone; `MenuAct::PathUp` / `PathDown` are gone (the entries are `path.order` calls).
- **Headless harness additions** (`ui::testkit::Headless`): `choose_path_entry(paths, entry)` (the path menu for those paths, its mapper's answer run through `run_menu` as a click runs it; Err for a disabled entry), `answer_rename(to)`, `answer_delete()` (the Rename window's and the delete question's main button, through the same `rename_go` / `delete_go` the windows now call; the delete question's commands come from `DeleteAsk::answer`), `type_line(text)` (the Command line), `console_commands()`, `settle()` (frames until no background task runs). `PathEntry`, `MoveEntry`, `TargetEntry` are re-exported there.

### M3: kinematics and motion

#### The time of a held singularity minimum is the first moment it is reached (M3-c11)

Brief: [plan/m3-tests-motion.md](plan/m3-tests-motion.md), section M3-c11 (added by the lead on 2026-12-24). Files: `crates/kine/src/path.rs` (`SegmentClosest`, `segment_closest`), `crates/virtual-controller/tests/common/golden.rs`, `tests/golden_rules.rs`, 12 golden files, `docs/testing.md`. No public item changed.
1. **Rule.** Per segment and kind, the distance reported is the smallest reading (unchanged). The time reported is that of the first reading that is no more than a margin above that smallest reading: 1e-9 rad for the wrist and the elbow, 1e-6 mm for the shoulder (the brief's starting values, kept; private constants `HELD_WRIST_RAD`, `HELD_SHOULDER_MM`, `HELD_ELBOW_RAD`). The short-segment branch (start, middle, end read between samples) uses the same rule.
2. **Built as two passes over the segment's readings, not as a running "replace only when lower by more than the margin".** The running form compares each reading with the last kept one, so a distance that falls slowly by less than the margin per sample would never move the time, however far it fell in total; and its result is only within two margins of "the first moment". The segment's readings are all in memory already (`segment_closest` computed them into a vector before), so the first pass finds the lowest distance and the second the first reading within the margin of it: exactly the brief's stated goal ("the first moment it is reached to within that margin"), with the lowest value and the first time kept separately, as the brief allows (`SegmentClosest::of_readings`). A pass near a singularity at ordinary speed is untouched: its neighbouring readings differ by more than the margin, so the first reading within the margin is the lowest one (`a_line_near_the_wrist_singularity_has_a_small_segment_minimum` still asserts the reported time is that of the sample with the exact lowest value). On a very slow pass this does not hold: near a smooth minimum `d0 + k * (t - t0)^2` the readings within the margin lie within `sqrt(margin / k)` of `t0`, and the time moves earlier to the first of them, the distance at that time within the margin of the lowest. Example: a MoveL at 2 mm/s whose wrist centre passes 50 mm from axis 1 (`k = 0.04 mm/s^2`) is timed one 4 ms sample early, and its note "near ... at t=" prints a time 0.004 s earlier; slower passes move by more samples (at 0.5 mm/s about five). No golden run is that slow. The test `a_slow_pass_can_be_timed_a_sample_early` pins this (10 mm/s: the lowest reading's time; 2 mm/s: one sample early).
3. **Why these margins.** The readings of a held minimum differ by a few last bits (1364.9999999999998, 1364.9999999999995, 1364.9999999999993 mm: steps of about 2.3e-13 mm at 1 365 mm; a few 1e-16 rad for an angle), so the margins are six or more orders of magnitude above the rounding. They are far below what a move near a singularity changes per sample, which is why no note "near the ... singularity ... at t=" changed in any golden file. In the golden files every changed time sits on a minimum 1 365 to 1 780 mm from axis 1, or a wrist or elbow angle of 0.36 to 1.31 rad, held over the move.
4. **The close hold compares these times again.** `Kind::Minima`, its parser `minima` and its branch in `close_line` are removed from `tests/common/golden.rs`, with the sentence in its module comment and in docs/testing.md. The test `of_a_singularity_minimum_the_distance_is_held_and_the_time_is_not` in `tests/golden_rules.rs` is replaced by `of_a_singularity_minimum_the_distance_and_the_time_are_held`: last bits of a distance and a time agree, the 0.37 s difference once seen between the two builds is now beyond the tolerance, and a different distance, instruction, target or source place is still seen. This closes point 7 of "Golden files across machines" and lead note L28 (5).
5. **Golden files.** Blessed in a debug build on the machine that wrote the files, one test at a time; 26 lines changed, every one under `closest:`, every distance the same, every time earlier; no cycle time, fingerprint, summary, mark, I/O or log line changed. `crates/kine/tests/golden` is unchanged. More runs changed than the six where the optimized build had differed: in a debug build the time of a held minimum was just as arbitrary and only happened to agree with the optimized build in those runs. `programs/zoned-chain`, one of the six, did not change: in the debug build its held minimum was already timed at its first sample; the optimized build differed there and now agrees. With `OPENSTATION_GOLDEN_DEVIATIONS` set, the optimized build after the change: 174 passed, 0 failed; 197 runs, 83 the same to the last character, 0 beyond the tolerance; the six runs that failed with the exception taken out (differences of 0.02 to 0.372 s) now use at most 1.384e-10 of the tolerance, on a trace's travel, not on a time.
6. **For a later edit (not done here; the brief keeps the existing kine tests unchanged):** the pair (distance, time) of a minimum is now consistent only to within the margin, since the lowest value and the first time are kept separately. `a_segment_without_a_sample_reports_inside_its_own_span` asserts that the distance equals that of the posture read at the reported time; it passes because its 2 mm sideways segment holds no minimum. That assertion can be relaxed to "within the kind's margin".
- **`// ASSUMPTION:`** (`crates/kine/src/path.rs`, beside `HELD_WRIST_RAD`): the three margins are OpenStation's choice for reporting, not a controller fact; no RAPID or controller documentation is involved.

#### Joint fly-by scenario through the app: SC-M3-15 (M3-c9)

Brief: [plan/m3-tests-motion.md](plan/m3-tests-motion.md), section M3-c9. No `// ASSUMPTION:` was added; the package adds a test and a scenario file only (`crates/openstation-app/tests/e2e_scenarios.rs::sc_m3_15_zoned_joint_moves_fly_by`, `e2e/scenarios/SC-M3-15-zoned-joint-moves.md`). The corner's shape and the time it saves are OpenStation's model (A-M3-12), not compared with a controller.
- **How the scenario measures.** The postures are the ones M3-c6 verified for this scenario: `p1 = [0.0, 0.3, -0.2, 0.0, 0.5, 0.0]`, `p2 = [0.3, 0.3, -0.2, 1.4, -0.6, -1.2]`, `p3 = [0.3, 0.6, -0.5, -0.2, 0.7, 0.9]` rad on the IRB 4600-40/2.55, measured again here: flange chords 497.4 mm and 370.4 mm.
  - The "cycle time" the brief compares is read as the time from leaving p1 to standing at p3 (start of the move to p2 to the end of the move to p3, from the run's marks), not the whole run: a backup run starts where the robot stands, so the first move's time depends on the run before it. The closest approach to p2 is read from the 20 ms TCP trace after leaving p1, for the same reason (a run that starts at p2 would otherwise read 0 mm; seen in a scratch build).
  - Measured on Windows when the scenario was written: closest to p2 15.70 mm with z50 at v1000, 15.65 mm with z50 at v200, 0.0000 mm with `fine` and in the mixed run; p1 to p3 1.1483 s (z50) against 1.1875 s (`fine`) at v1000, 4.338625 s for both at v200 (the two straight lines over 200 mm/s). The demo station gave the same values. M3-c6's own numbers (1.549 s and 1.588 s) are whole runs from the start posture; the difference, 0.039 s, is the same.
  - Assertions are inequalities with margins or comparisons with stated tolerances: zone closest in (10 mm, 50 mm); stop point within 0.5 mm; zoned shorter by more than 0.01 s; at v200 equal within 1e-6 s and equal to chords / 200 within 1e-6 s; each move between stops longer than its line at 1000 mm/s plus 0.01 s (the precondition that the axes set the time); station and backup within 1 mm and 1 ms.
- **Deviations from the brief** (kept small, its intent kept):
  1. Two routines more (z50 and `fine` at v200), so the scenario states both halves of the point: the zone saves time only where the axes set the time.
  2. The same zone/fine pair also runs in the demo station (Code to Station keeps plain MoveJ with predefined data), as the lead note asked: one window for every source.
  3. The mixed routine starts with `MoveJ p1, fine` like the other two, so all three share one start; the brief's third routine lists only the last two moves.

### M4: virtual controller

#### Signal list, scripted inputs, outputs, blocked waits and motion on the machine (M4-a2a)

Brief: [plan/m4-signals-interrupts.md](plan/m4-signals-interrupts.md), section M4-a2a and Approach B, C, D, F, H; decisions D2, D3, D18. Files: `crates/virtual-controller/src/io.rs` (new), `src/exec.rs`, `src/machine.rs`, `src/rapid_sys.rs`, `src/inspect.rs`, `src/lib.rs`, `tests/io.rs` (new), `tests/machine.rs` (two assertions), `tests/common/mod.rs` (the removed field), three golden files, and one line of `crates/openstation-app/src/imported.rs`.

**Assumptions** (each with `// ASSUMPTION:` in the code):
- **A-M4-U2 — a wait on a signal ends at the instant of the change** (`machine.rs`, `Engine::wait_over`). Source of the rule it reads: 3HAC050917-001 rev AC p. 1036, "The change is detected with an interrupt, which gives a fast response (not polled)". The delay is taken as 0 s. The same rule will hold for TRAPs (M4-b1a). Verify: controller log time stamps (M6).
- **A-M4-U5 — PulseDO without `\High` on a signal that is already 1** is the honest run error "PulseDO on a signal that is already 1 (name) needs \High here (the manual's figure is not modelled)" (`rapid_sys.rs`): the behaviour is only in figure xx0500002217 on p. 578, which has no text. A write (`Set`, `Reset`, `InvertDO`, `SetDO`, `SetAO`, `SetGO`) on a signal during a pulse cancels the pulse's end, and a second `PulseDO \High` replaces it (`exec.rs`, `Engine::program_write`, `Engine::pulse`); p. 577 Example 3 is ambiguous. Tests: `pulsedo_without_high_on_a_high_signal_is_an_honest_error`, `pulsedo_high_on_a_high_signal_ends_low`.
- **A-M4-U6 — `Set` / `Reset` do not cancel a delayed `SetDO`**: p. 709 names only "a new SetDO" (`Engine::program_write`). Test: `second_setdo_cancels_a_pending_delay` (its last case).
- **A-M4-U7 — the physical I/O delay is 0 s**: the "short delay" of p. 694 and `SetDO \Sync` (p. 708, "the program execution will wait until the signal is physically set") take no time; `\Sync` writes one note per run ("SetDO \Sync waits 0 s: ..."), `rapid_sys.rs`.
- **A-M4-U12 — signal start values from EIO.cfg** (`-Default`, analog limits, group widths): nothing reads EIO.cfg in this package (the app builds no signal list yet); the assumption is the app's, M4-a3a. Recorded here because the brief lists it for this package.
- **A-M4-U13 — signal values do not carry over between runs**: every run starts from the setup's start values (`machine.rs`, `Engine::begin`). M4-c4 revisits this for live runs (its S13).
- **A-M4-U14 — `Break` in a run without a window** logs `Break (t=... s)` and goes on (`rapid_sys.rs`); the window's services (M4-c4) stop there. Source of the instruction: Kernel p. 135, "The Break (breakpoint) procedure causes a temporary stop of program execution." Test: `errwrite_logs_its_number_and_break_goes_on`.
- **A-M4-U20 — a name outside a backup's signal list** is taken as a digital signal starting at 0, with one note per name and run: "signal X is not in the signal list: taken as a digital signal starting at 0" (`exec.rs`, `Engine::signal_named`). Only a list with `UnknownSignals::Refuse` (a station with its own list, M4-a3a) refuses such a name. Tests: `backup_mode_accepts_unknown_names_with_one_note`, `permissive_mode_accepts_any_name_once_noted`, `signal_list_rejects_unknown_names`.
- **A-M4-a2a-1 (new) — `SetGO` follows `SetDO`'s rule for a delayed change**: a later `SetGO` of the same signal cancels a delayed one that has not happened yet (`rapid_sys.rs`, `exec_setgo`). The manual states the rule for `SetDO` only (p. 709); `SetGO` (pp. 711-713) says nothing either way. Verify on a controller.
- **A30 (update)**: the automatic answer is now `IoSetup::auto_answer_s` (was `ExecOptions::simulated_input_s`) and an event of the queue at the wait's start plus the answer time; it answers every `WaitDI` / `WaitDO` whose signal no scripted input sets, as before. Two rules are new: (a) the answer belongs to its wait: it carries a token, like a delayed change and a pulse end, and the end of the wait clears it, so when something else ends the wait first (a delayed `SetDO`, the end of a pulse) the answer never writes the signal later (before the fix, `SetDO \SDelay:=0.1, doClamp, 1; WaitDO doClamp, 1; Reset doClamp;` ended with doClamp = 1, written by the answer at 0.5 s); (b) a wait for a value a digital signal does not hold (anything but 0 or 1, e.g. `WaitDI diA, 2`) gets no answer and one note per run ("the wait on diA for 2 gets no simulated answer: a digital signal is 0 or 1"); the wait then ends only if something else gives the value, else with "would wait forever". The run is not refused at such a wait: what a controller does with it is not stated in the sources (the dionum constant `edge` is 2, p. 1659), so only the simulated cell's own write is held back. The log lines are unchanged ("note: waits on inputs are answered by the simulated cell after its response time (A30)", "WaitSignal x = 1: simulated input after 0.3 s (t=...)").

**Sources used for the instructions** (all 3HAC050917-001 rev AC, quoted in the brief's Facts and in the code): SetDO pp. 708-709 (value 0 -> 0, any other -> 1; `\SDelay` max. 2000 s and ERR_ARGVALERR beyond; the cancel rule), PulseDO pp. 577-579 (0.2 s default, `\PLength` 0.001-2000 s, `\High`), SetAO pp. 698-699 (ERR_AO_LIM), SetGO pp. 711-713 (0 .. 2^n - 1, ERR_GO_LIM; 23 bits for a `num`, also SysPar p. 344 Number Of Bits default 23), DInput p. 1258, DOutput p. 1269, AInput p. 1153, AOutput p. 1157, GInput p. 1323, GOutput p. 1328, signals in value context p. 1759 (and predefined data winning over a signal of the same name), signal data types signaldi/signaldo (Set p. 694, InvertDO p. 286, WaitDI p. 1037), ErrWrite pp. 208-209 (80001/80002/80003), Default Value SysPar p. 330 (start value 0; allowed 0 or 1, analog min..max, group 0..2^size-1).

**Decisions** (deviations from the brief marked; each the smallest that kept its intent):
1. **Motion as a blocked state, without touching the planners' arithmetic.** `flush_joints` / `flush_cartesian` start a path at `Engine::planned_end()` (the clock, or the end of a path played earlier in the same instruction) and write `Engine::motion_until = start + duration` instead of `clock += duration`; the step that played the path then puts the top activation in `WaitKind::Motion` until `motion_until` (one place, the end of `Engine::step_once`, which covers the flush micro-step, a move to a stop point, an instruction that fails after playing the queue, and a handler entered then). The program-end flush and a failed program wait for the robot in `Engine::poll_robot`, without an activation. With no event the time step sets the clock to exactly `start + duration`, the same `f64` as before (proved by the golden files).
2. **(deviation) The program counter during a wait for the robot.** After a flush micro-step it stays on the instruction that asked for the queue (as the brief says); after a move to a stop point it is already on the next instruction (the move has been executed; the next instruction waits for the robot). M4-c4's program-pointer view reads it from there.
3. **(deviation) Hold samples.** The brief has `take_instant` push a hold sample at every instant. They are pushed by the end of a timed wait or a wait on a signal, exactly where and when the engine pushed them before (also the zero-length one), so the trajectory of every run without events is bit-identical. An instant inside a motion pushes nothing (the path's samples are there already).
4. **(deviation) Program writes stay in the trace when the value does not change.** The brief: "no event when the value is unchanged (edges only)". `Set` on a signal that is already 1 was always traced, and the golden files hold such writes; so every write an instruction makes is traced and logged, and only the scripted inputs that watch a signal react to edges only. Events (scripted inputs, automatic answers, delayed outputs, pulse ends) are traced only when they change the value (SC-M4-02's "makes no event: the value is already 0").
5. **(deviation) The "not in the signal list" note only when a list exists.** Without any list (old stations, every unit test, a backup before M4-a3a passes its EIO.cfg), every name is a signal and nothing is noted; otherwise every run that sets a signal would get a new note line.
6. **(deviation) The virtual-time limit at a wait.** A wait on a signal whose next event lies past the limit ends the run there with "virtual time limit exceeded" (the brief: every `n > max_virtual_s`). A timed wait or a path that ends past the limit still ends at its own time, and the next instruction reports the limit, as before (`a_wait_longer_than_the_observer_can_count_does_not_hold_the_run` pins that); but no event past the limit is applied on the way (`Engine::pump` takes events only up to `min(clock, max_virtual_s)`, and the time step does not stop at their instants: `Engine::{event_horizon, event_due, next_event}`). So scripted inputs that keep answering each other cannot fill the trace during a long wait (in an earlier version, `WaitTime 20000` with a 0.05 s oscillator made 400 001 trace entries before the limit was reported; now about 12 000, all at or before 600 s). Test: `events_past_the_time_limit_do_not_flood_a_long_wait`. A change ordered for later than the limit is counted in the end-of-run note of decision 12, like one ordered for after the end of the run.
7. **(deviation) The stop flag and the progress cell at instants inside a wait only** (not at the instant that ends it): there the next instruction looks at both, as before (`stop_flag_still_stops` and `progress_still_reported` pin the instruction count and the progress values). A long wait woken by many events stays stoppable (`a_stop_during_a_long_wait_on_events_ends_it_there`).
8. **A wait writes its log line when it is over** (the brief's "completion records"). Before, the line was in the log from the start of the wait (with the end time in its text), so an observer saw it early. The end-of-run logs are unchanged; one mid-run assertion of `tests/machine.rs` changed with this.
9. **Record times.** A record without a time of its own is at `planned_end()`: for the notes an instruction writes after it played a path (a `MoveJ` target's configuration note after the queue was played) that is the path's end, where the old clock was; an event's records are at the clock (its own time, also inside a motion). Consequence for the execution log: an event applied while the robot moves is recorded after the move's record (written when the path was planned, stamped with the move's end), with an earlier time. For M4-c4: the execution log's times are no longer ascending once events happen during motion; "remove records with t_us > now_us" must filter, not cut at the first later record. The handled-error line "error ... handled in ... (t=...)" uses the same rule. (The lead's decision above; lead note L29, point 3.)
10. **(deviation) `WaitSignal` accepts a digital input or output.** The IR has one wait for `WaitDI` (signaldi) and `WaitDO` (signaldo) and D3 keeps the IR unchanged, so the engine cannot tell them apart; any other kind is refused.
11. **(deviation) The signal walk's shape.** `io::signal_names(module, is_signal_arg)` returns the lower-case identity with the name as first written (`BTreeMap`), and `is_signal_arg(callee, ArgAt)` takes `ArgAt::Positional(n)` or `ArgAt::Named(option)` so that `\TimeOutSignal`, `\TimeOutGOSignal` and `\UIActiveSignal` are found too (the brief's `Fn(&str, usize)` cannot name an option). It walks routine bodies, backward and undo handlers, error handlers and their filters, slot and data initializers, and every expression; inspect's walker covers only top-level instructions, so it was not reused.
12. **Output changes after the end of a run** (the end of a pulse ordered by the last instruction, a delayed `SetDO` beyond the end) are not applied; the run ends when the program and the robot have, and one note says how many changes are missing ("note: N output change(s) the program ordered for later ... are not in the trace"). Test: `output_changes_after_the_end_of_the_run_are_noted`.
13. **`ErrWrite` and `Break`** are built here (Approach F, which the brief assigns to M4-a2a; U14 is in this package's list). `Break` is spelled in RAPID text only for RobotWare 6 targets: rapid-core's checker reads BREAK as the RobotWare 7 loop statement for its default target, so the test inserts the instruction as IR.
14. **Speed.** The wait state is boxed (`Option<Box<Blocked>>` on an activation, `Step::Block(Box<Blocked>)`), and the machine's loop and `step_once` look at the event queue and the wait only through two compares when nothing is due (`Engine::step_ready` is the instruction path). Measured with `examples/exec_timing.rs` on the development PC (Windows x86-64, release, the base commit's example and this package's built in turn and run alternately, other work running; medians of 20 runs per round, the minimum across rounds the most reliable figure): logic-loop (800 002 instructions, no I/O) min 125.6 ms before, 131.9 ms after; zoned-chain 4.69 / 4.63 ms; zoned-chain-half-speed 6.77 / 6.77 ms; function-with-motion 4.25 / 4.17 ms; waits-loop-and-joints 0.58 / 0.57 ms. Debug build: logic-loop with 20 000 passes about +9 % (87.0-89.0 ms to 95.1-96.2 ms); calls-and-handlers (48 instructions) 0.088 ms to 0.098-0.107 ms (the walk over the program and the I/O state, built once per run). Reading: programs whose time goes into motion and waits run as fast as before; pure logic costs about 5 to 8 % more in an optimized build (about 9 ns of the 157 ns an interpreted instruction took). The first version cost 21 %; boxing the wait state and the two compares took it to this; a probe build without the compares measured 133 ms against 135 ms. With the final version (one compare more, `Engine::event_due`), three release rounds: logic-loop min 133.6, 132.1, 135.1 ms; zoned-chain min 4.99, 5.02, 4.96 ms; waits-loop-and-joints min 0.606, 0.607, 0.612 ms, within the noise of the figures above. Not an acceptance result.
15. **Golden files.** Three files change because the brief changes what a report holds; each diff was read line by line before it was blessed (`OPENSTATION_BLESS=1`, debug build, only these tests run): `tests/golden/exec/an_unmet_wait_is_an_honest_error.txt` (the new tail of the "would wait forever" message: the error and its log line); `tests/golden/exec/io_trace_is_ordered_on_the_virtual_clock.txt` (the brief's "InvertDO pushes a mark (fix)": `marks: 2` -> `marks: 3`, one added line `0.5 to 0.5 (at 0..0)`); `tests/golden/programs/waits-loop-and-joints.txt` (the same fix for the three `InvertDO` of the loop: `marks: 13` -> `marks: 16` and three added instant marks at 0.6385..., 0.8885..., 1.1385...). Before those two report changes were made, all 99 golden files matched unchanged with Motion, WaitTime and the automatic answer already running as blocked states and queued events. (Written again on `main` with their summaries: the lead's decision above.)
16. **Existing tests changed** (each by what the brief changes): `rapid_sys::tests::system_procedure_names` (`SetDO` is a system procedure now, and the new ones are listed); `tests/machine.rs::a_wait_longer_than_the_observer_can_count_does_not_hold_the_run` (while the wait runs the log ends with "program started: main"; decision 8); `tests/machine.rs::motion_marks_hold_the_moves_alone` (16 marks; decision 15); `inspect` tests (`Step::Call` has `signal`); `exec::tests::a_simulated_cell_answers_waits_after_its_response_time` and the program `waits-loop-and-joints` use `io.auto_answer_s` (same golden files).
- **Public items changed:** removed `exec::ExecOptions::simulated_input_s`; added `exec::ExecOptions::io`, `exec::IoEvent::source`, `inspect::Step::Call::signal`, the module `io` (`SignalKind`, `SignalDef`, `UnknownSignals`, `Occurrence`, `Trigger`, `IoRule`, `IoSetup` with `validate`, `IoSource`, `DEFAULT_GROUP_BITS`). `machine::Machine::clock_s` keeps its meaning ("the end of everything planned so far", now also a timed wait that has begun); `Machine::report` / `into_report` sort marks by start and the trace by time (a no-op for every run without events during motion). App: in `crates/openstation-app/src/imported.rs`, the backup run's `ExecOptions` literal now passes `io: IoSetup { auto_answer_s: self.response_s, ..IoSetup::default() }`. No other code uses the removed field (the app's `simulated_inputs` statistics field is unrelated).
- **Left to other packages, by the brief's split:** the wait options and `WaitUntil` (M4-a2b, done this round); interrupts (M4-b1a, M4-b1b); the app's signal list from EIO.cfg, saving, the `io.*` commands, the golden traces in the app and SC-M4-02 (M4-a3a); the I/O tab (M4-a3b).

#### The options of the waits and `WaitUntil` (M4-a2b)

Brief: [plan/m4-signals-interrupts.md](plan/m4-signals-interrupts.md), section M4-a2b and Approach C, D; Facts 17, 18, 20; decisions D2, D3. Files: `crates/virtual-controller/src/io.rs` (`WaitOpts`), `src/machine.rs` (the wait on a condition, poll instants, what running out of time does), `src/exec.rs` (WaitDI / WaitDO read their options; `WaitUntil` dispatch; WaitTime `\InPos`; module doc), `src/rapid_sys.rs` (the option names and rules, `WaitUntil`, the log lines), `src/lib.rs` (status text), `tests/waits.rs` (new). No other crate is touched; no golden file changed; no public item changed (`Blocked` gains `opts: io::WaitOpts`, `WaitKind` gains `Until { t0, period, polls }`, `machine::TimeoutAction` is new, all crate-private).

**Assumptions** (each with `// ASSUMPTION:` in the code):
- **A-M4-U3 — a wait's deadline is fixed when it begins** (its start plus `\MaxTime`) and nothing during the wait moves it (`rapid_sys.rs`, `Engine::wait_deadline`). It matters once TRAPs run during waits (M4-b1a): a trap does not stop the wait's clock; after the trap the wait ends if its time is up (a wait on a signal looks at the value first). Not stated in the manuals.
- **A-M4-U9 — `\TimeFlag` is set FALSE when the condition is met in time**, also when it holds at once (`machine.rs`, `Engine::wait_met`; `rapid_sys.rs`, `Engine::wait_met_now`). The manual states only TRUE on a time-out (Instr p. 1037). It is not written at all when `\ErrorNumber` is given (Fact 17, the Note on p. 1037) or when `\MaxTime` is missing (p. 1037, "ignored if the MaxTime argument is not included"). Tests: `waitdi_timeflag_true_on_timeout_no_error`, `waitdi_errornumber_wins_over_timeflag`, `timeflag_without_maxtime_is_ignored`.
- **A-M4-U19 — `\UIActiveSignal` is not driven**: it is "set to 1 when the visualization message box is activated on the FlexPendant" (Instr p. 1039) and the message box is not simulated. One note per run covers every display option (`rapid_sys.rs`, `DISPLAY_NOTE`). Test: `display_options_are_noted_once_and_inpos_holds`.
- **A-M4-a2b-1 (new) — the group output of `\TimeOutGOSignal` is set to 0 when the wait begins, like `\TimeOutSignal`, and `\TimeOutGOValue` is checked then** (`rapid_sys.rs`, `Engine::begin_wait`): a value the group cannot hold (0 .. 2^bits - 1) is `ERR_GO_LIM` before any waiting, written into `\ErrorNumber` when there is one (p. 1039 lists ERR_GO_LIM among the constants `\ErrorNumber` can hold), else raised for the error handler. The brief: "apply like TimeOutSignal on a GO"; when a controller checks the value is not stated. Test: `timeout_group_signal_takes_its_value_and_its_limits`.
- **A-M4-a2b-2 (new) — `\TimeOutGOSignal` and `\TimeOutGOValue` must be given together**; one without the other ends the run with "WaitDI/WaitDO takes \TimeOutGOSignal and \TimeOutGOValue together" (`rapid_sys.rs`, `Engine::wait_options`). The manual describes them as a pair (p. 1039) without saying what one alone does. Same test.

**Sources used** (all 3HAC050917-001 rev AC, quoted in the brief's Facts 17, 18 and 20 and in the code): WaitDI pp. 1036-1041 and WaitDO pp. 1042-1047 (`\MaxTime` and ERR_WAIT_MAXTIME; `\TimeFlag` and its rules; `\ErrorNumber` "set to 0 by the system", its constants; `\TimeOutSignal` 0 on entry and 1 on time-out, "can only be used if the argument MaxTime is used"; the display options); WaitUntil pp. 1082-1089 (the syntax with `\InPos` and `\PollRate`, "first check the condition at once", default 0.1 s, minimum 0.004 s, "checked again every 100 ms", errors in the condition "can not be handled with use of the ErrorNumber optional argument"); errnum p. 1672 (ERR_WAIT_MAXTIME covers WaitDI, WaitDO and WaitUntil). The version gating of `\ErrorNumber` / `\TimeOutSignal` stays in rapid-core (`target.rs`); the virtual controller does no version check, as the brief says.

**Decisions** (deviations from the brief marked; each the smallest that kept its intent):
1. **(deviation) `WaitOpts` has no `in_pos`.** `\InPos` is read and accepted as a switch, and nothing is kept: every wait plays the motion queue and waits for the robot before it runs (A28), so "the robot ... must have reached the stop point" always holds (the test checks that a `WaitUntil \InPos` after a move runs at the move's end). `WaitTime \InPos` is no longer noted as ignored, for the same reason; any other `WaitTime` option keeps its "ignored (v1)" note.
2. **(deviation) `WaitKind::Until { t0, period, polls }`**: `polls` is the brief's `k` (instants passed); the next look is at `t0 + (polls + 1) * period`, computed from the count each time (`machine.rs`, `poll_instant`; a test shows 101 periods land on `101.0 * 0.1`, not on the sum of 101 times 0.1). After a look the count covers every instant at or before the clock (`polls_passed`), so a later clock jump (a trap, M4-b1a) cannot make the wait look back. The condition is re-read from the instruction at the activation's pc (`rapid_sys::waituntil_condition`), as the brief says; `finish_wait` now takes the module for that.
3. **Everything that fails at the end of a wait is the wait instruction's error**: the time-out error, an error in the `WaitUntil` condition, a failed write of `\TimeFlag` / `\ErrorNumber`. It is carried to the activation's next step (the mechanism a failed call already uses), which runs the usual handler search with the pc on the wait; a `RETRY` therefore begins the wait again (new options, new deadline) and the retry counter counts it like any RETRY.
4. **A `WaitUntil` that would look again only after the run's time limit ends the run there** ("virtual time limit exceeded"), like a wait on a signal whose next event lies past the limit; otherwise a condition that never comes true would be polled for ever without an instruction to count. The stop flag and the progress cell are looked at on every look that finds the condition false (a long `WaitUntil` stays stoppable; test `a_stop_during_a_long_waituntil_ends_it_at_a_poll_instant`).
5. **At the deadline the value comes first**: a change at the very instant of a wait's deadline is in time (WaitDI; `WaitUntil` evaluates its condition once more at the deadline, Fact 18). Tests: `waitdi_maxtime_raises_err_wait_maxtime` (the input at 0.5 s with `\MaxTime:=0.5`), `waituntil_pollrate_and_maxtime` (the deadline between two poll instants). A `WaitDI` / `WaitDO` looked at again before its deadline with the value still wrong (what M4-b1a does when a TRAP returns into it, A-M4-U3) goes on waiting, as a `WaitUntil` does; it does not finish as met (`finish_wait` also counts a clock or deadline that is not a number as time up, as `wait_over` does, so such a look cannot repeat for ever). Test: `machine::tests::blocked_wait_keeps_the_pc_on_the_wait_instruction` (marks the wait due by hand, as a returning trap will).
6. **The variables of `\TimeFlag` and `\ErrorNumber` are written in the activation's frame when the wait ends**; a conditional one (`\TimeFlag?flag`) writes the routine's optional parameter, which goes back to the caller on return (copy-out, A22). An index in such a variable (`\TimeFlag:=flags{i}`) is evaluated when it is written, not when the wait began. A name that is not a variable of the program is refused when the wait begins.
7. **Options are read once, when the wait begins**; one given twice ends the run ("... is given twice"); an option the instruction does not have ends it naming what it takes (`\PollRate` on WaitDI: "WaitDI/WaitDO has no argument \PollRate"). `\TimeFlag` without `\MaxTime` writes one note per run. `\MaxTime` negative or not a number, `\PollRate` below 0.004 s, `\TimeOutSignal` without `\MaxTime`: honest run errors before anything happens.
8. **Log lines.** A time-out: `WaitSignal diReady = 1: timed out after 0.5 s, error ERR_WAIT_MAXTIME (t=0.500 s)` (or `, \TimeFlag := TRUE`, or `, ERR_WAIT_MAXTIME in \ErrorNumber`); `WaitUntil: timed out after ...` likewise; a `WaitUntil` that ended in time: `WaitUntil: 0.300 s (t=0.300 s)` (none when the condition held at once, as for a WaitDI). The time-out signal's changes are ordinary program writes (traced, with their `Set` lines). The existing `WaitSignal ...` lines are unchanged (now built from one label function).
9. **For M4-a3a (an observation, not changed here):** a name read only inside a `WaitUntil` condition is a signal when the signal list or a scripted input names it (M4-a2a's pre-scan rule, which keeps a misspelt variable an "unknown name" error). In a station without a signal list, `WaitUntil diX = 1` with `diX` named nowhere else therefore stops with "unknown name 'diX'"; a backup gets its names from EIO.cfg once M4-a3a passes that list.
- **Risk for backups.** A backup's `WaitDI x, 1 \MaxTime:=t` with `t` below the response time (0.5 s) now times out where the automatic answer used to end it; with a handler that is the program's own recovery, without one the run ends with "unhandled error ERR_WAIT_MAXTIME". `WaitUntil` in a backup now runs (or stops at an unknown name, point 9) instead of stopping with "not available". No app test names `WaitUntil` or `\MaxTime`; the backup E2E SC-M7-02 has no `\MaxTime`, and it passed in the integration run.
- **Speed:** not measured with `examples/exec_timing.rs` in this package. The instruction path (`Engine::step_ready`) is unchanged except one string compare per call of a system procedure (`is_waituntil`); the wait state stays boxed.
- **Left to other packages, by the brief's split:** interrupts and TRAPs during waits (M4-b1a, M4-b1b; A-M4-U3 is written for them), the app's signal list, the `io.*` commands, SC-M4-02 and the golden traces (M4-a3a).

### M8: the assistant

#### OAuth tokens kept in parts, renewed under a lock, and sign-out (M8-3a4)

Brief: [plan/m8-s3-oauth.md](plan/m8-s3-oauth.md) (facts numbered as there); lead notes L7, L9, L10; decision D16. Belongs with the M8 stage 3 sign-in entries. A library package in `ai-core`; the engine commands, the Preferences cards and the wiring of the window's `Helpers` (`assistant::sign_in`, `AiSettings::helpers()`, the lock folder) are M8-3a7's.
1. **Keeping a sign-in** (`ai_core::oauth::store`). A value of up to 2000 bytes (`PART_MAX`) is one entry; a longer one is `osparts:<N>:<part 0>` under its name and `<name>.p1` .. `<name>.p<N-1>`, at most 64 parts (`MOST_PARTS`). Credential Manager holds at most 2560 bytes in one credential (Fact 21: `CredentialBlobSize` "cannot be larger than CRED_MAX_CREDENTIAL_BLOB_SIZE (5*512) bytes"). Parts are written before the first entry, so a reader never finds a first entry whose parts are missing; parts of an earlier longer value are deleted after it; a missing part or a damaged first entry is an `OAuthError::Store` error, never a panic. Part names hold no `#` (refused by the planned macOS store, xplat §3). A short value that itself begins with `osparts:` is kept in the parts form, so it reads back as written. The `Record` is kept as its JSON (`{"v":1, "tokens", "client_id", "account", "subject", "plan_usage"}`) in base64url under `OpenStation/ai/<id>/oauth` (`record_name`): printable ASCII without space, line break or `:`. No error text holds a kept value.
2. **The token cache** (`ai_core::oauth::TokenCache`, the new field `Helpers.oauth`; `Helpers::default()` stays the only constructor). One slot per provider behind its own mutex; the kept record is read once per provider per cache, then once per renewal. `set_lock_dir(dir)` (first call wins) turns on the lock across programs: while a renewal is due it holds `oauth-<first 16 hex digits of sha256(id)>.lock` in that folder (made with `create_new`, polled every 50 ms, given up after 10 s or on Stop, taken over when older than 120 s, removed after the renewal) and, once it holds it, reads the kept record again: when its access token differs from the slot's, another program renewed (or ended) the sign-in, its result is taken and nothing is renewed. This follows Fact 18: "Store and use the latest replacement, and serialize refreshes for the same session so two processes do not race a rotating token." Wait, poll, stale age and the margin below are OpenStation's choices from the brief. A missing lock folder is made; `PermissionDenied` counts as busy only on Windows (where a file whose removal is under way reports it); elsewhere it is a folder that cannot be written and is an error at once. When the lock cannot be had (held longer than the wait, or the folder refuses it) and the access token has not run out and was not refused, the token is used, as after a failed renewal; otherwise the lock's error is the answer. Stop while waiting is always `Cancelled`.
3. **When a token is renewed** (`oauth::cache::needs_refresh`): when it has run out, or when it is within a tenth of its lifetime of its end (at least 60 s, at most 300 s: `refresh_margin`) and `earliest_refresh_at` (when given) has passed. After a 401 the slot is marked (`TokenCache::force`) and the next request renews whatever the time. A token without a lifetime is never renewed by time. A due token without a refresh token is used until it runs out, then the sign-in has ended (`RefreshEnded`).
4. **The renewal** (`oauth::flow::refresh`, RFC 6749 §6, Facts 8, 26, 28): `grant_type=refresh_token`, `refresh_token`, the client id (the issued one when the record has it), `resource` when set; `scope` only for Entra (the original space-joined scopes, Fact 28), never for the others (Fact 26: omitted "is treated as equal to the scope originally granted"). No client secret. The answer's refresh token replaces the kept one (Fact 8: "the client MUST discard the old refresh token and replace it with the new refresh token"); when the answer has no refresh token, identity token or scope, the kept one stays. `invalid_grant` and the codes Fact 18 lists for an unusable refresh token (`invalid_refresh_token`, `token_expired`, `refresh_token_expired`, `refresh_token_invalidated`, `refresh_token_reused`; `flow::REFRESH_ENDED`) are `InvalidGrant`; the sign-in step then forgets the tokens (keeps the issued client id and the account) and answers `RefreshEnded`. A renewal that fails for any other reason of the network or the server (`Network`, `Server`, `Discovery`) while the token has not run out and was not refused: the token is used. An identity token in a renewal's answer is kept (for a later sign-in hint) but not checked, and the account label is not changed. With `Endpoints::Discover` the server's settings are read for each renewal (once an hour for an hour-long token).
5. **The sign-in step** (`auth::apply`, `auth::forget`, M8-3b-2's one step). `Auth::OAuth(o)`: OpenRouter's profile reads the key kept under `key_name(id)` like a stored key; every other profile asks `ctx.helpers.oauth.access_token(id, o, ctx.secrets, Ctx { transport, now, cancel })` and puts `o.place.header(token)` on the request. `forget` marks the slot for renewal and returns `true` only when a refresh token is kept (so the client's existing one retry after a 401 can help); OpenRouter's key returns `false` (asking again gives the same key). `client.rs` is not changed: its rule (a refused cached credential is dropped and the request sent once more, once per chain entry, M8-2a4a) already covers OAuth; a second 401 is reported. 403 is never retried for OAuth (Fact 16: Entra's 403 is a missing role; Fact 18: `subscription_sharing_user_not_eligible`, "do not repeat the same request or loop through OAuth").
6. **`impl From<OAuthError> for auth::SignInError`**: `NotSignedIn(text)` is `Missing(text)` (the text "not signed in to <id>: Preferences, AI providers, Sign in (or ai.provider.signin id=<id>)"); `RefreshEnded { provider }` is `Expired { what: "The sign-in to <provider> has ended and could not be renewed", fix: "Sign in again (Preferences, AI providers, Sign in, or ai.provider.signin id=<provider>)" }` (capitalised, as the other `Expired` texts of the crate, so `Display` reads as two sentences); every other variant is `Failed(e.to_string())`.
7. **Sign-out** (`TokenCache::sign_out`, `oauth::flow::revoke`, RFC 7009 §2.1-2.2, Facts 18, 27). It holds the provider's slot and lock file, reads the kept record, and when the server has a revocation endpoint (given, or `revocation_endpoint` in its settings) posts `token=<refresh token>`, `token_type_hint=refresh_token` and the client id; 200 is success (Fact 27: also "if the client submitted an invalid token"). Whatever the server answers, the tokens, the account, the subject and the plan flag are forgotten here and the issued client id is kept. The signed-out record is written to the store while the slot is still held, before the slot is replaced and dropped: a chat that asks meanwhile waits for the slot and finds nobody signed in, and one that comes later reads the signed-out record. When the store cannot be written, `sign_out` answers `Store` and nothing changes in this program either (memory and store both still hold the sign-in). The result is `SignedOut::{Revoked, LocalOnly, NotConfirmed(error), WasNotSignedIn}`; `SignedOut::notice(id, o)` gives the sentence for a sign-out the server did not confirm ("... you can disconnect the app in ChatGPT settings" for ChatGPT, "... in the account settings of the sign-in server" otherwise). The "assistant is off" notice of the brief is M8-3c1's / M8-3a7's.
8. **Settings form** (`Auth::OAuth`): `{"type": "oauth", "profile": "oidc" | "entra" | "chatgpt" | "openrouter-key", "tenant" (Entra), "client_id", "scopes", "resource", "endpoints": {"discover": issuer} | {"authorize", "token", "device", "revoke", "issuer", "jwks", "iss_param"}, "redirect": {"host": "127.0.0.1" | "localhost", "path", "port"}, "place", "device"}`. A form this version cannot read whole (an unknown profile or host, Entra without a tenant, no endpoints, a port over 65535) reads as `Auth::None`, like an unknown `type` (the brief's downgrade note).
9. **Mock server additions** (`oauth::mock`): the `refresh_token` grant on `/token` (a new refresh token each time and the old one refused with `invalid_grant` "... (refresh_token_reused)"; `MockConfig.rotate_refresh = false` keeps it and sends none back), `POST /revoke` (an empty 200; the token is refused afterwards), `POST /v1/chat/completions` and `POST /v1/responses` (one short answer, 401 unless `Authorization: Bearer <an access token it handed out and still accepts>`), `revocation_endpoint` in its settings, `MockAuth::refresh_count()`, `MockAuth::refuse_access_tokens()`, `MOCK_ANSWER`, and `MockFail::{InvalidGrantRefresh, RevokeFails, ApiRefuses}`.
- **`// ASSUMPTION:`** `oauth/cache.rs`, `needs_refresh`: `earliest_refresh_at` is read as "not before this time" and overridden only when the token has run out or was refused (the brief's assumption: OpenAI's guide lists the member without its meaning).
- **`// ASSUMPTION:`** `oauth/cache.rs`, `take_lock`: making a file with `create_new` is atomic on the local file systems of Windows, Linux and macOS (std documents only that it fails when the file exists; nothing is claimed for network drives). Two programs that find one stale file at the same moment can both take it over; the re-read after taking the lock still keeps the second from renewing what the first renewed.
- **Deviations from the brief:**
  - `Auth::OAuth(Box<oauth::OAuth>)`, not `OAuth(oauth::OAuth)`: clippy's `large_enum_variant` (the settings are 312 bytes, the other kinds at most 80).
  - The app changed in three lines, because the new variant breaks its two exhaustive matches on `Auth`: `api/assistcmds.rs` (`ai.provider.list` shows "OAuth sign-in"), `ui/assistant.rs` (the Preferences row's sign-in line) and the new i18n text `WorkText::AiPrefOAuth` ("OAuth sign-in"). Built and passed at integration.
  - Signatures follow the flows already in `flow.rs`: `refresh(cx: &Ctx, o, rec)` and `revoke(cx: &Ctx, o, rec) -> Revoked` instead of `(t, o, rec, now, cancel)`; `TokenCache::access_token(id, o, store, cx)`. The sign-out lives in `TokenCache::sign_out` (the brief names its steps under the app's `ai.provider.signout`; M8-3a7 calls it).
  - Another program's renewal is recognised by a different kept access token, not by a later `expires_at` (also right for a token without a lifetime and for a fresh sign-in made meanwhile).
  - When the renewed tokens cannot be written to the store, the sign-in step answers `Store` once (the user learns of the store's fault); this program keeps and uses the new tokens.
  - `quota_covers_chatgpt_usage_limit` is a test in `client.rs`'s test module (`quota` is private); no line of `client.rs`'s code changed.
  - The tests of this package are in a new file, `crates/ai-core/tests/oauth_tokens.rs`, beside `oauth_flows.rs`. The mock has no `api_requires_bearer` flag: its chat always asks for a bearer token it handed out.
  - Added beyond the brief's list: `not_signed_in_says_how_to_sign_in`, `renewal_failure_uses_a_token_still_valid`, `signout_is_kept_before_another_chat_can_read_the_old_tokens`, `cache::tests::{the_margin_is_a_tenth_of_the_lifetime_within_bounds, renewal_is_due_inside_the_margin_and_after_the_end, lock_files_are_named_by_a_hash_of_the_id, a_refused_lock_file_is_busy_only_on_windows, a_lock_held_elsewhere_leaves_a_usable_token_in_use}`.
  - The wait for another program's lock is a private field of `TokenCache` (`None`: `LOCK_WAIT`), set shorter only by `cache.rs`'s own tests; no public knob.
- **CI job** `credential-store (windows-latest)` in `.github/workflows/ci.yml`: the only place `OPENSTATION_TEST_CREDENTIALS=1` is set; it runs `cargo test --locked -p ai-core --lib credential_manager_round_trip_when_asked` (extended with a 6 KB value through `put_long` and the check that one credential refuses it) and fails unless exactly one test passed (D16, L10).
- **For M8-3c3 (Redactor):** the registration points are marked `// Redactor: register (M8-3c3)` in `oauth/cache.rs` (`TokenCache::put`, after the first load, after taking another program's tokens, after a renewal). **For M8-3c1 (netguard):** no new network site; the renewal and the revocation are built by `oauth::request::form` (purpose SignIn) and sent through the transport handed in.

## A second reader for the lead's changes of 2026-12-24 — 2026-12-24 (e)

The lead wrote the golden-file helper of the virtual controller and put two packages together by hand in `crates/ai-core/src/client.rs` (the event-stream framing and the fallback chain); neither had a second reader. Two independent reviewers read one each, and a verifier then tried to refute every finding with a scratch test. All seven were confirmed. Files: `crates/virtual-controller/tests/common/golden.rs`, `tests/golden_rules.rs`, one expectation in `src/exec.rs`'s test module, `crates/ai-core/src/client.rs`, `src/auth/azure.rs`, `docs/testing.md`.

**The golden files' close hold.**
1. **It was too lenient with printed numbers.** Every decimal number of the error line and the log could differ by one of its last printed place, on the reasoning that the engine rounds what it prints. Most printed numbers are not rounded: a value a program printed, the length of a wait and a signal's value are written in full (`fmt_num`), so `TPWrite: 0.5` against `TPWrite: 0.6` passed, 20 % apart where every other number is held to 0.1 %. Now only the engine's rounded formats get that slack, each known by what stands around it: the time a move was held back (two places with a plus sign), an angle of a singularity note (one place before the degree sign), a position (three coordinates in parentheses before `mm`), and the wrist centre's distance in whole millimetres, which had no slack at all and could have failed on another machine at a half millimetre. A time with three places needs none (one of its last place is less than the 0.002 every number gets). A test reads the engine's source and fails when it prints a number in a fixed-place format that is not on this list, so a new rounded format cannot go in without the helper being taught.
2. **Three stated rules had no test.** Breaking the refusal to bless on another machine, the exact hold itself (comparing closely where every character should count), or the form of a line of the deviations file (which the CI step parses) left every test green; `OPENSTATION_GOLDEN_EXACT=1` did not notice the second either. The three are now functions without the environment (`may_bless`, `difference_under`, `deviation_line`) with a test each.
3. **A golden file whose test is left out with `#[ignore]` was skipped silently** (older than the change): the check that every test makes every run of its file took an ignored test for a failing one. It is now reported like a file without its test.
4. **For a trace one sample longer or shorter, the deviations file named 0 and 1** instead of the two lengths.

Each of five rules (the exact hold, the slack, the blessing refusal, the ignored test, the line format) was then broken on purpose, one at a time, and a test failed each time.

**The turn reader in ai-core.**
5. **Words in the last event of a stream were not counted as shown** (older than the merge; the fallback chain made the result worse). An event the server does not close with its empty line is read after the stream has ended. When the answer then turned out to be incomplete, the turn was sent again, up to five times with the same words shown each time, and with fallback models another model then answered under words already on the screen: the rule "only before anything was shown" broken in the one place that did not set the flag. Now such a turn ends there with the stream's error and no fallback. The case is narrow (the body ends cleanly with its last event open; of the wire formats only OpenAI Responses fails as retryable after text), but the code broke the rule it states.
6. **No test stopped a sign-in inside a chain.** The code was right (a Stop pressed while the Azure CLI runs ends the turn as stopped and starts no fallback), but only `Client::turn` was tested and the app calls `turn_chain`. Test added, also for a sign-in that fails without Stop.
7. **No test of what a broken event stream says about a fallback.** Added through `turn_of` with the event-stream framing: damaged or cut off before any word is tried again and may then go to another model; after a word was shown the turn ends, asked once, with no fallback. No provider uses that framing yet; the package that adds the first one (M8-3b-4) adds a chain test with it.

Each of the three new tests fails when the rule it pins is broken (three mutations, restored).

**Checked (the development PC).** `cargo test -p virtual-controller` with `OPENSTATION_GOLDEN_EXACT=1`: 247 passed, 0 failed (17 in `golden_rules`); `cargo test --release -p virtual-controller`: 247 passed, 215 golden comparisons, none beyond the tolerance with the stricter rule for printed numbers. `cargo test -p ai-core`: 294 passed, 0 failed (240 unit tests). clippy with warnings denied clean for the Windows, Linux and macOS targets; the format check clean.