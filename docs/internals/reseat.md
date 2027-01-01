# Moving a seat to another tool (`ae reseat`)

The verb is `src/l4_orchestration/reseat.rs`. It owns the argv, the refusal ladder and the
order; it owns no liveness rule and no paste of its own.

## What it reuses, and why that is the point

`relaunch` already answers "is this seat's tool provably gone, and may ae
paste into its pane". A reseat asks exactly the same question — the only
difference is what gets pasted afterwards — so `src/l4_orchestration/seat_relaunch.rs` keeps
that answer and lends it out:

| Borrowed | What it decides |
|---|---|
| `prove_dead` | the whole dead-proof ladder: the pane exists, is not dead, carries a slot, records a tool, has a usable work dir, resolves a seat command, is not running that tool, is not busy, and reads `Dead` to the one liveness owner |
| `usable_work_dir` | the session's recorded working copy, or the one refusal that names it gone — shared because the stop needs the same answer BEFORE it kills anything |
| `identity_proven` | whether the seat's own tool holds the pane, which is how the stop decides there is anything to stop |
| `start` | the launch-attempt stamp, the capture floor, the input-line clear, the `cd` + `_run` paste, and the tool-identity poll |
| `observe_identity` | one reading: the pane's foreground always, the process walk when the caller is spending a snapshot |
| `turn_verdict` | what a turn outcome means for the exit code |

They differ in ONE word. `Verb { imperative, past }` is what a refusal names,
so `nothing to relaunch` and `nothing to reseat` are the same sentence rather
than two copies of a ladder that would drift. `RELAUNCH_VERB` keeps every
existing refusal byte-identical.

## The order

For an ordinary move, ae checks the session's records before it consults tmux.
A stopped session diagnoses a typo exactly as a running one does.

1. the argv: `<session> <agent> --using <profile[@client]> [--stop-unknown]`,
   either flag anywhere, or `--conversation <id>[@<login>]` with or without `--using`; `profile@client` splits once at `@` (the grammar a
   launch `--seat` and a spawn share), and a malformed value is refused naming it;
2. the session, in the world the caller already enumerated;
3. the caller rule: outside the two cross-session moves at a proven limit,
   a stamped seat may reseat only its own session. An unstamped shell may
   reseat any session, and a pane with only one of the two stamps
   (`@ae_agent`, `@ae_slot`) is refused, `--cancel` included;
4. the roster: which slot seats this agent, and what profile and client it records;
5. something moves (`relaunch` is the other verb): the profile differs, or the
   same profile asks for another client — a pair for a label the seat does not
   record, or a BARE profile on a seat that records a usable client label,
   which returns it to the profile's own account (the one named exception to
   "a bare reseat behaves as before"). A bare profile on a seat with no client
   row, or one whose row ae cannot read, is refused as `already runs`. A named
   conversation is a move of its own and passes;
6. the profile resolves — bare: the same resolution `run::read_seat` makes for a
   seat with no client override, so a profile accepted here is one `_run` can
   launch. No tool-class judgement: a reseat accepts exactly the profiles a
   launch does. PAIR: the spawn's own gate, `session_launch::approved_pair` —
   the session's recorded GLOBAL config alone (a project overlay can neither
   approve a pair nor redefine an approved name), `[client_pairs]` approval
   before existence, the same-known-adapter gate and the first-start store
   proof — then the account the pair selects, which ae must be able to name.
   Any move onto a seat whose client row ae cannot read is refused here too,
   with that read's words; a pair move's auto-reseat cover warning judges
   the account the pair selects (`leg::cover_warning_through`);
7. the pane: not the CALLER'S own — a seat cannot reseat itself, because the
   tool running the command is the one that would be replaced under it — and
   its stamp must agree with the roster slot. One seat has a way round it: the
   PROVED orchestrator seat queues its own move as a request the watchdog runs
   after its turn ("A requested move", below); every other seat's own pane is
   refused here unchanged.

Then, under `.lifecycle.<session>.lock`:

7a. the CARRY CHECK and the TOOL-CHANGE NOTE, before anything is stopped. A
    move that will carry (the ladder below, step 1) walks the whole copy set
    with `carry::Mode::Check` — the copy's own walk, every node classified,
    read and compared, nothing created — and a failure refuses here, exit 1,
    nothing stopped, written or journaled. What it decided to ARCHIVE is kept
    as its `carry::Proof` and handed to the copy in step 9a. A tool change (recorded `agent_bin`
    differs from the new binary) prints ONE stderr note instead, a dead pane
    included: if the move succeeds it starts a fresh conversation, a recorded
    id that passes the UUID grammar stays behind as a predecessor, and ae
    searches for no conversation the records do not name. A working copy ae
    cannot use skips the Check; step 8 or 9 names it;
8. the STOP (`stop_running_tool`), for a seat whose tool is still running. A
   seat already gone returns straight to step 9 having read nothing but the
   pane, and every arm here refuses BEFORE the respawn, which is the one
   write: the working copy (a durable fact the records already carry, and
   refusing on it after a kill would be the worst order this verb could
   take); the caller proven not to be running UNDER the target, because the
   pane check at step 7 is only half that rule — a process the target's own
   tool started carries no `$TMUX_PANE` to compare, so `procs::lineage`
   walks the tree, and a missing pid, an unusable table, a missing row for the
   pane or the caller, or an ancestry broken before either REFUSES by name; the
   TREE, from that same snapshot: a known harness the seat does not record
   anywhere in it, or one ae cannot place outside it (`procs::harness_rows`),
   REFUSES by tool, pid and parent, because the respawn ends the whole tree,
   and no flag lifts it; the pane's
   SEND-LOCK, asked with a short wait of its own because the lifecycle lock is
   already held; then the FRAME.

   ae reads the frame twice, `FRAME_GAP` apart. A failed capture gives
   `Unknown`. A `Busy` frame refuses immediately, except for the
   [frozen Codex check](#the-frozen-codex-witness). An occupied box can
   make the frame unreadable while a turn runs. So on the same captures,
   `turn_behind_input` also checks the evidence that `running_turn` uses
   outside the box. If either reading shows a Claude spinner, retry or interrupt
   offer, ae refuses with every flag. An earlier limit notice changes nothing.

   A Codex draft needs `--stop-unknown`. With that flag, if either reading
   shows a turn behind the draft, ae requires two identical, valid UTF-8
   captures. It compares all bytes, including text outside the timer.
   No watchdog witness is needed for a draft. A live turn can end if its
   screen stays still for that second.

   Ordinarily ae needs two `Idle` readings. Only Claude and Codex can prove
   them. Muse uses Claude's input model but draws its own frame, so it
   reads `Unknown`, as does every unmodelled composer. `--stop-unknown`
   accepts an unreadable frame. A vendor usage limit can also permit a
   stop if both readings prove it over an empty box (`limit_proven`).
   With an `Unknown` verdict the limit row must be the nearest row above the
   box, never one left in the transcript, or claude 2.1.296's own measured
   `⏺ Automatic continue cancelled · /rate-limit-options to re-arm` row (a limit
   wait the human cancelled, a finished turn), or the cell still STANDS
   (`watchdog::limit_standing`): only blank rows, user-echo blocks and the
   vendor's own limit furniture follow it down to the box. A message delivered
   to a limited seat is echoed under the cell, and claude 2.1.317 draws its
   `⏺ Usage limit reached · continuing automatically …` head under the cell
   (2.1.296 turn 1 as well), so neither is a turn; the nearest-row rule alone
   refused both. The cell ends at its first blank or non-indented row. An echo
   is a column-0 `❯` with text, then rows that are blank or indented two
   spaces or more and do not open with a transcript mark glyph (`⎿ ⏺ ● ✻ ✽ ✶
   ✳ ✢ ·`): the blanks between a pasted body's paragraphs sit INSIDE the echo
   (measured) and never close it, a column-0 row always does. Furniture is a
   column-0 `⏺ Usage limit reached…` head, the exact cancelled-wait row, or a
   row the frame grammar reads as finished (`✻ … · done`). Every other row —
   an assistant or tool row, a spinner, a quoted `⎿` — refuses, and it is the
   refusal's first clause. The scan reads the same 20-row bottom window as the
   notice, so a delivery echo long enough to push the cell out of it is
   `no limit row` while the echo is held (claude 2.1.317 fails each delivery's
   turn and draws a fresh cell under its echo, which brings the cell back).
   claude 2.1.296 draws a `⚠ Usage limit
   reached` row and its `Continuing automatically at` row BELOW the box, which
   the frame grammar reads as footer there only. The unreadable-frame refusal
   leads with `frame not proven (<why>)` — `no frame` (no capture, a draft or
   queued text in the box, unreadable chrome), `no limit row` (no cell in the
   window, or no empty box under it) or `row after the limit row: "<row>"`
   (the first row that could mean work, trimmed, at most 80 chars, quotes
   removed), from the first reading that proves nothing, or `the frame changed
   between the two readings` when each reading proves but not alike (an idle
   box, then a limit proof) — then the exact
   `ae reseat … --stop-unknown` command (the move as typed: client, tier and
   conversation kept, the flag last) and its precondition, because a
   journal record keeps only the line's head, and the reason must be in it.

   Muse has a limit proof of its own, and only that (`watchdog::limit_standing(
   buf, "muse")`; its frames still classify `Unknown`, idle ones included, so
   `limit_proven` skips the claude grammar for it). A Muse seat that hit its
   quota stops on its limit block (muse-wonder-full-1.0, measured on two
   limited seats): the newest transcript block is the column-0 `◆ Usage limit
   reached…` head with its indented `This turn stopped because your usage limit
   was reached.` row and the known follow-ups (`Your usage resets at …`, `Check
   /usage for details.`, `Send a message to continue when usage is available.`),
   followed only by blank rows and the quota warning (`⚠ Usage nearly
   exhausted…`, `This task may stop before it finishes.`), the `── Voice input`
   rule (a labelled `── Voice input (<hint>) ──…` drawn out to the closing rule's
   width), an EMPTY `❯` row, the closing rule, and below it the model footer
   (`model · effort · path · mode`) ALONE: the model one of the six ids the
   fleet's muse profiles run (`watchdog::MUSE_MODELS`, the `-contributor` ids
   included, because a contributor seat has been measured drawing the base id),
   effort `max` or `xhigh`, a `~` or `/` path and the `YOLO` mode every profile
   sets. A NEW Muse model id must be added to that list; until it is, the stop
   fails closed (`row after the limit row: "<footer>"`). Muse does not continue by itself, so
   a move is the only way off. The head is the phrase alone or followed by ` · ` and its tail (`reachedElsewhere`
   is no head). The per-turn `model failed: API error 429` row is
   no stop here. Any other row refuses and is quoted (`row after the limit row:
   "<row>"`: an unknown follow-up, a row after the block, a second or unknown
   row below the box), a draft or a second-line draft is `no empty box under
   the limit row`, a block missing or pushed out of Muse's 16-row bottom window
   is `no limit row`, and ANY `└` row below the box — a background task,
   running, watching or finished, because the stop kills what it watches — is
   `background task: "<row>"`. The scan reads the final frame only, so a
   Muse version that draws these rows differently refuses until its frame is
   measured (named residual: a task list long enough to push the block out of
   the window refuses as `no limit row`).

   Agy has a limit proof of its own too, and only that (`watchdog::limit_standing(
   buf, "agy")`; its input is unmodelled, so it still classifies `Unknown`, and
   headroom moves, effort and a plain reseat are as they were). On BOTH readings
   the capture's tail must be the newest column-0 `⚠ Individual quota reached…`
   row (the glyph, one space), the `Error ID: ` row directly under it, then only
   blank rows and exactly the measured empty composer (rule, an empty `>` row,
   rule, `? for shortcuts` last, read by `deliver::region::composed_ui`). Any other
   row refuses and is quoted (`row after the limit row: "<row>"`), a draft or a
   wrapped draft is `no empty box under the limit row`, and the Error ID row ends
   the cell, so work abutting it refuses. A limit row agy wraps over several rows
   (its changelog says it wraps alerts itself, so a pane narrower than the row
   draws it so) refuses as a row after the limit row, and a limit row with a blank
   or no row under it (no `Error ID:` row) is `no empty box under the limit row`;
   the step is `--stop-unknown`. An agy seat that is not on its limit keeps its
   `no frame` reason. Named residual: no live capture of the rows under the
   limit exists, so a frame that draws anything else there refuses until it is
   measured. The reset in the row is relative and never read: an agy limit has no
   known reset, so the limit trigger moves the seat.

   Claude and Codex mark running background work themselves, and one reader
   (`harness_state::background_work`) names it from one place per tool: the
   cell of Claude's mode row that starts with a count, such as `1 shell`,
   `1 shell, 1 monitor` or `2 background tasks`, and the `N background
   terminal(s) running` row directly over Codex's box. The word after the count
   is not checked: a refused stop is cheap, ended work is not. A cut Claude cell
   also counts at the end of the row, even if only the separator `·` follows
   the mode. At 40 to 42 columns, Vim's `-- INSERT --` and the bypass mode
   leave no room even for that separator. ae holds the stop with
   `background count cut` because a running shell could be hidden. Widen the
   pane to check. The overview needs visible evidence to mark the seat working.
   A lone Claude agent has no count, and the mode row is gone while the
   owner selects or views an agent. Then the block under the box, a `main` row and
   one row per agent, each with `⏺` or `◯`, is the marker `background agent`. An
   ended agent leaves the block, but in its own open view it stays, and holds the
   stop, until the owner returns to `main`. The block names the work before a bare
   separator does. The words in a done row, the transcript or a draft decide
   nothing. The marker is asked after the Busy checks,
   so a busy seat with `1 shell` is refused as `busy`, and only under a policy that
   lets an idle or a quiet frame stop: `StopPolicy::Limit` keeps its own refusal.
   A marker on either reading makes ae refuse the stop as `background-task`.
   The refusal names the marker and advises you to end the work. Except on an
   effort or refresh restart in place, it also gives the command with
   `--stop-unknown`. This flag ends the running work. A limit proven on both readings and
   `--stop-unknown` stop as before. `classify` does not read the marker, so an
   idle seat with a shell still takes messages. A headroom move holds on it once
   per episode (`Frame::Background`), and a queued request of the orchestrator waits.

   A background task is kept unless a LONG limit proves it may end (#304). When
   the reading that decides the refusal shows nothing but the stop and its
   tasks (`watchdog::muse_background_tasks`: below the box an optional
   `main · ↓ to select`, one or more `└ <glyph> <title>` rows and the model
   footer last, nothing else, in that order), the refusal is class
   `background-task` and its step reads `once its box is empty and its
   background task may end, run: … --stop-unknown`. A task's identity is its
   title, cut at the first run of two spaces: its glyph (`◇`, `◈`, `◆`), status
   and elapsed time change on their own. Any other row beside a task keeps
   `unknown-frame`.

   An auto reseat move of a LIMIT episode (never a headroom one, never
   `ae reseat` by hand) may stop such a seat, ending its tasks, when ALL of this
   holds (`autoreseat::long_limit_stop`, both bounds inclusive): both readings
   show the same tasks in the same order; each reading's own vendor row
   (`watchdog::muse_limit_reset`) states the same absolute reset, at least
   `LONG_LIMIT_SECS` (12 h) ahead; and the episode's key is at least
   `BACKGROUND_GRACE_SECS` (10 min) old. That vendor row is Muse's column-0
   `◆ model failed: API error 429 [request_id=<uuid>]: Subscription quota
   exhausted. Your usage window resets at <YYYY-MM-DDTHH:MM:SSZ>.
   (rate_limit_error)`, joined from the indented rows Muse wraps it over (three
   at 80 columns, measured), whole, read by the same sentence reader as a
   failed run's stdout (`quota::muse::limit_reason`). It must be the newest such
   row above the newest stop head, with ONLY blank rows and user echoes (a
   column-0 `❯ <text>` row and the blank or indented rows after it) between
   them: a composer, a footer, a task, transcript or shell row there may be an
   earlier incarnation's screen left in the scrollback. Bounded guarantee: this
   refuses every residue shape measured; an old incarnation whose residue is
   ONLY blank rows and echoes is not told apart (after an in-place relaunch onto
   another Muse login, its reset would be lent to this one). A local time in
   the stop block (`Your usage resets at Nov 9 at 1:00 AM`) names no year or
   zone and is never read, and Muse has no quota identity to join a cache
   reading to, so the pane row is the only instant.

   The proof is taken again at the stop's LAST word: after the caller's hook,
   under the lifecycle and send locks, immediately before `respawn-pane`, a
   THIRD reading must prove what the two did at a fresh clock (a draft, a new
   turn, another task or reset refuses), the server's clients must be readable,
   and no client viewing the pane may have given input since the attempt
   opened, or carry an activity ae cannot read: the send-lock does not hold the
   keyboard. Any gap there refuses `background-task` and nothing is stopped.
   With `auto_reseat_grace_secs` under 600 the first attempt refuses (`its
   limit is under 10 min old`) and the move comes a round later, after
   `RETRY_COOLDOWN_SECS`; it is never promised at ten minutes. A limit under
   12 h away refuses (`its limit resets in under 12 h`) as any other round.

   Then `respawn-pane -k -c <work_dir>` through `session_tmux::Op::RespawnPane`
   — the op the monitor panes already use, on the existing tmux door. Measured
   on tmux 3.7b: the pane id, its `@ae_*` options, its index and its scrollback
   survive; its process tree does not; tmux's default shell comes back in the
   `-c` directory. A tmux that refuses the argv leaves the tool running and
   says so in its own words. A BOUNDED 10 s wait for `pane_back_at_shell`
   follows — a shell in the foreground with nothing under it, every gap false
   so it times out rather than call a pane it could not read idle. It must hold
   UNBROKEN for `STOP_SETTLE` (1 s, `settled`), because a fresh shell reads idle
   before its startup hooks start their children and the dead proof would then
   refuse busy; a child later than that window still races (named residual). On
   timeout the refusal names what holds the pane with the meta untouched.
   Last, the stop's own event, written once the pane is PROVEN back at its
   shell and never before, naming the binary ended because the meta keeps only
   the current one.
9. `prove_dead`, which refuses a pane running a KNOWN harness other than the
   recorded one BY NAME (`procs::observed_harness`, diagnosis only; `ae doctor`
   names the same seat) rather than as busy;
9a. the CARRY question (`src/l3_services/carry.rs`) — see below. Asked here, past the dead
    proof and before anything is removed, so every refusal costs only the
    reading. A move that does not carry leaves steps 10-17 exactly as they
    were. A copy failure here is only what appeared after 7a — the target
    account is outside the lock — or a write the Check never tries, and it
    keeps the loud seeded fallback. The KEEP question (below) is asked at the
    same point, and only for a move that stays in its account;
10. the seed pack is BUILT — before anything is removed, because it reads the
    seat's recorded first message and step 11 deletes that file;
11. the seed is published as `seed.<agent>.md` (0600), then `run::clear_slot`
    removes the start marker, the prompt file, the launch script and the
    per-tool id files, so the successor's `_run` has no stale first message
    and no resume decision to make. A CARRIED seat publishes no seed and then
    puts the start marker BACK: `_run` reads exactly that file to choose
    between creating a conversation and resuming one, so without it the store
    would be copied and the successor would open a new conversation beside it.
    A KEPT seat does the same, its pack held in memory for the post-start proof;
12. ONE guarded meta replacement (`meta::publish_proven_seat_move`). Unless it succeeds, stop here;
13. `read_seat` again — the command, the tool and the conversation are the new
    profile's now — then `start`.

The lock is DROPPED before any readiness wait, because a gated turn blocks up
to 45 s and no session may be held out of its own lifecycle for that. Past it:

14. the tool's OWN launch turn where its adapter has one (codex's rollout does
    not exist until a user turn, and that registration handshake must not sit
    under a 24 KB seed);
