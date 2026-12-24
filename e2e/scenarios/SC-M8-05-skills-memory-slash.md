# SC-M8-05 — Skills, memory and slash commands in the assistant

**Milestone:** M8 stage 5 ("Skills, memory, subagents, hooks, the MCP client, slash commands, and chat history (search, fork, export), each with tests.")

This scenario has three parts. The **skills** part (package M8-5a1) and the **memory** part (package M8-5a2) are built. The **slash commands** part (M8-5a3) is added by that package.

**Automation (skills):**
- `crates/openstation-app/tests/assistant_extras.rs` (scripted provider, Anthropic's documented stream shapes, no network; settings, profile and home in temp folders of the test's own):
  - `sc_m8_05_a_skill_of_yours_is_offered_loaded_and_listed` — GIVEN a skill of the user's, "how-we-program-plates", in a temp profile's `skills` folder and another assistant's skill in a temp home's `.agents/skills`, WHEN the user asks to program the plate, THEN the request's `skill` tool offers `how-we-program-plates` in its name list and its description in the tool's catalog (the system prompt is the same in both requests), not `other-skill`; the scripted model calls `skill name=how-we-program-plates`; the result starts with `<skill_content name="how-we-program-plates">`, holds the skill's instructions, says where its files are without naming the folder on this computer; the chat shows the tool row; `ai.skill.list` lists it as `yours`, `on`. After `ai.skill.reload others=true` the other skill is listed as `other assistants (.agents/skills)` and offered to a new chat.
  - `the_model_loads_a_skill_once_and_it_survives_compaction` — the model loads `openstation-plate`, then asks for it again: the second answer says it is loaded already and sends nothing again; after a forced compaction the next request's summary holds the skill's content word for word, under "Kept word for word through the summary", apart from the user's pins.
  - `sc_m8_05_the_window_shows_the_skill_row_the_list_and_slash_use` (the real window driven frame by frame, no GPU): the `aiskills` scene draws the `+ skill  <skill_content …` tool row in the Assistant panel and Preferences, AI, Skills lists the five built-in skills (`openstation-plate  built in  on  Program a plate …`); `/openstation-reach Path_10` typed in the panel's input runs `ai.skill.use name=openstation-reach args=Path_10` (shown in the Command line), and the message sent holds the skill's content, `ARGUMENTS: Path_10` and the words `/openstation-reach Path_10`; a skill that does not exist is refused in words.
- Unit tests: `assistant/skills.rs` (front matter with quotes, block scalars and colons in values; a missing description skips a skill with a reason; name rules warn, never refuse; a skill of the user's shadows a built-in one with a problem row; `disable-model-invocation` hides a skill from the catalog; no `skill` tool without a skill to load; an activation lists a skill's files without reading them, at most 50; `skill_read` never leaves the skill's folder; `allowed-tools` ignored and said; other assistants' skills only when switched on; every command a built-in skill names exists, a misspelt one is caught), `assistant/frontmatter.rs`, `assistant/extras.rs` (`extra_tools_are_routed_before_the_tool_layer`: `skill` by name and through `call_tool` in the deferred tool mode; the extra tools' names never clash with an engine tool's), `assistant.rs` (`stage5_paths_come_from_the_instance_profile`, `compaction_keeps_skills_apart_from_pins`, `assistant_only_tools_are_loaded_in_every_tool_mode`), `api/skillcmds.rs` (every `ai.skill.*` command, its refusals), `ui/aiskills.rs` (`/name` completion and the `ai.skill.use` call it stands for).
- Screenshot with a scripted provider: `--demo-menu aiskills` (the `skill` tool row in the Assistant panel, Preferences open at Skills).

