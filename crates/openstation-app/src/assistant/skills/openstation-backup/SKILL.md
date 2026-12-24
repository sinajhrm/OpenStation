---
name: openstation-backup
description: Work in an opened controller backup - its routines as paths, its robtargets as targets, its RAPID modules read and written. Use when a controller backup is open, or when the user asks about a backup's routines, targets or modules.
---

# Work in a controller backup

Commands are written here as OpenStation's Command line names them (for
example `rapid.read`); as a tool, a command's dots are underscores.

With a backup open, its routines are the paths and its robtargets are the
targets; edits patch its RAPID modules, and its main routine keeps its name.

1. Run `overview`, then `rapid.read` without module= for the list of its
   modules, and with module= for one module's RAPID.
2. Prefer the commands that change paths and targets (`align`, `move`,
   `path.add`, `target.create`) to writing a module by hand: each is one undo
   step, tried on a copy first.
3. To change a module's text, run `rapid.write` with module= the module and
   text= the whole module; it is built at once.
4. Run `program.check`, then `simulate` with entry= a routine to run that
   routine.
5. Writing the backup to a file (`export.backup`) always asks the user
   first.

Do not invent RAPID instructions or data: use what the tools give you.
