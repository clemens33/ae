# Codex composer fixtures

Styled (`capture-pane -e`) codex frames for the delivery grammar, suffix only:
the last transcript row through the footer. The two Fast-mode frames (`codex-*-fast-0.177.4-199x39.esc`)
are the exception: they keep all 39 rows of the pane.

| Fixture | Tool | Frame | Provenance |
|---|---|---|---|
| `codex-idle-0.155.1-200x40.esc` | codex-cli 0.155.1, gpt-6-astra low | idle after one turn: bold `›`, dim placeholder, blank separator, footer in truecolor with dim ` · ` | 2026-09-23, private tmux server, measured |
| `codex-idle-0.156.1-200x40.esc` | codex-cli 0.156.1, gpt-6-astra low | the same; the footer spells `GPT-6-Astra` and carries no dim separators | 2026-09-23, private tmux server, measured |
| `codex-starfield-216.esc` | codex-cli 0.155.1, gpt-6-astra xhigh | the idle starfield: braille dots over the row above the composer, the composer row (one dot in place of the space after `›`) and the blank separator above the footer | COMPOSITE, see below |
| `codex-held-startup-0.162.1-200x40.esc` | codex-cli 0.162.1, stub provider | a paste plus Enter that landed during codex's startup: the composer keeps the chip under a `Working` row and the footer reads bold `Waiting for startup` · bold `esc` cancel; codex submits the held turn itself when the startup turn ends | 2026-10-14, private tmux server, scratch `CODEX_HOME`, measured |
| `codex-working-draft-0.162.1-200x40.esc` | codex-cli 0.162.1, stub provider | the same chip pasted mid-turn BEFORE any Enter: footer bold `tab` to queue message, genuinely staged and unsent | 2026-10-14, private tmux server, scratch `CODEX_HOME`, measured |
| `codex-service-wait-0.170.0-80w.esc` | codex-cli 0.170.0 | the service-wait menu with retry offered, drawn in place of the composer: bold title, dim message, the selected option row bold in the accent colour (`›` included, the read that took it for codex's bold prompt in ae-feedback 64: 57 cells on 3 rows), dim footer | RECONSTRUCTED, see below |
| `codex-service-wait-0.152.1-80w.esc` | codex-cli 0.152.1 | the same menu under its older title | RECONSTRUCTED, see below |
| `codex-service-wait-noretry-0.170.0-80w.esc` | codex-cli 0.170.0 | the menu without the retry option, `› 1. Dismiss and keep waiting` selected | RECONSTRUCTED, see below |
| `codex-idle-quoting-service-wait-0.156.1-200w.esc` | codex-cli 0.156.1 grammar | idle: an unstyled transcript quote of the whole 0.170.0 menu above the measured idle composer and footer of `codex-idle-0.156.1-200x40.esc` | COMPOSITE control |
| `codex-idle-0.174.0-80x30.esc` | codex-cli 0.174.0, gpt-6.2-sol high | idle before any turn: the composer between two grey rules from column 0 and no blank row below it; under the lower rule the footer wraps over two rows above the `← for agents` row with its warnings cell. Base read 195 content cells on 4 rows here | 2026-12-04, private tmux server, real login, no prompt sent, measured, path redacted |
| `codex-idle-0.174.0-88x30.esc` | codex-cli 0.174.0, gpt-6.2-sol high | the same with the footer on one row | as above, pane resized |
| `codex-idle-0.174.0-52x30.esc` | codex-cli 0.174.0, gpt-6.2-sol high | the same with the footer broken at a separator, braille art above the box | as above, pane resized |
| `codex-typed-short-0.174.0-80x30.esc` | codex-cli 0.174.0, gpt-6.2-sol high | the unsent draft `fix the bug`; the row under the footer keeps only the warnings cell | as above, typed, never submitted |
| `codex-typed-wrapped-0.174.0-80x30.esc` | codex-cli 0.174.0, gpt-6.2-sol high | one unsent line codex wrapped over four rows under the `›` indent | as above |
| `codex-typed-wrapped-0.174.0-52x30.esc` | codex-cli 0.174.0, gpt-6.2-sol high | the same line over six rows | as above, pane resized |
| `codex-typed-multiline-0.174.0-80x30.esc` | codex-cli 0.174.0, gpt-6.2-sol high | typed with Ctrl+J: `alpha`, an empty line, 90 `─` codex wraps over two rows, an empty line, `bravo`; the typed rule sits under the indent | as above |
| `codex-working-0.174.0-80x30.esc` | codex-cli 0.174.0, stub provider | a running turn over the empty box | 2026-12-04, private tmux server, scratch `CODEX_HOME`, silent local listener, measured |
| `codex-working-draft-0.174.0-80x30.esc` | codex-cli 0.174.0, stub provider | a 1520-character paste staged mid-turn BEFORE any Enter: the chip in the box, `tab` to queue message on the second row under the lower rule | as above |
| `codex-idle-0.174.0-30x30.esc` | codex-cli 0.174.0, gpt-6.2-sol high, stub provider | idle before any turn at 30 columns: the footer wraps over two rows under the lower rule | 2026-12-04, private tmux server, scratch `CODEX_HOME`, silent local listener, measured, from the upper rule |
| `codex-interrupted-0.174.0-80x30.esc` | codex-cli 0.174.0, stub provider | idle after an interrupted turn: the `■ Conversation interrupted` row over the box | as above |
| `codex-reasoning-0.174.0-80x30.esc` | codex-cli 0.174.0, stub provider | a running turn headed by a reasoning heading instead of `Working` | as above, the listener streaming one reasoning summary part and then nothing |
| `codex-steer-0.174.0-80x30.esc` | codex-cli 0.174.0, stub provider | a running turn with a message pending for the next tool call: the preview block sits between the Working row and the box | as above, the silent listener, a message entered mid-turn |
| `codex-queued-0.174.0-80x30.esc` | codex-cli 0.174.0, stub provider | a running turn with two queued follow-ups: their preview rows and the edit hint sit between the Working row and the box | as above, queued with Tab |
| `codex-queued-0.174.0-30x40.esc` | codex-cli 0.174.0, stub provider | the same at 30 columns: the Working row is cut with `…` before its closing `)` | as above, pane resized |
| `codex-held-startup-0.174.0-80x30.esc` | codex-cli 0.174.0, stub provider | a turn entered during startup and held once the session is up: the box keeps it, the model footer sits under the lower rule and `Waiting for startup` on the row under that, while codex reconnects the launch turn | 2026-12-04, private tmux server, scratch `CODEX_HOME`, the app-server daemon stopped with SIGSTOP while the turn was entered and then resumed, measured |
| `codex-held-startup-draft-0.174.0-80x30.esc` | codex-cli 0.174.0, stub provider | the same hold before the session is up: no model footer yet, the hint directly under the lower rule | as above, captured while the daemon was stopped, from the upper rule |
| `codex-idle-fast-0.177.4-199x39.esc` | codex-cli 0.177.4, gpt-6.2-sol medium, Fast mode (`-c service_tier=priority`) | idle after a finished turn, the seat declared done: the ruled empty box, the footer on one row with the tier word `fast` after the effort (`GPT-6.2-Sol medium fast · path · main · Context 4% used · weekly 77% left`) and the `← for agents` row with its warnings cell under it | 2026-12-13, live seat in a private ae session, real login, `capture-pane -e`, measured; transcript rows replaced, path redacted, see below |
| `codex-busy-fast-0.177.4-199x39.esc` | codex-cli 0.177.4, gpt-6.2-sol medium, Fast mode | the same seat eleven seconds into a turn: `• Working (11s • esc to interrupt)` over the empty box and the same footer | as above |
| `codex-idle-fast-wrapped-0.177.4-80x23.esc` | codex-cli 0.177.4, gpt-6.3-astra medium, Fast mode | idle after a finished turn, the seat declared done: the ruled empty box, the footer wrapped over two rows at 80 columns (`GPT-6.3-Astra medium fast · path · main · Context 4% used ·`, then `weekly 70% left`) and the `← for agents` row with its warnings cell under it. The rows from the last transcript row (`• ok`) down | 2026-12-14, probe seat in a private ae session, real login, 80x23 pane, `capture-pane -p -e`, measured; path redacted, see below |
| `codex-busy-fast-wrapped-0.177.4-80x23.esc` | codex-cli 0.177.4, gpt-6.3-astra medium, Fast mode | the same seat one second into a turn: `• Working (1s • esc to interrupt)` over the empty box and the same wrapped footer. The rows from the status row down | as above |
| `codex-busy-persistent-fast-0.177.4-199x39.esc` | codex-cli 0.177.4, gpt-6.3-astra, Persistent mode and Fast mode | a seat compacting its context: `• Compacting context (38s • esc to interrupt)` over two `└` rows (the second a tip), the empty ruled box, and the footer `GPT-6.3-Astra persistent fast · ~ · Context 76% used · weekly 69% left` with the mode word `persistent` where an effort level stands, then the `← for agents` row. The rows from the status row down | 2026-12-14, live seat in a private ae session, real login, 199x39 pane, `capture-pane -p -e -J`, measured; see below |
| `codex-working-0.177.4-80x30.esc` | codex-cli 0.177.4, gpt-6.3-astra medium, stub provider | a running turn over the empty ruled box: `• Working (3s • esc to interrupt)`, the footer wrapped over two rows and the `← for agents · ? for shortcuts` row. All 30 rows | 2026-12-14, private tmux server (`-f /dev/null -S`), scratch `CODEX_HOME`, local stub provider holding the model request open, measured; path redacted, see below |
| `codex-working-draft-framed-0.177.4-80x30.esc` | codex-cli 0.177.4, stub provider | the same turn with ae's framed owner ask (`codex-steer-payload-0.177.4.txt`, 897 scalars) pasted BEFORE any Enter: all 16 rows of the draft in the box, unscrolled, and `tab to queue message` under the lower rule | as above, pasted with ae's `load-buffer` + `paste-buffer -d -p` |
| `codex-steered-0.177.4-80x30.esc` | codex-cli 0.177.4, stub provider | 40 ms after ONE Enter on that draft: the ask is a committed user cell in the transcript, the turn still runs, the box is empty again; no pending-input preview was drawn | as above, `send-keys Enter` |
| `codex-working-background-0.177.4-80x30.esc` | codex-cli 0.177.4, stub provider | a running turn whose `exec` tool started a shell command: the status row goes on past its `)` with ` · 1 background terminal running · /ps to view…`, cut at 80 columns | as above, the stub answering with one `exec` call that runs `sleep 20` |
| `codex-idle-draft-framed-0.177.4-80x30.esc` | codex-cli 0.177.4, stub provider | the framed draft pasted while the turn ran, then the turn ended BEFORE any Enter: the box still holds the whole draft, no status row, the footer without its hint row | as above, the stub completing the held request after the paste |
| `codex-working-draft-framed-0.177.4-199x39.esc` | codex-cli 0.177.4, stub provider | the framed draft in a running turn at 199x39: nine box rows, unscrolled | as above, pane resized after the paste |
| `codex-working-draft-clipped-0.177.4-80x20.esc` | codex-cli 0.177.4, stub provider | the same draft at 80x20: the box is capped at 11 rows and scrolled to the cursor, `↑` at the end of its first row, and the two header rows (`⟦ae:msg …⟧`, `REQUEST <id> …`) are not drawn | as above, pane resized after the paste |
| `codex-working-draft-clipped-0.177.4-52x30.esc` | codex-cli 0.177.4, stub provider | the same draft pasted at 52x30: the box is capped at 18 rows and scrolled, `↑` at the end of its first row, the header rows are not drawn | as above, pasted at 52 columns |
| `codex-side-focused-0.177.4-100x30.esc` | codex-cli 0.177.4, stub provider, `-c tui.terminal_title=["session-id"]` | `/side` during a running turn: the pane splits, the main thread on the left keeps `• Working (10s)` WITHOUT its interrupt hint, the side thread on the right has its own box (`Ask a follow-up question`) and footer | as above, `/side` typed into the box and submitted |
| `codex-side-main-0.177.4-100x30.esc` | codex-cli 0.177.4, stub provider, the same title setting | `ctrl-/` back to the main thread while the split stays: a tab row over the right column, the main status row with its interrupt hint, the footer ending `· Main [default]` and the hint row `← for agents · ? for shortcuts · ⌃/ for side` | as above, `send-keys C-_` |
| `codex-working-persistent-fast-0.177.4-199x39.esc` | codex-cli 0.177.4, stub provider, `-c model_reasoning_effort="persistent" -c service_tier="fast"` | a Persistent-mode turn running: `• Working (7s • esc to interrupt)` over the empty ruled box, the footer `GPT-6.3-Astra persistent fast · <path> · start the long task` | the private rig above, 199x39, the first response held |
| `codex-working-draft-framed-persistent-fast-0.177.4-199x39.esc` | as above | the same running turn with the framed ask staged whole in the box | as above, after `paste-buffer -d -p` |
| `codex-steer-rollout-0.177.4.jsonl` | codex-cli 0.177.4, stub provider | the rollout of the steer above: every row, from `session_meta` and the launch turn's `task_started` to `task_complete`. The before-Enter cursor is byte 12119 (row 13); after it, ONE `response_item` user message whose one `input_text` equals the payload byte for byte, in the running turn's `turn_id`, then its `item_completed` twin | rollout of the `codex-steered` run, see below |
| `codex-steer-exec-rollout-0.177.4.jsonl` | codex-cli 0.177.4, stub provider | the same for an Enter while the `exec` shell command ran: cursor byte 13447 (row 15); the exec yields (`custom_tool_call_output`) and the user message follows in the running turn | rollout of the `codex-working-background` run |
| `codex-steer-persistent-rollout-0.177.4.jsonl` | codex-cli 0.177.4, stub provider, Persistent and Fast mode | the same for an Enter on the staged ask during the Persistent turn: cursor byte 13705 (row 15); the ask is row 16 in the launch turn, before `task_complete` (row 23); a Persistent turn writes a `<current_time_reminder>` developer row after each user input, kept verbatim | as above, the frames before |
| `codex-idle-submit-rollout-0.177.4.jsonl` | codex-cli 0.177.4, stub provider | the same for the Enter after the turn had ended: cursor byte 12117 (row 13), taken while the launch turn still ran; that turn's `task_complete` (row 18, through byte 14971) follows the cursor and comes before the Enter, and the user message opens a new `turn_id` | rollout of the `codex-idle-draft-framed` run |
| `codex-steer-payload-0.177.4.txt` | ae | the framed owner ask pasted in every run above: 901 bytes, 897 scalars, LF line breaks, no final newline, request id `ae-20261214T210000Z-0badc0de` | written for the probe in the shape of a real `human:chat` ask to the orchestrator |
| `codex-working-0.178.0-80x30.esc` | codex-cli 0.178.0, gpt-6.3-astra medium, stub provider | a running turn over the empty ruled box, the `← for agents · ? for shortcuts` row with its warning cell last. All 30 rows | 2026-12-16, the private rig of the 0.177.4 stub frames with the 0.178.0 binary, both launch pins set, measured; path redacted |
| `codex-working-draft-framed-0.178.0-80x30.esc` | codex-cli 0.178.0, stub provider | the same turn with the framed ask (`codex-steer-payload-0.177.4.txt`) pasted before any Enter: `tab to queue message` alone on the last row | as above, `load-buffer` + `paste-buffer -d -p` |
| `codex-working-persistent-fast-0.178.0-199x39.esc` | codex-cli 0.178.0, stub provider, `-c model_reasoning_effort="persistent" -c service_tier="fast"` | a Persistent turn running over the empty box: the last row is the agents and shortcuts labels, then `∞ Persistent (3s)` and the warning cell, right-aligned | as above, 199x39, the first response held |
| `codex-working-draft-framed-persistent-fast-0.178.0-199x39.esc` | as above | the same turn with the framed ask staged: the last row is `∞ Persistent (4s)` ALONE, right-aligned, and `tab to queue message` is not drawn | as above, after the paste |
| `codex-working-draft-framed-persistent-0.178.0-80x30.esc` | codex-cli 0.178.0, stub provider, Persistent mode | the same staged row at 80x30, the footer head cut to one row with `…` | as above, 80x30 |
| `codex-sleeping-persistent-0.178.0-199x39.esc` | codex-cli 0.178.0, stub provider, Persistent mode | a Persistent turn in its `clock.sleep` call over the empty box: the Working row stands and the cell reads `∞ Sleeping` | as above, the stub answering with one 25 s `clock.sleep` call |
| `codex-sleeping-draft-framed-persistent-0.178.0-199x39.esc` | as above | the same with the framed ask staged: `∞ Sleeping` alone on the last row | as above, after the paste |
| `codex-idle-draft-framed-persistent-0.178.0-199x39.esc` | codex-cli 0.178.0, stub provider, Persistent mode | the ask staged while the turn ran, then the turn ended before any Enter: the completion row over the box and `∞ Persistent · ⚠ 1 warning · f2 to view` without a time | as above, the stub completing the held request after the paste |
| `codex-working-goal-0.177.4-199x39.esc` | codex-cli 0.177.4, stub provider | a running turn of an active goal over the empty box: `Pursuing goal (3s)` before the warning cell. After a paste codex drew `tab to queue message` with the goal cell still on the row | 2026-12-16, the same rig, `/goal finish the long task` submitted |
| `codex-working-plan-0.177.4-199x39.esc` | codex-cli 0.177.4, stub provider | the same for Plan mode: `Plan mode` before the warning cell, and beside the queue hint after a paste | as above, `/plan` submitted before the turn |
| `codex-steer-rollout-0.178.0.jsonl` | codex-cli 0.178.0, stub provider | the rollout of the 80x30 steer: cursor byte 12129 (row 13); after it ONE `input_text` user message equal to the payload, in the turn that was open at the cursor | rollout of the 0.178.0 80x30 run, the same trims as the 0.177.4 rollouts |
| `codex-steer-persistent-rollout-0.178.0.jsonl` | codex-cli 0.178.0, stub provider, Persistent and Fast mode | the same for the Persistent turn: cursor byte 13719 (row 15) | rollout of the 0.178.0 199x39 Persistent run |
| `codex-idle-0.180.0-199x39.esc` | codex-cli 0.180.0, gpt-6.2-sol high, stub provider | idle after a finished turn: the ruled empty box and the footer on one row, `GPT-6.2 Sol high · <path> · start the long task`, the model drawn with a SPACE where 0.179.0 drew `GPT-6.2-Sol`, then the `← for agents · ? for shortcuts` row. The rows from the last transcript row (`• stub answer 1`) down | 2026-12-23, private tmux server (`-f /dev/null -S`), scratch `HOME` and `CODEX_HOME`, local stub provider, 199x39 pane, `capture-pane -p -e`, measured; path redacted, see below |
| `codex-busy-0.180.0-199x39.esc` | codex-cli 0.180.0, gpt-6.2-sol high, stub provider | the same seat eleven seconds into a turn the stub holds open: `• Working (11s • esc to interrupt)` over the empty box and the same footer. The rows from the status row down | as above |
| `codex-idle-wrapped-0.180.0-80x23.esc` | codex-cli 0.180.0, gpt-6.2-sol high, stub provider | idle at 80 columns: the footer wraps over two rows, the first ends in the path up to a `/` (`GPT-6.2 Sol high · <path>/`), and the `← for agents` row carries its warnings cell. The rows from the last transcript row down | as above, 80x23 pane |
| `codex-busy-wrapped-0.180.0-80x23.esc` | codex-cli 0.180.0, gpt-6.2-sol high, stub provider | the same seat eleven seconds into a held turn, the same wrapped footer. The rows from the status row down | as above |
| `codex-idle-fast-wrapped-0.180.0-80x23.esc` | codex-cli 0.180.0, gpt-6.3-astra medium, Fast mode (`-c service_tier="fast"`), stub provider | idle at 80 columns with the tier word: `GPT-6.3 Astra medium fast · <path>/` over two rows. The rows from the last transcript row down | as above |
| `codex-busy-fast-wrapped-0.180.0-80x23.esc` | codex-cli 0.180.0, gpt-6.3-astra medium, Fast mode, stub provider | the same seat in a held turn. The rows from the status row down | as above |
| `codex-busy-persistent-fast-0.180.0-199x39.esc` | codex-cli 0.180.0, gpt-6.3-astra, Persistent and Fast mode (`-c model_reasoning_effort="persistent"`), stub provider | a held turn: `• Working (11s • esc to interrupt)` over the empty box and the footer `GPT-6.3 Astra persistent fast · <path> · start the long task` with the mode word where an effort stands, then the hint row ending in the running Persistent cell `  Persistent (11s)` and the warnings cell: codex 0.180.0 draws two spaces where 0.179.0 drew `∞ ` (a burst of 24 captures over 6 s never drew the glyph; the 0.179.0 binary holds `∞ Persistent (`, the 0.180.0 binary `  Persistent (`). The rows from the status row down | as above, 199x39 |
| `codex-working-0.180.0-80x30.esc` | codex-cli 0.180.0, gpt-6.2-sol high, stub provider | a held turn over the empty ruled box, the footer over two rows and the hint row. The rows from the status row down | as above, 80x30 |
| `codex-working-draft-framed-0.180.0-80x30.esc` | codex-cli 0.180.0, gpt-6.2-sol high, stub provider | the same turn with the framed ask (`codex-steer-payload-0.177.4.txt`, 897 scalars) pasted before any Enter: the footer is cut to one row with `…` and `tab to queue message` stands alone on the last row. The rows from the status row down | as above, `load-buffer` + `paste-buffer -d -p` of ae's transport |
| `codex-idle-draft-framed-0.180.0-80x30.esc` | codex-cli 0.180.0, gpt-6.2-sol high, stub provider | the turn ended BEFORE any Enter: the completion row over the box that still holds the draft, no hint row, and the warnings cell alone on the last row. The rows from the last transcript row down | as above, the held request released after the paste |
| `codex-working-draft-framed-persistent-fast-0.180.0-199x39.esc` | codex-cli 0.180.0, gpt-6.3-astra, Persistent and Fast mode, stub provider | the framed ask staged in a running Persistent turn: the cell `  Persistent (11s)`, not the queue hint, on the last row, right-aligned and alone. The rows from the status row down | as above, 199x39 |
| `codex-idle-draft-framed-persistent-fast-0.180.0-199x39.esc` | codex-cli 0.180.0, gpt-6.3-astra, Persistent and Fast mode, stub provider | the turn ended BEFORE any Enter: the completion row far over the box and the bare idle cell `∞ Persistent · ⚠ 2 warnings · f2 to view` on the last row: the idle cell keeps its glyph and its middot in 0.180.0. The whole 39 rows | as above, the idle seat after the release |
| `codex-background-terminal-0.180.0-80x30.esc` | codex-cli 0.180.0, gpt-6.2-sol high, stub provider | idle after a finished turn with one background terminal still running: the row `1 background terminal running · /ps to view · /stop to close`, indented, directly over the upper rule of the empty box. All 30 rows | 2026-12-23, the background frames below, 80x30 |
| `codex-background-terminal-0.180.0-199x39.esc` | codex-cli 0.180.0, gpt-6.2-sol high, stub provider | the same at 199x39, a second seat. All 39 rows | 2026-12-23, the background frames below, 199x39 |
| `codex-background-terminals2-0.180.0-80x30.esc` | codex-cli 0.180.0, gpt-6.2-sol high, stub provider | the 80x30 seat after a second turn started another: `2 background terminals running · /ps to view · /stop to close`. All 30 rows | 2026-12-23, as above |
| `codex-background-ended-0.180.0-80x30.esc` | codex-cli 0.180.0, gpt-6.2-sol high, stub provider | control: the 80x30 seat after both commands ended. The row is gone and no new turn ran. All 30 rows | 2026-12-23, as above |
| `codex-background-ended-0.180.0-199x39.esc` | codex-cli 0.180.0, gpt-6.2-sol high, stub provider | control: the 199x39 seat after its command ended. All 39 rows | 2026-12-23, as above, 199x39 |

The 0.180.0 frames come from the real `codex-cli 0.180.0` binary (installed 2026-12-23) on a private tmux server
(`tmux -f /dev/null -S <scratch>/sock`, tmux 3.7b) with a scratch `HOME` and a scratch `CODEX_HOME` whose only model
provider is the local stub of the 0.177.4 rig (`requires_openai_auth = false`, no websockets, the first request held
open until released). The vendor flags were process-scoped (`-m`, `-c model_reasoning_effort=`, `-c service_tier=`);
the owner's `~/.codex/config.toml` hashed the same before and after (`ba32aadd33e7a34cb1a09f770a48cff997207a5540bc4d3778d1ebffc4fe5d4c`).
The frames are whole rows of `capture-pane -p -e` captures, cut at a row boundary. The one edit is the scratch path in
the footer: every character of it but the `/` is replaced by `0`, so each width and each wrap point stays as codex drew it.
The same footer, `GPT-6.2 Sol high · <path>`, was read on a real login by the `ae refresh` probe of 2026-12-23 (the
stub changes the provider, not the footer). codex 0.180.0 draws the catalog's display name; the 0.179.0 name was
`GPT-6.2-Sol`. The catalog of an earlier release already drew one name with a space (`GPT-6.1 Terra`).
Only a running Persistent turn draws its last row differently in 0.180.0: `← for agents | ? for shortcuts`, the cell
`Persistent (11s)` without the `∞ ` that 0.179.0 drew, and ` | ` before the warnings cell, where 0.178.0 drew middots
throughout. It is no capture artifact: the same row came out under a default private tmux profile (`TERM=tmux-256color`)
and under the profile of a live ae seat (`default-terminal screen-256color`, `focus-events on`, `escape-time 10`,
`COLORTERM=truecolor`, `LANG=en_US.UTF-8`, `TERM_PROGRAM=tmux` 3.7b). A turn that is not in Persistent mode draws its middots as before, and so does the idle cell.

The `codex-background-*` frames (read by the `shellmark` specs) are raw
`capture-pane -p -e` output of the whole screen, unedited; no row is masked. The unmodified
installed `codex-cli 0.180.0`, started with `--no-daemon --dangerously-bypass-approvals-and-sandbox`
on a private tmux server (`tmux -S <scratch>/sock -f /dev/null`, tmux 3.8) under `env -i`: scratch
`HOME` and `CODEX_HOME`, `PATH=/usr/bin:/bin:/usr/sbin:/sbin`, `TERM=tmux-256color`,
`LANG=en_US.UTF-8`, `SHELL=/bin/zsh`; no threshold variable. The scratch `config.toml` sets
`model = "gpt-6.2-sol"`, effort `high`, the folder trusted, update check and analytics off, and one
model provider, a local Responses stub (`requires_openai_auth = false`, no websockets). The stub
answers a prompt `RUNBG<n>` with one `exec` call, `tools.exec_command` with
`until [ -f release<n> ]; do sleep 1; done` and `yield_time_ms: 1000`, and every other request with
one line of text; creating `release<n>` ended the command. The workdir is under the scratch `HOME`,
so the footer reads `~/work` and needs no redaction; it ends in the first prompt, codex's title for
the thread. No login was used: a live seat could draw the row differently. Verdict of `classify`
at d4974a611, read from the code and not run: `Idle` for all five, the three with a terminal row
included.

A turn entered while codex 0.174.0 waits on an MCP server that never answers
runs at once (2026-12-04): the measured hold comes from a stopped app-server
daemon with a launch turn.

`codex-starfield-216.esc` is a composite frame. Its rows,
cells and glyphs are the measured plain capture of a live seat (2026-09-22,
session `aedev`, agent `archaudit`; the plain twin is
`../harness-state/codex-starfield-216x6.txt`, byte-identical text). The starfield
could not be reproduced on demand (0.155.1 and 0.156.1, 2026-09-23), so its SGR
was added from two sources: the composer and footer styling measured in the two
idle frames above, and the dots as non-dim truecolor greys between 66 and 165,
the styling a public report measured on codex 0.154 (firstmate PR #4532). The
region tests pin every styling a dot may carry, so no verdict rests on that
choice.

The three `codex-service-wait-*.esc` frames were not captured. Their rows and
cells are the plain twins in `../harness-state/` (vendor snapshots). Their SGR
follows the vendor's rendering code at the matching tag: the title
`Line::bold()`, the message and the footer note `dim()`
(`tui/src/chatwidget/safety_buffering.rs`), and every span of the selected row
`accent_style()`, a foreground colour plus bold
(`tui/src/bottom_pane/selection_popup_common.rs::apply_row_state_style`,
`tui/src/style.rs::accent_style_for`); cyan stands in for the accent colour,
which depends on the terminal background. No verdict may rest on the colour.

The two `codex-*-fast-0.177.4-199x39.esc` frames are the real 199x39 captures of a
codex 0.177.4 seat started in Fast mode, with only the transcript rows replaced by
neutral text of the same visible width: the banner name and path (rows 2 and 3), the
marker and the user-message block (rows 7 to 11) and the agent line (row 14). The footer
`GPT-6.2-Sol medium fast`, the status row, the composer and its rules and the hint
row are the measured bytes. The one footer edit is the repository path (row 38), redacted to
`~/projects/workspace/ae` at the same width. The standard tier draws the same footer
without the `fast` word.

The two `codex-*-fast-wrapped-0.177.4-80x23.esc` frames are the last eight rows of two real
80x23 captures of a codex 0.177.4 probe seat started in Fast mode (`gpt-6.3-astra`, medium):
the transcript rows over them are not kept, every kept byte is the capture's. The footer is
wider than the pane, so codex wraps it over two rows and the first ends in ` ·`. The one
edit is the repository path in the footer, redacted to `~/projects/workspace/ae` at the same
width. The idle frame is the lead's capture of the finished seat (its rows 16 to 23); the busy
frame is the sampler's capture one second into the next turn (its rows 16 to 23;
the sampler stored the text without its final newline, which the fixture restores).
Both read correctly on base 4c246927d: the frames prove the wrap needs no parser change and
pin that it stays so. The model `gpt-6.3-astra` is the one thing the base did not read.

`codex-busy-persistent-fast-0.177.4-199x39.esc` is the bottom of ONE real capture of a live seat
(codex 0.177.4, Persistent mode on, Fast mode). The owner allowed one read-only capture and
required redaction before anything reached disk, so the raw capture was never written: its last
five rows (the upper rule, the composer, the lower rule, the footer and the hint row) passed a
filter that rewrites only a `~/…` or `/Users/…` path, which matched nothing, so they are the
capture's bytes (the footer path is `~`, the home directory). The four rows above them (the status
row, the two `└` rows and the blank row) are re-keyed from the displayed capture with its SGR and
without its trailing blanks; they name no project, person or path. The transcript rows over them are
not kept. The word `persistent` is the Persistent mode of GPT-6.3 Astra (`ReasoningEffort::Persistent`),
not an effort level.

