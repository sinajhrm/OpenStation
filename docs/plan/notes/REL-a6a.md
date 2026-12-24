# REL-a6a - Coverage measurement of kine, virtual-controller, backup (and rapid-core)

## Changelog

Internal. `scripts\coverage.ps1`: the table no longer lists a test-support file that a module under `src` takes in with `#[path = "../tests/..."]` (virtual-controller's `tests/common/golden.rs`), so the table's TOTAL row and the `coverage:` line now agree. The number itself was already right. The script's header now explains llvm-cov's warning "N functions have mismatched data".

## User guide

Nothing user-facing.

## Decisions and assumptions

No `// ASSUMPTION:` was added. Entries for docs/decisions.md:

**Coverage: what "functions have mismatched data" means (REL-a6a, 2026-12-24).**
llvm-cov prints this warning when it loads several test programs against one merged profile. The cause: one test program holds an *unused copy* of a function (rustc writes it with source hash 0 and only zero counters), and another test program compiled that function and ran it, so the merged profile holds the function under its real hash. llvm-cov finds no profile record with hash 0, counts the copy as a mismatch, and skips that copy. It then reports the function from the program whose record matches. In the measurements below every mismatched function was in a registry crate (glam, hashbrown, foldhash, allocator-api2). None was in a counted file, so the warning does not change any of the four figures, and the worst-case error in the line percentage is 0 lines for each crate.

Sources (read 2026-12-24):
- The LLVM documentation does not describe the warning. https://llvm.org/docs/CommandGuide/llvm-cov.html has no "mismatched" and no `-dump`. https://clang.llvm.org/docs/SourceBasedCodeCoverage.html has neither "mismatch" nor "hash". It says "A function is considered to be executed if any of its instantiations are executed." https://doc.rust-lang.org/rustc/instrument-coverage.html says "The default option generates coverage for all functions, including unused (never called) functions and generics." So the explanation rests on the tools' source code and on the experiment below.
- llvm-cov, https://raw.githubusercontent.com/llvm/llvm-project/main/llvm/tools/llvm-cov/CodeCoverage.cpp: `warning(Twine(Mismatched) + " functions have mismatched data");`. Under `ViewOpts.Debug` it prints, once per mismatch, `"hash-mismatch: " << "No profile record found for '" << HashMismatch.first << "'" << " with hash = 0x" ...`. The option behind it is `cl::opt<bool> DebugDump("dump", cl::desc("Show internal debug dump"));`.
- The loader, https://raw.githubusercontent.com/llvm/llvm-project/main/llvm/lib/ProfileData/Coverage/CoverageMapping.cpp, `CoverageMapping::loadFunctionRecord`:
  - `if (IPE == instrprof_error::hash_mismatch) { FuncHashMismatches.emplace_back(std::string(Record.FunctionName), ... return Error::success();`: the record is skipped and gives no lines.
  - A function with no profile record at all (`unknown_function`) is loaded with zero counts (`Counts.assign(getMaxCounterID(Ctx, Record) + 1, 0);`). Such a function counts as uncovered and is not a mismatch.
  - "Don't create records for (filenames, function) pairs we've already seen.": the same function from several programs is reported once.
- rustc, https://raw.githubusercontent.com/rust-lang/rust/master/compiler/rustc_codegen_llvm/src/coverageinfo/mapgen/covfun.rs: `source_hash: if is_used { mir_info.function_source_hash } else { 0 },` and "If this function is unused, replace all counters with zero." The same file says: "Functions that are used have a suffix ("u") to distinguish them from unused copies of the same function". (This is the master branch. That toolchain 1.100.1 has the same lines was not checked, but the dumped hashes below are all 0x0, which agrees.)

**What a mismatched function costs the figure.** A skipped copy gives no lines. The function counts as covered, uncovered or left out according to what the *other* programs give:
- (a) Usually another program has a record that matches. The function is then reported once from that program (covered if it ran there). The skip costs nothing.
- (b) If no listed program gives a matching record, the function is **left out**: its lines count in neither the total nor the covered lines. For the virtual-controller measurement this happened for 3 of its 5 distinct names (foldhash `GlobalSeed::get` and `RandomState::default`, hashbrown `DefaultHasher::finish`). They are all registry code, so the counted figure is unchanged. Why no program gave a matching record for them was not found out ([UNVERIFIED]).
- The general bound: if k lines of a crate's own files were left out, the true figure lies between C/(T+k) and (C+k)/(T+k).
- How to check a later measurement: run the script's `llvm-cov report` line by hand with `-dump`, then look for a crate name of the measured crate in the `hash-mismatch:` names.

**Coverage: the counted files are those under `crates/<crate>/src` (REL-a6a, 2026-12-24).**
- A test-support file taken in through `#[path = "../tests/common/golden.rs"]` from `src/exec.rs` is not the crate's source. It is compiled only into the unit-test program. cargo-llvm-cov, the CI tool, leaves out folders named `tests` by default (release brief, Fact 28: "Directories named `tests`, `examples` and `benches` are excluded by default"). So it does not count. (That the default also catches the name `src/../tests/common/golden.rs` is [UNVERIFIED]; REL-b3's first run checks it.)
- The script's number already left it out: it normalises `src\../tests/...` to its full path before the `src` check. The table's name patterns did not, so its TOTAL row said 93.01 % (13 179 lines) where the number said 93.06 % (12 897 lines).
- The fix: files whose name runs through a `..` folder and whose full path is outside `src` are left out of the table by their exact names, taken from the same JSON summary. Now the table and the number agree by construction.
- What still counts, as in cargo-llvm-cov: `#[cfg(test)]` code inside `src` (in-file `mod tests` blocks, kine's `collide/testkit.rs`, backup's `osbackup/tests.rs`).

