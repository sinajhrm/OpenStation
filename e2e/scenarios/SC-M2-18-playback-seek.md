# SC-M2-18 — Playback places the robot along the last run

**Milestone:** M5 feature (viewport playback of a simulated run), mapped in M2's list of features without a scenario
**Automation:** two tests.
- Engine half: `sc_m2_18_playback_puts_the_robot_where_the_run_was` in `crates/openstation-app/tests/e2e_scenarios.rs`: the run through the facade's `simulate`, the `playback.*` commands through the engine on the same `AppAutomation`, every robot position read back through the facade's `JointState` probe. Once for the demo station, once for the synthetic sample backup.
- Window half: `playback_play_advances_in_the_window` in `crates/openstation-app/tests/ui_headless.rs`: the real window driven without a window (`openstation_app::ui::testkit::Headless`), the commands run as the window runs them (with the window's settings), frames advancing the run. Once for the demo station, once for the synthetic sample backup.
- Unit tests in `crates/openstation-app/tests/api_engine.rs`: `playback_commands_refuse_without_a_run`, `playback_play_refuses_headless_and_names_seek`, `playback_rewind_puts_the_robot_at_the_first_sample`, `playback_seek_pauses`; in `hook.rs`: `trial_copy_has_playback_stopped_and_a_run_shows_its_end`; the kinds in `api::tests::every_command_has_a_deliberate_kind`.
**Tags:** M5 playback

## User goal
After a simulation, look at the robot at any moment of the run (the start, the end, the second where something happened), play the run in the 3D view, pause it, rewind it, from the window and from a script, the local API or an AI client, for a station's program and for an opened backup's routine alike.

## Scenario
```
SCENARIO SC-M2-18: Playback places the robot along the last run
  GIVEN  the demo station simulated once through the hook
  WHEN   playback.seek at=0; at=1; t=<half the cycle>; t=-5;
         playback.seek t=<half>; playback.rewind; playback.play (headless)
  THEN   JointState equals the trajectory's first sample, the report's
         final joints, program::joints_at(trajectory, t), and the first
         sample again (clamped); rewind returns the first sample and leaves
         playback paused; headless play is refused and names playback.seek;
         without a run every playback command is refused ("simulate first")
  TAGS:  M5 playback
```

The engine half also checks:
- Before the run, each of `playback.seek at=0`, `playback.play`, `playback.pause` and `playback.rewind` is refused with `there is no run to play back — simulate first (simulate, or Simulate in the window)`.
- Every compared position is within 1e-9 degrees on each of the six axes; the half-cycle position lies between trajectory samples, so it checks the interpolation, not a stored sample.
- After the refused headless `playback.play` nothing plays and the robot has not moved.

The unit tests add:
- `playback.seek` takes exactly one of `t=` (seconds, clamped to the run) and `at=` (0 to 1 of the run; outside that it is refused); it pauses playback; its answer is `showing the last run at <t> s of <cycle> s, paused` with the joints in degrees as its row.
- In the window, `playback.play` at the end of the run starts again from 0; `rate=` above 0 sets the playback speed and keeps it for later plays; a rate of 0, a negative one, or one that is no number (`1/0`) is refused and changes nothing. `playback.pause` answers where it stopped.
- A run made without a window (the hook's or the engine's `simulate`) leaves playback paused at the run's end, where the robot stands; another station or backup loaded puts it back to the start, paused, keeping the rate.
- None of the four is an undo step: they are kind Setting (a view of the last run), as the Run panels' slider is.

The window half:
- `simulate` as the window runs it (the station's run at once; the backup's on a thread the frames collect, then played as the window plays a finished run).
- `playback.rewind`, five frames: the time stays 0 and nothing plays.
- `playback.play rate=1`, 30 frames: the time is 30 frame times (egui's 1/60 s, kept as an f32) within 1e-9 s, and the robot's joints equal `program::joints_at` of that time within 1e-12 rad: the frame clock advanced the run and the robot followed it.
- The status bar shows the command's answer.
- `playback.pause`, ten frames: the time holds.
- `playback.play` at ten times the cycle per second, ten frames: the time is the cycle's end and playback has stopped by itself.

## One window for every source
A station's run and an opened backup's run are one "last run" (`AppAutomation::last_sim`) with one playback position (`AppAutomation::playback`). Both tests run every step on the demo station and on the synthetic sample backup. The station's Run panel and the backup's Run tab draw the same Play/Pause button and slider: Play/Pause sends `playback.play` or `playback.pause`, letting go of the slider (or clicking it) sends one `playback.seek t=`, the Play/Pause and Rewind shortcuts (ids `sim.play` and `sim.rewind`) send `playback.play|pause` and `playback.rewind`, and the closest-approach Go buttons send `playback.seek t=`. While the slider is dragged, the robot follows it through the same seek the command makes, without a Command line entry per frame.

## What this scenario proves, and what it does not
- It proves that the four commands exist for scripts, the local API and AI clients; that they show the run's own joints at the time asked, clamped to the run; that playing needs the window and is refused elsewhere with a way that works; and that in the window the frame clock advances what `playback.play` started, for both sources.
- The Play/Pause button, the slider and the shortcuts are not pressed by pointer or key in these tests: they build the calls the tests run (one shared function draws the row for both Run panels). A slider drag is screenshot-level only.
- The robot shown at a time is the run's recorded trajectory, interpolated linearly between samples (`program::joints_at`); how closely those samples follow a real controller's motion is the motion planner's question, not this scenario's.
