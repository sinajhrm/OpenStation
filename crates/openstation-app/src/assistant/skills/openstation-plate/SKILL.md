---
name: openstation-plate
description: Program a plate - the outline and the holes of a part's face as one path with a process template, holes first - then check reach and show the result. Use when the user asks to program, cut or process a plate or a sheet part.
---

# Program a plate

Commands are written here as OpenStation's Command line names them (for
example `plate.program`); as a tool, a command's dots are underscores.

1. Run `describe` for the plate: its faces and its exact holes.
2. Run `plate.program` with part= the plate. It programs the top face by
   default (point= a point on another face and normal= out of that face
   choose another one), with the first process template unless template=
   names one. The change is tried on a copy first and then follows the
   user's mode.
3. Run `simulate` and `reach.check`, and report anything the robot cannot
   reach.
4. Run `describe` for the new path and `rapid.read`, and show both.

Every change is one undo step (`undo`). Do not invent RAPID instructions or
data: use what the tools give you.
