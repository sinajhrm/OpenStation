# OpenStation User Guide

This guide describes OpenStation 0.0.1 (development builds).
`openstation-app --version`, or File ▸ About OpenStation, shows the version
you have: `openstation 0.0.1 (abc1234)` names the commit it was built from
(`openstation.cmd pack` builds that way); `(dev)` is an everyday build.

> Honest status: OpenStation runs its first full loop. The application
> opens a live 3D station with an IRB 4600 you can jog, a Program panel
> whose move rows generate real RAPID, a built-in virtual controller
> that simulates the program and animates the robot, station save/load
> (`.ostation`), a verifiable transfer-package export — and it opens a
> **real IRC5 controller backup** (RobotWare 6), shows its targets and
> paths in 3D, lets you edit and simulate them, and writes the backup
> again with your edits. Real controller communication (M6) is not
> built yet, and that a controller restores an edited backup has not
> been verified on a controller (see "Controller backups" below). This
> guide grows with every user-facing feature (`docs/conventions.md`,
> documentation duties).

## Trying OpenStation for the first time

The first time OpenStation starts, a welcome card opens over the 3D view.
Click **Open the sample station** (or press Enter): the sample
PlasmaCut-01 opens, an IRB 4600 that cuts four holes in a plate with its
torch signals. It is not saved anywhere yet; the title bar says
"PlasmaCut-01 (sample)" and Save asks where to put it. Press **Run** on
the Home tab (or F5): the virtual controller runs the cutting program and
the robot plays it back. The strip under the ribbon then shows the cycle
time; change a speed in Program ▸ Paths and run again, or open the Code
tab to read the RAPID.

The card no longer opens after the sample's first run, or when you untick
**Show this at start**. **Help, Welcome** (in the File menu) shows it
again; `welcome show=true` brings it back at start too. File ▸ Open
sample (Ctrl+Shift+F1 for PlasmaCut-01) opens the sample at any time; it
asks first when there is unsaved work, as File ▸ Open does.

*Checklist for a person trying an installed copy (run once a CI-built
installer exists; the release box stays open until then):* install from
the CI-built installer; start OpenStation; without reading anything, open
the sample and reach a simulated run; note the time from the start of the
install to the first finished run (the goal is under 30 minutes) and
anything that made you hesitate.

## What OpenStation will be

A cross-platform (Windows / macOS / Linux) robot programming and simulation
workbench: lay out a station in 3D, program an ABB robot visually and in
RAPID, run the program on a built-in virtual controller, transfer it to a real
controller, and keep restorable backups. See `docs/charter.md` for scope.

## The window

- **Menu row**: **File** (New station…, Open…, Open backup folder…, Open
  path…, Open recent, Open sample (PlasmaCut-01, Demo station, Sample
  cell), Import part…, **Export geometry…**,
  + STEP plate, Save station / Save station as… (`.ostation`, separate from
  the robot program), Export robot backup… / Close backup for an opened
  backup, Export program (.tar)… / Export transfer package… for a station,
  Preferences, Keyboard shortcuts, About, Welcome, Quit), **Edit** (Undo, Redo, Cut,
  Copy, Paste, Duplicate, Delete, Select all moves, Box select, Selection
  mode, Preferences), quick-access **Save station**,
  **Undo** and **Redo**, then the six ribbon tabs. At the right end: what
  is open, the **theme** button (next theme) and **Preferences**. Every
  file you open, import, save or export is chosen in your system's own
  file dialog.
- **Title bar**: the name of what is open; a `*` in front means unsaved
  changes.
- **Ribbon** (under the menu row): large and small icon buttons in
  captioned groups. Hover a button for what it does and its shortcut. The
  Home tab fits a 1280-pixel-wide window; a narrower one scrolls the
  ribbon sideways.
  - **Home**: Clipboard · Build station · Path programming · Freehand
    (icons: Select, Box select, Move, Rotate, Place target, World/Local,
    Snap) · Program (Synchronize to RAPID, **Reach check**, Run, Export .tar).
  - **Geometry**: Create (with **Export STL/OBJ**) · Modify · Snap ·
    **Measure** (the Measure tool, D).
  - **Simulation**: Run · Check (**Reach check**, **Collisions**,
    Optimize) · Trace and record.
  - **Controller**: Virtual controller · Execution · Transfer · Tools.
  - **Code**: Program · Edit · Transfer (Export, **Open module…**, **Save
    module as…**).
  - **View**: **Theme** (Dark, Light, High contrast, each shown as a small
    picture) · **Accent colour** · **Size** (Larger, Smaller, back to
    100 %) · **Panels** (Browser, Properties, **Reset layout**) · **3D view**
    (**Gradient** background on or off, **Fit**, **Orthographic**, display
    modes, views) · **Lines** (Thin / Normal / Bold / Heavy, the colour
    set, Outline, Behind solids, More…) · **Overlays**
    (Targets, Paths, Work objects, Grid, **Reach envelope**, **Follow robot**) ·
    Settings (Preferences, Shortcuts).
  Choosing a tab brings up the panels that go with it: Home the Program
  panel, Geometry the Geometry panel and the Station browser, Simulation
  the Simulation panel, Controller the controller panel, Code the editor
  in place of the 3D view.
- **Dockable panels & independent windows**: every workbench section
  (**Paths & targets**, **Station**, **Properties**, **Geometry**,
  **Program**, **Simulation**, **Robot**, **Controller**) has an **Undock**
  button and a **`...`** dock menu in its header bar. Dock any section to
  **Left**, **Right**, or **Bottom**, or pop it out into **its own
  independent OS window** (drag onto another monitor, resize freely, and
  click **Dock left / right / bottom** or close the window to dock it back).
  Side panes keep your exact dragged width and never move on their own when
  resizing the main window; **View ▸ Panels ▸ Reset layout** restores the
  default layout.
- **Multi-edge paths & per-edge module instructions** (**Program ▸ From
  edges** / `P`): switch between **Single edge** (straight or circular arc)
  and **Face loop**, leave **Keep adding edges** on to pick multiple edges
  into **one single path** (numbered `#1`, `#2`, … in 3D and in the **Picked
  edges** list). Click any picked edge to edit **its own** Lead-in, Lead-out,
  Overlap, Approach, Depart, Direction, Approximation, Offsets, Speeds/Zones,
  and **Module instructions & calls** — pick a procedure from any module in
  the backup (or station paths) or type any RAPID instruction and attach it
  to **Before approach**, **After approach**, **Before lead-in**, **After
  lead-in**, **Before lead-out**, **After lead-out**, or **After depart**.
  Use **Apply to all** to copy one edge's settings to every picked edge.
- **Browser** (left): two tabs — **Paths & targets** and **Station** —
  each with a live **search filter** and **Expand all (`+`) / Collapse all
  (`−`)** buttons. Empty paths, empty routines, empty work objects and empty
  sections omit the disclosure triangle so you see at a glance what has
  children.
  - **Paths & targets** (station): `main (Program)` contains the paths called
    from `main` with nested `PathCall` sub-paths indented inside their parent
    path (with move count and path length badges in `mm` / `m`), `Other
    paths` for uncalled paths, and collapsible work objects under `Targets`.
    Right-click a path for Simulate, Rename, Reverse, **Orient along path**,
    Align, Repeat, Duplicate, Delete.
  - **Paths & targets** (backup): switch between **Call tree** (entry
    routines like `main` with called procedures nested recursively inside
    their parent, plus path length badges) and **By module**, with
    collapsible work objects under `Targets`.
  - **Station**: collapsible sections for the robot, parts, work objects, and
    targets. Tick boxes hide and show things; right-click an entry for Fit /
    Delete; double-click fits it.
- **Properties** (right): what is selected. For a part: **Placement**
  (X/Y/Z and rotations Rz, Ry, Rx; dragging a number moves it live),
  **Size** (its extent, **Scale by** with **Apply**, and unit presets
  ×25.4 (in), ×1000 (m), ×10 (cm), ×0.001 for a file read in the wrong
  unit), **Display** (mode, colour, opacity), Fit selected, Delete. For a
  station target: its frame, how many program rows use it, its pose
  editor, **Tool orientation & standoff** (**Flip Z (180°)**, **Spin Z**
  `-90°`/`-15°`/`+15°`/`+90°`, and **Shift tool Z** in mm along the target's
  own local Z axis), **Move robot here**. When multiple items are selected
  (via **Box select** or **Ctrl+click**), Properties offers bulk **Move by
  offset**, bulk **Flip Z / Spin Z / Local tool-Z shift**, **Create path
  from targets** (with optional **Sort by nearest neighbor**), bulk **Move
  speed / zone / MoveJ / MoveL**, and bulk **3D shape display mode** — all
  in one undo step. Without a backup the panel has
  **Properties**, **Geometry** (make and place parts), **Program** (Paths, From edges, Optimize, RAPID), **Simulation** (run, collisions, last run) and **Robot** (jog); with one it has Properties, Geometry, Program (Paths, From edges, Optimize, RAPID, Backup), Simulation (Run, I/O), and Robot.
- **Status bar**: the last message, what is selected, the tool and axes,
  and the snap steps.
- **Selection bar & box selection**: the floating bar at the top of the
  3D view sets the **Selection mode** (**All**, **3D shapes**, **Targets**,
  **Paths**; shortcut `M` cycles modes) so clicking, hovering and
  box-selecting only pick that kind of entity. Use **Box select (`B`)** and
  left-drag — or hold **Ctrl+left-drag** in the Select tool — to select a
  set of targets, paths or 3D shapes at once (left-to-right selects items
  enclosed in the box; right-to-left selects items crossing the box;
  **Shift** adds, **Alt** removes). **Ctrl+click** toggles individual
  items. In Box select mode, right-drag orbits and middle-drag pans.
- **Station file vs robot program**: **Save station (`Ctrl+S`)** and **Save
  station as… (`Ctrl+Shift+S`)** always save the `.ostation` station file
  (3D parts, robot setup, targets, paths, and — when a controller backup is
  open — a reference to that backup plus any unsaved RAPID edits).
  Exporting the robot's program or controller backup (`.tar`, backup
  folder, or `.mod` modules) is always a separate action (**File ▸ Export
  robot backup…** / **Export program (.tar)…** or **Home ▸ Program ▸
  Export**).
- **Camera**: left-drag orbits, right-drag, middle-drag or Shift+drag
  pans, the wheel zooms toward the pointer. The view turns about the point
  of the part you start the drag on (a small ring marks it), so what you
  look at stays put. The axis triad in the corner shows the world axes;
  click X, Y or Z to look along it.
