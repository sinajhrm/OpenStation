# SC-M5-03

```
SCENARIO SC-M5-03: A whole module becomes rows and comes back the same
  GIVEN  a new station with the IRB 4600-40/2.55 (station.new) and its
         empty program
  WHEN   rapid.write puts a module with a tooldata, a work object, four
         targets, a LOCAL PROC with a routine num and an ERROR handler
         with RETRY, a TRAP (written TRAP name, no parentheses), Set,
         WaitDI \MaxTime, WaitTime, a call with an argument, a WHILE loop
         and comments; then program.sync writes the code from the station
  THEN   the station has the four targets in the work object, where the
         code puts them; the procedure is a path of four move rows (drawn
         in 3D) and six code rows (Set, WaitDI, WaitTime, the call, the
         loop, Reset), with its routine data and its ERROR section as
         written; the trap routine is a trap path of one code row; main is
         kept as written (it calls the path); the written code is the
         module's syntax tree (positions left out:
         rapid_core::ast::normalize); the comments are still in the text
  TAGS:  M5 bidirectional-sync lossless code-to-station
```

Automation: `crates/openstation-app/tests/e2e_scenarios.rs::sc_m5_03_whole_module_to_rows_and_back`,
engine only (`station.new`, `rapid.write`, `program.sync` through
`api::run`). The test also shows that its comparison can fail: one move's
speed changed in the station after the take writes another tree.

The take statement by statement is unit-tested in
`crates/openstation-app/src/codesync.rs` (the `tests` module): corpus file
04 for every RobotWare it names and both north-star programs come back as
the same syntax tree, taking the written text again writes it byte for
byte, and a text with CRLF line ends is carried with LF.

The window runs the same take (Code ▸ To station); nothing new is drawn,
so no screenshot belongs to this scenario.