**Question for the user (acceptance-criterion reading, not changed here).** Should the 85 % gate leave out `#[cfg(test)]` code inside `src`? Today it does not, and neither does cargo-llvm-cov by default. An approximate split from llvm-cov's LCOV export gives these figures without that code: kine 97.2 %, backup 93.6 %, virtual-controller 89.1 %, rapid-core 95.0 %. The LCOV line records count about 1.5 to 2 % fewer lines than the summary, so these are approximate. All four stay above 85 %, so the answer does not change the outcome today.

## Progress

**Done (REL-a6a).**
- Measured the line coverage of kine, backup, virtual-controller and rapid-core again on this branch (base `29094a0`, Windows, Rust 1.100.1, the lane's own instrumented build folder). One crate at a time, with the fixed script: `powershell -NoProfile -ExecutionPolicy Bypass -File scripts\coverage.ps1 -Crate <crate> -Offline -TargetDir <own build folder>`. The result lines:
  - `coverage: crate=kine lines=9924/10077 98.48% minimum=85% files=13`
  - `coverage: crate=backup lines=6204/6483 95.70% minimum=85% files=11`
  - `coverage: crate=virtual-controller lines=12002/12897 93.06% minimum=85% files=12`
  - `coverage: crate=rapid-core lines=9240/9616 96.09% minimum=85% files=14`
- The first three are exactly the lead's figures at `a216e74` (lead note L36). rapid-core's figure is new for the record: M1-a5 had about 95.8 % of 7 404 lines, and the crate has grown since.
- Every test run inside these measurements passed (for example kine `test result: ok. 175 passed; 0 failed`, virtual-controller `test result: ok. 155 passed; 0 failed`, rapid-core `test result: ok. 252 passed; 0 failed`, backup `test result: ok. 117 passed; 0 failed` for the unit-test programs).
- The warnings in the same runs: `warning: 8 functions have mismatched data` (kine), none (backup), `warning: 31 functions have mismatched data` (virtual-controller), `warning: 40 functions have mismatched data` (rapid-core).
- The lead saw 7 for kine and 45 for virtual-controller, in another build folder; the line figures were identical. So the count differs between build folders while the figures stay the same. A likely cause is how the compiler split the code into units in each build (other environment settings or incremental state in the build folder could also explain it); this was not tested ([UNVERIFIED]).

**The warning, explained by experiment.** `llvm-cov report ... -dump` lists each skipped copy as a `hash-mismatch:` line, and all of them have `hash = 0x0`. The distinct names:
- kine: glam `BVec3::new`, `f64::math::std_math::acos_approx`, `std_math::sin`.
- virtual-controller: glam `std_math::sin`, allocator-api2 `Global::deallocate`, hashbrown `DefaultHasher::finish`, foldhash `GlobalSeed::get` and `RandomState::default`.
- rapid-core: the last four of those.
- backup: none.

Loading the merged profile with one test program at a time shows where the count comes from:
- kine: 0 / 3 / 1 / 3 / 1 = 8. The unit-test program gives 1, `golden_trajectories` gives 0.
- virtual-controller: 1+5+5+0+5+1+4+5+1+4 = 31. The unit-test program gives 0.
- rapid-core: 3+4+4+4+4+3+4+2+4+0+4+4+0 = 40.

So the warning counts the copies, once for each program that holds one, of a handful of registry functions.

`llvm-profdata show --counts --function=GlobalSeed3get` on virtual-controller's profile shows the run record (`Hash: 0x849077045418916c`, `Function count: 15357`). No program's export has a record that matches it, which is case (b) above.

**Lowest coverage per crate** (from the script's table; lines / functions).
- kine: all files at 97.89 % of lines or more. The lowest are `collide/testkit.rs` (97.89 % / 100 %, 379 lines; `#[cfg(test)]` support code), `collide/gjk.rs` (97.99 % / 95.31 %), `path.rs` (98.01 % / 98.83 %), `motion.rs` (98.13 %) and `ik.rs` (98.43 % / 96.00 %). Functions never run outside test code: `collide/scene.rs` `CollisionScene::model` (3 lines), `path.rs` `PathError::with_segment` (10 lines), three `Display` impls (`ik.rs`, `motion.rs`, `path.rs`) and one closure in `ik.rs`.
- backup:
  - `restore.rs` 89.99 % / 84.21 % (130 missed lines, 21 functions): nearly all `map_err(|e| names.io(...))` closures for file-system failures during a restore.
  - `safe_path.rs` 92.13 %: `Default::default` and failure paths.
  - `tar.rs` 95.75 %: two `usize::try_from(size)` overflow closures.
  - `irc5.rs` 95.77 % / 90.52 %: I/O-error closures.
  - `package.rs` 96.67 %: `io_err`, and the two size guards "`{MANIFEST}` is longer than `{cap}` bytes" and "`{LABEL}` is larger than ... bytes".
- virtual-controller:
  - `value.rs` 81.56 % / 55.71 %: 31 of its 70 functions are one-line `map_err(|e| format!("robtarget: {e}"))`-style closures for data of the wrong shape, plus `Value::as_str`.
  - `rapid_sys.rs` 88.27 % / 91.07 %: the message functions `connect_not_a_trap`, `connect_trap_not_found`, `connect_target_not_a_number` and `bookerrno_not_a_number`, and some error closures.
  - `exec.rs` 92.84 % / 89.22 %: about 45 one-line `map_err(|e| fatal(...))` closures, `evaluate_module_data` (pub, 3 lines) and `orient_value` (8 lines).
  - `io.rs` 93.96 %: `IoState::resolve`, `PartialEq::eq` for `Event`, one `check_value` error closure.
  - `machine.rs` 94.49 %.
- rapid-core:
  - `target/rw6_signatures.rs` 0 % (60 lines, 4 functions): the generated table's `const fn` helpers `req`, `opt`, `also` and `sig` run only inside the initialiser of `static RW6_SIGNATURES`, which the compiler evaluates. No test can run them at run time.
  - `lower.rs` 95.18 %, `task.rs` 96.06 % and `target.rs` 96.10 % / 93.57 % (accessors `version`, `options`, two `Display` impls, a `Hash` impl, `const fn v2`).

**REL-a6b, REL-a6c, REL-a6d.** Nothing to raise. Every crate is above the 85 % gate by at least 8 points. The explanation of the warning does not change any figure, and the approximate split without `#[cfg(test)]` code keeps all four above 85 % (lowest: virtual-controller 89.1 %). By the brief's rule no test is written only to execute lines. The uncovered functions listed above are mostly error closures for I/O failures and for data of the wrong shape. A few are behaviour that may deserve a test on its own merits, outside the coverage packages:
- backup's two size guards in `package.rs`;
- virtual-controller's CONNECT and BookErrNo messages;
- kine's `PathError::with_segment`.

Brief rule kept: virtual-controller is measured again after M4-c5, and all four before release.

**What REL-b3's `coverage` job must reproduce (ubuntu-latest, cargo-llvm-cov).**
- One measurement per crate (rapid-core, kine, virtual-controller, backup) with `--fail-under-lines 85`.
- The report holds only the crate's own `src` files: kine 13, backup 11, virtual-controller 12, rapid-core 14 at this commit. `-p` only picks the package whose tests run (Fact 28), so the other workspace crates are left out of the report with `--ignore-filename-regex`.
- Folders named `tests` stay out, as cargo-llvm-cov does by default. That should keep virtual-controller's `tests/common/golden.rs` out, as the script does now. But on Linux that file reaches the coverage data as `src/../tests/common/golden.rs`, and whether the default pattern matches a name that runs through `..` was reasoned, not checked ([UNVERIFIED]). The job must check it on its first run: the virtual-controller report lists 12 files and no `golden.rs`. If golden.rs is listed, the figure would be about 93.01 % over 13 files, and the job adds an explicit `--ignore-filename-regex` for it.
- Doc-tests are not counted.
- The job prints its per-crate line figures beside the Windows figures above. The figures should be close but need not be equal: Linux compiles other `cfg` paths, and that is to be seen in the first run.
- The job logs any "functions have mismatched data" warning and is not failed by it.

**Stubbed.** None.

**[UNVERIFIED].**
- The CI job's figures (REL-b3) and any Linux or macOS figure.
- Why no virtual-controller test program gave a matching record for three registry functions (case (b)).
- That rustc 1.100.1 writes hash 0 for unused copies by the same source line as rustc's master branch (the dumped hashes, all 0x0, agree).
- Why the count of "functions have mismatched data" differs between build folders (8 and 31 here, 7 and 45 for the lead); code-unit splitting is only a likely cause.
- That cargo-llvm-cov's default exclusion of `tests` folders also leaves out `src/../tests/common/golden.rs` (REL-b3 checks it: 12 files for virtual-controller, no golden.rs).

**How to run.** `powershell -ExecutionPolicy Bypass -File scripts\coverage.ps1 -Crate <crate> -Offline` (needs `rustup component add llvm-tools-preview` once). To list the mismatched functions, run the script's `llvm-cov report` line by hand with `-dump`. Run the four crates one after the other, never two measurements in one build folder.

**testing.md text, ready to paste** (after the "Line coverage (Windows)" item):

- **Coverage figures and the CI gate.** The local script counts the files under `crates/<crate>/src`, including `#[cfg(test)]` code there, as cargo-llvm-cov does. A test-support file taken in from `tests/` with `#[path]` does not count. The figures of 2026-12-24 (Windows): rapid-core 96.09 %, kine 98.48 %, virtual-controller 93.06 %, backup 95.70 % of lines. The CI `coverage` job (REL-b3, ubuntu-latest, cargo-llvm-cov `--fail-under-lines 85`) is the gate. The script is the way to see the figure before pushing. llvm-cov's warning "N functions have mismatched data" means a test program held an unused copy of a function that another test program ran. The copy is skipped and the function is reported from a program whose record matches, or left out when none does. `-dump` on the script's `llvm-cov report` line lists them. Check that none belongs to the measured crate before trusting a figure (docs/plan/notes/REL-a6a.md; docs/decisions.md once its REL-a6a entry is pasted).

## Boxes

None. The coverage box ("Line coverage >= 85 % for rapid-core, kine, virtual-controller, backup", CI `coverage` job) is ticked by REL-b3 with the CI job's output. The Windows figures above meet it.

## Roadmap rows

None.