- **Other mouse modes** (**Edit ▸ Preferences ▸ Mouse and keyboard**, or the command
  `settings.navigation`), for hands used to another program:

  | Mode | Turn | Pan | Zoom (besides the wheel) | Box select |
  |---|---|---|---|---|
  | **Standard** (default) | left-drag | right- or middle-drag, Shift+left | — | Ctrl+left-drag |
  | **Middle button turns (SolidWorks style)** | middle-drag | Ctrl+middle | Shift+middle | left-drag |
  | **Ctrl and Ctrl+Shift with the left button** | Ctrl+Shift+left | Ctrl+left (or middle) | Ctrl+right | left-drag |
  | **Middle button turns, Shift+middle pans** | middle-drag | Shift+middle | Ctrl+middle | left-drag |
  | **Alt with the mouse buttons** | Alt+left | Alt+middle (or middle) | Alt+right | left-drag |

  Also there: **Turn about the point under the pointer** (off: about the
  view's centre), **Zoom toward the pointer** (off: toward the centre) and
  **Wheel zooms the other way**. The bar at the bottom of the 3D view
  says what each button does in the chosen mode. A click still selects
  and a right-click still opens the menu in every mode.
- **Hover**: the part or station target under the pointer lights up blue
  and its name follows the pointer, so you see what a click will select.
- **Right-click in the 3D view** selects what is under the pointer (a
  right-drag still pans) and opens its menu:
  - a part: Move / Rotate / Scale, Fit selected, **Display** (its own
    mode), **Hide**, **Show only this** (keeps the robot and work
    objects), Delete; Display, Hide and Show only act on every selected
    part when the part you clicked is one of them;
  - a station target: Move / Rotate, **Move the robot here**, Fit
    selected, Delete;
  - a backup's target or work object: Move / Rotate, Fit selected;
  - empty space: Fit all, **Views**, Import part…, Place target.
  When anything is hidden, every menu also offers **Show everything**.
  The entries show their shortcuts and do what the shortcut does.
- **Open recent** (File menu) lists the last ten backups, stations and
  parts you opened, saved or imported, newest first; hover an entry for
  its full path. A file that has gone is taken off the list when you
  pick it. The list is kept in your settings folder (Windows
  `%APPDATA%\OpenStation\recent.txt`, macOS `~/Library/Application
  Support/OpenStation/recent.txt`, Linux `~/.config/openstation/recent.txt`);
  **Clear the list** empties it. The entries are numbered as `recent.list`
  numbers them; choosing one runs `recent.open n=<number>` (you see it in
  the Command line).

### Moving, rotating and scaling things (the gizmo)

1. Select something: click it in the 3D view or in the Browser — a part,
   a station target, or (with a backup open) a target or work object of
   the backup.
2. Pick a tool: **Move (W)**, **Rotate (E)** or **Scale (R)**. Handles
   appear on the selection:
   - Move: drag an **arrow** along its axis, a **square** to move in its
     plane, the **centre circle** to move in the screen plane.
   - Rotate: drag a coloured **ring** to turn about its axis, the outer
     grey ring to turn about your line of sight.
   - Scale (parts only): drag a **box** to stretch along that axis, the
     **centre square** to scale evenly.
   The handle under the pointer turns yellow; while you drag, the amount
   ("by [96.2, 0.0, 0.0] mm", "by 15° about Z", "× 1.5") follows the
   pointer.
3. **Snap** (S, or the toolbar button) makes drags go in steps — 10 mm and
   15° unless you change them in the toolbar. Holding **Ctrl** while
   dragging does the opposite of the current setting.
4. **World / Local** (X) switches the handles between the world's axes
   and the object's own. Scale always uses the object's own axes.
5. **Esc** during a drag puts it back; releasing applies it.

A backup's target or work object shows a ghost while you drag and is
written into the program text when you release — the same minimal patch
as typing the numbers in Properties, so the program is rebuilt and
checked, a change that would break the build is refused, and the change
report lists it. Robot parts cannot be dragged (the robot's setup places
them), nor can a target whose value is computed rather than written as
numbers, nor a work object the robot holds; the status line says why.

Scaling builds a new mesh for the part. Exact hole circles from a STEP
file survive uniform scaling and scaling that keeps their plane round; the
status line says how many became ellipses otherwise (those no longer
snap with **Circle centre**).

### Undo and redo

**Ctrl+Z** undoes the last change, whatever made it: a drag, a typed
value, an import, a placed or deleted target or part, or any edit of an
opened backup — one history, in the order things happened. **Ctrl+Y** (or
Ctrl+Shift+Z) redoes. The Edit menu names what Undo and Redo will do.
Dragging a number field counts as one step. **Delete** removes the
selected part or station target; a target that program rows still use is
kept (remove the rows first), and robot parts are never deleted.

### Copy, cut, paste and duplicate

**Ctrl+C**, **Ctrl+X**, **Ctrl+V** and **Ctrl+D** (also in the Edit
menu, the ribbon's **Home ▸ Clipboard** group and every right-click menu)
work on what you picked last:

- a **part** (or fixture, obstacle, work object): pasted at the same place
  as `Plate_2`, `Plate_3`, … and selected, ready to move with W; from
  another station it brings its geometry along;
- a **target**: pasted in its work object as `Target_10_2`;
- a **path** (click its name in Paths & targets): pasted after it as
  `Path_10_2`, sharing its targets; pasted into another station it brings
  its targets along (same world poses, in a work object of the same name
  when there is one). **Duplicate** (Ctrl+D, or **Duplicate…** in the
  path's right-click menu) asks first: **To new targets (copies)** — every
  target copied at the same place with its own name, so the copy can be
  moved or retaught on its own — or **To the same targets (shared)** —
  the copy goes to the original's targets, and changing one changes both.
  The same with a backup open (new targets are new robtargets in the
  routine's module; the copy is not called anywhere until you call it);
- **moves and calls** (click a move in the tree or the path editor;
  Ctrl+click and Shift+click pick several, **Ctrl+A** picks every move of
  the path): pasted after what you picked, or at the end of a picked path;
- with a backup open, its **moves**, a **routine** or a **target** are
  copied as their RAPID text and pasted as text: moves after the picked
  move, a routine after the picked routine (renamed `Seam_1_2` when its
  name is taken), a target declaration into the same module.

Every paste is one undo step. A paste into a backup is checked like every
other edit: when the program would no longer build, nothing changes and
the status line says why.

What you copy also goes to the **system clipboard** as text — RAPID for
targets (`CONST robtarget …`), paths (`PROC … ENDPROC`) and moves — so it
pastes into Notepad, an e-mail or RobotStudio. RAPID copied in another
program pastes into an opened backup's path (Ctrl+V with a move or routine
picked). Text fields (the Code tab's editor, names, numbers) copy and
paste with other programs too. On Windows this uses the Windows clipboard
directly; on macOS and Linux copy and paste work inside OpenStation only
**[UNVERIFIED]** (no such machine here).

### Unsaved work, autosave and recovery

- The title bar shows `*` while there are unsaved changes.
- **Quit**, **New station**, opening another station or backup, **Sample
  cell** and **Close backup** ask first: **Save** (a station is saved; a
  backup is written as a `.tar` you choose), **Don't save**, or **Cancel**.
- While a station has unsaved changes, a copy of it is written every two
  minutes to `autosave` in your settings folder. It is written in the
  background, so the window keeps working; the status bar shows
  "Autosave" while it runs, and **Cancel** skips that copy. The copy is
  always whole: it is written beside the old one and then put in its
  place. Saving, or leaving with Don't save, removes the copy, also while
  an autosave is still being written.
- If OpenStation did not end normally (a crash, a power cut), the next
  start offers **Open the copy**, **Throw it away** or **Not now**. The
  recovered station opens as "Recovered station", unsaved: press Ctrl+S to
  keep it.
- A backup's edits are not autosaved: write the backup (Export tab) to
  keep them.
- A station file larger than 1 GiB is not opened: OpenStation says so
  instead of reading it, because no station it writes comes near that size.

### Keyboard shortcuts

**F1** shows them all. The main ones:

| Keys | Does |
|---|---|
| Q / W / E / R / T / P | Select / Move / Rotate / Scale / Place target / Edges (path from edges) tool |
| Ctrl+N | New station (choose the robot) |
| X | World or Local axes for the gizmo |
| S | Snap to steps on or off |
| Ctrl+Z, Ctrl+Y (Ctrl+Shift+Z) | Undo, Redo |
| Ctrl+C, Ctrl+X, Ctrl+V, Ctrl+D | Copy, cut, paste, duplicate what you picked |
| Ctrl+A | Pick every move of the selected path or routine |
| Delete, Esc | Delete the selection; cancel a drag or clear the selection |
| F2 | Rename what is selected: one thing in place in the tree (Enter, Tab to the next, Esc), several in the Rename window; every use follows |
| Home, F | Fit everything, fit the selection |
| D | The Measure tool (Esc clears the measurement, a second Esc closes it); its own keys below |
| 1 / 3 / 7 / 0 | Front / Right / Top / Isometric view (Ctrl+1/3/7: Back / Left / Bottom) |
| 5 | Orthographic view on or off (parallel projection, no perspective) |
| Ctrl+Shift+K | Program a plate: the next click on a plate's face makes its program |
| F5, Space, Shift+F5 | Run the simulation, play/pause, rewind |
| Ctrl+K | Auto-configure the selected routine (opened backup) |
| Ctrl+M | The Move window: typed offsets, pose in any frame, nudges, tool axis, align (with a preview) |
| Ctrl+Shift+G | Align the selection (a part, path, routine or everything selected) to a frame |
| Shift+click, Ctrl+click | In a tree: select a range of rows; add or remove one row |
| Ctrl+` | The Command line (the OpenStation API typed) |
| Ctrl+Shift+P | Repeat path (nest / multiply), station path or backup routine |
| Ctrl+Shift+Y, Ctrl+Shift+U | Synchronize to RAPID (station to code), to station (code to station) |
| Ctrl+O, Ctrl+Shift+O, Ctrl+I | Open, open a backup folder, import a part |
| Ctrl+Shift+F1 | Open the sample station PlasmaCut-01 (saved nowhere until you save) |
| Ctrl+S, Ctrl+Shift+S, Ctrl+Q | Save, save as, quit |

Shortcuts do nothing while you are typing in a text field.

### Right-click: everything a thing can do, where it is

Every kind of thing has **one** right-click menu, the same wherever you
click it — the station's Paths & targets tree, a backup's tree, the
Browser, the 3D view:

- **a path** (a backup's routine): Simulate this path; Speed / Zone /
  Type of every move; Move / rotate…; Align to a frame…; Reverse; **Repeat
  path (nest)…**; Orient along path (station); Reach check (station) or
  Auto-configure routine (backup); Optimize tool orientation…; Called from
  main (station); **Select its targets**; Cut, Copy, Paste,
  **Duplicate…**; **Rename…** (several: **Rename 3…**), **Rename
  targets…**; Earlier / Later in main (station); **Delete…** (asks about
  its calls and targets, see below);
- **a move**: its Speed, Zone and Type (MoveJ / MoveL); Move the robot to
  its target; Cut, Copy, Paste, Duplicate; **Rename its target…**
  (several: **Rename the targets of 4 moves…**); then the tree's own
  Move up / down, a section's speed, join / split arcs, Remove;
- **a target**: Move / rotate…; Align to a frame…; Flip Z; Spin Z ▸
  ±45 / ±90 / 180°; Along tool Z ▸ ±1 / 10 / 50 mm; Move the robot here;
  Configurations… (backup) or Add to the path ▸ MoveJ / MoveL and Reach
  check (station); Create path from targets (several); **Select paths
  using it**, **Select moves using it**; Copy, Duplicate; **Rename…**;
  **Delete…** (asks about the moves that use it);
- **a work object**: Move / rotate…, Align… (station); Create target…;
  Select its targets; Work object from 3 points…; **Rename…**, **Rename
  its targets…**; Delete (station);
- **a part**: Move / rotate…; Align…; Fit in view; Program a plate…;
  Path from edges…; Export STL/OBJ; Copy, Duplicate; **Rename…**; Delete
  (the 3D view adds Display ▸, Hide and Show only, and there Program a
  plate… programs the face you right-clicked);
- **a backup's module**: Open in the RAPID editor; New path in this
  module.

**Several selected:** right-click one of them and the menu acts on all
the selected things of its kind (the first line says how many) — for
example Speed ▸ v500 on twelve selected moves sets all twelve, Spin Z ▸
+90° turns every selected target. With a mixed selection the 3D view's
menu offers what they share (Move / rotate…, Align…, Fit, Copy, Delete).

**Earlier in main / Later in main** (a station's path menu) move the path
one place in the order `main` calls the paths; with several paths
selected they all move one place at once (one undo step). A path that is
already first (or last) stays. In the Command line: `path.order
paths=Path_20 up=true` (or `down=true`, or `to=1` to put them first).

**Properties of several:** with several things selected the Properties
tab shows what they share, "(mixed)" where they differ, and changes all
of them at once (one undo step) — **Rename 3…** renames them all (see
Renaming below); the **moves'** speed, zone and type
(also every move of the selected paths); the **targets'** Flip Z, Spin,
Along tool Z and — in a backup — one **configuration** (cf1, cf4, cf6,
cfx) for all; the **paths'** Called from main, Reverse each,
Duplicate…, Repeat… (one path), Delete; the **parts'** display. **Select
its targets** (a path's menu) and **Select its targets** (a work
object's) make exactly this selection, as a box selection does.

**One thing selected:** Properties is a card — its kind and name with
**Rename…** at the top, then a short table of what it is (a backup
target: declared in, used by, work object · tool, configuration, reach,
a CAD hole it sits on), then its actions. Less used parts (the
configuration list, holes, display) start closed; their header says what
is inside.

**Dragging several:** select several paths (or targets, or moves) in a
tree and drag one of them: all of them go. Onto a path they are called
(paths, in the order of the tree; a path never calls itself) or added as
moves (targets); onto a move they go before it; Ctrl while dropping
copies moves instead of moving them. One undo step; a backup's in one
edit.

### Deleting: what goes with it

**A path that is called** (by main or by another path) asks before it
goes: three ticks — **Remove its calls** (main, Path_20 …), **Delete the
path**, **Delete its own targets** (those no other path, and nothing else
in the program, uses; targets shared with other paths always stay). Untick
"Delete the path" to only take it out of main and the other paths. A path
cannot go while its calls stay (the window says so). **Targets that
moves use** ask: delete them **with those moves**, or **only the unused
ones**. Each answer is one undo step; in a backup one edit and one build,
however many targets, moves or routines (50 targets with their moves: a
twentieth of a second in the optimized build).

### Renaming: in place, many at once, with their targets

**In place, in any tree** (as in a file list): click a row to select it,
then click its **name** once more after a moment, or press **F2**. The
name turns into a field with all of it selected:

- **Enter** renames; a click elsewhere renames too (when the name is
  good); **Esc** leaves it as it was (and nothing else: the selection and
  the tool stay).
- **Tab** renames and goes on to the next row of the same kind — the next
  path, the next move, the next target in that work object — already
  open for typing; **Shift+Tab** the one before. A path's moves (or a work
  object's targets) are renamed one after another without the mouse.
- What is wrong with the name shows under the field in red while you
  type (not a RAPID name, a word RAPID reserves such as `ENDPROC`, the
  name of a RAPID instruction, function or data type such as `MoveL` —
  OpenStation keeps those for them —, already used, `main`); Enter waits
  for a good one.
- A double-click still opens or fits as before: the second click must
  come later than a double-click would (the system's double-click time),
  and any other click in between cancels it.

This works on a station's paths (also where they are called), moves,
targets and work objects, the Browser's parts, work objects and targets,
and a backup's routines (also as calls under main), moves, targets and
work objects. **A move is renamed by its target's name** — a RAPID move
instruction has no name of its own, it is `MoveL <target>, …` — so
renaming the move renames that target in every move that goes to it.
`main` keeps its name (the program starts there).

**Many at once: the Rename window.** With several things selected, **F2**,
**Rename 3…** in the menu or in Properties opens it (one thing: Rename…
in its menu or card, or F2 when its row is not on screen). It numbers in
the order the tree shows them:

- **Name**: the new names, from a template with tokens (the **{…}** menu
  inserts them): `{name}` the name now, `{num}` the digits it ends with
  (`Target_120` gives `120`), `{n}` a counter (**Number from** … **by** …,
  **digits** pads it: `{n:3}` gives `010`), `{path}` the path it belongs
  to, `{wobj}` a target's work object. **Presets**: `{path}_{n}`,
  `Target_{n}` (10, 20, …), `p{num}`, `Path_{n:2}`, …
- **Before** / **After**: text put in front of / after every name;
  **Find** / **Replace with** (capitals ignored unless **Same capitals**).
- **Their targets** (when paths or routines are among them): also rename
  every target their moves go to, in the order the moves use them, with
  their own template (`{path}_{n}` from 10 by 10 by default — `{path}` is
  the path's new name), **Count again in each path**. Untick **Rename the
  paths themselves** to rename only their targets (**Rename targets…** in
  a path's menu opens the window this way). A target two of the paths use
  is renamed once, with the first.
- **Preview**: every old and new name before anything changes; a row
  says what is wrong with its name (in red; Rename waits until none is)
  or which other paths use that target too (their moves follow).
- **Rename 12**: one undo step for all of them; a backup's in one edit
  and one build (1 200 targets in about a second in the debug build).
  Names can swap (A to B and B to A at once).

Every use follows: main's and other paths' calls, the moves to a target;
in a backup every module's mention (whole words only, comments and
strings left alone).

The command does all of it: `rename name=Seam_1 to=SeamFront`;
`rename name=Cut_1,Cut_2 to=Cut_2,Cut_1` (a swap);
`rename name=@sel template=Cut_{n:2} targets={path}_{n} tstart=10
tstep=10`; `rename name=path:Seam_1 template=p{n} start=10 step=10` (a
path's targets); `rename name=Seam_1:1-4 template={path}_{n}` (moves: their
targets); `rename name=wobj:wTable prefix=t_`; `rename name=Target_*
find=Target replace=p`; add `dry=true` to see every old and new name
(and what is wrong) without renaming.

### Copy and paste anywhere

Copy (Ctrl+C) takes what is selected: parts, targets, paths (several),
moves of a path, or in a backup its targets (several), a routine or
moves. **Paste (Ctrl+V)** opens the Paste window (Enter pastes, Esc
closes; it remembers your last answer):

- **Targets** (paths and moves): **to new targets** (copies) or **to the
  same targets** (shared — then it stays where it was).
- **Where it goes**: **where it was**; **from one frame onto another** —
  it sits on the second frame as it sat on the first (copy a path from
  one plate's work object, paste it onto the next; in a station the new
  targets go into that work object; in a backup the targets' values move
  and the moves keep the work object they name); or **moved by an
  offset** (X, Y, Z mm and Rx, Ry, Rz °) along the axes of a frame you
  choose.

A backup's instruction lines paste straight after the picked move; RAPID
copied in another program pastes into a backup as before.

### Numbers: type arithmetic

Every number field takes arithmetic as well as a number: `100+25`,
`(400-12)/2`, `3*45`, `-2^2`, `90°`, `25mm+5mm`, `sqrt(2)*50`,
`cos(60)` (angles in degrees), `max(3, 9, 4)`, `pi`. Press Enter (or
leave the field) and it becomes the value. Something that is not a
number (`1/0`, `abc`) leaves the field as it was. Commands take the same
arithmetic (`dx=100/3`).

### Work in the background, with a progress bar

Long work runs on its own while the window stays usable (the 3D view
turns, the trees scroll): opening a backup, importing a part, and edits
of a backup's many targets or moves (turning, moving, aligning, a
configuration for all, speed/zone of many moves, Repeat, Duplicate,
Reverse, deleting — every command that edits a backup). The status bar
shows each with what it is doing, a
progress bar (a percentage when it can count, else moving) and
**Cancel** (it stops at its next step; nothing changes then). A backup
edit runs on a copy of the backup and takes its place when done; other
edits of the backup wait for it ("Wait for … to finish"). Turning 1200
targets of a backup is one edit and one rebuild of its program (well
under a second here), where it used to be one rebuild per target.

### The Command line and the OpenStation API

Everything the windows change is a **command** of the OpenStation API,
with a text form: `moves.set moves=Seam_1:2-5 speed=v500`,
`target.spin targets=@sel deg=90`, `path.repeat path=Seam_1 count_a=3
step_a=0,150,0`, `align objects=Plate to=wTable flip=true`. The
**Command line** (View ▸ Panels ▸ Commands, or **Ctrl+`**) shows every
command your clicks ran, so you can repeat or adapt it, and runs what
you type:

- **help** lists the commands; `help name=path.repeat` shows one with
  its arguments. **Tab** completes command names and argument keys;
  **Up/Down** recall earlier lines; several commands on a line are
  separated by `;`.
- Names are the station's (targets, paths, parts, work objects) or, with
  a backup open, the backup's (its targets, routines, work objects). A
  list is comma separated; `*` matches anything (`p*`), `@sel` is what is
  selected, `@all` everything, `path:Seam_1` the targets a path goes to,
  `wobj:wTable` the targets in a work object. Moves are `Path:3`,
  `Path:2-5,8`, `Path:*`. Paths and moves also take `using:pEdge` (those
  with a move to or through it; `using:@sel`, `using:p*`).
- Lists everywhere a list makes sense: `path.call from=main
  to=Cut_1,Cut_2,Cut_3` (all, in order), `path.add path=Seam_1
  target=p1,p2,p3` (one move each; `before=Seam_1:2` / `after=…`, or
  `step=` in a station), `steps.move path=… steps=1-3 to=… copy=yes`
  (a station path's steps), `moves.move moves=Seam_1:2-4 to=Other
  before=Other:1 copy=yes`, `copy paths=A,B` then `paste` (several
  routines of a backup).
- Recently added: `rename` for many at once (`template=` `{name}`
  `{num}` `{n}` `{n:3}` `{path}` `{wobj}`, `prefix=` `suffix=` `find=`
  `replace=` `case=`, `start=` `step=` `digits=`, `targets=` `tstart=`
  `tstep=` `tdigits=` `each=`, `to=A,B,C`, `dry=true`), `path.repeat …
  skip=a:b,…`,
  `settings.navigation mode=standard|cad|ctrl|middle|alt
  pivot=pointer|centre zoom=pointer|centre invert=yes|no`; before that
  `copy`, `paste` (`targets=new|same`, `from=` `to=`, `d=` `r=`
  `frame=`), `path.delete … calls=yes targets=yes`, `path.uncall`,
  `target.delete … moves=yes`, `plate.program` (`part=`, `point=`
  `normal=`, `template=`, `x=path|+x|-x|+y|-y|robot|away`, `lead=`,
  `side=`, `spin=`).
- A command that needs one thing (`robot.to target=…`) refuses a list
  that names several, rather than taking the first.
- **list** (`what=targets|paths|moves|parts|workobjects|modules`) and
  **get** (`name=…`: position, angles and quaternion) answer questions.
- `run path=file.oscmd` runs a file of commands (one per line, `#`
  comments), stopping at the first that fails.
- The window's own commands run by their shortcut ids (`view.top`,
  `edit.move_window`; `ui.` in front when a command has the same name).
- Every command that changes something is one undo step.

**How parts are drawn** (display commands):

| Command | What it does |
|---|---|
| `display.set objects=… mode=… visible=… opacity=… color=…` | Sets how parts are displayed. `objects` defaults to the selection. `mode` is one of `shaded`, `shaded_edges`, `wireframe`, `points`, `bounding_box`; `visible` is `true` or `false`; `opacity` is 0 to 1; `color` is six hexadecimal digits `rrggbb` (sRGB), for example `ff8800`. At least one of the four is needed. One undo step. |
| `display.global mode=…` | Draws every part in one mode (`shaded`, `shaded_edges`, `wireframe`, `points`, `bounding_box`), or each in its own (`own`). Not an undo step. |
| `display.list [objects=…]` | Lists the global mode, then every object (the robot and its links too) as `Plate: wireframe (own shaded), shown, opacity 1.00, #dcc294`. An object whose name is not its alone is listed with its id: `Plate (id:7): …`. |
| `display.show-only objects=…` | Shows only these parts, with the robot and the work objects, and hides the others. One undo step. |
| `object.hide objects=…` | Hides parts (one undo step). What is hidden is no longer selected. |
| `object.show [objects=…]` | Shows everything again, or only the parts named (one undo step). |

In a script, write the colour without `#` (a `#` starts a comment).

**Placing targets by snap** (target commands):

| Command | What it does |
|---|---|
| `snap.mode mode=…` | Where a placed target lands on the surface under it: `vertex` (the nearest corner of the face), `edge` (the midpoint of the face's nearest edge), `face` (the face's centre), `circle` (the centre of the nearest exact circle, such as a hole rim of a STEP or SAT part), `free` (the point itself). The same setting as the snap bar and the ribbon's snap buttons. Not an undo step and not saved with the station. |
| `target.snap at=x,y,z [dir=x,y,z] [mode=…] [name=…] [wobj=…]` | Places a target as a click with the Place tool does, without a pointer. OpenStation looks along `dir` (default `0,0,-1`, straight down) on the line through `at` and takes the first visible surface on that line, wherever on the line `at` is; hidden parts are not hit. `mode` is the snap for this target only (default: the snap mode set). `name` defaults to the next free `Target_N`; it must be a free RAPID name. `wobj` expresses the target in that work object (default: the world). The tool's Z points into the surface. One undo step. |
| `target.snap at=… path=<routine> [before=…\|after=…] …` | With a backup open: adds a move to a new robtarget there to the routine (at its end, or before/after one of its moves), written with the speed, zone, tool and work object of the move next to it. `path=` is needed with a backup; `wobj=` is for a station only. One undo step. |

Example: `snap.mode mode=edge` then `target.snap at=1550,-40,730
name=pEdge` puts `pEdge` on the midpoint of the plate edge nearest to
(1550, -40). In a station, `target.snap` does not take `path=`: place the
target, then add it with `path.add path=… target=…`.

**Part files** (file commands):

| Command | What it does |
|---|---|
| `import path=<file> [as=parts\|one]` | Imports a part file; a STEP assembly as one part per placed part (`parts`, the default) or as one part (`one`). One undo step. |
| `import.check path=<file>` | What a part file holds, without importing it. |

**Recent files** (file commands, beside `open`, `save` and `import`):

| Command | What it does |
|---|---|
| `recent.list` | The files opened or saved last (File ▸ Open recent), newest first, numbered from 1. |
| `recent.open n=…` | Opens the n-th file of the list, as File ▸ Open recent does: a station or controller backup replaces what is open (as `open`), a part file is imported into the station (as `import`). A file that is no longer there is taken off the list and the command says which. |
| `recent.clear` | Empties the list (File ▸ Open recent ▸ Clear the list). |

`open`, `save` and `import` put their file on top of the list. The list is
kept between runs only in the window; scripts (`--script`, `--exec`), the
local API and MCP without a window keep their own list in memory for that
run. An AI application's call of any `recent.*` command is always shown to
you first, in every mode.

**Samples and the welcome card** (beside `open`):

| Command | What it does |
|---|---|
| `sample.open [name=plasmacut-01\|demo\|cell]` | Opens a sample OpenStation carries in place of what is open, as a station saved nowhere: `plasmacut-01` (the default) is the cutting demo with its robot, table, plate, signals and program run as written; `demo` is the station the window starts with; `cell` is a synthetic controller backup (written to the system's temporary folder first). An AI application is always asked first (it replaces the station). A name that is no sample is refused with the three names. |
| `welcome show=true\|false` | Whether the window opens its welcome card at start; in the window it also opens or closes the card now. Without a window (`--script`, `--exec`, `--serve`) it is refused: a script never changes your preferences. |

**Reading the last run** (simulation commands, beside `simulate`):

| Command | What it does |
|---|---|
| `motion.singularities [wrist=…] [shoulder=…] [elbow=…]` | The linear and circular moves of the last run (the station's, or the open backup's) whose closest approach to a singularity is under the limits: `wrist` in degrees (2), `shoulder` in mm (50), `elbow` in degrees (2). One row per move and kind, in time order, with the time and the closest value; the first line counts them. A backup edited since its run is listed as it ran, and the answer says so. Without a run it says to run `simulate` first. |
| `playback.seek t=<s>` or `at=<0..1>` | Puts the robot where the last run had it at that moment (`t=` in seconds; `at=0.5` is half the run) and pauses. A `t=` outside the run is taken as its start or end. |
| `playback.play [rate=…]` | Plays the last run in the 3D view; `rate=2` plays it twice as fast and keeps that speed. It needs the window: a script, the local API or an AI client without the window uses `playback.seek`. |
| `playback.pause` | Stops playback where it is. |
| `playback.rewind` | Goes back to the start of the run, paused. |

The `playback.*` commands work the same for a station's run and an opened
backup's, change nothing in the station and are not undo steps. Without a
run they say "simulate first".

**Performance** (how fast the 3D view copes with a large part):

| Command | What it does |
|---|---|
| `perf.model file=… [triangles=1000000] [indexed=true]` | Writes a generated torus as a binary glTF (`.glb`): at least `triangles` triangles (8 to 20 000 000), with shared vertices (`indexed=true`) or three vertices per triangle (`indexed=false`). It lists the size (`n` quads around each way), the triangles, the vertices and the bytes. Import it like any part to test how OpenStation copes with a large mesh. |
| `perf.orbit [seconds=3] [modes=…] [out=file.json]` | In the window only: turns the 3D view for `seconds` with no part drawn (the "empty scene" floor), then for `seconds` in each display mode (`modes=` a comma list of `shaded`, `shaded_edges`, `wireframe`, `points`, `bounding_box`; default all), with vsync off while it runs, and reports per mode the frame count, the median, 95th and 99th percentile and longest frame interval, the frames a second at the median and the frames longer than 16.7 ms. Esc stops it. Afterwards vsync, the global display mode and the tool are as before. With `out=` the figures are also written as JSON. Without a window (scripts, the local API, MCP headless) it is refused. |
| `perf.report` | Lists what this run of OpenStation measured: the last import (from before the file was read to the first frame that drew it), the last station opened, the last pick in the 3D view, and the last orbit. The import is listed with its phases: `read` (the file), `parse` (the reader), `weld` (unindexed glTF only), `convert` (units and axes), `add` (into the station) and, with a renderer, `draw` (the rest until the part was drawn). A station is listed with `read` (the file), `parse` (the JSON), `meshes`, `build` (everything else in the file), `cell` (reopening a linked controller backup; 0 without one) and, in the window, `swap` (putting the station in place) and `upload` (until the renderer held every mesh). Opened without a window, a station is timed until it is built and shows "not drawn". |

An AI application is asked before `perf.model` runs (it writes a file), and
`perf.orbit` is never counted as reading. The launcher's `perf` command runs
the whole check on the optimized program (see "Setting up and running").

**The network and the local API:**

| Command | What it does |
|---|---|
| `ai.enable on=` | "Use the assistant": `true` (the default) lets it reach its providers, `false` stops it. Works without a window too; kept in the settings. Not offered to AI applications. |
| `api.serve on= port=` | The local API (Preferences ▸ Automation): `on=true` (the default) serves, `on=false` stops, `port=` (1024 to 65535) moves it and keeps it on or off. The window's preference: refused without a window; not offered to AI applications. |
| `net.report` | Every connection, listener and program start of this session, allowed or refused, and the switches in effect. AI applications may run it. |

**Collisions** (the same with a station and with a backup open; see
"Checking and recording a run"):

| Command | What it does |
|---|---|
| `collision.check [what=run\|pose] [clearance=] [tip=] [bodies=]` | Checks the last run (`run`, the default) or the robot where it stands (`pose`) and lists each pair with its contact time, then "N collisions in M positions". `clearance=` (mm) also lists near misses; `tip=` (mm, 5 by default) leaves the tool's last part before the TCP out; `bodies=` keeps only pairs with these bodies. Reads only. |
| `collision.matrix [a= b= on=] [reset=true] [clearance=]` | Without arguments, lists the pairs that are not checked and why. `a= [b=] on=true\|false` turns every pair between the bodies named on or off; `reset=true` puts every pair back; `clearance=` sets the station's near-miss distance. Each change is one undo step and is saved with the station. |
| `collision.live [on=]` | The live highlight: `on=true` checks where the robot stands while you jog it or a run plays, and tints and labels bodies in contact; `on=false` stops it; alone it says whether it is on. Kept with your preferences; needs the window (elsewhere use `collision.check what=pose`). |
| `simulate collisions=false` | Runs a station's program without the collision check that otherwise follows every station run. |

**Simulated I/O** (the same with a station and with a backup open; see
"Simulated I/O" under "Checking and recording a run"):

| Command | What it does |
|---|---|
| `io.signals [problems=true]` | The signal list: type, start value, where each comes from, what uses it, problems. `problems=true` lists only the problems. Reads only. |
| `io.signal.add names= type= [initial=] [min= max=] [bits=]` | Adds signals (`di`, `do`, `ai`, `ao`, `gi`, `go`). |
| `io.signal.edit names= [initial=] [type=] [min= max=] [bits=]` | Changes every listed signal (names, `*` patterns, `@all`); a backup's `EIO.cfg` signals take only `initial=`. |
| `io.signal.delete names= [rules=true]` | Deletes signals; `rules=true` also deletes the scripted inputs that use them. |
| `io.at t= signal= value=` | A scripted input at a time from the run's start. |
| `io.react when= becomes= after= signal= value= [nth=] [from=]` | A scripted input that answers an output's change. |
| `io.rules` / `io.rule.delete ids=` | Lists the scripted inputs with their numbers / deletes them. |
| `io.answer s=` / `io.answer off=true` | The automatic answer to waits. |
| `io.trace` / `io.value signal= t=` | The last run's signal changes / a signal's value at a time of the last run. Read only. |

**The controller.** OpenStation's virtual controller holds a program the
way a real one does: you load it, start it, stop it, step through it.
The commands are the same whether a station or a controller backup is
open, and the window's Controller tab runs them (see "The Controller
tab"):

| Command | What it does |
|---|---|
| `controller.load` (`entry=`) | Builds the open program and loads it; the program pointer is on `main`, or on the routine you name |
| `controller.restart` | Loads it again from the start: data and signals at their start values, motors on |
| `controller.start` (`step=into`, `over`, `out`, `motion`; `cycle=once`, `forever`) | Starts or continues the program, or runs one step: into a called routine, over it, out of the routine, to the next move |
| `controller.stop` (`mode=stop`, `instr`, `cycle`, `qstop`) | Stops it so that it can go on: at once, when the instruction is done, or at the end of main |
| `controller.pp` (`to=`, `module=`, `line=`, `column=`) | Moves the program pointer to main, to a routine, or to a line of a routine |
| `controller.speed pct=` | The speed override, 1 to 100 % |
| `controller.motors on=` | Motors on or off (off stops a running program) |
| `controller.opmode mode=auto`, `manual`, `manual-full` | The operating mode; in `manual` the program runs at 25 % at the most |
| `controller.pace rate=realtime`, `max` or a factor up to 1000 | In the window: how fast the controller's time runs against the clock |
| `controller.state` | Running or stopped and why, program pointer, motion pointer, speed override, motors, mode, virtual time |
| `controller.watch` (`add=`, `remove=`) | The values of program data as RAPID text; a routine's own data can be read while the program is stopped in that routine |
| `controller.execlog` (`from=`, `count=`, `hash=true`) | The execution log: every executed statement and every event with its virtual time; or the log's SHA-256 |
| `controller.execlog.export path=` | Writes the log to a file |
| `controller.wait` (`until=stopped` or seconds, `timeout=`) | In scripts: lets the program run until it stops, or to a virtual time, where it is stopped. A program that runs in cycles never stops by itself: give it a time, or ask for a stop at the end of its cycle first (`controller.stop mode=cycle`) |

**In the window** the program runs against the clock, and
`controller.state` says where it is. **In a script** nothing runs between
two commands: after `controller.start`, `controller.wait` lets the
program run as fast as it can be computed. `controller.wait until=12.5`
stops it at 12.5 s of virtual time, so the next command (a change of the
speed override, a move of the program pointer) happens at exactly that
moment; `controller.start` goes on. A step (`controller.start
step=into`) runs to its end at once.

**Three speeds, three different things.** The *speed override*
(`controller.speed`, `simulate speed=`) is part of the run: moves take
longer, and the log says when it was changed. The *pace*
(`controller.pace`) is how fast you watch: it changes nothing in the run.
The *playback rate* is how fast a finished run is played back.

**What changes a run is in its log.** A change of the speed override, a
move of the program pointer, a signal set by hand and the motors going off
while the program runs are lines of the execution log. A stop and a start
are not: the run is the same run. When a program runs in cycles
(`cycle=forever`) each cycle ends with its own "program ended" line and
the next begins with "cycle 2 started".

**Running in cycles.** `cycle=` is taken at every start:
`controller.start cycle=forever` runs main again each time it ends, and a
later `controller.start` without it lets the cycle in progress be the
last. From one cycle to the next the program's data, its signals and its
interrupts stay as they are, and interrupts are permitted again: an
interrupt connected once, in a part of main that runs in the first cycle
only, answers in every cycle. A program that connects the same interrupt
variable in every cycle must delete it first (`IDelete`), or its second
cycle ends with the error that the variable is already connected. The
motion settings (AccSet and the like) go back to their defaults at the
start of every cycle: set them in the part of main that runs every cycle.
A start after the program has ended, and every move of the program
pointer, begin from the beginning instead: interrupts are erased and the
motion settings are at their defaults. Each cycle's moves, log lines and
signal changes are kept for as long as the program is loaded, so a
program left running in cycles for hours uses more and more memory:
`controller.restart` empties it. (How a real controller treats interrupts
and motion settings at the next cycle has not been checked; decisions.md,
round 12, M4-c5.)

`simulate speed=50` runs the program once at half speed, without the
controller: the override is that run's alone. When a run through the
controller ends, it is the last run: playback, `io.trace`, the Run tabs
and a backup's insights read it.

**Writing down what a run did, and checking it.** `simulate log=<file>`
writes the run's execution log (the canonical text that
`controller.execlog` shows), and `report=<file>` a JSON report: `entry`,
`speed_pct`, `cycle_time_s`, `final_joints_rad` (exact),
`final_joints_deg`, `io` (each change's `t`, `signal`, `value`,
`source`), `log_sha256` and `error` (null for a clean run). Both files are
written also when the program stops with an error, and a missing folder
is made; a run that could not start (the program does not build, no
robot, no code) writes neither. `allow_failure=true` lets a run whose
program stops with an error succeed as a command, so a script that checks
a failure goes on. In the window a `simulate` with any of these arguments
runs as the engine's run (its files are there when the command returns),
and the collision check follows in the background as after every run. An
AI application is asked before it runs a `simulate` that writes files.

**`sim.expect path=<file>`** checks the last run against an expectations
file and fails with every finding, one per line (so a script stops
there). Run `simulate` first. The file is JSON with `"format":
"openstation-expect"` and `"version": 1`; every other key is a check and
is optional, and a key the format does not know is refused (a misspelt
key never switches a check off):
- `"robotware": "6.10.01"`: the program builds for this RobotWare with no
  diagnostic at all.
- `"error": null`: the run ends without an error; `"error":
  "ERR_WAIT_MAXTIME"`: it ends with an error whose message holds the text.
- `"final": {"at_target": "pH4App", "tol_mm": 0.001, "tol_deg": 0.001}`:
  the tool's centre point ends on that station target, in the
  configuration the target is written with.
- `"io": [["doTorchOn", 1, "program"], ["diArcOk", 1, "rule"], ...]`: the
  complete list of signal changes in order (source `program`, `rule`,
  `answer`, `delayed`, `pulse` or `by hand`); `"rule_delays": true`: every
  change a scripted input made came its delay after a change that set it
  off (any earlier change of the watched signal to the awaited value, not
  only the latest); `false` checks nothing.
- `"cycle": {"lower_bound_s": 14.0, "nominal_s": 15.8, "tol_rel": 0.02}`:
  the cycle time is at least the bound and within 2 % (or `tol_rel`) of
  the nominal time; either may be left out.
- `"log": {"must_contain_in_order": [...], "must_not_contain": [...],
  "exactly": [["text", n]]}`: texts of the execution log in this order,
  texts it never holds, texts on exactly n lines.
- `"rims": [{"part", "near_target", "moves", "start_target", "radius_mm",
  "tol_mm", "min_sweep_deg"}]`: a cut around a hole lies on the part's
  hole edge (station runs).
- `"pierce": [{"target", "part"}]`: the target stands exactly on the
  centre of the part's hole edge, tool axis down.

A check whose data the run does not have (a cut on an opened backup's
run, a part that is not there) is a finding, never a pass.
`e2e/northstar/plasmacut-01/expected.json` is a complete example. An AI
application is asked before `sim.expect` reads its file.

**Developer** (Python extensions; none of these is offered to AI
applications):

| Command | What it does |
|---|---|
| `dev.enable on=` | The Developer section: `true` (the default) switches it on, `false` off. Works without a window too; kept in the settings. |
| `ext.python action= path= yes=` | Python for extensions. `status` (the default) lists it; `install` and `update` download (uv, then Python and ruff through uv), only with the Developer section on and `yes=true` (the window asks with a card instead); `use path=` chooses another Python, `use` alone goes back to OpenStation's own. |
| `ext.mode mode=` | What runs of extensions you start may change without asking: `plan`, `ask` (Keep or Undo, the default) or `auto`. |
| `dev.source.init\|status\|branch\|list\|read\|search\|write\|edit\|diff\|commit\|delete\|abort-merge\|exec` | Source mode: OpenStation's own sources on a branch of your own (see "Source mode" under the Developer section). |

**Diagnostics** (see "Getting help: diagnostics"):

| Command | What it does |
|---|---|
| `diagnostics names= lines=` | The diagnostics bundle (reads only). |
| `diagnostics.save path= names= lines=` | Writes it to a text file (an AI application is always asked first). |
| `log.level level=` | How much the log keeps (`error`, `warn`, `info`, `debug`, `trace`, `off`). |
| `log.folder` | Shows the log folder (in the window); names it otherwise. |
| `crash.list pending=` | The crash reports kept on this computer, newest first (reads only). |
| `crash.show name=` | One crash report's text (reads only). |

Wherever a command takes `objects=`, an entry can be a name (`*` for any
run of characters, capitals ignored), `@sel`, `@all`, or `id:<n>`:
exactly the object with that id. Names need not be unique (a file
imported twice gives two parts with one name) and a name then means all
of them; the id means one. An id holds while the station is open; a
station opened again numbers its objects anew (the file's ids are mapped
on load), so a script kept for later should use names.

Without a window: `openstation-app --script file.oscmd` runs a file,
`openstation-app --exec "station.new; target.create name=a at=1500,0,800;
list what=targets"` runs commands given on the line. Each prints what it
did; the exit code is 0 when all ran, 1 at the first that failed (the
line is named). Secret arguments (`key=`, `token=`, `password=` and the
like) print as `••••`. Rust programs use `openstation_app::api::run` the
same way.

**The north-star demo.** `e2e/northstar/plasmacut-01/` holds the
PlasmaCut-01 demo: open `station.ostation` to see it (a plate with four
holes on a table, a torch, a program that runs as written with its I/O and
error handler), or run `openstation-app --script
e2e/northstar/plasmacut-01/run.oscmd` from the repository folder to run it
without a window and check it with `sim.expect`. Everything in it is
synthetic (`e2e/northstar/README.md`). The same station ships inside the
program: File ▸ Open sample ▸ PlasmaCut-01, or `sample.open`.

Two variants show what the program does when the arc does not answer:
`variants/arc-retry.oscmd` (hole 3's arc answers late once: the wait
times out, the program's error handler strikes again and `RETRY`
succeeds) and `variants/arc-fails.oscmd` (hole 3's arc never answers:
the run stops with `ERR_WAIT_MAXTIME`). Each opens its own station file
(`variants/arc-retry.ostation`, `variants/arc-fails.ostation`: the demo
station with other scripted inputs for the arc), runs it and checks it
with `sim.expect`. A script whose program is meant to stop with an error
runs `simulate allow_failure=true`, so it goes on to `sim.expect`, which
checks that error (`"error": "ERR_WAIT_MAXTIME"` in the expectations
file).

`e2e/northstar/pickandplace-01/` holds the second demo, PickAndPlace-01:
an IRB 1200-7/0.7 picks a part from a nest and places it in another. Its
program waits for the part with `\MaxTime` (the first wait always times
out once, and the error handler retries with `RETRY`) and watches the
photo-eye with an interrupt (`CONNECT`, `ISignalDI`, a `TRAP` that
reports an object it did not expect). Open `station.ostation` to see it,
or run `openstation-app --script e2e/northstar/pickandplace-01/run.oscmd`
from the repository folder to run it without a window and check it with
`sim.expect`. Everything in it is synthetic: the feeder's, the
photo-eye's and the stray object's timings are simulation choices.

### Getting help: diagnostics

OpenStation keeps a log of every run: the window, `--serve` and `--mcp`
write it to the `logs` folder beside your settings (File ▸ **Open the log
folder**, or `log.folder`). Each run has its own file,
`openstation-<date>-<time>-<process>.log`; the ten newest are kept, each
at most 5 MiB. Verification runs, `--script` and `--exec` keep their log
in memory only.

**How much it keeps.** Edit ▸ Preferences ▸ Developer ▸ **Log detail**: error, warn,
info (the default), debug, trace or off; or `log.level level=debug`. To
change it for one run only, set the environment variable
`OPENSTATION_LOG=debug` before starting OpenStation.

**The diagnostics bundle.** When you ask for help, File ▸ **Save
diagnostics…** writes a text file (or type `diagnostics.save
path=<file>`; `diagnostics` shows the same text in the Command line). It
holds the version and build, your system and graphics adapter, your
settings (no ports or paths; only how many AI providers you set up), how
many network attempts OpenStation made, what is open (how many parts,
work objects, targets, paths and moves, whether the program builds, the
last simulation), how many crash reports there are, and the last lines of
the log of this run and of the run before. In those log lines, the status
bar's messages and the details of failed commands say "(left out:
names=true shows it)" and the names of routines and tasks show as `‹…›`;
the time, the kind of line and the commands' names stay. Add `names=true`
to include the names of parts, paths, routines, modules and the file, and
the left-out log text (every number in it then shows as `#`); add
`lines=1000` for more log lines (at most 2000).

**What it never holds.** Keys and tokens (also those OpenStation got from
environment variables, token commands or sign-ins), secret arguments such
as `key=` or `authorization:` (shown as `••••`), your home, settings and
temporary folders (shown as `~`, `<config>` and `<temp>`), full paths (a
file shows by its name only: `cell.ostation`, or `~/…/cell.ostation`
below your home folder) and coordinates. The log file itself, on your
computer, has the same redaction but keeps the status bar's messages
whole. Read the file before you send it to anyone: OpenStation never
sends it anywhere. This works the same with a station and with an opened
backup.

**A line typed by mistake.** When a typed line is refused because its
first word is no command, or because a word of it is no argument of the
command, that word is not written to the log at all: the log notes that
such a line was refused, and the status bar alone shows the word. So a
key pasted into the Command line by mistake, alone or with `key=`
forgotten, stays out of the log file and out of every bundle. One case
is left: a key OpenStation has never stored cannot be told from other
text, so one typed as the *value* of an argument that is not secret (as
a file name, say) is kept like any other value, in the log file on your
computer and in a bundle saved with `names=true`.

**Which version you have.** `openstation-app --version` prints one line,
for example `openstation 0.0.1 (abc1234)`; File ▸ About OpenStation, the
diagnostics bundle and crash reports show the same line. The part in
brackets is the git commit the program was built from, or `dev` for a
program built without it (every build the launcher makes for itself;
`openstation.cmd pack` and `sh openstation.sh pack` build with the
commit). Give this line when you report a problem.

**Crash reports.** If OpenStation stops because of an internal error, it
first writes a crash report into the `crashes` folder beside your settings
(`crash-<time>-<process>.txt`; the ten newest are kept). It holds the
error's message, where in the program it happened, the version, a
backtrace and the log's last lines, with keys, tokens and your folders
left out as in the log. Like the log, it stays on your computer:
OpenStation never sends it anywhere.

The next time you start OpenStation, a card says when it stopped. **Show
the report** shows the text, **Save diagnostics…** writes the diagnostics
bundle (which names the newest report), and **OK** closes the card: it is
not shown again for that report. When OpenStation also kept a copy of
unsaved work, the recovery offer is shown below the card.

When only a background task stops on an error (an edit, an import),
OpenStation goes on, the status bar says so, and a report is written too;
such reports are listed but never shown as a card.

In the Command line, `crash.list` lists the reports, newest first (with
`pending=true`, only the stops not seen yet), and `crash.show name=<file>`
shows one (the file name as `crash.list` shows it). The same two commands
work in `openstation-app --exec "crash.list"` (and in `--script` files),
which read the reports beside your settings without changing them; such
runs write no crash report of their own. A stack overflow or running out
of memory ends the program without a report.

For support, `openstation-app --crash-test` stops the window on purpose
on its first frame, to check that a report is written.

### Other programs: the OpenStation API on this computer

**Edit ▸ Preferences ▸ Automation ▸ Let programs on this computer control
OpenStation** lets a Python script (or any program) send the same
commands to the open window and read the answers — build a cell from a
spreadsheet, program twenty plates in a loop, check a program every night.
It is **off** until you tick it. It listens only on this computer
(127.0.0.1, port 47815 unless you change it) and only to a program that
first sends the key OpenStation writes to `api.txt` beside its settings
(`%APPDATA%\OpenStation` on Windows) — another user, or a web page in a
browser, cannot use it. The switch and the port run `api.serve`, shown in
the Command line. **Copy a Python example** puts a ready program on
the clipboard; `scripts/openstation_client.py` is a complete client:

    python scripts/openstation_client.py "list what=paths" "plate.program part=Plate x=robot"

or, in your own Python:

    from openstation_client import OpenStation
    with OpenStation() as os_:
        os_.run("target.create name=p1 at=1500,0,800")
        print(os_.run("list what=targets")["rows"])

Each command runs in the window as if typed in the Command line (it
shows there, one undo step) and answers one JSON line: `ok`, `message`,
`rows`. Without a window, `openstation-app --serve` serves the API on an
empty station (Ctrl+C stops it).

### Hooks: commands that run when something happens

A hook runs OpenStation commands when something happens. Add one in
Edit ▸ Preferences ▸ Automation ▸ **Hooks**, or with `hook.add`:

| Event | When | Words for the commands |
|---|---|---|
| `station.opened` | a station file, a controller backup (also one read in the background) or a new station became what is open | `${path}`, `${source}` (`ostation`, `backup` or `new`) |
| `station.saved` | the station was saved to its file | `${path}` |
| `export.before` | before an export (`export.program`, `export.backup`, `export.geometry`, `export.package`, and the window's Write backup, Export modules and program into a backup) | `${command}`, `${path}` |
| `simulation.finished` | a run ended and was kept (a station's or a backup's; one that stopped on a program error too) | `${ok}` (`true`/`false`), `${cycle_s}`, `${moves}` |
| `tool.before` | before the assistant or an MCP client calls a tool | `${tool}`, `${client}`, `${args}` |

`hook.add name=check event=export.before run="program.check strict=true"
blocks=true` refuses to export a program that does not build: the export
says "export stopped by hook check: …" and writes nothing. `hook.add
name=after-run event=simulation.finished run=measure.list` lists the kept
measurements after every run. Several commands go in one `run=`, `;`
between them; the words of the event (`${path}` …) are filled into the
commands' values only, after the line has been read, so a path that holds
`;` or `open path=…` stays one value. A hook with the name of an existing
one replaces it. What a hook ran shows in the Command line as `hook
<name>: <command> - <what it said>`.

**What a hook may do.** Only you set hooks: AI applications never see the
`hook.*` commands. Hooks are kept in `hooks.json` beside your settings,
never in a station file (a station you receive brings none); a run that
keeps its settings in memory keeps its hooks in memory. A hook never runs
`open`, `recent.open`, `station.new`, `import` or `backup.restore` (they
would replace the station in the middle of an event), nor `ai.*`, `mcp.*`
or `hook.*`. A `tool.before` hook may only run commands that read, and
none that names a file; `when=target_*` (or `target.*`) limits it to some
tools. Only `export.before` and `tool.before` hooks can stop something,
and only with `blocks=true`: a failed command stops the export or the tool
call (the AI application is told "stopped by the user's hook …"). Hooks
only tighten: they never approve a change and never lift Plan mode or the
questions about files. A failed command stops the rest of its hook; other
hooks still run. A hook does not fire hooks, and nothing tried on a copy
of the station (a subagent, a change shown before it is approved,
`hook.test`) fires one. `selection.changed` and `station.changed` happen
too often for a hook (an extension can follow them). Opening the station
that `backup.restore open=true` restored, and importing a part, fire no
`station.opened`.

**Keep hooks short.** They run before the window goes on (a `simulate` of
a large backup in a hook holds the window while it runs). `hook.test
name=…` tries a hook on a copy of the station with sample words and says
what it would run and whether it would block; a command that writes a
file or changes a setting is listed there, not run.

From the Command line:

| Command | What it does |
|---|---|
| `hook.add name=<name> event=<event> run="<commands>" [when=<tools>] [blocks=true]` | Add (or replace) a hook. |
| `hook.list` | The hooks: event, what runs, blocks, on or off; where they are kept. |
| `hook.remove name=` / `hook.enable name=` / `hook.disable name=` | Remove a hook, switch it on or off. |
| `hook.test name=` | Try a hook on a copy of the station with sample words. |
| `program.check strict=true` | As `program.check`, but fails when the program does not build (for an `export.before` hook). |

### The assistant

OpenStation has its own AI assistant. Ask it, for example, "put Path_10
on the table, 50 mm above its top, then check it". It looks at the
station, makes the change the way your mode allows, and says what it did.
It works with the AI provider you choose: Anthropic (Claude), OpenAI,
Google Gemini, a model on this computer (Ollama, LM Studio), OpenRouter,
or any OpenAI-compatible server.

**Use the assistant.** The assistant reaches its AI providers over the
network only while "Use the assistant" is on (Preferences ▸ AI providers,
the first row; or the Assistant panel's **Turn the assistant on**; or
`ai.enable on=true`). It is off for a new installation; if you set up a
provider before this switch existed, it starts on. While it is off you can
still set up providers, keys, budgets and prices in Preferences, and list,
export or delete your chats and see your spending from the Command line
(`ai.chat.list`, `ai.chat.export`, `ai.chat.delete`, `ai.usage`); the
Assistant panel shows only its off state and the button to turn it on, so
a chat opens there once the assistant is on. Nothing is sent: asking,
testing a provider, compacting and going on past a budget answer "The
assistant is off (Preferences, AI, Use the assistant)." With the
assistant, the local API and MCP all off, OpenStation opens no network
connection. This works the same with a station and with a backup open.

**Network activity this session** (Preferences ▸ AI providers, at the
end) lists every connection, listener and program start OpenStation tried
since it started, newest first: allowed or refused, why (`ai-provider`,
`sign-in`, `token-helper`, `local-api`, `mcp-http`, `mcp-bridge`,
`controller`, `spawn` …), where, and when (UTC). `net.report` prints the
same list with the switches in effect.

**1. Set up a provider.** Edit ▸ Preferences ▸ **AI providers**:
1. Under *Add a provider*, pick one and click **Add**.
2. If it needs a key, paste it and click **Keep the key**.
   - The key goes into the system's credential store: Credential Manager
     on Windows, the login Keychain on macOS, the Secret Service (GNOME
     Keyring, KWallet) on Linux.
   - It is never written into the settings, stations, chats or logs.
   - Keeping or forgetting a key (**Keep the key**, **Remove**, `ai.key`,
     `ai.provider.remove`) runs in the background: the window stays usable
     while the key store works (on macOS and Linux it may wait for you to
     unlock the key ring), the provider's row says "keeping the key in the
     key store…" until it is done, and Cancel in the status bar stops it as
     long as the key store has not been asked yet. Commands typed after it
     wait for it. Without the window (`--exec`, scripts, `--serve`) these
     commands work as before.
   - Under the provider, the line says whether a key is kept. On macOS
     and Linux reading the key store starts a small program, which may
     ask you to unlock your key ring: until it answers, the line says
     "checking the key store", and OpenStation goes on meanwhile. If the
     store cannot be read, the line says so (point at it for the reason);
     it is asked again when you open Preferences again or keep a key.
3. Click **Test** (the command `ai.provider.test provider=<id>`). It
   sends one tiny request and tells you whether the provider answered.

Notes on the providers:
- The models on this computer (Ollama, LM Studio) need no key, and
  nothing leaves the computer.
- *Anthropic (Claude), Console sign-in with ant* uses Anthropic's `ant`
  program instead of a key. Sign in once with `ant auth login`.
- The dot in front of a provider marks the one new chats use.
- **macOS and Linux** reach the providers through the system's `curl`
  program. That includes the models on this computer, since every request
  goes through it. macOS has `curl` already. On Linux install it if it is
  missing (on Ubuntu: `sudo apt install curl`). Without it, a request says
  "curl was not found: install curl to reach AI providers".
  - Proxies come from the environment: `HTTPS_PROXY` (or `ALL_PROXY`) for
    the proxy, `NO_PROXY` for the hosts that skip it. A proxy that needs a
    password takes it in the address: `http://user:password@proxy:8080`.
    Addresses on this computer never use the proxy.
  - Certificates: macOS uses the system's trust store. Linux uses the
    distribution's certificate bundle; add a company root certificate
    with the distribution's own tool (on Ubuntu:
    `update-ca-certificates`).
  - OpenStation starts curl as `curl -q -K -`: your `~/.curlrc` is not
    read, and keys, addresses and messages are passed on standard input,
    never on the command line. A large request body goes through a private
    temporary file that is removed when the request ends.
  - **Stop** ends a request through curl within a tenth of a second, even
    while the provider sends nothing.
- **Keys on macOS and Linux.** macOS needs nothing installed: keys go
  into your login Keychain through the system's `security` program. On
  Linux keys go into the Secret Service through the `secret-tool`
  program, which Ubuntu does not install by default: install it with
  `sudo apt install libsecret-tools`. Without it, keeping a key says
  "secret-tool was not found: install it (on Ubuntu: sudo apt install
  libsecret-tools), or use an environment variable or a token command",
  and those two ways work without any key store.