**Automation (memory):**
- `crates/openstation-app/tests/assistant_extras.rs` (scripted provider, no network; settings and profile in temp folders of the test's own):
  - `memory_goes_in_the_first_message_and_after_compaction` — GIVEN the user's memory "lead-in 5 mm on plates" and the saved station's memory (both written with `ai.memory.add`), WHEN a chat starts, THEN the first request's first message holds the chat's instructions, then `<memory scope="user">` with the line, then `<memory scope="station" of="cell.ostation">`, then the station, then the words; the system prompt holds no memory; `ai.context`'s station part counts the memory; after a forced compaction the next request's summary keeps both blocks word for word, under "Kept word for word through the summary", apart from the user's pins.
  - `memory_write_follows_the_mode` — the model's `memory_write`: in Plan it is proposed only ("Plan mode: not written"), in Ask without the window as in Plan, in Auto it is written to `ai-memory/user.md`; a change that cannot be made is refused at once; in Ask in the window (the station's memory) the session hands the change to the window and writes nothing, the chat waits, then Keep (the engine's `ai.memory.add` the change names) writes it and the next message carries no note of it; Skip writes nothing.
  - `edited_memory_is_announced_once` — the user changes the memory between two messages (`ai.memory.set`): the next message carries `<memory-changed scope="user">` with the new text before the words; the message after it none.
  - `sc_m8_05_the_window_asks_to_remember_and_keep_writes_it` (the real window driven frame by frame, no GPU): the `airemember` scene's model asks in Ask mode to remember "Lead-ins on plates are 5 mm."; a card titled "Remember this?" waits, the panel says it waits for the user, the memory is still empty; Keep runs `ai.memory.add scope=user text="Lead-ins on plates are 5 mm."` (shown in the Command line), the status bar says it was remembered, and `ai.memory.show` lists the line.
- Unit tests: `assistant/memory.rs` (`station_key_is_stable_and_case_insensitive`, `replace_and_remove_need_one_match`, `memory_for_model_caps_each_scope`, `unsaved_station_has_no_station_memory` with Save As taking the memory along, `in_memory_runs_never_touch_the_profile`, a change noted once per scope, a proposal's arguments and its command, no registered secret in a memory file), `assistant.rs` (`first_message_order_is_instructions_memory_station_request`, `compaction_keeps_the_memory_word_for_word`, the memory tools in every tool mode, the memory place of the settings), `api/memorycmds.rs` (every `ai.memory.*` command, its refusals, settings in memory), `ai-core` `context.rs` (`memory_is_counted_with_the_station_in_the_breakdown`), `ui/aimemory.rs`.
- Screenshot with a scripted provider: `--demo-menu airemember` (the Remember card over the 3D view: "The assistant wants to add to your memory: Lead-ins on plates are 5 mm.", Keep and Skip).

## User goal

Teach the assistant how this shop does a kind of task once, as a skill, and have it follow that whenever the task comes up; use a skill directly when wanted. Tell it once what it should always know (for every chat, or for this station) and have every new chat start with it.

## Scenario

1. **A skill of yours.** Preferences, AI, Skills: type a name (`how-we-program-plates`) and when to use it, press **New skill** (`ai.skill.new`), then **Open folder** (`ai.skill.folder`) and write the steps into its `SKILL.md`.
2. **Ask.** In a new chat, ask the assistant to program the plate.
3. **It loads the skill.** The assistant calls `skill name=how-we-program-plates` (a tool row in the panel) and follows the steps.
4. **Use one yourself.** Type `/` in the Assistant's input: the skills you may use are offered; `/openstation-reach Path_10` sends that skill's instructions with your words.
5. **Look.** `ai.skill.list` lists every skill with where it comes from, on or off, and what could not be read.
6. **Memory.** In the Assistant panel press **Memory**: write "- lead-in 5 mm on plates" under You (and, with the station saved, a fact under This station) and press **Save** (`ai.memory.set`). Start a new chat: its first message carries both.
7. **The assistant asks to remember.** In Ask mode, tell it "remember: pierce delay 0.5 s". A **Remember this?** card waits over the 3D view; **Keep** runs `ai.memory.add`, **Skip** writes nothing. In Auto it writes at once; in Plan it only proposes.

## Expected

- New chats offer the skills switched on; the system prompt never changes (the catalog is in the `skill` tool's description).
- A skill is loaded once per chat and stays through a summary, word for word.
- Other assistants' skills are read only after "Also use skills from other assistants on this computer".
- Skill scripts never run, a skill's `allowed-tools` never approves anything, and `skill_read` reads nothing outside the skill's folder.
- Memory lives beside the user's settings (`ai-memory/user.md`, `ai-memory/stations/<key>.md`), never in a station file or a backup; an unsaved station has none; a change during a chat reaches the model once, with the next message; a summary keeps it word for word.
- The model never writes memory on its own in Ask: the user's Keep does.

## Not covered (honest)

- Real skills written for other assistants (they may name tools OpenStation does not have): [UNVERIFIED] until tried with real skill folders, with the user's OK.
- The slash commands part (M8-5a3) of this scenario.
- The **Open folder** buttons' file manager on macOS and Linux (the same helper as `log.folder`).
- The Remember card and the Memory editors are drawn only in the screenshot: the window test without a renderer does not reach the 3D view the card sits over, so it checks the card by its title and the panel's "Waiting for you" line.