Persistent mode has a Resting state that waits between checks. No Resting frame has been
captured, so the grammar has no Resting row. The test
`synthetic_resting_rows_shaped_like_a_status_row_never_read_idle_in_a_persistent_frame` swaps
SYNTHETIC rows (invented, never measured) over the status row of the persistent frame. They pin only
what the grammar already does: a row shaped like a running or an unfinished status row reads Busy or
Unknown, never Idle. A Resting row with no elapsed counter reads as transcript, like every other
first-column row over the box. Closing that needs a real capture of a Resting seat.

The 0.177.4 stub-provider frames and rollouts (busysend P0, 2026-12-14) come from the real
`codex-cli 0.177.4` binary on a private tmux server (`tmux -f /dev/null -S <scratch>/sock`) with a
scratch `CODEX_HOME` whose only model provider is a local stub of the Responses API
(`requires_openai_auth = false`, no websockets): it held the turn's model request open, or answered
with one `clock.sleep` or `exec` tool call, and logged every request. The paste and the key used ae's
own transport (`load-buffer -b <buffer> -`, `paste-buffer -d -p -b <buffer> -t <pane>`,
`send-keys -t <pane> Enter`). The frames are whole `capture-pane -p -e` captures; the one edit is the
scratch path in the banner and the footer, replaced at the same width by `/private/tmp/probe/0000000000000000000/scratchpad`
(or `probe/000000`, `probe/0000/` and `000000000000` where codex abbreviates or wraps it). The rollouts keep
EVERY row in order, from `session_meta` and the launch turn's `task_started` to the end, with the same
path edit. Seven rows are trimmed of vendor or host text and are re-serialised: `session_meta`'s
`base_instructions` (`<trimmed: codex base instructions>`), the four developer messages' text
(`<trimmed: codex developer instructions>`), the `additional_tools` row's tool list (`[]`) and
`world_state`'s `host_skills` body (`<trimmed: host skills>`). Every other row, `task_started` and every
row from the cursor on included, is the capture's bytes.
Measured over four runs: the user message row is written 3 to 7 ms after the Enter (in the three busy
runs inside the running turn, before its `task_complete`), LF-terminated, with `content_item_kinds` `["user.text"]` and provenance `user`; a
second row holds the request id, the `event_msg` `item_completed` twin, and is not the record.