- *Azure OpenAI (Microsoft Foundry)* and *Claude in Microsoft Foundry*
  reach a model you deployed in your own Azure resource. Pick them under
  *Add a provider* in Preferences ▸ AI providers (after the other
  presets), or add them with `ai.provider.add preset=azure-openai` or
  `preset=foundry-claude`. The presets carry the example resource name
  `my-resource`, which you replace with your own address: give it with
  `url=`, for example `ai.provider.add preset=foundry-claude
  url=https://<your-resource>.services.ai.azure.com/anthropic
  model=<deployment>`, and the name of your deployment as the model (for
  Claude, a deployment named after its model, such as `claude-opus-5-5`,
  also gets thinking and effort). Sign in with a key of the resource (kept
  in the credential store like any key). Signing in with the Azure CLI
  instead is possible for now only by writing `{"type": "azure-cli",
  "resource": "https://ai.azure.com"}` as the provider's sign-in in
  `ai.json`: after `az login`, OpenStation asks `az account
  get-access-token --resource https://ai.azure.com` for a token whenever it
  needs a fresh one. If the CLI's sign-in has run out, the chat says "Run
  `az login`, then try again."; what the CLI printed is never shown, since
  it may hold a secret. These two providers have not been tried against a
  live Azure service yet.
- **Amazon Bedrock.** Three ready-made providers reach Amazon Bedrock
  (under *Add a provider*, after the other presets, or
  `ai.provider.add preset=bedrock-claude`, `bedrock-claude-key` or
  `bedrock-converse`). *Claude on Amazon Bedrock (AWS sign-in)* and
  *Amazon Bedrock, any model (Converse)* sign every request with your AWS
  keys: from the environment (`AWS_ACCESS_KEY_ID`,
  `AWS_SECRET_ACCESS_KEY`, `AWS_SESSION_TOKEN`) or from your AWS profile
  (`AWS_PROFILE`, else `default`). *Claude on Amazon Bedrock, API key*
  uses an Amazon Bedrock API key instead (or the sign-in
  `env:AWS_BEARER_TOKEN_BEDROCK` for the key in that variable). Each comes
  with the example region `us-east-1`: put your own region in the address
  and in the sign-in. As the model, give the inference profile id (for
  example `global.anthropic.claude-opus-5-5`; most regions refuse a model
  id without its prefix) or its ARN. Converse reaches every model on
  Bedrock; for Claude the InvokeModel provider keeps Claude's own request
  and answer form. OpenStation has not yet been tried against a live
  Bedrock account.
- **Google Cloud (Vertex AI).** Two ready-made providers reach Google
  Cloud: *Claude on Google Cloud (Vertex AI)* and *Gemini on Google Cloud
  (Vertex AI)* (`preset=vertex-claude`, `preset=vertex-gemini`). Both sign
  in with Google's Application Default Credentials: run `gcloud auth
  application-default login` once on this computer, and OpenStation reads
  the file it leaves (`%APPDATA%\gcloud\application_default_credentials.json`
  on Windows, `~/.config/gcloud/application_default_credentials.json` on
  Linux and macOS, or the folder `CLOUDSDK_CONFIG` names; a file named by
  `GOOGLE_APPLICATION_CREDENTIALS` comes first). OpenStation only reads
  that file; it never changes it. If the file names a quota project,
  requests are billed to it. Put your project in the address in place of
  `my-project`, and your location in place of `global` if you use another
  (`us`, `eu`, or a region such as `europe-west1`; regional locations
  serve Claude Sonnet 4.6 and earlier only, and cost more than global). A
  service-account key file is not read: use the sign-in
  `helper:gcloud auth application-default print-access-token` instead.
  When the sign-in has run out, OpenStation says to run `gcloud auth
  application-default login` again. The Gemini provider's model id may
  not be one your project lists: type the one it does. OpenStation has
  not yet been tried against a live Google Cloud account.
- A provider set up for OAuth sign-in shows "OAuth sign-in" in the
  provider list; signing in and out from the window comes later.

**2. Open the Assistant.** Press **Ctrl+L**, or go to the **AI** ribbon
tab and click **Assistant**. It opens beside the other panels.

**3. Ask.** Type, then press **Enter** (**Shift+Enter** starts a new line).
- `@` followed by a name describes that thing to the assistant, for
  example `@Path_10` or `@Table`. The panel offers the names as you type.
  `@sel` means what is selected.
- The answer appears as it is written. **Thinking** opens the
  assistant's reasoning summary.
- Each command it runs is shown with its result. It also appears in the
  Command line.
- **Stop** ends the answer at once. Commands it had not run yet are not
  run.

**Pictures with a question.** Drop a picture file (PNG, JPEG, GIF or
WebP) anywhere on the window, or use the buttons under the input: **3D
view** attaches a picture of the 3D view as you see it, **Paste picture**
the picture on the clipboard (Windows; Ctrl+V in the input does the same
when the clipboard holds a picture and no text), **Picture…** opens a
file dialog. Each picture waits above the input as a chip with its name,
size and file size; click a chip to take that picture out. The pictures
go with your next message, after its words, and the message shows "[1
picture]" (or "[3 pictures]"). The Command line shows `ai.ask text="…"
attached=true`, never the picture. A picture is refused, with the reason
in the status bar, when it is not one of the four formats, is more than
8000 pixels on a side or more than 3.75 MB, or when ten are attached
already. A picture from the clipboard is first made smaller to at most
1 600 visual tokens (about 1120 x 1120 pixels), and smaller again when it
is still more than 3.75 MB. If the provider declines the question, its
words come back into the input and its pictures come back as chips. On
macOS and Linux there is no picture from the clipboard: drop the file
instead.

**Answers.** Answers are shown as Markdown: headings, lists, bold, `code`
and code blocks. A code block has **Copy**. A RAPID block (its fence says
`rapid`, or it starts with `MODULE`) also has **Open in Code tab**, which
puts it into the Code tab's editor as Code ▸ Open module does: in a
station it becomes the program's code, in an opened backup it goes into
the module of the same name (else the module shown) until you press
Apply. Nothing in the station changes until you apply. Each tool call is
one line with its name and the first line of its answer; click it to see
its arguments and its whole answer, and click again to fold it. In a
narrow panel a code block keeps its lines, one statement a row, and
scrolls sideways.

**Long answers of a tool.** When a tool's answer is longer than 16 000
characters (a long module read with `rapid.read`, a long list), the model
gets its first 16 000 characters, cut at the end of a line when one is
near, and a note: "... cut: 24000 more characters. Call read_more with
handle=r1 and from=16000 to read on." The model reads on with its tool
`read_more`, which gives at most 16 000 characters at a time and says
"(the end of r1: … characters in all)" at the end; each read shows as a
tool row. The whole answer is kept with the chat (at most 2 MB of such
answers a chat; the oldest is dropped first, and `read_more` then says
so). Every key OpenStation knows in this run is masked (`••••`) before the
answer is cut or kept. To keep an answer yourself: `ai.result id=<chat>
handle=r1 path=answer.txt` (`ai.chat.list` shows the chat's id). Chats
begun before this version send their answers whole.

**Skills.** A skill is a set of instructions for a kind of task: how to
put a program on a fixture, how your shop programs plates. The assistant
sees the name and the description of every skill that is switched on, and
loads a skill's instructions itself when your request fits it (a tool row
`skill` in the panel); it then follows them. A skill loaded once stays in
the chat, also when the chat is summarized. OpenStation comes with five
skills: `openstation-align-program`, `openstation-plate`,
`openstation-reach`, `openstation-write-program` and
`openstation-backup`. To use a skill yourself, type `/` in the
Assistant's input: the skills you may use are offered;
`/openstation-reach Path_10` sends that skill's instructions with your
words (`ai.skill.use name=openstation-reach args=Path_10`). A new chat
takes the skills as they are when it begins; a chat already open keeps
its own.

**Your own skills.** Preferences ▸ Skills and memory ▸ Skills: type a name (lowercase
letters, numbers and hyphens, for example `how-we-program-plates`) and
when the assistant should use it, then press **New skill**
(`ai.skill.new`). **Open folder** shows your skills folder
(`ai.skill.folder`; it is the `skills` folder beside your settings);
write the steps into the skill's `SKILL.md`. A skill is a folder holding a
`SKILL.md` that starts with a front matter block (`---`, then `name:` and
`description:` lines, then `---`) followed by the instructions in
Markdown; other files in the folder (references, examples) are listed to
the assistant, which can read them with its tool `skill_read`, but never
outside the skill's folder. A skill of yours with the name of a built-in
one takes its place (the list says so). Each skill's check box switches it
on or off (`ai.skill.enable`, `ai.skill.disable`); **Reload** reads them
again after an edit (`ai.skill.reload`). A skill that cannot be read (no
description, a front matter that cannot be read) is listed in red with
the reason; one that breaks the naming rules is loaded with a note.

**Skills of other assistants.** "Also use skills from other assistants on
this computer" (`ai.skill.reload others=true`) reads the skills in
`.agents/skills` and `.claude/skills` in your home folder too. It is off
by default: those are mostly coding skills, and they may name tools
OpenStation does not have. Skills in a station's folder are never read, so
a station you receive cannot bring instructions with it. OpenStation never
runs a skill's scripts, and ignores a skill's `allowed-tools`: what the
assistant may change still follows your mode.

**Subagents.** For a question that takes some looking (is every target of
a path reachable, what does a module do, a first draft of a routine) the
assistant can ask a helper, a *subagent*: a row `Subagent <kind>: <task>`
appears in the panel, with a spinner while it works (a long task is cut
with "…" to the panel's width; hover it for the whole). A subagent works
on a copy of your station in a context of its own: it may only read (and
run `simulate` or `reach.check` on its copy), never writes a file, never
changes your station, settings or files, and cannot ask subagents of its
own. When it is done its row shows its answer (a RAPID draft as a code
block with Copy and Open in Code tab; click the row to see its tool calls)
and the assistant goes on with it. The assistant may ask several at once
(at most three run at the same time); **Stop** ends them too. What a
subagent spends counts for the chat that asked it: the chat's budget
covers its subagents (their spending is kept under the chat's id).
OpenStation comes with three: `explore` (looks through the station and its
program and answers a question), `reach-check` (builds and simulates the
program on its copy, checks reach and configurations, lists the problems)
and `rapid-draft` (drafts RAPID from the program's modules and the
station; writes nothing). `ai.agent.list` lists them; `ai.agent.run
kind=reach-check task="Is every target of Path_10 reachable?"` asks one
yourself (in the window its row appears in the open chat and its answer is
not sent to the model; the chat waits for it: a new message is refused
until it ends, and **Stop** ends it). Subagents are not kept with a chat:
a chat closed (or the program ended) while one still worked shows its row
as not finished, "the chat was closed before it finished", when you open
it again.

**Your own subagents.** A subagent is a Markdown file in the `agents`
folder beside your settings (`<name>.md`): a front matter block (`---`,
then `name:`, `description:` (what it does: the assistant reads it to
decide when to ask it), optionally `tools:` (a comma list or a `- item`
list of OpenStation tools, written `rapid.read` or `rapid_read`; without
it, every tool a subagent may use), `model:` (`same`, or a model of the
chat's provider) and `maxTurns:` (at most 12), then `---`), followed by
its instructions. One with your name of a built-in subagent takes its
place (`ai.agent.list` says so). A definition that lists a tool which
changes the station, a setting or files, a tool OpenStation does not have,
or `agent`, is refused, and `ai.agent.list` says why. A new chat takes the
subagents as they are when it begins.

**What it may change** (Plan / Ask / Auto, above the chat):

| Mode | What happens |
|---|---|
| **Plan** | It reads and proposes. Nothing changes. |
| **Ask** (the default) | Every change waits for you on an **AI request** card in the 3D view, with Apply, Apply all in this chat and Skip (see "Changes without asking" below). Where things end up is drawn first. |
| **Auto** | Changes go straight in, one undo step each. |

In every mode, opening, saving, importing, a new station and the exports
ask first. Each of them takes one file or folder: a list of several is
refused, never joined into one name. Undo takes back any change the
assistant made.

**A declined request.** A provider can decline a request (a safety
refusal). The panel then shows a notice with the provider's category ("no
category" when it names none) and the start of what the model had
written. Nothing the declined answer asked for is run, and the answer is
not sent back to the provider later. If the model declined your request at
once, your words go back into the input box (before anything you have
typed since) so you can rephrase them, and the message is marked as left
out of summaries. If it declined in the middle of a tool loop, the work
done so far stays and your next message goes on from it. A declined turn
is still recorded in the usage log: a refusal partway through is billed.

**Context and cost.** The line under the mode shows how full the
assistant's memory of this chat is (its *context*), the tokens used and,
when the model's price is known, what the chat has cost. Point at the bar
to see what takes the space.
- **Compact** summarizes the chat now to free the context. When the
  context passes 80 % (Preferences), it summarizes by itself.
- A summary keeps your last two requests and the answers since, word for
  word, and every pinned note.
- Right-click a message for:
  - **Copy**;
  - **Pin (kept through summaries)**;
  - **Leave out of the next summary**.

An answer that only ran a command has no Copy or Pin in its menu.

**What each answer cost.** Under each answer a small grey line says what it
used and cost: the input tokens (input written to the cache counts as
input), the tokens read from the cache, the output tokens, the cost in US
dollars and the model that answered. Hover it to see how many input tokens
were written to the cache, how long the answer took and, when another model
answered after a decline (Anthropic's server-side fallback), each model's
attempt with its own cost. When a model has no price in the table, the cost
is left out of the line and the hover says so (`ai.prices`). The line is
kept with the chat and goes into the Markdown export.

**Rate limits.** Hover the provider at the top of the panel to see its rate
limits as its last answer reported them: requests and tokens left, and when
they fill again (Anthropic and OpenAI send them; Gemini does not). These
numbers are shown only: OpenStation does not use them to time its retries.
When a provider answers 429 (too many requests) and its headers show which
limit ran out, the notice and the error name it (not for Gemini, which
sends no such headers).

**How the assistant gets OpenStation's commands.** Each provider has a
**Tools** choice in Preferences ▸ AI providers (or `ai.model
provider=<id> tools=full|deferred|compact`):
- **All**: every command is sent with every request. The model sees
  everything at once; each request carries all of their descriptions.
  This is the default.
- **Found on demand**: each request carries only `overview`, `find`,
  `describe`, `view`, `preview` and `apply`, plus two helpers:
  `tool_search`, which finds commands by a few words ("put paths onto a
  frame" finds `align`), and `call_tool`, which runs a command found that
  way. This sends far fewer tokens. On Anthropic's own API (Claude models
  from 4.5 on) the model then calls the found command by its own name;
  with other providers, and when a provider's fallback models include
  another provider, it uses `call_tool`. A command found this way follows
  the same rules as any other: it is tried on a copy first, your mode
  (Plan / Ask / Auto) decides, and opening, saving and backups always
  ask.
- **Small set**: one `command` tool that runs any command by its text,
  for models with little context (local models start with it).

The choice applies to chats started after it; a chat keeps the tools it
began with. Hover the context meter to see how many tools are found on
demand.

**Budgets.** In Preferences ▸ AI providers ▸ *Budget*, first pick whose
limits you are setting: **All providers** (every provider's spending
counts) or one provider (only what that provider spent counts). For the
choice, set dollars and tokens per chat, per day and per month (0 means no
limit). Under the fields a bar shows, for each limit set, how much of it is
used. A request must stay within both the total and the limits of the
provider that answers it.
- Near a limit (80 %), the panel warns.
- At 100 %, a **Budget reached** card names the limit that was reached
  ("anthropic today: $1.02 of $1.00") and asks before anything more is
  sent: **Go on** for this chat, or **Stop**.
- Under the input box a small line shows today's spending against the
  day's limit (the provider's own when it has one) and what this chat has
  cost, for example "Today $0.42 of $5.00 · this chat $0.12". It turns
  orange at 80 % and red at 100 %. Days and months are counted in UTC.
- **Show what was spent** (or `ai.usage path=usage.csv`) gives today's
  and this month's tokens and dollars.
- Prices are a dated table, in US dollars per million tokens. See it with
  `ai.prices`. To change it, run `ai.prices path=prices.json`, edit the
  file, and keep it beside the settings.

**Fallback models.** Preferences ▸ AI providers: under each provider,
**Fallback models** lists up to three models tried in order when that
provider is overloaded, rate limited, out of credit, cannot be reached, has
no such model, or declines a request. To add one, pick **this provider**
(another of its models) or another provider you set up, type the model and
press **Add fallback**; reorder with **Move up** / **Move down** and remove
with ×. A model on another provider receives the chat's history.
- Out of credit and "cannot be reached" move only to another provider.
  Declines of the categories `reasoning_extraction` and `general_harms`
  never move on: rephrase the request instead.
- When the chain moves on, a notice in the chat names both models and why
  (the new model's prompt cache starts cold).
- After an overload, a rate limit or a network failure, the rest of that
  request stays on the model that answered, and your next message tries
  your provider first again.
- After a decline, the chat stays on the model that answered: the header
  says "Answering with … after a decline"; **Back to `<provider>`** returns
  to your own provider from the next message on.
- A fallback whose provider has reached its budget is left out, and the
  chat says so. The line under an answer says "fallback from `<model>`:
  could not answer" or ": declined".
- Other errors (a wrong key, a bad request, a failed sign-in) are shown as
  they are.

**Models and effort.** Under the provider in the Assistant panel's header,
**Model** lists the models your provider reported. Open it and press
**Read the list of models** to ask the provider (the assistant must be on;
nothing is read unless you ask). The list is kept with the date it was
read; Preferences ▸ AI providers ▸ the provider's **Models** section shows
it, with **Read again** and a model picker (the AI ribbon tab's **Models**
goes there too). Picking a model is `ai.model provider=<id>
model=<model>`; an open chat uses it from its next request. **Effort**
sets how hard the model thinks (`ai.model
effort=low|medium|high|xhigh|max|default`); it offers the levels the
provider reported for the model, or every level when it said none.
Changing the effort restarts the provider's prompt cache, so the next
request pays for the whole conversation again. From the Command line:
`ai.models` lists the models of the default provider (`provider=`
another), with their context window, output limit, effort levels and
whether they read pictures; `ai.models refresh=true` reads the list again.
Claude on Amazon Bedrock or Google Cloud and Bedrock's Converse have no
list here: type the model's id.

**A cheaper model for summaries.** Preferences ▸ AI providers ▸
**Summaries by**: type `anthropic:claude-haiku-5-5` (a provider and its
model) or just a model of the chat's provider, and press **Keep**
(`ai.budget summary=anthropic:claude-haiku-5-5`). When a chat is
summarized (Compact, or by itself when the context fills), the summary
goes to that model and is billed at its price. Leave the field empty
(`ai.budget summary=none`) to summarize with the chat's own model. A model
typed without a provider is one of the chat's own provider, even while the
chat runs on a fallback model. When the summary model's provider is
removed or over its budget, or it refuses the summary request (a model
name it does not know, for one), the chat's own model summarizes and the
chat says so. If the part before `:` is not a provider you set up, the
answer says that the whole is taken for a model name: check it for a
misspelt provider.

**The context window.** A chat's window is the provider's own setting
(`ai.provider.add … context=`), else what the provider reported for the
model, else the price table's, else 128 000 tokens. `ai.context` shows it.

**When a provider cannot be reached.** OpenStation says why: the
provider's name does not resolve (no network, or a proxy in the way), the
connection failed (nothing answers at that address), the provider did not
answer in time, the connection was reset, or the secure connection failed
(often a wrong clock on this computer, or a company proxy whose root
certificate is missing). The message names the provider's host only, for
example "cannot reach api.example.com: the name does not resolve; check
the network connection or the proxy; providers on this computer still
work". A name that does not resolve is tried once more, the others up to
four times; then, if the provider has fallback models at another provider
(one on this computer counts), the next one is asked. Each attempt waits
up to 5 minutes for an answer (10 minutes for a provider on this
computer), so with the four retries a provider that never answers is given
up only after about five times that wait (about 25 minutes, or 50 on this
computer); a provider that is slow to answer (a large model on this
computer, a busy gateway) gets another wait per attempt with
`ai.provider.add preset=… timeout=900` (seconds, 1 to 3600; 0 or none is
the default), kept as the provider's `timeout_s` in `ai.json`. The same
messages come on every system.

**Asking a provider on this computer instead.** When a request could not
reach its provider (the network is off, the name of the provider's server
does not resolve, the server does not answer in time or refuses the
connection), the status bar and the panel say so with the server's name
and what to do, for example "Cannot reach api.anthropic.com: the name does
not resolve. Check the network connection or the proxy; providers on this
computer still work." If the provider has fallback models on another
provider, they are tried first, by themselves. When a provider on this
computer is set up and the request did not try it, the panel offers it:
**Ask ollama instead** sends the same request to it, to the model the
button names, in the same chat, and the rest of the request stays there;
your next message goes to the chat's own provider again.
`ai.provider.test` says the same words.

**A provider address that redirects.** OpenStation never follows a
redirect on a provider's address: following it would send your key to
wherever the redirect points. If the address answers with a redirect (HTTP
301, 302, 303, 307 or 308), the assistant stops and says which host the
redirect points to, for example "the provider's address redirects to
api.example.com; nothing was sent there; correct the provider's address in
Preferences (HTTP 302)". Nothing is sent to that host, and the fallback
models are not asked, because the address is wrong for every model. Check
the address in Preferences ▸ AI providers (often `http://` where the
provider wants `https://`, or an old path) and correct it. Downloads that
carry no secret (the uv download of the managed Python) do follow
redirects, up to 5, and every host they reach is listed in the network
activity.

