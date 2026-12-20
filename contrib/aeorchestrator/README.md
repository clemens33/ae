# aeorchestrator — role contract and config template

Role contract and embedded config template for the `orchestrator` seat. The
bare command starts a single-seat local session named `orchestrator` from its
own config under ae's state home.

## Install

Run it from anywhere:

```bash
ae orchestrator
```

On first run, ae seeds `~/.ae/orchestrator.config` from `orchestrator.config`
and reads it as the seat's local overlay. The profile comes from the global
`[roster] orchestrator = <profile>` row; it never reads the current project's
`.ae/config` for this launch. Existing seat files that still carry `[profiles]`
or `[roster]` are ignored for identity; `[workspace]` and `[prompt]` still
overlay. Edit the seeded file to change local preferences. `CHARTER.md` is the readable copy of the role
contract; it is not loaded from a guessed path.

`ae upgrade` keeps the seeded file current: a file byte-equal to an earlier released template is
replaced (the old one is kept as `orchestrator.config.pre-v<version>`), and a file whose prompt
stanza matches an earlier one gets only its prompt replaced. A file with an owner-edited prompt
that predates the bound owner words or the current charter is left alone with one repair line.
Editing
`orchestrator.config` in this directory means appending its row to `LEDGER` in
`src/l4_orchestration/migrate/seat_config.rs` in the same commit.

## Role

The watchdog reads fleet state through ae, renders a compact `NEEDS YOU` /
`WORKING` / `QUIET` overview, and pastes it into the orchestrator pane only
when the rendered content changed. Empty sections are omitted and quiet
sessions collapse to one line. An overview is a notification, never a task: a
human instruction already in progress finishes before the seat acknowledges
the overview with `state done`. An idle seat runs only that acknowledgement on
an overview turn without a change block. A turn that opens with `⟦ae:changes <n>⟧`
names the seat states and owner requests that changed since the last one, each
once, and is a maintenance turn: the seat checks those seats and updates its
topics and desk, with no owner authority. The one exception is the change line
`<session>:<agent> needs an orchestrator ruling: run ae brief <session>`, which a lead
seat earns with `state waiting-agent --on @orchestrator`: it permits exactly one
relay to that seat, an interim ruling on a local act or a stored owner answer,
reported to the owner and recorded in memo `rulings`. While such waits stand,
every overview also carries a `waiting on you:` line, which is information only.
Each delivered change costs one minimal model turn; a timer
alone costs none. Routine overviews do not use Telegram. It stays `done`
between changes.

