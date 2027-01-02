# Troubleshooting

## No config yet

Run `ae init` to choose your agents and their permissions. For scripts, use `ae init --yes --ask-first` to keep each tool’s own safety rules.

## `tmux` not found

Install tmux and rerun `ae doctor`. ae fails fast on startup if tmux is missing.

## Agent CLI not found

```bash
ae doctor
```

Look at the `agent:<alias>` lines. Each one verifies the agent's executable is on `PATH`. Fix the command in `~/.ae/config` or add the CLI to `PATH`. An OpenCode alias whose model ends in `#…` also shows what the profile requests; see [OpenCode model variants](getting-started/config.md#opencode-model-variants).

## An OpenCode seat shows a different variant than the profile's `#…`, or none

`ae doctor` prints what the current profile requests on its `agent:<alias>` line. It cannot say what a
running OpenCode selected, so the request and the seat can differ. Causes ae cannot tell apart from
here, none confirmed by `ae doctor`:

- For a new session, OpenCode 2.2.5 prefers a saved per-model variant preference, an explicit Default
  included, over the variant in the model word.
- A stored session selection can outrank both when the session's agent is absent or equals the current
  agent.
- The model's catalog may not offer the variant; OpenCode then drops it without saying so.
- The label in the seat is not readable, so the variant is not displayed.