**Changes without asking.** In Ask mode every change of the assistant
waits on a card. The card has three buttons: **Apply**, **Apply all in
this chat** (this change, every change of the assistant still waiting, and
the rest of this chat's changes apply without a card; a new chat, or this
chat opened again, asks again) and **Skip**. Above them, **Always allow
align** (the command's name) keeps a rule: from then on that kind of
change runs without a card in Ask mode, in every chat. Only changes that
OpenStation tries on a copy first (moves, new targets, paths, …) can be
allowed; opening, saving, importing and exporting always ask, and
commands that run the robot or the program, or change a setting, the view
or the selection, follow the mode as before. Preferences ▸ AI providers
lists the rules under **Allowed without asking**; **Remove** takes one
away. From the Command line: `ai.allow name=align` (the tool name
`target_spin` works too), `ai.allow name=align remove=true`, `ai.allow`
(the list), `ai.allow all=true` / `all=false` (Apply all in the open
chat).

**What was sent.** Every request to a provider writes one line in the
chat's sent-data log before it goes: when, the provider, the model, the
server's name (never the rest of the address), the size in bytes, how
many messages and tools it carries, and what it adds since the model's
last answer (your words, the tools' answers; each text cut at 2 000
characters, pictures by their size only). Keys and headers never go into
it. Right-click a message, **What was sent in this chat**, or type
`ai.sent` (the open chat) or `ai.sent id=<chat>`; `ai.sent path=sent.csv`
writes it as CSV, a `.jsonl` path as the lines kept. The log is kept
beside the chat (`ai-chats`, one `.sent.jsonl` file per chat, at most
5 MB, the oldest lines dropped first) and is deleted with the chat.
Preferences ▸ AI providers, **Sent data**: **This chat** shows the open
chat's log, **Kept chats** lists the kept chats that sent something, and
a click on one shows what it sent.

**How full the context is.** `ai.context` (the open chat; `id=` another
kept chat) lists each part with its tokens: the instructions, the tools
loaded, the tools found on demand (counted when found), the station (its
overview and the things described with `@`), the messages, the pictures
tools took, and what you attached (pictures and `@module:` texts); then
the model's window, when the chat is compacted, and how many input tokens
the provider counted at its last answer. Hovering the meter in the
panel's header shows the same parts.

**A module with the question.** Type `@module:MainModule` (or type `@mod`
and pick one: the modules of the open backup, or the station's program)
and its RAPID goes with your question. A module longer than 16 000
characters goes cut, and the model reads on with `read_more`, as for a
long answer of a tool. A module that does not exist is said in the
message ("not found: the backup has no module …") and the question still
goes.

**Instructions for this chat.** Click **Instructions** in the panel's
header, type what the assistant should keep to in this chat (for example
"answer in millimetres"), and press **Keep**. A line under the header
shows them. They go to the model with the chat's first message. If you
change them later, the next message carries a note with the new ones.
The assistant's own instructions (its system prompt) never change, so the
provider's prompt cache stays valid. Empty the field and press **Keep**
to take them away. They are kept with the chat, kept word for word when
the chat is summarized, and written at the top of the Markdown export.
Each chat has its own: a new chat starts without any.

**Chats** lists your earlier chats. Open one to go on with it.
**AI ▸ Export chat…** saves the open one as Markdown or JSON.

**From the Command line.** Everything above is a command:

| Command | What it does |
|---|---|
| `ai.provider.add preset=ollama` | Sets up a provider. `ai.provider.list` lists them and the presets. `fallbacks=<list>` takes the same list as `ai.fallback models=`. `timeout=<seconds>` how long its answer may keep a turn waiting (1 to 3600; 0: the default). |
| `ai.fallback use=<provider> [model=<model>]` | In the window: send the open chat's waiting request again, now, to this provider and model (default: the provider's own model; the panel's **Ask … instead** names the model it offers). |
| `ai.result id=<chat> handle=r1 path=<file>` | Write a long tool answer the assistant cut (and kept whole) to a file. |
| `ai.allow [name=<command>] [remove=true] [all=true\|false]` | The changes the assistant makes without asking in Ask mode: add or remove a rule, list them; `all=` is Apply all in the open chat. |
| `ai.sent [id=<chat>] [path=<file.csv\|.jsonl>]` | What a chat sent to providers, one row per request; `path=` writes it. |
| `ai.context [id=<chat>]` | How full a chat's context is, part by part. |
| `ai.skill.list` | The assistant's skills: built in, yours and other assistants', each on or off, with what could not be read. |
| `ai.skill.show name=<skill>` | One skill whole: its front matter, where it comes from, its instructions. |
| `ai.skill.new name=<name> description=<when to use it>` | Write a new skill of yours to fill in. |
| `ai.skill.enable name=<skill>` / `ai.skill.disable name=<skill>` | Switch a skill on or off for new chats. |
| `ai.skill.reload [others=true\|false]` | Read the skills again; `others=` also reads (or stops reading) other assistants' skills. |
| `ai.skill.use name=<skill> [args=<text>]` | In the window: use a skill in the open chat now, as `/name` does. |
| `ai.skill.folder` | Show your skills folder (in the window); otherwise say where it is. |
| `ai.agent.list` | The assistant's subagents: built in and yours, each with its tools, with what could not be read. |
| `ai.agent.run kind=<subagent> task=<text> [provider=<id>]` | Ask a subagent: it works on a copy of the station and changes nothing. In the window its row joins the open chat, which waits for it; otherwise it runs at once and prints its answer. |
| `ai.models [provider=<id>] [refresh=true]` | The models a provider reported, with their context window, output limit, effort levels and pictures; `refresh=true` reads the list again (the assistant must be on). |
| `ai.fallback [provider=<id>] [models=<list>] [reset=true]` | A provider's fallback models (default: the default provider). `models=` sets up to three, in order, comma separated, each `model` (the same provider) or `provider:model` (another provider set up; a model name containing `:`, such as `qwen3:8b`, stays whole unless the part before the `:` is a provider's id); `models=` with nothing clears; without `models=` the list is shown. `reset=true` takes the open chat in the Assistant panel back to its own provider after a decline moved it (the window only; it goes alone). |
| `ai.key provider=anthropic key=…` | Keeps a key. It shows as `key=••••`. |
| `ai.mode mode=plan` | Chooses what the assistant may change. |
| `ai.ask text="…" [images="a.png;b.jpg"] [attached=true] [provider=<id>]` | Ask the assistant. `images=` sends picture files with it (several separated by `;`). In the window, `attached=true` also sends the pictures attached in the Assistant panel. Without a window `attached=true` is refused: name the files with `images=`. |
| `ai.model provider=<id> tools=full\|deferred\|compact` | How the provider's new chats get OpenStation's commands: all of them, found on demand, or the small set (see "How the assistant gets OpenStation's commands"). Kept in `ai.json`. `model=` picks the provider's model and `effort=low\|medium\|high\|xhigh\|max\|default` its effort (`default`: the provider's own); an open chat follows from its next request (see "Models and effort"). |
| `ai.compact focus="the offsets"` | Summarizes the chat now. |
| `ai.pin text="…"` | Pins a note to the chat. |
| `ai.instructions [text="…"]` | The open chat's own instructions (the window only). `text=` sets them, `text=""` takes them away, and with no `text=` they are shown. They go with the next message. |
| `ai.chat.new [provider=<id>]` | Starts a new chat in the Assistant panel (the window only). `ai.new` is the older name and does the same. |
| `ai.provider.test [provider=<id>]` | Sends one tiny request to check a provider (default: the default one). `ai.test` is the older name and does the same. Refused while the assistant is off. |
| `ai.stop` | Stops the assistant. |
| `ai.budget [provider=<id>] [clear=true] [chat_usd=…] [day_usd=…] [month_usd=…] [chat_tokens=…] [day_tokens=…] [month_tokens=…] [compact_at=…]` | Spending limits per chat, day and month, in US dollars and tokens (0 removes one). Without `provider=` they are the limits for all providers together; with it, that provider's own limits, which count only its spending. `clear=true` removes every limit of that scope first. Warns at 80 %, asks before going on at 100 %. `compact_at` (a percentage or 0 to 1) is when a chat is summarized; it is the same for every provider. `summary=<provider:model>` (or a model of the chat's provider) sends a chat's summaries to that model; `summary=none` clears it (see "A cheaper model for summaries"). |
| `ai.usage [days=<n>] [provider=<id>] [path=<file.csv>]` | Tokens and money spent today and this month; one row per day for the last `days` days (7 when not given, at most 400; days with no spending are left out); each provider's rate limits as its last answer reported them, with the time they were reported; the budget state of the total and, below it, of each provider with limits of its own. `provider=` narrows the totals, the days and the limits to one provider. `path=` writes every turn as CSV. |
| `ai.enable on=` | Turns "Use the assistant" on or off; described under "The network and the local API" in the Command line's tables. |

**Keys stay hidden.** A key you type never shows again: the Command line,
its history, script output (`--script`, `--exec`) and the `--serve` log
show it as `••••`. OpenStation also remembers, for the time it runs, every
key and token it uses (keys you keep or set, keys from environment
variables, token commands, cloud and sign-in tokens, the local API's key),
and replaces each with `••••` wherever it would appear: in the assistant's
answers and its errors, in saved and exported chats, in the spending
ledger and in everything the program prints. This works with a station and
with a backup open alike.

Without a window, `ai.ask` runs the whole exchange and prints it. There,
Ask works as Plan, because nobody is there to approve.

### AI applications: Claude Code, Claude Desktop, VS Code, Codex, Cursor (MCP)

AI applications that speak MCP (the Model Context Protocol) can work in
the station you have open. Ask them, for example, "put Path_10 on the
table, 50 mm above it, and show me the RAPID". They read the station,
ask you when something is unclear, and show each change before it is
made.

**1. Switch it on.** Edit ▸ Preferences ▸ **AI applications** ▸
*Let AI applications on this computer work in OpenStation*.
- It is **off** until you tick it.
- It uses the local API's port and key. Only programs of your user on
  this computer can connect.
- The status bar shows **MCP on**, then the name of the last application
  that called.

**2. Choose what they may do** (*Their changes*):

| Mode | What happens |
|---|---|
| **Plan** | They read and propose. Nothing changes. |
| **Ask** (the default) | Every change waits for you on an **AI request** card in the 3D view, with Apply and Skip. |
| **Auto** | Changes go straight in, one undo step each. |

The card says what changes (for example "4 targets move by (150.0,
100.0, 40.0) mm"). Where things end up is drawn in the 3D view. A box on
the card lets one application's changes through without asking until
OpenStation closes. In every mode, opening, saving, importing, a new
station and the exports ask first, and each takes one file or folder (a
list of several is refused, never joined into one name).

**3. Add OpenStation to the application.** In Preferences, click it under
*Add OpenStation to*:

| Application | What to do |
|---|---|
| Claude Code | Run the command shown in a terminal: `claude mcp add --transport stdio --scope user openstation -- "…\openstation-app.exe" --mcp` |
| Claude Desktop | **Write its settings** (click twice to confirm), or copy the entry into `claude_desktop_config.json` |
| OpenAI Codex | **Write its settings**, or copy into `~/.codex/config.toml` |
| Cursor | Copy the entry into Cursor's MCP settings yourself |

**Microsoft Copilot** has its own row. Microsoft 365 Copilot and Copilot Studio are not in it: they connect only to MCP servers on the internet, and OpenStation's stays on this computer.

| Microsoft Copilot | What to do |
|---|---|
| GitHub Copilot (VS Code, CLI) | **Write its settings**, or copy into `~/.copilot/mcp-config.json` |
| Visual Studio (GitHub Copilot) | Visual Studio 2026, or 2022 version 17.14 or later. **Write its settings**, or copy into `%USERPROFILE%\.mcp.json` |
| Windows agents (on-device registry) | Windows' own registry of MCP servers, used by GitHub Copilot in Visual Studio and VS Code and by Windows' own connectors. It needs Windows build 26220.7262 or later, in preview. **Write its settings** writes OpenStation's manifest and runs `odr.exe mcp add`. OpenStation is not an MSIX package, so Windows runs it only with Settings > System > Advanced > AI components > *Reduce protections for agent connectors* on. |

Restart the application afterwards. The command line does the same:
`mcp.setup client=claude-desktop` shows the entry, and
`mcp.setup client=claude-desktop write=true` writes it.

**What the applications get**
- **Every OpenStation command as a tool**: `overview`, `find`,
  `describe`, `align`, `move`, `target_create`, `path_add`, `simulate`,
  `reach_check`, `rapid_read` and the rest.
- **`view`**: a picture of the 3D view, so they can check their work.
- **A guide** to units, frames and moving programs.
- **Workflows**: put a program on a fixture, program a plate, check
  reach, write a program.

**Faces of parts as frames.** `Table.top` is a frame at the centre of the
table's top face, with Z pointing up out of the face. The others are
`Table.bottom`, `Table.+x`, `Table.-x`, `Table.+y`, `Table.-y`,
`Table.center` and `Table.largest`. They work in `align to=`,
`place frame=` and `move frame=`. Example:
`align paths=Path_10 to=Table.top from=wobj_plate offset=50`.

**Questions.** When an application names something that does not exist
("tabel"), or leaves out a value a command needs, you are asked: in the
application if it can ask, otherwise in a card in OpenStation.

**Trying a change yourself.** At the Command line,
`preview command="move paths=Path_10 d=0,0,50"` says what would change,
without changing anything. `apply id=p1` then makes it, if the station
is still as it was.

**Without the window.** When no OpenStation window has MCP on,
`openstation-app --mcp` works in a headless OpenStation, on an empty
station or the file `--open` names. There, a change in Ask mode is asked
through the application, or comes back as a preview to `apply`.
`--headless` never uses the window.

`view` works without the window too. When OpenStation runs headless
(`openstation-app --mcp --headless`, `openstation-app --serve`, or a
script that asks the assistant), the picture is drawn offscreen by the
same renderer the window uses, at the same size: the 3D scene as the
window shows it, without the window's labels, handles or axis triad. It
takes the saved theme and line settings. The station's own camera stays
where it is: `view=top` or `fit=Table` turn and frame a copy of it. A
headless station's camera is the one the station has (a new station's
looks at the robot's base from 3 m); use `fit=` to frame what you want
to see. A side that is not one (`view=diagonal`) is refused with the
sides there are (`current`, `iso`, `top`, `bottom`, `front`, `back`,
`left`, `right`). A computer with no graphics adapter answers "No
graphics adapter for an offscreen picture on this computer; overview and
describe still work."

### Python extensions: the Developer section

Edit ▸ Preferences ▸ **Developer**. **Python extensions** switches the
Developer section on or off (`dev.enable`); it is off for a new
installation. Extensions are Python programs that add commands, buttons
and panels; Python can reach your files and the network like any program
you run, so install only extensions you trust. Extensions themselves do
not run yet: this section sets up the Python they will start with.

- **Python for extensions** shows which Python extensions start with and
  where it comes from (named by the `OPENSTATION_PYTHON` variable, chosen
  here, or managed by OpenStation), the versions of uv and ruff, and the
  versions this build pins.
- **Install Python…** opens a card that says what is downloaded and where
  it goes: OpenStation downloads uv 0.14.0 from GitHub (about 16 MB on
  Windows) and checks it against the SHA-256 it pins, then uv installs
  Python 3.14 and ruff 0.17.8 into OpenStation's own folder
  (`%LOCALAPPDATA%\OpenStation\python` on Windows). Nothing is downloaded
  before you press **Install**, and nothing is put on PATH or in the
  registry. Install runs in the background (the status bar shows its
  steps and a **Cancel** button). Behind a company proxy, uv needs
  `HTTPS_PROXY` set. After that, extensions start offline: the network is
  used again only by **Update…** or when you approve an extension's
  libraries. The same card is offered once when you switch the section on
  and no Python is found. This install has not yet been run for real.
- **Use another Python** takes the path of a `python.exe` (`python3`
  elsewhere) instead of the managed one; **Use OpenStation's own** goes
  back.
- **Extension runs** (Plan, Ask, Auto) is what a run of an extension you
  start may change without asking (`ext.mode`); it applies once
  extensions run.

From the Command line, `ext.python` lists the Python for extensions and
the pins without downloading; `ext.python action=install yes=true`
downloads (only with the Developer section on). The commands are in the
Command line's tables under "Developer".

#### Source mode (engine commands; the Preferences panel comes later)

Source mode lets you, or the built-in assistant, change OpenStation's own
code on a branch of your own. It needs Git (from git-scm.com) and the
Developer section switched on.

- `dev.source.init root=<folder>` sets it up for the folder of
  OpenStation's sources (the one with `Cargo.toml` and
  `crates/openstation-app`). Without `root=` OpenStation looks around its
  own program for that folder. A git checkout is used as it is; a folder
  without git history (an unzipped transfer archive) is copied into a
  private repository in OpenStation's own folder (on Windows
  `%LOCALAPPDATA%\OpenStation\source\repo`) and committed there on the
  branch `official`. Your folder is not changed.
- `dev.source.status` and `dev.source.list` show the sources, the
  official build, the branches and each branch's uncommitted changes.
- `dev.source.branch name=plate-labels` makes the branch
  `my/plate-labels` in its own folder (`...\OpenStation\source\work\my-plate-labels`),
  from the official sources or from `from=<branch or commit>`. Names take
  lower-case letters, digits and `-`.
- `dev.source.read path= lines=10-40`, `dev.source.search text=
  glob=*.rs`, `dev.source.write path= text=` (the whole file) and
  `dev.source.edit path= old= new= all=` (an exact replacement: `old=`
  must be found once unless `all=true`) work inside the branch's folder
  only. A path is given from that folder
  (`crates/openstation-app/src/i18n.rs`, `/` or `\`); a path that leads
  outside it (`..`, another folder, a link that points out) or into git's
  own `.git` is refused with the path and the reason.
- `dev.source.diff` shows the branch's change since it started
  (`stat=true`: only the files and line counts).
- `dev.source.commit message=` commits every change of the branch. Git
  must know your name and e-mail (`git config --global user.name` and
  `user.email`); OpenStation never makes them up. During a merge, it
  commits once no conflict marker is left (in the files git holds as
  conflicted, and no `<<<<<<<` or `>>>>>>>` line in any other changed
  file); `dev.source.abort-merge` backs the merge out.
- `dev.source.delete name=` removes branches with their folders, build
  folders and builds; a branch with uncommitted changes needs
  `force=true` (they are lost).
- `dev.source.exec program= args=` runs another program in the branch's
  folder; its arguments are passed one by one, never through a shell,
  batch files are refused, and it is stopped after 120 s. For now
  OpenStation waits for it (the window does not answer meanwhile); a
  program it starts in the background is not stopped, and what that one
  writes after the first program ended is not shown.
- Commands take `branch=` when you have more than one branch.
- If source mode's state file is damaged, every command says so;
  `dev.source.init root=` sets source mode up again and keeps the damaged
  file beside it as `source.json.damaged`.

The built-in assistant is offered these commands only once source mode is
set up (a chat begun after that lists them; any chat reaches them through
its command tool). It may read at any time; writing, editing, making a
branch, committing and aborting a merge follow your mode (Plan proposes,
Ask shows the change on a card, Auto applies it); setting up, deleting
and running other programs always ask. AI applications connected over
MCP never see these commands, and programs using the local API
(Preferences ▸ Automation) cannot run them. Nothing in source mode uses
the network. Building, testing and restarting into a branch's build come
later.

## Building and programming a station from scratch

Everything below works the same in a new station, in the demo station and
in a station you saved. Most of it also works with a controller backup
open (see the end of this section).

### A new station

**File ▸ New station…** (Ctrl+N) asks for:
- a **Name**;
- the **Robot** (see below);
- the **RobotWare** release the program is checked against (6.10.01 unless
  you change it); it can be changed later on the Controller tab;
- where the **robot base** stands;
- whether to **add a table** in front of the robot.

**Robot.** Pick the robot of your cell. OpenStation carries six ABB
robots: the IRB 1200-7/0.7 and IRB 1200-5/0.9, and the IRB 4600-60/2.05,
IRB 4600-45/2.05, IRB 4600-40/2.55 and IRB 4600-20/2.50, each listed with
its payload and reach. Their link lengths, axis ranges, axis speeds and
accelerations come from ABB's product specifications (IRB 1200:
3HAC046982-001 revision V; IRB 4600: 3HAC032885-001 revision AK). The
robot's shape on screen is an approximation drawn from the dimensions in
those specifications, not ABB's CAD model: use it to see the robot, not to
judge clearances to the millimetre. The robot's Properties card says so
too. "Add a table in front of the robot" places a table the chosen robot
reaches with the default tool: 1.6 m in front for an IRB 4600, 400 mm in
front and 250 mm high for an IRB 1200.

The Command line does the same: `robot.models` lists the robots with their
sources (and marks the one in use `current`), and `station.new name=Cell
robot=irb1200-7-0.7 table=true` makes a station with one.

**Create** replaces what is open. The new station has the robot, the table
and one empty path, Path_10. The undo history starts empty, and the
station's name shows in the title bar. Save it with Ctrl+S like any
station; it reopens with its name and all of its paths.

### Making and placing parts: the Geometry tab

Properties ▸ **Geometry**:
- **Create** a **Box**, **Cylinder**, **Cone** or **Sphere** with its
  sizes, as a part, fixture or obstacle.
  - It goes **At (X, Y, Z)**, or, with **On top of the selected part,
    centred** ticked, centred on top of what is selected.
  - Its edges and round rims are exact, like a STEP part's: the
    Circle-centre snap and paths from edges use the true circle, not its
    facets.
  - **Create work object** makes a frame at the position given, to program
    targets in.
- **Move by**: X, Y and Z in mm, along the world axes or the part's own.
  **Move back** undoes the same amounts.
- **Rotate by**: an angle about X, Y or Z, through the part's centre or its
  origin, about world or its own axes.
- **Align with another part**: for each axis, keep it, put the low sides,
  centres or high sides together, or put it beside the other part on
  either side (for Z, **on top of it** or **under it**).
  - The presets **On top, centred**, **Centre on it** and **Beside it**
    fill all three axes.
  - The part offered first is the one the selection stands on.
  - Round parts line up by their true round, so a cylinder's axis lands
    exactly on the centre.
- **Place point to point**: press **Pick the points…**, click a point on
  the selected part, then where that point should go. Points follow the
  snap mode: corner, edge middle, face centre or hole centre.
  - With **Turn it so the two faces meet** ticked, the clicked face turns
    to lie flat against the other clicked face first: put a bracket
    against a plate, a part onto a fixture.

Every action is one undo step, and the gizmo (W/E/R) still works for
dragging by hand.

### Aligning a part or a path to a frame

Ribbon ▸ Geometry ▸ **Align** (**Ctrl+Shift+G**), or right-click a part, a
path in the Paths & targets tree, or a backup routine ▸ **Align to a
frame…**. The window asks three things:

- **Moves**: the part (or work object), the station path, or the backup
  routine that moves. It starts with what is selected.
- **Its frame**: the frame on it that is carried — a part's **origin** or
  the **centre of its box**; a path's **first target**, **its work
  object** or any of its targets. **Pick in 3D** takes a point instead: a
  corner, the middle of an edge, a face centre or a hole centre, as the
  snap bar at the top of the view says. A picked point gets the axes you
  choose: **its own** (the part's, or the path's work object's), **the
  surface's** (Z into the face, as a target placed there) or **the
  world's**.
- **Onto**: the frame it goes to — the world, any work object, part or
  target (type in **Find…** to shorten the list), a backup's target or
  work object, or a point picked in 3D (the surface's axes or the
  world's). **Pick in 3D** also takes a **target or work object** under
  the pointer, the station's or a backup's: a ring and its name show
  before the click, and the click takes its own frame (position and
  axes), not the surface behind it.

Then choose **Position**, **Orientation** or both. **Flip Z** turns it half a
turn about the frame's X first, so its Z points against the frame's Z — a
part set onto a target (whose Z points into the surface) stands on it.
**Turn about Z** (0°, 90°, 180°, −90° or any angle) and **Offset along Z**
work in the destination frame. The window says how far it moves and turns;
the 3D view shows the two frames (**From**, **Onto**) and where it lands —
the part's box, or the path's line — before anything moves. **Apply** is
one undo step.

Example: to put a corner of a plate onto a target in the target's
orientation, choose the plate, **Pick in 3D** with Vertex snapping and
click the corner, choose the target under Onto, tick Flip Z, Apply.

A path moves as one body: each of its targets moves with it and stays in
its work object. Targets another path uses as well move with it; the
status line says how many. A backup routine's targets are written back
into their modules the same way (Paths tab ▸ move or turn, one undo step).

### Where a click will snap

Whenever a click picks a point in the 3D view — the **Place** tool (T),
**Measure**, **Place point to point**, **Pick in 3D** for Align — the view
shows where the click will snap before you click:

- the **face** the snap works on, outlined;
- what it takes: the **corner** (Vertex, boxed), the **edge** (Edge
  midpoint, thick), or the **hole rim** (Circle centre, drawn round);
- the **snapped point** with a crosshair and the **frame** a target placed
  there gets (X red, Y green, Z blue — Z points into the surface);
- a label with the mode, the part and the point's coordinates.

Vertex and Edge midpoint take a corner or an edge of the outlined face. A
flat face is one face however the part's file cut it into triangles: the
lines and points inside it are never snapped to.

A bar at the top of the view says what you are picking and shows the snap
mode; click **Vertex**, **Edge midpoint**, **Face origin**, **Circle
centre** or **Free point** there to change it. Where nothing can be taken —
Circle centre on a part without exact hole rims (only STEP and SAT parts
have them) — a crossed ring says so.

Choosing a snap mode in the snap bar, the ribbon or the Geometry tab runs
`snap.mode`, so it also appears in the Command line.

### Measuring (D)

**D** (or Geometry ▸ **Measure**, or right-click in the 3D view ▸
**Measure**) opens the Measure window. Pick what to measure at its top —
or press its letter while the window is open:

| Kind | Key | Click | Reads |
|---|---|---|---|
| **Distance** | D | two points or frames | the length; ΔX, ΔY, ΔZ; the length in the XY, YZ and ZX planes; the rise from XY |
| **Chain** | L | as many points as you like (Enter or Keep ends it) | the length along them; with **Closed**, the perimeter and the area inside |
| **Angle** | A | a point, the corner, a point | the angle and the other side (180° minus it) |
| **Circle** | C | one click on an exact hole's rim (STEP/SAT parts), or three points | Ø, radius, circumference, the centre's X/Y/Z |
| **Point** | P | a point or a frame | its X, Y, Z |
| **Frame to frame** | T | two frames (targets, work objects, parts, the robot base, the TCP) | where the second is from the first: X, Y, Z and the turn about X, Y, Z (Z-Y-X order) and in all |
| **Clearance** | N | a point or frame (the TCP, a target), then a part | the shortest gap to the part's surface, the nearest point drawn |

Points snap as Geometry ▸ Snap says (the snap preview shows where);
a target, work object, part, the robot base or the TCP clicked near its
frame is taken whole, so frame-to-frame measures orientation too. A point
picked on a part stays on it: when the part moves, the measurement
follows. **Measure from here** in the right-click menu starts a distance
at the point clicked.

The window shows the value large, with **Copy** (Ctrl+C) and **Keep**
(Enter), and every part of it in the axis colours. In 3D the measurement
is drawn as it is built — the next point follows the pointer — with its
X, Y, Z legs labelled, and the reference frame's axes drawn with its name.

- **In** — the frame everything is read in. It starts as the station's
  **work frame** (the one new targets are taught in: Paths & targets ▸
  In frame, or **Make work frame** here; command `frame.work`), so
  measuring and teaching agree. Choose World, Robot base, Robot TCP, a
  work object, target or part instead, or **Pick** one in 3D. R / Shift+R
  go through the work frame, World, the robot base, the TCP and the work
  objects; W goes back to the work frame.
- **Along** — **Straight**, or only along the frame's **X**, **Y** or **Z**
  (keys X, Y, Z; the same key again goes back to straight).
- **Units** — mm, cm, m, in, ft, µm; degrees or radians (U / Shift+U, V).
  Kept between sessions; the decimals are in Edit ▸ Preferences ▸
  Measuring. Typed numbers elsewhere stay millimetres and degrees.
- **Kept** — every kept measurement (M1, M2 …) stays in the 3D view and
  is read again whenever what it measures moves. Show or hide each,
  **Copy**, **Scale…**, remove; **Show all**, **Hide all**, **Export
  CSV…** (in the units shown), **Remove all**. Kept measurements, the
  work frame and the frame chosen here are saved with the station.
- **Scale by measuring** — scale the selected parts, work objects,
  targets or paths **to a length** (so this measurement, or a kept one,
  reads what you type) or **by a factor**, along the frame's axes, about
  a **fixed point** (the frame's origin, the selection's centre, or the
  measurement's first point). A part's shape is scaled; work objects and
  targets move. A part turned against the frame can only be scaled the
  same along all three axes (measure in a frame lined up with it). Exact
  holes stay exact while they stay round. One undo step; a backup's
  targets in one edit. Command `scale`.

Backspace takes the last point back; Esc clears the measurement, a
second Esc closes the window. Everything here is also a command
(`measure`, `measure.list`, `measure.delete`, `measure.show`,
`measure.frame`, `measure.units`, `measure.export`, `frame.work`,
`scale`), for example:

    measure a=target:Target_10 b=tcp frame=wobj_plate units=in keep=true
    measure circle=Flange:0    # the first exact hole of a part named Flange
    measure kind=clearance a=tcp part=Table
    scale objects=Plate to=300 measure=M1 about=centre

(`#` starts a comment in a command, so a colour is typed `ff8800` or
`"#ff8800"`.)