15. the seed, as `⟦ae:ctx⟧` — `provenance` puts the marker on, because
    `deliver_launch_turn` pastes its text verbatim. A carried seat is handed
    none: it resumed the conversation itself. A kept seat is handed none
    either, unless the post-start proof finds its resume fell back;
16. the post-launch capture for a slot that still reads `pending`;
17. a LAST identity reading, because exit 0 means the seat is up NOW.

## The meta move

`meta::reseated_from` is pure. Production writes through
`meta::publish_proven_seat_move`. A reseat holds the lifecycle lock so no second
reseat interleaves, but a `retire` plus a re-`spawn` can land a DIFFERENT seat on
the slot, under the same name too, and that successor must not inherit the move.

One guarded replacement makes two checks under the meta lock:

- **Launch proof.** `publish_proven_seat_move` calls `meta::seat_move_launch`.
  `launch_id.<slot>` must equal what the reseat read under the lifecycle lock,
  before the stop. An absent row is a proof too: a seat older than launch ids has
  none, and the row must still be absent.
- **Name guard.** `seat_move_from` requires `seat.<slot>` to name the proven agent.

A bare, empty or repeated `launch_id.<slot>` row is damaged and proves nothing.
The reseat refuses it before the stop, and the publication writes nothing if it
finds one.

A skipped publication ends the reseat. It writes no meta row and no effort ending. It does not enter
the start step, so there is no `.launch-attempt` stamp, no `capture_floor` write and no paste. The
reseat exits 1 and says that it could not verify the move. A failed write also ends the reseat before
the start. Its message says that the move was not written, or was written but may not survive a crash.
Each of these messages names the seat, its slot and the session. When ae reports a write failure, the
message asks you to confirm that the original seat still owns the slot and that its pane is at a shell.
The name alone does not prove that. Only then repeat the intended reseat with the same destination, and
with the same conversation for a `--conversation` move. When ae skipped the write or is not sure of it,
the message asks you to check the seat and profile now recorded. It allows `relaunch` only when the
intended seat owns the slot and its pane is at a shell. A `--conversation` move prints no command to
run again.

Earlier effects stay. The reseat can already have stopped the tool, carried the conversation, cleared
the slot's launch files and published the seed file. The checks protect none of these. The two journal
records differ. The seat-launch record is an attempt record: it is appended before the checks, a failed
append only warns, and it can name a move that never landed. Its prior launch is the one the reseat
proved before the stop. The effort ending is appended inside the
publication, after the checks hold and before the write: a failed append stops the write. A seat that
takes the slot after a landed publication is not protected either, because the start writes
`capture_floor` by slot. The start targets the pane that the reseat admitted, so an attempt is not a
delivery to the replacement.

`meta::Conversation` says what becomes of the conversation, as ONE value: the
arms differ in three rows at once, and a caller able to spell half of each
would publish a seat whose records contradict themselves.

`Fresh` WRITES `harness_session` (a fresh UUID where the tool takes one at
launch, `pending` otherwise) and `capture_floor`, and appends the old
conversation to `harness_session_prior` TAGGED with the tool that owns it — the
whole point of the tag, since the successor's tool reads a different store. It
REMOVES `config_home` and `config_home_base`.

`Carried` touches NONE of those four: the seat still holds the conversation the
row names, a retained exact conversation keeps the floor it was born under, and
nothing was abandoned, so there is no predecessor. It REWRITES `config_home`
and `config_home_base` to the target account instead, in that same replacement —
a published conversation whose store no row names is the window that would let a
later reader resolve it in the home the seat just left.

### The conversation a live Claude seat works in

Claude's own answer to its account question makes a copy with a new id, and so
does `/branch`. `src/l3_services/forkid.rs` finds the conversation a seat works
in from three facts, never from a guess: the tool's process, proven under the
seat's pane; Claude's record of that process
(`<config home>/sessions/<pid>.json`), which must name the same pid, start,
directory and, on Linux, pid namespace; and the first conversation row of the
file it names, whose `forkedFrom` must lead back to the recorded id over at most
16 copies. `settle` then records the copy under the meta lock: the strict resume
line first, then the id with the old one as a predecessor, the instructions proof
of the same start, and one `session-id-replaced` row. A conversation that does not
lead back is named and changes nothing, and a missing fact proves nothing. A live
conversation that ae cannot record holds: a reseat refuses with nothing stopped,
ae's own answer presses no key, and a stop or an end names it and goes on.

The watchdog asks once per cycle after it proved the start. Only an answer that a
file proved, that the conversation is no copy, is remembered, until the start or
the named id changes: `/clear` makes such a conversation (2.1.358; for under a
second its file has no conversation row yet, and a reseat then holds). A reseat, a refresh,
a stop, an end and a retire ask before they stop the tool. A reseat records the
copy and moves it in the same call; only a copy that appears after that look, and
before the stop, refuses the move with nothing stopped, and the next call moves it. A named
conversation is the exception: a copy its own look records refuses it once. After a start the
report says `kept` or `carried` only for the conversation the process names, and
otherwise that ae could not check it. A Claude that writes no such record makes
that start up to about two seconds longer.

Named residuals. The change of the id at a copy was measured on macOS; on Linux
only the form of the record was. A copy made after the last look before a stop,
and one made by a tool that was killed while no watchdog ran, stay unseen.

### A conversation a person names (`reseat::choice`)

`--conversation <id>[@<login>]` is the only way to a conversation the records do not lead to. ae
proves the file and nothing about its family. In order, under the lifecycle lock and before the stop:

1. `settle`: the calling pane has neither stamp, or its slot and its name stand together in the row of
   the lead or the colead; a damaged pair of stamps refuses; and the seat records a Claude
   conversation; then the look every move takes, which refuses when it records a copy, because the
   person chose without knowing it;
2. the start is Claude on an account ae can name;
3. `<state root>/sessions/.conversation-choice.lock`, held until the move is published, so two choices
   of one id cannot both find it unclaimed;
4. the one login of `global_clients` and the default store that has the file. A login ae cannot name or
   look into refuses a choice that names no login, because it may hold the file too;
5. the file itself, a regular one with no link between it and the login's store (`carry::pinned`), and
   its first conversation row, read as `forkid::parent` reads it: `Unclear` refuses;
6. `claims::recorded_elsewhere`: the present conversation of every seat of every session. A predecessor
   is no claim. A record that cannot be judged refuses;
7. another login: the carry's Check as `Mode::Pin`, whose proof holds the source by inode, size, time
   and bytes, so the Copy takes exactly that file. A target that differs, or that the Copy would
   archive, refuses.

Past the stop the path is walked again and the file's inode, size and time are compared once more. No failure there restarts the
old conversation or falls back to a seed. The strict resume record names the replaced conversation for
the present launch and the chosen one for the next, so a start between the two opens neither by guess.
`meta::Conversation::Chosen` publishes the id with its account rows and the replaced id as a
predecessor in one replacement, and removes `capture_floor` and `context`, which date the replaced one.

`Kept` touches none of the four and leaves the account rows as they are: the
same tool in the same account resumes the same conversation.

All four arms WRITE `profile`, `agent_bin` and `launch_id`, and REMOVE `launch_time`
(it would date a launch that has not happened), `observed_model` and its pin
(they would read as drift the moment the new tool answers, and a second account
of one tool may well serve a different one), and `client` (a launch's
`profile@client` override, for a profile this seat no longer runs).
The client row is removed rather than emptied: an empty override is not the
same fact as no override.

A PAIR move (`--using profile@client`, `meta::SeatMove::pair`) instead writes
ONE `client.<slot>` row after that removal, so any earlier rows collapse to it,
and the replacement names the account the client selects in every arm: `Fresh`
WRITES the pair's `config_home` and implicit base (a bare `Fresh` removes them
and leaves them to `_run`'s first start); `Carried` writes the account it was
copied into, built from the same resolved account (`reseat::Moving::account`)
as the pair's identity; `Kept` leaves the rows `reseat::keeps` proved, under
the lock, are that account. The pair's first start runs the gate-judged command
as the `_run` snapshot, so an overlay cannot swap either name. The reseat
record's `from` and `to` spell `profile@client` wherever a client applies
(human text only; `profile.<slot>` stays bare).