`ae doctor` prints a `variant:<alias>` row for the alias and a seat start prints one stderr line when
OpenCode's saved per-model preference (`model.json`) differs from the profile's `#…`: it names the
model, the variant asked and the saved one, and says OpenCode will use the saved one. To make the
profile's request win, select the variant once in OpenCode's `/variants`, or clear that model's key
from `model.json`. An exact resume of a stored session never gets the line, because the stored session
selection outranks the saved preference. Tracked in [#310](https://github.com/clemens33/ae/issues/310).

OpenCode's own `/variants` command picks a variant for a session, and it writes OpenCode's shared
per-model preference, which can change later selections of that model in other sessions. ae never
writes that preference for you. Details: [OpenCode model variants](getting-started/config.md#opencode-model-variants).

## `ae <word>` says `looks like a mistyped ae command`

```
Error: 'sessions' looks like a mistyped ae command, not a new session name. Did you mean: ae list? ...
```

`ae <name>` creates a session when none of that name exists, so a typo for a command (`ae sessions`, `ae agents`, `ae lists`) would have created an empty one. ae refuses to create a session named after a routed command plus `s`, or after `agent`, `seat` or `session` (singular or plural), and exits 2 with nothing written. Run the command it suggests, or pick another name. A session that already carries such a name resumes, stops and lists as usual.

## `tmux kill-server` says `unknown command: ae: kill-server refused`

The installed ae server refuses `kill-server`, because it would end every session and background job on it at once. Nothing was killed. Stop one session with `ae stop <name>`; the server exits with its last session.

## `ae` installed but command not found

Make sure `~/.local/bin` is on `PATH`. `ae doctor` warns explicitly when it isn't.

## How to correct a damaged line

1. Run `ae doctor`. Each `damaged:` row gives the file, the first affected line and the reason.
2. If you can, stop the session. Keep a copy of the file before you edit it.
3. Correct the line in an editor. In `memo.tsv` or `events.jsonl`, you can also delete the affected line.
   Deletion loses that memo or event. The tool keeps the conversation in its own files.
4. Run `ae doctor` again. If another line fails, correct that line too.
5. If you stopped the session, restart it with `ae <name>`.

If doctor says `session_id ends with a carriage return`, keep the id and save the
`meta` file with LF line endings. A CRLF line ending can look like LF in your editor.
Until then ae does not start the session again.

For an invalid `session_id`, check the UUID that doctor reports from the last start.
If doctor shows no UUID, correct damaged lines in `events.jsonl` first and run `ae doctor` again.
You can also check `actor_session_id` in records whose `actor_session` names this session.
Verify that the records belong to this session before you use that UUID.

Doctor can miss a typo that leaves a valid line, such as a changed letter in a path.

## Session won't resume cleanly

If a start reports an invalid session id, server rows or UTF-8 text, run `ae doctor`.
[Correct the damaged line](#how-to-correct-a-damaged-line) before you resume.
An empty or missing `session_id` gets a new UUID on resume.

```bash
ae stop <name>
ae <name>
```

Resume and session capture for external agent CLIs are best-effort and depend on upstream tool storage formats, which can change. All seven supported tools get exact-session resume once their session id is captured; if capture failed or the recorded conversation is gone, ae starts fresh instead of resuming another seat's newest conversation (Claude and Grok name the new conversation with a fresh `--session-id`; the rest take the bare command).

If the watchdog never steps down a solo lead, check `auto_reseat_lead_at`. With `auto_reseat = on` or `all`, a threshold of 80 or less blocks a new step down even when the global threshold is 95. Look for `no new step down while` in the session's `_watchdog` pane.

Under `[workspace] auto_effort = on` (global, default off) the watchdog restarts an eligible `main`, `worker.0` or spawned seat in place one effort level down when a window of its own account at least a day long judges 80% (by default only from `max` or `xhigh`; an opt-in `[effort_floor]` row for the seat's model allows steps below `high` and a second step at 90%, see [`auto_effort`](getting-started/config.md#workspace)), and back up once every window that moved it reads under 75% again or has passed its recorded reset, with no long window of that account at 80%; the moved seat is told so in one `⟦ae:ctx⟧` turn, and `effort-applied`, `effort-restored` or `effort-failed` lands in the activity dialog. A seat that is busy, has a draft, a human prompt, an unanswered request, a background task shell (a session-leading shell under the tool; an idle wrapper shell and Claude Code's own file watcher do not hold) or recent client input is not restarted until it is idle again; `effort-held` names a lasting reason once — `model-drift` when the pane draws a model other than the one its profile pins, which ae never restarts over. An `effort-failed` spends the episode: ae makes no further attempt until the account recovers. One whose summary says `outcome unproven` lost its record on the way back up, so ae cannot say whether that restart happened; the seat should already be on its profile's effort, as its status line shows. A resume that refuses with `an effort change is unresolved` met a quota-driven effort move ae recorded but never proved finished. Set the global `[workspace] auto_effort = off` (a project `.ae/config` does not count) and resume again: the record is dropped, `effort-discarded` is journaled, and the seat starts at its profile's effort. This is a rollback, not a live change — a running tool keeps the effort it has until it is resumed. Turning the switch back on adopts nothing. A resume that says `resuming at effort <level>` is replaying a move ae still owns; the same switch drops it. A reseat ends the move too: it journals `effort-discarded` with summary `reseat`, and the seat runs its new profile's effort.

## Every session refuses to resume after a reboot

```
Error: cannot verify whether tmux session '<name>' is absent on its recorded server.
       recorded server /tmp/tmux-501/default: socket missing; last live activity
       2026-09-11T05:40:00Z is not before boot 2026-09-11T05:30:55Z — cannot prove
       the session gone. Run 'ae doctor' for the evidence.
```

A reboot takes every tmux socket under `/tmp/tmux-<uid>/` with it, and a missing
socket is not by itself proof that a session is gone: a server that is still
running answers exactly the same error once something unlinks its socket. ae
resolves that with the host's boot time. A session whose own last sign of life
predates the boot cannot be on any server that is running now, so a resume moves
it to the configured server and rewrites its `tmux_server` row.

The message above is the case where ae could **not** prove it: this session was
last live *after* the boot it is being compared against, so it may still be
running somewhere ae cannot reach. `ae doctor` prints both numbers — a `boot`
row, and a `last-live:<name>` row per session. The same evidence decides
`ae list`: a vanished server whose every recorded session predates the boot is
listed as holding nothing, rather than leaving `unknown` rows and an "inventory
incomplete" warning.

`stop`, `end` and `reboot` never use this reasoning. They are irreversible, so
they still require the server's own answer.

Three things leave a session unprovable, and `ae doctor` says which:

* **`no recorded live activity`** — a session so old it carries none of the
  facts ae reads. Nothing is damaged; there is simply nothing to compare.
* **`is there and could not be read`** — a record that exists and is unreadable:
  wrong permissions, a directory where a file belongs, or a file whose contents
  are not a moment. Repair or delete the named file and the session becomes
  provable again. Damaged evidence never falls back to an older record, because
  that older record would then authorise an absence the damaged one might
  contradict.
* **the boot time itself is unreadable** — nothing to compare against at all.

`ae stop <name>` is **not** a way out of any of them: stop keeps the strict
proof and refuses the same ENOENT, so it answers exactly the same way a resume
does.

What does work, when you know the session really is gone: give the recorded
server something to answer with, so the strict proof applies again. Start a
throwaway tmux server on that exact socket path, then resume normally — ae sees
a server that answers and does not list the session, which proves it absent and
moves it to the configured server.

```bash
ae doctor | grep -E 'boot|last-live'          # which number is the problem
tmux -S /tmp/tmux-501/default -f /dev/null \
     new-session -d -s ae-recovery-probe sleep 300
ae <name>                                      # resumes and re-homes
```

The throwaway session is inert and dies with its `sleep`; nothing writes to your
session metadata but the resume itself.

## Helpers feel out of date after upgrading ae

Upgrading needs no refresh: stop/resume moves a session to the installed
generation, and a running watchdog keeps its loaded body until restarted.
`doctor --refresh` is an explicit repair/development mutation; avoid an
unscoped refresh while sessions run. It calls the same `sync_session_assets`
path used at session start, regenerates helpers and `workspace.md`, and runs
the orphan sweep.

## A dead pane's launch line fails after upgrading (`Unknown command: ... ae-core`)

A seat's tool exited, and the shell-history line from before the upgrade names a `versions/<V>/ae-core` the publish has since pruned.
(Other shells word it differently — `No such file or directory` on bash — for the same missing file.)
From another seat of the same session, `<session dir>/relaunch <agent>` does this for you:
it proves the seat dead, restores its recorded working directory and pastes a line that names
the command link. In the dead pane itself, run `~/.local/bin/ae _run <session dir> <slot>`
through the command link instead, with the same session directory and slot the old line carried.
Sessions launched after this fix need no repair: their lines name the link already.

## Session feels stuck

```bash
~/.ae/sessions/<name>/interrupt <agent>            # soft cancel
~/.ae/sessions/<name>/interrupt <agent> "do X"     # cancel + redirect
ae end <name> --keep-history                      # archive the session
```

## `ae reseat` says it is waiting

After three seconds on one step, ae names the seat and the reason on a terminal.
For example, `checking that its shell is idle` means the old tool has stopped.
`checking for an account question` means that ae still reads the first screen.
If Claude asks one, the last line names the pane where you answer. The command
reports only the first slow step. Wait for its final result before you retry.

## `send` reports REFUSED, ABANDONED, HELD, or UNCONFIRMED

`send` (and `ask` / `review` / `reply` / `interrupt`) report loudly rather than dropping a message. The stderr line names the guard that fired:

- **`Pasted, but ae could not verify the whole draft. ae pressed no Enter. Check the pane before retrying.`** Inspect the draft before sending anything else. The helper prints the saved body path. The journal records `delivery-held` or keeps the ask or review action with `unverifiable=paste-held`. ae never repeats this paste automatically.
- **`send to <target> REFUSED — target pane is a shell, not a running agent`** — The tool exited. ae pasted nothing.
  Do not press Enter in that shell. Check the target session and agent name.
  Use the `relaunch` command from `send` or `interrupt` if shown. An orchestrator must give it to the owner.
  If no command appears, as with `ask`, `review` or `reply`, the owner can run `ae @<session> relaunch <agent>`.
  ae checks the seat again and requires proof the tool exited. Resend only when that same seat is ready.
  For a closed pane or a stopped session, see [how to recover the seat](#pane-shows-null-agent-label).
- **`send|interrupt|brief|notice to <target> STOPPED — target pane is a shell … ` or `… could not be proven a live agent at the last check; <stage>`** — the target agent went away or stopped being provable while ae was delivering. The stage says how far it got: `the text was pasted but no Enter was sent`, or `submission unconfirmed, no further input` (an Enter was sent and ae does not know its effect). A shell may hold or have run part of the text, so do not press Enter in that pane. This attempt sends no further input, and no brief retry is armed. Inspect the pane first. If the agent died, retire the seat after you check what ran. The body stays in `messages/`.
- **`brief UNCERTAIN — the pane is a shell …` or `… could not be proven a live agent after delivery reached it`** — the same for a spawn's brief, after the paste. Dead advises `retire`; unproven advises inspection, and neither arms an automatic retry. BEFORE the paste (`NOTHING was pasted`) an unproven seat keeps the guarded automatic retry; a dead one does not, because its seat is gone.
- **`the brief for <name> was pasted and Enter was sent, but ae cannot verify that it was submitted (<marker>)`** — ae has no readable input box for this tool (or could not read it). The seat was alive at the last check, so the spawn succeeded; look at the seat once.
- **`send to <target> ABANDONED — target stayed busy (<evidence>)`** — for the whole wait (30 s; `AE_SEND_DEFER_SEC` overrides) the target's input box stayed non-empty or unreadable, or a human was active on the pane. The parenthesis names what held and what ae saw (`composer occupied: 13 content cells on 1 row`, `composer unreadable: no live prompt row`, `human input or attention on the pane: client active 2s ago`). For a draft, ae gives only counts. For a question that needs a human answer, ae quotes the question. Nothing was pasted, to avoid clipping that input. If the box holds text, wait until the box is empty before you re-send.
- **A send reports an occupied box after a failed Claude turn.** The box may show a grey hint.
  Claude Code 2.1.358 shows `Send a message to try again` or `Once fixed, send a message`.
  Older versions show `Resend your message to try again` or `Once fixed, resend your message`.
  ae also knows `Run /rewind to go back` and `Press up to edit queued messages`.
  A send accepts only an exact hint drawn on one row, with the cursor or dim text on the first
  letter and dim text on the rest. If you type those words, the send still waits.
  The watchdog sees plain text. If you type a failure hint exactly, the idle clock and pane
  mark can miss that draft. Every send checks the styled box again, including reminders.
  An unfamiliar hint still holds delivery. Check the colors with
  `tmux capture-pane -e -p -t <pane>` on the seat's server and report the hint's escape codes.
- **A trust prompt stays open with `auto_trust` on.** ae answers a known Claude, Agy or Codex
  question for the seat's recorded folder once per tool start. The `human-prompt` summary
  explains a refusal (`auto_trust did not answer: <why>`).
  In a linked worktree, Yes in Claude or Codex trusts the main checkout.
  If ae says `a yes would trust the whole project <path>`, check the path and answer in the pane.
  For automatic trust, start the worker with `--worktree` from a local session in the main checkout.
  If ae says `the pane is too narrow for the folder path, widen it`, give each path room for one row.
  A dialog that differs from
  the measured one reads `folder trust: dialog differs from the measured one (claude <version>):
  <reason>; attach to answer it in the pane`: the vendor changed its text, or the dialog loads more than
  `.claude/settings.json` (an `.mcp.json` row), so answer it yourself. For a claude block,
  `paragraph N reads "…", not "…"` quotes both texts around their first differing character, with that
  character as `\u{…}` when it is not plain ASCII. Claude 2.1.332 draws this block without its
  blank rows when the spaced block does not fit the pane's height, for example 39×23 with hooks. ae answers
  that compact form too, only whole: the folder between heading and question, every paragraph on its own
  rows, at most 25 rows from the rule to the hint (a compact settings block may add its wrapped folder's
  further rows, and the home folder's hooks block two rows at 34 to 36 columns and one at 37 and 38, where
  claude 2.1.337 wraps it taller). For a single folder too long for one row, ae answers only when it can prove Claude
  stands in the seat's folder (claude in the pane's foreground, and tmux, on Linux also `/proc`, naming
  that folder). If the proof fails, ae reports `the folder row is not one row under "Accessing workspace:"`
  for a folder above the question, `the folder rows are not one wrapped path` for a settings block, or
  `the folder row is not one absolute path on one row` for a folder below the question.
  The same messages apply to a wrapped folder with a space or
  a non-ASCII character in it. claude 2.1.337 loses ONE row of the home folder's hooks block when its window gets one row shorter after the first draw (the status line of ae's own launch gives a 24 row window 23 rows); in a 39×23 pane that is the folder row, so the heading stands directly above the question. ae answers that frame only for a seat whose recorded folder is `HOME` and claude provably standing in it, and answers no other lost row: for the rule, the heading and the first row of the question ae sends no key. A wrapped hint (captured at 30 columns) is human-only: ae names it while
  the prompt's shape is still in view. Claude's home-folder dialog
  ("This is your home folder, so Yes lasts for this session only.") and its settings warnings are
  answered like any measured block. Claude asks again at every start in `HOME`, so every new seat
  there is answered again; on another config home that answer loads `~/.claude/settings.json`
  hooks for the session. To avoid both, start the seat in a project folder you trusted once. An answer refused before
  its reservation says why on stderr (`ae: watchdog: <agent>: auto_trust did not answer the trust
  prompt: <why>`, or a spawn's `ae: auto_trust did not answer …`). One stopped after it is
  `auto-trust-failed` in `events.jsonl`, naming the step, and that start is spent: answer it in the
  pane. A busy pane, or a client's input on it in the last 4 s, holds before the reservation, spends
  nothing and is retried. A damaged or unreadable journal line disables it for that session until
  repaired. A fresh launch shares 15 waits across its turnless seats. Each wait costs about
  one second plus the time to read the pane. A ready seat costs no wait. While Codex shows only
  `? for shortcuts` under its empty box, ae waits for it to be ready within that budget.
  On a terminal, ae names each seat that it has watched for 3 s, once:
  `ae: waiting for <agent> (<slot>): checking for a folder trust question`. After 2 minutes no new
  read starts.
  An answer in progress finishes. A resumed launch with no watchdog pastes no turn to
  claude or agy, so nothing answers there. With a watchdog, the first ATTEMPT follows the block's
  first sight, at most one watchdog cycle (60 s) after it draws; a hold above still delays it.
- **A codex seat shows `Warnings · 1 of 1 · Startup` and messages to it are refused** — codex's
  info panel replaces its input box (F2, or a click on its `⚠ N warning · f2 to view` footer). With
  `auto_trust` on, ae presses ONE Escape per panel episode once it has been named for 60 s with no
  input on the pane (`auto-dismiss` in `events.jsonl`); a refused or failed Escape
  (`auto-dismiss-failed`) spends that episode, so press Esc (dismiss) or k (keep) in the pane.
  An unmeasured body is only named. Optional: `--no-daemon` in a codex profile (codex >= 0.156.1;
  older codex refuses the flag) removes the startup warning behind the footer, not the panel.
- **A crash restore reports an undelivered or unconfirmed launch prompt.** Answer any question in the pane. Check the draft and recent turns before you send the start text again. If ae saved a copy, the warning gives its path. For a tool that ended at startup, use the relaunch command shown. It sends the start text again.
- **`<verb> to <target> REFUSED — target needs a human`**. Attach to the named seat and respond to the dialog. A launch or resume prints the same dialog kind and action and, with the watchdog enabled, marks the seat at once. The watchdog marks a question that comes later. A delivery refuses before it types. If the prompt appears after an interrupt's Escape, ae reports `Escape sent, message withheld`.
  - If ae already stored the message, the refusal gives its path under `messages/`. Read the file before you send the message again.
  - Answer permission requests and model questions in the OpenCode or Grok pane. If ae already pasted the text, check the draft after your answer.
  - Folder trust coverage includes the measured Claude, Codex, Agy, Muse and Grok frames. Answer Grok's folder question in the pane even with `auto_trust` on. Claude's settings variant reports the warnings for pre-approved tool permissions, hooks and MCP servers when present. Review the project's settings before deciding.
  - Login coverage includes the captured Codex and Agy method choosers and Grok's browser approval screen. Claude login past the theme picker and the legacy Gemini CLI adapter (superseded by agy) are unmeasured. A very small pane can also clip the dialog beyond ae's short history read.
  - Codex's Warnings panel keeps its `ABANDONED — … human-only prompt on the pane` diagnostic. If a capture fails, check the pane before re-sending.
- **`ABANDONED — target stayed busy (codex service wait)`**. Codex closes its service-wait menu when the response is ready. A send waits up to the delivery deadline. An interrupt refuses before sending Escape if the menu is already visible. If the menu appears after a message interrupt sends Escape, ae reports `Escape sent, message withheld (codex service wait)`. Wait for Codex to continue, then re-send.
- **`ae list` shows `unreachable (no delivery)` and `attn:unreachable`** — the watchdog
  could not deliver three reminders or challenges at the default limit. Use `peek` to
  check the pane. Answer a dialog or send or clear a draft. If ae refused before
  pasting, two consecutive cycles with an empty input box and no dialog or running
  turn clear the alert and let reminders resume, even before the first turn.
  If ae pasted text and could not confirm submission, check the text before you send
  it. A confirmed delivery, a record from the seat or a new tool start ends the alert.
- **A seat shows `needs you (login expired?)`** — its client drew its expired-login row in two consecutive watchdog cycles. Automatic moves of that seat are held, and it gets no idle nudge. Open its pane and sign in again (Claude: run `/login` there; Codex: `codex login`), then send it one message: one finished turn ends the state. A resumed old row can show it once, and one finished turn ends that too.
- **A seat stopped after a connection error.** The watchdog can try again after two awake minutes. If you receive an API stall notice, check the network, the input box and any outside effects before you continue.
- **`sweep-nudge to <target> UNPROVED — pane … does not show exactly the pasted text`** (also `limit-probe` and `auto-reseat-notice`). The watchdog could not verify that the input box held only the pasted text. It pressed no further key. A chat row names the pane. Check the box and edit the text before you press Enter to send it, or clear it with Ctrl-U.
- **`send to <target> UNCONFIRMED — submit not verified`** (or `submit UNCONFIRMED to pane …`). The message may already have reached the agent. Look at the pane first. `send`, `ask`, `review` and `reply` end with one command that checks it: run that command and do not resend. After an interrupt message, check the input box and the pane history, and re-send only if the text is not there.

## A chat line stays `queued` or `paused`

The owner chat, `ae app` and `ae web` keep each sent line until its seat takes it ([waiting lines](chat.md#waiting-lines), [ae web](web.md#sending)). In ae web, **Withdraw** and **Retry** beside the line's status stand in for `/close <id>` and `/retry <id>`.

- **`queued (<n> ahead, waiting: <why>)`** — nothing was typed for this attempt yet; after a confirmed retry, the earlier paste may still have landed. `held`: another window holds the session's writer lease or the chat admission; it goes once that window lets go. In the owner chat, `ae app` and `ae web`, when the writer lease itself is the one held and its holder left a record that reads, the row adds ` · held at <session>:<window>`; a held admission alone and a record that does not read leave the row as it is. `cap-full`: ten asks are open; it goes once one is accepted or closed. `busy`, `draft`, `prompt` or `not-running`: the seat's pane is not ready. Look at the pane, or `/close <id>` to take the line back.
- **`sub-agent view`** — the Codex pane shows a sub-agent. Return to the main chat to let the waiting line proceed. ae refuses `ae interrupt` with or without a message while the pane shows the sub-agent.
- **`Pasted, but ae could not verify the whole draft.`** Inspect the pane and use `/close <id>` to release later lines.
- **`paused: the message before may have landed (uncertain|unknown) — check <seat>`** — an earlier line's outcome is not proven, so the lines behind it wait. Check the seat's pane. If the earlier line arrived, `/close <id>` it. If it did not, `/retry <id>` for `unknown`, or send it again as a new message for `uncertain`.
- **`paused: the message may have landed in <seat>'s running turn (steered), so it is not resent`** — ae typed the line into codex's running turn, or was about to, and has no receipt. The row stands for a line of this window, or for one whose window died ([waiting lines](chat.md#waiting-lines)). Check the seat's pane. `/close <id>` ends the row; if the message did not arrive, send it again as a new message.
- **`interrupted sends — …` in the chat, or a kept draft that is not offered** — a line of the session's `events.jsonl` is no record, so ae cannot say whether a steered message was interrupted, and it offers no waiting draft. A resume trims the line away once it is old and no waiting draft (a `console.draft*` file in the session directory that is not empty) is left. To end it sooner, stop the session and remove the damaged line, or the draft files whose text you no longer need.
- **`not sent: earlier messages to <seat> wait; /close them first`** — the seat has no modelled input box, so its lines are never queued; close the waiting lines to that seat first.
- **`<seat> changed while waiting (<what>)`** — the seat the line was sent to was replaced, retired or relaunched before it got the line. The line is back in the composer; send it again to the seat that runs now.
- **ae web: a send keeps answering `busy, retry`** — the answer's `why` (shown by the page while it retries) names the cause: 50 drafts or 1 MiB already wait in the listener, 512 live drafts and kept answers fill it (wait for room: kept answers expire, and a restart drops every draft still waiting), the listener is switching to a new core after the carry in flight (it never does so while a draft waits or is paused: it keeps admitting sends then), an earlier draft to a seat ae cannot read waits (withdraw it), or `ae web is overloaded`. In the last case the listener's terminal shows one line per 10 s, `ae web: refused a connection at <time>: <n> waiting, <n> of 4 workers busy`, which is the only trace of that stall. After about two minutes of nothing but `503` the page says `not sent: <why>; nothing was typed` and **Send again** sends it; withdraw or retry a paused draft to free the queue.
- **ae web: `expired draft id: send it as a new message` after a restart** — the listener that held the waiting draft stopped, and ae sends none of its drafts later. The page still shows the text; send it again.
- **`not quitting: <n> sent lines are not saved yet`** (`1 sent line is not saved yet` for one) — the window had not written their records when the 30-second quit deadline passed, and after a quit it retries no failed write. Quit again: if exactly one record failed and the composer is free, that quit tries to keep the line as the composer's draft ([the conditions](chat.md#waiting-lines)).

## `reply` rejected: `request … is assigned to slot …`

```text
Error: request 'ae-…' is assigned to slot 'worker.0'@'my-feature', current pane is slot 'main'@'my-feature'
```

Run the exact `reply` command in the assigned pane. ae checks its **slot** and session against the request. `--as` cannot bypass the slot or session check or replace the [verified cross-session sender](reference/helpers.md#cross-session). If the name differs from the stored target, ae warns or refuses the reply under strict role checks.

## Watchdog keeps nudging an agent that's done

The agent must call `mark-done` *after* the most recent watchdog nudge:

```bash
~/.ae/sessions/<name>/mark-done "finished my work"
```

`mark-done` emits a `done` event. The watchdog honors it until a newer ae event mentions the agent. If you nudge the agent again afterwards (via `send` / `ask` / etc.), that newer event invalidates the done. To re-mark, run `mark-done` again.

## Watchdog alerts but I'm not at the terminal

Watchdog alerts go to tmux `display-message` (10 seconds) and `events.jsonl`. There's no external notifier. For overnight runs, tail the event log to your pager:

```bash
tail -F ~/.ae/sessions/<name>/events.jsonl \
  | grep --line-buffered '"action":"alert"' \
  | while read line; do <send-yourself-a-push>; done
```

## Codex session id capture failed

Codex has no launch-time UUID flag. Its first-task instruction writes an id file, which the
detached capture verifies against the rollout carrying that seat's launch token; the fallback
scans `~/.codex/sessions/YYYY/MM/DD/*.jsonl` for the same token from the day before the capture floor's UTC
day through the day after today. Codex names each partition by the LOCAL date of the rollout, which
is within one day of the UTC date in every zone, so the scan reads both neighbours. A missing legacy
floor is bounded to the last 30 days plus tomorrow. A token miss stays
pending. Only a legacy seat with no token may fall back to cwd and the TUI header, and its cwd
scan stays restricted to yesterday, today and tomorrow. Every scan is also filtered by
`capture_floor.<slot>`, published before the tool starts; Codex uses the rollout's creation
timestamp, not its mutable file mtime. An exact resume preserves the original floor.
A token-proven handshake commits immediately and repairs a wrong id already recorded for the
same launch. A tokenless legacy handshake may fill `pending`, but never replace an id.

If a running Codex seat already records the wrong id, run
`<meta_dir>/_register-sid <slot>` in that seat's still-running pane; its rollout token proves
the repair. If that is unavailable, retire and re-spawn the seat as a fresh incarnation. Never
blindly stop/resume it: resume retains `harness_session.<slot>` and reopens the wrong conversation.

You do not have to do anything if it fails. The capture child can die before codex answers —
the machine sleeps, the session is resumed, the process is killed with the pane it was
launched beside — and the watchdog closes that gap: every cycle it takes one look at each
seat still pending and registers whatever it finds. The next tick is the retry. A seat that
stays pending across several cycles means codex never wrote an id worth finding; resume then
falls back to a fresh conversation. That start's context tells the seat so, in a line starting
`CONVERSATION:`. The line says why the resume failed and tells the seat to run
`ae brief <session> --seat <agent>` before any other work. The handover shows notes,
open requests and completed work. The orchestrator's main seat must first read `ae list`
and `ae brief --all` and tell the owner. In a checkout session the agent gets
the full path of its own core for these commands.
The `relaunch` report for you uses the short command.

## Pane shows `(null)` agent label

`tmux set-option @ae_agent` failed for that pane. Run `ae doctor --refresh <name>` to restore labels, refresh helper links and rebuild `workspace.md`.

For a named seat, `send`, `peek`, `interrupt` and `relaunch` can suggest a recovery command. Use the target session for `<name>`.

- **The tool exited and the pane remains.** A shell refusal from `send` or `interrupt` can name the
  [target session's helper](reference/helpers.md#two-spellings-one-helper). The owner can restart that seat in place.
- **`the pane of <agent> is closed`** — `peek` cannot read a closed pane. **A stop ends every tool in the session.**
  If you can stop them all, run `ae stop <name>` and then `ae <name>` to rebuild the panes.
- **`session '<name>' is stopped`** — Run `ae <name>` to resume it.

If ae gives no recovery command, check the session and seat names and inspect the panes before stopping any tools.

## Status-line clicks do nothing

The strip draws, but clicking a session, the picker glyph or the gear does nothing.
The click and picker-hotkey bindings live in the tmux server's key table, and a
`source-file ~/.tmux.conf`, an `unbind-key -a`, or another tool rewriting the root
table removes them silently. `ae doctor` names the missing key on its `tmux.bindings`
row — one row per server, so a server recorded by name in one session and by
socket in another is reported once. `ae <session>` or `ae upgrade` reasserts the map.
`is bound by another ae: <word>` means a different ae (another install or a
checkout) asserted the map last — reassert to take it back; `a foreign command`
means no ae at all bound that key.

On tmux 3.8, menus draw on every client viewing their window. A cross-session
right-click menu appears on the clicked session's window. `ae doctor` reports
this on its `tmux-menus` row. Use tmux 3.7b for per-client menus. If Homebrew
has 3.7b installed, run `brew pin tmux` before upgrading. A running server keeps
its original tmux version. To switch versions, start a new server with 3.7b.

## A link in `ae app` does not open on click

A plain click never opens a link: `ae app` and tmux hold the mouse, so the click
goes to ae, which opens no URL. On a web link it toggles the turn mark and, on
release, shows `Shift+Cmd+click to open link` (macOS) or
`Ctrl+click or Shift+click to open link` on the hint row. Hold the modifier your
terminal reserves for links (Ghostty on macOS Shift+Cmd+click, Ubuntu's default
terminal Ctrl+click; the table under [Links](app.md#links) has the rest). A file
link in a turn opens ae's reader on a plain click instead. If the modifier click
does nothing either, the terminal never got the link: Terminal.app has no
hyperlinks, and inside tmux `terminal-features` must declare them
(see [Links](app.md#links)).

For Ghostty, check the `tmux.bindings` row in `ae doctor` for each ae-owned
server. If `terminal-features` lacks `xterm-ghostty:hyperlinks`, run
`ae <session>` or `ae upgrade` to add it. Even when the row says `present`,
you may need to detach and reattach once if you attached before ae added
the entry. Doctor checks the server setting only. It cannot tell whether
your client forwards links or your terminal opens them.

## Using fish or zsh

Fine. `ae` is a native Rust binary; your interactive shell does not need to be bash as
long as `ae` is launched correctly (and `~/.local/bin` is on `PATH`).

## On WSL2

Primary development target. `ae doctor` is your friend.

## On macOS / non-Ubuntu Linux

Supported, and Homebrew `coreutils` is **not** required. The GNU/BSD-divergent tools
(`tac`, `stat`, `date -d`, `sed -i`, `grep -oP`) are simply not called any more: everything
that used to reach for them is Rust. `flock` and `timeout` are likewise no longer ae's
dependencies — the core locks with its own `flock(2)` and times out in its own code — so
`ae doctor` no longer reports rows for them.

The `install` bootstrap runs under macOS's stock Bash 3.2; it needs `curl`, `tar` and
`sha256sum` or `shasum`, which macOS ships. `ae` itself is the Rust core and needs only tmux
(3.4 or newer) and git; session helpers are symlinks to that same binary and do not invoke
Bash.

Resume / session-id capture for external CLIs still depends on each tool's local
storage format, which differs across platforms.

## The test suite loads the machine or leaves files behind

The integration suite starts real processes — tmux servers, fake agents, the product — and an
on-access scanner (Microsoft Defender, macOS `syspolicyd` and Spotlight `mds`) inspects every
exec and every scratch file. Where policy allows, point `AE_TEST_TMPDIR` at a dedicated short
absolute directory that exists, and exclude only that one. Lower the process count for one run
with `NEXTEST_TEST_THREADS=4 just test`: the lane takes the least of that value and the free
cores, so a larger value changes nothing. `AE_TEST_THREADS=4 just test` sets the count exactly.

A lane that fails with `error: kept …` left a scratch root or a tmux server that outlived it;
the next `just test` retries the reap, which succeeds once the process holding it has exited.
A `note: kept …` line is the softer case: the sweep could not delete a root (a child was
still writing into it) and left it for the next lane — the lane's own verdict was unaffected.
Most roots from before the single scratch owner (`/tmp/ae*.<pid>.<tag>` and
`tmux -S /tmp/ae…/sock` servers) are never swept: remove them once, with no test running.

## A build fails with `sccache: error: Failed to create temp dir`

The error names a path such as `/tmp/ae-rust-test.<pid>.<tag>/tmp/sccache<random>` that no longer
exists, and only some crates fail, because a cache hit needs no temp directory. Your shell exports
`RUSTC_WRAPPER=sccache` (or `~/.cargo/config.toml` sets `build.rustc-wrapper`), and one per-user
sccache server then keeps the `TMPDIR` of the first cargo call that started it. If that call ran
inside a lane scratch directory, every cache miss in every session fails after the lane deletes
it. The repo does not use sccache, so the gate recipes (`rust-lint`, `rust-fuzz-check`, every
`_tmux-isolated` lane and the receipt step of `rust-check`) clear the wrapper for their own cargo
calls and cannot start the server.
Another tool, or a run from an older checkout, still can. Stop the server, and the next cargo
call starts a fresh one with a valid `TMPDIR`:

```
sccache --stop-server
```

## Where to look when things break

In priority order:

1. **`events.jsonl`** — the durable audit trail.
2. **`peek <agent>`** — see what the agent itself thinks happened.
3. **`peek _watchdog`** — watchdog's decision log.
4. **`meta`** — session metadata.
5. **`workspace.md`** — manifest agents are pointed at.

Almost every behavior in ae is observable from those five files.

## Filing a bug

A report without environment facts stalls on the first question, so gather these
before opening an issue (the [bug report form](https://github.com/clemens33/ae/issues/new?template=bug_report.yml)
asks for the same list):

- What happened, what you expected, and steps to reproduce — without a repro the fix is a guess.
- `ae version` output — pins the exact core the behaviour came from.
- `ae doctor` output — the environment checklist plus reboot evidence; the first thing a maintainer asks for.
- Platform (macOS Apple Silicon/Intel, Linux, WSL2, other) and OS version — WSL2 vs bare Linux decides whole failure classes.
- `tmux -V` — the floor is 3.4, and 3.4 vs 3.5+ splits mouse handling.
- Terminal emulator + version and `$TERM` / `$TERM_PROGRAM` / `$COLORTERM` — synchronized output and colour support decide flicker bugs.
- Locale (`locale`, UTF-8 or not) and terminal font — glyph width and alignment live or die here; required for any rendering, flicker, glyph or alignment report.
- Agent harness(es) in the session and their versions (`claude --version`, `codex --version`, `grok --version`, `muse --version`, `agy --version`, `opencode --version`) — resume and capture behaviour is per tool and per version.
- `[workspace]` look settings in effect: `palette`, `icons`, `theme`, `motion`, `layout` (or "defaults") — the status line you see is drawn from these.
- Session shape: single agent, lead-pair, or with workers, plus the profiles used — routing and delivery bugs depend on it.
- Relevant `~/.ae/config` lines and logs if they add anything — and redact first: never paste tokens, `auth.json` contents, credentials, or transcript text; strip private `config_home` paths.

One snippet prints most of it on macOS, Linux and WSL alike:

```bash
uname -srm; tmux -V; ae version; ae doctor
locale; printf '%s\n' "$TERM" "$TERM_PROGRAM" "$COLORTERM"
grep -qi microsoft /proc/version 2>/dev/null && echo WSL2
sw_vers -productVersion 2>/dev/null
. /etc/os-release 2>/dev/null && echo "$PRETTY_NAME"
# redact tokens, credentials and transcript text before pasting anywhere
```

## The codex busy steer is off

`ae chat` of the orchestrator prints `codex busy steer is off: <reason>; messages wait until the turn ends`. No message is lost: each one is typed when the running turn ends. The line appears once per chat window and again when the reason changes. `ae app` and `ae web` show the same line above the composer for as long as the steer is off.

The reason comes from the start of the orchestrator's main seat. To read it without these, look at `steer_off.main`, `steer_off_start.main` and `version.main` in `~/.ae/sessions/orchestrator/meta`. They explain the running start only when all of this holds:

1. `steer_off_start.main` is there. It reads `main:<launch id>:<pid>:<process start>`.
2. Its launch id is the value of `launch_id.main`.
3. When `launched.main` is there, it reads `main:<launch id>:<pid>` with the same launch id and pid.
4. `LC_ALL=C ps -o lstart= -p <pid>` prints that process start. ae keeps only its letters and digits.

When one of these fails, ae has no proof for the running start. The rows can be left from an earlier start, or the running start could not write its own.

| Row | Line in the chat | What to do |
|---|---|---|
| `steer_off.main=version` | `codex <release> is not measured (measured: …)` | Update ae when a release admits that codex, then restart the seat. Until then messages wait. |
| `steer_off.main=version` | `the codex version is unknown (<why>)` | Run `codex --version` in the seat's environment. Restart the seat when it answers. |
| `steer_off.main=directory` | `codex starts in another directory than ae recorded` | Remove `resume`, `fork` or `agents` from the profile's command, or start the seat in its recorded work directory. |
| `steer_off.main=config` | `a codex config file cannot be read whole` | Correct the codex config files. ae reads each one up to 1 MiB, and a `-C`, `--worktree` or unnamed profile in the command counts too. |
| `steer_off.main=keymap` | `the codex config binds Enter, submit or queue` | Remove the bindings of submit, of queue and of plain Enter from the codex config. An empty `queue` binding counts too. |
| `steer_off.main=title` | `the codex config sets the terminal title` | Remove `tui.terminal_title` from the codex config. |
| none that passes the four checks | `ae has no valid record of this start` | ae cannot prove whether the steer is on, so it stays off. Restart the seat once. One possible cause when the line comes back: the profile changes the environment (`env -i`, `env -u`, `AE_VERSION`), so ae cannot ask which codex it starts. |

The steer is on when `steer_check.main=2` stands beside a `steer_start.main` row of the running start. That row reads `<release> main:<launch id>:<pid>:<process start>`. Check its launch id and its process as in steps 2 and 4. `launched.main` does not count here. A start that an older ae recorded has no such row, so the chat says that ae has no valid record. Restart the seat once after the upgrade.