### How lines look: View ▸ Lines

Paths, targets, frames, the trace, measurements and every other line in
the 3D view are drawn as wide, smooth lines with a thin outline, so they
stand out on parts and on either background. The **selected** path,
target or frame is drawn **bold** in the Selected colour, over the rest;
what is under the pointer is drawn a little bolder too.

- **View ▸ Lines**: **Thin**, **Normal**, **Bold**, **Heavy** (every line
  0.7×, 1×, 1.5×, 2.2×); the **colour set** — Auto (Print on the light
  theme), Standard, Vivid, Colour-blind safe, Print (light); **Outline**;
  **Behind solids** (paths, targets and frames behind parts dimmed, or
  hidden); **More…** opens Preferences.
- **Edit ▸ Preferences ▸ 3D view ▸ 3D lines**: the same, plus each pen's **width**
  (Grid, World axes, Frames, Targets, Paths, Selected, Under the pointer,
  Previews, Tool trace, Measurements, Reach and boxes, Check marks, Tool
  and running move, Part edges) and what shows of it **behind solids**
  (hidden, dimmed, shown), and the **colour** of MoveJ, MoveL, MoveC, the
  trace, the X/Y/Z axes, the grid and the rest, each with **Default**;
  **All lines as they were** resets everything. Kept between sessions.
- Command `view.lines`, for example `view.lines weight=bold scheme=vivid`,
  `view.lines pen=path,target width=4 hidden=dim`, `view.lines role=movel
  color=ff8800`, `view.lines reset=all`.

### Selecting several things

In every tree (Paths & targets, Station, an opened backup's tree) the rows
select like a file list:

- **Click** a row: just that one.
- **Shift+click** another row of the same kind: everything between the two
  (moves with moves, targets with targets, paths with paths); the first
  click stays the anchor, so Shift+click again changes the range.
- **Ctrl+click**: adds a row, or takes it out if it was selected.
- **Ctrl+Shift+click**: adds a range to what is selected.

In the 3D view: **Ctrl+click** adds or removes, **Ctrl+drag** draws a box
(left to right: what is inside; right to left: what it touches),
**Shift** adds, **Alt** removes. **Esc** clears.

With several things selected, Properties changes them all at once (one
undo step):

- **Moves** (also every move of the selected paths or routines): Speed,
  Zone and MoveJ/MoveL. A box shows the value they share, or *(mixed)*;
  choosing a value gives it to all of them. MoveC moves keep their type.
- **Paths / routines**: Called from main, Reverse each, Simulate (one),
  Delete paths.
- **Parts, targets, paths**: Move / rotate… and Align to a frame… (the
  Move window, below), Fit, Copy, Hide, Delete; Create path from targets.
- **Several parts**: their display mode.

### The Move window: offsets, positions, nudges, tool axis, align

Everything that moves things by typed values is one window: **Move**
(**Ctrl+M**; Home ▸ Freehand ▸ Move icon; Geometry ▸ **Move…**; Edit ▸
**Move / rotate…**; right-click ▸ **Move / rotate…**; the **Move /
rotate…** button in Properties). It works on what is selected — a part or
work object, targets, the targets of the selected moves (with a MoveC's
circle point), whole paths, a backup's targets or routines — and follows
the selection: select something else and it moves that.

**Nothing moves before you apply**: the 3D view shows see-through copies
(light blue) of where things go, tied by a line to where they are:

- while you type offsets (the copy follows the numbers);
- while you type a position in the pose fields;
- while the pointer is over a nudge or tool-axis button (that button's
  move), so you see a step before you take it.

**Offset & position** tab:

- **Relative to**: the frame the numbers are in — each thing's **work
  object** (the default; a part's: what it hangs on), the **world**, each
  thing's **own axes** (a target's tool frame), or any frame in the
  station: another target, a work object, a part.
- With one thing selected: its **pose in that frame**; type new values and
  Apply to put it there.
- **Offset by** X, Y, Z (mm) and Rx, Ry, Rz (°), **Apply offset**;
  **Opposite** applies the same values with the opposite sign; **Clear**.
  Several things each move through their own origin, along the chosen axes.
- **Step** ±X ±Y ±Z and **Turn** ±Rx ±Ry ±Rz buttons, with their step
  sizes.
- **Tool orientation & standoff** (targets): Flip Z (180°), turn about the
  tool's Z (±15°, ±45°, ±90°), Shift tool Z by a distance (standoff,
  approach, retract).

**Align to a frame…** tab: the section below — with *The selection* as
one more thing it can move (everything selected, as one body).

Every change is one undo step (station and backup alike). A part's
Properties still has its own live position fields; the Move window adds
the frame of your choice and the preview. For one thing, Properties also
shows its pose in its work object (read only) above the Move button.
### Paths and targets

- **Paths**: a program is a set of **paths**. Each path is a RAPID
  procedure that `main` calls in order.
  - The **Browser ▸ Paths & targets** tree lists each path with its moves,
    and each target under its work object.
  - Right-click a path to **Simulate this path**, **Rename**,
    **Reverse**, untick **Called from main**, set the **Speed of every
    move** or the **Zone of every move**, move it earlier or later in
    `main`, or **Delete path** (with or without its unused targets).
  - Right-click a target to **Add** it to a path, move the robot to it,
    or delete it.
  - Click the **triangle** at the left of a row (or double-click the row)
    to open or close it; click the row to pick it; drag it to move it.
  - Right-click a **move** to change it right there: **Move type** (MoveJ /
    MoveL), **Speed**, **Zone**, or **Speed for this section**: every move
    between the instructions or calls around it (an I/O switch, a wait, a
    call) takes that speed, and the rest of the path keeps its own — slow
    where the tool works, fast where it travels.
  - **+ Path** adds an empty path; **From edges…** opens the path-from-edges
    tool.
- **Calls between paths**: a path can call other paths, as RAPID
  procedures call each other (`Path_20;`). The tree lists a path's moves
  and calls in the order they run (a call shows as `→ Path_20`);
  right-click a call to go to that path or remove the call. A call that
  would make a path run itself again (Path_10 → Path_20 → Path_10) is
  refused with the loop named. Renaming a path renames its calls;
  deleting it removes them.
- **Drag and drop in the tree** (the label at the pointer says what
  letting go will do):
  - drag a **path** onto another path's name: that path calls it, at its
    end; onto one of its moves: right after that move;
  - drag **moves or calls** (the picked ones, or the one under the
    pointer) onto a path or a move: they move there; hold **Ctrl** to copy
    them instead. A call stays where you drop it, also between two
    instructions of the path (a wait, a signal): the path's procedure is
    written in the order the tree shows;
  - drag a **target** onto a path or a move: a move to it is added there
    (a MoveJ when the path was empty, else a MoveL);
  - in the path editor (Properties ▸ Program ▸ Paths) drag a move onto
    another to reorder.
  Every drop is one undo step. **Esc** while dragging cancels.
- **Properties ▸ Program ▸ Paths** edits one path:
  - Pick the path, then edit each move in place: MoveJ / MoveL / MoveC, its
    target (two targets for MoveC), speed and zone.
  - **↑ ↓** reorder a move, **✕** removes it, and **Show** selects its
    target.
  - **Simulate this path** runs only that procedure from where the robot
    is; **Simulate main** (F5) runs them all.
- **Add a move to a target**: pick any target, then **+ MoveJ** or
  **+ MoveL**.
- **Teach**: jog the robot (Robot tab, or right-click a surface ▸ Move
  the robot here), choose the **Work object**, then **Teach MoveJ** or
  **Teach MoveL**. This makes a new target where the flange is and adds it
  as a move. It is one undo step, which takes the target away too.

  Teach is also a command: `path.teach path=Path_10 kind=j` adds a MoveJ
  to a new target where the robot's TCP is now, at the end of Path_10
  (`name=` names the target, `wobj=` picks the work object, `step=`,
  `before=` or `after=` puts the move elsewhere, `speed=` and `zone=`
  replace the defaults). With a controller backup open, `path.teach
  path=Seam_1` writes a new robtarget with the robot's configuration into
  the routine, like the move it goes next to (`tool=` and `wobj=` change
  that). The Teach buttons and Ctrl+T / Ctrl+Shift+T run this command, so
  the Command line shows what they did.

### A path along part edges (tool P)

1. Press **P** (or **Edges** in the toolbar, or **From edges…**). Edges
   under the pointer light up.
2. **Click an edge**: the whole loop around its face is picked, so a plate
   outline or a hole rim takes one click. **Shift+click** adds or removes
   a loop, and **Ctrl+click** takes one edge. Untick **A click takes the
   whole loop** to pick edge by edge. Edges picked one by one are chained
   end to end.
3. The panel (Program ▸ **From edges**) shows the result at once: how many
   contours and moves, how long, and whether **the robot reaches every
   move**. The 3D view shows it too:
   - the path, coloured by role, with arrows for the direction;
   - stop points as dots;
   - a red ring on every move out of reach.
4. Set it up:
   - **Direction and start**: **Counter-clockwise** or **Clockwise** (seen
     from the face side), **As picked** or **Reversed**. **Start where I
     clicked** starts a loop at the click, or an open chain at its end
     nearer the click.
   - **Tool keeps its turn**: no wrist winding on a flat part. **Tool
     turns with the path**: the tool's X follows the travel direction.
     Either way the tool's Z points into the face beside the edge.
   - **Lead-in** and **Lead-out**: none, a **line** (its length) or an
     **arc** (its radius), on the **outside** or **inside** of the loop.
     **Overlap** runs a closed loop past its start.
   - **Approach from above** and **Depart upwards**: the distances the
     robot comes down to the start from and goes up after.
   - **Speeds and zones**: one pair **Along the edges** (the leads and the
     contour) and one for **Approach and depart**. The tool stops (`fine`)
     before it comes down onto the edge, at the end of each lead-out and
     at the very end.
   - **Where the path goes**: its name (automatic: the next Path_N) and
     the work object its targets are written in.
5. **Create path**. The targets are made for you: a straight edge becomes
   MoveL, and an exact arc or rim becomes MoveC with its circle point. The
   path, every target and the moves are one undo step. Simulate it from
   the tree or the Paths tab.

How the leads, overlap and stop points are laid out is OpenStation's
convention, not an ABB rule (`docs/decisions.md`, "Paths from part
edges"). Check the result in the simulation before running it on a
robot.

### Program a plate with one click (process templates)

When the same procedure is used on plate after plate — only the shape
changes — let a **template** make the program:

1. **Home ▸ Plate** (or Ctrl+Shift+K) opens **Program a plate**. Choose a
   **Template** (a plasma example is there to start from).
2. Point at the plate's **top face** in the 3D view: before you click, its
   outline (accent colour) and holes (light blue, numbered in the order
   they will be cut) are drawn, with how many holes and how thick it is.
   Click it. OpenStation finds the outline and every hole on that face,
   measures the plate's thickness and makes the whole path at once:
   - **holes first** (so the part does not move while its holes are cut),
     each started nearest where the last one ended, then the outline;
   - lead-in and lead-out on the scrap side (inside a hole, outside the
     outline), the template's directions, overlap, approach and depart;
   - the **speed and zone of every section** from the template: fast for
     approach and depart, slow for the leads, the **cut speed for this
     thickness** from the template's table;
   - the template's **I/O and instructions** where they belong (for
     example the torch on before each lead-in, off after each lead-out);
   - the **configurations** the reach check suggests, already applied.
   The status line says what was made: holes, thickness, cut speed, moves.
3. The click stays armed: **click the next plate** for its program. Esc
   stops. Or right-click a plate ▸ **Program this plate**.

