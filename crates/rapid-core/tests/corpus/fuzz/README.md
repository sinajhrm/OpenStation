# Fuzzer regressions

Inputs that OpenStation's own RAPID fuzzer (`examples/rapid_fuzz.rs`,
`tests/fuzz/`) found breaking an invariant, kept after the bug was fixed.

- Each file is the shrunk input the fuzzer saved, with a first line
  `! fuzz: I<n> <what broke>` naming the invariant of `tests/fuzz/oracle.rs`
  and the fix.
- `tests/fuzz_smoke.rs` (`regressions_replay`) runs every `.mod` file here
  through every invariant for every target the fuzzer uses (any RobotWare,
  6.10.01, 8.3), and the fuzzer starts from them as seeds.
- The corpus tests read only `valid/` and `invalid/`: a file here is not
  judged as valid or invalid RAPID. When a fix also settles a RAPID rule, the
  rule gets its own file in `valid/` or `invalid/` as well.

Replay one file with the worker processes:

```text
cargo run --release -p rapid-core --example rapid_fuzz -- --replay tests/corpus/fuzz/<file>.mod
```
