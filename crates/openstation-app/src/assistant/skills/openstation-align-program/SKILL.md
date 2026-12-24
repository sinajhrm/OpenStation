---
name: openstation-align-program
description: Put a robot program (a station's path, or a controller backup's routine) onto a face of a part or fixture, with an offset, then check it and show its RAPID. Use when the user wants a program moved onto a table, a fixture or a part.
---

# Put a program on a fixture

Commands are written here as OpenStation's Command line names them (for
example `reach.check`); as a tool, a command's dots are underscores.

1. Look first. Run `overview`, then `find` with the path's name and with the
   fixture's name, to be sure which path and which part are meant. If two
   could be meant, ask the user which one.
2. Run `describe` for both: the path's moves and its work object, the part's
   faces. A part's top face is the frame named by the part's name and .top
   (Table.top).
3. Run `align` with paths= the path, to= the face's frame, offset= how many
   mm above the face, and from= the work object the path's targets are in
   (or world), so that the program stays right side up. The change is tried
   on a copy first and then follows the user's mode.
4. Run `program.check`, `simulate` and `reach.check`, and tell the user about
   anything the robot cannot reach.
5. Run `rapid.read` and show the RAPID; say what moved and by how much.

Every change is one undo step (`undo`). Do not invent RAPID instructions or
data: use what the tools give you.