**Edit the template** in the same window: speed and zone for **Approach,
Lead-in, Process, Lead-out, Depart**; leads; overlap, approach and depart
distances; outline and hole directions; **Holes first**; **I/O and
instructions** (pick where each one goes); **Cut speed by thickness** (the
first row at or above the plate's thickness gives the cut speed). **New**,
**Duplicate**, **Delete**, **Save templates** (kept for next time).
**Apply to its paths** gives every path made with the template its changed
speeds (one undo step).

The plasma example's numbers are placeholders — put your cutter's chart
and your signal names in before using a program on a machine
(`docs/decisions.md`, A40). A cut speed that is not one of RAPID's
predefined speeds is written as its own `speeddata` (for example
`vCut25`), its other values copied from `v100`. With a controller backup
open the plate becomes a routine of the backup (its most used module, tool
and work object).

**Align the targets** (optional, in the same window): tick it and choose
where the **tool's X** points on every target — as the template says,
**along the path** (it turns with the cut), a **world direction** (+X, −X,
+Y, −Y: no turning on a flat plate), **toward** or **away from the
robot** (from the plate's middle) — and turns about the tool's own **Y**,
**X** and **Z** (degrees; with X along the path a + turn about Y tips the
tool's Z toward the travel direction). They are applied before the reach
check pins the configurations, and the whole program is one undo step.
The command is `plate.program part=Plate x=robot lead=5`.

### With a controller backup open

A backup opens in the same window as a station: the same ribbon, the same
Browser (**Paths & targets** — every routine of the task as a path with
its numbered moves, its targets under their work objects, and its
**Modules** below; **Station**) and the same panel tabs in the same order
(**Properties**, **Geometry**, **Program**, **Simulation**, **Robot**). It
opens on Properties, as a station does. Click a target or a move to edit it
in Properties; Program ▸ **Paths** edits a routine's moves like a station
path's; Program ▸ **RAPID** shows its modules' text and Program ▸
**Backup** writes it back; Simulation ▸ **Run** and **I/O** run it. Every
edit is written into the backup's RAPID as you make it, so **Sync to
RAPID** only confirms that. The ribbon is the same as without a backup:
**Repeat path** nests a routine (below), **Configure** under Program is
Auto-configure (Ctrl+K).

**Repeat path (nest / multiply)** works on a backup's routine too
(ribbon, Ctrl+Shift+P, or right-click the routine): A × B copies, each a
new routine (`Seam_1_2`, …) with its own robtargets (`pStart_2`, …)
shifted by the steps (in the targets' work object axes or the world's)
and turned per step if you ask, written after the original and called
after it wherever `main` calls it — or all of them in the original
routine. The copies show see-through in 3D before **Create copies**;
everything is one undo step and two builds of the program, however many
copies.

The **Geometry** and **From edges** tabs are in the backup's panel too:
- Create or import a part where the real one sits, for example on a work
  object (Align, or Place point to point onto it).
- Pick its edges as above.
- Under **Where the path goes**, choose the **module**, the **tool** and
  the **work object**. They start as what the backup's own moves use
  most.
- **Add to the backup** writes a new procedure into that module:
  - its own `CONST robtarget` declarations, placed after the module's data
    and before its first routine;
  - the procedure itself, placed before `ENDMODULE`;
  - lines ending as the module's lines do.

The program is rebuilt and checked first; an addition that would break the
build is refused. The new procedure opens in Properties: run it from
Simulation ▸ Run, auto-configure it (Ctrl+K), and write the backup as
usual. The
change report lists it. The configurations written come from the modeled
robot, as for every configuration OpenStation writes.

## What works today

- **The 3D station window** (egui + wgpu, ADR-001). It opens on a small
  demo station — a table, a plate, a work object, an IRB 4600-40/2.55
  and two targets — so there is always something to look at.
  - **Camera and views:** see "The window" above.
  - **Display modes.** Every part has its own display mode: **Shaded**,
    **Shaded + edges**, **Wireframe**, **Vertices** or **Bounding box**.
    Set it in **Properties ▸ Display** (with Visible, Opacity and
    Colour), or right-click the part in the 3D view and choose
    **Display**. With several parts selected, the change goes to all of
    them; where they differ, the mode reads **(mixed)** and the Visible
    box is half-ticked (one click then shows them all).

    To draw the whole station one way, pick a mode in **View ▸ Display
    modes** (the menu bar) or in the **Display modes** list of the View
    tab. **As set** goes back to each part's own mode. The global mode
    does not change the parts' own modes.

    **Hide**, **Show only this** and **Show everything** are in the
    right-click menu and on the Geometry tab; the Browser's tick box in
    front of a part shows or hides it. Hidden parts are not picked, not
    snapped to and not checked for collisions.

    A change to one part's display (mode, hidden, opacity, colour) is one
    undo step, also when it changes many parts at once, and the station
    then has unsaved work. Dragging the opacity slider or the colour
    picker is one step per drag, and one `display.set` line in the
    Command line when the mouse button comes up (the opacity rounded to
    three decimals, the colour as `rrggbb`). The global mode is a setting
    of the view: it is saved with the station but is not undone by
    Ctrl+Z. The commands are under "The Command line and the OpenStation
    API" above.
  - **Selection:** click an object in the 3D view or in the Browser.
  - **Targets:** pick the **Place target** tool (T), choose a snap mode
    in the toolbar (Vertex, Edge midpoint, Face origin, **Circle
    centre**, Free point) and click a surface. The new target appears
    with a coordinate triad, selected, and in the Browser.
  - **Import:** File → **Import part…** (Ctrl+I), or drop `.step`/`.stp`,
    `.sat`, `.gltf`, `.glb`, `.stl` or `.obj` files into the window (or
    start with `--open part.step`); they load as parts in station
    millimetres, at the station origin, selected — drag them into place
    with the Move tool or type their **Placement** in Properties.
    STL and OBJ files carry no units, so they are read as millimetres
    with Z up; glTF files are in metres with Y up (the glTF standard) and
    are turned into millimetres with Z up. A part takes its file's name
    without the extension. The Command line and scripts import with
    `import path=<file>` (one undo step); a file that cannot be read is
    refused with "Import of <file> failed:" and the reason, as in the
    status bar.
    - **When a part file cannot be read**, OpenStation says what is
      wrong and where: for an STL file the line that stops looking like
      a facet, or, for a binary STL file, the triangle count its header
      states against the file's length; for an OBJ file the line of the
      bad statement where it can be found; for a glTF file the JSON line
      and column or the part of the document at fault. Fix the file in
      the program that wrote it, or export it again.
    - **Unindexed glTF.** Some exporters write a glTF mesh without
      vertex indices: three vertices for every triangle, so neighbouring
      triangles share no vertex. OpenStation welds such a mesh as it
      reads it: vertices whose coordinates are exactly equal become one
      vertex. Coordinates are never moved or rounded, and a file without
      repeated positions keeps its vertex order. Meshes with indices are
      kept exactly as the file has them.
  - **Exact CAD from STEP or SAT:** a STEP or SAT part keeps its real geometry. Its
    edges are the CAD edges (no triangle diagonals in Shaded + edges or
    Wireframe), and every circular edge (hole rims, bosses, fillets'
    ends) is kept exactly. With the **Circle centre** snap, a click near
    a hole puts the target **exactly** on the hole's centre in the
    clicked face, with the tool's Z axis pointing into the hole — the
    way you program pierce, drill and weld-nut points. The part's
    Properties → Size says how many exact circles it has.
    - **Faces.** OpenStation reads faces on planes, cylinders, cones,
      spheres, ring tori and B-spline surfaces (free-form surfaces,
      rational or not), bounded by lines, circles, ellipses, B-spline
      curves and polylines. Faces on swept or offset surfaces are
      **skipped and listed** in the status line with the reason, never
      approximated; units come from the file (mm, m, inch, …).
    - **How exact a B-spline face must be.** The edge points of a face
      have to lie on its surface. "On" means within 0.01 mm, or within
      twice the accuracy the file states if that is more, but never more
      than 1 mm (for very large parts: a millionth of the part's size if
      that is more). The accuracy that counts is the one the file states
      for the part the face belongs to. A face farther off than that is left
      out and named; OpenStation does not bend a face to make it fit.
      Inside, a face is refined until its triangles are within 0.05 mm of
      the surface.
    - **Reasons a B-spline face can be left out** (each names the face by
      its number in the file):
      - "its boundary lies 0.250 mm off its surface": the edges are that
        far from the surface. Export the part again with a finer
        tolerance, or with analytic surfaces if your CAD system offers
        that.
      - "a boundary point could not be placed on the spline surface (…
        mm away)": the search for the surface point under an edge point
        did not finish.
      - "B-spline #n: …" followed by what is wrong with the surface's
        data (knots, weights, degree).
      - "a face wrapping around both directions of its surface is not
        supported" and "a face wrapping around the second direction of a
        surface that closes in both is not supported": the surface closes
        on itself both ways (like a ring) and the face goes all the way
        round the second way.
      - "a face bounded by one loop around a closed spline surface that
        does not close at a pole": the face has only one edge loop round
        a tube-like surface, and the surface does not end in a point
        there.
      - "a boundary loop lies in one point of its surface" and "two poles
        of its surface follow each other on its boundary": degenerate
        edge loops.
    - **Edges.** OpenStation reads edges that are lines, circles,
      ellipses, B-spline curves and polylines. Only a real circle in the
      file gives a circle-centre snap point. Some CAD systems write the
      rim of a hole as a B-spline curve: such a hole is drawn round, but
      its centre is not a snap point, and the import tells you how many
      edges this concerns ("8 round edges are B-spline curves; their
      centres are not snap points"). If you need the centres, export the
      part again with analytic (circle) edges if your CAD system offers
      that.
    - **Reasons a face can be skipped because of an edge** (each names
      the edge by its number in the file):
      - "edge #n runs against its curve #m": the edge's start and end
        points are in the opposite order to its direction flag, on a
        curve that does not close.
      - "edge #n has both its ends at one place on its curve #m": both
        end points lie at the same place of the curve.
      - "B-spline #m: ..." followed by what is wrong with the curve's
        data (knots, weights, degree).
      - "polyline #m has fewer than two points".
      - "edge #n has a vertex 2.000 mm off its curve #m": an end point of
        the edge is not on its curve.
      - "edge #n is closed, but the ends of its curve #m are 1.000 mm
        apart": the edge has one end point, but its curve does not come
        back to where it starts.
    - **Assemblies.** A STEP assembly is put together as the file
      describes it: each part at its place in its assembly (sub-assemblies
      included, through every level), each in its own units. A part used
      several times is read once. OpenStation adds one part per placed
      part, each where the assembly puts it and named after its CAD
      product; a part used twice gets " 2" after its name ("SplinePlate",
      "SplinePlate 2"), and a name the station already uses gets the next
      free number (a second import of the same assembly brings
      "SplinePlate 3" and "SplinePlate 4"). A file that holds one part
      placed away from its own origin adds one part named after the file,
      at that placement. Parts that are the same shape share one mesh. All
      new parts are selected after the import, so Move, Display or Delete
      acts on all of them; one **Undo** takes the whole import back. To
      bring the file in as a single part instead, type `import
      path=<file> as=one` in the Command line (the window's File ▸ Import
      always adds one part per placed part); the import then notes that
      its parts were merged. To see what a file
      holds before importing it, type `import.check path=<file>`: it lists
      the faces read, the faces left out and why, the notes, and each
      placed part with its position (mm) and turn (degrees about X, Y, Z),
      without changing the station. Parts kept in other files are not
      read. What the import may tell you about an assembly:
      - "X has no placement in the file; shown at its assembly's origin":
        the file lists X as a part of the assembly but says nowhere where
        it goes.
      - "X has no shape in this file; parts kept in other files are not
        read": X is listed, but its shape is in another file (multi-file
        assemblies are not read).
      - "X: its placement is a transformation operator, which is not
        applied; shown in its own coordinates": this form of placement is
        not read yet.
      - "X: its placement could not be read (...); shown in its own
        coordinates".
      - "the assembly refers to itself at X; that branch is left out" and
        "the assembly is nested more than 32 levels deep at X; that branch
        is left out".
      - "the assembly places more than 100000 parts and sub-assemblies;
        the rest are left out": a file can describe an enormous number of
        part uses in a few lines (a sub-assembly used twice inside one used
        twice, and so on); OpenStation stops after 100 000.
      - "N shell(s) belong to no part of the assembly; they are shown in
        the file's own coordinates as "Unplaced shapes"": geometry that no
        part of the assembly uses is still shown, where the file has it.
      - "a shape relationship between two parts' shapes without a
        placement is ignored" and "a shape relationship between
        representations in different length units is ignored": a link in
        the file that would draw a part twice, or in the wrong size, is not
        followed.
      - "X: no face of its shape could be read; it is left out": every
        face of that part was refused (the faces and reasons are listed).
    - **SAT (ACIS text, as AutoCAD exports it):** SAT version 7 files
      (header `700`; the AutoCAD export tried so far writes this) are
      read: planes, cylinders and cones bounded by lines, circles and
      ellipses, in the file's own unit. Spheres, tori and free-form faces
      are skipped and listed. Other SAT versions are refused
      with a message: export the part as SAT 7.0 or as STEP. A binary
      `.sab` file is not read. OpenStation never writes SAT; the part is
      moved and scaled in the station like any other.
    - Try it without a file: File → **+ STEP plate** adds a 300 × 200
      × 10 mm plate with four Ø30 holes, read through the same STEP
      reader, on the demo table. The same file is
      `e2e/samples/plasma-plate.step`, and as SAT
      `e2e/samples/plasma-plate.sat`.
- **The robot** (Properties panel, "Robot" tab): jog each axis with its
  real working range, **Home**, or pick a target and **Move to** it — the
  pose is solved by inverse kinematics, and the flange position and
  confdata are shown live.
- **Moving a target after placing it**: select it (click its triad in
  3D or its name in the Browser) and drag it with the Move or Rotate
  tool, or use its editor in Properties — world **Position** X/Y/Z and
  **Rotation** (about Z, then Y, then X) with **Apply**/**Reset**, and
  **Nudge** ±X/Y/Z by a step you choose. The selected target is
  highlighted (yellow cross, bigger triad) and stays in its work object.
  The path in 3D follows at once; the program uses the new pose at the
  next Simulate (the old run's trace is cleared).
- **Programming and simulation** (Properties panel, "Program", **Paths**
  tab; see "Building and programming a station from scratch" above for
  several paths, teaching and paths from edges): build a path from move rows — MoveJ, MoveL or MoveC, a
  target, a speed (v100 … v2000) and a zone (fine … z100). A MoveC row
  shows two target pickers: first the circle point the arc passes
  through, then the destination (the same order as the RAPID
  instruction); both must sit in the same work object. **Simulate**
  generates a RAPID module, checks it against RobotWare 6.10.01 with
  the same toolchain that validates standalone files, and runs it on
  the built-in virtual controller. The panel shows the cycle time, the
  generated source, any diagnostics and the execution log; **Play**
  animates the robot along the simulated trajectory while the
  viewport draws the **TCP path** — the part already traversed in
  orange, the rest dimmed.
- **Singularities in the run log.** A linear or circular move that comes
  near a singularity says so in the run log, once per kind, with the
  closest value and the time: within 2° of the wrist singularity (axis 5
  at 0°), within 50 mm of the shoulder singularity (the wrist centre over
  the base, on the axis-1 line) or within 2° of the elbow singularity
  (the arm stretched straight or folded flat). Joint moves are not
  reported. The limits are OpenStation's choice, not ABB's.
- **The programmed path is drawn before you simulate**: from the robot's
  flange through each row's target — MoveJ grey, MoveL cyan, MoveC
  violet along the real arc. A MoveJ is drawn as a straight line that
  says where it goes; the robot's real curve for it shows in the TCP
  path after Simulate.
- **Motion is modeled for real**: every move accelerates and brakes on
  a trapezoidal speed profile; fly-by zones (z10, z50, …) blend linear
  and circular moves through a corner inside the zone radius without
  touching the programmed point, exactly as the RAPID reference
  describes; `fine` brings the TCP to a full stop. Between two joint
  moves (`MoveJ`, `MoveAbsJ`) a zone is flown as well: the robot leaves
  the first move where the TCP enters the zone around the point and joins
  the second where the TCP leaves it, without stopping at the point. A
  zone between a joint move and a linear or circular move is not blended;
  that point runs as a stop point, and the log says so once.
- **The tool turns inside the reorientation zone.** A zone has two sizes:
  one for the TCP path and one for the tool's reorientation. z50, for
  example, is 50 mm for the TCP and 75 mm or 7.5° for the tool, whichever
  gives the smaller zone on the move in question. Up to the reorientation
  zone of a fly-by point the tool follows the move it is on; inside the
  zone it turns smoothly into the next move's orientation; when the TCP
  leaves the zone the tool is on the next move's own reorientation. So
  with z50 on a point between a move that keeps the tool's orientation and
  one that turns it 30° over 400 mm, the tool starts to turn 75 mm before
  the point. Zone data you declare yourself is used with its own
  `pzone_ori` and `zone_ori`; a `pzone_ori` smaller than `pzone_tcp` is
  raised to it. A zone that runs as a stop point (the log says "zone run
  as a stop point") has no reorientation zone: the tool reaches the
  programmed orientation at the stop.

  The manual gives the size of the reorientation zone, not how the tool
  turns inside it. That part is OpenStation's own model, so a real
  controller may hold the tool a little differently inside a zone.
  Outside the zones, and at every stop point, the orientation is the
  programmed one. Where one move turns the tool less than a third as fast
  as the move beside it (typically a long move next to a very short one
  that turns the tool), that move's side of the zone is made smaller: the
  tool starts to turn later than the zone's documented edge, so that it
  never swings the wrong way first. This rule departs from the manual's
  sizes (decisions.md, A-M3-3).
- **What a zone between joint moves does to the time.** A joint move
  takes at least the straight line between its end points over the
  programmed TCP speed, or the time given with `\T`; in a row of zoned
  joint moves that holds for each move, counted from the middle of one
  corner to the middle of the next. So at an ordinary programmed speed a
  zone between two joint moves rounds the corner and leaves the cycle
  time as it is. Where the axes are the limit (the fastest speeds, large
  turns of the wrist), not stopping saves the braking and the speeding
  up. A corner is passed at one pace: between a fast joint move and a
  much slower one the fast move goes through its half of the zone at the
  slower move's pace, which with a large zone can make it take longer
  than with a stop point. How the robot rounds a joint corner, and how
  fast, is OpenStation's model; a controller may do it differently.
- **Motion settings and motion arguments in RAPID code.** When the
  virtual controller runs RAPID as written (a routine of an opened backup,
  or a module in the Code tab), it follows these:
  - `AccSet Acc, Ramp`: `Acc` is the percentage of the normal
    acceleration and deceleration for the moves after it, linear,
    circular and joint. `AccSet 50, 100` doubles the time a move needs to
    reach its speed and to brake. A value below 20 counts as 20. `Ramp`
    and `\FinePointRamp` are read and checked, but they do not change the
    run: OpenStation has no model of how fast the acceleration itself
    builds up. The log says so once.
  - `\V`, `\T` and `\Z` in a move instruction: `MoveL p, v1000 \V:=300,
    ...` runs the TCP at 300 mm/s; `MoveL p, v1000 \T:=5, ...` takes 5 s
    plus the time to speed up and brake (the manual: from or to a stop
    point "the actual movement time will be larger than the programmed
    time"); `MoveL p, v500, z50 \Z:=10, ...` rounds the corner with a
    10 mm zone. `\Z` on a stop point (`fine`) changes nothing, and the log
    says so. A move takes `\V` or `\T`, not both.
  - `ConfJ \Off`: a `MoveJ` goes to the nearest solution that keeps the
    arm as it is (the same side of axis 1 and the same elbow), whatever
    configuration the target names. With `ConfJ \On`, the default, it goes
    to the configuration in the target.
  - `VelSet`, `PathAccLim`, `SingArea \Wrist` and `SingArea \LockAxis4`
    are accepted and noted in the log, and the run goes on as if they
    were not there: speeds as programmed, acceleration as set by
    `AccSet`, the tool's orientation kept as programmed on linear and
    circular moves. A program that relies on one of them can therefore
    take a different time in OpenStation than on the controller; near a
    wrist singularity a program written for `SingArea \Wrist` may run
    slower here. `ConfL` is accepted and changes nothing here (the reach
    and configuration check is where configurations of linear moves are
    looked at).
  - All settings are back at their defaults when a run starts.

  These instructions take effect only where the code runs as written. A
  station's own program is generated from its paths and targets, and Code
  to Station keeps moves, targets, work objects and the tool: `AccSet`,
  `\V` and the others stay in the code and are not part of the program a
  station simulates.
- **Error handlers.** A routine's `ERROR` handler catches the errors a
  program raises with `RAISE` and the runtime errors the RAPID manual
  names: division by zero (`ERR_DIVZERO`), `DIV`/`MOD` on a non-integer
  (`ERR_NOTINTVAL`), an array index out of range (`ERR_OUTOFBND`), an
  optional parameter that was not passed (`ERR_NOTPRES`) and a function
  without `RETURN` (`ERR_FNCNORET`). Every `ERR_*` name of the manual can
  be used in `ERROR (...)` filters and compared with `ERRNO`. The numbers
  behind the names are OpenStation's own (1001 and up), not ABB's, so
  compare with the names, not with numbers. `RAISE` takes 1 to 90 or a
  number booked with `BookErrNo`. `RETRY` is allowed four times in a row;
  the fifth raises `ERR_EXCRTYMAX` (`ResetRetryCount` starts the count
  again). An error inside an error handler stops the program, as on a
  controller. Each handled error is logged as "error <name> handled in
  <routine> (t=... s)". Data of type `errnum` or `dionum` declared
  without a value reads 0. `TPWrite` prints numbers as a controller does
  (six significant digits, no space before the `\Num` value). Not yet:
  long-jump recovery (`LONG_JMP_ALL_ERR`), and `TRYNEXT` after an error in
  the condition of an `IF`, `WHILE`, `FOR` or `TEST` statement (the
  program stops with a message saying so; `RETRY` works there).
- **Signals in a simulated run.** A simulated program can set outputs
  with `Set`, `Reset`, `InvertDO`, `SetDO` (also `\SDelay` and `\Sync`),
  `PulseDO` (also `\High` and `\PLength`), `SetAO` and `SetGO`, read
  signals in expressions (`IF diPart = 1 THEN ...`) and with `DInput`,
  `DOutput`, `AInput`, `AOutput`, `GInput` and `GOutput`, and wait for a
  signal with `WaitDI` and `WaitDO`. A wait ends at the moment the signal
  changes. When nothing in the run can change the awaited signal, the run
  stops with "would wait forever"; a backup's run answers such waits after
  its response time (0.5 s unless changed), and the trace marks those
  values as simulated. `ErrWrite` messages appear in the log with their
  number (80001, 80002 with `\W`, 80003 with `\I`); `Break` is noted in the
  log and the run goes on. A station's hook instructions and process
  templates may use these instructions too. The signals, scripted inputs
  and the automatic answer are set up in Simulation ▸ I/O or with the
  `io.*` commands (see "Simulated I/O" under "Checking and recording a
  run").
- **Waiting with a time limit.** `WaitDI`, `WaitDO` and `WaitUntil` accept
  `\MaxTime`. When the time runs out, the routine's error handler gets
  `ERR_WAIT_MAXTIME` (use `RETRY` to wait again, `TRYNEXT` to go on); with
  `\TimeFlag:=flag` the flag becomes TRUE instead and the program goes on,
  and with `\ErrorNumber:=err` the variable receives `ERR_WAIT_MAXTIME`
  (it is 0 when the wait ended in time). `\TimeOutSignal:=doX` sets `doX`
  to 0 when the wait begins and to 1 when it times out. `WaitUntil` checks
  its condition at once and then every 0.1 s (or every `\PollRate`, at
  least 0.004 s), so it ends at the first check after the condition became
  true. The FlexPendant message options (`\Visualize` and the others) are
  not shown. A wait whose signal the simulated cell answers automatically
  (a backup's response time, 0.5 s unless changed) times out first when
  its `\MaxTime` is shorter than the response time.
- **Interrupts and TRAP routines.** A simulated program can connect
  interrupts with `CONNECT ... WITH <trap>`, order them with `ISignalDI` /
  `ISignalDO` (on the change of a digital signal to `low`, `high`, or both
  with `edge`; `\Single` for once only) or `ITimer` (after a time, once
  with `\Single`, otherwise again and again; at least 0.01 s once and
  0.1 s repeated), and erase them with `IDelete`. The TRAP routine runs at
  the moment the interrupt comes, also while the program waits or the
  robot moves; the program then goes on where it was, and a wait keeps its
  own end. `INTNO` holds the number of the interrupt the TRAP answers.
  Interrupts that come while a TRAP runs wait (up to 30) and are answered
  in turn. An error in a TRAP that its own error handler does not recover,
  and any `RAISE` in a TRAP, stop the run. A TRAP may move the robot only
  when the robot stands still. The log shows each TRAP's start and return;
  interrupt numbers are 1, 2, 3, ... in the order of the `CONNECT`s of a
  run.
- **Sleeping and disabled interrupts.** `ISleep <interrupt>` puts one
  interrupt to sleep: what it generates while it sleeps is thrown away,
  and the log says so ("interrupt 1 ignored: ISleep"). `IWatch
  <interrupt>` wakes it; what came while it slept stays thrown away. An
  interrupt ordered with `\SingleSafe` cannot be put to sleep (error
  `ERR_INOISSAFE`), and putting to sleep or waking an interrupt that is
  not connected and ordered gives `ERR_UNKINO`; both can be handled in an
  error handler. `IDisable` keeps every interrupt that comes waiting in
  the queue ("interrupt 1 queued"); `IEnable` lets their TRAP routines run
  in the order the interrupts came, before the next statement. `IEnable`
  does not wake an interrupt put to sleep with `ISleep`. Interrupts are on
  when a run starts. The queue holds 30 interrupts; one more stops the
  run. Interrupts still waiting when the program ends are dropped, with a
  note in the log. Not supported yet (the run stops with a message that
  says so): `ISignalAI`, `ISignalAO`, `ISignalGI`, `ISignalGO`, `IError`,
  `IPers`, `IVarValue`, a signal passed to a routine as a parameter, and
  error recovery with long jump (`LONG_JMP_ALL_ERR`).
- **The RAPID tab** (Properties panel, "Program", **RAPID** tab): the
  module text itself, prefilled from your rows. Edit it freely —
  including instructions the rows cannot express yet, like `Set` or
  `WaitTime` — then **Check** it (full parse + semantic check against
  the station's RobotWare, diagnostics appear under the editor) or
  **Simulate text** to run it as written. **Generate from rows**
  refreshes the text from the paths.
- **Run the code as written.** The row **Runs the RAPID code as written**
  at the top of the RAPID tab chooses what the station runs. Off (the
  default), Simulate, the `simulate` command and the Controller tab run
  the code the paths generate. On, they run the code on this tab exactly
  as it is written, with what the paths cannot hold: signals set and
  waited for, error handlers, interrupts and routines that are not paths.
  Program check builds the same text. A station set to run its code but
  without code yet says so when it runs; write the code (Synchronize to
  RAPID, or `rapid.write`) or switch the row off. While the station runs
  its code, Synchronize to RAPID asks before it writes the code again from
  the paths. With a backup open the row is shown on and greyed out: a
  backup always runs its own code. The command is `program.runs
  from=code` or `from=paths` (one undo step). A station that runs its code
  is saved as station file version 7; an older OpenStation refuses such a
  file instead of running its paths.
  A station whose program holds what rows alone cannot say (a call of a
  path placed after an instruction with no move between them today; with
  the coming versions also statements, error handlers, trap routines and a
  `main` of its own taken from RAPID code) is written as format version 8,
  which an older OpenStation refuses with "station format version 8 is not
  supported by this build". Every other station keeps the version it had,
  and its file is written byte for byte as before.
- **Saving your station** (File menu): **Save station** (Ctrl+S) writes
  a `.ostation` file (plain JSON; saved where it was loaded from, or
  `station.ostation` in the working directory the first time); **Save
  station as…** (Ctrl+Shift+S) asks where. Open a `.ostation` with File →
  Open… or drop it into the window — the whole station,
  robot pose and program come back exactly, and a simulation after
  loading matches the one before saving.

  A station file remembers its robot. Stations with an IRB 4600-40/2.55
  are written as before, so older OpenStation builds still open them; a
  station with another robot is written as format version 5, which older
  builds refuse instead of showing the wrong robot. If a station is linked
  to a controller backup whose robot differs, the station keeps its own
  robot and the status line says so.
- **Export transfer package…** (File menu; the command
  `export.package path=<folder>`): asks for a folder and writes
  `<module>_package/` in it. It works for a station and with a controller
  backup open. The package holds:
  - the program's RAPID modules in `RAPID/TASK1/PROGMOD/`, as a controller's
    files hold them: CR LF line ends, ISO 8859-1 text. For a station this is
    the program's RAPID code (the synchronized code, or the code generated
    from the paths when you never synchronized); with a backup open, every
    program module of the motion task with your unsaved edits, in the
    backup's order. System modules are left out: they are part of the
    controller's own system. The program must build first; a character
    ISO 8859-1 cannot store is refused.
  - `<module>.pgf`, the program file that lists the modules (for loading the
    program by hand);
  - `TRANSFER.txt`: `task: T_ROB1` (with a backup, its motion task), then one
    `module: RAPID/TASK1/PROGMOD/<file>` line per module, in the order they
    are loaded. Module file names may hold only letters, digits, `_`, `-`
    and `.`, start with a letter, a digit or `_`, have at most 100
    characters and end in `.mod`, `.modx`, `.sys` or `.pgf` (in any case);
    another name is refused at export, by name;
  - `station.osbackup`, a station backup of the station (with a backup
    open, the controller backup is inside it); `backup.restore` restores
    it;
  - `MANIFEST.sha256` and `PACKAGE.txt`: every file but the label is hashed,
    so any later change is detected and named.

  The folder must be new or empty; it is written in one step and appears
  complete or not at all. This is **not** a RobotWare `.backup` and cannot
  be restored from a FlexPendant. Sending it to a controller is the
  controller connection's work (M6); that a real controller loads the
  modules it lists is not verified yet. An AI client is asked before the
  export in every mode, and gives one folder (a list of several is refused).

  Restoring a package is not offered in the window yet; OpenStation's
  backup library does it as follows. A package can be restored into a new or an empty folder. The
  restored folder holds a small file `.openstation-restore`; it marks the
  folder as one OpenStation restored, and only such a folder may later be
  replaced by a restore. If a restore is interrupted (the computer stops in
  the middle), OpenStation puts the folder back as it was, or finishes the
  restore, the next time it restores into the same folder, and tells you
  which. A folder named `.<name>.osrestore-...` or `.<name>.osold-...` that
  is left beside it after a crash is never deleted by OpenStation; you can
  delete it when you no longer need it.
- **Station backups: what is in one, and what is not** (`backup.create`,
  `backup.verify`, `backup.restore`; the File menu, the Command line,
  Ctrl+`, scripts and AI clients run them).
  - **From the File menu** (the same for a station, an opened controller
    backup and a station file):
    - **Back up station…** asks where to save the `.osbackup` file and
      runs `backup.create`.
    - **Restore station backup…** asks for the backup, then for a folder,
      and runs `backup.restore`. A new or empty folder is restored into
      straight away. A folder OpenStation restored before asks first:
      **Replace** (the folder is replaced in one step; the earlier restore
      is kept until the new one is complete), **Choose another folder** or
      **Cancel**. Any other folder with something in it is never replaced:
      you can only choose another folder or cancel. The restored station
      opens in place of what is open (unsaved work is asked about first).
    - **Verify station backup…** asks for a backup and runs
      `backup.verify`.

    The work runs in the background: the status bar shows its step, a
    progress bar and **Cancel**. Cancel before anything is written leaves
    everything as it was; once a restore has written its folder, Cancel
    keeps the folder and does not open the restored station (open its
    station file to use it). If you change what is open while a restore
    runs (move a part, undo, open another file), the restored station is
    not opened in its place either, so nothing you did is lost; the status
    bar names its station file. Commands typed while it runs wait for it.
  - `backup.create path=<file>.osbackup` writes one file with everything
    the open station needs to reopen and run the same way. It works for a
    station, a station that links a controller backup, and a controller
    backup opened on its own. `controller=false` leaves the linked
    controller backup's files out (they hold the controller's identity and
    licence files); the restored station then still links the backup where
    it was on this computer.
  - `backup.verify path=<file>` checks every byte without writing anything
    and lists what the backup says of itself (format, program that made it,
    station file, RobotWare, how many files). A damaged or changed backup is
    refused with the byte or the file at fault, for example
    `"station/station.json" in the station backup was modified or corrupted
    (...)` or `the station backup is damaged at byte 2048: entry 3's header
    does not match (...)`.
  - `backup.restore path=<file> to=<folder>` checks the backup the same
    way, then writes the station file and the controller backup (in
    `controller/`) into the folder in one step: the folder appears complete
    or not at all. The folder must be new or empty; `replace=true` replaces
    a folder only when OpenStation restored it before (it holds the file
    `.openstation-restore`), and keeps the old folder until the new one is
    in place. Any other folder with content is refused and left as it was.
    With `open=true` (the default) the restored station opens, and the
    robot is put at the backed-up start joints; the backed-up run's entry,
    speed override and warm start are listed, and a run started with them
    starts as the backed-up run did. If the restored station cannot be
    opened, the message names the restored folder and the reason (the
    folder stays; `replace=true` restores into it again). Differences
    between the RAPID copy in the backup and the code the restored station
    gives are listed.
  - The three commands ask first in every AI mode and take one file or
    folder each. In the window they run in the background, wherever they
    come from (the menu, the Command line, the local API, an AI
    application); in scripts, `--exec` and MCP without a window they wait
    for their answer, as `open` does. With 100 MB of controller files,
    creating took about 0.8 s and restoring with opening about 1.6 s in
    the program the launcher starts.
  - **In a station backup:** the station (parts as triangles with their
    exact edges and circles, objects, targets, paths, program, robot and
    tool, RobotWare target, work frame, kept measurements, and any other
    part of the station file); the RAPID code (the station's module, or
    every module of an opened backup's motion task with its current text);
    the linked controller backup's files exactly as they were when it was
    opened, plus your unsaved module edits; the run settings (entry
    routine, start joints, speed override, warm start, and an opened
    backup's input response time); a SHA-256 manifest over every file.
  - **Not in it:** your OpenStation preferences (theme, keys, layout); AI
    provider settings and keys (never); the local API key (`api.txt`);
    recent files; autosave; process templates (`processes.json`); the
    original STEP/SAT files (the geometry is kept, not the CAD file);
    simulation results (they are computed again).
  - **Honesty boundary:** a station backup is not a RobotWare backup and
    cannot be restored on a controller; a controller backup written by
    OpenStation is still unverified on a controller (A29).
- **Controller backups** (IRC5, RobotWare 6) — see the next section.
- **The RAPID toolchain** (M1): lexer, parser, semantic checker, formatter
  and IR lowering, with checks against a chosen target RobotWare
  (`rapid_check --robotware 6.10.01`, see the CHANGELOG).
  - `rapid_check` prints each problem as `file:line:column: error|warning:
    message`, then the source line, then a caret line: `^` under the first
    character of the problem and `~` under the rest of it on that line.
    Tabs in front of the problem are repeated in the caret line, so the
    caret lines up whatever width your terminal gives a tab.
- The workspace builds and its tests pass on Windows. In CI it also
  compiles and passes clippy on Linux and macOS.

## Controller backups: open, edit, simulate, write back

OpenStation opens the backup a controller (or RobotStudio) writes — the
extracted backup folder, or the `.tar` file — and works on the program
of its motion task (`T_ROB1`).

1. **Open it.** File → **Open backup folder…** (Ctrl+Shift+O) for an
   extracted backup, File → **Open…** (Ctrl+O) for a `.tar`, File →
   **Open path…** to paste a path, or drag the folder or `.tar` into the
   window. File → **Sample cell** opens a small made-up backup to try
   things on. The status line says how many
   modules, targets and moves were found and whether the program builds
   for the backup's RobotWare version (the same checker as
   `rapid_check`).

   OpenStation reads the robot from the backup's product list. An IRB
   1200 or IRB 4600 variant it carries is shown and simulated as that
   robot. A backup with any other robot opens so you can read and edit
   its program, but OpenStation will not simulate it or check reach; the
   Controller tab shows that backup's own robot line with "(not modelled;
   the virtual controller cannot run it)".
2. **Look at it.** The 3D view shows the robot, every work object (a
   coordinate triad), every target (a small cross with a short line
   along the tool's approach axis) and every move's programmed path:
   MoveJ grey, MoveL cyan, MoveC violet (arcs drawn as they will be
   run). Targets are colored by a reach check: green = reachable in the
   programmed configuration, yellow = only with other wrist turns,
   orange = only in another arm configuration, red = out of reach, grey
   = cannot be decided. The Browser's **Program** tab lists the backup,
   its modules → routines → moves, work objects, targets (with a filter)
   and any build diagnostics (click one to open its module's text).
3. **Select.** Click a target or a path in the 3D view, or pick it in
   the tree. The **Properties** tab shows the move (speed, zone) and its target
   (where it is declared, its work object and tool, its programmed
   configuration and reach), with the line of RAPID it comes from.
4. **Edit.**
   - A target's position and rotation: **drag it** with the Move (W) or
     Rotate (E) tool (see "Moving, rotating and scaling things"), or type
     values in its work object or in world coordinates and **Apply**, or
     **Nudge** it by a step along X/Y/Z. A work object can be dragged
     the same way when it is a plain fixed frame.
   - A move's **Speed** and **Zone** (a predefined name or one the
     program declares).
   - A work object's user frame (when it is a plain fixed frame).
   - **Shift every target of a routine** by an offset — the panel warns
     when some of those targets are also used by other routines.
   - The **RAPID** tab edits a module's text directly; **Apply text**
     rebuilds the program. Text that does not build is kept, its
     diagnostics are listed, and export waits until it builds.
   Every field edit changes only the numbers or names that changed in the
   original text — comments, layout and every other number stay exactly
   as they were — and one that would stop the program from building is
   refused with the reason.
   **Undo** (Ctrl+Z) steps back, **Redo** (Ctrl+Y) forward; **Revert
   all** returns to the imported program.
   **Move robot here** puts the robot on the selected target with its
   tool, choosing the configuration the way a MoveJ would.
   - **Choose the robot's configuration at a target.** Under the selected
     target, **Configurations** lists every way the robot can stand
     there: `[cf1, cf4, cf6, cfx]` as RAPID writes it, the six axis
     values, and how far the largest axis has to turn from the previous
     point. Tags say which one is **programmed**, which one **MoveJ uses**,
     and which one the robot **arrives in** on the MoveL/MoveC into the
     target (OpenStation follows that move from the previous point in
     small steps — a robot keeps its configuration on a linear move).
     When a linear move arrives in a configuration other than the
     programmed one, the panel says so. If only the axis quadrants differ
     by one (same `cfx`), it is a grey note: programs that run on real
     robots show such differences against OpenStation's model. If the arm
     configuration differs, it is an orange warning: with configuration
     monitoring on (the controller default) a real controller stops when
     the programmed configuration will not be attained. The tolerance a
     controller applies is not modeled here.
     Warnings flag axis 5 within 10° of 0° (wrist singularity) and an axis
     within 10° of its limit. Point at a configuration and the robot is
     drawn see-through (green) standing that way, before anything changes.
     **Show** puts the robot in that configuration; **Use** writes it into the target (only the robconf
     numbers change; one **Undo** step; listed in the change report).
     Axes 4 and 6 turn more than once around: tick **Also list whole
     turns of axes 4 and 6** to see those variants too. The values come
     from OpenStation's robot model with the robot base read from the
     backup's MOC.cfg (the world origin when it sets none; assumptions
     A-moc and A32): check a written configuration on the controller.
   - **Auto-configure a whole routine.** Select a routine (in the Program
     browser, or any target or move of it), then Tools → **Auto-configure
     routine** (Ctrl+K), or open **Auto-configure** under the routine's
     Shift block in Properties and press **Preview**. OpenStation runs
     through the routine the way the robot does: MoveJ goes to the
     written configuration, MoveL and MoveC keep the robot's posture along
     the path, MoveAbsJ starts from its written axes. It lists every
     target the robot reaches in another configuration than the one
     written in it. Each row shows the written and the arriving
     `[cf1, cf4, cf6, cfx]`, the move it is reached from, and what differs
     (arm, axis 1, or wrist only). Point at a row to see the robot,
     see-through, as it arrives there. Click a row's name to select that move.
     Some rows cannot be written: the routine reaches the target in
     different ways, a MoveJ also goes there, or the configuration is not
     written as numbers. Only safe proposals are pre-selected. Rows where
     OpenStation's robot model cannot stand in the written configuration
     at all are flagged and not pre-selected, because there the model may
     be what is wrong (assumptions A-moc and A32: the robot base). **Select suggested / all / none**,
     then **Write N configuration(s)**: only the robconf numbers change,
     in one **Undo** step, listed in the change report. Moves whose start
     or destination is only known while the program runs, or a routine's
     first MoveL (where the robot is depends on the caller), are listed as
     not followed (hover for why).
   - **Check the targets against the CAD part (CAD holes).** Drop the
     part's `.step` file into the window (or File → Import part…); it is
     selected, and its Properties offer **Put on work object…** (its
     origin and axes on that work object); then drag it or adjust its
     **Placement** if the part sits elsewhere in it. Select a backup
     target and the Properties tab's **CAD holes** section sorts every target against
     the part's exact hole circles:
     - **on a hole centre** (within 0.01 mm);
     - **near a centre**: in the hole's plane (± 0.5 mm) and inside half
       its radius, with its distance. That is a pierce point meant for
       the centre that is off by a little: one press of **Snap** (or
       **Snap N near targets onto their hole centres**) moves it onto
       the exact centre;
     - **on a hole rim**: within 0.5 mm of the radius, with how far off
       the radius it is.
     In the 3D view, a near target's hole gets a magenta halo, a line
     from the target to the centre, and a flag through the hole, so even
     a 0.1 mm offset is easy to find. A target on a centre gets a green
     halo. The selected target's line says the same ("0.854 mm from the
     centre of a Ø30 mm CAD hole").
     Snapping changes the **position only**; the orientation literal stays
     as written. Like every edit, it is a minimal text patch and one
     **Undo** step. The tolerances are OpenStation's choices, not ABB
     values. Hide a part to leave it out of the check. To try it: File →
     **Sample cell**, then File → **+ STEP plate**, and drag the plate
     where you like.
5. **Simulate.** In the **Run** tab pick the entry routine (`main` or any
   procedure without parameters), the speed override, and press
   **Simulate** (or **Run** in the toolbar, F5). The run happens in the background; long production
   programs (tens of minutes of robot time) take a fraction of a second
   to a few seconds. Then you get the cycle time, the TCP path length,
   how long each output (e.g. a torch) was on and how far the tool
   travelled while it was on, time per routine, and the execution log.
   **Play** animates the robot (the playback speed is chosen so a run
   plays in about a minute; change it with **Playback ×**); the viewport
   shows the running line of RAPID and the traversed TCP path in orange.
   Waits on inputs that nothing in the program sets (an "arc OK" from a
   power source, say) are answered after the time set as the automatic
   answer, as a responding cell would — this is a simulation convention
   and is labeled so. The Run tab shows the setting on one line;
   **Change in I/O** opens the I/O tab, the only place it is changed
   (switch it off there to make such a wait stop the run instead).
   **Closest approaches** lists where the run came nearest to trouble,
   each with a **Go** button that puts the robot at that moment and shows
   the running line: the peak TCP speed overall and in MoveL/MoveC (hold
   the latter against your programmed speeds; in joint moves the TCP
   speed is whatever the axes make it); in MoveL/MoveC, how close axis 5
   came to 0° (the wrist singularity), how near the wrist centre came to
   the axis-1 line (the shoulder singularity) and how near the arm came
   to stretched straight or folded flat (the elbow singularity); and each
   axis's smallest distance to its limits. Axis 5 and the axis limits
   are highlighted under 5°, the shoulder row under 50 mm and the elbow
   row under 2° — thresholds chosen by OpenStation, not ABB limits. Under
   them, **Moves near a singularity** lists every MoveL/MoveC whose
   closest approach is under 2° (wrist), 50 mm (shoulder) or 2° (elbow),
   with its closest value and Go; joint moves are not listed, because
   interpolating the axes passes a singular posture without trouble. The
   run log says the same in one note per move and kind, and the command
   `motion.singularities` lists the same moves. The station's Run tab
   shows the same section (see "Checking and recording a run").
   **Slower than their speed
   data** lists the MoveL/MoveC that took more than twice the time their
   speed data allows (path length over the TCP speed, or reorientation
   over the reorientation speed) and at least 0.5 s longer — where the
   cycle time goes; in the simulation that is the axes' speed limits,
   typically near a singularity. **Color the TCP path by speed** turns
   the trace into a heat map (blue slow → red fast; grey where the traced
   point jumps because the tool changed).
   **Start from** chooses the run's start pose: **Robot's pose now**, or
   **Where a cycle ends** — the routine runs once first and the measured
   run starts where that one ended, the pose a program running in a loop
   leaves the robot in.
   The **I/O** tab lists the backup's signals from its I/O configuration
   (`EIO.cfg`) with their types, plus any you add, and checks the
   program against them: a signal instruction (`Set`, `Reset`,
   `InvertDO`, `SetDO`, `PulseDO`, `SetAO`, `SetGO`, `WaitDI`, `WaitDO`,
   `ISignalDI`, `ISignalDO`) on a signal the configuration does not have,
   or on a signal of another type (a `WaitDI` on an output), is listed
   with its line — **Show** opens it in the RAPID tab. **Now** shows each
   signal's value at the playback time while you play a run. The same tab
   sets up scripted inputs and the automatic answer, for a station too:
   see "Simulated I/O" under "Checking and recording a run".
6. **Write the backup.** The **Export** tab (File → Write backup… opens
   it) shows where it suggests writing (`<name>-edited`, or
   `<name>-edited.tar` for a `.tar`, next to the original). **Write backup
   as .tar…** opens a Save dialog there, **Write into a folder…** a folder
   dialog; nothing is ever overwritten. Only the edited
   module files differ from the original; every other file — system
   parameters, configuration, everything — is copied byte for byte.
   Export refuses when the program does not build or an edited module
   gained an error. Writing into a folder also refuses, before anything
   is written, a backup holding a file name Windows cannot store safely: a
   `:` in a name, a reserved device name such as `CON` or `aux.txt`, a
   name ending in a period or a space, one of the characters
   `\ < > " | ? *` or a control character, two names that differ only in
   upper and lower case, or a path longer than 240 bytes or deeper than 32
   folders. The message names the file and the reason. Writing as a `.tar`
   is not affected. The folder you write into may be new or empty.
   OpenStation builds the backup in a hidden folder beside it
   (`.<name>.osrestore-...`), reads every file back, and only then moves it
   into place, so the destination never holds half a backup. If a program
   has a file open in a folder OpenStation must move, the write stops and
   says so; close the program and try again. A plain-text **change
   report** is written beside the backup (what changed, where, whether it was simulated after the last
   edit). **Write changed modules only** writes just the edited `.mod` /
   `.sys` files, for loading them one by one on the controller.

What is not verified yet, and what to do about it:

- That a controller **restores** a backup whose module text was changed
  has not been tried on a controller (assumption A29). Restore the
  written backup on a **virtual controller in RobotStudio first**, run
  it there, and only then on the real controller.
- The robot base is placed where the backup's `SYSPAR/MOC.cfg` puts it:
  the `ROBOT` entry's base frame, read under the attribute names ABB's
  Additional axes manual lists (assumption A-moc; that table is headed
  "Parameters for non-ABB robots", and no real MOC.cfg with a moved base
  has been read yet). When MOC.cfg sets no base frame, the base is at the
  world origin, which is the default (assumption A32). The Backup panel's
  notes say which case applies. If your controller has several robots, the
  first one in MOC.cfg is used; a base moved by a track or another unit is
  placed where MOC.cfg puts it and does not follow the unit. If a note says
  MOC.cfg has base-frame settings OpenStation does not read, world
  coordinates shown here may be offset (work-object coordinates are
  unaffected).
- Simulated cycle times use modeled accelerations, not the controller's
  own motion planner, so they are close but not identical to a real run.
- With **Start from: Robot's pose now**, a run starts from the robot as
  it stands in OpenStation — all axes at 0° when nothing was jogged. In
  that pose axis 5 is at 0° (the wrist singularity), so a program whose
  first move is a MoveL can crawl out of it in the simulation and
  inflate the cycle time. **Slower than their speed data** then flags
  that move; use **Start from: Where a cycle ends** (or the **Run again
  from where a cycle ends** button) for the cycle time of a program that
  runs in a loop, or jog the robot to where the real one starts.
- Only the six catalog robots (IRB 1200-7/0.7, IRB 1200-5/0.9,
  IRB 4600-60/2.05, -45/2.05, -40/2.55, -20/2.50) are modelled; a backup
  for another robot opens and can be edited and written, but does not
  simulate or check reach.

## A program from scratch to the controller

1. **New station** (File, Ctrl+N): choose the robot and RobotWare, and
   define the tool on the flange (name, TCP X/Y/Z and turn, mass, centre of
   gravity). The station starts empty; the Geometry tab opens to make
   shapes or import parts (Ctrl+I). The tool can be changed any time in
   the Robot tab.
2. **Targets.** Path ▸ **Create target…** (Ctrl+Shift+A) with a position
   and orientation in the world or a work object ("Use the robot's TCP"
   fills in where the robot is), **Teach** (Ctrl+T), the **Place** tool
   (T) on a part, or **From edges** (P, AutoPath): pick edges, choose
   Circular / Linear / Constant approximation, offsets, leads, approach and
   depart. A target is the frame the TCP takes: position and orientation.
3. **Visual programming.** Program ▸ Paths: moves, order, speeds, zones.
   Right-click a path ▸ **Repeat path (nest)…** (Ctrl+Shift+P, or the
   ribbon's Home ▸ Repeat path): A × B copies with offsets between them
   and an optional turn, as separate paths or in one path; the copies show
   see-through in 3D before you create them. **Copies (click one to leave
   it out)** draws the pattern from above: each dot is a copy, the ringed
   one the original; click a dot to leave that copy out (crossed) or bring
   it back, **Keep all** / **Invert**. Only the kept copies are previewed
   and made (`path.repeat … skip=3:1,2:4`, places counted from 1 along A
   and B).
4. **Synchronize to RAPID** (Ctrl+Shift+Y): Program ▸ RAPID shows the code;
   it can be checked, simulated and edited. When the visual program changes
   afterwards, the tab says so: synchronize again.
5. **Export** (File ▸ Export to controller backup (.tar)…, Ctrl+E): pick
   your controller's backup (folder or .tar) and where to write the new
   .tar. The code becomes the task's program (the module with `main` is
   replaced; the other program modules leave; system modules and
   configuration stay). The task is built first; nothing is written if it
   does not build. A change report is written next to the file. Restore it
   on a virtual controller before the real one.
**Without a backup:** File ▸ **Export program (.tar)…** writes a program
package on its own (the first choice in the window): unpack it to a USB
stick and load `RAPID/TASK1/PROGMOD/<Module>.pgf` on the FlexPendant
(Program Editor ▸ Tasks and Programs ▸ File ▸ Load Program), or load the
`.mod` alone. It is not a system backup: do not Restore it. README.txt
inside says the same.
## Optimizing the tool's orientation (like RobotMaster)

A torch or a cutter works the same at any turn about its own axis, but the
robot does not. **Program ▸ Optimize** (Ctrl+Shift+M): pick the path (or,
with a backup open, select a routine), then **Analyze path**. The **turn
map** shows every target (across) at every turn (down): green clear,
amber near a joint limit, orange near the wrist singularity (axis 5 near
0), dark red not reached. The white line is the targets as written, the
blue line the optimized turns — smooth, safe and without configuration
flips. Click a cell to pin that point's turn (click again to unpin); the
profile is re-optimized around it. The Result card compares both, and the
chart shows the six axes along the path between their limits. **Apply
turns** writes the new orientations (for a backup, with the configuration
each robtarget will be reached in) as one undo step.

## A work object from 3 points

Path ▸ **Work object from 3 points…** (Ctrl+Shift+W): measure the origin, a
point on the X axis and a point in the XY plane of the fixture — type
them, or jog the robot's TCP onto each and press **Use TCP**. With a backup
open, the work object is declared in the selected routine's module.
## Editing the paths of an opened backup

Everything you can do to a station's paths you can do to a backup's.
Each change is written into the backup's RAPID as a small edit (comments
and untouched lines stay exactly as they were), is one Ctrl+Z, and is
refused, with nothing changed, if the program would stop building.

1. **Pick a path.** Click a routine in the Browser (Program tab), or pick
   it in **Program ▸ Paths**. Its moves are listed as they are written.
   Right-click a routine for Simulate this path, Reverse, Speed or Zone of
   every move, Delete path; right-click a module for New path in this
   module.
2. **Change a move.** Click it (in the list, the Browser or the 3D view).
   Move up / Move down / Remove (Alt+Up, Alt+Down, Delete); MoveJ or MoveL;
   **To** another target (and **Through** for a MoveC's circle point);
   speed and zone; Move robot here. A MoveC switched to MoveL becomes two
   moves through the same targets; **Join with next into MoveC** does the
   reverse.
3. **Add moves.** They go after the selected move, or at the end of the
   path. Choose MoveJ/MoveL, speed, zone, tool and work object (they start
   like the neighbouring move), then **Add move** to any target, or
   **Teach where the robot is** (Ctrl+T / Ctrl+Shift+T): a new robtarget
   with the TCP's position *and* orientation and the robot's
   configuration. With the **Place tool (T)**, click a part: a new target
   square to its surface is added to the selected path. **Add call** calls
   another procedure; **+ Path** adds an empty one.
4. **The whole path.** **Reverse** (Ctrl+Shift+R) runs it the other way:
   each stretch keeps its instruction and speed, each target keeps its
   zone. **Move or turn** all its targets about their centre, in world or
   work-object axes, or select the path alone (click its name) and drag
   it with **Move (W)** or **Rotate (E)**. Targets other paths use too
   move with it; the panel says how many.

5. **Drag and drop in the Program tree.** Drag a **routine** onto another
   routine's name (it calls it at its end) or onto one of its moves (the
   call goes right after it); drag **moves** (the picked ones — Ctrl+click
   picks several, Ctrl+A all of the routine's — or the one under the
   pointer) onto a routine or a move to move them there, holding **Ctrl**
   to copy; drag a **target** onto a routine or a move to add a move to it
   (written like the neighbouring move). A routine lists what it calls
   under its moves. Every drop is one Ctrl+Z.
6. **Copy and paste** moves, routines and targets as RAPID text (Ctrl+C /
   Ctrl+V, or right-click), between routines and modules, from one backup
   to another, or from another program — see *Copy, cut, paste and
   duplicate* above.

Instructions that share a line with other code (a compact `IF`, say) are
listed but not moved or removed here; edit those in the RAPID tab.

**Targets and the robot.** A target is the frame the tool's TCP takes,
exactly as a RAPID robtarget: when the robot moves to a target, its TCP
matches the target's position and its orientation (X on X, Y on Y, Z on
Z). Targets placed on a part have Z pointing into the surface.

## The Code tab: RAPID with IntelliSense

Ribbon ▸ **Code** puts the program's code where the 3D view was. With a
backup open every module of the task has a tab (system modules too); in a
station it is the module **Synchronize to RAPID** wrote (Sync to RAPID is
on this tab as well). The Browser shows each module's outline — routines
and data with their types; click one to go there.

- **Suggestions (IntelliSense)**: type the start of a name, or press
  **Ctrl+Space** (ribbon: **Complete**). First come the names the program
  declares — PROC, FUNC, TRAP and data in *any* module of the task, each
  with its module and line — so a routine written in another module or a
  system module is offered where you call it. Then RAPID's own
  instructions, functions, data types and predefined data (v100, fine,
  tool0, …) with their page in the RobotWare 6 manual. Up/Down chooses,
  **Enter** or **Tab** inserts, **Esc** closes, a click inserts. A routine
  call goes in with its semicolon; MoveL, MoveJ, MoveC, MoveAbsJ,
  WaitTime, Set, Reset and WaitDI come as templates with the first
  argument selected for you to type over.
- **Go to definition** (**F12**): the name at the cursor, in whichever
  module declares it; for a RAPID name the status bar gives its kind and
  manual page.
- **Find** (**Ctrl+F**): not case-sensitive; Enter or **Find next** goes
  on, wrapping at the end.
- **Format**: re-indents the module with OpenStation's RAPID formatter.
- **Check**: builds the edited text for the program's RobotWare without
  applying it; problems are listed under the editor — click one to go to
  its line.

  **Arguments of ABB's own instructions.** When the program's RobotWare
  is a RobotWare 6 release up to 6.16.04, OpenStation checks the
  arguments you give to ABB's instructions and functions against the
  RobotWare 6 instructions manual: how many there are, their order,
  their names, which optional arguments exist, which exclude each other,
  and whether a value may be passed where the instruction changes it.
  `MoveL \ID:=11, p20, v500, fine, tool0;` is reported, because `\ID`
  comes after the target. Each message ends with the manual page, for
  example "syntax p. 466", so you can look the rule up in *Technical
  reference manual - RAPID Instructions, Functions and Data types*
  (3HAC050917-001). For RobotWare 7 and 8, and for RobotWare 6 releases
  newer than 6.16.04, these arguments are not checked, because that
  manual is not the one that describes them. About one builtin in seven
  is not checked either, where the manual's own syntax text is unclear.

  In a station, a text with such an error is not taken: Code ▸ To station
  (and `rapid.write`) says why and the program stays as it was. In an
  opened backup the module text is kept as you wrote it, and Check
  (`program.check`) lists the error with its line until it is corrected.
- **Apply** (backups): writes each changed module into the opened backup,
  one undo step per module; the 3D targets and paths follow. A station's
  code is edited in place, so there is nothing to apply.
- **Run code**: with a backup, applies and runs; in a station, runs the
  code as written.
- **Open module…** / **Save module as…** (Code ▸ Transfer): open a RAPID
  file (`.mod`, `.modx`, `.sys`, `.sysx`, `.prg`; UTF-8, or ISO-8859-1 as
  controllers write it) with a file dialog — in a station it becomes the
  program's code, with a backup it replaces the module shown until you
  Apply it — or save the module shown to a file you choose.
- Copy and paste in the editor work with other programs (Ctrl+C / Ctrl+V).

### From the code to the station (To station)

The station and its code go both ways. **Sync to RAPID** writes the
station's program as code; **To station** (Code ▸ Program, Controller ▸
Synchronize, Program ▸ RAPID ▸ **Synchronize to station**, **Ctrl+Shift+U**)
makes the station match the code — the code on OpenStation's virtual
controller, as you edited it here or opened it from a file. One undo step
takes it all back.

- **Work objects** (`wobjdata` with a fixed user frame, not held by the
  robot) are moved to where the code puts them, or added.
- **Targets** (`robtarget` with values the code writes) are moved, put in
  the work object their moves use, or added. A target the code declares
  but no move uses keeps its work object.
- **The tool** most moves use becomes the robot's tool, with the mass and
  centre of gravity its `tload` writes (`tool0`: no tool).
- **Paths**: every procedure without parameters except `main` becomes a
  path of its MoveJ, MoveL and MoveC to declared targets and its calls of
  the other paths, in written order. `main`'s calls say which paths it
  calls and in what order; if `main` moves the robot itself (or calls a
  path twice), its moves and calls become a path of their own (`MainPath`)
  that `main` calls. Paths the code no longer has are removed.
- **Configurations** the code writes are kept: where the station would
  write another one, the target's configuration is pinned (as the reach
  check's Apply does), so Sync to RAPID writes it back the same.

What a station path cannot hold stays in the code, and the report under
the editor lists it: I/O, waits and other instructions, moves to computed
targets (`Offs(…)`), MoveAbsJ, calls of routines that are not paths, IF and
loops (their moves are taken in written order), work objects held by the
robot. Speed and zone data the code declares itself are taken as the
nearest predefined data (by TCP speed and zone radius, from the
controller's own table) and named there. After To station the code and the
station show as in sync; Sync to RAPID would write the code again from the
station, without what only the code has — the report says so when that is
the case. Code that does not build is refused with its first error and
line; nothing changes then.

With a backup open, the 3D targets and paths come from its modules, so
**To station** applies the edited modules (as **Apply**).

## The Controller tab

Ribbon ▸ **Controller** shows OpenStation's own virtual controller — the
states are OpenStation's, not a real controller's (connecting to one is
not built yet). The tab is the same for a station, an opened backup and a
station file that links one. Every button runs a `controller.*` command;
the Command line shows it, so what a click did can be typed again or put
in a script.

- **RobotWare** — the RobotWare release the station's program is written
  and checked for. Type another version (for example `6.16.03` or `8.3`)
  and press **Enter** or **Apply**: from then on the program is checked
  against that release (one undo step, saved with the station). Under the
  card's rows, three short lines say what OpenStation verifies for that
  version: the language rules, ABB's own instructions and functions, and
  the options. A text that is not a RobotWare version is refused under the
  field. With a controller backup open, the card shows the backup's
  RobotWare as the backup names it, with the same lines, and it cannot be
  changed there. The command line and scripts do the same with
  `station.robotware version=6.16.03`; `station.new robotware=…` sets it
  for a new station.
- **Load** builds the open program (the station's paths, or its code when
  it runs its code as written; the backup's task) and loads it; the
  program pointer is on `main`. **Start** loads it first when nothing is
  loaded or the program changed since, then runs it from the program
  pointer. The robot in the 3D view moves with the run. **Stop** stops it
  where it is; **Start** goes on from there. **Restart** loads the program
  again from the start: its data and signals at their start values,
  motors on.
- **Step into** runs one statement and goes into a called routine; **Step
  over** runs a call in one step; **Step out** runs the rest of the
  routine and stops after its call (not in `main`); **Next move** runs to
  the next move instruction. While stepping, every move ends at its point
  (zones are not flown through).
- **Program pointer**: choose a routine from the list, or **PP to Main**.
- **Mode**: Auto runs at the speed override; Manual runs at 25 % at the
  most (OpenStation's stand-in for reduced speed); Manual 100 % runs at
  the speed override. **Turn motors off** stops a running program; Start
  needs the motors on.
- **Speed override** (the slider, or 25, 50, 75, 100 %): the share of
  their programmed speed the moves run at. It is part of the run: its
  change is a line of the execution log, and it applies to the moves
  planned after it (a chain of fly-by points already planned keeps its
  speed).
- **Pace** (0.1x to 4x, Max): how fast the controller's time runs while
  you watch. It changes nothing in the run: a run at 0.1x and one at Max
  have the same execution log.
- The **State** card shows whether the program runs or why it stopped,
  the **program pointer** (where the program goes on), the **motion
  pointer** (the move the robot makes now; the program runs ahead of the
  robot) and the virtual time.
- **Watch**: type the name of program data and press Enter or Watch, or
  right-click a name in the Code tab and choose Watch. The values are
  RAPID text and follow the run; module data has a value once the program
  has started. A routine's own data can be read while the program is
  stopped in that routine. **Remove** takes a name off.
- **Execution log**: every executed statement and every event of the run
  with its virtual time, the same for a run in the window and in a script.
  **Copy** puts it on the clipboard (the Command line shows the command,
  not the log), **Export…** writes it to a text file, **Hash** shows its
  SHA-256 (two runs with the same log have the same hash). The digest
  stays shown only while the log is the one hashed: after another start,
  a restart or a load, press Hash again.
- When a run ends it becomes the last run: playback, the Run tabs and the
  Simulations manager (as "Controller: main") show it. When another
  station or backup is opened while a program runs, the program is
  stopped and its run is not kept for the new one.
- The ribbon's Controller group shows the controller's state: **Motors**
  and **Mode** (it goes round Auto, Manual, Manual 100 %), **Start** (off
  while a program runs), **Step** (Step into) and **Stop**, which stops a
  running program or pauses a run played back when none runs.
- **Event log**: every status message with the time since the app opened;
  warnings stand out. **Clear log** empties it; **I/O** opens the I/O tab
  (Simulation ▸ I/O) for a station and for an opened backup. After a
  station run, each collision its check found is a line of its own here.

**In the Code tab** a yellow arrow marks the program pointer's line and a
small robot the motion pointer's line, in the module shown. Right-click a
line and choose **Move the program pointer here** to go on from that
statement, or right-click a name and choose **Watch**. No marks are drawn
while the Code tab shows text that is not the loaded program. **Move the
program pointer here** is refused, with a sentence, while the text shown
differs from the open program (text typed and not applied in a backup, or
code edited by hand in a station): apply or synchronize first. When the
text is the open program but the controller holds an older one, the
program is loaded again before the pointer moves (as Start and the steps
do). From the Command line, `controller.pp line=<n>` without `to=` moves
the program pointer into the routine that holds that line (`module=`
names the module when more than one could).

**The Simulation tab's Run card** has a **Speed** slider for a station, as
an opened backup's Run tab has: **Simulate main** (Program ▸ Simulate)
runs at that speed override. A run of one path runs at 100 %.

**Three speeds, three things.** The speed override is part of the run
(the Controller tab's for the controller, the Run tab's for Simulate). The
pace is how fast you watch a run on the controller. The playback rate
(Simulation tab) is how fast a finished run is played back.

## Checking and recording a run (Simulation tab)

- **Simulations** (Simulation tab, station and backup alike): every run.
  - The run **playing**: Play/Pause, **Stop** (back to its start), where
    it is (seconds and a bar).
  - **Earlier runs** (up to six): **Play** one again from where it
    stopped (the one playing waits in the list), **×** removes it,
    **Clear the list**.
  - A backup's runs are **computed** on their own threads, up to three at
    once: each shows its time so far and how many seconds of robot time it
    has simulated, and a **Stop** (the computation ends at its next
    instruction; its result is not kept). A run that finishes while another
    plays waits in the list (the status line says so). The station's
    Simulate runs in the background too (status bar: the robot time so far,
    **Cancel**).
  - **Pause all**, **Resume**, **Stop all** (stops every computation and
    puts the run playing back at its start).
- **Playback from the Command line, scripts and AI clients.**
  `playback.seek t=12.5` (seconds) or `playback.seek at=0.5` (half the run)
  puts the robot where the last run had it then and pauses; `t=` outside
  the run is taken as its start or end. `playback.play` plays the run in
  the 3D view (`rate=2` plays it twice as fast and keeps that speed); it
  needs the window, so a script, the local API or an AI client without the
  window uses `playback.seek`. `playback.pause` stops where it is;
  `playback.rewind` goes back to the start, paused. They work the same for
  a station's run and an opened backup's, change nothing in the station
  and are not undo steps. The Play/Pause button, the slider, the **Go**
  buttons and the Space / Shift+F5 shortcuts send these commands; while
  you drag the slider the robot follows it, and one `playback.seek` is
  recorded where you let go. Without a run, Play/Pause and Rewind say
  "simulate first" in the status bar.
- **Closest approaches** (Simulation ▸ Run, for a station under Last run
  and for an opened backup in its Run tab; the same section in both):
  where the last run came closest to trouble, each with **Go**, which puts
  the robot at that moment of the run. Peak TCP speed, overall and in
  MoveL/MoveC; in MoveL/MoveC, axis 5 nearest 0° (the wrist singularity),
  the wrist centre nearest the axis-1 line (the shoulder singularity) and
  the arm nearest stretched straight or folded flat (the elbow
  singularity); each axis nearest its limit. Under them, **Moves near a
  singularity**: every MoveL/MoveC whose closest approach is under 2°
  (wrist), 50 mm (shoulder) or 2° (elbow), with its closest value. When a
  move stays at its closest distance for a while, the time shown is the
  first moment it gets there. These limits are OpenStation's choice, not ABB's; joint moves are not listed,
  because interpolating the axes passes a singular posture without
  trouble. The run log says the same in one note per move and kind, and
  `motion.singularities` lists the same moves (with limits of your own if
  you give them). A backup edited since its run shows the run as it ran
  and says so; a station run is dropped when the station changes.
- **Where a move slows down.** A linear or circular move runs at its
  programmed speed unless something holds it back on the way: the
  reorientation speed of its speed data, an axis at its speed limit
  (typically near a singularity), a tight corner or small arc, or a sharp
  change in how fast the tool turns. OpenStation slows down only on that
  stretch; the moves before and after keep their speed. When an axis speed
  limit cost a move time, its line in the run log ends with "held back by
  joint speed" and the seconds it cost, for example `MoveL pB: 0.738 s
  (t=2.800 s), fly-by, held back by joint speed +0.48 s`. If every move of
  a chain carries that note, the path passed so close to a singularity (or
  jumped to another arm configuration) that the whole chain had to be
  slowed.

  The speed through corners and small arcs is OpenStation's own model: the
  manuals give no rule for it. A real controller may take a corner faster
  or slower, so treat cycle times through tight corners as estimates.
- **A zone where the path turns straight back.** A zone needs a corner to
  round. Where a move goes straight back along the move before it, there
  is none: OpenStation stops at the edge of the zone and reverses there,
  and the run log says "zone run as a stop point" for that move, for
  example `MoveL p1: 0.477 s (t=0.989 s), zone run as a stop point`. This
  too is OpenStation's own model.
- **Trace** — what stays of the tool's path in the 3D view (here, or Edit
  ▸ Preferences, kept between sessions): **Stays** (the whole run: where
  the tool went bright, the rest dimmed), **Fades** (only the last
  seconds behind the tool, fading out; *Fades after* sets how many), or
  **Until cleared** (where the tool went stays, run after run, until you
  click **Clear trace**). **Clear trace** removes what is drawn; the trace
  starts again from where the tool is.
- **Collisions**: after a run, press **Collisions** (Simulation ribbon,
  Check group, or the Check card in the Simulation tab; in an opened
  backup, the card in the Run tab). OpenStation checks, in the background,
  the robot's base, links and tool against each other and against every
  visible part, fixture and obstacle, all the way between the run's
  positions. The status bar shows its progress; **Cancel** there stops it
  and keeps what it found up to that moment. Each row names the two
  bodies, the time the contact begins and, when it ends, "until ... s";
  **Show** moves the playback to that moment.
  - The shapes checked are the drawn ones (OpenStation's approximations,
    not ABB CAD).
  - **Which tool is checked.** A mounted tool is checked as it is drawn,
    up to 5 mm short of its TCP (`tip=` changes the 5 mm). A station's
    robot without a tool has no tool body: its TCP is the flange, so its
    base and links are checked and nothing beyond the flange, and the
    last 5 mm before the flange's face are left out as a tool's tip would
    be (a `tip=` so large that nothing of the last link would be left is
    refused). There `bodies=tool` or `tool0` is refused with the reason,
    and the Collision matrix has no Tool row; mount a tool in the Robot
    tab's Tool section to check one. In an opened backup (and a station
    file that links one) with no tool mounted, a thin 50 mm stub on the
    flange stands for the tool the backup's moves name, since the check
    does not read their `tooldata`; the Collisions card says so.
  - In a backup the station's mounted tool is checked, not the tooldata
    each move names, and the robot stands where the station places it.
  - Hidden objects are not checked. Pairs next to each other on the arm,
    and robot pairs whose shapes touch at the all-zero pose, are left out.
  - The button runs `collision.check`, so the Command line shows the
    command and, when the check is done, what it found.
- **Collision commands.** In the Command line (or a script, or `--exec`;
  AI applications can call them too):
  - `collision.check` checks the last run, as the button does.
    `collision.check what=pose` checks the robot where it stands now (no
    run needed). `clearance=5` also lists pairs closer than 5 mm as near
    misses; `tip=10` leaves the tool's last 10 mm before the TCP out (5 by
    default); `bodies=tool,IRB4600_link6` looks only at pairs with one of
    those bodies. In the window every check runs in the background with
    its progress and **Cancel**, wherever it comes from (the button, a
    typed line, the local API, an AI application).
  - `collision.matrix` lists the pairs that are not checked, with the
    reason (next to each other on the arm, touching at the all-zero pose,
    turned off by you). `collision.matrix a=tTool b=Fence on=false` stops
    checking the tool against the Fence; `a=links b=parts on=false` does
    it for every link and every part at once (one undo step). Without
    `b=`, every pair among the bodies of `a=` is set.
    `collision.matrix reset=true` puts every pair back to its default;
    `collision.matrix clearance=5` makes 5 mm the station's near-miss
    distance for every check. The pairs and the clearance are saved with
    the station (such a station is saved as station format 6; an older
    OpenStation refuses that file with "station format version 6 is not
    supported by this build" rather than dropping the settings).
  - Bodies are named as the station names them: the robot's base
    (`IRB4600`), its links (`IRB4600_link1` to `IRB4600_link6`), the tool
    by its name (`tool0` for the stub of an opened backup with no tool
    mounted; a station robot without a tool has no tool body) and every
    visible part,
    fixture and obstacle (a STEP assembly's parts each by their own name).
    The groups `robot` (base and links), `links`, `tool` and `parts`, a
    pattern such as `IRB4600_link*`, `@sel` (what is selected) and `@all`
    name several at once; a part whose name is exactly one of the group
    words is that part.
  - A hidden part is not checked: naming it is refused with the way to
    show it. So is a part that hangs under one of the robot's links or its
    tool (it moves with the arm) and a part without a shape (no mesh); the
    groups and patterns leave such parts out. A body with itself, two
    parts, and the robot's base with a part are never checked, whatever
    the matrix says.
- **After every run.** When a station's program has run, its collision
  check follows by itself in the background (the status bar shows
  "Collision check" with **Cancel**). A run that stops on a program error
  is checked too, up to where it stopped (the robot moved until then), and
  the error message ends with what the check found; a run started while
  another check is running is checked when that one ends, and a run asked
  for with `collisions=false` is not checked, nor is an earlier run whose
  check was still waiting. The Collisions card lists what it found, the
  Controller tab's event log gets one line per collision, and the status
  bar says so when there is one. Type `simulate collisions=false` to run
  without the check. An opened backup's runs are checked when you click
  **Collisions**. The demo station's robot has no tool, so its run is
  checked without one (see "Which tool is checked") and reports no
  collision.
- **Seeing a contact.** Play the run, or click **Show** beside a row of the
  card: while the moment shown is inside a contact, both bodies are tinted
  red, a cross marks where they touch and a label names them ("Collision:
  tTool - Wall"). The red is the "Collisions" colour of View ▸ Lines
  (Preferences ▸ 3D view ▸ 3D lines), so it changes with the colour set you choose.
- **Live highlight.** Tick "Live highlight" in the Collisions card (or type
  `collision.live on=true`): while you jog the robot or a run plays, where
  the robot stands is checked in the background and bodies in contact are
  tinted and labelled the same way. It looks for contacts only (no near
  misses), with the tool's last 5 mm before the TCP left out, and it writes
  nothing to the event log. The setting is kept with your preferences;
  `collision.live` alone says whether it is on.
- **The collision matrix.** Simulation ▸ Collision matrix (or **Collision
  matrix** in the card) opens a grid of the robot's base (1), its links,
  its tool and each part the check holds. A ticked box is a pair the check
  looks at; untick it to leave the pair out. Hover a box to see why a pair
  is not checked. Click a body's name (or its number above a column) to
  turn all of its pairs off, or back on when none is checked. **Reset to
  defaults** puts every pair back. A body with itself, two parts, and the
  robot's base with a part are never checked (shown as "-"). Each click is
  one undo step and is saved with the station; the Command line shows the
  `collision.matrix` command it ran.
- **Several bodies at once.** Select several parts (or the robot's links
  and tool) in a tree, right-click one of them and choose "Collisions:
  ignore between these" or "Collisions: check between these".
- **Measure** (D, Geometry ▸ Measure, right-click ▸ Measure): distances,
  chains, angles, holes, points, frames and clearances in any frame and
  unit — see [Measuring](#measuring-d).
- **Save view image**: the 3D view as a PNG, where a Save dialog says
  (your Pictures folder to start with).
- **Export geometry** (File menu, Geometry ▸ Create ▸ Export STL/OBJ):
  the selected part — or, with nothing selected, every visible part,
  fixture and obstacle — as a binary **STL** or an **OBJ** file, in world
  coordinates and millimetres, for other programs. The meshes are written
  (exact CAD edges are not).

### Simulated I/O

A run on the virtual controller needs to know the cell around the robot:
which signals exist and how the cell answers the program's outputs.
OpenStation keeps this with the station (it is saved in the `.ostation`
file) and every run uses it, in the window and without one.

#### The I/O tab

**Simulation ▸ I/O** (or the Controller tab's **I/O** button) shows the
simulated I/O of what is open, a station or a backup, in the same layout.
Each button runs the `io.*` command named below, so it is one undo step and
appears in the Command line.

- **Signals.** One row per signal: its type, the value it starts with (*set
  here* when you changed a backup signal's start value), its value at the
  playback time (*answered* when the automatic answer supplied it), where it
  comes from (*EIO.cfg* with its device, or *station*), which instructions
  use it, and *problem* (hover for the sentence). Problems are also listed
  in full above the table; in a backup, **Show** opens the line that uses
  the signal in the RAPID tab. In a narrow panel the table scrolls
  sideways.
- Tick signals to act on all of them together: **Set start value**
  (`io.signal.edit initial=`), **Change type** (`io.signal.edit type=`; not
  for EIO.cfg signals), for the station's own analog signals **Set limits**
  (`io.signal.edit min= max=`), for its group signals **Set width**
  (`io.signal.edit bits=`), and **Delete signals** (`io.signal.delete`; not
  for EIO.cfg signals). When scripted inputs use a signal you delete, the
  tab says so and offers **Delete with their scripted inputs**
  (`rules=true`).
- **Add**: type one or more names (comma-separated), choose the type,
  optionally the start value (and limits for analog signals, the width for
  group signals), then **Add signals** or Enter (`io.signal.add`).
- **Scripted inputs.** The list with their numbers; tick and **Delete
  selected inputs** (`io.rule.delete`). "At [t] s set [signal] to [v]",
  then **Add timed input** or Enter (`io.at`). "When [signal] becomes [v],
  [s] s later set [signal] to [v]", every time, only the n-th time or from
  the n-th time on, then **Add reaction** (`io.react`). The **…** list
  beside a signal field fills in a known name.
- **Automatic answer.** The check box turns it on or off (`io.answer s=` /
  `io.answer off=true`); type seconds and press Enter or **Apply**. This is
  the only place it is changed; the Run tab shows it, with **Change in
  I/O** to come here.
- **Last run.** Every signal change of the last run in time order, with
  where it came from (the program, a scripted input, the automatic answer,
  a pulse, a delayed SetDO). Among them: each trap routine that ran, when
  it started and when it returned; each interrupt that had to wait in the
  queue, because interrupts were disabled (IDisable) or a trap routine was
  running, at the time it came (its trap routine runs later, where the
  queue is emptied); and each interrupt that was ignored because its
  interrupt slept (ISleep). A line above the list counts the signal
  changes and trap routines, and, when there were any, the interrupts that
  waited and those ignored. `io.trace` in the Command line or a script
  gives the same lines.

#### The same from the Command line

The commands below work in the Command line, scripts, MCP and the local
API, the same for a station and an opened backup.

**Signals.** `io.signals` lists them: type, the value each starts with,
where it comes from, which instructions use it, and any problem.
`io.signals problems=true` lists only the problems: a signal the program
uses that is not listed, an instruction on a signal of another type
(`WaitDI` on an output, for example), or a scripted input the next run
would refuse (one that sets a signal whose type was changed to an output,
for example).

- A station's signals are its own list: `io.signal.add names=doTorch,doLamp
  type=do`, `io.signal.add names=diArcOk type=di initial=0`. Types: `di`,
  `do`, `ai`, `ao`, `gi`, `go`; analog signals take `min=` and `max=`, group
  signals `bits=` (1 to 32, default 23). Once a station has a list, it is
  the whole set: a program that names another signal does not run. A
  station without a list takes every name as a digital signal starting at
  0.
- An opened backup's signals are the ones in its `SYSPAR/EIO.cfg`, with
  their types. Their type is the backup's; `io.signal.edit names=doBeacon
  initial=1` sets only the value one starts with in OpenStation's runs
  (EIO.cfg is not changed). You can add signals to them with
  `io.signal.add`. A name in neither is taken as a digital signal starting
  at 0, with a note in the run's log. Because a backup's runs carry its
  EIO.cfg types, a program that writes an input, or uses a signal of
  another type than the instruction takes, stops with the virtual
  controller's error; `io.signals problems=true` names such signals
  beforehand.
- `io.signal.edit names=do* initial=0` and `io.signal.delete
  names=doA,doB` act on every listed signal (names, `*` patterns, `@all`)
  in one undo step. Deleting a signal a scripted input uses asks for
  `rules=true`, which deletes those inputs too.

**Scripted inputs** set inputs, never outputs (outputs are the program's):

- `io.at t=2 signal=diReady value=1`: at 2 s from the run's start.
- `io.react when=doTorch becomes=1 after=0.2 signal=diArcOk value=1`: 0.2 s
  after doTorch changes to 1. `nth=3` answers only the 3rd time, `from=2`
  from the 2nd time on: a way to make one attempt fail and test the error
  handler.
- `io.rules` lists them with their numbers; `io.rule.delete ids=1,3`
  removes them.

**Automatic answer.** `io.answer s=0.5` answers a wait on a signal that no
scripted input sets after 0.5 s (marked as a simulated input in the
trace); `io.answer off=true` turns it off, and such a wait then ends the
run. A station has it off by default; a backup has it at 0.5 s.

**The last run.** `io.trace` lists every signal change of the last run in
time order with where it came from (`program`, `delayed`, `pulse`, `rule
<n>`, `answer`), the trap routines that ran, and the interrupts that
waited in the queue or were ignored while asleep, with their count in the
message; `io.value signal=diArcOk t=1.8` gives a signal's value at a time
of the run.

Every change above is one undo step and applies from the next run.

## The reach and configuration check

Every simulation also checks, move by move, whether the robot can reach
the program and follow it in the configurations it is written with — the
station's `main` (or the path you simulate), or with a backup open every
routine the run goes through. **Reach check** (Home ▸ Program, Simulation
▸ Check) runs it on its own. The result is a card in the Simulation panel
(station) or the Run tab (backup):

- **Reached as planned**: a joint move goes to the configuration nearest
  where the robot is — the previous target's arm configuration when the
  target can be reached in it; a linear or circular move is followed in
  small steps (5 mm, 2°).
- **Earlier configuration**: the previous target's arm configuration does
  not reach it, so the configuration of an earlier target is used.
- **Arm turns over** (shown for information): a joint move reaches it in
  another arm configuration (cfx) than the previous target.
- **Needs a configuration**: a linear move cannot be followed as
  programmed — it leaves the reach, needs the arm or wrist to turn over,
  or would change cfx, which the controller refuses on linear moves
  (ConfL\On, the default: on a 6-axis robot axes 1, 4 and 6 must not turn
  more than 180° and cfx must not change). Every configuration where the
  linear stretch starts (its MoveJ target) is tried for the whole
  stretch, and the one nearest to where the robot was is suggested, with
  the others. Point at a target's **Give …** button to see the robot,
  see-through, standing at it that way. **Apply** (one target) or **Apply N suggested
  configurations** gives the targets those configurations: the RAPID is
  written with them and the simulation goes to them (one undo step).
- **Out of reach**: no configuration reaches the target. When turning the
  tool about its axis reaches it, the card says by how much (**Optimize**
  opens the optimizer); otherwise move the target or the robot.

Click a row's name to select its target. The RAPID OpenStation writes uses
the configuration each target is reached in when the program is walked
from the home position (or the one you applied), so the written program
and the check agree. With a backup open the card lists, per routine,
targets reached in another configuration than written and moves that
leave the reach; **Write N suggested configurations** writes the
pre-selected ones into the robtargets (as Auto-configure does).

## Themes and keyboard shortcuts

The **View** tab shows the three themes — **Dark**, **Light** and **High
contrast** — as small pictures; click one. Next to them: the **accent
colour**, the interface **size** (Larger, Smaller, back to 100 %), the
**Browser** and **Properties** panels, and the 3D view's background
(**Gradient** or **Plain**). The theme button at the right end of the menu
row (or Ctrl+Shift+L) switches to the next theme; **Preferences…**
(Ctrl+,) has the same settings on its Appearance page. Preferences lists its
pages on the left (Appearance, 3D view, Mouse and keyboard, Measuring,
Automation, AI providers, Skills and memory, AI applications, Developer) under
a search box that finds a page by the names of its settings; each page shows
its settings in groups, and every change is saved at once. **Help ▸ Keyboard
shortcuts** (F1) lists every
command; **Change** a command's keys by pressing new ones (Esc cancels,
Backspace leaves it without keys); a key another command had moves to
the new one and the status line says so; **Reset** / **Reset all** bring
the defaults back. Your choices are kept for your user account.
## Setting up and running (one command)

From the checkout, run the launcher for your system. The first run checks the
build prerequisites, offers to install whatever is missing (it asks before
each install and never accepts a license for you), builds OpenStation, and
starts it. Later runs just rebuild what changed and start the app. The app
is started from an **optimized** build: it runs 7–10 times faster than the
debug build at everything (the first optimized build takes a few minutes,
later ones under a minute). `--perf-log file` (after `--`) writes the
frames slower than 12 ms with their slowest parts, to find what is slow.

**Moving OpenStation to another computer:** every successful build also
writes `dist/OpenStation-transfer.zip` — the sources, the launchers, the
docs and scripts, and (when the optimized program has been built) the
ready Windows program `bin/windows-x64/openstation-app.exe`, with
`TRANSFER.md` inside saying how to run it. Copy that one file. On a 64-bit
Windows 10/11 PC run the program directly (nothing to install: its C
runtime is built in) or double-click `openstation.cmd` to build there; on
Linux or macOS unzip it and run `sh openstation.sh` (the first build
downloads the Rust libraries unless the archive was made with
`pack --offline-sources`). Your private files and build output are never
put in it. `OPENSTATION_NO_PACK=1` turns the automatic packing off.

| System | Command |
|---|---|
| Windows | double-click `openstation.cmd`, or run `openstation.cmd` in a terminal |
| Linux, macOS | `./openstation.sh` |

Both launchers take the same commands:

| Command | What it does |
|---|---|
| *(none)* | set up whatever is missing, build the **optimized** app, start it (`--debug`: the quick-to-compile, slow-to-run build) |
| `setup` | install and verify the prerequisites only (`--dry-run` shows the plan and changes nothing) |
| `run` | build (optimized) and start; arguments after `--` go to the app, e.g. `run -- --demo-sim 0.75` |
| `build` | build the app (`--release` for an optimized build) |
| `test` | run the tests (`test -p kine` for one crate) |
| `check` | the full gate: formatting, clippy with warnings as errors, all tests |
| `smoke` | start the app, save one screenshot, exit |
| `doctor` | report what is installed; changes nothing |
| `perf` | build the optimized app and run the 3D view's performance check with a generated torus of about a million triangles, indexed and unindexed (see below) |
| `pack` | build the optimized app, with the git commit in its version line, and put the sources, launchers, docs and that program into `dist/OpenStation-transfer.zip` (`.tar.gz` from `openstation.sh`) for another computer. Close an OpenStation started from the optimized build first; if the build fails, `pack` still writes the archive, with the sources only. After every other successful build the archive is refreshed without building again; its program then names no commit. `--offline-sources` adds every Rust library (~470 MB) so it builds without internet |

**The performance check (`perf`).** `perf` builds the optimized program
and runs the check twice, with an indexed and an unindexed torus of about a
million triangles: each run writes the model to the temporary folder,
imports it as File ▸ Import does, turns the view in every display mode with
vsync off, prints the load time, the figures per mode and the graphics
adapter, and ends with PASS or FAIL (the budgets: load under 5 s, the
95th-percentile frame interval at most 16.7 ms in every mode, and an
empty-scene floor that is not at a display refresh period). Each run then
opens three generated stations as File ▸ Open does (the demo station, the
demo station linked to the synthetic sample backup, and the demo station
with the torus, at most a million triangles) and prints a line for each:
its load time until every part is drawn, its phases, and pass or miss
against the station budget of 1 s. A station over 1 s is reported and does
not change PASS or FAIL above; the run fails only when a station could not
be opened. Extra arguments go to the program, e.g. `openstation.cmd perf
-- --triangles 200000`. Close OpenStation first if it runs from the same
build folder. The figures mean something only on a real GPU on an
otherwise quiet computer.

What `setup` needs and how it gets it:

- **Rust** — installed per user through [rustup](https://rustup.rs) when
  missing; the toolchain pinned in `rust-toolchain.toml` (with clippy and
  rustfmt) is added explicitly.
- **Windows linker** — OpenStation builds for the MSVC target. `setup`
  offers two routes and asks which one you want (`--linker vs` or
  `--linker xwin` answers in advance):
  1. *Visual Studio 2022 Build Tools* with the C++ workload, installed by
     winget — the standard route; needs administrator approval.
  2. *No-admin kit* — the linker that ships with Rust plus Microsoft's C
     runtime and Windows SDK libraries fetched by the open-source tool
     [xwin](https://github.com/Jake-Shadle/xwin) into your user profile
     (about 620 MB). The libraries are Microsoft software: `setup` shows
     the license link and continues only after you type `accept` (or pass
     `--accept-microsoft-license`).
- **Linux** — a C toolchain and the X11/Wayland, xkbcommon and Vulkan
  run-time libraries, installed through apt, dnf or pacman after showing
  the exact `sudo` command.
- **macOS** — Apple's Command Line Tools (`xcode-select --install`).

`setup` proves the result by compiling and linking a tiny test program, so a
broken toolchain is reported in seconds rather than at the end of the first
long build. `doctor` runs the same checks read-only.

The app starts in `Documents/OpenStation` (override with the
`OPENSTATION_WORKDIR` environment variable): stations you save and packages
you export land there, not in the source checkout. On Windows, a checkout
inside OneDrive builds into `%LOCALAPPDATA%\openstation-target` so the sync
client does not churn through build output (`CARGO_TARGET_DIR` overrides).

**Files put back with older dates.** Cargo decides what to compile again by
file dates. Source files that come back with dates older than the last
build (unzipped from an archive, restored from OneDrive or a backup, copied
with their dates) look unchanged to it, and the build keeps the old
compiled code: it then fails on names the old code lacks, for example
``could not find `curves` in `station_model` ``, or runs the old code. The
Windows launcher guards against this. After every build it records a
fingerprint (SHA-256) of each file under `crates\` in the build folder, and
before the next build it compiles again every package with a file whose
content changed while its date did not, saying so:

    [openstation] warning: 1 source file(s) changed since the last build but carry an older date (crates\station-model\src\lib.rs), ... so it is compiled again for: station-model.

That costs a minute or so of compiling; nothing else needs doing.
`openstation.cmd doctor` lists such files without changing anything (row
`sources`). The Linux/macOS script has no such guard yet: there, after
restoring files with old dates, run `cargo clean -p <package>` (or
`cargo clean`) once.

Verification status: the Windows launcher is exercised end to end (doctor,
dry-run setup, build, smoke, tests, the full gate), and so is its guard for
files put back with older dates. The download-and-install
branches (rustup, winget, a fresh xwin fetch) and the Linux/macOS script on
real machines are not yet verified — see `docs/progress.md`.

## Building by hand

Prerequisites: [Rust](https://rustup.rs) (stable; the toolchain is pinned in
`rust-toolchain.toml`), Git, and on Windows a working MSVC linker (see
above).

```sh
git clone <repository-url>
cd openstation
cargo build --workspace     # Windows: add --target x86_64-pc-windows-msvc
cargo test --workspace      # Windows: add --target x86_64-pc-windows-msvc
```

Expected: a clean build and all tests passing. If either fails on a supported
platform, that is a bug — please report it with the full output.

**Checking that the code compiles for Linux and macOS from Windows.** You
can find most Linux or macOS compile errors before you push, without a Mac
or a Linux machine. Install the two standard libraries once (a one-time
download): `rustup target add x86_64-unknown-linux-gnu aarch64-apple-darwin`.
Then run, in a build folder of its own (outside a synced folder):

```
cargo clippy --workspace --all-targets --locked --offline --target x86_64-unknown-linux-gnu -- -D warnings
cargo clippy --workspace --all-targets --locked --offline --target aarch64-apple-darwin -- -D warnings
```

If cargo reports a missing crate for one of these targets, run `cargo fetch
--locked --target <target>` once and repeat. This only checks the code:
nothing is linked or run for the other system, so tests on Linux and macOS
still run in CI (the `check` job on `ubuntu-latest` and `macos-latest`).
The launchers get an `xcheck` command for this later.

How to run the project's other checks (parse speed, coverage, the fuzz
engine, the RAPID fuzzer) is in `docs/testing.md`, "Running the checks".

**Building for Windows without Microsoft's libraries (experimental).** The
normal Windows build (`x86_64-pc-windows-msvc`) links Microsoft's C runtime
and Windows SDK libraries into the program. OpenStation also builds for
`x86_64-pc-windows-gnullvm`, which uses the MinGW-w64 runtime and LLVM's
unwinder instead, and the C runtime that Windows 10 and 11 already contain.
The launchers do not use this target yet. To try it:

1. `rustup target add x86_64-pc-windows-gnullvm`
2. Download the llvm-mingw tool chain (the `ucrt-x86_64.zip` archive of a
   release at https://github.com/mstorsjo/llvm-mingw/releases), check its
   SHA-256 against the one GitHub publishes for the release file, and unpack
   it into a folder of its own. Do not add it to PATH.
3. Tell cargo where its linker is: set
   `CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_LINKER` to
   `<that folder>\bin\x86_64-w64-mingw32-clang.exe`, or put the same path
   under `[target.x86_64-pc-windows-gnullvm]` as `linker` in your own
   `~/.cargo/config.toml`.
4. `cargo fetch --locked --target x86_64-pc-windows-gnullvm` once, then
   `cargo build --release --target x86_64-pc-windows-gnullvm` and
   `cargo test --workspace --target x86_64-pc-windows-gnullvm`.

The program is `target\x86_64-pc-windows-gnullvm\release\openstation-app.exe`.
It needs nothing installed beside it: the C runtime it uses is part of
Windows 10 and 11. So far it has been run on one Windows 11 PC only; Windows
10 has not been tried. A debug build of
this target is large (more than 200 MB), because its debug information is
inside the program file.

## Running the application

```sh
cargo run -p openstation-app     # Windows: add --target x86_64-pc-windows-msvc
```

Opens the OpenStation window on the demo station. Close it from the
window's close button. Useful flags:

- `--version` — print the version line (`openstation 0.0.1 (dev)`, or
  the commit for a program `pack` built) and exit.
- `--crash-test` — stop the window on purpose on its first frame, to
  check that a crash report is written (see "Getting help: diagnostics").
- `--smoke` — open the window, render two frames, close automatically, and
  print `smoke: window opened and closed cleanly` (used by CI).
- `--smoke-shot <file.png>` — like `--smoke`, but save a screenshot of the
  last frame first (headless visual verification).
- `--demo-mode <shaded|shaded-edges|wireframe|points|bbox>` — start with
  that global display override (used with `--smoke-shot` to verify each
  draw path).
- `--open <backup folder | file.tar | file.ostation>` — open it at
  startup.
- `--sample-cell` — open the made-up sample backup at startup (what
  File → **Sample cell** opens).
- `--demo-sim [fraction]` — simulate at startup (the opened backup's
  entry routine, or the demo program) and park playback at that fraction
  of the cycle (default 0.6).
- `--select <name>` — select a target of the opened backup (its
  editor opens), or else a station target or part by name; for
  screenshots.
- `--speed-colors` — start with the TCP trace colored by speed; for
  screenshots.
- `--warm-start` — runs of the opened backup start where a cycle ends
  (the Run tab's **Start from**).
- `--tab <properties|run|rapid|io|export|robot>` — open that tab of the
  panels, for a station as for a backup (`export` is a backup's only); for
  screenshots.
- `--tool <select|move|rotate|scale|place>` — start with that tool.
- `--shortcuts` — open the keyboard-shortcuts window; for screenshots.
- `--demo-drag` — with `--select`, `--tool` and `--smoke-shot`: drag the
  selection's handle with scripted mouse events before the screenshot,
  to check the mouse path without a person at the mouse.

**Windows: OpenStation and the terminal.** The Windows program (the
optimized build the launcher starts and packs) opens no console window of
its own. When you start it from a terminal (cmd.exe or PowerShell) with a
flag that prints something (`--version`, `--exec`, `--script`,
`--serve`), it prints into that terminal. cmd.exe waits for it in a batch
file and in `cmd /c`. PowerShell does not wait for a program without a
console: the prompt comes back at once and the program's lines appear
after it (press Enter for a fresh prompt), and PowerShell does not set
`$LASTEXITCODE`. cmd.exe's interactive prompt is expected to behave like
PowerShell here, but that has not been checked yet. To wait for
the program and get its exit code in PowerShell, send its output through
a pipe, for example `openstation-app --exec "help" | Out-Host` or `$v =
openstation-app --version | Out-String`, or use `Start-Process -Wait
-NoNewWindow`. Output redirected to a file or a pipe is always complete,
and AI applications that start `openstation-app --mcp` are not affected.
A debug build keeps its console window. The window, the taskbar and
Alt+Tab show OpenStation's own icon (the program file itself still shows
Windows' generic program icon in Explorer).

Requirements: a GPU (or software renderer) reachable by Vulkan, DirectX 12, or
Metal. On Linux without a display, run under `xvfb-run` with
`mesa-vulkan-drivers` installed.

Known issue: built for the Windows **GNU** target
(`x86_64-pc-windows-gnu`), wgpu-linked binaries currently crash at startup —
always build for `x86_64-pc-windows-msvc` on Windows (the launcher does; a
GNU-hosted Rust toolchain is fine as long as the target is MSVC).
