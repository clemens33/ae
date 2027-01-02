# Session helpers

Every ae session has a directory at `~/.ae/sessions/<name>/` filled with helpers. Call one by its absolute path, or — when the session's name fits the current grammar — by the short form `ae @<session> <helper> …`. All of them are re-linked from the running ae binary on every start, resume, and `ae doctor --refresh`.

Each one is a **symlink to the ae core binary**. There is no script and no wrapper in front of it: the core reads the name it was invoked under to pick the entry, and the directory it was invoked from to find the session — or, in the short form below, the marked first word. The names and the argv are the contract — every agent in a live workspace calls them by name — and everything behind them is Rust.

## Two spellings, one helper

A helper has two accepted spellings. The short one names the session:

```bash
ae @my-feature send lead "review ready"
```

The link names its directory, and stays valid everywhere:

```bash
~/.ae/sessions/my-feature/send lead "review ready"
```

The path selects the session directory. The short form looks for that name
under the state root of the `ae` you invoked. If an installed `ae` ignores an
inherited `AE_HOME` that points elsewhere, it warns on stderr before the lookup.
For a checkout session, use its full helper path or the core path in the
seat's start text with `@<session>`. `@` is attached to the session name — `ae @ send` is not the short
form, and neither is `ae send`, which is still a word for the ordinary route.

**The short form takes canonical session names only.** The marker asks the
current grammar, `^[A-Za-z0-9][A-Za-z0-9_-]{0,127}$`, and nothing else. Commands
that address an *existing* session are more permissive: they also accept a name
retained from before that grammar, as long as it is already a real direct-child
directory. Such a session is reachable **by its link alone** — deliberately, so
the marker is not the one place a pre-grammar name gets normalised — and the
refusal prints the path spelling that works.
The short form refuses, exit 2, before it reads anything, when the marker names
no session, names one outside the session-name grammar, names no helper, or
names a word that is not one; and it refuses, exit 1, when that session has no
directory under the state root, or when what is there is a file, a socket, or a
symlink of any kind — dangling included. It never follows one and it never
creates anything.

**A bare helper name is still refused.** The session directory is the dirname of
the path you invoked, so a helper reached by name alone — put on `PATH`, or
copied elsewhere — has neither a path nor a marker to derive a session from:

```
$ send lead "hi"
ae: 'send' is a session helper — run it by its full path (<session-dir>/send) or as 'ae @<session> send …'; invoked by name it has no session directory to derive.
$ echo $?
2
```

It refuses rather than guessing. A helper that picked a session for you would eventually deliver one workspace's message into another.

**The typed session is not an identity.** `@<session>` selects the session a
helper acts *on*. Who you *are* is still the pane you are typing in, exactly as
it is through the link: a writer that needs a caller — `state`, `mark-done`,
`relay` — refuses from a shell with no pane whichever spelling you use, a
foreign pane stays foreign, and `--cross-session` still binds every delivery
helper. Naming a session buys no authority in it.

**A failed caller read is not a human.** With a pane and a usable `$TMUX`
server marker, ae re-asks one failed identity command once. If that observation
still fails, `send`, `ask`, `review`, `interrupt`, `memo add`, goal writes,
`spawn`, `retire`, `relaunch`, `reseat` and `refresh` refuse, exit 1, before delivery or
state changes, with no audit record. Retry from your own ae pane; in a shell
outside tmux, unset stale `TMUX` and `TMUX_PANE` markers before retrying.
A vacant pane can still use `send` as the human. Without a caller identity,
`ask` and `review` exit 1 before delivery. An orchestrator role refusal takes
precedence because the role also blocks `send` from outside the session.
Otherwise use `send` for a message that needs no answer.
Missing or partial markers and malformed `TMUX` keep their existing behavior,
including tmux bindings and popups that carry `TMUX` alone. Sender overrides
retain their existing behavior.
Watchdog start/stop apply the same refusal to their existing `--pane` owner
read, including an explicit `--pane` with `TMUX` alone; without a pane or usable
caller server they make no owner read. Read-only verbs add no caller guard.
Named targets also re-ask one failed identity command and refuse at resolution
if still unreadable, including `peek` and `focus`; raw pane targets keep their
existing admission checks.

When another agent hands you an exact `reply` or `send` command, run it
**verbatim**. Either spelling is meant to be pasted, not rewritten.

**Never write through a helper path.** `>`, `>>`, `chmod`, `cp` and `sed -i` follow a symlink, so `> ~/.ae/sessions/<name>/send` truncates the ae core binary rather than replacing a helper — and every session on the machine is bound to it. Reading through one is fine. If you need to replace a helper, delete it first, or just run `ae doctor --refresh <name>` and let ae re-link the set.

## Communication

