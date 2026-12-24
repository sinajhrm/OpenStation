# SC-M8-02 — The built-in assistant works in the station

**Milestone:** M8 stage 2 (the assistant)

**Automation:**
- `crates/ai-core`: 46 unit tests and 11 integration tests (counted 2026-12-23); 2 of them do their real work only when asked.
  - Each wire format against streams shaped like the providers' documented ones: Anthropic (thinking with signature, a tool call from partial JSON, usage with cache, an error in the stream), OpenAI Responses (reasoning replayed, completed / incomplete / failed), Chat Completions (tool calls by index, a picture after the tool message), Gemini (thought signatures kept in their parts).
  - Anthropic refusals and server-side fallback (`providers/anthropic.rs`, streams built from the documented event shapes): a refusal with its category, with none, and with a recommended model; a `fallback` block names the model that answered; what came before the last `fallback` block (tool calls, thinking) is dropped and the block stays in place; a turn is replayed as kept to any model; the beta header goes with every request whose history holds a `fallback` block and the block is left out where the beta cannot go; the exact list of ten models that take `fallbacks: "default"`.
  - `tests/parallel_calls.rs`: two tool calls in one turn on OpenAI Responses, Chat Completions and Gemini, from streams in `tests/fixtures/*.sse` built from the documented event shapes (each file names its source page; none is a captured stream). Each comes out as two calls in their order with their ids and arguments, and goes back with its results in the provider's form: Responses items by `call_id`; Chat Completions one assistant message with both calls and one tool message per call; Gemini the model's turn as received (the thought signature on the first call only), then one content with both `functionResponse` parts in call order. Gemini's two calls in one chunk and in two chunks give the same turn. Chat Completions hardening: an `index` inside `function` (Ollama's call shape) with object arguments, whole calls in separate chunks without `index` (not merged), a full name repeated in every piece (not doubled).
  - SSE split anywhere and with any line ending.
  - Retries: overload, dropped connection, `Retry-After` in seconds or as an HTTP-date in each of the three forms RFC 9110 §5.6.7 names (`retry_after_http_date_is_honoured`: a date 5 s after a fixed time waits 5 s, capped at a minute; a date at or before now and garbage ask for nothing, so the client's own 1/2/4/8 s backoff applies, `past_retry_after_date_leaves_the_backoff`), `x-should-retry: false`, quota 429s not retried.
  - Cost per attempt and rate limits: `anthropic_iterations_give_one_attempt_each` (a pre-output server-side fallback stream with `usage.iterations` in the final `message_delta`: one attempt per entry, the declining model refused, the fallback model answered); `rate_limit_headers_are_read_per_kind` (Anthropic's `anthropic-ratelimit-*` names, OpenAI's `x-ratelimit-*` names for both of its formats, none for Gemini); `turns_carry_their_provider_limits_and_429s_say_what_ran_out` (a turn names its provider and limits; a 429 says which limit was used up).
  - Prices, budgets, dates, the user's `prices.json`.
  - Keys: where each provider wants them.
  - Compaction requests and the context estimate.
  - `tests/winhttp_local.rs`: WinHTTP against a local server — streaming, a 429 with its body, Stop, a refused port.
  - Only when asked: `OPENSTATION_TEST_CREDENTIALS=1` writes, reads and deletes a Windows Credential Manager entry; `OPENSTATION_TEST_NETWORK=1` sends a request without a key to api.anthropic.com and expects 401.
- `crates/openstation-app/tests/assistant_chat.rs`: 18 tests with a scripted provider (no network).
  - The worked example in Auto: `find` then `align` on the demo station; the station really changes; the provider gets the station first, the `@` description, the same system prompt and tools every turn, and the turns replayed exactly.
  - Plan proposes and changes nothing; a chat budget stops before the next request.
  - The small tool set runs any command by its text.
  - Automatic compaction between rounds, and a 30-round chat summarized again and again with every tool pair intact.
  - Stop in the middle of a tool round, then the chat goes on.
  - A reached budget waits for `ai.continue`.
  - Compact now with a focus, keep the chat, open it again and go on; the last turns stay word for word.
  - Two tool calls in one turn come back together, in their order.
  - The same on every wire format (`parallel_calls_from_every_wire_format_come_back_in_order`): GIVEN a provider of each kind (Anthropic, OpenAI Responses, OpenAI Chat Completions, Gemini) whose scripted first answer calls `find` and `describe` in one turn, WHEN the user asks, THEN both tools are handed out in the model's order and run, their results (given in the other order) are kept in one message in call order, and the next request carries them in that provider's form and order, to that provider's address.
  - The `ai.*` commands: providers, keys (kept, masked, removed with their provider), modes, budgets; the window-only ones refuse without a window.
  - A declined turn (`a_refused_turn_runs_no_tool_and_leaves_no_trace`): GIVEN a stream with text, a complete tool call for `target.create` and then a refusal (category `cyber`), WHEN the user asks, THEN no target is made, the history is as long as before the request, the session holds the user's words to give back, the transcript keeps the user's message and ends with a notice naming "declined" and "cyber", and the next request holds neither the refused answer nor the declined words. Second case: the refusal comes in the round after a tool result (after an overloaded try answered with `retry-after-ms: 0`); the history still ends with that tool result and nothing ran. The same call in a turn that is not declined does make its target.
  - A turn a fallback model took over partway (`a_tool_call_before_a_server_side_handover_is_not_run`): the tool call from before the handover is not run or shown, the turn is kept under the model that answered and goes back without the call.
  - A declined summary (`a_declined_summary_keeps_the_history`): the history is not replaced.
  - A declined automatic summary is asked for once (`a_declined_summary_is_not_asked_for_again_every_round`): GIVEN a context full at every request, WHEN its summary is declined and two tool rounds follow, THEN one summary request was sent and one notice says so.
  - A request declined right after a summary (`a_request_declined_right_after_a_summary_comes_back`): the summarizer does not get the waiting request, it follows the summary word for word; when its first answer is declined, nothing runs, the words leave the history (the summary stays), come back to the user and are left out of later summaries, and the next request does not hold them.
  - Cost per message and rate limits (`each_answer_shows_its_cost_and_the_limits`): GIVEN settings in a folder of their own and scripted Anthropic turns of 1 000 tokens in and 40 out that carry `anthropic-ratelimit-*` headers, WHEN two rounds run with the demo station and again with the synthetic backup open, THEN every answer (the one that only calls a tool too) has its line with its tokens and the cost the dated price table gives, the lines are the same for both sources, the chat kept on disk and its Markdown carry them, the session holds the last limits, and `ai.usage` shows the day's tokens and cost, a per-day row and the row `anthropic: requests 3980 of 4000, input tokens 1989000 of 2000000, resets …`; `provider=` narrows it, an unknown provider and `days=401` are refused.
- `crates/openstation-app/tests/ui_headless.rs` (the window without a window): `sc_m8_02_each_answer_shows_its_cost_in_the_panel_for_every_source` — the Assistant panel of the real window, driven frame by frame with the scripted provider, draws the line `21.4k in, 18.2k cached, 180 out, $…, claude-opus-5-5` under each of the four answers, with the demo station and with the synthetic backup open.
- Unit tests in `assistant.rs` (`ledger_prices_each_attempt_at_its_model`: a fallback turn is two ledger entries, each at its own model's price; `old_chats_without_meta_still_load`; `rate_limits_are_kept_per_provider`), `ui/assistant.rs` (`@` completion, token counts) and `settings.rs`.
- Screenshots with a scripted provider: `--demo-menu assistant` (Ask: a change card waiting), `--demo-menu assistantauto` (Auto: done), `--demo-menu aiproviders` (Preferences > AI providers).

## User goal

Ask OpenStation's own assistant, with any provider, to "put Path_10 on the table, 50 mm above its top, then check it". The assistant must:
- look at the station before it changes anything;
- change it only as the user's mode allows, showing the change first;
- stop when told;
- stay within the budget;
- keep going in a long session.

## Scenario

1. **Set up a provider.** Preferences > AI providers: pick *Anthropic (Claude), API key*, **Add**, paste the key, **Keep the key** (it goes to Windows Credential Manager), **Test** ("anthropic answers in … ms: OK"). Or pick Ollama / LM Studio (on this computer, no key), OpenAI, Gemini, OpenRouter, the Claude Console sign-in through `ant`, or any OpenAI-compatible server. Screenshot: `--demo-menu aiproviders`.
2. **Open the Assistant.** Ctrl+L, or the **AI** ribbon tab > **Assistant**. The panel shows the provider, Plan / Ask / Auto (default Ask), how full the context is and what the chat has cost.
3. **Ask.** Type `Put @Path_10 on the table, 50 mm above its top, then check it.` and press Enter. While typing `@pat`, the panel offers `@Path_10`.
4. **It looks.** The answer streams in. The thinking summary can be opened. `find text="the table"` runs at once and answers "1 match — best: fixture Table".
5. **The change waits (Ask).** `align from=wobj_plate offset=50 paths=Path_10 to=Table.top` is tried on a copy. The **AI request** card says "OpenStation assistant wants to: …", "4 targets move by (150.0, 100.0, 40.0) mm", with the ends drawn in the 3D view. The panel says "Waiting for you: 1 to apply or skip". Screenshot: `--demo-menu assistant`.
6. **Apply.** The plate moves onto the table's top. The command shows in the Command line, and Undo takes it back. The assistant runs `reach_check` and reports "every target is in reach". Screenshot (Auto): `--demo-menu assistantauto`.
7. **Stop.** Ask for something long and press **Stop**: the answer ends at once, and calls not run yet are answered "stopped". The next message goes on from there.
8. **A declined request.** When the provider declines a request (a safety refusal), the panel shows a notice with the provider's category and the start of what the model had written. Nothing the declined answer asked for is run. If it was the first answer to the request, the words come back into the input box to be rephrased and the message is marked as left out; in the middle of a tool loop the work so far stays and the next message goes on from it.
9. **Context.** Right-click a message: **Copy**, **Pin (kept through summaries)**, **Leave out of the next summary**. **Compact** summarizes now; when the context passes 80 % (Preferences), it summarizes by itself between tool rounds. The summary keeps the pinned notes and the last two requests with their answers, word for word.
10. **Budget.** Preferences > AI providers > Budget: $ per chat / day / month. Near it (80 %) the panel warns; at 100 % the **Budget reached** card asks: **Go on** (this chat) or **Stop**. Under every answer a small line says what it used and cost: "21.4k in, 18.2k cached, 180 out, $0.0928, claude-opus-5-5"; hovering it shows the tokens written to the cache, the time and, when a fallback model took over, each model's attempt. Hovering the provider shows its rate limits at its last answer. `ai.usage` lists the last 7 days (`days=`), one provider (`provider=`) and each provider's last limits.
11. **Chats.** **Chats** lists the kept chats; open one to go on with it. **AI > Export chat…** saves Markdown or JSON.
12. **The same from the Command line.** `ai.provider.add preset=ollama`, `ai.key provider=anthropic key=…` (shown as `key=••••`), `ai.mode mode=plan`, `ai.ask text="…"`, `ai.compact focus="the offsets"`, `ai.usage path=usage.csv`, `ai.budget day_usd=5`. Without a window, `ai.ask` runs a whole exchange (Ask works as Plan, since nobody can approve).

## Expected

- **Every change goes through the tool layer.** It is tried on a copy, applied only as the mode allows (Ask: the card; Plan: proposed only; Auto: at once), and is one undo step. Opening, saving, importing, a new station and the exports ask in every mode.
- **The provider sees an unchanged prefix.** The system prompt and tools are fixed per chat, the history is append-only, and its own turns come back exactly as they came (thinking signatures, reasoning items, thought signatures).
- **Keys never show.** They are not in settings, chats, logs, the Command line or its history.
- **A long chat keeps going.** Summaries happen only between tool rounds, so every tool call stays next to its result.
- **Spending is kept.** Every turn is recorded with its tokens and, when the model is priced, its cost (`ai-usage.jsonl`, CSV). A declined turn is recorded too. A turn a fallback model took over is one entry per model that ran, each at that model's prices.
- **Each answer shows its cost.** The line under it names the tokens, the cost and the model, the same with a station or a backup open; rate limits are shown, never used to time a retry.
- **A declined answer does nothing.** Its tool calls are never run and it is never sent back to the provider. A tool call that a provider's own fallback model replaced partway is not run either.

## Not covered (honest)

- A live chat with a real provider (cloud or local) [UNVERIFIED]: no key or local model server was available. HTTPS itself was checked: a request without a key to api.anthropic.com got the expected 401.
- A real refusal and a real server-side fallback handover [UNVERIFIED]: only streams built from the documented shapes exercise them (the fallback feature is in beta).
- The window moving the declined words into the input box: the session side and the text helper are tested, the panel itself was not driven.
- Budgets per provider; tool search; a fallback model for providers other than Anthropic.
- Rate-limit headers and `usage.iterations` from a live provider [UNVERIFIED]: read from the documented names and shapes only; Gemini documents no rate-limit headers, so none are shown for it.
- Parallel tool calls from a live OpenAI, Chat Completions server or Gemini stream [UNVERIFIED]: the fixtures are built from the documented shapes because no provider documents a stream with two calls; whether Gemini sends the two parts in one chunk or two, and whether local servers ever leave out `index`, is not documented (both handled).
- Sign-in beyond keys, environment variables and token commands (OAuth, device code, cloud accounts): stage 3.
- macOS/Linux: no HTTPS transport yet (stage 3) [UNVERIFIED].