The terminal title (run F, same rig, `-c tui.terminal_title=["session-id"]`, 100x30): tmux's
`#{pane_title}` holds the ACTIVE thread's id cut to its first 29 characters plus `...` (codex caps the
item at 32), for example `01a2763f-7ac6-73f1-8bd4-c19fe...`. With a turn running in the primary thread:
the primary id; after `/side`, the side thread's id; after `ctrl-/`, the primary id again; `/resume` is
refused (`■ '/resume' is disabled while a task is in progress.`) and the title stays; after the turn
ended, `/resume` of another thread shows that thread's id and `/resume` back the primary id.

Persistent mode (run K, same rig, `-c model_reasoning_effort="persistent" -c service_tier="fast"`,
199x39): codex 0.177.4 draws no state of its own for it. The status row is the ordinary `• Working (…)` row
and the footer carries the word `persistent` where the effort stands. The one Enter on the staged ask during
the held first response closed that response 2 ms later, and the exact typed row landed 5 ms after the Enter
in the running launch turn, as in the medium-effort runs.

The 0.178.0 fixtures use the same private stub-provider capture and path redaction as above.
The 0.177.4 goal and Plan mode frames record the last footer row before the paste.

The Sleeping frames are measured. The integration test derives its receipt from
the measured running Persistent rollout and substitutes the newly observed
payload. It verifies the held turn from that rollout.
