# SC-M4-21 — A run through the controller's host gives the headless log

**Milestone:** M4 (execution log: "Execution log from headless and UI runs is identical" rests on this; the acceptance box itself is M4-e's, through the window)
**Automation:** `sc_m4_21_host_run_log_equals_headless_log` in `crates/openstation-app/tests/controller_services.rs`.
- In a window: `the_backup_window_and_the_station_window_use_the_same_controller_calls` in the same file (the log of a run started, stopped, started again and run to its end in a window, by its lines and its SHA-256, against the headless run of the same source).
- Under it: `a_run_is_the_same_however_its_wall_time_was_cut` in `crates/virtual-controller/tests/controller.rs`, and the chunking tests of the machine (packages M4-c2 to M4-c4).
**Tags:** M4 services log host headless determinism

## User goal
Trust the log: whether a program is run by a script without a window or watched in the window at the pace of the clock, with frames of any length and a stall in between, what it did and when is the same, and a hash of the log says so.

## Scenario
```
SCENARIO SC-M4-21: A run through the controller's host gives the headless log
  GIVEN  the synthetic backup of SC-M4-20 and, separately, the demo station
  WHEN   each runs headless (controller.load; controller.start; controller.wait)
         and through the host's pump (HostCore::pump) at real-time pace with
         frames of 7, 16.667 and 33.333 ms in turn and one stall of 250 ms
  THEN   the canonical logs are byte-identical and their SHA-256 hashes equal
         (controller.execlog hash=true against the hash of the host's text); a
         second headless run from the same start gives the same hash; the joints
         the host publishes at each pump equal joints_at(trajectory, t(now)) of
         the finished run, bit for bit; the host's view holds the length of the
         log, not the log; the headless run is kept as the last run, with the
         report log, the final joints and the canonical log
         (AppAutomation::last_exec_log_text) of the host's run
  TAGS:  M4 services log host headless determinism
```

## One window for every source
The host is the same for a station's program and a backup's task: both are loaded as a built program with their run options (`vcbuild::open_program`) and pumped by the same code. The window's host runs that code on a thread and measures the wall time it hands to the pump; a script's host is pumped inside `controller.wait`. The scenario pumps the host directly with scripted wall times, which is what makes it a test: it reads no clock.

## What this scenario proves, and what it does not
- It proves that nothing a run does depends on wall time: frames of any length, and a stall, change only how far the controller's virtual time is brought at each pump, never what happens at a virtual time. The joints shown while the run is computed are the joints its playback shows afterwards at the same time.
- Of the rule that the pump does no work that grows with the run, it proves what can be checked without a clock: after every pump the test takes the host's view apart field by field (a pattern that names every field, so a field added to the view does not compile there until the test weighs it too) and checks that the view holds no report while the run goes on (the report is copied once, when the run ends), that the events it keeps stay within their fixed number, that it holds no watched values when none were asked for, and that it has the log's length, not the log. It does not prove the rest of the rule: a pump that computed something that grows with the run and kept nothing of it would not fail the test. That part is argued from the code and measured in the package notes: what one pump costs is printed by the test, and those figures are not a pass mark.
- "Byte-identical" and "equal hashes" compare runs made in one test run on one machine and one build kind. Across systems the math libraries round differently in the last bits, and logs are compared within a tolerance or by what does not pass through them (docs/testing.md).
- It does not run the window's frame loop: the window's Controller tab, the robot moving live in the 3D view and the finished run in the Simulations manager are package M4-c6, and the north-star program through the window is M4-e1.
