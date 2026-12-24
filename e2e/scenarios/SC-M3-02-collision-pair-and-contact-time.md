# SC-M3-02

```
SCENARIO SC-M3-02: The collision check reports the expected pair and its contact time
  GIVEN  station.new: the IRB 4600 with the default tool tTool (TCP 300 mm
         out); shape kind=box size=3000,200,2500 at=0,1000,0 (at = the minimum
         corner) renamed Wall, so Wall spans x 0..3000, y 1000..1200,
         z 0..2500; a path Turn with two MoveJ fine taught with path.teach:
         at axes (0, 0, 0, 0, 10, 0) degrees and at (35, 0, 0, 0, 10, 0)
         degrees; the robot back at the first
  WHEN   simulate; collision.check
  THEN   the run turns axis 1 only (the other axes within 1e-5 rad); exactly
         one event, the pair tTool - Wall, a contact, not approximate, not at
         the run's start; its time within 1 ms of the oracle's: the time at
         which axis 1, interpolated linearly through the run's own samples,
         has turned by theta*_tool = min over the vertices (r >= 1000, |phi| <
         90 deg) of tTool's collision pieces of asin(1000/r) - phi; the event's
         point has y within 0.05 mm of the wall's face; AppAutomation::collisions
         holds the report of that run; the message says "1 collision in N
         positions" and the row names both bodies. The test also computes
         theta* for links 1 to 6 (from shell_pieces) and asserts each is above
         35 degrees + 0.01 rad (and the tool's below 35 degrees - 0.01 rad),
         so "exactly one" follows from the oracle
  WHEN   collision.matrix a=tTool b=Wall on=false; collision.check
  THEN   "1 pair turned off"; no event; the message says no collision in N
         positions
  WHEN   undo; collision.check
  THEN   the tTool - Wall event is back, at the same time
  WHEN   collision.matrix a=tTool b=Wall on=false; save path=<file>; open
         path=<file>
  THEN   the pair is still off (the station file's collision section, the
         object key mapped to the opened Wall) and collision.matrix lists it
         as "off (you turned it off)"; the run again: no collision;
         collision.matrix reset=true turns it on (1 collision again);
         robot.joints at the event's joints plus 0.01 rad on axis 1;
         collision.check what=pose reports tTool - Wall in contact
  TAGS:  M3 collision
```

The same scenario runs on an opened backup: the synthetic sample backup
(`imported::write_sample_backup`, into a temporary folder) opened with
`open`, the default tool mounted with `RobotInstance::set_tool` (no engine
command mounts a tool), the wall placed in front of the robot's base, the
two MoveJ fine taught before and after the first move of `Seam_1`, and
`simulate entry=Seam_1`. With a backup open `rename` renames the backup's
routines and data, so the wall keeps the name `shape` gave it there.

Automation: `crates/openstation-app/tests/collision.rs::sc_m3_02_collision_check_reports_the_pair_and_contact_time`
(the station) and `::sc_m3_02_on_an_opened_backup` (the backup). The window's
Collisions button and a typed `collision.check` run the same command in the
background: `tests/ui_headless.rs::collision_check_runs_in_the_background_for_every_source`.

The check that follows a station run by itself (decision D24), as package
ENG-3 left it:
- a run that stops on a program error is checked too (the robot moved
  until the error), by the engine (the error's message ends with what the
  check found), in the window and for an AI client alike:
  `tests/collision.rs::a_run_stopped_by_a_program_error_is_checked_everywhere`
  (the scenario's station, its path Turn ending in a division by zero);
- an AI client's run made while a check runs waits for that check and is
  then checked; the reply holds the check's sentence:
  `tests/ui_headless.rs::an_ai_clients_run_waits_for_the_running_check_and_is_then_checked`;
- a run asked for with `collisions=false` drops a check still waiting for an
  earlier run:
  `tests/ui_headless.rs::a_run_without_the_check_drops_the_check_waiting_for_an_earlier_run`;
- `simulate speed=50` typed in the window runs at 50 % and is checked in the
  background, never inside the call:
  `tests/ui_headless.rs::a_typed_run_at_a_speed_of_its_own_is_checked_in_the_background`.

Why the wrist is bent by 10 degrees: at the all-zero pose the wrist is
singular (axes 4 and 6 in line), and the virtual controller's inverse
kinematics reaches the turned target with axes 4 and 6 at -90 and +90
degrees, so the run would not turn axis 1 alone. Why 35 degrees: measured
with today's shells, the tool reaches the wall at theta* = 0.562 rad and
link 6, the first link to reach it, at 0.646 rad; 35 degrees is 0.611 rad,
between them. The test computes these angles every time; they are not
copied into it.

Numbers: times and the point are compared within the tolerances above,
never bit for bit. Runs in CI on Windows, Linux and macOS with the rest of
`cargo test` (headless, no window, no file outside the temporary folder).
