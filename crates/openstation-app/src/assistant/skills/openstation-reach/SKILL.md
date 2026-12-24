---
name: openstation-reach
description: Check that the robot can run the program and fix its configurations - simulate, check reach and configurations, apply the suggestions the user approves. Use when the user asks whether the robot reaches its targets, or about robot configurations.
---

# Check reach and fix configurations

Commands are written here as OpenStation's Command line names them (for
example `reach.check`); as a tool, a command's dots are underscores.

1. Run `simulate`, then `reach.check`.
2. If configurations are suggested, explain them, then run `reach.check`
   with apply=true to write them (the user's mode decides whether that
   happens at once). With a controller backup open, run `autoconf` with
   path= the routine to list its suggested configurations, and with
   apply=true to write them.
3. Run `simulate` again and tell the user the result.

Every change is one undo step (`undo`).
