# SC-M8-02 — The built-in assistant works in the station

**Milestone:** M8 stage 2 (the assistant)

**Automation:**
- `crates/ai-core`: 15 unit tests, 3 integration tests, and 2 tests that run only when asked.
  - Each wire format against streams shaped like the providers' documented ones: Anthropic (thinking with signature, a tool call from partial JSON, usage with cache, refusal, an error in the stream), OpenAI Responses (reasoning replayed, completed / incomplete / failed), Chat Completions (tool calls by index, a picture after the tool message), Gemini (thought signatures kept in their parts).
  - SSE split anywhere and with any line ending.
  - Retries: overload, dropped connection, `Retry-After`, `x-should-retry: false`, quota 429s not retried.
  - Prices, budgets, dates, the user's `prices.json`.
  - Keys: where each provider wants them.
  - Compaction requests and the context estimate.
  - `tests/winhttp_local.rs`: WinHTTP against a local server — streaming, a 429 with its body, Stop, a refused port.
  - Only when asked: `OPENSTATION_TEST_CREDENTIALS=1` writes, reads and deletes a Windows Credential Manager entry; `OPENSTATION_TEST_NETWORK=1` sends a request without a key to api.anthropic.com and expects 401.
- `crates/openstation-app/tests/assistant_chat.rs`: 11 tests with a scripted provider (no network).
  - The worked example in Auto: `find` then `align` on the demo station; the station really changes; the provider gets the station first, the `@` description, the same system prompt and tools every turn, and the turns replayed exactly.
  - Plan proposes and changes nothing; a chat budget stops before the next request.
  - The small tool set runs any command by its text.
  - Automatic compaction between rounds, and a 30-round chat summarized again and again with every tool pair intact.
  - Stop in the middle of a tool round, then the chat goes on.
  - A reached budget waits for `ai.continue`.
  - Compact now with a focus, keep the chat, open it again and go on; the last turns stay word for word.
  - Two tool calls in one turn come back together, in their order.
  - The `ai.*` commands: providers, keys (kept, masked, removed with their provider), modes, budgets; the window-only ones refuse without a window.
- Unit tests in `assistant.rs`, `ui/assistant.rs` (`@` completion, token counts) and `settings.rs`.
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
8. **Context.** Right-click a message: **Copy**, **Pin (kept through summaries)**, **Leave out of the next summary**. **Compact** summarizes now; when the context passes 80 % (Preferences), it summarizes by itself between tool rounds. The summary keeps the pinned notes and the last two requests with their answers, word for word.
9. **Budget.** Preferences > AI providers > Budget: $ per chat / day / month. Near it (80 %) the panel warns; at 100 % the **Budget reached** card asks: **Go on** (this chat) or **Stop**.
10. **Chats.** **Chats** lists the kept chats; open one to go on with it. **AI > Export chat…** saves Markdown or JSON.
11. **The same from the Command line.** `ai.provider.add preset=ollama`, `ai.key provider=anthropic key=…` (shown as `key=••••`), `ai.mode mode=plan`, `ai.ask text="…"`, `ai.compact focus="the offsets"`, `ai.usage path=usage.csv`, `ai.budget day_usd=5`. Without a window, `ai.ask` runs a whole exchange (Ask works as Plan, since nobody can approve).

## Expected

- **Every change goes through the tool layer.** It is tried on a copy, applied only as the mode allows (Ask: the card; Plan: proposed only; Auto: at once), and is one undo step. Opening, saving, importing, a new station and the exports ask in every mode.
- **The provider sees an unchanged prefix.** The system prompt and tools are fixed per chat, the history is append-only, and its own turns come back exactly as they came (thinking signatures, reasoning items, thought signatures).
- **Keys never show.** They are not in settings, chats, logs, the Command line or its history.
- **A long chat keeps going.** Summaries happen only between tool rounds, so every tool call stays next to its result.
- **Spending is kept.** Every turn is recorded with its tokens and, when the model is priced, its cost (`ai-usage.jsonl`, CSV).

## Not covered (honest)

- A live chat with a real provider (cloud or local) [UNVERIFIED]: no key or local model server was available. HTTPS itself was checked: a request without a key to api.anthropic.com got the expected 401.
- Budgets per provider; tool search; a fallback model for providers other than Anthropic; tests of parallel tool calls for OpenAI and Gemini.
- Sign-in beyond keys, environment variables and token commands (OAuth, device code, cloud accounts): stage 3.
- macOS/Linux: no HTTPS transport yet (stage 3) [UNVERIFIED].
