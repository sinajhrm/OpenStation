# SC-M8-07 — Subagents and hooks in the assistant

**Milestone:** M8 stage 5 ("Skills, memory, subagents, hooks, the MCP client, slash commands, and chat history (search, fork, export), each with tests.")

This scenario has two parts. The **subagents** part is built (package M8-5b1). The **hooks** part (M8-5b2) is added by that package.

**Automation (subagents):**
- `crates/openstation-app/tests/assistant_extras.rs` (scripted providers, Anthropic's documented stream shapes, no network; settings and profile in temp folders of the test's own):
  - `sc_m8_07_two_subagents_in_one_turn_summarize_on_copies` — GIVEN Auto mode, WHEN the model calls `agent kind=reach-check` and `agent kind=rapid-draft` in one turn (through `ai.ask`'s loop without a window), THEN the two subagents' requests overlap in time (they ran at once), each row has its kind and its answer, both answers go back to the chat's model in one round, the station's undo history is unchanged, the ledger holds four entries (two chat turns, two subagents), all under the chat's id, the Markdown export shows the helpers' rows and a kept chat reads them back.
  - `helper_chats_are_not_saved_and_bill_the_parent` — a subagent's session is never kept as a chat (the chats folder holds the chat's file and its sent-data log only), its ledger entry carries the chat's id, its request is a `subagent` line of the chat's sent-data log, and its answer reaches the chat's model with "worked on a copy; changed nothing".
  - `subagent_tools_pass_is_reading` — a subagent's tools are its definition's and `read_more` (never `save`, `export_*`, `settings_*`, `view` or `agent`); `simulate log=…` (and `LOG=…`, the argument's name in another case) is refused ("a read-only run cannot write files") and no file is written; `save` and `settings_trace` are refused ("a subagent may only read"); `simulate` runs on the copy.
  - `subagent_works_on_a_copy_and_changes_nothing` — in Auto mode a subagent that calls `align` hears "Plan mode: not applied"; the user's station and its undo history are unchanged.
  - `two_subagents_run_at_once_and_share_the_budget` — two subagents with slow answers overlap in time; a chat budget of 3 000 tokens, reached only by the chat's turn and its two subagents together, stops the chat's next request (`Step::Budget`).
  - `at_most_three_subagents_run_at_once` — four `agent` calls in one turn with slow answers: at most three threads and three requests at once, the fourth starts only after one of the first three ended, all four answers go back in one round.
  - `a_budget_reached_inside_a_subagent_ends_it` — the chat's budget passed while its subagent works: the subagent's next request does not go, its row says "budget reached: …" and its call's result begins "the subagent explore did not finish: budget reached".
  - `a_subagent_asked_without_a_window_bills_a_fresh_id` — `ai.agent.run`'s run without a window (`agents::run_detached`): the answer from a copy, the spending billed to a fresh `agent-<seconds>-<6 hex>` id (another each run), its requests in that id's sent-data log, no chat kept, the station unchanged.
  - `a_row_kept_while_its_subagent_ran_reads_back_as_not_finished` — a chat kept while its subagent still ran reads the row back (and opens again) as failed with "the chat was closed before it finished", never as working.
  - `stop_cancels_subagents` — the chat's Stop ends its subagent: the row says "stopped by the user", the call is answered as failed in the history, and the subagent's own request is cancelled.
  - `sc_m8_07_the_window_shows_two_subagent_rows` (the real window driven frame by frame, no GPU): the `aiagents` scene shows both rows working with both threads running at once, then each with its answer (`Subagent reach-check: … | 0 tool calls | All targets of Path_10 are reachable; …`); the panel draws them; `ai.agent.run kind=nope` is refused in words; `ai.agent.run kind=explore task=…` adds a third row in the chat with its answer, and the chat's model is not asked again.
- Unit tests: `assistant/agents.rs` (`appautomation_is_send`, `session_is_send`, the built-in definitions name only tools a helper may use, a user definition listing a changing, unknown or nesting tool is refused with a problem row, the copy a subagent works on holds no simulation, previews or clip, a poisoned ledger is read and reported over budget, a ledger file is shared while held), `agent.rs` (`is_reading_matches_the_known_lists`), `assistant/extras.rs` (the `agent` name never clashes with an engine tool's), `api/agentcmds.rs` (`ai.agent.list`, refusals, both commands hidden from AI clients), `ui/aiagents.rs` (a row's line).
- Screenshot with a scripted provider: `--demo-menu aiagents` (two subagent rows in the Assistant panel, both answered, the chat's answer under them).

## User goal

Let the assistant ask helpers to look into several things at once (a reach check, a RAPID draft) without any risk to the station, and keep their cost inside the chat's budget.

## Scenario

1. **Ask.** In Auto mode, ask the assistant to check that Path_10 is reachable and to draft a routine that calls it twice.
2. **Helpers.** The assistant calls `agent kind=reach-check` and `agent kind=rapid-draft` in one turn: two rows in the panel, each working on a copy of the station at the same time.
3. **Answers.** Each row shows its tool calls (click to open) and its answer; the assistant goes on with both.
4. **Nothing changed.** Undo shows nothing new; the station is as it was.
5. **Cost.** The helpers' spending is kept under the chat's id; a chat budget covers them.
6. **Yourself.** `ai.agent.run kind=explore task=…` asks a helper in the open chat (the chat waits for it; Stop ends it); `ai.agent.list` lists the helpers.

## Expected

- A subagent reads only: Plan mode, a copy of the station, only tools a helper may use, never a file.
- At most three run at once; the chat's Stop ends them.
- Their spending is in the one ledger, under the chat that asked.

## Not covered (honest)

- A real model choosing to ask subagents: only scripted models are tested (live check: M8-live).
- The hooks part (M8-5b2) of this scenario.