All four arms also REMOVE every `effort.<slot>` line, bare, damaged and CR-ended
ones included: a quota-driven effort record belongs to the setup that is
leaving, and the `reseat` record resets the seat's effort fold in the journal.
Before that removal is published, `meta::publish_proven_seat_move` journals the
record's end, under `meta.lock` and then the journal lock: ONE watchdog
`effort-discarded`, ref the record's episode (empty for a damaged record),
summary `reseat`. A seat without an effort line reads no journal. A skipped
publication journals no ending. An append that fails publishes nothing, so the
seat keeps its profile, its rows and its record, and the reseat says the move
was not written. An applied episode has
ONE journaled ending, whichever path wrote it: when the journal already holds
a well-formed watchdog discard for the seat with the record's ref after its
last `effort-episode` (a retried reseat, or a resume's `off` or `fresh`
discard whose meta publish failed), the reseat reuses it and writes none
(`effort_journal::ended`). A discard for another episode or with an unknown reason
does not count. An unterminated journal tail is terminated first, so the
watchdog reads exactly that one ending. The retire path
does not journal one: `identity::removable_slot` refuses `main` and every
`worker.*` slot, and only `main` and `worker.0` carry effort records.
A resume decides the same record in `effort::on_resume`, first rule wins. It
folds the journal AFTER the resume trim, which keeps a live record's episode
evidence (`effort::retained`): an episode older than the newest 1000 lines
still proves the record, so its replay and its later restore stay reachable.

| Seat on resume | Effort record |
|---|---|
| no record | nothing |
| not the retained conversation (create, fallback, a new compacted id) | dropped, `fresh`; a `restart-down` record is journaled `effort-failed` instead, its authorized step down spent |
| `auto_effort = off` | dropped, `off` |
| switch unusable, record damaged, another seat or setup, journal unproven, yielded | kept, profile as written |
| a `restart-down`/`restart-up` move, guard ok | replayed to its target when the journal reserves exactly that move for its episode and threshold, unyielded; otherwise refused |
| a move still pending, switch on | refused before the start marker |
| applied, guard and journal agree | one effort value rewritten to the recorded level |

A drop journals `effort-discarded` as the watchdog FIRST, then publishes the
meta without the lines, under one hold of `meta.lock`, and only while the
seat, its launch and the raw lines are still the ones `_run` read. A fallback
drops them in its own replacement. Each discard says one stderr line: a seat
that moved or a record that could not be journaled keeps the lines; a journaled
discard whose meta write failed keeps them too, and the next off-resume
discards again; one whose directory sync failed has them visibly gone, durability
unproven. A kept record says nothing. Either way the launch goes ahead at the
profile's effort.

The live restart under `auto_effort` is settled by the next leg after a
crash, never by a second stop: a reservation with no record or no respawn is
`effort-failed`, and a restarted tool with no outcome is proven again by
`Ctx::prove`. One window is a NAMED residual (plan W7): an `up` move whose
meta clear landed while its journal did not leaves nothing to prove against —
the record carried the identity and the old pid. The next leg journals
`effort-failed` with `outcome unproven: record cleared, identity and pid receipt
lost, profile effort expected` and tells the seat the same, never `restart
failed` and never `restored`, because neither is known. The episode makes no
further attempt.

A conversation the tagger cannot prove is not handed on: `prior_with` refuses
an id it cannot judge rather than recording a guess, so a seat whose capture
never completed leaves no predecessor row.

## The three crash windows

None is atomic and none needs to be — all are finished by hand with a verb
that already exists, and nothing before the stop needs undoing.

| Interrupted | What is on disk | The way forward |
|---|---|---|
| between the stop and the slot cleanup | old profile recorded, launch files intact, pane at its shell | `relaunch <agent>` — the seat comes back on the tool it had |
| between the slot cleanup and the meta write | old profile recorded, no start marker, no launch files | `relaunch <agent>` — the seat comes back on the tool it had |
| between the meta write and the tool starting | new profile recorded, pane at its shell | `relaunch <agent>` — the refusal says so by name |

A stop with no record is the shape ae prefers to a record with no stop: the
first is recovered from the meta, the second would mislead every later reader.

## What the stop does NOT cover