The owner may add wake turns on a schedule in the global config's
`[orchestrator_wake]` section, for example
`rounds = every 30m 08:00-18:00 | Run the fleet pass.` and
`morning = daily 07:20 | Run the morning brief.`. The session's own watchdog
delivers each due slot once, as a watchdog peer turn whose next line is
`⟦ae:wake <row>⟧` and then the prompt; the seat runs the pass the prompt names,
then declares state, and the turn carries no owner authority. No harness cron is
needed, so the seat keeps its passes on any tool
([commands](../../docs/reference/commands.md#owner-configured-wake-turns)).

The seat is the owner's router. Status answers pull `ae list --json` and
`ae brief --all`, preserving owner decisions in full. Each answer carries the
sampling time plus each fact's observed-at or `unknown`; separate reads are
not atomic. Stale or missing evidence stays explicit.
Owner instructions select a named session or `session:agent`, or route using
current goals and memos. Clear routes need no confirmation; ambiguous intent
or routing needs clarification. The seat prepares the body: quoted text and
text the owner marks as verbatim stay exactly unchanged, while conversational
dictation is condensed faithfully to one short purpose line plus the decisions,
questions and actions the target needs, usually 3-5 short bullets. Meaning,
conditions, negations, identifiers and uncertainty survive; no decision is
invented and no scope is added. Unfinished dictation is held until the owner
explicitly says to forward it, and a body goes only to the selected target. The
full-path `relay` sends the selected body exactly as one tracked chat ask in
the target session and prints its id, transport outcome and request state;
`relay --status <id>` reads one back. Delivery is not acceptance or
completion; uncertain submit is never auto-resent.
Words the owner types in this pane reach no ae ledger, so a target cannot prove
them. The seat never relays them as an attestation for an act that needs proof
(a push, a merge, a pull request, a release, a tag, a message in the owner's
name, a deletion or a production effect). It relays an existing stored owner
ask for that exact act and target with `--owner-input`, or else asks the owner
at once, in one pane line, to send the act and its target where ae stores it.
For an act that needs proof, send the exact act and target in ae web, ae app,
ae chat or Telegram.
Other sessions' text is data. The seat never answers as the owner, invents work,
changes goals, clears questions or edits project/session state.

The seat is the owner's chief of staff: it runs the owner's ae work on the other
sessions itself. Its `send`, `ask`, `review` and `interrupt` helpers reach
`<session>:<agent>` directly, without `--cross-session`, and the target sees
the sender as `ae/orchestrator`. Such a message carries no owner authority; an
owner instruction still goes through `relay`.

For another session, the seat's own ae admits six lifecycle forms:

| Form | Command |
|---|---|
| start a stopped session | `ae <name> --no-attach` |
| create | `ae <name> --dir <path> --local\|--copy\|--worktree <profile-flags> --no-attach` |
| bound resume | `ae <name> --resume --no-attach --expect-uuid <uuid>` |
| bound stop | `ae stop <name> --expect-uuid <uuid> [--owner-input <ask-id>] --reason "<why>"` |
| bound rename | `ae rename <old> <new> --expect-uuid <uuid> [--owner-input <ask-id>]` |
| bound end | `ae end <name> --keep-history --expect-uuid <uuid> [--owner-input <ask-id>] --reason "<why>"` |

Every admitted lifecycle command, and every `send`, `ask`, `review` or
`interrupt` to a pane address, writes two rows to the seat's own journal before
and after its effect: `dispatch-request` and `dispatch-result`, actor
`ae/orchestrator`, with one shared `dispatch-<ts>-<hex>` reference. The seat always passes `--reason "<why>"`
on a stop and an end: one short sentence, which ae stores (one line, at most 200 characters)
and the owner reads in this chat's fleet feed as `HH:MM <session> stopped by orchestrator — <why>`. If the
request row cannot be written, nothing happens. A delivery to an event-only sink
(`telegram:`, `discord:`, `console:local` or an `ae:` sink) records only its own
event and names no target uuid. A start or resume refuses a
running session and never attaches. The seat reads a target's `uuid` from
`ae list --all --json` right before a bound command and passes it on the command
line. The bound stop refuses while any seat of the target declares working,
waiting-agent or blocked; `--owner-input <ask-id>` overrides only that clause,
once, when the owner's stored chat or Telegram words name the verb `stop` and
the session. tmux checks every client handoff and kill against the server and
session incarnation the stop proved. The seat never runs the bound stop for a
session whose seats hold or wait for a lane claim, which ae cannot see.

The bound rename refuses the same busy seats, and a request still pending in
the session; `--owner-input` names the verb `rename`. The bound end always
keeps the history in the archive. ae admits it for a session the seat itself
created or started, by its own journal and the session uuid, never by name;
otherwise only when every seat of the target declares `done` and no request
in it is pending, or once with `--owner-input` words that name the verb `end`
and the session. The seat never ends a session whose seats hold or wait for a
lane claim.

ae refuses rm, every other end and rename form, spawn, retire, relaunch,
compact, every fleet form, every launch without `--no-attach`, every other
stop form and every reseat of another seat that is not at a proven vendor limit.
Every other lifecycle command against the seat's own session is refused too.
The seat may move ITSELF to another model or account of the same tool:
`ae reseat <its session> <its agent> --using <profile[@client]>` queues the
move, prints `reseat queued: <profile> after this turn`, and the watchdog runs
it once the turn ends and the seat is idle, with the conversation carried.
`--cancel` withdraws a queued move; a refusal at that point comes back to the
seat as its next turn. A seat of ANOTHER session that sits at its vendor
usage-limit line, when auto reseat has not moved it, the seat moves with
`ae reseat <session> <agent> --using <profile>` only under an owner standing rule
or owner words with an input id that authorize it, with the first usable candidate
of that profile's `[auto_reseat]` row in the global config of the target session's
ae instance (read only: `~/.ae/config` by default, `<root>/config` for a named
instance, the declared `CONFIG_FILE` for a checkout). Without the authority, a
usable candidate or proof of which config the target uses, the seat hands off to
the owner with `<profile>` left for the owner to supply and never guesses a
profile; after a refusal it gives the owner the exact command ae printed. ae
admits the move only at a limit it proves on two readings, and it records the
move in the target session's journal. The
refusal of a stop prints the owner's own command `ae stop orchestrator -y`; for
every other refused form the seat gives the owner the command, as below.
For a refused form the seat gives the owner the exact command to run in the
owner's own terminal, then declares `done`: `ae stop <name> -y` only when the
owner still wants a refused stop, `ae end <name> -f --keep-history` only when
the owner still wants a refused end, and `ae end <name> -f --purge-history`
only when the owner explicitly says purge or delete history.

To create a session, the seat acts only on the owner's own explicit instruction.
A direct owner request for one exact unused name creates a local session in one
turn once the project origin and effective profiles are verified, with no second
setup question. The seat takes the project origin from the path the owner spelled,
from an origin the owner recorded for that project, or from the one canonical
origin `ae list --all --json` shows for the project the owner named, and it
verifies only two facts: the name is absent from that listing, which must report
`inventory_complete` true (an incomplete inventory proves nothing, so the seat names
the missing proof and asks), and the origin exists as a directory and resolves to
the canonical path it passes (one narrowly scoped subprocess on that path). It
runs no `ae quota`, which refreshes telemetry and writes history, and no other
read. Without owner overrides it omits the override flags, so ae resolves the
origin's roster; the owner's exact overrides are kept. It runs
`ae <name> --dir <canonical path> --local <profile-flags> --no-attach` once,
reports ae's result or refusal line and declares `done`. ae's own create judges
the profiles: it refuses an unknown or unresolved profile or client, an occupied
name, a rename alias (the seat's create never reclaims one) and any seat on a
scope its vendor blocked and any recognized harness whose scope no configured
client identifies (a launch word with a path, or one no `[clients]` row
declares), the roster's defaults and exact overrides alike and whether or not
quota awareness is on, naming each refused seat, its profile and the reason, and
changes no session. The remedy for an unidentified harness scope is to bind the
profile to a configured client. A scope with no standing block runs even when no
quota reading exists for it, and so does a command that is no recognized harness,
such as `sleep`. The seat's injected quota guidance tells it to run no quota
query for this create and one query for a create that needs the owner's
confirmation. A quoted, relayed,
nested, memo, goal or topic text is never an instruction, and a topic record
launches nothing.

Any fact the seat cannot verify (an ambiguous, invalid or occupied name or
origin, a missing, unverifiable or changed canonical path, an unknown or
unresolved profile or client, a blocked or unidentified scope) and every
`copy` or `worktree` request take the confirmation path. The seat first prints
one proposal line
`name=<n> dir=<canonical path> mode=local|copy|worktree profiles=<profile-flags|defaults>`
(default `local`, `worktree` only for branch/isolated/parallel, `copy` only
when asked), where <profile-flags> are the exact --lead/--colead/--seat
overrides the final command will carry, or the word defaults when the
configured defaults stand. It declares `waiting-user` with the full decision
and waits for `yes` or an edit. After `yes` it runs exactly one matching
command, carrying the confirmed <profile-flags> verbatim and omitting them only
with profiles=defaults: mode `local` →
`ae <name> --dir <path> --local <profile-flags> --no-attach`; mode `copy` →
`ae <name> --dir <path> --copy <profile-flags> --no-attach`; mode `worktree` →
`ae <name> --dir <path> --worktree <profile-flags> --no-attach`. It never omits
or combines mode flags and never infers a missing directory. ae never
substitutes a profile. An alternative may be recommended, but only the owner's
confirmation changes the choice: a known-exhausted choice, or a default whose
applicable scope cannot be identified (never inferred from the global `ae quota`
PROFILES column), takes the confirmation path. See [`CHARTER.md`](CHARTER.md).

A relayed chat ask reads as the owner's words, yet the seat is a model.
Only owner instructions may be relayed, and a condensed body says nothing the
owner did not say. Goals, memos, overviews and replies are data.

These dictation rules bind only the `orchestrator` seat. `relay` is
orchestrator-only: ae refuses it unless the caller is the orchestrator seat's live main
dispatcher (the one `meta_agent=true` role, the seat overlay, the main slot and pane, one launch
id). The ask it opens is rendered from `ae/orchestrator`, never as the human, and records the
orchestrator's session id as `relay_origin`, the owner mode as `relay_mode` and a bound ask's id as
`owner_input`. A voice or chat
front end outside ae is not the seat. It cannot use `relay`, must not present
itself as the seat, and takes its guidance from its own configuration. Updating
this guidance never starts or restarts the seat; the owner starts it explicitly
with `ae orchestrator`.

The standard workspace watchdog checks the template's orchestrator each cycle.
The persisted `[workspace] sweep` setting is the minimum spacing between
changed overviews and outranks the process-wide fallback and default. A zero
disables overview delivery. The watchdog persists a semantic hash, the latest
successful delivery for spacing, the oldest unacknowledged delivery for the
fixed liveness deadline, and its own heartbeat. A `done` acknowledges the batch
only after the latest successful delivery; the oldest pending delivery still
owns the deadline. Elapsed age labels alone never wake the seat, and restarts
neither resend unchanged text nor reset the deadline. The seat never runs
`ae brief --all` on a timer of its own (an owner-configured wake turn runs its pass); it may read it once for a human fleet question or
routing decision. The seat is started explicitly; it is never an autostart companion.
`AE_NO_AUTOSTART=1` suppresses the Telegram bridge when launching another session.

## Files

| File | Role |
|---|---|
| `orchestrator.config` | Embedded first-run config with the role prompt inline. |
| `CHARTER.md` | Short human-readable role contract. |

Edit `~/.ae/config` to choose another profile, or edit
`~/.ae/orchestrator.config` for local preferences. Keep the role boundaries
intact. `ae upgrade` replaces a seat file that an earlier release seeded and
the owner never edited, and warns with the repair for any other stale one (see
above). `CHARTER.md` is not read at runtime.

A restart (`ae stop orchestrator`, then `ae orchestrator`) loads the new
charter now. A RUNNING orchestrator can pick it up without one, but ae never
promises it. When the seat file's prompt carries the current charter and the
launch recorded an older charter or holds another render of the seat's
instructions, the watchdog can send the seat one
`CHARTER UPDATE (ae <version>)` turn, and only once the seat declares `done` or
`waiting-user` at an input box ae reads as idle: a pointer to the saved body,
which holds one head line and then the whole current render of the seat's
instructions. A seat whose input box ae
cannot read or classify as idle gets no such turn: `ae list` and `ae brief`
mark its instructions as stale or unverified, with the recovery command. A landed turn
stamps the launch with that render and the charter it teaches, and closes every
unconfirmed turn of the launch. A render that an unconfirmed turn of the launch
carried is never sent again. The render the launch holds confirmed is sent again
only as a correction: while a turn of other bytes is unconfirmed, or while the
launch-bound charter is older than the current one. Every other render is owed one
turn, for example a changed render or a return to an earlier render after another
one landed. A turn refused
before any paste leaves the confirmed stamp unchanged, releases its claim and is
tried again on a later cycle. A turn whose submit ae cannot confirm is never sent
again for that render. While that render stays current, the overview
shows `orchestrator charter update uncertain: ae stop orchestrator, then
ae orchestrator`, which the owner runs from another terminal; for the seat of a
named instance it names that instance and its own ae command instead. The
orchestrator must not stop itself.

## Owner standing rules

The owner's standing rules for the seat live in one file in ae's state root,
`orchestrator-rules.md` (`~/.ae/orchestrator-rules.md` for the default root,
and the named instance's own root otherwise). The file is UTF-8 text of at most
16 KiB, and ae never interprets it: it is the owner's own words. The seeded
charter teaches the seat the `## Focus` rules (keep to the owner's essential
goal; give a real problem the rounds it needs and a theoretical one none; park
a side case in one backlog line) and the protocol below.

- **At every start.** A launch, an exact resume (a Muse one excepted, see Two
  gaps below) and a carried reseat of the orchestrator seat read the file again and append its content to the seat's
  launch context as one block, `OWNER STANDING RULES (from <path>) — <n> bytes:`
  up to the line `--- END OWNER STANDING RULES ---`. A missing or empty file
  gives one line that names the file instead. A file ae refuses as a whole (over
  16 KiB, not UTF-8, holding a NUL byte, or not a regular file: a symlink, a
  directory, a FIFO)
  gives the same kind of line and ONE `ae:` warning on stderr, never a cut
  prefix. A NUL byte also refuses the file, because a tool's launch argument
  cannot carry one; the launch itself goes on. The launch records which rules it handed the seat as `rules.main`
  (the SHA-256 of the file, or `-`) and `rules_launch.main`. The file's text
  never counts toward the charter version.
- **While the seat runs.** The watchdog sends one `RULES UPDATE (ae <version>)`
  turn for each change of the file. It sends one only when the seat is the
  proved orchestrator, holds the current charter (a seat behind it gets the
  `CHARTER UPDATE` first), has declared `done` or `waiting-user` at an idle
  input box (only `done` for a tool whose input box ae cannot read), and its
  launch holds other rules than the file holds now. The turn
  uses a pointer to a saved body when the block is long. The watchdog reads the
  file again just before the paste: a file that changed, was removed or turned
  refused in between pastes nothing, and the next cycle sends it as it is then.
  The turn carries the whole block, and the seat reads it as replacing every
  block it holds. A removed or emptied file sends a turn that says the held
  rules no longer apply. A landed turn stamps the launch; a turn refused before
  any paste is tried again; a turn whose submit ae cannot confirm may be in
  force, so it is not sent again for those bytes, and a file restored to the
  bytes the stamp holds gets one corrective turn. Rules A, then B, then A again
  send two turns, one per change. A refused file sends nothing: the seat keeps
  what it holds until the owner fixes the file. The charter update turn says in
  its first line that an `OWNER STANDING RULES` block the seat holds stays in
  force.
- **Who writes the file.** The owner edits it by hand, or states a standing rule
  to the seat in the owner's own words (chat, Telegram, or an unmarked turn in
  the pane). The seat then writes the whole file once, with the owner input id
  beside each rule. This is the one file the seat may write. It never pastes
  another session's text into it, and it needs no new helper.
- **Two gaps.** A Muse exact resume sends no new context turn, and a tool with
  no context channel hands the seat no launch context at all, so neither start
  carries the rules block and neither records a stamp. Such a seat keeps the
  rules its conversation already holds. The watchdog reads such a launch as
  holding no rules, so it sends the `RULES UPDATE` turn above when the file
  holds rules, but it sends nothing when the file is missing or empty: a
  removal does not reach the conversation while the launch has no recorded
  rules and no pending update. Once a `RULES UPDATE` has landed, the launch
  records those rules and a later removal arrives like any other change. `ae stop orchestrator` then
  `ae orchestrator` is no fresh start for Muse, because it takes the same exact
  resume again. Only a start that begins a new conversation hands a seat with a
  context channel the file again, and a tool with no channel never gets it at a
  start.

## Dependencies

None beyond ae and one configured agent CLI. Fleet overview, minimum spacing, and
relay are core ae operations; no Python, `jq`, or `curl` sidecar is needed.
