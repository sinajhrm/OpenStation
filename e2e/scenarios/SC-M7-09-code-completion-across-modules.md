# SC-M7-09

```
SCENARIO SC-M7-09: The Code tab suggests routines from other modules
  GIVEN  the synthetic sample backup loaded through the hook (load_station)
         and the Code tab's index over its three modules
         (codeassist::CodeIndex::build)
  WHEN   "To" is typed in MainModule; go to definition is asked for
         "seam_1"; both suggestions are inserted into main and applied
         (AppState::edit_backup + ImportedCell::set_module_text)
  THEN   TorchOn and TorchOff (PROCs in Service.sys) are offered first,
         the manual's tooldata after them; the definition is Seams.mod
         line 7, at the name; the edit builds clean and main runs; the
         export changes MainModule only, reopens, builds and runs; one
         undo returns to the backup as imported
  TAGS:  M7 code intellisense completion definition cross-module export undo
```

Automation: `crates/openstation-app/tests/e2e_scenarios.rs::sc_m7_09_code_completion_offers_routines_from_other_modules`.

UI: ribbon ▸ Code. Typing a word (or Ctrl+Space / Complete) opens the
list under the cursor; Enter or Tab inserts, Up/Down chooses, Esc closes.
F12 / Go to definition jumps to the declaration in whichever module holds
it. Check builds the edited text without applying; Apply writes each
changed module as one undo step. Screenshot-verified with
`--sample-cell --ribbon code --demo-menu complete`.

Builtin names and manual pages come from rapid-core's RobotWare 6
catalogue (`target::rw6_catalog`). **[UNVERIFIED] in CI**.