During the 1–20 seconds between the stop and the next launch, the watchdog
can see a shell and book one `agent process dead — dropped to shell` alert.
The stop gives the watchdog no stamp. `seat_relaunch::start` writes
`.launch-attempt` when the launch begins. If the launch id stays the same,
the last start can still prove that the old tool ended. The watchdog can
then report the death until the shell starts the new command, usually a
fraction of a second after the stamp. The next cycle that sees
the successor clears the alert with `dead-cleared`. Telegram skips the alert.
The [owner notice](watchdog.md#when-every-lead-is-dead) requires 15 awake
minutes without a working lead.

## The seed

ONE builder: `lib.rs::seat_pack` renders the pack, `run_seat_pack` prints it
for `ae brief --seat`, and this verb pastes it. What a human reads before a
move and what the successor is given are therefore the same document.

Because it is PASTED, every field the pack takes out of a record goes through
`seatpack::neutralise`, which is also what strips control bytes: an escape
sequence, a bell or a bracketed-paste terminator in a memo, a state reason or
a quoted turn would be KEYSTROKES in the successor's pane. The pin that keeps
that honest poisons every input field and reads the whole rendered document
back looking for any control character but a newline.

Section 5 carries the stored text of each open request, and that file is hostile
input too. The record only says that there is one: the pack opens the name ae
gives that request's body, in this session's own real `messages/` directory,
follows no link and reads no more than the chat's body cap. A file that fails
any of this is reported as missing or unreadable, and the request keeps its
summary, header and reply command. A request that recorded no file (`assign`)
keeps its summary and claims no missing file.

ONE field is proven rather than cleaned: a request id, which the pack also
prints into a `reply` command, so a cleaned one would name a request that does
not exist. `seatpack::minted_requests` drops a row failing
`tracked::is_request_id` whole and counts it.

Before section 1 the pack lists recent owner answers from the session's journal.
`owner_answers` in `console/relay_verify.rs` checks console asks with the same
lookup as `requests --verify`. It keeps the newest eight that read `owner ingress`,
said strictly under seven days ago and not in the future. Before acting on a
listed order, the successor checks whether it is done or withdrawn. When two
orders contradict each other, the newer order wins over the older one.
An instruction outside the list still applies within its scope and conditions.

Each entry starts with `<id> <time> <first line>`. The pack keeps line breaks
and lists, folds whitespace on each line and quotes initial ae markers.
It keeps up to 2,000 Unicode scalar values per order after this cleanup.
The whole section fits in 8,000 characters, including the heading, note and
blank line. The pack reserves each id, time and cut mark before it fills the
section with the newest orders first. Each cut mark names the command
`requests --verify <id>` with the actual id, even when no words fit.

A readable store with no matching rows prints
`owner answers: none`; one that cannot be read strictly, or a session without a usable
`session_id`, prints `owner answers: unknown (<reason>)`. The `none` and
`unknown` lines always stay.

If the pack still exceeds its 24 KiB target after clipping closed requests
and memo bodies, clip 5 fits the owner section into the remaining bytes.
It reserves the same lookups and keeps the newest words first. Only if the
section cannot hold all the lookups does `[clip 5/owner-answers]` replace it.
Identity and goal stay intact at this step.

A predecessor list is where a record is lost QUIETLY: `meta::prior_with` restarts
from the new id alone when the row is damaged or over cap, so a row the 2->3
migration preserved byte-for-byte goes on the next reseat or capture, reported on
no surface — no event, no coverage line, no refusal. Per-element salvage would
match the reader; the writer does not.

The seed file is KEPT after a successful move. It is what a human re-sends by
hand when a turn did not land — the refusal prints that exact command — and it
is the record of what the successor was actually told.

## The frozen-codex witness

A codex seat whose Busy rests only on its status-row counter (`harness_state::counted_busy`)
can be hung with that counter frozen; the watchdog then decays its Busy to Unknown and, only
while the decayed run was read under a proven tool start, publishes the witness
`@ae_frozen` = `frozen1 <pane> <slot>:<launch>:<pid> <digest> <observed>` (exact grammar:
`harness_state::decode_frozen`; unset on every other cycle and retracted with the rest).
With `--stop-unknown`, and only then, `reseat::frozen_stop` lets two Busy readings stop as
an Unknown seat when all hold: codex, both readings counted Busy, both captures valid UTF-8
(`transport::capture_pane_checked`) and byte-identical, their digest the witness's, the
witness's pane the target, its start the one `autotrust::start_of` proves from the caller
proof's own probe and snapshot AND again from a fresh probe and snapshot after the second
capture, and `0 <= now - observed <= 180 s`. Any gap is today's Busy refusal, byte for byte.
The witness is read only when the first capture is strict and counted codex Busy; every
other Busy refuses on that first reading, with or without the flag. The start is read through
`tracked::launch_row` (a legacy, duplicated or damaged launch row proves none), and the clock
is read after the post-capture re-proof. Without the flag, and only for `ae reseat` typed at
the command line (`Reported::cli`), a first reading that alone passes every check adds one
line naming the same move with the flag, `profile@client` kept; the refusal and its class
stay Busy, and no automatic, requested or restart route asks.

The option is hostile input: anyone on the tmux server can write it. A forged witness can
only turn a Busy refusal into a stop the caller opted into with the flag, on a screen that
did not visibly move between two captures `FRAME_GAP` (1 s) apart while codex counts a live
turn in whole seconds; that actor could kill the pane through tmux anyway. It authenticates
nothing and proves no hang: a running turn whose screen stays still can be stopped too.
Residuals: two unproven starts with one digest keep one watchdog run (display only, never a
witness), and a relaunch whose tool takes the same pid, launch and screen within the bound.

## What it does not reset, and why

`@ae_observed` is a pane option this verb deliberately leaves alone, although
the seat behind it has just changed tool. Three facts make that safe, and all
three have to hold:

- the **watchdog is its one writer**, and it republishes the option every
  cycle from that cycle's own live capture;
- its one **reader that acts** is the same watchdog, restoring its own
  cross-restart idle latch — so a stale value costs at most one cycle and then
  heals itself. Every other reader DRAWS it: `ae list`, the `--json` digest,
  the liveness snapshot that carries it onward;
- **delivery never trusts it.** Every paste is gated by a LIVE capture through
  `deliver::input_ready` / `wait_input_ready`, never by a recorded harness
  state, so a stale option cannot let a turn into a pane that is not ready.

If any of that changes — in particular if a reader ever ACTS on the option
without taking its own capture — this verb owes a reset, and the note is the
place that says so.

## What it does not do

There is no `-f`. Even with `--stop-unknown`, ae refuses a visible turn
unless the Codex screen passes the checks above.

It does not recreate a pane, and it does not touch anything in the session but
the seat named on the argv.

## Carrying the conversation between two accounts (`src/l3_services/carry.rs`)

`src/l3_services/carry.rs` owns this and states its own rules; what belongs here is the
evidence it rests on, the ladder, and what is deliberately left open.

MEASURED 2026-09-19, claude 2.1.278: a transcript copied into another config
home's `projects/<key>/` is found by `--resume <uuid>`, the id is global to the
store, and the resume APPENDS. That is the whole basis, and it is claude's
alone — `ToolAdapter::carry` is where the per-tool fact lives and every other
row is `NotPortable`. codex and muse look portable on paper and are unmeasured;
agy, gemini and opencode keep stores ae has not characterized.

The ladder, all of it under the lifecycle lock the verb already holds:

1. `carry::plan`, pure, and its `None` is SILENT — an ordinary tool change, a
   move inside one account, an id that is not a grammar-proven UUID, or a
   non-portable store all behave exactly as they did before this existed. It
   carries only when the recorded `agent_bin` EQUALS the binary the new profile
   lexes to, the adapter says portable, `capture::is_lowercase_uuid` passes, and
   both accounts resolve to usable paths that DIFFER;
2. the conversation's bytes are read, and the target project directory
   classified, before anything is written;
2a. the copy walks the whole set once more WITHOUT writing and requires the
   very decisions the Check fingerprinted (below), then moves each frozen
   sidecar aside;
3. sidecars, then project memory, then — LAST — the transcript, which is the
   COMMIT MARKER: a crash before it never leaves the NEW conversation half
   there. A transcript the target lacked stays absent, and one archived right
   before its publication leaves its name empty, so nothing is findable; an
   older round-trip copy stays under its name with its OLD bytes, beside
   sidecars that may already be archived or refreshed, until its own archive;
   an identical one stays as it was. That is convergence, not a transaction:
   the next attempt re-copies, no-ops over its own identical files, archives
   what is still stale and commits;
4. back in `reseat`: no seed pack, the start marker PUT BACK — proven writable
   BEFORE step 2, because `clear_slot` removing it and the carry rewriting it
   cannot be one write and the state between them is the one that would open a
   new conversation beside the copied store — and one guarded meta replacement
   that keeps the conversation and rewrites the store rows.

Two decisions worth the ink. The target account is resolved with a CONTROLLED
lookup — `HOME` and nothing else — because `reseat` runs in the caller's process
and the caller's environment is not the pane's; the source comes from the seat's
RECORDED row, because for a retained conversation the record is what names the
store. And paths are COMPUTED from `carry::project_key`, never searched for,
which is what makes the result resumable: `project_key` implements claude's own
rule, every character that is not an ASCII letter or digit becomes `-` (claude
2.1.299: `path.replace(/[^a-zA-Z0-9]/g, "-")`, per UTF-16 unit), and
`run::resumable` calls it, so the copy and the probe cannot disagree about the
rule. They can still disagree about the INPUT: the carry keys the RECORDED work
dir and the probe the pane's physical cwd (`getcwd`), so a working copy reached
through a link can key differently in the two. The carry then finds no source
transcript at its key and refuses, though the probe may still resume that seat
in its OLD account.

ROUND TRIPS (human ruling 2026-10-14). A move back to an account the
conversation already visited meets that account's OLDER copy: measured on the
lead's own move, the target transcript was an exact byte prefix of the source
(171 MB of 674 MB) and one file-history sidecar held other bytes, and both
refused. Such files are now ARCHIVED, not refused: a transcript that is a STRICT
byte prefix of the source (shorter, `source[..len] == target`; empty included)
and a sidecar regular file holding other bytes are renamed, inside the TARGET
account, into a fresh directory of this move —
`<account>/ae-carry-archive/<conversation>/<YYYYMMDDTHHMMSSZ>-<pid>.<n>/` (the
UTC second, no `-` or `:`, so the leaf as a bare name cannot look like
`host:path`), `0700`, created exclusively (a taken name is never reused; the
next `<n>` is tried), each file under its own account-relative path — so bytes,
inode and mtime are kept and nothing is deleted. Equal files stay untouched; target-only
files are never visited; a forked or longer transcript, a link, a directory
where a file belongs and an unreadable node still refuse as before. The move
prints ONE line naming the count and the directory, and the move record carries
both (`conversation <id>, carried, archived N target files in <dir>`); a move
that archived nothing prints and records exactly what it did before.

THE CHECK DECIDES, THE COPY RE-PROVES. Each archive decision is FINGERPRINTED
at the pre-stop Check — device, inode, length, mtime and a SHA-256 digest
(`install::sha256_hex`), fixed size per file, so the proof does not hold every
conflicting sidecar's bytes across the stop — and the Check also proves, from
mode bits alone, that the deepest existing directory on the archive path and
each archived file's directory are real directories their owner may write in
and search, on the archived file's device. That is a PROXY: an ACL, a read-only
mount, a file flag or a directory another user owns can still refuse the copy,
which is then the loud seed fallback. The copy archives EXACTLY what the Check
fingerprinted, or nothing: before its first write it walks the set again and
abandons on any drift — a frozen file gone, changed or now equal, or a
difference the Check never saw — and it re-proves each file against its
fingerprint, its identity taken again after the read, only once that file's
destination directory is prepared, so no step of ae's stands between that
proof, the destination proven absent by the same no-link walk, and the
rename. The stale transcript goes aside LAST, right before the
conversation is published under its name, so the commit marker still comes
last. A crash between a rename and its publication leaves the name free and the
next attempt converges; a failure after an archive names the count and the
directory in the fallback's reason; an earlier archive directory is never
touched again.

NAMED RESIDUALS of archiving, left open on purpose: a writer of the same OS user
planting a file at an archive destination between the absent check and the
rename would be replaced by it (`RENAME_NOREPLACE` needs libc); a change after
the re-proof, before its rename, is not seen (no `openat` without libc); a
change the re-proof finds leaves the file where it was and a partial or empty
archive, which the reason names; and
a tool running in the target account that holds the stale transcript open
keeps writing the ARCHIVED inode — ae adds no `lsof` door to look.

THE BAR, stated because a guard that oversells itself is the defect it exists
to prevent: both homes belong to the SAME OS user, so this is no silent
clobber, no followed link and no silent skip — not a guarantee against someone
who can already write in the account. A target name ae publishes is claimed by
the one exclusive creation ae already owns, `init::create_exclusive` — a temp under a
nonce that call opened, then a `hard_link` onto the final name — and never by a
rename, which would replace whatever appeared after the check. Every component
from the account root down is classified before it is used; and an `lstat` that
fails for any reason but absence is a failure, never an absence. What is NOT
closed is the window between a classification and the read or write that
follows it: that needs `openat`/`O_NOFOLLOW`, which has no safe-Rust spelling
without a libc dependency this crate forbids.

RESIDUAL: claude keeps a key of 200 characters or fewer as is and, for a longer
one, cuts it at 200 and appends `-` plus a hash of the whole path (read in
2.1.299's bundle, never measured against a real long-path folder).
`project_key` does not implement that: a work dir whose key passes 200
characters is not found, so its seat starts fresh and its carry refuses.
`tests/it/doors.rs` guards that no product file but `src/l3_services/carry.rs` spells the
rule.

The human's rulings, 2026-09-19: typing the move with the other account's
profile IS the consent, so ae prompts for nothing and prints ONE line naming the
crossing; project `memory/` is copied only into an account that has none and is
NEVER merged; a copy that fails falls back LOUDLY to the seed path and the move
still happens; and there is no model-availability pre-check, because the
existing post-launch identity reading is the check. Narrowed 2026-09-23 (#155):
a failure the pre-stop Check (step 7a) can see refuses the move instead, so the
fallback keeps only a failed write and a change the Check could not see.

THE RECORD SPELLS THE CONVERSATION BY WHAT HAPPENED TO IT. Every other arm
names what the move left behind — `prior <id>` — but a CARRIED conversation is
not left behind, it is the same one continuing in the other account, so the
carry arm reads `conversation <id>, carried`. `Carried::field` is the one place
that decides, beside `::word`, because a record that called a live conversation
prior would send a later reader after it believing it dead. A seeded fallback
really did abandon one, so it keeps `prior`, and a move that was never a carry
question writes what a tool change always wrote, byte for byte.

## Keeping the conversation on another model or effort (`reseat::keeps`)

A move inside ONE account of ONE tool that changes only the model or the effort
resumes the SAME conversation on the new flags instead of seeding a fresh one.
`keeps` is pure and asked under the lock from the records: the same recorded
`agent_bin`, the same recorded account (path, mode and implicit base), an id
`launch::id_probeable` accepts, and the recorded profile's command (resolved as
`_run` resolves it, client override included) equal to the new one under
`launch_cmd::keep_skeleton`. That skeleton drops the ONE model flag's value and,
where the row allows, the ONE effort setting whole — absent on either side
compares equal; a duplicate or unreadable one proves nothing.

The rows are `tool::KeepSpec`, MEASURED 2026-10-21 by a codeword recalled across
the change: claude 2.1.306 `--resume` with `--model`/`--effort`, codex 0.163.0
`resume` with `-m` and `-c model_reasoning_effort=`, opencode 1.19.3 `-s` with
`-m` (model only: `--variant` is a `run` flag). Every other row is unmeasured
and seeds as before. BOTH commands must name a model: a model-flagless profile
never keeps, because nothing then says what the resume would run on.

Past the dead proof, `run::resumable_in` — the one probe `_run` resumes with —
asks the store keyed by the seat's RECORDED working copy; a miss seeds and
stdout says `could not keep conversation <id> (…)`. A kept move writes no
predecessor, keeps the id, floor and account rows (`meta::Conversation::Kept`),
puts the start marker back as a carry does, and publishes no seed: its pack is
built before `clear_slot` and held. KEPT IS PROVEN ONLY AFTER THE START, by the
id `_run` left: an unchanged id prints `kept conversation <id> from profile …
(model … -> …, effort … -> …)` and the record reads `conversation <id>, kept`;
a fresh id means the resume fell back, so the pack is published and pasted, the
record reads `prior <id>, seeded (resume fell back)` and the exit stays 0. A
tool never seen claims nothing: a fresh id there is the same fallback, an
unchanged one leaves the conversation out of the record.

Named residuals: `_run` probes the pane's PHYSICAL cwd while the reseat keys the
recorded one, so a working copy reached through a link can disagree — the
post-start proof turns that into a loud seed, never a false `kept`; and
opencode's probe is `RecordedId`, which checks no store, so a vanished opencode
session still reads as kept.

THE STOP RECORD NAMES NO CONVERSATION AT ALL (`Mentions`). Which binary was ended,
in which pane, and which move it belongs to is the whole of that event: a
conversation id is not a fact about stopping a tool. It matters most where the
move is about to carry, because the stop is durable at the moment the pane is
proven back at its shell — BEFORE the verdict exists — so any word it chose
would be a guess, and `prior` would be the wrong one. Deferring the record until
the verdict is not open: a stop that finished must be on the record whatever
happens next.

## Automatic reseat

The watchdog moves a seat PROVEN stuck on its vendor usage limit the same way,
through the same verb: the only difference is who types it. The decisions live
in `src/l4_orchestration/autoreseat.rs`, the legs in `src/l4_orchestration/autoreseat/leg.rs`, the daemon step in
`src/l4_orchestration/watchdog_daemon/cycle_apply.rs::Cycle::auto_reseat`. The config is `[workspace] auto_reseat`
(by default, only the orchestrator main at a usage limit), `auto_reseat_sessions`, `auto_reseat_grace_secs`,
`auto_reseat_at`, and the `[auto_reseat]` map; see
[Configuration](../getting-started/config.md).

The first `limit` after a seat's newest `alert-cleared` or `spawn` opens an
episode. Its timestamp is the key that attempts carry as their `ref`. The key
survives a watchdog restart. A `reseat` alone changes nothing because the move
writes it before its outcome. The `ref` of `auto-reseat-done` names the profile
the seat left, so the next chooser can exclude it while its limit stands.

An automatic orchestrator move can stop at an account question and record
`auto-reseat-failed`. If the watchdog later proves a fork of the carried
conversation, it records `auto-reseat-done` once before the continuation.
It checks the launch and the journal under the seat lock, including after a
restart. The original limit time still determines when the old profile becomes
eligible again.

After `auto-reseat-done`, the first successful read decides. A clean pane
releases the limit and requests a quota refresh, even after a watchdog restart
or a return from death.
Other seats can then use the healthy login. A failed capture leaves the latch
alone. If the new login already shows a limit, the watchdog records it once
without an intervening clear.

That row opens a fresh episode only if its `ref` names a valid tool start of
this seat different from the opener's start. A proven start also qualifies
when the opener had no `ref`. The watchdog names the start for a drawn menu
or a new quote. It compares the vendor notice in both quotes, ignoring hints,
the prompt and the dialog rule. A clipped notice that matches the beginning
of the other quote counts as the same notice. If the resumed transcript repeats the
seat's last limit text without a menu or a fresh refusal, or the watchdog cannot prove the start,
the row has no `ref` and starts no second move. If a proven start then shows
a menu, different vendor text or a fresh refusal, the watchdog records that limit once with
its start, even without a clean read between the two frames. This applies
to the orchestrator and ordinary seats across watchdog restarts.
On the orchestrator, Claude Code can prove a fresh refusal of the current start's
`limit-probe` when the limit row appears directly below the echo of that probe.
Sending the probe alone leaves the episode closed.

**A near reset waits.** A limit episode with no attempt open is left to the watchdog's limit
wake ([Watchdog](watchdog.md)) instead of moving while its carried binding reset is SHORT (every
binding window states a length under a day) and under `LIMIT_WAIT_MAX_SECS` (60 min) away,
judged each cycle at decision time, until `LIMIT_WAKE_FALLBACK_SECS` (300 s) past it
(`autoreseat::reset_wait`); the first-sight forecast then says ae waits and wakes the seat
instead of promising a move. Past the fallback the move applies as before, unless the seat
resumed on that reset — its wake LANDED in the journal, or Claude Code's own resume was armed
for it — which holds the move until a fresh reading names a new binding reset. The wait is
silent: no trigger, no hold record, no unmapped naming. An unknown reset, a long or unstated
window, a reset 60 min or more away, an attempt already open and headroom episodes move or
close exactly as before.

Past the grace the daemon hands at most one due seat per cycle to the trigger,
through the session's own `send` helper with the action `auto-reseat` — the
trigger re-derives the whole decision under the seat's lock, so a forged call
does exactly what the daemon would do now. The trigger journals `auto-reseat`
BEFORE it spawns the detached `_auto-reseat <dir> <slot> <key>` leg, and
releases the seat's lock between the two, so the leg can take it itself; a leg
that could not start closes the attempt `failed` at once, under the lock taken
again and only while the journal still shows that attempt open. The leg takes
the seat's lock without waiting before it reads anything — held by another
writer, it writes nothing. It recomputes the key: a seat gone, or an episode
that is not the key's, REFUSES; an attempt already closed, or none open, is not
its to act on and journals nothing. A limit and a headroom episode opened in the
same second share a key, and the leg takes the one whose attempt is in flight. It
re-chooses from the global config, then moves through `reseat::run_as_watchdog`
with `StopPolicy::Proven` — a running tool is stopped only on a frame proven
idle, or proven on the vendor's usage limit over an empty box, on both
readings — and journals ONE outcome. The first closing of a round wins; a later
one closes nothing new. A round gets at most two attempts: one, and one more
after a transient hold; an attempt still open past 180 s is booked `failed` by
the daemon.

A LIMIT round closed `auto-reseat-refused` or `-failed` is not the end of its
episode. Thirty minutes after that closing (`RETRY_COOLDOWN_SECS`), while the seat
is still latched on the same limit, it is due again under the same key, through
the same grace, frame and hold rules, one seat a cycle: the trigger journals
`auto-reseat` (`ref` the key) as ever, which opens a new round, and a refusal the
trigger writes with no attempt before it (nothing usable) counts as a closing
too. Three closings in all (`MAX_ROUNDS`, so at most six attempts per key) end
the path: the daemon journals `auto-reseat-held` (`ref` the key) with
`other: held: gave up after repeated refused or failed moves` once, tells the lead pair
and the spawner as it tells every ending, and a restarted daemon reads the hold
back and says nothing more. An `auto-reseat-done` is final whenever it lands, and
an `alert-cleared` or a `spawn` still starts a new episode with a fresh count.
Nothing here is remembered outside the journal: the fold is the same after a
restart. A headroom episode is not retried.

The candidates are the `[auto_reseat]` row, then the seat's own family —
`autoreseat::listed_with`, which `leg::listed_for` feeds from the session's identity
config, the seat's recorded profile through its recorded client, and the store
its meta records. ONE comparer decides the family: `launch_cmd::family_skeleton`
reduces a command to every word but its model flag's value, under `Drop` without
the tool's config-home assignment — the follow keeps it, under `Keep`, so a
followed model never crosses an account. A store is `reseat::account_of`'s
canonical path: equal paths are one account, and an unknown one equals nothing.
A tool with no account variable has one shared store, where only a
byte-identical command is the same profile: a respelled flag is not. A seat with
no row and no family is unmapped: a leg that finds it so holds with `held: no
declared or derived candidate for this profile`, and the daemon, which opens no
attempt for it, journals that same hold ONCE per limit episode past the grace
(`AutoAct::Unmapped`, deduped by the journal, so a restart repeats nothing) and
tells the lead pair and the spawner to add an `[auto_reseat]` row or move it by
hand. A hold is not terminal: a row added later moves the seat next cycle. The daemon asks for a family only for a seat eligible but for its row,
and only while it could act — on its limit, at or near its threshold, or inside
an episode — reading the identity config once for each such seat per cycle.

COVER is the question asked BEFORE a limit: does this profile have a candidate
that leaves its own account? `autoreseat::cover` answers it over the very list
`listed` builds, so no second notion of family or account exists. A candidate is
off the account when its tool differs, or when the same tool's proven store
differs (`Shape::off_account`); a sibling or twin on the same store is a
candidate but no exit, which is how a profile whose only candidates share one
quota bucket — the Muse case, every model one shared allowance — reads as
uncovered. A tool ae cannot name, or a store it cannot prove, is never proof:
the verdict is `Unproven`, and says whether the profile's OWN account or a
CANDIDATE's is the one in doubt. `leg::covers` judges every `[profiles]` key
(a key whose command does not lex is `Unproven`, scope `?`), and only while the
switch is explicitly `on` or `all`. Otherwise there is no verdict and no nudge. The
verdict is read in three places and nowhere is it a gate: `ae doctor`'s
`reseat-cover` row, one WARN row per account scope; and ONE stderr line from
`ae spawn` and `ae reseat --using` (`leg::cover_warning`) naming the target
profile, then proceeding with the same exit code. A `profile@client` choice is
judged on the account its resolved command selects
(`leg::cover_warning_through`), over the profile's own bare candidates; an
approved pair is never itself an exit. The watchdog's own move
prints none. The suggestion on a WARN row is built from the declared rows first,
then `[profiles]` order, off-account only, at most two with the second preferring
another tool; it never invents a profile. Named residuals: the account is the
config home ae can prove, not the vendor's live quota buckets, so a sibling
whose window is model-scoped still reads as no exit; doctor judges the
invocation's global config and cwd overlay, `spawn` and `reseat` the session's
recorded config, and a session with no recorded `config=` row gets no nudge; a
suggestion may name a profile the operator keeps for rare use. The verdict also
reads a profile and not a seat (#309): `cover` skips every DERIVED sibling,
because no seat that is not a lead takes one and a lead takes one only under its
opt-in floor; a declared sibling stays an exit when it leaves the account. For
derived siblings the row can therefore under-promise for a lead with a floor. It
never judges the floor per seat, so a declared off-account candidate whose model
a lead floor refuses still reads as an exit. A seat-aware warning is not built.

Under a written `on` or `all` (#309), `leg::listed_for` turns each
derived sibling into a refusal unless a lead floor can admit it. Without a floor,
seats outside a stored lead pair get `Provenance::BarredSibling(Step)` and
`passed_over` returns `Skip::BarredSibling` (`a seat never changes model
unasked`) ahead of every quota rule. A single lead keeps that wording without a floor.
With a floor, `leg::listed_with_holds` marks a single lead's siblings like the pair's.
`autoreseat::lead_seat` identifies only the two slots of a lead pair
(`main` and `worker.0` of a recorded `lead-pair`). The floor and threshold use
`lead_policy`, which adds `main` unless ae proves the orchestrator role. No model ranking
exists without a floor, so a sibling could land a lead on a weaker model,
and a `Kept` sibling outranks a twin on another account. The bar sits at the one
seat-aware reader of the list, `leg::listed_for`: for the stored pair it turns each
derived sibling into `Provenance::LeadSibling(Step)` (spelled `derived sibling`
as before) and leaves the list's membership and order alone. The chooser's
`passed_over` then returns `Skip::LeadSibling` for it ahead of every quota rule,
so no step, tier, headroom bar, urgent start or collapsed-pair fallback can pick
it, and `Choice::skipped` names it (`<profile>, derived sibling (a lead seat never
changes model unasked)`). Because it stays listed, `derivable` and `reachable`
still read true, the leg and the trigger reach the chooser rather than the
`Unmapped` hold, and a lead with nothing else to take ends with the ordinary
`no-candidate` refusal, now naming the siblings; the first-sight forecast says
`ae cannot move <agent>: no usable candidate: ...` the same way. A declared
candidate and a derived twin are unchanged for every seat, the return to the
origin judges one declared candidate and is untouched, every other seat and a
manual `ae reseat --using` are unchanged, and pure `listed` stays seat-free. THE LEAD FLOOR (#309 part B) replaces the blanket bar when
`[workspace] auto_reseat_lead_floor` is written, and settles the residual that a
lead on a weak model could not move to a stronger sibling. Without a floor, ae
keeps the two refusal messages above.

`[model_tiers]` (`alias = <model pin>, <tier>`, global only) gives each MODEL a
tier `0`-`255`; no profile ranking exists and no tier is ever derived or
guessed. `Settings::tier_of(pin, PinMatch)` reads the rows by the tool's own pin
rule (`model_drift::satisfies`, so the claude family/version rule and the other
tools' byte equality both apply): of the rows that match, those naming a version
(`pin_names_a_version`) decide when any exist, else all matches; equal tiers are
`Found`, different ones `Ambiguous` (alias and tier of every row, never settled
by order or by a family row) and none `Missing`. A row is `alias = pin, tier`
with the alias a config key (a model id holds dots and slashes) and the pin the
text before the LAST comma; a repeated alias keeps its later row, an unreadable
row is ignored with a note, and rows for one pin with different tiers both stay
with a note. `parse_floor` accepts digits only, `0`-`255`: absent is
`FloorSetting::None`, written and unusable (empty, twice, `+3`, out of range) is
`FloorSetting::Unusable` — fail closed, a lead then takes no model change, and
the note is journaled once per watchdog start (`auto_note`).

`Settings::policy_view` marks `lead_seat` on the view of a lead seat only when a
floor is written (a view of a view is itself), so the choosers need no new
argument. ONE chooser entry, `autoreseat::choose_seat(settings, route, ...)`,
stamps each candidate's `floor` verdict from `Settings::floor_refuses(&Model)`
and then runs the unchanged chooser, whose `choose_guarded` reads that verdict
before every quota rule: `Skip::Floor(Floor::{Below, NoTier, NoModel, Ambiguous,
Unusable})`, named on the record as `<profile><provenance word> <detail>`
(`derived sibling, model m (tier 2 is below the lead floor 3)`, `declared in
[auto_reseat] <profile>, model m (no tier for its model...)`). With a floor set
the part-A bar is lifted from a derived sibling (`stamp_floor` unbars
`LeadSibling`), so a sibling at or over the floor is a candidate again.
`Route::Move` is a move off the seat's profile, `Route::Return` the human's own
return to the proven chain origin. Exempt from the floor: a derived `Twin` whose
model pin and tool are READ (`stamp_floor`: an unpinned twin is judged and refused
as `NoModel`, ruling 6), `Provenance::DeclaredTwin` (a declared candidate on the seat's own model: both
pins readable, byte-equal, the same tool; set only in `leg::listed`) and, on a
return route, the candidate equal to `Chain::origin` as `leg::home` proved it.
`None == None` never exempts: an unreadable model has no tier. Every automatic
route goes through `choose_seat` — the leg (limit and headroom), the trigger,
`plan_paired`, `plan_return` and the daemon's deadline forecast; the manual
`ae reseat --using` never does, and no effort is judged.

A floor raised between the choice and the stop is caught under the lifecycle
lock: `reseat::prepare`, automatic only, after `pair_changed` and `return_changed`,
calls `leg::floor_changed`, which re-reads the global config through
`doors::config_file` and `autoreseat::settings`, re-judges the destination with
the seat's view and holds as `auto-reseat-held` `floor-changed` (transient) with
`the lead floor changed before the stop: <to>... — nothing was stopped`. The
same-model destination and a return to the re-proven chain origin stay exempt.
`ae doctor` prints a `reseat-floor` row: the floor and its tier-row count, or one
WARN per unusable value or ignored/conflicting row (`Settings::floor_notes`).

With a written switch the chooser takes the first usable candidate of the best tier, in listed order —
and every declared candidate outranks every derived one: a declared candidate on
a worse tier still wins over a fresh twin, and an operator who wants the family
first changes the row. Among derived candidates a critical one ranks last; the
rest rank by `autoreseat::Step` — `Kept` (same store, commands equal under
`launch_cmd::keep_commands`, the comparison `reseat` decides a kept move by),
then `Account` (another proven store), then `Seeded` — and only then by tier.
The step is a prediction: the move still proves the conversation kept or seeds
loudly. A plan-routed candidate (`tool::PlanRoute::routes`) is never derived. A candidate is judged by its EFFECTIVE percentage, never the
raw window: a reached spend cap judges 100 and reads exhausted, and only a FRESH
window places a tier — below critical first, then unknown, then critical. A
window scoped to another model family binds no one else, while a pinless
candidate stays bound. Another seat of the session still on its limit passes
over the candidate's account — the moving seat's own latch is left out, because
its limit may bind only its model family.

For five hours from the opening `limit` row, the chooser excludes the profile
this seat left at that limit. The feed can show room while the vendor still
refuses the model. The same wait applies to aliases only when the chooser
can prove the same login and model. Other seats, moves ordered by a person
and automatic returns home keep their own rules. After five hours the profile
still needs a window read after the move that proves relief. A usable reading
below critical or a reset that has passed can prove it. A reading that still
shows critical usage keeps the profile out. A capped account with no usable
window reads Unknown.

Every writer of the path's records — the daemon, the trigger and the leg —
takes the seat's lock WITHOUT waiting, and takes it BEFORE the journal is
re-read and appended to, never after. A daemon or trigger write that finds it
held skips, and the next cycle asks again. A leg that finds it held writes
nothing and is not retried: its attempt stays open until the daemon books it
`failed` past 180 s.

Each ending is said once on the human's chat and told to the lead pair minus
the moved seat, plus the seat's spawner when that names another roster seat not
told already — each through the session's own `send` helper, as the watchdog,
which ends no declaration. Refusals and failures the trigger closes itself are
chat-only; the two endings a forged argv can reach journal their record and say
nothing further.

A carried or kept move owes the seat one continuation. It names what moved
and asks the agent to re-declare, check requests, memo and brief, and resume
authorized work while keeping genuine waits and parked scope. A seeded
move gets no continuation. For ordinary seats the leg makes one attempt
after the `-done` record. It asks the owner to inspect the pane when it
cannot prove the submit.

An automatic move of the orchestrator's main seat publishes the continuation
with the successor's launch token. The move notice says that the watchdog
will deliver it. The first eligible watchdog cycle claims the turn and
includes any due overview after the continuation in one checked `send`.
The helper records `auto-reseat-notice` with the launch token as the reference.
A verified receipt closes the claim. A proven refusal before paste reopens
it. If the helper refuses twice, chat tells the owner once what held the
launch's turn. An ambiguous submit leaves the launch claimed. A paste the
composer did not show whole and alone is recorded as `[unconfirmed] [unproved]`:
the owner is told at once, and no later cycle submits it. When the proof held and
the paste was recorded as unconfirmed, the next cycle asks the send helper to recover it
(`auto-reseat-recover`, `send/recover.rs`): under the target's send lock, with
the launch, the claim and the stored body re-read, a composer that shows exactly
that body, and nothing else, gets ONE Enter and no paste. The row
`auto-reseat-recover` is synced before that Enter, so no later cycle or daemon
presses again. It is decided and appended under one hold of the journal, which
must be readable and end at a record boundary; otherwise ae presses nothing and
asks again next cycle. A running turn, a person at the pane, a dictation or a held send
lock waits for another cycle. Anything else, or an Enter that did not clear the
box, tells the owner once in chat, with the pane and how to clear it. The watchdog
reconciles the claim against the journal until it finds a verified receipt or the
launch changes. A replacement launch cannot receive the earlier launch's continuation.

The orchestrator's sweep holds while a human-only prompt is visible. The
existing trust proof still admits an eligible trust answer. A dialog that
persists is reported to the owner in chat, which Telegram forwards where
configured. The first clear read releases the hold.

The records are `auto-reseat` (the attempt, quoting from and to),
`auto-reseat-held` (a hold before an attempt, or a transient refusal of one),
`auto-reseat-done` (the seat moved, `ref` the profile left),
`auto-reseat-refused` and `auto-reseat-failed` (no attempt this round; a limit
episode tries again after its cooldown until its third), `auto-reseat-notice` (one per delivery), and
`auto-reseat-recover` (the one Enter for a continuation left in the composer). A move interrupted
between the stop and the tool starting is finished the same way a manual one
is: `relaunch <agent>` — the failed notice says so by name. A record's summary
is one clean line of at most `SUMMARY_CHARS` (160, `leg::bounded`), with two
rules kept whole up to `REASON_MAX` (600): a summary naming an `ae reseat …
--stop-unknown` command, dropped whole past it, and a refused return's one
record (below), cut and marked `…` past it (`leg::refused_return`).

Every hold, refusal and failure summary, and the notice that quotes it, LEADS
with a cause class — `<class>: <message>` — so a clip of a long message (a path,
a profile name) never takes the cause. The notice puts the class AHEAD of the
agent and session names (`auto reseat: <class>: <agent> not moved — …`), and
its cut reserves that head and the whole safe next step (a `--stop-unknown`
command included) before it spends any room on the body. A profile name has no
length bound, so a step that quotes one can fail to fit beside the head: it is
then replaced WHOLE by a fixed step naming only the session and the agent
(`move it by hand (ae reseat <session> <agent> --using <profile>)`), never
clipped to half a command or half a resend condition. A refusal's step is
said ONCE, after `Next:`: the details drop it and keep what stood around it.
A cut of the details lands on a word boundary and ends `…`. A move whose
stop ended background tasks leads with that fact (`auto reseat: ended
<agent>'s background task "<title>"; <agent> moved …`), ahead of every
unbounded name, so no cut takes it; the done record is unchanged. The class is named
where the refusal is decided, never read back out of the printed text: `carry-source-missing` (the
conversation's transcript is not in the account it moves from),
`carry-target-differs` (the account it moves to holds a different transcript, a
node of the wrong kind, or a place ae could not archive into),
`carry-unreadable` (any other carry refusal), `busy` (a running turn, a draft, a
prompt, human input), `unknown-frame` (ae cannot prove the frame idle),
`background-task` (a Muse frame shows only the stop and its background tasks,
and no long limit proves they may end, or a Claude or Codex frame marks running
background work and no limit proves the stop), `lock`
(another writer holds the lifecycle or send lock), `no-candidate`, `ineligible`
(the operator's rules say this seat does not move), `observed-choice` (the
seat's persisted observed model or effort choice stands), `pair-provider` (no
usable candidate keeps the seat's review pair on two proven providers),
`pair-changed` (under the lifecycle lock the chosen destination no longer does),
`floor-changed` (under the lifecycle lock the lead floor no longer lets the chosen
destination pass), `orchestrator-changed` (under the lifecycle lock the switch,
model policy or login permission no longer allows the destination),
`orchestrator-stays` (the leg, judging again, finds no
move for the orchestrator), `login-suspected` (a suspected login expiry stands
on the seat) and `other` (the rest, and the give-up hold of a spent limit episode). `busy`,
`lock`, `observed-choice`, `pair-changed`, `floor-changed`, `orchestrator-changed`, `orchestrator-stays` and `login-suspected` are transient classes: their record
is a hold, every other class a refusal. `ae reseat` itself prints its messages unchanged.

### Auto reseat and the orchestrator

When a readable global config omits `auto_reseat`, only the proven orchestrator
main can move, and only on a usage limit. Neither an exhausted start nor a
headroom or return episode starts a move. A missing file keeps all moves off.
Under this default, `auto_reseat_orchestrator = on` permits derived siblings.
`launch_cmd::sibling_skeleton` ignores the model value, the login and one
valid effort setting, even if only one command has it. Every other word must
match. Healthy candidates precede critical ones. Within each group, declared
profiles precede twins, then siblings. Step, tier and config order break ties.

Only in this default, `leg::listed_for` requires a derived twin or sibling
to share the recorded login or have permission to change logins. A profile
named in the source profile's `[auto_reseat]` row already has that permission.
An unknown login counts as different. A change requires a unique global
`[clients]` name for each store and one valid global `[workspace]` row
listing both names in `account_copy`. The client definitions and permission
come from the same config read.

The watchdog checks whether a candidate would otherwise pass travel, model
and quota checks. Only when login permission alone prevents a move does the
episode's one owner notice explain how to grant it. Under the lifecycle lock,
`leg::orchestrator_login_changed` checks the locked source and the actual
destination again before the stop. The carry uses `moving.account` and the
start uses the same resolved command, even if the profile changes meanwhile.

With `auto_reseat = all` the orchestrator moves on the same thresholds,
grace, idle proof and candidate list as every main seat.
The usual `vertical` orchestrator uses `auto_reseat_at` and no lead floor.
A stored `lead-pair` keeps the lead threshold and floor even for the orchestrator. Any other
seat of an orchestrator session never moves (`Ineligible::Orchestrator`). Three guards are its own, each
read in the leg and again by the move under the lifecycle lock:

1. **Its conversation travels.** `leg::orchestrator_list` keeps only the candidates
   `reseat::travels` accepts: a keep (same tool and account, `keeps`) with the
   conversation PROVEN in its store, or a carry (`carry_plan`: same tool binary,
   both config homes known) with the conversation PROVEN in the store it leaves and
   the carry's read-only Check passing, so a destination holding a forked copy is
   passed over before the choice. A probe that cannot check is no proof. With none, the leg holds
   `no-candidate: held: no candidate keeps the orchestrator's conversation`. Under
   the lock the move proves the same travel again with the carry Check, before the
   stop. Past the stop, before any launch file or meta row moves, the destination
   store must hold the conversation; a failed copy or a missing transcript sends the
   seat back on its OLD profile, resuming the same conversation (`hold_back`), and
   the move refuses. No path seeds an orchestrator.
2. **The chat is free and the journal is readable.** The daemon and the leg
   probe the chat admission lock without waiting (`leg::move_admission`).
   A send in progress holds the move. The hold names the age of the move
   episode, measured from its opening record. Before the stop, the move takes
   the lock again and holds it until the new tool has started. A relay holds
   the same lock from before its claim through its result.
   The daemon, the leg and the move under both the admission and pane send
   locks require a whole journal (`leg::orchestrator_ledger`). An unreadable
   file, a nonregular node, a torn last record or a malformed event holds
   the move. The episode's one owner notice names the problem and gives
   the manual command when a destination resolves.

   Open requests in either direction and a relay claim without a result
   impose no wait on an automatic move. ae leaves them open and repeats
   nothing. The continuation tells the seat to read the ledger first and
   check for earlier effects at the destination before acting. It lists
   each nonempty group in journal order (`leg::push_open_exchanges`).

   - Owner chat requests keep their reply id across the move.
   - The new launch breaks [agent request bindings](https://github.com/clemens33/ae/blob/main/docs/reference/contract.md#key-invariants).
     For incoming requests, the seat sends a plain message and the asker withdraws the request.
   - For requests the seat opened, it checks the target before asking again
     and asks only if it still needs the answer.
   - For a relay without a result, the seat checks the target. A crash after
     the claim can leave the outcome unknown even after the relay took effect.
3. **The start resumes or does not happen.** Under the lifecycle lock and before
   the stop, the move mints the successor's launch id and stages
   `must_resume.<slot>` atomically with two lines, `<conversation> <current launch>`
   and `<conversation> <successor launch>` (`reseat::stage_guard`); the meta move
   later publishes exactly that successor launch. No crash window therefore leaves
   either the old rows or the new ones unguarded. While a line names the seat's
   recorded conversation and launch, `_run` starts only on a resume its store
   proves (`Probe::Found`) with the recorded tool: a missing start marker, a
   conversation not in its store, a store it cannot probe or read, and a profile
   edited to another tool all refuse before anything is exec'd, so the pane stays
   at its shell. Nothing removes the record: a launch id is minted once, so a line
   naming no current launch binds nothing. A copy that `forkid` records adds a line
   of its own; when the record is full, it gives up older lines of the same launch,
   never the one of the replaced id and never one of another launch.

**The model guard.** `[workspace] auto_reseat_orchestrator = off | same-model | on`
(global only) says what an automatic move may do to the
orchestrator's main seat, the seat of the meta session whose role row marks it
the orchestrator. The policy defaults to `on` when `auto_reseat` is absent
and to `same-model` with `auto_reseat = all`.

- `same-model` is a stamp in `autoreseat::choose_seat`, so the leg (limit and
  headroom), the trigger, the return and the forecast all obey it. A candidate
  passes only when its profile pins the byte-equal model id of the seat's
  origin, on the same tool, and the id names a version. The origin
  (`autoreseat::orchestrator_origin`, `leg::orchestrator_stance`) is the seat's
  launch record (`launched.<slot>`, bound to the CURRENT launch id: a seat that
  records none has no origin) checked against the live pane: a tool whose footer
  draws exact ids (`PinMatch::Exact`) shows its own id, a claude label that
  contradicts the record, a pin that names no version, a profile pin read from
  the config file (it may have been edited since the launch) and a seat nothing
  proves are unproven, and an unproven origin refuses every candidate. The family rule (`model_drift::satisfies`) only tells a label from a
  contradiction, never qualifies a model. A refusal names the candidate's model
  and, for a declared row, the `[auto_reseat]` row. The return home follows the
  same rule.
- `off` stamps every candidate refused; `on` stamps nothing and still gets the
  one owner notice when its due move yields none.
- One owner notice per episode, whatever refused the move
  (`Cycle::orchestrator_stays`, `AutoAct::Stays`, `leg::tell_stays`). The daemon is
  the only teller of a transient hold of the orchestrator: the leg and the trigger
  say nothing when they find a busy chat, an observed choice or no move through
  a race with it, and neither does the late gate's `orchestrator-changed` hold. A
  no-move or a send in flight closes the attempt as a hold
  (`orchestrator-stays`), which gives an OPEN attempt back however often it comes
  (the trigger's hold before admission opens none and refunds none) and makes the
  key wait `POLICY_HOLD_WAIT_SECS` before its next ADMISSION, so a policy that
  clears is followed by the move and no number of holds strands the episode. The
  wait is no part of the due time: the daemon's next verdict tells the owner once
  with the full body, whatever the key's cooldown says. Every refusal or hold of
  the orchestrator's move that stops nothing and may pass is such a hold too, its
  diagnostic kept: the leg's early holds (a send in flight, no candidate, a
  standing choice), the gate's refusals under the lock (a send that began after
  the early check, a candidate that no longer keeps the conversation) and the
  move's own refusals before the stop (everything `prepare` refuses, a carry
  Check included). Real failures after the stop keep their per-attempt record.
  The leg normalizes every `refused` of the orchestrator's move ONCE, at the
  result boundary after `reseat::run_as_watchdog` (`orchestrator-changed` keeps
  its word, a real failure stays `failed`); the legacy return pair veto (#296)
  keeps its one `refused` record, a named exception. A hold only the leg can
  find, and keeps finding, is news by its durable count: from the third
  (`POLICY_HOLDS_TOLD`) the daemon tells it ("the move was held N times:
  <diagnostic>", ending with the scope and the manual move) on the key it selects,
  once, whatever the cooldown says. The retry admission waits on the cooldown
  alone (`admission`), so telling never blocks recovery. A seat that
  records no launch or conversation is such a no-move for the verdict too: the
  stage guard refuses it whatever the policy says, and the detached leg keeps its
  own diagnostic. A standing observed choice is a reason too: the act that tells
  it journals the `observed-choice` hold once per key. When the policy keeps the orchestrator's
  running model unproven, that notice names the proof (`no launch record or live
  pane proves its model`) and, when the profile pinned one, the pin it held when the
  observer first saw the pane leave it, as a pin and never as proof: the observer retires the launch
  record in that same cycle, so the observed pair's pin is the only durable word
  of what the seat was set to run. When a
  move is due (a usage limit past its grace, or the account at the threshold)
  and the policy produces none (`off`, nothing configured, an unproven model,
  only other models, a same-model candidate with no room, a send in flight,
  no candidate keeping the conversation), the daemon decides BEFORE it triggers
  and opens no attempt, so no retry is spent and a candidate that becomes usable
  moves the seat the next cycle. The notice is one targetless watchdog `chat`
  line carrying the episode key as its reference: that line is both the receipt
  and the delivery, a restart finds it in the journal and repeats nothing, and
  the lead pair and the spawner are told after it. It names the scope window,
  its reset time and the reason, then `ae reseat <session> <seat name> --using <profile>`
  when a manual profile exists, else that no candidate is configured.
- An unusable value means `same-model`, with one note per watchdog start.

#### A requested move (`reseat::request`)

The orchestrator seat may ask for its OWN move: from the proved dispatcher seat,
`ae reseat <its session> <its agent> --using <profile[@client]>` is a request, not
a move (`src/lib.rs::run_seat_reseat`, one class read of the calling pane; an
unproven pane of an orchestrator session is refused, every other caller goes on
to the ordinary command and its rule 7). The command runs the checks a reseat runs
before its lock — argv, roster, the session and agent must be its own and at
`main`, the destination resolves and differs (`reseat::destination`, the pair
gate included), the cover warning — and two more: the destination runs the
seat's RECORDED binary and that adapter carries conversations as portable files
(`reseat::portable_same_adapter`, its own rule: a keep on a nonportable tool's
own store passes `travels` and is refused here), and the conversation must
travel (`reseat::travels`). A cross-tool or nonportable choice refuses with
nothing written. Any model the
tool runs is allowed: the automatic-only checks (the observed-choice guard, the
floor and the model guard above) do not apply to a requested move, and the
seam is `reseat::Route` — `Automatic` gates those, `Requested` and `Automatic`
both take the orchestrator guards above. A requested move also waits for
incoming requests, requests the seat opened unless their target session
is proven gone, and relay claims without a result. The trigger checks
`leg::orchestrator_in_flight`. The move checks `leg::orchestrator_exchange`
under both locks. A manual move still skips these guards.

Under `.lifecycle.<session>.lock` it re-reads the binding and writes ONE file,
`<session dir>/reseat-request` (temp, fsync, rename, 0600), and journals
`self-reseat-queued`; it prints `reseat queued: <profile> after this turn` and
touches no pane. A second request replaces the first; `--cancel` (from the seat,
or from a shell outside ae) withdraws it under the same lock
(`self-reseat-withdrawn`). Neither touches a request the watchdog has claimed.

The file is hostile persisted state: at most 1024 bytes, strict UTF-8, eight LF
lines in order — `ae-self-reseat v1`, `session <uuid>`, `slot main`,
`agent <name>`, `launch <uuid>` (the `launch_id.main` that asked),
`to <profile[@client]>`, `id <uuid>`, `at <timestamp>` — one spelling per request
(`request::parse`, fuzzed as `self_reseat_request`). Every record of a request
carries its `id` as the reference.

The watchdog, in a `meta_agent` session only:

1. **Sweeps** every cycle, after the automatic step, under the seat's lock and the
   lifecycle lock, neither waited for, and only over a journal read whole
   (`leg::orchestrator_ledger`): a journal ae cannot read whole is no proof that
   an attempt is absent, so nothing is decided then. A pending file that does not
   parse is refused (`self-reseat-refused`, `damaged request: …`, referenced by
   the digest of its bytes); one whose binding no longer names the seat (another
   session uuid, another agent at `main`, another launch, or a session that no
   longer records the orchestrator role) is refused as `stale request: …`. A
   pending request reaches its deadline 1800 s after the file's `at` timestamp.
   At or past that second the sweep refuses it, naming the bound and the hold
   the watchdog observed, or the absence of a confirmed safe claim. A
   claimed file (`reseat-request.claimed`) never goes back to pending: an outcome
   already journaled removes it; an attempt open longer than 180 s with no leg
   holding the seat's lock is booked `self-reseat-failed`, never replayed; a
   claim with no attempt record (interrupted before it) is refused; a damaged
   claimed file is refused, or failed under an overdue attempt. Every record is
   journaled BEFORE its file is removed (the store's append syncs before it
   answers); a record the journal does not take leaves the file for the next
   cycle, and a refusal already journaled since the seat's last queue is not
   journaled again, so a file that could not be removed is only removed then.
2. **Claims** at a positively idle frame of the seat (no draft, no prompt, not
   dead, not while the wake settles, no continuation owed, no automatic move in
   flight): through the session's `send` helper under `self-reseat-attempt`, whose
   private leg (`request::trigger`) takes the seat's lock and the lifecycle lock
   without waiting, reads the request, the meta and the whole journal again,
   refuses a request already attempted, and holds while an automatic move of the
   seat is journaled in flight, while `leg::orchestrator_in_flight` holds, while
   one more capture is not idle (or shows a draft or a prompt only the human
   answers), or while an attached client typed within the auto reseat input
   grace. Then it renames the file to `reseat-request.claimed` and journals the
   attempt; the leg starts only once the journal took it. Every hold before the
   claim leaves the request pending for a later cycle within the 1800 s bound.
   The trigger checks the deadline again under both locks before the rename;
   an expired request cannot claim even if its hold clears. Past both locks it starts
   the detached leg `_self-reseat <dir> main <id>` (`capture::self_reseat_argv`).
   The automatic trigger yields under the same seat lock while a request is
   claimed (`request::claimed_for`, one line in `autoreseat::leg::trigger`), so
   neither trigger books while the other's leg has not taken the lock yet.
3. **Moves** in the leg (`request::run_leg`), which holds the seat's lock for its
   whole run, acts only under the open attempt its id names, and calls
   `reseat::run_requested`: the same `move_seat` the automatic move takes, with
   the conversation carried, the lifecycle and send locks and every late check.
   Inside the lifecycle lock, before carry or stop, `prepare` re-binds the session
   uuid, the agent at `main`, the launch the request names and the orchestrator
   role (`reseat::Binding`), and asks the adapter rule again against the binary
   the seat records now; a change refuses with nothing stopped. The leg journals ONE
   ending under the request id — `self-reseat-done`, `self-reseat-refused`
   (nothing was stopped: busy, a lock, a transcript that vanished, a stale
   binding) or `self-reseat-failed` (something was stopped or written; the summary
   names what ae now records) — says it on the owner's chat, and removes the
   claimed file only once the journal took the ending; a lost ending leaves the
   attempt open for the overdue rule. Every ending past the claim is terminal:
   the watchdog never runs that request again.
4. **Tells the seat.** A refused or failed request is owed to the seat as its next
   idle turn (`self-reseat-notice`, the ending's reference): what happened, that it
   will not run again, and the command to queue a new one. Until an idle turn
   is proved, the seat's `ae brief <session> --seat <agent>` seed pack carries
   the outcome and reason. `ae list` shows the pending destination and deadline,
   a claimed request, or a refusal or failure whose notice is still owed on
   the main seat's row; the ordinary brief also shows the reason. The status
   clears on the notice receipt, a completed move or a withdrawal; the journal
   retains the history. If the watchdog is absent, a lock
   is held, or the journal cannot be read whole, an expired file remains for
   settlement and reads as expired in the table. A requested move's
   continuation turn says it was the seat's own request: the move's publication
   writes `reseat_origin.main=requested:<launch>` beside the continuation row,
   in the same meta rewrite, and the continuation owed to that launch reads it
   (`meta::requested_continuation`); every later move of `main` rewrites or
   clears it.

The claim is the watchdog's own helper send with the private action
`self-reseat-attempt`; the shell answers it before the services layer
(`src/lib.rs::run_send`), so `send` names no orchestration module. The detached
leg carries the instance selection the way the automatic leg does
(`session_launch::capture::self_reseat_argv`, `transport::spawn_detached`, one
row in the self-invocation census of `tests/it/aeinstance_p1_spec.rs`): it is
the spawning process's RESOLVED executable (`shape::resolved_exe`, the exact
versioned core, never a link), its environment is inherited unchanged, so
`AE_HOME`, `CONFIG_FILE` and the tmux server selection reach it as they reached
the watchdog's helper, and the leg resolves its state root from that same
selection and refuses a `<dir>` that is not `<that root>/sessions/<name>`
(`request::leg_argv`, canonical): a leg under another selection refuses rather
than act on another instance's session.

Stop, end and rename of the orchestrator's own session stay refused. The seat
learns the form from charter version 4 (`config::SEAT_CHARTER_4_MARKER`, the
"queues a move of this seat" sentence): a running orchestrator whose launch
recorded charter 3 gets ONE charter update turn from its watchdog after the
upgrade, and a launch stamped 4 gets none.

The session's identity stays: `meta_agent`, `session_id`, the seat overlay,
`main_pane`, the charter, the desk board, memos and the journal are not touched;
the move mints a new `launch_id.main`, which the dispatcher proof requires to be
present, and the new start stamps its charter and relay context as any start does.
A headroom episode the guards hold is tried at most twice and is not retried; the
seat then moves on its limit episode, whose rounds are.

#### The orchestrator's move of another session's seat (`reseat::run_as_orchestrator`)

The pain: a lead of another session hits its vendor limit, its own session can run
nothing, and auto reseat has no row for its profile. Before this, every reseat the
orchestrator seat ran for another seat refused (`request::only_itself` for the
proved seat, `caller_of` for any other stamped pane), so the seat sat at its limit
line until a human came.

From the proved dispatcher seat, `ae reseat <session> <agent> --using
<profile[@client]>` naming a session that is NOT its own (its name or a rename
alias, `names_own_session`) and carrying no `--cancel` goes to
`reseat::run_as_orchestrator` (`src/lib.rs::run_seat_reseat`, the same one class
read). Its own session and every withdrawal stay the queued request above. The
move is a human's reseat in every gate — the same `move_seat`, admission,
lifecycle lock, send-lock, pair gate, vendor block, carry check and dead proof —
with four differences, and none of them relaxes a gate:

- `--stop-unknown` refuses before the target's lifecycle lock and before any stop, and
  changes nothing.
- The stop runs `StopPolicy::Limit`: only the vendor's limit line over an empty box,
  proven on BOTH readings (`limit_proven`, `may_stop`), lets it stop the tool. Two
  idle readings are not a proof for this caller, a seat whose tool is not running
  shows no limit and refuses (`no running tool`), and a Busy frame refuses on its
  first reading as always. The refusal reads `Error: limit not proven (<why>)`,
  `<why>` from the same `frame_gap` reasons with an idle reading judged as unknown.
- Under the target's lifecycle lock, after the keep and carry checks
  (`dispatched_gate`, `Route::Dispatched`), the EXACT destination the move runs must
  use the seat's recorded binary on a portable adapter, and `travels` must agree with
  the evidence the move consumes: a keep the keep rule takes, or a carry whose Check
  ran. A move that would seed a fresh conversation refuses. Its successor launch is
  minted here; its strict resume record is staged at the stop's last word, past the
  frame proof and before the kill, so a refused stop binds nothing.
- Past the stop the move is strict (`Prepared::strict`), as an orchestrator's own
  guarded move is: a copy that fails, or a kept conversation no longer in its store,
  never falls back to a seed pack. The seat goes back on its old profile, resuming
  its untouched source (`hold_back`), and the move refuses.

No automatic policy (observed choice, pair policy, lead floor, background-task stop)
binds it, and none of its relaxations reach it.

Every refusal ends with `The owner runs, in the owner's own terminal: ae reseat
<session> <agent> --using <profile[@client]>`. A refusal before the stop leaves the tool
running and the records untouched; a refusal after it (the dead proof, or `hold_back`)
says what it left, as a human's reseat does. A move is recorded
in the TARGET session's journal exactly as a human's: `reseat` rows with actor
`ae/orchestrator` (`tracked::ORCHESTRATOR_DISPLAY`) and `caller_pane` the seat's
pane; the seat's own journal gets no `reseat` row. The moved seat's lead pair and
spawner (`autoreseat::recipients`) are then told through the target session's own
`send` helper, bound to the incarnation the meta records, sent from the seat's
process, so the message is the seat's own and no automatic row is written. The
owner's standing rule authorizes the move; no `--owner-input` and no
`--cross-session` apply to it.

### A lead moves the orchestrator at its limit

`Route::Peer` uses the caller proof of `ae orchestrator --restart`. Only a lead
or colead of another session may move the unique live orchestrator main.
`PeerMove` checks the role, session UUID, tmux server and start, main pane and
tool launch again under the lifecycle lock. Two leads therefore cannot spend
the same limit twice, even if the successor uses the same pane.

The caller supplies only `--using <profile[@client]>`. The ordinary destination
checks apply. The automatic profile policy does not select or restrict the
destination. Under the pane's send lock, both readings must pass
`harness_state::standing_limit` and the stop checks. A draft, a dialog or a
running turn refuses the move. The orchestrator keeps its chat admission lock,
journal check and guarded continuation. Only after the last reading does ae
stage the strict resume record. The orchestrator's `reseat` row and one chat
notice name the lead, the usage limit and the result.

### The pair guard (#305)

A seat with a review-pair partner is never moved onto the partner's provider by
auto reseat. The partner comes from the roster alone (`autoreseat::partner`): in
a `layout = lead-pair` session `main` and `worker.0` are each other's, before any
name; otherwise two SPAWNED seats named `<name>` and `<name>-nav`. Those name
links are walked over every spawned seat, and a seat whose linked group holds
more than two seats (a chain `x`, `x-nav`, `x-nav-nav`, or a linked name written
twice) is AMBIGUOUS: paired with a partner nothing proves, never unpaired. A seat
no name links is solo, whatever else the roster holds, and a solo seat's choices,
records and notices are exactly what they were. Nothing is persisted: the link is
re-read from the roster every time.

A provider is proven from a resolved command alone (`tool::served_provider`):
Claude Code is Anthropic, Codex OpenAI, Muse Meta, Grok Build xAI, the legacy Gemini CLI adapter (superseded by agy) is
Google — unless the command carries an `env` prefix, a leading assignment other
than the tool's own account variable, codex `--oss`, `--profile`, `-p` or a
`model_provider` config pair, or muse `--provider` naming another lab.
Antigravity and OpenCode prove none (their in-pane model switch reaches other
labs), nor does an unknown tool. A SEAT serves what its CURRENT roster row
resolves to — its recorded profile through its recorded client, as its own
launch reads it — and only while that command's tool is the tool the row records
running (`agent_bin`); a disagreement, or anything ae cannot read, proves
nothing. A CANDIDATE serves what its profile resolves to, as a move to it
resolves it (`leg::pair_of`).

Every chooser — the first-sight forecast, the trigger and the leg — runs
`autoreseat::choose_paired`: after every other rule, a candidate is usable only
when the partner's provider and the candidate's are both proven and differ
(`PairGuard::judge`); the rest are passed over as `partner's provider` or
`provider unproven`, and the order among the usable ones is the order it always
was. There is no exception on any route: headroom, a drawn limit and an urgent
start all HOLD rather than collapse a pair. A pair ALREADY collapsed — the seat
and its partner both proven on one provider (`PairGuard::collapsed`) — has no
diversity to protect: it still prefers a candidate that makes it diverse, and
with none moves to the best candidate PROVEN on that same provider
(`PairGuard::stays`), its `auto-reseat-done` summary and its one notice led by
`pair-provider: pair stays on <Provider>` and no collapse line after it; an
unproven candidate stays passed over, so with only those it holds, and an
unproven seat or partner gets no such fallback. With nothing usable, and at least one
candidate passed over by the guard alone, the leg or trigger journals
`auto-reseat-refused` with the class `pair-provider`, naming what the seat
serves and what its partner serves (or that the partner's provider is unproven,
or the link ambiguous), and tells it as every refusal is told; a refusal for
quota, history or configuration alone keeps `no-candidate`, byte for byte. A
headroom refusal stays closed until the re-arm, a limit one cools and retries
as ever, and a later round refusing for the very same reason under the same key
is journaled but not told again. Manual `ae reseat` is not guarded and prints
what it always printed.

A seat whose partner has an attempt in flight declines at the trigger, writing
nothing. The binding check runs under the session's lifecycle lock — the one
lock every move of either half takes, held through the meta move — in
`reseat::prepare`'s automatic gate, before any carry check or stop
(`leg::pair_changed`): the partner's row read under that lock, against the
destination's provider. A pair the chosen destination no longer keeps on two
proven providers, and that it does not stay on as above (`stays_serving`, the
same proof as the chooser's), holds as `auto-reseat-held` `pair-changed`
(transient), with nothing stopped. After an automatic move the leg reads the
pair once more, BEFORE the move's record, and judges what it says on that read
(`autoreseat::after_move`): the `pair stays on <Provider>` lead only when the
move was the already-collapsed fallback and the pair still serves only that
provider; otherwise a pair no longer on two proven providers is told one more
line, `auto reseat: pair-provider collapse: …`, beside the move's own notice,
and a pair made diverse meanwhile is told neither. Two test
seams, `@auto-reseat-pair` (after the choice, before the lifecycle lock) and
`@auto-reseat-after` (after the move returns, before that read), ride the
existing read gate (`src/lib.rs::read_gate`).

Named residuals, a command-based approximation: a profile or client edited in
config after its seat launched, with no change of tool, reads as the edited
command; a reroute inside a tool's own config file (codex `config.toml`, Claude
Code `settings.json`) is invisible; and a manual partner move after an automatic
move's lifecycle lock drops is told only when it lands before the leg's
post-move read, and otherwise neither blocked nor told.

### Headroom episodes

A seat can be moved BEFORE its limit. With `[workspace] auto_reseat_at` (global,
`95` by default, `off` disables, `50`-`100`; anything else is `95` with one note
the daemon journals target-less as `auto-reseat-notice` once per start), the
lead seats may have their own threshold in
`auto_reseat_lead_at` (global, `50`-`100` or `off`; if the row is absent
or unusable, ae uses `auto_reseat_at` instead. An unusable row gets its
own note ending `; auto_reseat_at used`). Every threshold below, the crossing,
the 5-point gap, the leg's recheck, a candidate's `no headroom` and the
return band, is the one that applies to the seat judged; `off` for lead seats
stops headroom moves of a lead seat only, a drawn limit and an urgent start
move it as before. Every decision leg judges the CURRENT threshold (#311): a
threshold set or raised applies at once to an episode already open, a watchdog
restart included, and no threshold is remembered. The daemon judges every eligible seat whose limit latch does NOT stand against its
OWN client scope — the one `quota::recorded_identity` join the throttle line and
the checkpoint ask make — over its held quota observation: the worst usable
(fresh or stale) window proven at least one day long, rows scoped to another
model family left out, by the one derived percentage. A codex scope is its whole
config home, and each rostered conversation's rollout keeps its own last
reading, so per window (bucket, qualifier and length) only the newest usable
reading of the scope counts: one a newer usable reading of the same window
supersedes — stale or fresh — decides nothing, a tie keeps the worse, and a
lone stale reading still binds (`autoreseat::current`, applied in
`leg::own_scope`, which retires a spend cap by the same rule: a capped reading
counts only while no newer usable reading of its window exists, #311; auto effort and the app's lead/colead weighing read the same
scope, and auto effort records tied readings of one window ONCE: the worst tied
reading opens its episode, the record keeps the latest tied reset, none when any
tied reading states none, and the step back up needs every tied reading under
the band, or that recorded reset passed, while no newest usable long reading is
at or past the threshold). At or past the threshold it books
`auto-reseat-headroom`, whose `ts` is the episode KEY and whose summary,
`headroom <pct>% <window>`, every later record of the episode quotes whole. The
episode moves the seat only while the scope reads at or past the CURRENT
threshold (the daemon, the trigger and the leg all ask `Room::Crossed`); within
5 points below it the episode stays OPEN under that key and moves nothing, so a
later crossing moves the seat again without a new opener (#311). It is re-armed by `auto-reseat-headroom-cleared` (`ref` the key)
only once it reads strictly below threshold minus 5 with no attempt open; a
terminal outcome therefore stays until then — one refusal per episode, not per
cycle — while a move ends it, since the seat's account changed. No usable reading
decides nothing either way.

The rest is the limit path's: the same grace from the key, the same holds — plus
`held: the seat's frame is not proven idle`, because a headroom move never ends a
turn and a frame the classifier cannot prove idle (muse, a fresh claude) is not
one, and `held: background work of the seat still runs`, for a frame with a
background marker — the same two attempts, the same trigger, leg, records and endings, each
summary naming the trigger. A hold the journal already ends on is not named
again, a daemon restart included. The trigger re-reads the scope and declines
once it has relief, and the detached leg reads it once more under the seat lock
before it moves: a headroom episode whose account no longer reads at or past
the threshold, or reads nothing usable, has its attempt closed `held: the account no
longer reads at the headroom threshold` with the seat untouched; a limit or an
urgent start's episode is not re-judged there. The chooser judges each candidate
account by its own newest usable reading per window, never by another
account's, and adds two skips: `no headroom` for a candidate
with a usable window at or past the threshold that is proven at least one day
long or critical, and `left on headroom` for a
profile the seat left on headroom until a reading after the move proves it
below the threshold, or its reset passed. A successful headroom attempt names
each candidate it passed over. A drawn limit outranks the whole path: a latched
seat is the limit path's alone, which moves exactly as before, and a limit move
still takes a candidate past the threshold. The move's shell is no death and
books no limit.

The two kinds are ONE path for the seat. An attempt in flight under either
kind decides the seat until it has an outcome, so a limit drawn meanwhile books
no second attempt and an unlatched seat opens nothing; a limit supersedes only
a headroom episode no attempt is moving. An `auto-reseat-refused` or
`-failed` under the live key of either kind closes EVERY episode still open on
the seat, and a move closes both whatever its `ref`; an outcome under a key
neither holds closes nothing. A limit episode closed `refused` or `failed`
waits out its cooldown (and is then due again, up to its third closing), a
closed headroom one for its re-arm. A spent limit episode waits for
`alert-cleared` and a fresh `limit`. After a `done`, a new start can also
open an episode as described [above](#automatic-reseat). The
kind a profile was left on is the kind of the attempt that moved it, judged when
that attempt was journaled, so an opener booked in the same second afterwards
cannot relabel the move.

### Moving back (#305)

An automatic move is a detour. Once the account the seat left proves room
again, the watchdog moves an idle seat back to where it started, through the
same trigger, leg, records and endings, as a third kind of episode: RETURN.

**The chain.** `autoreseat::chain` folds the seat's journal in append order,
from its newest `spawn`. A watchdog `reseat` that moved the seat
(`reseat::moved_seat`), closed by a LATER watchdog `auto-reseat-done` of a
limit or headroom attempt, is one hop; the first hop's `done` names the ORIGIN
(its `ref`: the profile left, or `profile@client` when the seat that left
recorded a well-formed client, `meta::left_ref`) and its `ts` is `away_at`, and later hops keep
both. Any `reseat` journaled by anyone but the watchdog — a move, a stop, or one
that only says the seat already uses that profile — ends the chain, and so does
a `spawn` or a return's own `done`. A `done` with no moved `reseat` before it
proves nothing. `ae reseat` journals its record with the target's slot and no
session, so `autoreseat::addressed` takes a `reseat` record by its exact name
and slot with no session key at all; every other record is addressed by the
routing rule. Only the root counts: a seat moved A → B → C goes back to A, never
to B, and an intermediate profile is never a destination. The origin is resolved
through TODAY's config: a profile gone from it leaves the seat where it is, and a
profile whose command was edited since the move binds the seat to the account
and model that command names now. The chain is read from the journal alone, so a
seat moved automatically before this release, with its history intact, can
return too. A root that carried a client is served only by its profile on that
recorded client (`leg::serves_origin`; a bare root by its profile alone, as
before) and resolves through the ONE pair gate `ae reseat --using
profile@client` takes (`reseat::resolution` → `resolve_pair`): never the bare
profile's default account. An older ae that reads such a root resolves it as a
profile name, fails, and holds silently; no reader parses the `ref` otherwise.

**The proof.** `leg::home` reads the origin's accounts from the one held quota
observation (`leg::origin_samples`): every row of every group naming the origin
profile (a pair root: every group of the tool and canonical source its client's
store resolves to, `quota::account_identity`), each rollout, rows scoped to another model family than the origin's pin
left out, and rows ae cannot judge KEPT. `autoreseat::return_ready` then needs,
for every window of those accounts present NOW, its NEWEST reading to be judged,
fresh, observed strictly after `away_at`, and strictly below the band; a tie at
the newest stamp must agree. The band is the seat's own threshold − 5: `auto_reseat_at` − 5, or `auto_reseat_lead_at` − 5 for a lead seat when that row is a number (95 − 5 when the threshold that applies is `off`).
At least one window proven a day long must be among them, and the worst such one
is the cause: `return to <origin>: <pct>% <window>`. Stale, unknown, reset-passed,
unjudged, unstamped, or tied-opposing readings deny it; a passed reset alone
proves nothing, while a fresh healthy reading after `away_at` proves a manual
reset. A usable spend cap on an origin account that no newer usable reading of
the same tool, source and window superseded, or another seat of the session
latched on one (`leg::origin_blocked`), denies it too.

**The episode.** With the proof and no return episode open, the daemon books
`auto-reseat-return` (its `ts` the key, its summary the cause). A drawn limit
outranks it and so does any headroom episode: a seat its own account presses is
the headroom path's. An unmapped seat — no `[auto_reseat]` row, no family — may
still go home, since the origin is the return's one candidate; only the return
path decides it. The rest is the limit path's: the plain grace and the plain
frame (a resume's waivers never apply, and a return never takes
`StopPolicy::QuietStart`), the same rounds and cooldowns, the pair guard, and a
`done` whose `ref` is the profile left (the substitute) and whose summary names
the return. A return's `done` never makes the substitute a profile "left on"
pressure. The daemon holds a return SILENTLY: a busy, drafted or unread seat
books no hold, attempt or notice record. The trigger and the leg re-derive the proof: gone, the leg closes the
attempt `held: the origin account no longer proves room`
(`held: the seat is no longer on its automatic chain`, `held: the return is not due yet`).
Under the lifecycle lock `reseat::prepare` re-checks that the chain's newest move
and the locked row's profile are still what the return was chosen from
(`leg::return_changed`); anything else holds as `return-changed` (transient)
with nothing stopped.

**A refused pair root.** When the pair gate refuses a root that carried a
client (not approved, a client gone or on another adapter, an account the
launcher cannot prove), `leg::home` returns that reason (`HomeRead::refusal`)
and no proof is read. The daemon opens the return
(`return to <origin>: the pair gate refuses it`) and decides it, and the
trigger (`leg::plan_refused_return`) or the leg under the seat's lock closes it
ONE `auto-reseat-refused`: `other: return to <origin> refused: <the gate's
reason> (<opener>)`, told as every ending, before anything is chosen, stopped,
typed or started. That one record keeps the reason whole up to `REASON_MAX`
(600), its cut marked `…`, one clean line, the opener quoted in at most 160
with its own cut marked (`leg::refused_return`, lead ruling
ae-20261117T175826Z-d479b819); every other leg record stays at
`SUMMARY_CHARS` (160). The daemon and the trigger both read that record back
(`leg::root_refusal_told`: the episode's key, the seat, the refused action and
the record's head): until the episode holds it, an earlier round that failed or
was refused for another reason is no bar beyond its cooldown; once it does,
nothing decides the episode again, no cooldown and no give-up, and the seat
holds on its substitute, never on the default account, until a human moves
it, a spawn, or the chain ends.

**The flap limit.** A seat goes home at most `MAX_RETURNS` (2) times in a rolling
24 h, counted from return `done`s in the journal, so a restart forgets nothing.
Past it the daemon journals `auto-reseat-held` once per chain, `other: held:
returned 2 times in 24 h; move it back by hand (ae reseat <session> <agent>
--using <origin>)`, and tells it as every ending.

Nothing new is configured: `auto_reseat`, `auto_reseat_sessions` and the
switch's scope gate a return as they gate every move, and with quota off no
reading proves anything, so nothing returns. Named residuals: an origin whose
account no seat writes stays dark (a fresh reading needs a writer on it, so a
seat may wait on its substitute); a short window that vanishes from the
observation is no longer judged, since only the windows present now are; an
origin account that fills again right after a return moves the seat away again
through the ordinary paths, bounded by the flap limit; an origin whose tool ae
reads no quota for never returns; a busy seat waits for an idle frame
however long that takes; and an origin that ran on a `profile@client` pair
returns to its BARE profile, the profile's own account — the chain records the
origin's profile only, and the return's readiness is judged on that same
default account, so it is not unsafe, just not the original login (follow-up
with automatic `@client` destinations, which no automatic move chooses today).

### A resume on an exhausted seat

A stopped session started onto a dead account should not spend a failed turn, or
a grace, finding that out. So a resuming launch writes `launch_settled=<epoch>`
once, after its last launch turn ended, whatever each outcome was. The rebuild
of every launch drops the row, and a new session or a crash before it leaves
none: without it nothing changes. `autoreseat::start_fact` takes it only when it
is no older than `started` and not in the future. A slow serial delivery delays
every seat behind it; the window starts when delivery ends, not when it began.

For `START_WINDOW_SECS` (360) after that, `leg::start_read` is the ONE read every
actuator asks: the daemon's step, the trigger, the leg, the effort step and leg,
and the quota notices. It needs the seat in auto reseat's reach, then a FRESH
window of its own account binding its model at 100 judged percent, of any length
and whatever `auto_reseat_at` says, or a fresh spend cap. The newest reading of a
window rules, a tie between opposed readings proves nothing, and another window
never answers for this one. Stale, unknown, uncorrelated or absent readings prove
nothing.

Binding is stricter here than for an ask or a headroom reading: an account-wide
window binds, and a model-scoped one binds only when `quota::scoped_here` proves
the window's family and the pin's are the same recognized family. So a pinless
seat, or an unknown qualifier, does not move on a resume however full that
window reads; it takes the ordinary paths.

An urgent seat opens the ordinary `auto-reseat-headroom` episode, and the same
trigger, leg and records carry it, so resume semantics, rounds and cooldown stand.
Only two waits change: the grace is waived for an episode keyed inside the window,
limit or headroom, and client input holds for `deliver::VIEW_GRACE` instead of the
grace. A busy, drafted, unread or prompting frame holds as ever. So does an
unproven one, with one exception below. Three more seams follow from a move that
may run before a turn could:

- An armed brief of the current incarnation on the live pane blocks urgency: the
  move mints a new launch id, which would end the record undelivered. Once it is
  delivered the seat moves.
- A seat that urgent gets no quota advisory or checkpoint ask, because any turn on
  its account would fail, and effort stands down as it does for a drawn limit.
- No lock spans the trigger and the leg, so the leg reads again. An attempt ahead
  of its plain grace whose proof has gone closes `auto-reseat-held`, and the next
  cycle decides by the plain grace.

A resumed claude never reads idle: claude 2.1.316 draws its last reply over an
empty box and no done row, so the classifier says `Unknown` and a move would hold
for good, on exactly the seat this section is for. `autoreseat::quiet_pair` proves
that frame instead, for an urgent episode alone (`StartRead::frame`): two captures
that match byte for byte, hint rows included, with the tool's own box drawn and
empty, no spinner and no human prompt. The classifier does not change. Three pairs
are taken, each owing nothing to the others: the daemon compares consecutive
cycles, the trigger takes its own `deliver::FRAME_GAP` apart, and the stop takes
its two under the send lock. The stop reaches it only as `StopPolicy::QuietStart`,
which only `run_as_watchdog` sets and no word of `ae reseat` names, and its last
word re-reads `start_read` under its locks. A real claude's hint rows settle within
40 s and then held for the 200 s measured, so a default 60 s pair lands. Moving at
the default interval takes about two minutes: one cycle opens, the next attempts.

A first quota pass may run before the seat feeds its first reading, 2-3 s into a
real claude start, so the daemon takes ONE follow-up pass 5 s after settling,
outside the cadence's counter. It runs only with a seat in auto reseat's reach, so
an off or excluded session reads exactly as before, and never at
`quota_every_secs = 0`.

With the threshold that applies to the seat `off` (`auto_reseat_at = off`, or `auto_reseat_lead_at = off` for a lead seat) the seat's `Room` reads `leg::own_relief`: relief needs
a healthy fresh window, and every exhausted reading answered by a strictly newer
healthy one of its own window, short windows included. A tie, a window still full
or no fresh window says nothing. A later start ends an earlier start's
episode with `-headroom-cleared`, then opens its own, so each start answers for
itself and a refusal is one per start.

What this does not reach, each behaving as before: an account with no statusline
feed, codex before its first turn, a fresh claude's logo frame (`Unknown`, held), a
status line that never stops changing (no pair, held), a watchdog interval over
180 s, a limit episode keyed before settling, an effort
restart before settling, an in-band reading first seen before settling (the watchdog starts ahead of phase
2, so this is the usual first pass, and it books today's ask: that turn fails, the
limit path picks it up, and the seat moves all the same), an episode held past the window (effort no longer stands down
for it), and a brief record on the pane the stop took, which brief retry gives up
on its own. The plain grace path still does not wait for an armed brief.

A seeded successor is handed the seat pack, whose declared-state section reads
`ae reads this as YOUR declaration until you re-declare`: the predecessor's
last declaration stands for the successor until it declares its own. A carried
seat gets no pack — it continues its own conversation.