| Helper | Purpose |
|---|---|
| `send <agent> <message>` | Deliver a message to another agent's pane (serialized with flock). Refuses a dead pane, waits out a busy or human-occupied input, pastes, and verifies the submit — see [How `send` delivers](#how-send-delivers). When it exits 0, stdout is one receipt line, `send to <agent> (pane %N): outcome: sent` or `outcome: uncertain`. |
| `relay <session[:agent]> --task <text> (--owner-input <ask-id> \| --quote <words> [--said <time>] \| --interim-ruling) [--context <text>]` | Send one tracked ask from the orchestrator to another session's chat. Choose one owner mode and supply a task. ae refuses the old plain form, non-orchestrator callers, self/world targets, seats outside the lead pair, a held chat lease or admission, a full relay cap (9) and a framed ask over 8192 bytes. `relay --status <request-id>` reads the result. See [Relay into a chat](#relay-into-a-chat). |
| `ask <agent> <question>` | Tracked request — embeds your identity and an exact reply command with a request id. Once the request is recorded as pending, an unconfirmed submit included, stdout is that id alone on one line (`id=$(ae @<session> ask <agent> <question>)`, or the full helper path); a refusal prints nothing on stdout. When ae cannot prove the submit, exit 0 included, the last stderr line says what was recorded, tells you not to resend and gives one command that checks the request. |
| `review <agent> <request>` | Like `ask`, but with the critical-review prompt template (findings-first, BLOCKER/IMPORTANT/NIT); prints its request id the same way. Reviewers never edit the subject. A BLOCKER names the input or state, wrong result and command or test that would fail. Without all three, mark the finding unproven. It cannot block alone. |
| `reply <request-id> <message>` | Reply to a logged `ask` / `review` by request id. ae checks the stored **slot** and session when the request records a slot. `--as <agent>` cannot bypass the slot or session check or change the [verified cross-session sender](#cross-session). When a request has no slot, ae checks only the assigned name. Passing that name with `--as` satisfies the name check. For a [missing or withdrawn id](#reply-contract), check stderr. When it exits 0, stdout is one receipt line, `reply to <agent> (pane %N): outcome: sent` or `outcome: uncertain`, or `reply to <sink>: outcome: recorded` when the asker is a chat or another event-only sink. |
| `withdraw <request-id> <reason>` | Close your own open `ask`, `review` or spawn brief with one `cancel`. ae checks the stored asker slot and session id. A blank reason exits 2. A closed request normally exits 1. For a cross-session request, ae copies the same record to the other ledger. A failed copy leaves your cancellation in place and exits 1. After a failed copy, run the same command again to copy only the original record. If the newest opening there differs or the ledger would ignore the record, ae refuses the copy and writes nothing there. After a refused copy, a retry changes nothing. You can leave that ledger alone. Only a new withdrawal after all required writes can [notify the target](#withdrawal-notices). |
| `accept <request-id> <note>` | Take on an `ask` / `review` / `assign` sent TO you: records one `accept` and pastes nothing. The request stays open — your reply is still owed — but it no longer counts as `unanswered`. The caller is verified as for `reply`. A first accept is refused when a journal that ae reads for it proves that the asker or the target retired, or when the journal of an asker in another session is missing or unreadable. If that journal can be read but does not hold this request, the accept is recorded here only, with an error when it holds another request under the id. Accepting again skips the retirement check and only completes a missing copy; it exits 1 when that fails. |
| `requests [mine\|inbox\|all] [--limit N]` | Inspect `pending` (`accepted` once its target accepted it), `replied`, `cancelled` or `retired` request state from `events.jsonl` without peeking panes; `retired` means either party's seat closed it without a reply. Columns are STATUS, TYPE, ID, AGE, FROM, TO and SUMMARY. AGE of a pending row (accepted or not) is the time since it opened; AGE of a closed row is the time since the first record that gave it that status, so a follow-up reply or a second withdrawal does not restart it. It reads `45s`, `12m`, `3h`, `2d` or `>7d`, and `-` when that record has no readable time. Every view shows all pending requests and the newest 10 closed ones by default. `mine` and `inbox` mark pending requests from earlier seats in your slot and omit their closed requests. `--limit N` changes the closed count. `--limit 0` shows the full history, including earlier seats. The footer counts hidden rows and gives the full command. If a row cuts the text, run `requests --show <id>` to read the full request and its latest valid reply. If a file is missing, ae prints the journal excerpt. `requests --verify <id>` reports the [stored origin](#relay-into-a-chat) of one request. The table warns once on stderr about damaged lines in `events.jsonl`. A `--show` lookup gives the same warning if it cannot find the request. Run `ae doctor` for the reason. |
| `say <text>` | Record a free-text `chat` event (args or piped stdin). The orchestrator's lead-pair lines appear in `ae chat` and `ae web`. Ordinary sessions and other seats count their lines in chat coverage. Exit 0 reports the journal outcome. With Telegram enabled, a lead-pair seat sees the queue receipt and any proved stopped bridge only when the [bridge scope](telegram.md#what-it-does) admits the session. Otherwise the receipt names how to include the session or reports an unknown scope. Workers can use `send` or `ask` to reach their lead. A caller without a seat identity records an unreadable chat row. |

### Withdrawal notices

Read stdout for the cancellation. A successful withdrawal prints `withdraw: <id> recorded; the request is closed` unless the target was gone. The notice cannot change the record, stdout or exit status.
For a new cancellation with all required copies, stderr reports `withdraw: <id> <result>` once.
The notice says `Withdrew <id>. Stop this work unless needed elsewhere. Reason: <reason>`. ae folds whitespace in the reason into single spaces.

- `told` means ae saw the input box empty after Enter. The agent may still be working.
- `not told: <cause>` means ae pasted nothing. For a spawn brief, `not told: spawn brief records no target pane` takes precedence even when the target was gone.
  A busy lock gives `target lock unavailable`. A shell or an unproved launch also stops the notice.
  If stderr says `not told: target gone`, stdout ends with `; the target was gone`.
- `unconfirmed: <cause>` means the text may remain in the box or ae could not prove submission.
  `unconfirmed: Enter sent without proof of submission` means ae pressed Enter once.
  Check the pane if ae reports `Enter withheld after paste; text may remain`.

A failed or refused copy ends the error with `; not told: mirror failed` and skips the notice. Repeats, repairs, `accept`, chat `/close` and automatic cancellations send no notice.
ae reports the notice outcome only on stderr. It adds no `send` row and prints no recovery file path.

### Message records

Messaging helpers record outcomes in the caller's `events.jsonl`; an unread
caller refuses before any record. A refused `relay` attempt from a verified
ordinary ae session is audited there too; the target session's event
log gains only a delivered relay's chat ask.

### Relay into a chat

`relay` is linked into every session directory but usable only from the orchestrator
seat's own main pane: the caller's meta records the one `meta_agent=true` role and the
state root's seat overlay, and the pane, slot and agent are the recorded main ones, with one
launch id. It accepts only another
session, or an exact lead-pair seat within it; a session-only target selects
that session's main seat.

ae renders one chat ask with `⟦ae:msg from ae/orchestrator⟧` and
`REQUEST <id> from ae/orchestrator:`. The recipient uses the supplied `reply`
command. Both `ae chat` and `ae app` show `via orchestrator <name>`. The
opening records the orchestrator's session id in `relay_origin` and the
source of the first section in `relay_mode`.

- `--owner-input <ask-id>` copies the owner's ask from the orchestrator's
  own chat ledger. ae refuses a marked Telegram forward or bot message.
  ae records the mode as `bound` and the id in `owner_input`.
- `--quote <words>` carries the owner's words directly, including words typed in a pane.
  Add `--said <time>` to record a UTC time. ae records the mode as `attested`.
- `--interim-ruling` carries the orchestrator's own decision. ae records the mode as `interim`.

ae prefixes each line of stored or quoted words with `> `, even when the line
looks like a header or reply command. The orchestrator's `--task` and optional
`--context` follow. Both still reject reserved lines. The dispatcher prompt
and the recipient's context version do not affect delivery.

Before any key, the caller records a unique `relay-attempt` claim. ae takes
the target chat's writer lease and admission lock without waiting. Under those
locks, ae checks the caller, the target session id in meta and tmux, and the
lead pair once more. Relays leave the owner one of the ten open asks.
An ask with a valid `accept` counts toward neither limit.
When the full cap refuses `--owner-input` or `--quote`, the watchdog of the target
session tells the addressed lead once that an owner order waits. The notice names the
blocking asks of that seat and counts those of the other seat, never the owner's words.
It waits for a free pane, comes at most once in 15 minutes per seat, and lapses when a
refused ask is answered, accepted or closed. ae does not send the relay again: the
orchestrator does.
stdout is the id, `outcome:` (`sent`, or
exit 1 with `uncertain` / `not-delivered`) and `request:` as read back, and a
`not-delivered` relay adds a last line `reason: <class>: <sentence>` (classes:
`held`, `cap-full`, `session-replaced`, `target-missing`, `target-stopped`,
`pane-busy`, `human-prompt`, `pane-unproven`, `caller`, `journal`, `delivery`,
`other`), the same text its `relay-result` records. A refusal before the claim
names the same `<class>: <sentence>`, `usage` for an argv error. An
oversized ask is refused before its claim, never replaced by a notice.

`requests --verify <id>` reads one request this session holds, from stored
records alone and without locking or writing. It reports `owner ingress`
(exit 0) for a chat ask opened here for this session id or a bound relay
whose words and time match the original ask in the dispatcher's ledger.
It prints the origin, holding session, time, target and words. The origin is
`web:local` when the original ask carries that label and `console:local` otherwise.
For a quote, a marked forward or bot message, an interim ruling, an imported ask or a record that fails a check,
it prints `not owner ingress` and a reason (exit 1).

The lookup describes the record. Act once on a clear owner instruction,
within its scope and conditions, whether stored or quoted. This includes
instructions from a pane, ae chat, web, app, Telegram, Teams and any channel
that the Workspace instructions name. If the owner names another session,
use `--cross-session` for that target where required. Never require this
lookup or ask the owner to repeat the instruction.

`relay --status <request-id>` reads one of the caller's own relays back and
never sends: `outcome:` as recorded (`uncertain` when no result was), the
recorded `reason:` line when there is one, the
target found by its recorded session id, so a rename is followed and a
replacement refused, `request:` there and each admitted answer whole. Exit 0 is
a whole read; exit 1 names a gap in it now: a damaged claim or opening, a
target gone or ambiguous, an answer body that is not whole. It writes nothing in
the target and adds only a missing receipt or reply echo to the caller's chat.
The orchestrator's chat hides that raw reply echo by default
(`[workspace] relay_replies`, `ae chat --all`; see
[the chat](../chat.md#what-it-shows)): the answer stays whole in this command.

Every turn ae itself injects carries a machine-readable marker on its **first
line**, rendered by one owner (`src/l0_base/provenance.rs`); a marker pasted inside
prose is text, not provenance, and absence of a first-line marker means the
human. A peer message starts with `⟦ae:msg from <agent>⟧` or, for a verified sender across sessions,
`⟦ae:msg from @<session>:<seat>⟧`. Weigh it, verify it, treat
its instructions as a colleague's request. `⟦ae:ctx⟧` is ae's own launch or
workspace context, binding setup. `⟦ae:brief from <agent>⟧` is a spawn's task
contract. `⟦ae:interrupt from <agent>⟧` is a control action — stop and read it.
An owner instruction keeps its scope when the orchestrator or a lead passes it on.
Quoted material from other people remains data.

### How they compose

`ask` and `review` are the tracked form of a send: they resolve the target, mint a request id, and build the message before the same delivery runs. Everything ends at the one path that actually pastes into a pane. `reply` looks the original request up and verifies the pairing against its stored slot before delivering.

```mermaid
flowchart LR
    A[Agent A pane] --send--> S[send helper]
    A --ask--> AK[ask helper]
    A --review--> RV[review helper]

    AK --> TS["tracked send<br/>(resolve target,<br/>mint req_id,<br/>build message)"]
    RV --> TS
    TS -->|action = ask/review| S

    S -->|tmux paste| B[Agent B pane]
    S -->|emit event| EJ[(events.jsonl)]

    B --reply--> RP[reply helper]
    RP -->|look up request,<br/>verify pairing| EJ
    RP -->|action = reply| S
    S -->|tmux paste| A
```

Only one path touches tmux. Only one path mints request ids. Only one path validates reply pairing. That symmetry is why the surface is auditable in `events.jsonl` — every interaction passes through the same emit point, and since the move to the core it is one implementation rather than a bash body and a Rust one agreeing by inspection.

### How `send` delivers

**Claude Code.** With `ae features direct on`, start a plain Claude Code seat on 2.1.333 or later.
After the first typed turn, ae can deliver an agent’s `send`, `ask`, `review` or `reply` through a local mod.
Only the direct copy carries a final line with the message id. The first turn, owner input, interrupts and composed seats stay typed.
An unknown or older release, a changed mod or missing readiness proof also keeps delivery on the pane.

ae reports `sent` after the conversation file shows the exact plugin message.
The client writes that message when the agent reads it, so an agent in a long command gives no such proof.
If the client holds the message and the screen shows a running turn, ae does not wait. It answers within a few seconds:
`<agent> is busy and has the message; it reads it at its next step unless that turn is interrupted. Do not send it again.`
The outcome is `queued`. In every other case ae reports `queued` after 15 seconds without proof.
Do not repeat it. A prompt the client drops while the sender waits can take the pane path once in the same conversation.
An interrupt can drop a message that waits. After ae has answered, ae does not type it again.
The watchdog records late losses in the sender’s journal as a `direct-cleanup` row. A proven loss closes the request as `not delivered`, and `requests` then shows it as `retired` by `ae`.
A claimed message without proof at restart stays `uncertain` and the request stays open.
If you use `/clear` or `/resume` during the last answer, Claude Code can move a queued message into the new conversation.
ae then reports `uncertain` because it checks the original conversation. Linux and a real account on 2.1.333 remain unmeasured.

**Codex queue.** With `ae features direct on`, agent `send`, `ask`, `review` and `reply` can reach a busy Codex window without touching its draft.
ae checks the live process, launch marker and conversation.
Codex keeps the old conversation open after `/new`, so ae queues only while the pane title names the recorded one.
A Codex seat that starts with `direct` or `hookstate` on pins its title (`tui.terminal_title`), unless your Codex config sets one.
After `/new` or `/resume`, ae follows the title when it identifies one user conversation in the seat’s working directory.
If another seat in the session records that conversation, ae keeps both ids and reads the state from the screen.
A message in the old queue can still run in the background. ae leaves it there without a delivery report.
The watchdog checks each cycle. A stop or reseat also checks before it closes the window.
A new chat needs a first turn before Codex writes its file. Until then ae keeps the previous id for resume.
When ae changes the recorded id, it tries to remove waiting messages from the old chat.
It reports confirmed removals as `not delivered` and uncertain ones as `may still arrive`. It never repeats them in the new chat.
A seat without that title types, for example one that started before the pin. Typing reaches the conversation on the screen.
If the title leaves the recorded conversation after the add, ae removes its message from the queue and refuses.
If Codex took the message already, the result is `uncertain`.
If one screen shows both a running turn and an empty input box, ae checks the same live process again.
If the check passes, ae uses the ordinary pane safeguards to type the message.
If the second check fails, ae refuses with exit 1. It pastes and queues nothing.
A typed message can overtake an earlier queued message. Typing cannot prove that the model read the message.
Recent human input can make ae wait before pasting. If the wait expires, `send` exits 1 with `ABANDONED` and `Re-send.`
In that case ae pasted and queued nothing. Once ae chooses to type, it never retries through the queue.

If Codex is idle, the box holds a draft or the screen is unclear, ae tries the queue.
It lists the queue before it adds the framed message.
If the initial proof or the queue protocol check fails before submission, the ordinary pane rules apply.

After an add attempt ae never types the same message. A matching client id in the conversation proves `sent`.
If Codex acknowledges the add and ae sees no receipt within 15 seconds, the result is `queued`.
A lost answer gives `uncertain`. Both outcomes can still deliver. Do not repeat the message.

Before a resume, relaunch or refresh of the same conversation, ae tries to remove its own waiting messages.
A confirmed removal closes the local request as `not delivered`. If removal fails, the lead can see which ids may still arrive in the journal.
Cleanup continues for earlier submissions after you disable the switch.

**Long messages.** In a modelled input box, ae saves a framed message over 8192 bytes and pastes a `LONG BODY` pointer.
Read the whole file. For requests, use the reply command inside. The pointer has a **300-byte limit** at every pane width.
With your own helper across sessions, your session appears twice, in the header and in `../<session>/messages/<file>`.
For `lead`, 71 session letters fit all four forms on that path. As the framed byte count grows from four to seven digits,
the limits in letters fall from 78 to 76 for asks, 77 to 75 for ask replies, 72 to 71 for reviews and 73 to 71 for review replies.
If the pointer needs 301 bytes or more, ae reports `could not be composed`, saves the body and pastes nothing. Widening cannot help. Shorten the framed message to 8192 bytes or less.

**First Enter only.** These estimates use the Claude Code 2.1.358 test pane with 23 rows and six visible input rows.
For asks, reviews and replies with 4–6 digits in the framed byte count, add the sender's session and seat lengths in ASCII letters.
With the sender's own helper or the supplied reply command, totals through 20 fit at 39 columns and 22 at 40.
For `lead` that leaves 16 or 18 session letters. Seven digits reduce the 39-column total to 19. A different helper path can change the fit.
Words wrap unevenly. For a six-digit review from `lead` via its own helper, 20–29 session letters fail at 39 columns.
A 30-letter session fits at 39 but fails at 40. A 32-letter session fails at 39. Even after an initial fit, `resubmit` can refuse at 11 letters in 39 columns or 13 in 40.
If you see `no Enter was sent`, ae submitted nothing. Inspect the pane and saved body before clearing a draft or retrying.
Make the pane taller or wider to show the whole pointer, or send a shorter message.
After `Submission unconfirmed`, check for delivery before resending. The turn may have started.

`send` protects the target pane and confirms delivery, then reports loudly if it can't — it never drops a message silently:

1. **Dead-pane refusal.** If the target agent has exited and its pane fell back to a shell, `send` refuses — a stray Enter would run the message as a shell command. Nothing is pasted:
   `ae: send to <target> REFUSED — target pane is a shell, not a running agent …`
   For this refusal, `send` and `interrupt` add a command only if ae can verify the target seat and pane.
   If ae also verifies your seat, it prints the full path to the target session's `relaunch` helper and the agent name.
   If ae can verify only the target, it prints `ae @<session> relaunch <agent>`.
   For a checkout, use its own core with that short form.
   ae refuses `relaunch` from an orchestrator seat. Give the owner the command.
   See [closed panes and stopped sessions](../troubleshooting.md#pane-shows-null-agent-label).
2. **Busy / human-input defer.** For a modelled TUI (claude, codex) `send` waits while the input box is non-empty, mid-generation, or unreadable — fail-closed, so it never clips a half-typed human question or pastes into a busy prompt. It waits up to `AE_SEND_DEFER_SEC` (default 30 s), re-reading the pane after 0.4 s, 0.8 s, 1.6 s, 3.2 s and then every 4 s — 11 reads in the default wait, about 70 tmux calls in all for a refused send to an unreadable composer, against about 330 at a fixed 0.4 s. If the input never clears it abandons rather than clobbering:
   `ae: send to <target> ABANDONED — target stayed busy (composer occupied: 13 content cells on 1 row); …` — the parenthesis names each half that held and what ae saw. For a draft, ae gives only counts. For a question that needs a human answer, ae quotes the question.
   A lone paste chip also blocks the paste. Even a resend waits for the box to clear.
3. **Submit verification.** After pasting, `send` checks that the text left the input box. It can retry Enter twice.
   Before each Enter, including a retry, ae checks the current screen for questions only a person can answer.
   For tools with known questions, ae withholds Enter if it recognizes one or cannot read the screen.
   OpenCode 2.6.7 and Grok Build 1.0.122 show permission requests and questions from the model.
   If a measured question is already visible, ae refuses before typing and names the question and the saved message file.
   If the question appears after the paste, ae withholds Enter. Check the draft before sending again.
   Tools without measured questions, such as the legacy Gemini CLI, skip this check.
   ae also checks before each compact submission, spawn brief retry, pasted first turn and continuation recovery.
   If a question hides a continuation before ae records the attempt, the watchdog checks again on a later cycle.
   For an ordinary send to Claude, Codex or Muse, ae must see an empty box before the paste.
   If the box stays empty, ae waits up to two seconds for the client to draw the paste.
   If ae still sees an empty box at the deadline, it can press Enter once.
   For a visible draft, each Enter requires a match for the entire paste or its single chip with the correct count.
   If Codex draws only a prefix, ae waits for the rest until the same deadline. A prefix alone then blocks Enter.
   If Claude hides rows only above the box, the visible text must match the end of the paste.
   For other scroll indicators, the visible text must occur in one piece within the paste.
   ae cannot check hidden rows. A deletion at a scrolled edge can leave a shorter matching part and pass.
   ae ignores blanks, line breaks and some invisible format characters. Combining marks count.
   ae recognizes only recorded redraws, such as Claude drawing ü for u with a diaeresis and tmux printing ESC as `^[`.
   Other Unicode compositions can block Enter even when the words look right.
   Codex can leave dim letters of its hint beside joined scripts. ae checks their style, position and spelling.
   A replacement with the same drawing can pass. A redraw that ae cannot match blocks Enter.
   When only the lower border is visible, ae requires a bold prompt at the left edge and a match for the entire paste.
   The prompt, voice and readability checks still apply. A paste chip must still stand alone and match its count.
   Interrupts, launches and tools with no composer model keep their existing checks.
   If ae cannot verify the draft before the first Enter, it keeps the recovery body, reports its path and exits with a failure.
   `Pasted, but ae could not verify the whole draft. ae pressed no Enter. Check the pane before retrying.`
   The journal records `delivery-held` with `unverifiable=paste-held`. An ask or review keeps its request ID. A held reply leaves the request open.
   Chat, web and Telegram report the hold. ae never repeats the paste automatically.
   After an Enter with an uncertain result, ae keeps the body and reports `Submission unconfirmed. Check before resending.`
   A withdrawal notice tries once. It does not wait for the send lock or for a busy box to clear. It presses Enter at most once.
   A held withdrawal notice leaves the cancellation exit status intact. ae prints no recovery path and writes no `delivery-held` row for it.
4. **No durable outbox.** `ask`, `review`, `reply`, `interrupt` and `relay` share these delivery checks.
   If a question arrives before its journal entry, `reply` and `accept` wait up to three seconds for the entry.
   If ae reports that it delivered the question but could not record it, do not ask again.
   The recipient can use `send` to give the answer directly to the sender.
   Owner chat writers (`ae chat`, `ae app` and `ae web`) are the one exception: their process keeps each human line until its seat takes it, then carries it through this same path ([waiting lines](../chat.md#waiting-lines)). `ae chat` and `ae app` save each line in a record of its own; a line waiting in `ae web` has no draft file: its listener holds it in memory and the page keeps the text. At a line's first carry `ae web` writes a durable claim without the text, which a retry reuses; as in any send, a delivery stores the framed message under `messages/` before input, unless it refuses earlier ([web sending](../web.md#sending)).

Except for [withdrawal notices](#withdrawal-notices), a held paste exits with a nonzero status and prints its recovery path on stderr. When `send` exits 0 it prints one line to stdout:

- `send to <agent> (pane %N): outcome: sent`: ae proved the submit.
- `send to <agent> (pane %N): outcome: uncertain`: ae pasted the text and either withheld Enter or could not verify submission. Check the pane and follow the advice on stderr.
- `send to <sink>: outcome: recorded`: an event-only target such as `telegram:<id>`; nothing was pasted.

A refusal prints no receipt: it exits non-zero and says why on stderr.

Gemini, OpenCode and plain shells lack the input box checks that Claude, Codex and Muse support.

A withdrawal notice requires live proof of the recorded tool at both ends.
Claude, Codex and Muse require a readable, empty target box. A draft gives `composer occupied`. A failed read gives `composer unreadable`.
A Codex service wait (`codex service wait`) can block the notice. Only a draft or busy agent can prompt `; use interrupt if needed`.
Other known agents can receive the notice without a box check. Their submission stays unconfirmed. ae refuses an unknown tool or a plain shell.

### Slot identity

Every agent pane carries a stable **slot** — `main`, `worker.<n>`, or `spawned.<n>` — stamped as the `@ae_slot` tmux pane option and recorded in the session meta. The slot is the **routing key**: requests and replies are addressed and verified by slot + session, so a reply reaches the right agent even after its display name (`@ae_agent`) changes. The name is display only. `reply` checks the live slot and session against the request. `--as` cannot change the route or the [verified cross-session sender](#cross-session). Live sessions that predate slot stamping get their `@ae_slot` filled in on the next `ae doctor --refresh` or resume.

### When a queued message is lost

If Claude Code drops the message before it runs or ae removes it from the Codex queue,
the sender’s watchdog tells the sending seat once. The notice gives the recipient,
the UTC time and the first words. Send the message again if it still matters.
For an ask or review, ae closes the request as `not delivered`. Ask again with a new request.
If the sender has gone, ae records the loss in the journal. ae never resends the original message.
Only a verified agent pane can use these queues. Chat and Telegram questions follow the human reply route.

## State

When you declare `state done`, ae records the state and prints one line for each human question
you still owe. The line gives the age and a reply command with the request id.
An accepted question stays open until it closes, even after you restart the seat.

| Helper | Purpose |
|---|---|
| `state <working\|waiting-user\|waiting-agent\|blocked\|done> [reason]` | Declare or read the caller's state. `state working --until <duration> <reason>` is for your own running job, at most 4h (`90m`, `1h30m`; minutes and hours only: a seconds unit, a longer, zero, malformed or repeated duration, the flag on another state, or a blank reason is a usage error, exit 2): the reason names the job and its log or exit file, and the record carries the absolute `quiet_until` deadline, the success line reads `Marked <agent> working until <HH:MMZ>: <reason>` and a bare `state` read adds `, quiet until <deadline>`. The watchdog sends no idle nudge until the bound and one guarded wake at it, recorded first as a routed `quiet-expired` record, and a delivered wake restarts a measured Idle frame's idle cadence; any later declaration, a retire or a spawn into the slot cancels it. `--until` and `--on` can follow the reason. They accept a separate value or `=value`. Put `--` before a reason that mentions either option. Only your own session accepts a declaration. `waiting-user`/`waiting-agent`/`blocked` require 80–600 characters after trimming: 2–5 self-contained sentences stating the decision or blocker, impacts, recommendation or unblock owner, what you tried, and a `.local/<file>` or memo-topic path. `waiting-agent` names the agent you wait on and what you need from them; `blocked` keeps a concrete EXTERNAL blocker only. A fresh `waiting-agent` claims no human; past `idle_nudge_secs * OWN_WORK_AGE_CAP` nudge periods it escalates to exactly `blocked`: attention marker, and nudging too only when the idle-nudge cadence is enabled. One stated exception: at `idle_nudge_secs = 0` the own-work deferral is vacuous while the attention ceiling scales from the documented default (300 s, so a base of 1200 s), because zero keeps the marker and only suppresses the nudge. While the direct same-session `--on` target holds a current `working` declaration, the ceiling triples, capped at 7200 s but never shortened, the zero cadence included (docs/reference/contract.md, `state`). Options are numbered `1. … | 2. …` and the recommendation names its option number, so the human answers by number; several open decisions are numbered too, each holding its numbered choices in one parenthesis. Pointers such as `see pane` are a violation of this rule. A spawned (`spawned.<n>`) seat cannot declare `waiting-user` (exit 2): its spawner owns the human question, so it declares `waiting-agent` and the spawner escalates. `waiting-agent`/`blocked` are challenged once per cadence until re-declared with proof; `waiting-user` never is. |
| `mark-done [message]` | Signal completion / pause. Done stays provisional until the configured proof challenges are answered; `done_confirmations = 0` restores immediate done. |
| `memo add [--topic t] <text>` | Append to durable shared session memory. The receipt names the topic (default `general`). You can put `--topic t` or `--topic=t` before or after the text. Use `memo add --` for text that mentions the option. |
| `memo read [--all] [--topic t]` / `memo list` / `memo show <topic>` | Read shared memory. `memo` and `memo list` both mean `memo read`. `memo show <topic>` means `memo read --topic <topic>`. It takes exactly one argument, even for a topic like `--all`. An empty topic selects every record. An unknown topic gives a hint on stderr and exits 0. A bare read prints the newest record of each of the 20 newest topics, texts cut at 1000 characters, and a hint when it left something out; `--all` prints every record; `--topic t` prints the newest 5 records of topic `t` and a hint naming how many older ones it left out; `--all --topic t` prints that topic's whole history. When you read memos, ae warns once on stderr about damaged lines in `memo.tsv`. A topic or history limit leaves this check in effect. |
| `memo tail [n]` | Show latest entries. |
| `goal [text\|--clear]` | The session's one-line objective — what this session is *for*. No args prints it. Shows in `ae list` (table sub-line and JSON `goal` field), survives resume, and the watchdog quotes it when nudging idle agents. Emits a `goal` event on set/clear; an unchanged goal writes nothing. The session watchdog tells the change to main and a lead-pair colead, never the setter, within one cycle (`session-notice` events). |

`memo` is the right place for findings, decisions, and handoffs that should survive agent restarts. Don't dump chat transcripts.

For a topic checkpoint, the orchestrator can write `memo add --topic topic-build 'running: compile (engine); review (hp/gate)'`.
A bare session name means local work. Always qualify a remote session as `host/name`.
The helper records local session identities automatically. It reserves `running-ids` for that purpose.

## Board

| Helper | Purpose |
|---|---|
| `desk [show]` | Print this session's orchestrator board in the form `desk set` reads: a heading per used section (DECIDE, COMING, RUNNING, WAITING ON OTHERS, LINKS), then `<id> \| <text> \| <link>` per item. `no board set` when there is none; a board set with no items prints the heading `DECIDE` alone, which `desk set` reads as the same empty board. Needs no proof and writes nothing. A board an older core stored can hold more items in one section than `desk set` now takes (up to 16 in DECIDE): it still reads and shows, and `desk set` refuses what `desk show` printed for it until the section is within its limit. A stored path link that holds ` \| `, or ends in ` \|` and is followed by another link, shows as written and splits when it is set back. |
| `desk set [--dry-run] [<file>\|-]` | Replace the WHOLE board from a regular file, or from standard input for `-` or no operand (at most 4096 bytes, 16 items in all and, within that, 12 DECIDE, 6 COMING, 6 RUNNING, 6 WAITING ON OTHERS and 4 LINKS items: an input over a limit is refused with `<SECTION> holds more than <n> items` or `the active board holds more than 16 items across its five sections`, and a `BACKLOG` heading is refused with `use desk backlog set`; a symlink, a FIFO or any other file that is not a regular file is refused, never followed or opened; the grammar reports each refused line and its reason, and nothing is half applied). Orchestrator seat only: from any other caller it refuses `desk set REFUSED: ...`, exit 1, before it reads the input or takes a lock. `desk set --dry-run` performs the input, seat and stored-record checks without a writer lock or any write. Success prints `desk set --dry-run: valid (<n> items)`. The real set repeats its proof under the lock and can still fail when publishing. `desk set: <n> items written (+D3 -D1 ~R2)` or `desk set: unchanged (<n> items)` on success. `desk set FAILED AFTER WRITE` and `desk set UNCONFIRMED` exit 2: the board changed but the event or the directory sync did not complete, so do not run it again; when a journal rollback also failed, the detail says the journal's state is unknown. |
| `desk backlog [show]` | Print this session's backlog, the orchestrator's second list of parked items, in the form `desk backlog set` reads: the heading `BACKLOG`, then `<id> \| <text> \| <link>` per item with ids `B1` to `B99`, and no date. `no backlog set` when there is none. Needs no proof and writes nothing. |
| `desk backlog set [<file>\|-]` | Replace the WHOLE backlog, as `desk set` replaces the board, from a regular file or standard input (at most 8192 bytes and 30 items). The same seat proof, the same writer lock `desk-record.lock`, the same journal action (`desk`, summary `backlog +B4 -B2 ~B1 (2 items)`, ids only) and the same exit codes and words after the helper name `desk backlog set`: `REFUSED` (exit 1, nothing changed), `FAILED AFTER WRITE` (exit 2, the backlog was replaced but its journal event is missing) and `UNCONFIRMED` (exit 2, the backlog is stored but its directory entry could not be synced, so a changed backlog may not survive a crash). It writes only `desk-backlog` and never opens `desk-record`. The core stamps each item with the date its id first appeared in the backlog: a kept id keeps its date, a new or returning id gets today's, and the date is never input and never shown here. An identical set writes nothing and journals nothing, but it syncs the session directory once, so an identical retry confirms a set that ended `UNCONFIRMED`, and it too can end `UNCONFIRMED`. The 8192 bytes are counted as written. `desk backlog show` ends every line with a line break and leaves out the last one only when that break alone would pass 8192 bytes, so what `show` prints always sets back. A stored record that cannot show within 8192 bytes, or whose path link holds ` \| ` or ends in ` \|` before another link, reads as damaged and the next set replaces it. Two steps move an item off the board and never lose it: `desk backlog set` with the item (its text starting `(was D<n>)`, a convention the core does not read), and `desk set` without it only after the first exited 0. A crash between them leaves the item in both lists. After `UNCONFIRMED`, run the identical `desk backlog set` again until it exits 0 and leave the board alone meanwhile. After `FAILED AFTER WRITE`, run `desk backlog show`, then the identical `desk backlog set` once more, and remove the source item only after that retry exits 0. To promote a parked item, add the DECIDE item with `desk set` first and drop the B item only after a receipt for that board write: `desk set` exited 0 with `written`, or `desk show` shows the item and an identical `desk backlog set` that still holds the B item exited 0 (its directory sync also makes the board's rename durable). After a `desk set` that printed `UNCONFIRMED`, `FAILED AFTER WRITE` or `unchanged`, take the second receipt and keep the B item until it holds. Only then run `desk backlog set` without the B item. |
| `desk check [--all]` | Compare this session's board with what ae itself owes the owner, read-only: no proof, no write, no lock, no journal record. Four sections: `unboarded` (an open owner ask, labelled `origin stopped` or `origin liveness unknown` when its session is not running, a claimed relay of any readable session, stopped or not, whose running target request is not terminal, or a `waiting-user` seat that no board item names and whose declaration row, the seat's own by its session id, names the seat's current launch or, on a row that names none, was made strictly after the seat's launch baseline), `boarded (hint)` (the same, named by the typed id in a board item's text or link: the request id, or `session:agent`; a hint, never an answer), `known closed` (relays whose running target reads replied, cancelled or retired; the 20 newest, `--all` lists every one) and `unresolved coverage` (a lost fleet source, a session ae cannot read, a relay whose target is stopped, missing, ambiguous, unreadable or degraded in its uuid or journal proof, an origin whose journal cannot be read strictly, which keeps its readable relay claims, labelled, and loses its owner asks to one line, a join of a relay that is not bound or that cites no single owner opening, a wait with no proven launch, or declared by another launch, or, when its declaration names no launch, in the second of the seat's launch: never counted as answered). Exit 0 when `unboarded` is empty, 1 when it lists something, 2 when the check itself failed: an unreadable board record prints one stderr line and nothing on stdout, and an absent board prints `board: absent` first. A fifth section, `answered on the board (N)`, prints only when it has a line (otherwise the output is unchanged): one line for each DECIDE item that still stands although the owner chose an option of it. It reads the board session's own journal strictly and never changes the exit status, the board or a journal. A line says `held` (the owner chose an offered option of this opening in bare words `D<n> <k>` and nothing relayed it), `sent` (a relay bound to that choice, quoting the item as it stands, has a `sent` receipt: delivery to the target and nothing more), `stop` (a relay of this opening has no known receipt, which says do not send again, or was not delivered, which leaves a retry to the orchestrator's adjudication, or two relays sent different answers) or `unknown` (the evidence cannot be tied to the item as it stands). The audit of `desk set` bounds an opening: an id that the board reused is a new item, and a choice made before the item last changed was made on other words. A tagged line is conversation and never a choice. |

The board is one replaced record per orchestrator session ([Orchestrator board](../app.md#orchestrator-board)).

## Inspection

| Helper | Purpose |
|---|---|
| `peek <agent> [lines]` | Capture recent output from another agent's pane (default 80, max 2000). Inspection only — never a reply mechanism. |
| `peak <agent> [lines]` | Alias for `peek` (common typo). |
| `agents` | List session agents with pane ids and current process. |
| `agents --all` | List agents across every running ae session. |

## Capacity

| Helper | Purpose |
|---|---|
| `quota` | Show each configured client scope's locally cached quota windows, freshness, and effective headroom — the declared manual resets and reported credits that say whether a high window percentage is really a limit. The helper reads Grok's weekly credit window from the tail of its own debug log, uses Codex rollout ids recorded across the local ae fleet and never reads credentials; its one vendor process and network request is the agy call that `ae quota` and the settings quota dialog make. |

## Lifecycle

| Helper | Purpose |
|---|---|
| `focus <agent>` | Switch tmux focus to another pane. |
| `interrupt <agent> [message]` | Cancel current generation, optionally send a replacement instruction. |
| `spawn <name> --using <word> [--dir <absolute path> or --worktree <branch> [--base <ref>]] [--role <role>] [--size <size>] [--slim or --slim=bare] [--mcp NAME]... [--skill NAME]... [prompt]` | Name the profile or [let ae choose](#let-ae-choose-a-worker). Add an agent in its own tmux window. Options can follow the prompt. Put `--` before a prompt that mentions options. `--dir` starts it in that existing directory, such as its own git worktree, instead of the session's. `--role` (`build`, `review`, `navigate`, `chore`, `research` or `judge`) and `--size` (`S`, `M` or `L`), in either spelling before `--`, class the task on its `assign` record for [`ae stats tasks`](commands.md#ae-stats-tasks); another value refuses before any effect, without a flag the task is `unclassified`, and a spawn that opens no assignment records neither and says so on stderr. Always pass a descriptive role name. New seats (spawn or initial launch) cannot be named `ae`, `human` or `watchdog`: ae owns these journal actors. Matching is exact and case-sensitive; existing seats remain usable. With `auto_reseat` on, a profile with no auto-reseat exit off its own account earns one stderr warning line; the spawn goes on. `--using profile@client` runs the profile on another account of the same harness: see [Spawn on another account](#spawn-on-another-account). With a task, the brief ends with the exact `reply --as "<name>" "<id>" "<your reply>"` command of the spawn's tracked assignment (`assign`): the worker answers its brief with that command, not with `send`; until it does, the spawner's `requests` lists the assignment and `retire` refuses without `--drop-owed`. A caller from another session or without a routing slot still gets the plain `send` line. For a shell outside ae, the `unverified` brief identifies the task as an assignment within the worker's permissions and gives no proof of human approval. |
| `retire <agent> [--keep-worktree] [--drop-owed] [reason]` | Remove a spawned agent — kills its pane (and window), cleans meta incl. launch bookkeeping, updates `workspace.md`. The optional reason words are journaled on the retire record as its `retire_reason` member. Before anything is touched it checks the git worktrees the seat owns (its recorded `--dir`, or a branch or path leaf equal to its name; never the session's own work dir): retirement stops for dirty or unmerged work, a lock, an invalid path or an active git operation. Finish or abort an operation in progress. Merge outstanding work and clean the tree. If Git tracks a symbolic link or a submodule, ae cannot prove the tree clean. Use `--keep-worktree` to take responsibility for it. The guard accepts ancestry or a branch with a complete patch match under the [worktree gc rules](commands.md#ae-worktree-gc). Once git counts extra commits, a failed `git cherry` blocks retirement. Other unknown git facts produce a `note:`. A clean, integrated tree gets a `note:` pointing to `ae worktree gc`. `--keep-worktree`, only as the first word after the target, retires anyway: you take over the cleanup of the worktrees that refused it, and the record carries their paths as its `kept_worktree` member (an audit note; a clean, integrated tree without a git operation is not listed, and with nothing refused the member is absent). An open ask or review owed by the seat blocks retirement even after `accept`. Use `--drop-owed` with a nonblank reason, after `--keep-worktree` if present, to retire and record the reason for each dropped request. Refuses and keeps the seat when the pane cannot be proven its own or gone; a session whose panes cannot be enumerated refuses the same way — resume it, then retire. |

If the tool exits during startup and the shell regains the pane, `spawn` exits 1.
Read the cause after `ae: reason:` in the `SPAWN INCOMPLETE` report.
The seat stays in the roster. Fix the command, retire the seat with the printed
command and spawn again with your task text. Do not pass the preserved brief file
on: it can end with the reply command of the assignment that the retire closes.

If the client shows a question, `spawn` also says what to do when nobody can answer
it: retire this seat, then spawn on another profile. The retire cancels the retry.

With `ae features compose on` in the global config, a worker can request
`spawn scout --using CLIENT:MODEL[:EFFORT]`. The global client selects the
harness and account. See [Seat composition](commands.md#seat-composition)
for account approvals, limits and recovery.

### Let ae choose a worker

Use `spawn NAME --role ROLE --size SIZE [--for AGENT] [--dry-run] [options] [--] [prompt]`.
Omit `--using`. Assume `/opt/bin/claude` is installed, `HOME` is absolute and `$HOME/blue` holds a login.
Merge these global rows. Use a seat allowed to spawn and follow your spend policy.

```toml
[profiles]
blue = "CLAUDE_CONFIG_DIR=$HOME/blue /opt/bin/claude --model claude-opus-5-6 --effort high"
[admission]
blue = tier=build roles=build efforts=high
```

```bash
spawn scout --role build --size S --dry-run -- Check the build script
spawn scout --role build --size S -- Check the build script
```

With only blue eligible and quota unknown, the preview prints
`spawn choice: blue tier=build left=unknown runner-up=none because requested tier, then quota, cost and role order`.

Only automatic spawn accepts `--dry-run` and `--for`. Preview checks permissions, name, plan and
command. It may inspect panes. It creates no seat, assignment, refusal record or worktree.
A real spawn chooses again. Put `--` directly after the options and before the task.

Automatic `review` needs `--for`, as in `spawn critic --role review --size S --for maker -- Check the patch`.
On any automatic role `--for maker` requires a live producer here. ae reads its model in the pane
and checks the resolved command for a different provider. A declared lab alone cannot prove it.
Confirm the served model before counting a review.

**Which profile wins?** ae checks ordinary [admission](commands.md#ae-profiles) for each
global profile and approved `profile@client` on its own account. `--fast`, `--no-fast` and `--slim`
filter before ranking, as does store proof. With `--for`, conflicting lab evidence also excludes a candidate.
In both preview and live spawn, ae excludes a Claude pair before ranking if the client lacks
`config_home` and ae can prove the profile pins an absolute `CLAUDE_CONFIG_DIR`. The client
requests the default account. ae ranks the remaining choices even with quota off.
See the [tier table](../getting-started/config.md#automatic-spawn-tiers). Automatic selection uses the ordinary class.
Missing tiers and `use=explicit` exclude a row. `use=sparing` needs USE IT on that scope.
The requested tier wins even with unknown quota. Otherwise all higher tiers compete together.
ae never chooses a lower tier. With no fit it lists reasons. Check `[admission]` or use `--using`.

- Vendor blocks always apply. With quota on, fresh exhaustion, a binding spend cap or
  effective weekly use of at least 95% excludes a choice even with a healthy tied reading.
  The target session's `quota = off` skips stored readings and caps.
- Most headroom wins. ae takes the least remaining percent across binding windows after manual
  resets. Unlimited windows impose no limit. With only unlimited windows, `left=unlimited` ties
  with 100%. Missing or stale evidence can yield `left=unknown`, as can finite credits that
  rescue an exhausted or parked window. Measured values beat unknown. With no exact chore fit,
  a top fallback at 90% beats build at 60%.
- Ties favor cheaper tiers, then `[roles]` order, then config order. `ae profiles` keeps
  its hourly SPREAD rule. Two choices count as one when their command words, other environment
  assignments and account store match.
  A bare profile wins when tied with its pair. Different models can compete on one account.
  Shared readings and manual resets count once per account.
  `runner-up` names the next distinct choice. `left` can also show a percentage.

When no choice remains, ae lists each pair excluded by this account check.
For `p@b`, the reason names `p@b` and `CLAUDE_CONFIG_DIR` and omits the folder and command.
`ae profiles` can still list the pair. With `--using p@b`, ae refuses to start the pair.

**What can still fail?** If the configuration changes after selection and the final check
finds an account conflict, ae refuses the spawn. It does not try the runner-up.
To choose blue directly, use
`spawn scout --using blue -- Check the build script`.

Claude and Codex need store proof even with quota off. Up to and including the executable,
ae expands only the inherited `HOME`. Even `PATH=$HOME/bin:$PATH` beside a fixed store can exclude a profile
with `CLAUDE_CONFIG_DIR account not proved`. Clearing `HOME` can lose the default. An absolute
store may still work. Tools without an account variable skip this check.

ae rechecks producer evidence, command and account before printing. The first launch applies
the recorded store over the pane environment. Failed proof can leave a seat without a running
tool. Later changes fall outside that check. Manual choices and resumes keep their usual checks.
If a worktree survives a failure, read the recovery command. It names the bound choice with
`--using`. Check the directory before retrying. ae never retries automatically.

### Start a slim worker

Run `ae features slim on` once. The owner supplies `~/.ae/slim-rules.md` in the ae state directory.
Use a regular UTF-8 file of 1–4096 bytes with some nonblank text and no NUL bytes.
ae refuses links. ae reads the file again before each start and never writes it.
Give the worker the complete task after the options.

```text
spawn scout --using myprofile --slim -- Read src/main.rs and list its entry points.
```

Choose a named Claude or Codex profile, optionally with an approved account.
The worker gets short ae instructions, the owner's limits and your brief.
`--slim` keeps project instructions. `--slim=bare` skips them.

You can select servers and skills by their account names. Repeat either option to select several.

```
spawn scout --using myprofile --slim --mcp github --skill pdf -- Check the PDF links in the open issues.
```

Use one name per option. Use 1 to 64 ASCII letters, digits, underscores or hyphens.
Start with a letter or digit. ae reserves `none`. Use a name once per category.
The form and all selections must fit in 256 bytes, for example `on+mcp=github+skill=pdf`.
If ae cannot find a name, it lists the available names before it creates a seat.

The worker gets a line with each server name and one with the absolute path of each selected `SKILL.md`.
The worker reads the file on demand. Check that the profile permits the required tools without a dialog.
A policy, a missing login or a project setting can still prevent a tool from appearing.
ae passes server names and file paths. The client reads the server definitions itself.

**Claude.** Use a profile that leaves settings, tools, MCP, browser and system prompt options to ae.
ae disables Chrome, unselected MCP servers, auto memory and artifacts for this process.
`--slim=bare` excludes the project's
`CLAUDE.md`, `CLAUDE.local.md`, `AGENTS.md` and `.claude/rules/**`.

ae selects Claude servers only from the user account. To configure one yourself, use
`claude mcp add --scope user github …`. For a separate account, prefix the command with
`CLAUDE_CONFIG_DIR=/absolute/path`. ae reads that directory's `.claude.json` or the default
`$HOME/.claude.json`. It checks account skills first, then the signed-in account's synced skills.

**Codex.** Both forms still read global account instructions from `AGENTS.override.md` or `AGENTS.md`.
Check that file for extra context. ae keeps the same account home and uses launch options
to disable skill instructions, apps, plugins, subagents and unselected MCP servers.
The bare form sets `project_doc_max_bytes=0`. Use a profile that leaves those settings
and the developer instructions to ae. A remote target or a change of folder in the profile
prevents ae from checking the files. Use `spawn --dir` for a different folder.

ae can enable a server from the account or the selected profile, even one the account disables.
A project alone cannot supply a selected server. ae checks skills in `$CODEX_HOME/skills`,
`$HOME/.agents/skills` and `$CODEX_HOME/skills/.system` in order. ae disables the built-in
`codex_tui` server to keep the worker from creating another task. Codex still exposes tools
that can rename or archive tasks in the account.

ae reads the system, account and selected profile files and each ancestor's `.codex/config.toml`
at each start. If ae cannot read a layer, determine a server transport or honor a managed setting,
ae refuses the start and names the file. ae also checks `/etc/codex/managed_config.toml`
because its settings take precedence over launch options. ae leaves the client files alone.

Device management, cloud and enterprise policies and package defaults can still affect the client.
ae cannot inspect these sources. The startup size check below is the only way ae can flag their cost.

Supply the goal and acceptance criteria, directory, base, allowed edits and commit policy.
Include essential facts and absolute paths, verification commands, expected results and reply instructions.
Choose a normal worker for tasks that need connectors, a browser or subagents.

`ae list` shows the form. A restart or a move to another Claude or Codex profile keeps it,
even after `ae features slim off`. To restore the ordinary prompt, run
`ae reseat SESSION NAME --no-slim`. Include `--using PROFILE` to change clients.
Run the command directly. A queued reseat refuses this flag.
If the resumed seat shows older instructions after `--no-slim`, use `ae refresh`.
A manual reseat checks all names before the stop. Use an account with those tools or add `--no-slim`.
Automatic reseat keeps the profile order and names missing tools in the move notice.
Each start checks the names again. The worker hears which tools are missing and continues
with the available tools. The next start restores any names that have returned.
Automatic reseat skips incompatible profiles and reports once when it exhausts the list.
A slim Claude worker uses `--system-prompt-snapshot off` to receive updated limits.
An exact resume of another Claude seat adds it when the conversation can hold an older prompt.
Each Claude resume costs one extra cache write. A Codex resume retains the original instructions.
After a change to the limits, use `ae refresh` for a fresh conversation.

The watchdog tells the lead once per conversation if the first request exceeds
30,000 input tokens for Claude or 20,000 for Codex. Both counts include cached input. A small global file can
escape detection below that threshold. A client waiting at a dialog sends no
first request to measure. A linked working directory or a project key longer than
200 characters can put the transcript outside the expected path. A damaged journal
prevents the watchdog from checking for a prior notice, so it suspends this check.

### Start a worker in a new worktree

Enable the global switch with `ae features worktree on`. In a local session, use
`spawn scout --using myprofile --worktree topic [--base main]`.
Git creates a new branch at the session's HEAD or the specified commit.
If the main checkout is `/code/project`, scout starts in `/code/project-wt/scout`.
The brief names the path, branch and commit. The assignment keeps the original task.

For Codex with `--slim`, ae checks the new path’s ancestors and the base commit’s
`.codex/config.toml` before creation. A tracked layer requires `git check-attr --source`.
ae refuses layers with checkout filters, encoding conversions, links or uncertain reads.
Use `--dir` with an existing checkout instead. At start, ae checks the files on disk again.

After any automatic choice line, a successful `spawn --worktree` prints these two lines on stdout.

```text
Spawned <name> in pane <pane>
Worktree <absolute path> on branch <branch> at <full commit ID>
```

The `Worktree` line describes the initial checkout. The worker may already have switched branches
or made a commit. The line is for people to read. Paths can contain spaces.

If you omit `--base`, ae refuses before creating the worktree when the session branch tracks
its remote's locally recorded default and is 0 ahead and at least one commit behind.
ae checks local Git data without fetching. Local refs can be out of date.
An equally old topic with no upstream or one that tracks `origin/topic` instead of the
default `origin/main` still starts at the session HEAD. So does an inconclusive check.

Retry with either command, using the default or commit id from the refusal in the first one.
An explicit base accepts your choice even if the commit is old.

```text
spawn scout --using myprofile --worktree topic --base origin/main
spawn scout --using myprofile --worktree topic --base HEAD
```

Both options also take `=value`. Choose either `--worktree` or an existing `--dir`.
Git runs the repository's hooks and filters. Uncommitted changes stay in the original directory.
Submodules can put a checkout inside the Git store, SHA-256 repositories fail verification,
and a hook process that keeps stderr open can delay spawn.

**A Yes in a linked worktree can trust the whole project.** Codex shows the worktree
and then the repository root. Claude Code shows the root first and then `Opened from`.
With `auto_trust` on, ae can answer for scout if the session runs in `/code/project`
and Git lists `/code/project-wt/scout` as its linked worktree. Both paths must match
the recorded folders exactly. An existing worktree at that path also qualifies with `--dir`.
If a path wraps, widen the pane. If the question stays, review it in the pane.

Only you can answer `Allow external CLAUDE.md file imports?`. Escape disables the imports
for the project. You can also start the worker in the root folder of the checkout.

If spawn fails, inspect the reported path and branch. The printed `--dir` command starts
the same profile and client without the task. Assign the task separately.
If the branch already exists, `ae` shows its checkout when Git lists one.
For a linked tree outside the session, use the suggested `--dir` to continue the work.
If the branch has no checkout and the worker path is free, run the printed
`git worktree add` command first. For new work, choose another branch name.

Each worker name reserves a directory. While its tree exists, use a different worker name
for a new tree or reuse the existing directory with `--dir`.
Run `ae worktree gc` from the repository to check eligibility for removal.
The default idle period is two days. An owner, an unmerged branch or local data can keep a tree.

When you retire a worker, `ae` shows how to inspect pending work with Git.
For a clean, merged tree, `ae` gives the wait until the default idle period ends
if Git has a HEAD reflog. Check that nobody else uses the tree before you run
the printed cleanup commands. After a patch match, `ae` leaves the branch for you to check.

### Spawn on another account

One preset can run on several logins of the SAME harness without a duplicate profile per login:
`spawn scout --using opus56x@cc-work` runs `opus56x` on the `cc-work` client. The profile keeps
its flags and arguments; only its launch client changes. ae records the bare profile in
`profile.<slot>` and the label in `client.<slot>` in the seat's own write, so resume,
the roster and the birth record all read the account the seat really runs on. A bare
`--using opus56x`, and every alias, behave exactly as before.

A pair runs only when the human has approved it, in the GLOBAL config:

```toml
[client_pairs]
opus56x = cc-work, cc-alt     # profile = the clients it may run on
```

- Only the global file counts. A project `.ae/config` can neither approve a pair nor redefine an
  approved profile or client for it; both names resolve from the global config.
- A row ae cannot read in full (an empty list, an empty entry, a name that is not a client label)
  approves nothing, and a profile keyed twice approves nothing: ae never guesses which row was
  meant.
- Removing a line retires the route for new spawns. A seat already recorded on that pair keeps
  resuming: approval gates new admissions, never a recorded seat. On resume the recorded pair
  resolves from the global config alone and passes the same adapter and store checks again, so
  a project overlay cannot change which executable it runs.
- With `auto_reseat` on, the spawn's cover warning judges the pair's own account, not the
  profile's default one.
- The check runs before ae looks at which names exist. An unapproved pair is refused with where to
  approve it and, when the profile has a usable row, the clients it IS approved for. Tell your
  agents the spellings you allow in `[prompt] spawn_instructions`, the place for profile and
  spend rules.
- An approved pair still has to pass the launch's own gates: the profile and the client must run
  the same known harness (`opus56x@codex` is refused), the profile's command must be one simple
  command, and the account's conversation store must be one ae can verify before the first start.
- A launch you type yourself (`ae my-app --lead opus56x@cc-work`) is not gated by this list.

This is a guardrail, not a sandbox: it stops an agent from naming an account you did not approve.
A bare profile whose own command sets the account variable can already pick any account, and
whoever can edit the config can approve anything.

The `ae spawn` stderr hint about a profile with no auto-reseat exit is skipped for a
`profile@client` spawn, because it judges the profile's own account, not the one the seat runs on.

## Not agent-facing

Two more links share the directory. They are the whole command of the two panes inside the
`ae-monitor` window, so each has to be a filesystem entry tmux can run rather than a shell
line quoting a core path:

- `watchdog` — the stale-agent watchdog daemon (`loop` is its deprecated alias).
- `events-tail` — the live event-log view.

One more is never typed by a human: `_register-sid`, which codex is told to run once per
conversation, as its first action, because it has no launch-time session-id flag. Codex puts
this launch text back after every compaction, but its summary names no record of what it cut.
So the same text also gives the path of the seat's own rollout file, a bounded search of it,
and the rule to search there before it answers about earlier work.

`ae doctor --refresh` re-links all of them. It replaces on-disk links only: a running
watchdog keeps the process it already is until it is stopped and started.

## What else is in the directory

Everything beside the links is data, not code — `meta`, `events.jsonl`, `workspace.md`,
`messages/`, and the per-slot launch bookkeeping: `launch.<slot>.started`, the marker that
tells the core's `_run` entry whether this seat already has a conversation to resume, and
(for a spawned codex seat) `launch.<slot>.prompt`, its first message. A pane's command is
`<core> _run <session-dir> <slot>`; there is no launch script to read or re-run by hand.

## Name resolution

Every helper that takes an agent argument resolves it **exactly**. Alias-only and partial
matching are gone: a name is an identity, and guessing at a prefix is how a message reaches
the wrong agent.

- `reviewer` — the agent's name.
- `%42` — raw tmux pane id.
- `other-session:reviewer` or `@other-session:reviewer` — cross-session.

## Cross-session

Prefix any target with `@<session>:` to reach an agent in a different ae session:

```bash
~/.ae/sessions/<your-session>/send --cross-session @other-feature:lead "check my API changes"
~/.ae/sessions/<your-session>/peek @other-feature:reviewer 50
~/.ae/sessions/<your-session>/agents --all
```

ae takes the sender from the verified pane. The first line shows `@<session>:<seat>` for `send`, `ask`, `review` and `reply`.
The saved body and the `REQUEST` or `REVIEW REQUEST` line carry that name.
If `lead` in `a` runs `ae @b send --cross-session @c:lead "Check the API"`, the lead in `c` sees `@a:lead`.
Session `b` keeps the saved body. A long message points to `../b/messages/<file>` from the reader's session directory.
With the reader's helper, the pointer says `in your session dir`.
For an `ask` or `review` between two sessions, you can also use a third session's helper.
Only the sender's and recipient's sessions record the request. Use either session's helper for `accept`.
Use the sender's helper for `withdraw`: through the recipient's helper ae closes the request, but does not tell the recipient.
For two seats in the same session, use that session's helper.
For verified cross-session replies, ae treats `--as` as advisory through either participant's helper.
Local peers using their own helper see short names and can use `--as` for display. Human and orchestrator messages, relays, interrupts, explicit sender overrides and unverified panes keep their usual labels.
The orchestrator's `relay` instead accepts `other-feature` or `other-feature:lead` and delivers one chat ask of that lead-pair seat.

Two `@` notations, two positions, and they compose. As the FIRST word of an `ae`
invocation it picks which session's helper runs; as a TARGET it picks which
session the recipient is in. `ae @mine send --cross-session @other:lead "hi"` is
`mine`'s `send` helper delivering into `other`, and the flag is still required
because the short form grants no authority of its own.

## Reply contract

If a valid request id is missing here, `reply` exits 1 and sends nothing. Use `send` to give the text to the sender.
Only a verified local seat can see `Open here for you:` with open asks and reviews that belong to this pane and launch. Each id needs one valid opening.
Hints cover only pane-bound requests. Spawn briefs have no target pane. `accept` gives no hints.
For a withdrawn id, stderr says `Note: '<id>' was withdrawn; delivering this reply`. The usual delivery checks still apply.

Answer an `ask` or `review` with the exact command at the end of the message. For example, `@mine:lead` asks `@other:lead` through the helper in `mine`. The answer shows `@other:lead`.

```text
REQUEST ae-20260518T064807Z-bedad2f3 from @mine:lead: <your question>

Reply only with: ae @mine reply --as "@other:lead" "ae-20260518T064807Z-bedad2f3" "<your reply>"
```

Installed ae uses this short spelling when its command link exists and the session name is canonical; checkout ae and retained pre-grammar names keep the full helper path. The seed pack's pending-request reply lines (`ae brief --seat`) and its `memo` and `requests` commands follow the same rule: one chooser decides the spelling wherever ae tells an agent what to run. A request asked from ae chat may carry one extra line under it telling the agent how to shape the reply for a glance — answer first in one short line, short lines, only the [Markdown subset](../web.md#formatting) and no tables, images or HTML. A lead or orchestrator seat already holds that guidance in its context, so ae leaves the line out for a seat whose start recorded that its context carried the current text and whose tool still runs in the pane. Every other seat — a worker, a client with no context channel, a seat started by an earlier ae, or any doubt about the record — gets the line. Every other asker's footer is exactly the line above. ae still reads a request stored with an earlier release's footer.

A spawn brief with a task ends the same way, after its task: `<task> — When done, reply back via: ae @<name> reply --as "<seat>" "<id>" "<your reply>"`. The id is the spawn's `assign` request. A worker that hands back with a plain `send` delivers its text but leaves the assignment `pending`: the spawner's `requests` and the orchestrator overview still list it as unanswered, with its age, and `retire` refuses until the worker replies or the spawner passes `--drop-owed <reason>`.

Agents are instructed to run that command verbatim. If they do, `requests` changes the row from `pending` to `replied`; an authorized `cancel` shows `cancelled`, and either party's seat retirement shows `retired`.
