# Telegram bridge

> Machine-global daemon that connects ae shared chat to one Telegram chat. By default it forwards the proven orchestrator's chat; with no proven orchestrator seat it forwards every running session's chat ([What it does](#what-it-does)). When `allowed_user_ids` is set, the bridge routes phone messages into shared chat.

## What it does

**Outbound (ae → chat):**

- In the default `scope = orchestrator`, each pass checks the same role census as inbound routing. If the census proves a seat, the bridge forwards its chat by canonical session directory and includes any running session listed in `also`. A stopped but proven seat still sets the scope. Without a proven seat, or with `scope = all`, the bridge forwards every running session's chat. A session needs a lead pair to forward.
- Forwarded rows carry the label `[session] <speaker>`. They include asks typed in chat or `ae app`, answers, and chat lines from the lead pair, watchdog or ae itself. The global `[workspace] relay_replies = on` adds the orchestrator's raw relay answer lines to its forwarded chat. Telegram and Teams skip a relay receipt only for the outcome `sent`. [Chat forwarding](../chat.md#telegram)
- The bridge sends a seat's plain `say` without sound, even when the report is urgent. It uses the same rule on every retry. Every other message keeps the chat's usual sound settings.
- A reply to an ask sent from Telegram can reach the phone from any session while this bridge process remembers the ask. Phone asks stay out of Telegram echoes while the bridge remembers them. After a bridge restart, a pending answer from a session outside the configured scope can stay in ae chat and the app.
- Persists a per-session byte cursor, so a restart does not replay what was sent; see [Restarts](#lifecycle-and-auto-start) for the cutoff a start applies.
- Runs as a background tmux session named `ae-telegram`.
- **Reply to a forwarded message in Telegram** to ask the shared chat it came from — the two-way loop.

**Inbound (chat → ae):** enabled only when `allowed_user_ids` is set (see [Inbound commands](#inbound-commands-chat--ae)). The bridge submits each authorized message as an ask in the session's shared chat. It never pastes a message directly into a seat. With no `allowed_user_ids`, the bridge stays outbound-only.

See the [bridge protocol](../internals/bridge-protocol.md) for the substrate it builds on.

## Dependencies

The bridge needs **only a configured ae core** — it *is* the ae core binary, run in a background tmux session. There are no extra CLI dependencies. On a machine with no usable core, the public command refuses every operational command — `ae telegram start`, `ae <name>`, `ae list`, and `ae stop` alike — before any operational code runs, naming `ae upgrade` as the repair path. `ae upgrade` and `ae version` remain available so repair and version queries survive breakage.

```bash
ae doctor              # reports telegram.core OK/WARN when telegram is configured
```

## Setup

There is no setup command. Do these steps once, after you create a bot with [@BotFather](https://t.me/BotFather):

1. Create the token file and restrict it while it is still empty:

   ```bash
   mkdir -p ~/.config/ae
   touch ~/.config/ae/telegram-bot.token
   chmod 600 ~/.config/ae/telegram-bot.token
   ```

2. Put the bot token into that file with your editor. ae refuses a token file that the group or other users can access.
3. Add a `[telegram]` block to `~/.ae/config` with your numeric Telegram chat id. Add `allowed_user_ids` only if you want to send messages from the phone.

   ```toml
   [telegram]
   token_file = "~/.config/ae/telegram-bot.token"
   chat_id = 123456789
   allowed_user_ids = "123456789"
   ```

4. Run `ae telegram start`. If `token_file` or `chat_id` is missing, or the token file is unusable, it refuses before it records anything. Otherwise it records `enabled = true` and then tries to start the bridge. The start can still fail, and `enabled = true` stays recorded. `ae telegram status` shows the intent and the runtime state.

Optional keys:

| Key | Default | Purpose |
|---|---|---|
| `scope` | `orchestrator` | `orchestrator` forwards the proven seat's chat and any `also` sessions. `all` forwards eligible chat from every running session. |
| `also` | Empty | Comma-separated exact session names or full UUIDs. Names are case-sensitive and UUIDs are case-insensitive. Each entry must match one running session to add it. |
| `allowed_user_ids` | Empty | Comma/space list of Telegram numeric user ids permitted to send **inbound commands**. Empty → inbound disabled (outbound-only). |

Restart the bridge to apply `scope` or `also` changes. Invalid settings and repeated keys refuse startup with the file and line. Rows skipped by scope stay in the session journal and advance its outbound cursor.

Set `enabled = false` (or remove the block) to disable autostart without uninstalling.

## Sending a report

The owner permits each topic in the global `[telegram]` section, for example `allowed_file_topics = "#ae-research"`.
The [report command](commands.md#send-a-telegram-report) sends one silent document to that section’s chat.
Only the recorded lead or colead in that session on its own server can use it. Teams has no file delivery.
Telegram must be enabled. A proven stop refuses the file. Unknown daemon status alone does not decide access.
The default scope requires one proven orchestrator and admits its session and running sessions selected by `also`.
Explicit `scope = all` admits every session with a proven sender. Only the explicit topic gives permission.

Choose a self-contained `.html` or `.md` report of at most 10,000,000 bytes. Use nonempty UTF-8 text.
The caption, including the session, speaker and topic, must fit in 1,024 UTF-16 units.
Use a regular file with one link. Avoid links, `..`, hidden names, credential stores and Library.
A checkout may contain `.local` for reports. Your home directory’s `.local` stays private.
ae scans the name, caption and file for obvious secrets. The scan can miss secrets. Review the report before sending.

Before upload, ae records the text, topic, safe filename, byte count and SHA-256 in the session journal.
The entry records an attempt. Neither bridge forwards it. Telegram receives the same bytes ae scanned and hashed.
Each invocation makes at most one upload. A refusal can include the delay Telegram requested on HTTP 429.
The entire request has 30 seconds. A timeout leaves delivery unknown.
The text bridge keeps its own retry schedule. Files have no background retry or replay.
If delivery is unknown, check the chat before another attempt. Exit zero means Telegram accepted the document.

## Inbound commands (chat → ae)

Inbound is active **only when `allowed_user_ids` is non-empty**. With no allow-list, the bridge is outbound-only.

**Trust boundary.** Every incoming message must satisfy **all** of:

- `from.id` is numeric and listed in `allowed_user_ids`,
- `chat.id` equals the configured `chat_id` (the 1:1 control channel),
- the chat is `private`.

Anything else is silently dropped. Commands are never accepted from groups or any other chat, even from an allow-listed user.

**Forwards and bots.** If you forward someone else's words or send text through a bot, ae quotes every line as data.
The selected chat receives the question. With no selection, the orchestrator receives it.
The bridge ignores routing prefixes, replies and commands in that text. It refuses a restart order in every forward, including your own.
The seat can answer questions about the quote. To give an order, write a separate message yourself.
ae treats a forward as your words only when Telegram identifies your account as the original author and the sender details agree.
Older journal records lack this distinction.

**Send a new message to correct a question.** The bridge never acts on an edit.
If an admitted edit includes text or a caption, the bridge asks you to send a new message.
This applies even if the original predates startup. A metadata change can trigger the reminder even when the words stay the same.
The bridge silently ignores edits without text or a caption.
The same confirmation and retry rules apply as for an addressed refusal. A replay can repeat this reminder.

**Send text.** For example, if you send a photo, the bridge replies `Your message (photo) was not passed on. Please send it as text.`
The bridge mentions the caption if any item has one. Each album gets one reply per poll.
The same rule covers voice, audio, video, video notes, documents, stickers, locations, contacts, polls, animations, dice, stories, checklists, rich messages, paid media, games and invoices.
The bridge ignores service messages and other unlisted content.

The bridge asks each question in **one session's shared chat** — admitted, capped at ten open asks and routed between the lead pair under the [Telegram rules](../chat.md#telegram). Plain text with no selection goes to the orchestrator seat and to no other session, not even when only one is running:

1. **Reply-to-routing.** **Reply** (Telegram swipe-reply) to any message the bridge forwarded and your message is asked in the chat of that message's session (of the seat that spoke it, when it is a lead-pair seat). It wins over `@session` and the selection below. A reply the bridge cannot route — one whose quoted message carries no recognizable session label, such as a photo, a sticker or a message from another chat — is answered `Couldn't tell which session that was a reply to` and never becomes a default ask.

   For a plain swipe reply, the seat sees one line labelled `> Telegram quote` after the reply command. The bridge takes the text of the original message, including a decision title when present, and skips the routing header. It replaces line breaks and control characters with spaces. The excerpt holds up to 240 Unicode characters, including a final `…` if cut. A routing header alone adds no quote. Only your answer counts as your words for decisions and owner orders.

2. **Compact prefix — `@session <msg>` or `@session:seat <msg>`.** Asks that session's chat once, without changing the selection.
3. **Selection — `/use <session> [seat]`.** Plain messages (no slash, no `@`) then go to that session's chat; `/use` shows the selection; `/use clear` drops it, and plain messages ask the orchestrator again. A selection whose session stopped, or whose seat is no longer in the lead pair, is refused rather than redirected. An unreadable selection is refused too, and the answer names `/use clear`.
4. **Default — the orchestrator seat.** With nothing selected, a plain message is asked in the orchestrator seat's chat, exactly as a plain message to a selected session: the same admission, the same cap of ten open asks and the same reply threading back here. The seat is the session the role census proves, the one the settings menu's orchestrator control uses: `meta_agent=true` together with the seat overlay. It is found by its canonical state directory, never by its name, so a renamed seat works, while a workspace that carries only the role bit and a worktree session that shares the seat's name do not. When the seat cannot take the message, nothing is sent and the chat gets one line that names the cause and the alternatives `@session` and `/use`. The causes are: no seat recorded, a role claim that cannot be proven (damaged, duplicate, or without the seat overlay), the seat not running, and the seat having no lead pair. For the last two, the line also names [`/orchestrator restart`](#restarting-the-orchestrator). The daemon never redirects the message to another session.

**Precedence for your own words** (per message, after trimming): starts with `/` → **always a command** (even sent as a reply); else a reply → that message's session, or the refusal above; else `@…` → that session; else plain text → the `/use` selection, else the orchestrator seat, else the refusal of rung 4. Who is authorized does not change: the allow-list and the private-chat rule above apply to every rung.

**Grammar (explicit commands):**

```
/help                                       show this list
/list                                       running sessions: name, session_id[:8], last activity
/board                                      every board item and live row in scope
/board backlog                              parked items alone
/quota                                      cached quota by account, with resets and freshness
<msg…>                                     (no slash, no @) ask the selected session, else the orchestrator
/use <name|id-prefix> [seat]                select a session for plain messages
/use                                        show the selection
/use clear                                  drop the selection (plain messages ask the orchestrator again)
/session <name|id-prefix> ask  <seat> <msg…>    ask that session's chat, for that seat
/session <name|id-prefix> send <seat> <msg…>    the same ask (the old spelling still works)
@session[:seat] <msg…>                      ask that session's chat once
/orchestrator restart                       restart a stuck orchestrator, or start a stopped one
```

- `<name|id-prefix>` resolves only against **running** sessions (exact name, or a unique `session_id` prefix). Two matches, none, or a stopped session refuse with nothing sent.
- `[seat]` must be one of the session's **lead pair** (`lead` or `claude:lead` alike); a worker is refused.
  With no seat specified, the bridge follows your newest open ask if its seat can take the line, even while busy.
  Otherwise it applies the busy and quota rules. Only `ae app` gives a single current `waiting-user` card priority.
- An ask is recorded as the chat's own (`human:chat` on screen), so the seat answers it with the reply command it carries, and that answer is forwarded back here.

**Command menu.** When inbound is enabled, the daemon registers the slash commands (`/list`, `/quota`, `/board`, `/use`, `/session`, `/help`, `/orchestrator`) with Telegram (`setMyCommands`) on startup, so they show up in the chat's `/` menu — no need to memorise the grammar. Best-effort: a registration failure is logged and ignored.

`/quota` answers from locally held evidence, with effective usage, each window's reset and observation age, and stale or limit notes. It never refreshes vendor quota or calls a model. agy says `not checked`: asking it runs the agy CLI, which this view never does. Long replies end with the number of scopes not shown in full.

`/quota` names up to two accounts with weekly quota to use first, earliest reset first.
For example, `Use first: claude-p, 78 % free, resets in 6h03m.`
The newest reading of each weekly limit for the account must be at most 15 minutes old.
It must show at most 50 % effective use with at most 36 hours left, or 70 % with at most 12 hours left.
If the latest reading of the second Codex weekly limit (`codex_bengalfox`) is older than 15 minutes, ae omits that account from the suggestions.
Weekly limits that name a subscription tier (Grok, Muse) count. Limits for a specific model do not count.
The line shows the smallest free share and the earliest reset.
A spend cap, an exhausted account window or credits covering the weekly limit suppress the line.
The suggestion only changes the reply.

**Replay safety.** The daemon advances its `getUpdates` offset (persisted in `~/.ae/telegram/tg_offset`) only *after* an update is durably handled. Each ask's request id is derived from its Telegram update, so an update replayed after a crash finds its recorded ask and is not asked again. An authorized target that stays undeliverable gets a bounded give-up: after a bounded number of retries the daemon sends the text back to the chat, names the last refusal the delivery gave and [the recovery command](#restarting-the-orchestrator) and, *only once Telegram accepts that notice*, advances — so one dead pane can't stall the queue, and nothing is dropped without a delivered notice. The refusal of an unavailable orchestrator default is held the same way: it is sent confirmed, and the offset advances only once Telegram accepted it. Delivery is at least once, never exactly once; the windows that can repeat one message are listed in [the chat's Telegram section](../chat.md#telegram).

For a bad destination, reply, selection or command, the bridge waits for Telegram to accept the refusal.
By default, after six failed attempts the bridge also asks you to send a new message or use `/help`.
It retries both until Telegram accepts one. A blocked update delays later messages.
A valid restart order can still run ahead, but a malformed update number can cut the search short.
The default seat keeps its original handback. Help, list, selection status and acknowledgments remain best effort.
If a send response is lost or the bridge stops before saving the offset, the bridge decides again on replay.
You can see both a refusal and a delivered ask if the session starts between polls.

In the `ae-telegram` pane, look for `update`, the update number and a result after each saved offset.
The result is `routed` for a handled request, `refused` for a confirmed routing refusal,
`ignored` for a policy drop or old message, or `given-up` for an accepted handback.
After the bridge handles or refuses a decision command, the line also names the outcome,
the decision and the option or `explain`. An ignored update or an ask that exhausts
the retries to save its guard record keeps only the result.
For example, `refused changed D33 2` means the question changed before the bridge could send option 2.
A confirmed media notice gets `routed` and a confirmed edit reminder gets `refused`.
A crash or a failed pane write after the save can lose the line. The pane keeps no durable history.
A single pass can end before confirmation, so repeated single passes can stall on the same update.

## Talking to the orchestrator

The [orchestrator seat](commands.md#ae-orchestrator) is where plain messages go by default: with no `/use` selection, your plain messages are asked in its chat (`objective: …`, `status`, `what next`, … are plain messages). `/use <session>` selects another session, `/use clear` returns to the seat, and `@session <msg>` asks any session once. Its `say` reports reach you as `[orchestrator] …`. When the seat is stopped or cannot be proven, you get the one-line refusal of [rung 4](#inbound-commands-chat--ae), never a redirect.

## When your message is not delivered

An ask whose delivery refuses it, for example because the seat's composer holds an unsent draft, starts a **blocked episode** for its target in `~/.ae/telegram/blocked.json`. When the episode is 3 minutes old, the bridge tells the chat **once**: the target seat, since when (UTC), the last refusal as the delivery gave it, and `/orchestrator restart`. The alarm changes nothing about what is delivered: every guard stays, and the message keeps its ordinary retries and give-up. The one exception: after a successful [restart](#restarting-the-orchestrator), an owed ask of the orchestrator's session starts its retry count again.

A message that never reaches a delivery starts no episode, because it is answered at once. A stopped orchestrator seat, or one that cannot be asked, gets the [rung 4](#inbound-commands-chat--ae) refusal with `/orchestrator restart`. A vacant or unproven seat and an unresolved `@session` get their own refusal. A delivery whose outcome ae cannot tell is reported as `pasted …, submit not confirmed` and starts no episode either.

An episode ends when its target takes an ask, when a restart brings the orchestrator's session back, or **12 hours after its last refusal**. ae sees no other recovery, such as a draft cleared at the keyboard, so without the last bound the next block of that target would never be told.

## When the orchestrator goes quiet

The bridge checks the orchestrator once a minute, independently of tmux and the fleet listing.

- After **10 awake minutes** without a completed watchdog scan, the bridge warns you even if the seat was idle.
  A failed automatic restart that left the seat down triggers a warning at the next check.
  Use `/orchestrator restart` to start the seat again.
  A deliberate stop, an end or a disabled watchdog cancels the scan check.
- After **30 awake minutes** without an answer to a Telegram question for the main seat, the bridge warns you once.
  It identifies an accepted question. Only a matching reply or withdrawal closes the question.
  Stopping the seat does not cancel the question.
- If the role becomes ambiguous for 10 awake minutes or the guard records remain unreadable for 30, ask a lead to inspect them.
  The bridge leaves damaged records in place. A lead must repair them before the bridge can record new questions.

The bridge counts observed awake time across restarts on the same boot. It excludes sleep and gaps between processes.
A reboot starts the count again. It does not clear a warning that Telegram already accepted.
The bridge checks the destination again before each retry. A crash before it records acceptance can repeat a notice once.

If a question arrived but the bridge cannot record it, the bridge retries up to the normal inbound limit.
A queued restart order can still run. At the limit the bridge warns you that it cannot watch for the reply and continues with later messages.
If Telegram refuses that warning, the guard retries one pending warning per minute, up to the normal inbound retry limit per warning.
**A bridge restart can lose this warning** because only the running bridge holds it in memory.

## Restarting the orchestrator

`/orchestrator restart` (or `/orchestrator@<bot> restart`) from the authorized private chat restarts the orchestrator seat: a running one is stopped and started again from its record, and a stopped one is started. The bridge does it itself, so it works when no seat answers. It restarts nothing else, and any other `/orchestrator …` line gets the usage line.

- **It sends no key and no text into a pane, and clears no draft.** A restart ends the pane, so **an unsent draft in the orchestrator's composer is lost**. The reply says so.
- The bridge proves the seat first: the role census names one session, its record holds one session uuid and a positive tmux server, and a running seat is proven live. The stop is the bound stop of that incarnation; a seat that declares `working`, `waiting-agent` or `blocked` does not refuse it, since the owner ordered it. The start is the unattended resume the settings menu runs, with the bridge's own state root and config.
- **Any doubt refuses** with `ae: restart REFUSED — <why>. Nothing was changed.` Refused are also a forwarded message, one sent through a bot, and an order more than 10 minutes old (send it again).
- If the stop ran and ae cannot prove the seat stopped, nothing is started. If it stopped and the start failed, the reply says `ae: restart FAILED — …`: send the command again, which starts the stopped seat.
- **One order, one act.** The bridge records the order in `~/.ae/telegram/recovery/` before anything acts. A replayed update gets the first answer again; a record without an answer is never run again.
- The orchestrator's own journal holds `orchestrator-restart` before the act and `orchestrator-restart-result` after it, each citing the order's id.
- **A restart order does not wait behind a stuck message.** While an earlier message is retried, the bridge reads ahead and carries out restart orders within the 100 updates from the owed one. An order queued further back waits until that message is delivered or given up.

An agent seat can carry out the same restart on your word: [`ae orchestrator --restart`](commands.md#ae-orchestrator).

## Decision commands

When the orchestrator has a lead pair, the bridge sends a separate message for each new or changed DECIDE item. Each numbered option has a command. Tap an option once to answer. For example, the command for option 2 of D33 asks the orchestrator's lead exactly `D33 2`. Commands from older messages that start with `/send_d` still work.

The reply names the choice in words and says whether the bridge sent it, held the paste or could not confirm submission. If you tap again after the journal proves an answer, the bridge shows the recorded choice. To change it, type the decision number and another option, for example `D33 1`.

**Explain** asks `D33 explain?` immediately, even after an answer. For a question without numbered options, type `D33 <answer>` with your own answer.

If later messages bury a decision, send `/board`. When the orchestrator has a lead pair, each open DECIDE item repeats its option commands and marks any recommendation. For a question without options, the page gives a typing hint. Without a lead pair, the page omits both commands and hints. If the journal proves a choice, the page shows the answer in place of the commands. **Explain** appears only in the separate decision message.

Only authorized senders in the private chat can use the commands. A forward or a message through a bot has no effect. Commands always go to the current orchestrator and ignore replies and the `/use` selection. A swipe reply with plain text selects the chat and seat in the message header.

Each command checks the board again, including after a busy seat. If the question, options or links changed, you get the current message. A closed question or an unreadable board stops the command. The same number, text and links restore the same commands, even under a successor. If the journal proves a choice since the last addition or change, the bridge shows that choice and declines a second one. Without that proof, a send works like a typed answer.

## The board message

The orchestrator seat sets the board with its `desk` helper ([Helpers](helpers.md#board)). The bridge keeps **one** message in the configured chat that shows the [orchestrator's board](../app.md#orchestrator-board), edits it in place when the board changes and pins it without a notification. It is sent only for the orchestrator seat the role census proves while a running session of that name stands in the seat's own directory: a running session of the same name elsewhere is no source, and the bridge prints `desk skipped: running session <name> is at <dir>, not the census-held <held>` once per episode. The outbound scope does not apply to the board itself, because the board is not a chat event. A board that cannot be read leaves the message as it is and prints `the pin keeps its last text`.

Below the board the message shows the live part of the fleet. After `LIVE  as of <time>`, `unboarded: N, oldest <age>` counts the obligations missing from the board, using the `desk check` rules. An obligation counts only when the outbound scope admits its session. A relay needs both its origin and target in scope. The line is omitted when the count is zero or the evidence needed for it is unavailable. Each session has `running workers` and `open asks to you` counts, one row per seat and one per open ask to you ([Chat](../chat.md#what-it-shows)). A seat row gives the standing observed condition and its detail, or the declaration if there is no observation. The time reads `since HH:MM` (UTC) when known.

`/board` reads the whole board and the live rows in the same scope as the pin. Each question, its decision commands and its links stay on one page. The pin omits the decision commands. `/board backlog` reads the parked items alone. The bridge sends pages in order and waits for Telegram to accept each one. A refusal retries the answer from the start, so earlier pages can repeat. At the retry limit the bridge names the failed page.

After twelve hours, COMING, RUNNING and WAITING items show `unchanged N h` when the journal proves the last change. The pin samples ages on the hour. `/board` uses the request time.

In `/board` an open question also says how long it waits, such as `waits 12 min`, `waits 3 h` or `waits 2 days`, when the journal proves when it was added. A later change of its words does not restart the time. An open ask to you says the same in its live row. Nothing shows in the first minute or for an answered question. The pin shows none of these, because it would change every minute.

The outbound scope chooses the sessions. The default is the orchestrator's session, `also` includes the named sessions, and `all` includes every running session. The pin samples the fleet at most once a minute. It edits the message when a row changes. With unchanged rows it edits only when the sample the message shows is at least five minutes old and a newer sample is available, also across a restart. With no board set there is no message. The pin reserves room for the unboarded summary when it has one. The bridge keeps the `LIVE` line and the session rows that fit, then the line `… N more: /board` when it cut session rows. With no summary and too little room for the `LIVE` line and the notice, the live part is left out.

The message never shows the backlog: the bridge reads the board only from `desk-record`, so a parked item counts toward no line of the message and no `… N more` count. The message is HTML: a heading per section, short labels that open the full web links and `file` for local paths, link previews off, at most 3900 units of markup. Whole items are left out from the end (LINKS first) and a line says `… N more: /board`.

Each pass makes the calls the board needs, each independent of the others: send (no message yet), edit (the shown text differs), pin (not pinned yet). A failed send or edit waits 1 s, doubling to a minute, and a pin waits 40 s, doubling to ten minutes; a longer `retry_after` wins. A refusal (403, `chat not found`, no right to pin) keeps the message. Only an edit answered with HTTP 400, `error_code` 400 and `message to edit not found` clears it, and the next pass then sends a new message. `message is not modified` is a success. A restart keeps the message.

The checkpoint `desk-pin` holds the chat, the message id and whether it is pinned; `desk-pin.shown` holds the text the message shows, bound to that chat and message, so an unchanged board costs no call after a restart. A `desk-pin` the bridge cannot read **holds** the board: no call is made and the bridge prints the one line `desk pin state <path> unreadable (<why>): holding`. Repair or remove the file. `ae telegram status` shows the row `board:` (`none yet`, `no message yet (chat <id>)`, `message <id> sent, pin pending`, `message <id> pinned` or `HOLD - <why>; repair or remove <path>`) and never writes. A message Telegram accepted whose checkpoint cannot be written stays in memory and is told on stderr, and the pin waits until the disk takes it.

## Commands

```bash
ae telegram start      # spawn daemon, persist enabled=true
ae telegram stop       # kill daemon, persist enabled=false
ae telegram status     # show runtime + intent + deps + token validation
```

`start` is idempotent. `stop` does not error when the daemon is already stopped. `status` prints both the persisted intent and the current runtime state.

## Lifecycle and auto-start

The daemon is **per-machine**, not per-session. A single instance serves every ae session on the host.

| Trigger | Behavior |
|---|---|
| `ae telegram start` | Spawn daemon now, persist `enabled = true`. |
| `ae <name>` (start or resume) | If `enabled = true` and the daemon is not running, spawn it — the spawn resolves the ae core and a missing/unusable core is a one-line stderr warning. **Never blocks session start** — any failure is a one-line stderr warning, agent launch continues. |
| `ae telegram stop` | Kill daemon, persist `enabled = false`. |
| Watchdog | While any session's [watchdog](../internals/watchdog.md) is running, it best-effort revives the daemon every 120 seconds (fixed) if `enabled = true` and it died. Idempotent + respects the `enabled` flag, so a deliberate `ae telegram stop` is **not** undone. This is the closest thing to supervision without systemd — see below. |
| Reboot | Daemon dies with tmux. Next `ae <name>` (or a running watchdog's supervision tick) triggers the autostart hook. What was written while it was down is subject to the start cutoff below. |

**Each start fixes a cutoff ten minutes before startup.** Older outbound chat stays in the session journal.
The startup notice and `~/.ae/telegram/backlog.log` count only old chat rows the bridge would otherwise forward.
The bridge retries recent rows that failed to send.

The bridge saves older phone text in `~/.ae/telegram/stale-inbound.jsonl` before it sends one notice per start. Resend any question you still want answered.
If Telegram refuses this notice or a request to send media as text, the bridge holds the update and retries.
At the retry limit, Telegram must accept the notice or the give-up message before the queue advances.

**Watchdog supervision (best-effort).** The per-session watchdog re-runs the autostart check every ~120s (fixed; the internal `--tg-supervise-secs` flag changes it, `0` disables), so a crashed daemon is revived within a couple of minutes **as long as at least one session's watchdog is alive**. start / stop / supervise serialize on a control lock (`~/.ae/telegram/control.lock`) and the revive re-checks `enabled` under that lock, so a deliberate `ae telegram stop` is never undone by an in-flight tick, and concurrent watchdogs across sessions don't fight. The supervise call inherits the session's tmux server, so multi-server setups revive on the right server. This is not a hard supervisor: if every session is stopped (or `ae watchdog` is off everywhere), nothing watches the bridge.

> **No crash-loop backoff (yet).** If the daemon exits immediately while `enabled = true` (e.g. a bad token slips past validation), each running watchdog will keep re-spawning it on its ~120s cadence — visible as the `ae-telegram` tmux session repeatedly reappearing and dying. It won't duplicate daemons (a single tmux session name is the guard), just churn. `ae telegram stop` halts it.

**systemd supervision is deferred.** For a *hard* guarantee independent of running sessions, a user unit would need a foreground daemon mode (`ae telegram start` currently spawns the tmux session and exits, so `Restart=on-failure` can't catch a crash). That's Stage 5 (see [issue #1](https://github.com/clemens33/ae/issues/1)).

To have the bridge alive before the first `ae <name>` of a session, run `ae telegram start` from your shell login (e.g. `~/.bashrc`, `~/.config/fish/conf.d/`).

## State files

There is **one** bridge implementation: the ae core binary, run in the
`ae-telegram` tmux session.

| Path | Purpose |
|---|---|
| `~/.ae/telegram/decide-told` | Chat, decision number and question code for each current decision Telegram accepted. A lost checkpoint or an uncertain send can repeat a message. |
| `~/.ae/telegram/tg_offset` | Durable inbound `getUpdates` cursor. Advances only *after* an update is durably routed — at-least-once (see **Replay safety**, above) |
| `~/.ae/telegram/current_target` | The `/use` selection: `<session>\t<seat>`, `*` when the bridge chooses the seat |
| `~/.ae/telegram/bridgeguard.json` | The scan obligation, open Telegram questions, awake time and notice receipts (0600). |
| `<session-meta>/.watchdog-scan` | The [last completed main scan](../internals/watchdog.md#orchestrator-scan-for-the-telegram-bridge), bound to the session UUID and launch (0600). |
| `~/.ae/telegram/blocked.json` | The [blocked episodes](#when-your-message-is-not-delivered): target, first and last refusal, the reason and whether the chat was told. A file that does not parse reads as empty |
| `~/.ae/telegram/recovery/` | One file per restart order, from the phone or a seat, written before it acts and holding what it came to; an order is never run twice (0600) |
| `~/.ae/telegram/desk-pin` | The board message: `ae-desk-pin 1`, the chat, then the message id and `pinned 0` or `pinned 1` once one was sent. Strict: a file that does not parse holds the board |
| `~/.ae/telegram/desk-pin.shown` | The text the board message shows, bound to its chat and message id (up to 16 KiB); a cache, a missing or mismatched one costs one edit |
| `~/.ae/telegram/stale-inbound.jsonl` | Older phone text, one JSON object per update (0600). The bridge checks for a saved copy before it appends, even after a restart. |
| `~/.ae/telegram/backlog.log` | One line per outbound pass that held rows back: time, session, count, cutoff; no text (0600) |
| `~/.ae/telegram/autostart-refusal` | Last autostart refusal as a fixed category, such as `settings-invalid`, `token-unreadable` or `spawn-failed`, with its UTC timestamp. The record remains after a successful start. |
| `<session-meta>/telegram-outbound.cursor` | Per-session outbound forward cursor `(inode, byte_offset)`, written beside each session's `events.jsonl` so restarts don't replay what was sent; a clean pass checkpoints past rows it skipped. There is deliberately **no** single global outbound file — progress is per session |
| `~/.ae/telegram/control.lock` | Serializes `start` / `stop` / `supervise` so concurrent watchdogs across sessions don't fight |
| `~/.config/ae/telegram-bot.token` | The Bot API token (chmod 600, owner-only) |

The bot token never appears in process argv or in any log: it rides the **URL path** (`/bot<TOKEN>/sendMessage`, `/bot<TOKEN>/getUpdates`) over TLS via the core's locked HTTP client (proxy off, https-only, no redirects, finite timeouts), and every surfaced API error is redacted before it is printed.

## Troubleshooting

**`ae telegram start` reports `Error: token file not owned by you`**
Reset ownership: `chown $USER ~/.config/ae/telegram-bot.token`. Or check the path matches what's in `~/.ae/config` (`telegram.token_file`).

**`ae telegram start` reports `Error: token file must be chmod 600`**
Fix perms: `chmod 600 ~/.config/ae/telegram-bot.token`.

**Daemon is running but no messages arrive**
The bridge runs in its own tmux session (`ae-telegram`), not as an ae agent — the `peek` helper won't find it. Read its live output straight from the pane:

```bash
tmux capture-pane -pt ae-telegram -S -100   # last 100 lines
tmux attach -t ae-telegram                  # follow live (Ctrl-b d detaches)
```

Likely causes: wrong `chat_id`, bot was blocked from the user side, network outage, or Telegram returned a 4xx (surfaced in the pane with the token redacted). Config-level problems (an unusable core, a bad token file) are caught up front by `ae telegram status` and `ae doctor`.

**Daemon won't stay up**
`ae telegram status` shows it not running. A startup refusal prints a single `ae: telegram: …` line to the `ae-telegram` pane before the daemon exits (missing/unreadable token file, wrong token permissions, no usable ae core, an uncreatable state dir). Autostart refusals are also persisted as a fixed redacted category and timestamp in `~/.ae/telegram/autostart-refusal`; `ae telegram status` and `ae doctor` show that last refusal even while the bridge is down. Note the pane is **not** a persistent log — it dies with the tmux session, so use the status/doctor row for the durable refusal record.

**The bridge can send reports but cannot read messages**

The first failed primary poll starts a timer. If another read fails at least 600 seconds later, the bridge warns the private chat.
It retries on each failed poll until Telegram accepts one warning. A readable poll, even an empty one or one waiting for delivery, ends the episode.
A broken offset file or missing, repeated or out-of-order update number counts as a read failure. The bridge saves each good update before the fault.
The wall clock can jump. A bridge restart clears the timer. Lost connectivity can delay or prevent the warning itself.

Look in the `ae-telegram` pane for `getUpdates` errors. Check connectivity, bot access, competing bridges and the saved offset.
The retry delay doubles from one second to one minute. After a response exceeds 64 KiB the bridge asks for one update at the same offset.
It returns to ten per poll after a complete read. Restart lookahead has its own limit and cannot clear the alarm.
A split album can get a reminder in each batch. One update over the cap can block the queue indefinitely.
The bridge never guesses an offset. Check the original chat for unanswered questions after service returns.

**Two ae machines run the same bot**
They'll fight over `getUpdates` (Telegram 409) and duplicate outbound messages. Use one bot per machine, or stop the daemon on the inactive host.

**Inbound command silently ignored**
Check `allowed_user_ids` includes your numeric id, that you're messaging the bot in a **private** chat, and that `chat_id` matches that chat. Any mismatch is dropped by design (logged in the daemon pane).

## What it does NOT do (yet)

- **Multi-platform.** Discord, Slack, etc. would be parallel commands (`ae discord ...`), not a generic bridge abstraction.
- **Rate-limit aggregation.** Each chat row becomes one Telegram message. A noisy session can hit Telegram's 1 msg/sec per-chat soft limit. Stage 5.
- **Multi-user / group control.** `allowed_user_ids` may list several ids, but commands are only accepted in the single configured private `chat_id`. Group chats and `allowed_chat_ids` are out of scope.
