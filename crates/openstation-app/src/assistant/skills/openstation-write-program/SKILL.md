---
name: openstation-write-program
description: Write a robot program for a task described in words - targets, a path and its moves - then check it and show the RAPID. Use when the user asks for a new program or new moves in the station.
---

# Write a program

Commands are written here as OpenStation's Command line names them (for
example `target.create`); as a tool, a command's dots are underscores.

1. Run `overview` to see the robot, the parts and the work objects.
2. Plan the targets and the paths: positions in mm; a target is a tool frame
   whose Z axis points into the surface (on a flat top face it points
   down). Ask the user what is unclear.
3. Make them one step at a time: run `target.create` for each target (at=
   the position in mm, wobj= its work object), `path.new` for the path and
   `path.add` for its moves (path=, target= the targets in order, kind=j for
   MoveJ or kind=l for MoveL). Each change is tried on a copy first and then
   follows the user's mode.
4. Run `program.check`, `simulate` and `reach.check`.
5. Run `rapid.read` and show the RAPID.

Every change is one undo step (`undo`). Do not invent RAPID instructions or
data: use what the tools give you.
