# SC-M2-14 — Mesh parts import (STL, OBJ, glTF) and take display modes

**Milestone:** M2 (scope "Mesh import: glTF 2.0 primary; STL and OBJ supported"; the roadmap's "Still unmapped" mesh-import scenario)
**Automation:** `sc_m2_14_mesh_parts_import_in_millimetres_z_up` in `crates/openstation-app/tests/e2e_scenarios.rs`: the engine's `import` and `display.set` commands (what the File menu's Import, drag-drop, the Command line and every client run), then the `automation_api::AutomationHook` trait (`Probe::EntityList`, `EntityPose`, `Display`). Reader-level unit tests stay in `station-model` (`import::tests::stl_ascii_imports_with_shared_vertices`, `obj_quads_are_triangulated`, `gltf_units_and_up_axis_convert_to_station_frame`, `malformed_and_empty_inputs_are_errors_not_panics`).
**Tags:** M2 import display

## User goal
Bring parts from other tools into the station as STL, OBJ or glTF files, get them at the right size and the right way up, and change how they are drawn like any other part. A file that cannot be read says which file and why.

## Samples
Three small files written by hand for this scenario (no third-party or private file), committed in `e2e/samples/`:

| File | Content | Part name |
|---|---|---|
| `cube_stl.stl` | ASCII STL, 12 facets, a cube from (0,0,0) to (100,100,100) | `cube_stl` |
| `cube_obj.obj` | Wavefront OBJ, 8 vertices, 6 quad faces, the same cube | `cube_obj` |
| `tri_gltf.gltf` | glTF 2.0 JSON, one triangle (0,0,0), (1,0,0), (0,0,-1) in a buffer embedded as a data URI, under a node translated 1 m along +Y | `tri_gltf` |

A part is named after its file's stem, so the stems are all different (two `cube.*` files would give two parts with one name, and `display.set objects=cube` would be ambiguous). Underscores keep the names plain words for the command line.

## Scenario
```
SCENARIO SC-M2-14: Mesh parts import (STL, OBJ, glTF) and take display modes
  GIVEN  the demo station
  WHEN   import path=<each sample>; display.set objects=cube_stl,cube_obj,tri_gltf mode=wireframe
  THEN   EntityList has the three part names; STL and OBJ bounds are
         0..100 mm on each axis (no unit conversion, import.rs defaults);
         the glTF triangle's vertices are (0,0,1000), (1000,0,1000),
         (0,1000,1000) mm within 1e-3 (Fact 4); each part reports
         Shaded by default and Wireframe after the command; a bad file is
         an actionable error naming it
  TAGS:  M2 import display
```

The test also checks:
- each `import` answers `imported <name> (<n> triangles, 0 exact circles)` (12, 12 and 1 triangles) and is one undo step;
- each part sits at the identity pose (`EntityPose`), so its mesh coordinates are world millimetres;
- the one `display.set` for the three parts is one undo step, and the demo Table's display is unchanged;
- a malformed STL (`broken_part.stl`, the bytes `garbage`) and a missing OBJ are each refused with `Import of <path> failed: <reason>` (`invalid Stl file: ...`, `cannot read the file: ...`), the same sentence the window shows; nothing is added and nothing goes on the undo list.

## Expected numbers and where they come from
- **STL and OBJ** carry no unit and no up axis. OpenStation reads both as millimetres, Z up, unscaled (`station_model::import::ImportOptions::defaults_for`, an OpenStation default documented in that module). So both cubes span 0..100 mm on X, Y and Z. The corners are whole numbers, exact in `f32`, and are compared bit for bit.
- **glTF** fixes its axes and units: "glTF uses a right-handed coordinate system. glTF defines +Y as up, +Z as forward, and -X as right" and "The units for all linear distances are meters." (glTF 2.0 specification, section 3.4 "Coordinate System and Units", https://registry.khronos.org/glTF/specs/2.0/glTF-2.0.html). The importer scales by 1000 and turns +Y up into +Z up ((x, y, z) to (x, -z, y)): the node's 1 m along +Y becomes 1000 mm along station +Z, and glTF -Z becomes station +Y. Embedded buffers as data URIs are allowed by section 2.4 ("MAY also be embedded directly in JSON using Data URI"). The arithmetic is `f32`, so the vertices are compared within 1e-3 mm, and as a set (not by index).

## What this scenario proves, and what it does not
- It proves the engine command path end to end for the three mesh formats with their default conventions, and that imported parts take display modes like the demo's parts.
- It does not cover the window's own import (File ▸ Import and drag-drop read the file on a background thread and call the same `AppState::add_read_part`); that path shares the reader and the naming, and its error sentence is the same text (`Text::StatusImportFailed`).
- It does not cover import options other than the defaults (units or up axis overridden at import), binary STL, `.glb`, or glTF files with external `.bin` buffers; the reader unit tests in `station-model` cover binary STL and the malformed inputs.
