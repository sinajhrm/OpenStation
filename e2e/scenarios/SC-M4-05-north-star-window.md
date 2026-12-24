# SC-M4-05 — The north-star demos through the window: live run, speed override, signal panel

**Milestone:** M4 ("The identical scenario runs through the UI with the viewport animating the robot in real time and the speed override working." and "Execution log from headless and UI runs is identical.")
**Automation:** in `crates/openstation-app/tests/northstar.rs`, without a display (they run in CI's `check` job on Windows, Linux and macOS):
- `sc_m4_05_window_host_log_equals_headless_at_100_and_50` (both demos through the window's controller host at 100 % and at 50 %; and, in a window without a display, the developer flags' live run at 50 % through the Controller tab's slider and Start);
- `sc_m4_05_mid_run_override_change_is_logged_and_replays_headless`;
- `sc_m4_05_published_joints_follow_the_logged_trajectory`;
- `sc_m4_05_signal_panel_shows_rule_inputs_at_their_times` (the host's published signal values, `io.force` without a window, and the I/O tab's live Now column and its "Set by hand now" line in a window without a display);
- beside them: `a_paths_own_run_takes_the_run_tabs_speed_override` and `the_status_bar_words_the_controller_as_its_tab_and_the_engine_keeps_its_sentence`.
The window check with a real window at the pace of the clock is the launcher's (`openstation.cmd northstar`, package M4-e2); until it exists the flags it runs (`--run-live --speed --run-log --pace-log --exit-after-run`) are checked by hand and by the window test above.
**Tags:** M4 north-star window override signals

## User goal
Watch the demo program run in the window as it runs on the controller: the robot moves at the pace of the clock, the speed override slows the moves and only the moves, the I/O tab shows each input when the cell sets it, and what the window ran is exactly what a script without a window runs.

## Scenario
```
SCENARIO SC-M4-05: The north-star demos through the window
  GIVEN  e2e/northstar/plasmacut-01/station.ostation and, separately,
         e2e/northstar/pickandplace-01/station.ostation, each opened fresh
         (the robot at the joints the file saved, its signals and rules)
  WHEN   each runs on the window's controller host at real-time pace, pumped
         with frames of 16.7, 33.4 and 8.3 ms in turn and one stall of 250 ms,
         at 100 %, at 50 %, and at 100 % with the speed override changed to
         50 % in the middle of the run (the Controller tab's slider)
  THEN   the canonical execution log is the headless run's at the same
         override byte for byte (simulate speed=; for the change, a headless
         replay of controller.speed pct=50 at the same virtual time through
         controller.wait until=), with the final joints and the cycle time
         bit for bit; the change is one control record at its virtual time
         and the moves planned after it run at 50 %; at 50 % every move takes
         longer while every wait, instant and scripted input's delay takes as
         long, and the I/O events come in the same order from the same
         sources; at every frame the joints the host publishes (what the 3D
         view draws) are joints_at(trajectory, virtual time) of the logged
         run, bit for bit; at every frame the signal values it publishes
         (the I/O tab's live Now column) are the start values with every
         change whose time the run has reached, so each scripted input shows
         at the first frame at or after its time and not before
  AND    in a window (no display), --open <station> --run-live --speed 50
         --run-log <file> --pace-log <file> runs controller.speed pct=50,
         controller.load, controller.start (the tab's slider and Start), and
         the log written at the end is the headless run's at 50 %; the pace
         log has one line per frame, wall and virtual seconds, neither going
         back
  AND    in a window, the I/O tab shows the controller's values while its run
         goes on ("Now: the controller's values at <t> s of its run, live"),
         not before it starts; "Set by hand now" runs io.force signal= value=,
         which sets the signal on the loaded program as one control record of
         its log (refused without a loaded program, for an unknown name, for
         a list)
  TAGS:  M4 north-star window override signals
```

## One window for every source
The host, the Controller tab, the I/O tab and `io.force` are the same for a station, an opened backup and a station file that links one: the live values come from the controller's own signal events, whatever was loaded. The scenario uses the two north-star stations because they have I/O, waits, a retry and an interrupt.

## What this scenario proves, and what it does not
- It proves that a run watched in the window is the run a script makes: the window's host is pumped here with scripted wall times (no clock is read), which is what makes it a test. The window's own frame loop, the controller's thread and its real clock are exercised by the window test of the flags and by the M4-c6 tests; the pacing of a real window (virtual time within 2 % and 0.1 s of wall time) is the launcher's check (M4-e2) and stays [UNVERIFIED] on CI's runners, which render in software.
- "Byte for byte" and "bit for bit" compare runs made in one test run on one machine. Across systems the math libraries round differently in the last bits; that is why no run here is compared with stored digits.
- The speed override in the middle of a run reaches the moves planned after it, not a chain of moves already planned (the virtual controller's rule, M4-c4); a real controller's behaviour there is [UNVERIFIED].
- The cell's timings in the demos are invented (docs/north-star.md); a signal set by hand while the program stands generates no interrupt (the virtual controller's assumption A-M4-c5-1).
