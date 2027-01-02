# Watchdog

The watchdog is a per-session monitor that lives inside the hidden `ae-monitor` tmux window. Its live loop is the Rust core's `_watchdog-run`, launched by the session's `watchdog` helper. It walks every registered agent pane on a fixed cycle, classifies each agent's state, and reacts: nudges idle agents, alerts on dead ones, pauses nudging when upstream rate limits are visible, and respects explicit completion signals.

The watchdog's live path is entirely in the Rust core. `_watchdog-run` owns the fixed
cycle, liveness decisions, alerts, nudges, pending session-id recovery, and Telegram
supervision.

## Slim worker startup

With a complete journal, the watchdog reads up to the first MiB of each slim
conversation. For Claude it counts input, cache creation and cache reads on
the first real assistant request. For Codex it takes the first valid
`last_token_usage.input_tokens` in the rollout. This count includes cached input.
Above 30,000 tokens for Claude or 20,000 for Codex it sends the lead a
`slim-notice`. The conversation id in the journal suppresses a second notice.
Each watchdog tries at most three times per conversation and sets the send
defer budget to zero. Only a proven refusal before submission permits a retry.
A missing lead pane or incomplete launch record costs one attempt.
After three such refusals, `slim-notice-missed` records the count and ends retries.
A held paste reserves the conversation across a watchdog restart.

## Lifecycle

- **On by default.** Created with the session, unless `workspace.watchdog = false` in config or the session meta says otherwise (`watchdog = false`). Explicit `false`/`no`/`off`/`0` disables it.
- **Manual control:** `~/.ae/sessions/<name>/watchdog start|stop|status` (alias: `loop`).
- **Persists across resume.** The state is recorded in session meta.
- **Reattach.** When you reopen a running session, ae tries once to restore a
  [confirmed missing watchdog](monitor.md#inspecting) unless `AE_NO_AUTOSTART=1`.
- **Repaired by publish.** An upgrade restarts a live watchdog on the new core and starts one
  that is missing from a running watchdog-enabled session. An explicitly disabled watchdog
  stays absent.
- **Self-terminates** if the tmux session or `meta` file disappears.

Each completed verdict cycle replaces one session-scoped `@ae_agents` value.
The usual spelling is
`v3;<epoch>;<interval_secs>;<name>:<profile>:<state>:<pane>:<client>:<model>:<effort>:<drift>:<task>;…`.
It contains every seat in the recorded roster's creation order, including
missing panes as `dead` with an empty pane hint, and excludes the monitor panes.
Present seats reuse that cycle's per-agent verdict and recorded profile;
`interval_secs` is this daemon's own cadence, not a reader default. The whole
value is one bounded atomic option write; an unrepresentable roster or cadence
unsets it instead of publishing a partial fact. `watchdog stop` also unsets it,
so a stopped daemon cannot leave the picker claiming a live roster snapshot.

The `client`, `model`, `effort` and `drift` cells are what the seat's OWN frame proved this cycle, for display
only — nothing there reaches the meta, which keeps its own drift observer.
`client` is the seat's `[clients]` label fully written (recorded override,
then the profile's row, then the binary name, then the legacy short token)
and is known without a pane. `model` is the label the tool drew, `effort` its
effort word,
and `drift` a bare `!` when that model disagrees with the profile's own pin. A
model ae cannot spell EXACTLY empties that entry's trio rather than being
escaped or clipped — over 32 bytes, or carrying anything the fact's own grammar
reserves or cannot hold, including a separator, an edge space, a tmux style
byte and any non-printable. Empty cells are not a guess: the reader falls back
to the declared profile. `task` is `1` when the cycle's one process snapshot
proved a live job of the seat's tool (`procs::task_running`), else empty; the
picker then draws a quiet seat with the background mark.

An identity counts only when the tool's own composer is drawn in the SAME
capture, so a frame mid-turn proves nothing. The last proven answer is then HELD
in daemon memory for at most 30 cycles, cleared by a dead verdict, a new
`launch_id` or a restart; without that hold the model cell would flap to the
declared profile and back every time a seat got busy.

With a native counter and enough room, each `v3` row gains a final counter cell.
The watchdog writes `v4` for Claude Code alone. A Claude cell holds `next` or
the percentage until compaction. With any Codex reading it writes `v5`.
In the same cell, `u` followed by a percentage means context used by Codex.
Both percentages use decimal integers from `0` to `100` without leading zeros.
A seat without a reading has an empty cell.

The watchdog uses the same capture that supplied the verdict. Claude Code draws
its counter directly above the upper rule or last below the mode row. Codex
draws `Context N% used` or `Context N% left` under the main composer.
Each cycle clears a missing or ambiguous reading even while the model stays
in memory. Only `ae list` displays the reading after it checks the recorded tool.

If `v4` or `v5` exceeds 4096 bytes, the watchdog drops the entire counter column first.
A roster that will not fit the 4 KiB bound degrades in fleet-wide RUNGS, because
the model cell is a column and one dropped for some rows and not others cannot
be read down: `v3` full, `v3` with the effort and drift mark emptied, `v3` with
only the client and task kept, then `v1` — byte-identical to what ae wrote before these
cells existed — and only then nothing. Within `v3` the client and the task are the
cheapest cells on the row and the last to go; the `v1` rung carries neither. The `v1` rung exists because `v3` costs five
more separators per entry: without it a roster that fits today could vanish
BECAUSE model cells were added, and a fact ae cannot publish is a roster the
picker reports as unavailable.

The parser accepts `v1` through `v5`. A core that predates the published version
rejects the whole snapshot and shows `agents: unavailable` in the picker.

A stop retracts everything only a live daemon could vouch for — that roster, the
fleet strip, the goal, the version and the branch pair — but NOT the session's
attention. Those three options (`@ae_attn_rank`, `@ae_attn_glyph`,
`@ae_attn_style`) go back to exactly what a launch seeds, the Stale mark, because
every fleet reader drops a session that publishes no rank: unsetting them hid a
session that was still running from every other session's strip and from the
picker, while `ae list` went on calling it running. The seed is an ae fact, so it
is written only onto a session tmux still reports as ae-owned by this state root.
The session's own bar says why, in `@ae_watchdog_status`: a dim Stale mark and
`watchdog off`, from the one owner `theme::watchdog_off_segment`. A launch that
starts no watchdog (`watchdog = false`) writes that same segment, and
`watchdog start` needs no repair — the daemon publishes over it on its way up.
The same seed goes back when a daemon exits because its record stopped naming
exactly one server. It does NOT when the session is proven gone, and not on the
server a daemon is LEAVING after a rebind: neither is a session this state root
still owns, and a rank left on a stranger would put it on every ae strip.

Each registration follows its own verdict: a refused `_watchdog` kill keeps
its pidfile and the bars. A legacy pane must be gone before ae clears its registration.
If ae cannot list legacy panes, `start` spawns nothing. A refused kill leaves the
setting and seed alone (exit 1). ae can still clear the main pane's published values
if that pane is gone and ae can exclude a replacement. Persistent contention on the
start lock can leave those values in place after a kill. Retry `ae watchdog stop`.
With the lock, proof of session ownership and the same stale pidfile, a retry can
remove that file and clear the old values. Only a settled stop restores the seed.
If ae cannot confirm the off setting, it exits 1.

## Adopting a watchdog-less peer's fleet strip

Every value the fleet line carries has one publisher: the session's own watchdog. So a session
whose watchdog is off — `watchdog = false`, a `watchdog stop`, or a daemon that died — kept a row
on every OTHER session's strip and had nothing at all on its own. The reader who most needs the
fleet map, somebody sitting in an unwatched session, could not see or click a single other ae
session from there.

A running watchdog therefore also writes `@ae_fleet_strip` — and ONLY that option — into every
same-server ae session with no live watchdog of its own. It is the fourth writer of the look and
has the narrowest licence of the four: a rank, a glyph, a health segment or an agents roster
written into a peer would be this daemon vouching for a session it is not measuring. The peer's
own facts keep saying `unknown`, and its bar keeps saying `watchdog off`.

- **Who is adopted.** The durable inventory, through the one `liveness::classify`, with a backend
  that answers only servers `SocketPaths` proves equivalent to this daemon's own. A candidate is
  admitted on the ownership proof `seed_unwatched` makes — an `AE_SESSION` marker plus an
  `AE_HOME` naming this state root — so a same-name stranger is never written to. It is a target
  only while its own watchdog is not live, read from its pidfile plus the verdict cycle's own
  process table. Unknown liveness is never adopted: the peer's daemon may be starting. An
  incomplete scan adopts the known and skips the unknown rather than refusing.
- **What is drawn.** The TARGET's look, never the adopter's, so a peer running the ASCII fallback
  is not handed a braille glyph; the TARGET as the current row, because a strip that cannot show
  you where you are is not a map; static, with no working frame. N adopters therefore compose
  byte-identical text and converge without electing a leader.
- **Rankless rows.** A running session ae's own records vouch for is a row even when it publishes
  no rank, drawn with the Stale mark, on every strip the daemon writes — its own included. The
  rank rule alone cannot admit one: a session nobody measures publishes no rank, and a rank is a
  tmux option a stranger could set too.
- **What it costs.** One `list-sessions` per tick carries both the ranks and every session's look,
  so there is no query per peer. Enumeration runs once per verdict cycle and reuses the table that
  cycle already took for its pane verdicts, so no tick spawns `ps`. A daemon with no targets — the
  common case — adds no tmux process and no `ps` to any tick, and with `theme = off` it still
  sleeps the whole interval. Adoption runs on its own 2 s cadence in all three ticker modes,
  attached or not: the motion ticker draws nothing while no client is attached, and the session
  being filled is exactly the one somebody IS looking at.
- **Un-adoption.** When the target's own watchdog comes back, the adopter stops writing and the
  owner publishes over it. The pause is decided by the pidfile naming a pid the enumeration did
  not see — presence alone would lock out the dead-watchdog sessions this exists for, because a
  dead daemon leaves its pidfile behind. A peer's pidfile is only ever read; the adopter never
  tidies another session's state directory.
- **Accepted limits.** A LONE watchdog-less session has no adopter, so its own line stays empty
  and the `watchdog off` mark is what says why. A stopping adopter does NOT retract the strips it
  wrote: a cross-session retraction is a race between daemons, and a strip one cycle out of date
  is a better map than none. The owner starting mid-adoption can show one static frame where an
  animated one was due: the adopter pauses within one 2 s tick of the new pidfile appearing, so
  the transient is one strip wide and the owner's own publication ends it. A recycled pid can make a dead watchdog read as live until the pidfile is
  cleaned up.

The `_watchdog` pane runs the core directly: its command is the session's `watchdog` link,
which is a symlink to the core binary under another name, dispatching to `_watchdog-run`.
There is no generated script or shell process between tmux and the core.

## Implementation: Rust core

The Rust core owns all liveness, stale, throttle, and quiet decisions, together with
their effects. A session's `watchdog` helper is one of the core symlinks generated at
launch; refreshing a session replaces the on-disk link, while a running watchdog keeps
the process it already has until it is stopped and started.

| Component | Runtime | Ownership |
|---|---|---|
| Rust core watchdog | `_watchdog-run` in the session's `_watchdog` pane | Per-cycle observation, quota-state advisories, liveness decisions, nudges, alerts, status publication, pending tool-session-id recovery, and Telegram supervision |

## Live Rust core loop

The sections below describe the Rust core's per-cycle state machine and effects.

## Tunables

The watchdog reads one environment variable, `AE_WATCHDOG_SWEEP_SEC`. The other tunables are fixed defaults in `Knobs::default` (`src/l4_orchestration/watchdog_daemon.rs`). Only the knob flags of `ae watchdog start <name> -- <flags>` change them. No config key or environment variable does.

| Tunable (knob flag) | Default | Meaning |
|---|---|---|
| cycle length (`--interval`) | 60 | Seconds between verdict cycles |
| stale window (`--stale-secs`) | 900 | Seconds without pane or event activity before the legacy reminder of a frame ae cannot classify |
| max nudges (`--max-nudges`) | 2 | Legacy reminders delivered before one alert replaces them |
| throttle alert cycles (`--throttle-alert-cycles`) | 5 | Continuous throttle cycles before throttle-alert |
| Telegram supervise (`--tg-supervise-secs`) | 120 | Telegram-bridge revive cadence in seconds (`0` disables) |
| undelivered max (`--undelivered-max`) | 3 | Consecutive undelivered nudges before attempts stop and one alert fires |
| sweep retry (`--sweep-retry-secs`) | 30 | After an UNDELIVERED sweep nudge, retry this soon instead of waiting a full sweep spacing (clamped to it; floor — lands on the next poll) |
| sweep retry max (`--sweep-retry-max`) | 6 | Fast retries allowed before falling back to normal cadence and raising one `meta-agent unreachable` alert |
| `AE_WATCHDOG_SWEEP_SEC` | 300 | Orchestrator changed-overview minimum-spacing fallback when persisted `sweep_sec` is absent or invalid (`0` falls back to the normal watchdog; positive values below `60` become `60`) |

Public `ae watchdog start` refuses the following flags of the hidden
`_watchdog-run` after `--`. The flag `--effort-leg-secs <seconds>` sets the minimum
spacing between detached effort legs for one seat (positive seconds, default 15).

The flag `--step-channel <name>` takes a channel name
(a bare tmux channel word). With it the startup cycle runs at once, and then the daemon
signals `<name>-done` after every completed iteration and waits for a `wait-for -S <name>`
before the next one. Real time, an attach or another channel never starts a cycle. Each
stepped wait holds one plain `wait-for` client that is released by a signal, never killed.
This is not the quiet idle wait (`transport::run_tmux_wait`): its waiter is released by a
signal too, but a 1-second backstop kills and reaps one that has not exited by then, and
that wait reports `Failed`. A 600-second backstop ends a wait that nobody steps. `--interval` keeps every arithmetic role,
and a rebind of the recorded server stops a stepped daemon with exit 1. `ae watchdog start
<name> -- <flags>` refuses the flag with its usage. The integration rigs drive it through
`tests/it/watchdog_step.rs`. A done can be lost without any cycle failing: a signal that finds no
waiter is kept for the next waiter, but a second one before that waiter comes cancels it (tmux
3.7b), and the daemon ignores a failed done signal. So `Stepper::step_until_within` goes on when
the caller's proof holds while a done stays overdue (30 seconds, or three times the slowest done
seen), and a wait that ends without its proof writes the daemon's and the fixture's records to
stderr.

For the orchestrator only, launch persists `[workspace] sweep` as `sweep_sec`;
that session fact outranks `AE_WATCHDOG_SWEEP_SEC`, which outranks 300. A
changed overview normally waits for that spacing. Two relay replies waited
289 and 256 seconds, so a new unread reply to the orchestrator's own relay can
bring the next turn forward on the next free cycle. Replies share that turn.
Only a delivery made early by a reply starts a 60-second hold across restarts.
A new reply during the hold rides the next due turn. The pulse remembers each
reply nonce already told. After a refused early turn, the reply waits for the
sweep spacing since the last delivery. Reports and relay closures keep
their spacing too.

A change to the `NEEDS YOU` set also bypasses the spacing:
the overview hash carries a second digest of the seat needs alone (owner,
reason and declared detail per session, never an age), and a change there is
due on the next free cycle. The working hold still applies to it. A checkpoint
an older core wrote holds the fleet digest alone; it reads as the same overview
when it equals the new fleet half, so an upgrade spends no turn on an unchanged
fleet. While the main harness reads a running turn (busy, or a Codex service
wait), no overview is due: it waits for the turn's boundary instead of joining
the harness's own input queue. The send helper refuses a `sweep-nudge`, and an
`auto-reseat-notice` that carries a joined overview, at its last read before
the paste when that read shows a running turn; the refused continuation is
retried on a later cycle. A publish keeps the explicit `sweep` row
of a released seat config it replaces whole, so an existing seat keeps the
spacing it ran with (the shipped template's old value was 120); only a fresh
seed takes 300, and the owner sets `sweep = 300` by hand.

After acknowledgement, `sweep_step` spaces routine changes by the larger of
the sweep and 1800 seconds from the last delivery. The pulse checks every
change line before the cap. No lines or only `done` transitions qualify,
except when main enters `done` or a lead-pair colead does so. A changed
`NEEDS YOU` set still goes first. A missing pulse, an outstanding overview
or a failed delivery keeps the ordinary spacing, including after escalation.
The next due overview carries the pending changes. A change that reverts
before then disappears. Change lines that all say that a worker left `done`
make no overview due at any spacing (`pulse::left_done_only`), unless a card
has a suspected expired login or measured old instructions
(`Card::needs_repair`). A changed `NEEDS YOU` set, a fresh relay reply, an
outstanding overview and a failed delivery still make one due. Schedule an explicit wake row for a promised check.

With routine changes alone, a stuck idle orchestrator can take about 41 minutes
to trigger the first alert after the last delivery at the default sweep,
up from about 16 minutes. The acknowledgement window still starts at delivery
and lasts twice the configured sweep plus 60 seconds.

The last read before an overview's paste is one capture after `load-buffer`
under the send lock. It refuses, deletes the staged buffer and pastes nothing
when the composer holds text, reads unreadable or shows a dictation. The
capture and the paste are still two tmux commands: a human keystroke that
arrives between them is not seen, and its text can mix with the paste. ae does
not claim that this window is closed. An overview's Enter then needs the
composer to show exactly its text or its chip
([Agent tool capabilities](https://github.com/clemens33/ae/blob/main/docs/reference/contract.md#agent-tool-capabilities)).
Otherwise, or when the composer still holds the text after the last Enter, ae
presses nothing more, leaves the text and writes one chat row that names the pane and how to clear it, under a reference that holds the paste's key (`overview-unconfirmed:<hash>:<occurrence>`).
The send row carries the same key, so each cycle writes a note that row still
owes. The attempt is booked like any other, and a cycle that finds the row (or a
note whose row is missing) without a later booking books it, alone or before an
owed continuation, so the same overview is not pasted again. Only when neither
the row, the note nor the booking could be written can a still due overview be
pasted again, as one that landed can.

Launch also persists `[workspace] quota_every_secs` (default 300, `0` disables) for every session,
and the canonical `[workspace] quota` awareness (`on` by default) beside it.
The daemon rounds that cadence up to whole verdict cycles. Each due pass — only
when the session is quota-aware — performs one bounded `ae quota` observation, keeps state by
canonical source, rollout, bucket, qualifier, and window,
then advises only the session's main and optional colead on threshold transitions. After a proven
refusal the watchdog tries again each cycle while the recipient and window still
qualify. A quota send never waits for a busy box. The first refusal records
the debt across restarts. After a restart the watchdog treats reset times up to 60 seconds
apart as the same window and retries a refused notice under its original reference.
If a later attempt first sees an occupied composer, it records that evidence once so the
owner can hear about the blocked box. An old reading
keeps it alive. Silence, reset, a changed recipient or a newer transition cancels
the old advisory. An unconfirmed or held paste ends automatic attempts because
the text can already be in the pane.
When the session is quota-unaware (`[workspace] quota = off`), the
due pass skips the quota observation entirely: no vendor-cache read, no advisory booking, no held
observation for the throttle line below.

The same pass sends a second, differently addressed notice: the **checkpoint ask**. When a client
scope ENTERS `low` or worse — including the first sight of a scope a starting daemon already finds
there — every roster seat on that scope is asked once to write a durable checkpoint, because a seat
whose subscription runs dry can no longer be asked anything. It is advisory: it opens no request,
wants no reply and changes no state, and it rides the same guarded delivery, the same watchdog
marker and the same retry rule as the advisory, under the action `quota-checkpoint`. Within one
window, moving around inside the band asks nothing further. A band that clears and is entered
again asks again, and `classify`'s own hysteresis decides "cleared".

The watchdog drops either pending notice when the window expires or when the accepted reading
moves its reset more than 60 seconds past the reset in that notice. If the new window is already
low, the watchdog replaces the pending checkpoint ask with one for the new window in the same pass.
It sends a new advisory only if the level changes.

Both notices name the window's reset, counted at delivery, and beside it the same scope's weekly
reading when the daemon holds one: `resets in 25m; weekly 32%`. A short window near its refill thus
reads as a pool that returns, not a depleted account, while a seat can still be cut before it does,
which is why such a window still asks. The weekly reading is a held, judged 7-day window of the same
tool and canonical source with no model scope (Codex's plan label scopes nothing; a Claude
qualifier does); several: the worst. It is omitted when absent or unusable, never guessed, and an
advisory about the weekly window itself adds none. A spend-capped scope's ask says a reset does not
free the cap.

A window the vendor scopes to one model family — Claude's weekly Fable bucket, say — asks only the
seats not proven to run another family. A seat's live model is what its own pane drew in the
composer, held for the current launch; a recognised family (`fable`, `opus`, `sonnet`, `haiku`)
other than the window's skips the seat, and an unknown, unmodelled or expired reading asks. A seat
that switches into the family while the window is still low is asked at the next quota pass, and a
seat that joins the scope mid-episode is asked once. A seat that switches away before its booked
ask is delivered has the ask withdrawn, journaled with no target as `quota-checkpoint-cancelled`, so
no fold reads it as news about any seat. The live reading is one pass old: a switch inside one pass
is caught at the next.

The ask is once per episode across a restart too. A delivered or unconfirmed ask journals a receipt
in its ref — a hash of the window, its reset and the seat's conversation — and a restarted daemon's
first sight of a band it finds already entered skips every seat whose receipt is there. An entry
from headroom that the daemon sees always asks again. One it never saw reads as the same episode and
is not asked: the band re-entered under the same reset, which within one window only a policy change
or a vendor correction can do, while no daemon was watching. The receipt is memory, not a
guarantee: a refusal keeps the ask owed. A lost helper with no receipt leaves an uncertainty
record to prevent a second paste. A 64-bit hash collision costs one ask. Nothing here is exactly-once.

A seat is on the scope when its recorded identity — the tool kind of `agent_bin.<slot>` plus the
canonical `config_home.<slot>`, an `implicit:` home resolved through its recorded
`config_home_base.<slot>` — resolves to the source the observation was read from. That is the one
join `recorded_identity` already makes for the throttle line, so a seat matches for the ask exactly
when it would match there. Fixed and spawned seats alike qualify, and the ADVISORY's own recipients
are unchanged: that notice still goes to the session's main and optional colead only.

Four fail-closed skips: a tool with no quota parser, a config home ae cannot resolve (including a
Codex seat with no recorded conversation), a seat with no pane carrying its slot, and a pane sitting
at a shell. **Residual, named not fixed:** on the tools whose TUI ae does not model, the guarded
send cannot see a human's half-typed draft, so an ask may land mid-input there. Modelled tools
(Claude Code, Codex, Muse) defer on that draft through the existing readiness check.

Launch persists `[workspace] idle_nudge_secs` too (default 300, `0` disables the branch 7 reminders and the done/wait challenges; branch 8's legacy Unknown-frame reminder keeps its own 900 s clock and is not this knob's).
It also persists `done_confirmations` (default 2, range 0–9); zero in either row preserves immediate done.
`done_confirmations` counts answers to delivered challenges and observations of an unchanged
seat with completed requests (see *Unchanged proofs* below).
This clock starts when the current Claude Code or Codex frame is positively
recognized as an empty input box. For Claude Code, ae reads both borders and
the mode row (`⏵⏵` or `⏸`), including Vim's `-- INSERT --` prefix.
Any number of personal status rows can precede the mode row.
In `VISUAL` and `VISUAL LINE`, ae cannot prove idle.
Above the box, a spinner proves a turn even before its timer appears.
A finished turn, an interruption notice, a compaction notice or the startup
banner can prove idle. A running tool can lose its spinner as you press Esc.
ae waits for the interruption notice before it calls that turn idle.
An offer to interrupt, even clipped, rules out idle.
An ambiguous frame pauses the idle verdict but preserves the
episode; only Busy, a declaration, or a human draft resets it. Pane hashes,
cursor animation, and redraws cannot re-arm its budget. The clock and delivery
counters ride in the watchdog-owned `@ae_observed` pane option, guarded by the
slot+agent identity, so a watchdog restart preserves an episode while a reused
pane id does not inherit it. The option also carries the latest applied
declaration fingerprint: each new declaration resets the idle clock and
reminder budget once, including across a watchdog restart.

A codex Busy that rests only on its status-row counter and whose capture stays
byte-identical for max(2 cycles, 60 s) of awake time decays to Unknown. The run
is keyed by the capture digest, the launch and the live tool start
(`autotrust::start_of`; an unproven start is a value of its own, and a capture that
is not valid UTF-8 proves no start), so a relaunch begins a new run. While the
frame stays decayed under a proven start, each cycle
writes the witness `@ae_frozen` (`frozen1 <pane> <start> <digest> <observed>`,
observed = that cycle's capture epoch) and unsets it on every other cycle. Its
readers are `ae reseat`: the stop under `--stop-unknown`, and the one-line hint of a
manual Busy refusal without the flag; see the frozen-codex witness in
[reseat internals](reseat.md). The option is a claim, not proof: anyone on the
tmux server can write it.

For an orchestrator main, each verdict cycle calls `current_world` once and
builds the same detail cards as `ae brief --all`. The pure overview renderer
omits the orchestrator's own session and bounds data lines to 100 characters.
`NEEDS YOU` has one heading per session and one need per roster seat — main,
colead, workers and spawned seats alike — whose attention reason needs the human:
`waiting-user`, `blocked` (a `waiting-agent` past its ceiling is materialized as
`blocked`), `limit`, `throttled` or `dead`. A stale seat appears only when it
also declares `blocked` or `waiting-user`. Its stale record comes first, then
the declaration. A runtime-only dead pane leads dated needs with age `-`.
Other sessions and needs sort oldest first. Each need occupies at most twelve
lines. After the first identity-bearing line, continuation lines have a four-space indent
and a 96-character body. Word wrapping consumes at least half of each
non-final line, so even the worst split carries a full 600-character reason;
only text beyond that bound is ellipsized.
The first `WORKING` row for a session shows the count of open asks and reviews
when positive. When observations move all of its declared workers to `NEEDS YOU`,
the session heading there shows the count. The renderer groups the remaining
facts under `WORKING` and `QUIET`. The watchdog hashes the semantic facts behind
that text and pastes it only when the last delivered hash differs and the minimum
spacing has elapsed. Elapsed age labels and request bodies never change the hash;
leadership state/reason or the per-session open-request count does. Unchanged
cycles never wake the model.

A main-seat `state working` declaration holds a changed overview for 600
seconds. During that hold there is no delivery attempt or booking: the
delivered hash and both spacing clocks remain unchanged, so the next cycle
retries the same overview. At 600 seconds the hold expires and delivery may
proceed, preventing a stuck `working` declaration from starving the human.
Other declarations and an idle seat never hold an overview.

`meta-agent-state.json` carries the watchdog heartbeat, semantic hash, the
oldest delivery awaiting acknowledgement, and the latest successful delivery
used for spacing. Both delivery clocks are captured after the checked submit;
repeated unacknowledged deliveries advance spacing but never slide the oldest
acknowledgement deadline. A restart preserves spacing and the deadline and
keeps unchanged text quiet. The main seat acknowledges the batch
with a `state done` event at or after the latest delivery or an idle frame in a
later cycle. The latter requires a verified watchdog overview row in
`events.jsonl` for that delivery and a readable idle frame without a final
error row. An overview joined to a reseat continuation keeps an unconfirmed row
when only the recovery Enter lands it. That row counts when only the recovery spend
and then its verified receipt follow for its seat, launch and body file name, also
after a rename. Both carry the same second, at or after the booking. The booking
stays. The watchdog saves the observation second as `overview_turn_seen_at`
in schema 1. It must exceed the latest delivery second and be at most the
cycle time. A new delivery resets the proof. The oldest outstanding delivery
owns the deadline. After `sweep * 2 + 60` seconds without either sign the
seat reads `wedged`. Either sign clears the alert. A seat waiting for the
owner can keep its declaration. If a human instruction is already in progress,
the seat finishes it before declaring done. The seat never runs `ae brief --all` on a timer.

**Stale topics.** `watchdog_daemon/stale_topics.rs` reads the orchestrator's own `memo.tsv`
and desk record and appends the section that the pure `topic::stale` judges and renders. A
`moving` topic is stale when its newest record is strictly older than
`topic::stale::MOVING_STALE_SECS` (6 hours), or while the session has a seat other than main
and each of them declared `done`; main's own `done` only acknowledges an overview. A `needs`
topic is stale when no DECIDE item tags its slug. `quiet`, `parked` and `closed` topics never
show. The oldest come first, at most `MAX_LINES` (5) are named and the rest counted. A memo
or desk that cannot be read, and a record without a readable state, show in one
`topics: unknown (<reason>)` line. An incomplete journal or roster proves no seat done. The
section stays out of the overview hash, as the relay line does, so a stale topic alone never
makes an overview due. The read covers no archived memo and no other session, and writes
nothing.

**Desk-stale tick.** The same fleet read also judges the orchestrator's manual
desk record (`desktick`), which the watchdog never writes. The desk is stale
when it is valid, strictly older than 300 seconds, and a running session's
journal holds a relevant change strictly newer than its `updated` line and
past the position the last tick consumed. A relevant change is a seat's
declaration into `waiting-user`, `blocked` or `done` that differs from that
seat incarnation's previous one, or a request to a human sink that opens or
closes; the orchestrator main's own `done`, its overview acknowledgement, is
none. A desk edge is never a turn of its own: with a changed overview due,
one `Desk stale:` line rides before the overview trailer and the overview hash
stays its own; otherwise the edge waits, unclaimed, for the next due overview.
An owed reseat continuation carries a changed overview and its `Desk stale:`
line together in its one turn, and leaves a desk-only edge for the next
overview. A `desk_tick_last_at` stamp that an older core's standalone
`desk-tick` turn wrote still counts in the overview spacing. An overview turn
that carries no desk claim rechecks the two spacing stamps its observation read
before it pastes, and an overview delivered since holds it. The checkpoint and
its locked operations live in `watchdog_state` (layer 3); `monitor` re-exports
the document. Before its submit the watchdog stores the claim in
`meta-agent-state.json`
(`desk_tick_last_at` and, per session uuid or a legacy record's durable
directory, the journal position just past the newest change the tick
represents) by a locked compare-and-swap over the claim
its fresh reading saw. Only a typed pre-paste refusal of the send helper puts
the earlier claim back, and only over this claim; any other outcome keeps it,
so a restart or an unrelated append never repeats the same change.

## Orchestrator scan for the Telegram bridge

At cycle close, the orchestrator watchdog writes `.watchdog-scan` in the session directory.
The cycle must have captured readable UTF-8 from the main pane and identified its running tool.
The pane must still be live and the session UUID and main launch must still match.
An early return, an unreadable pane or a shell left after the tool exits cannot renew the stamp.
The ordinary watchdog heartbeat and the overview checkpoint keep their existing meanings.

The [Telegram bridge](../reference/telegram.md#when-the-orchestrator-goes-quiet) reads this stamp without contacting tmux.
It tracks the first missed scan across automatic restarts and warns after 10 awake minutes.
It tracks unanswered questions separately for 30 awake minutes.

## Per-cycle state machine

Before walking panes, a due quota pass refreshes the session-local advisory state — unless the
session is quota-unaware, in which case there is no advisory state to refresh. The first sample
is silent. `headroom` is below 80%, `low` begins at 80%, and `critical` at 95%; downward hysteresis
leaves those states below 75% and 90% respectively. Unsupported, unreadable, truncated, unknown,
or older-than-60-minute rows are silent and drop prior state.

Per client scope the daemon holds ONE classified reading: the level, the accepted observation, the
policy it was judged under, and the provenance of all of it. A newer observation replaces the row, a
changed declaration or a newer account fact re-judges the row already held, and an older observation
is refused whatever arrives with it; the level is decided again from whatever is then held, anchored
on the level held until then, which is where the hysteresis above lives. Everything a seat is then
told — the notice, its booked provenance, and the quota line appended to a throttle nudge — is
rendered from that one value, so a refused observation's percentage or age never appears beside a
level it did not decide. The daemon cannot do otherwise: a level exists only inside a classified
reading, and no renderer accepts one separately.

For each agent pane, the watchdog walks a fixed branch order. First match wins; later branches don't fire.

```mermaid
flowchart TD
    Start([cycle start]) --> Dead{Dead?}
    Dead -- yes --> AlertDead[alert + skip forever]
    Dead -- no --> Meta{Orchestrator main<br/>with sweep enabled?}
    Meta -- yes --> Prompt{Human prompt?}
    Prompt -- yes --> Hold[hold the overview]
    Prompt -- no --> SweepLimit{Usage limit active or held?}
    SweepLimit -- yes --> SkipLimit
    SweepLimit -- no --> Sweep[overview sweep verdict]
    Meta -- no --> Done{Quiet state<br/>latest?}
    Done -- yes --> SkipDone[skip — honor quiet<br/>done: event-only<br/>waits: until the human's input in the pane<br/>waiting-agent/blocked: proof challenge per cadence, backing off 1/2/4/8 cadences on credited unchanged proofs, same-state re-declare<br/>lapsed: verdict kept, nudge budget resumes<br/>waiting-agent past ceiling: as blocked<br/>limit first seen after it: limit on top]
    Done -- no --> Limit{Tool's own limit<br/>notice in pane?}
    Limit -- yes --> SkipLimit[skip + emit limit once per episode<br/>clear on release + refresh quota]
    Limit -- no --> Throttled{Tool's own error<br/>row in pane?}
    Throttled -- yes --> SkipThrottle[skip + emit throttled<br/>escalate after N cycles]
    Throttled -- no --> Frame{Current harness frame}
    Frame -- Busy --> MarkActive[working — clear stale alert]
    Frame -- Idle --> MarkIdle[idle — independent reminder clock]
    Frame -- Unknown --> Active{Hash<br/>changed?}
    Active -- yes --> MarkActive[skip — active]
    Active -- no --> RecentVis{Last change<br/>&lt; 15min?}
    RecentVis -- yes --> SkipVis[skip — recently visible]
    RecentVis -- no --> RecentAlive{Recent<br/>ae event?}
    RecentAlive -- yes --> SkipAlive[skip — recently alive]
    RecentAlive -- no --> Stale[NUDGE / ALERT]
```

The classifier reads only the same current 40-row `capture-pane` result the
watchdog already takes. It never opens a harness transcript or conversation
store. Claude Code and Codex have positive frame grammars; unsupported,
partial, modal, or ambiguous frames are `Unknown` and retain the legacy
hash/event heuristic. Codex's service-wait menu is a positive Busy frame.
Codex closes it when the response is ready. The pane border says
`codex service wait`, and `ae list` says `busy (codex service wait)`. A send
defers while the menu is open and names the wait if the deadline expires.
An interrupt that sees the menu refuses before sending Escape. If the menu
appears after a message interrupt sends Escape, ae withholds the message.

In source order:

1. **Dead** — The pane shows a shell and the process tree below it has no
   agent binary. A launch in the session normally gives every seat two cycles
   of grace from `.launch-attempt` (120 seconds by default).

   After the first cycle, the watchdog can report a death during that grace,
   even when another worker just started. It must read the whole journal.
   The last `conversation-*` row for this slot in file order must be valid
   and match the current launch id. Its time must be at or after the session's
   `started` time and before the second this cycle began. The process table
   must show the pane shell with no children. The recorded process id must
   be absent from the entire table. If a `worker-birth` names this launch,
   the journal must also have the `spawn` for that birth.

   Missing evidence, a reused process id or even a background job under
   the shell keeps the grace. A [relaunch](reseat.md#what-the-stop-does-not-cover)
   can briefly expose the old death before the shell starts the new command.
   A session still starting in the second cycle can receive an alert before
   it reports the cause. The same can happen between the `spawn` row and
   the report from the spawn itself. In that case the journal can hold two
   alerts. The views show the later one with the cause.

   Alert once per death EPISODE, mark dead, ignore in future cycles — until a POSITIVE process reading shows the agent binary back under the pane (a re-run in place), or a closer ends the episode in the journal (the seat's own later activity, since a dead agent journals nothing, or a `spawn`, `reseat` or `_run` start record addressed to it), which clears the latch with one `dead-cleared` and judges that same cycle normally. An UNKNOWN snapshot is not evidence of life and keeps the latch; a seat that dies again is alerted again. The latch has a journal half (alertlatch): the fold below (`episode`) also says whether a dead `alert` (dropped to the shell, or pane missing) addressed to the seat follows its newest closer, and that latches a fresh carry, so a restarted watchdog never alerts the same death twice and ONE alert covers both legs in either order. The dead alert, `dead-cleared` and `pane-back` carry the seat's routing key (`target_slot`, `target_session` and the session id `target_session_id`, through the one line owner `Journal::append_referring`), so a display name that a different slot takes over later (the roster never holds one name twice at once) never inherits the old seat's episode, and a session rename keeps it; an older record without a key routes by display name, as every reader's shared routing rule does. A latch rebuilt that way ignores the session-start cut-off of the outstanding alert, so it never clears on that cut-off alone; when its standing alert is the pane-missing one, the positive reading books `pane-back` instead of `dead-cleared`, which ends the episode and retracts nothing. Named residual: a harness started by hand without `ae _run` writes no start record, so a restarted watchdog does not alert its death when the episode before it is still open. A lead without a spawner tells its partner in a lead pair. The notice starts with `lead` for a lead. Otherwise the death, including a pane that leaves the session, tells the seat's SPAWNER once (#211, `src/l4_orchestration/watchdog_daemon/deadnotice.rs`): the actor of the seat's newest `spawn` record, when it still holds a roster seat that is not the seat itself — a human, console, retired or unknown spawner gets nothing. One line through the guarded `send` (`worker <name> is DEAD — process dropped to shell` or `— pane gone`, journaled as `dead-notice`) per episode. An auto reseat's respawn and the launch grace are not deaths and tell nobody, and alert nobody. The wake settle holds the paste and keeps it owed; a refusal the helper proves came before the paste is retried on the next cycles, until it lands or the episode ends; any other failure is never retried. ONE standing per seat covers the whole episode across both legs, in either order (dropped to the shell, then the pane gone, or the reverse), so the tries are spent once in all and a try that could not be proven refused is never repeated; a sign of life (the daemon's own `dead-cleared`, or a positive reading that the seat lives) or a closer the journal holds since the standing was armed (the seat's own record, by the routing rule every reader shares (its key, or its display name for a record from before routing keys), or a `dead-cleared`, `pane-back`, `spawn`, `reseat` or `_run` start record (`conversation-*`) addressed to it; one fold, `episode`, gives both the key the standing remembers and whether the journal holds the episode as told, and no keyless record under a name ae reserves (`ae`, `human`, `watchdog`) is ever a seat's own, whatever its action; an older seat that still carries such a name is a named residual) ends it, so a reseated seat that dies before any live reading is told again with a fresh budget, and a closer that was already there never resets the budget. The latch is the journal: a restarted watchdog finds the `dead-notice` and sends nothing, and a told seat that stands live again gets a `pane-back` record so its next death is told again.
2. **Orchestrator main** — with the sweep enabled, the watchdog checks for a human-only prompt first, then a usage limit. Both hold the overview without advancing its clocks. The watchdog books the limit and its reset wake as for any seat. The first clear cycle resumes the sweep. An owed automatic reseat continuation uses the checked delivery path and includes the overview when due. No harness-idle reminder competes with the sweep.
3. **Declared quiet state** — agent's latest relevant event is its own `state` declaration of `done`, `waiting-user`, `waiting-agent`, or `blocked` (`mark-done`/`done` events count as `done`), AND nothing newer ends it (see *Quiet states* below). A human-only prompt on a declared seat keeps the declaration on the bar but is still booked under it: named once per episode, with its `human-prompt` record and one Notify. `done` is event-only: the shared journal fold challenges it first after six cadences, then one cadence after each answer, until N answers or unchanged proofs confirm it (see *First done challenge* below); an unanswered challenge lapses into today's bounded idle path, while late proof keeps its credit. `waiting-user` is never challenged; all three waits end on the human's input in the pane (see *Quiet states* below), and `waiting-agent`/`blocked` are challenged like `done` (strict same-state proofs, re-armed forever, never terminally confirmed): lapsed waits keep their verdict while the nudge budget resumes beside them. The spacing backs off with the wait's rung, and slept time does not count (see *Wait backoff and host sleep* below). `waiting-agent` is the quiet fifth state: it means the seat waits on ANOTHER ae agent, claims no human while fresh, and — once its declaration has aged past `idle_nudge_secs * OWN_WORK_AGE_CAP` nudge periods (the same multiplier as the own-work deferral, with ONE deliberate exception: at `idle_nudge_secs = 0` the deferral is vacuous — there is no nudge to defer — while the attention ceiling scales from the documented default 300 s, so a base of 1200 s, because zero keeps the marker and only suppresses the nudge) — it stops holding and is judged exactly as `blocked`: the verdict published is `blocked` (the attention half), and the nudge budget resumes (the nudge half, off when `idle_nudge_secs = 0` like every nudge) unless an active wait episode owns the seat's next delivery — then the challenge is the one order, and only a lapsed or untracked episode resumes the budget. The ceiling is measured from the declaration's own timestamp in awake seconds and scaled by the wait's backoff rung. While the wait's direct same-session target holds a CURRENT `working` declaration (`wait_on::on_current_working`: a typed `--on` naming a live seat of this session whose newest relevant event is that declaration), the ceiling is `max(base, min(3 × base, 7200 s))` (`watchdog::waiting_agent_ceiling_for`), the zero cadence included, so 3600, 3600, 4500 and 7200 s at the default cadence. Any newer relevant record of the target ends that currency, so a `send` to the target or its own `memo` returns the base ceiling until it declares `working` again. Untyped, self, `@session` and chained waits, and every other target state, keep the base ceiling. A wait whose chain ends in another session keeps its exemption from escalation, and its `overdue` cue stays measured on the base ceiling. The ceiling has ONE owner (`watchdog::waiting_agent_escalated_for`), shared by the daemon and the read surfaces, so they cannot disagree about escalation: `session::declared_reason` asks it AND the daemon's currency rule, and every human surface consumes that answer through `AgentEntry.reason` rather than recomputing any arithmetic. Currency itself is judged by the ONE routing-aware relevance owner (`watchdog::latest_relevant_event`, over `event_is_actor`/`event_is_addressed_to`), called by BOTH the daemon and `session::agent_entries` with the same routing key the declaration is matched by, so a rename-back history cannot make one selection routing-aware and the other display-only. ONE daemon-only reading is named rather than faked: the daemon also ends a wait on client input in the pane, which a directory read cannot see, so a wait the daemon has ended that way can still read as current on the human-marker surfaces (the pane border follows the daemon). A usage limit (branch 4) FIRST SEEN no earlier than the declaration outranks it and ends nothing: it is booked and named as in branch 4, the bar and `ae list` read `limit` (`session::agent_entries` lets a standing `limit` alert, which the journal fold keeps only while it is newer than the seat's own record, replace the declared half of the reason instead of losing the rank-3 tie to `blocked`), and its release hands the bar straight back. One already showing when the seat declared stays under the declaration. The latch carries its first sight's epoch — the instant of its one `limit` record — and the daemon compares it with the declaration's age, a tie going to the human.
4. **Usage limit** — the tool's OWN notice row, inside the capture's bottom window, starts with a phrase from the vendor's usage-limit catalog for the agent's binary (measured per tool; see below). A transcript row quoting a banner never books one (#189). Outranks the transient branch: skip the nudge like throttling, emit ONE durable `limit` event per episode, and publish the verdict word `limit` (the existing NeedsYou mark, attention rank 3 — exactly `blocked`'s). When a later cycle judges the pane and the phrase is gone, the latch releases with one `alert-cleared` and the quota recovery pass runs once (see below). Dead wins: a pane whose process is gone is never judged here.
5. **Throttled** — the tool shows a rate limit, overload or connection failure on its own error row (see below). The watchdog skips the nudge and emits `throttled` once per streak. After `THROTTLE_ALERT_CYCLES` consecutive cycles it emits `alert`.
6. **Busy frame** — positively recognized execution. Mark working, reset idle and reminder state, and clear a durable stale alert.
7. **Idle frame** — positively recognized empty input. Mark idle immediately; after `idle_nudge_secs`, send `you look idle: declare state or continue` through the existing `send` path. After the last reminder, raise `max nudges reached` at the next opportunity. The alert survives a watchdog restart. Every nudge of this branch, the no-activity one too, quotes the seat's own newest declaration after the session goal and before the invitation: `You last declared <state>: "<reason>".` (#14). `watchdog_daemon::declared_clause` is its ONE owner: the words go through `goal::printable` and `seatpack::neutralise` and are clipped to 120 cells, and the clause is omitted unless the journal holds a declaration of this seat's own that left words, so the nudge never invents a task. It sits where `quiet_filter` already accepts any clause, so a delivered nudge still never reads as pane motion.
   - **Outstanding own work DEFERS that reminder.** A seat with a request it SENT that the ledger has not closed, or an agent it SPAWNED that still holds a seat here, is not idle — it is the thing everybody else is waiting on. The empty input box is the right reading of the pixels and the wrong reading of the facts. Both are facts ae already owns: [`session::Outstanding`](https://github.com/clemens33/ae/blob/main/src/l3_services/session.rs) reads them from the pending-request sensor and the spawn/retire ledger, and nothing new is persisted, captured or published for them. Requests RECEIVED never count — answering one is the seat's own job.
   - THREE records close a request and stop it deferring, and nothing else does. A `reply` closes one by its REQUEST ID — for an external slotless asker (`tracked::is_external`: the chat bridges and ae's own `ae:` verbs), by the target display, because that asker has no routing key to match. A `cancel` closes one by its REQUEST ID; the `withdraw` helper emits one for its caller's own open request, and `ae reboot --digest-only`, `ae compact` and the chat's `/close` for their own, each refusing any request it did not open. An `accept` closes nothing: the request keeps deferring its asker, because the reply is still owed. A `retire` closes one by SEAT at EITHER end — the slot the request was sent to or the slot that sent it, compared by routing key and never by display name — and it counts only when it is recorded in the SAME session and that session has not been renamed since the request was recorded. Retiring a worker clears the questions it asked from its target's inbox: nobody is left to read a reply. The retire rides the same forward pass a reply rides, and that pass only ever removes, so a name or a `spawned.<n>` slot handed to a replacement raises nothing.
   - EVERY other request keeps deferring, however unanswerable it has become. A CROSS-SESSION request keeps deferring in the CALLER's log: the record is written into both participants' logs carrying the TARGET's session, so the sessions agree only in the target's log, which is also the only log the seat's own retire is written to — and the asker arm judges by that same target-home session, so the caller's copy stays open whichever end the retire names. A request recorded BEFORE its session was renamed keeps deferring: [`rename`](https://github.com/clemens33/ae/blob/main/src/l4_orchestration/rename.rs) moves the session directory and rewrites the meta, so the reader supplies the new name while the record still carries the old one. A party that vanished with NO retire record keeps deferring, because there is nothing to match. So does whatever [`requests`](https://github.com/clemens33/ae/blob/main/src/l2_model/requests.rs) decides on its own, which is a separate state machine. None of these is closed anywhere: closing the first means one session judging another's ledger, and closing the second needs a session identity that survives renaming, which the routing key deliberately does not have.
   - The deferral is bounded on two clocks, whichever ends first: the idle episode reaching `(max_nudges + 1) x idle_nudge_secs`, which is the whole nudge budget's worth of deferred opportunities, or the oldest outstanding item passing `4 x idle_nudge_secs`. Past either, the seat spends its ORDINARY budget — the same nudges and the same durable alert — and each reminder names what ae thinks it is waiting on. Suppression is a DEFERRAL, never silence: a genuinely wedged lead is still caught, it is just caught later.
   - A seat is matched on its ROUTING KEY wherever the writer recorded one (`session::is_actor`, the same rule a declaration is matched by), and only on the display name for a legacy record that carries no key. A rename churns the name; it must not hand a seat somebody else's open work, nor lose its own.
   - A spawn defers only while its seat is actually HELD, decided on the cycle's own evidence: the Dead verdict does not hold, and the pane is not sitting at a bare shell — the two conjuncts `ae list` renders, so the publisher's decision and the human's explanation cannot disagree. A spawned tool that exited into its retained shell excuses nobody. UNKNOWN policy is two cases, not one rule, because the pane's foreground command is read first: a pane at a bare shell holds no seat whatever the snapshot says, so an uncertain snapshot never rescues it; a pane running a real tool keeps its seat when the snapshot cannot confirm the process, because the Dead verdict demands positive absence and a probe gap is not proof of death. That second deferral is retained rather than unbounded — the same two clocks end it.
   - `ae list` prints the same reason on the agent's line as the idle nudge. Both count live workers whose latest declaration since spawn is done separately (`waiting on 1 spawn · 2 done, not retired (oldest 3h)`). The age uses each worker’s latest declaration. A damaged or incomplete journal keeps all live spawns in the waiting count. Every held spawn still defers the reminder.
   - **A live task of the seat's tool also DEFERS it** (#283). `procs::task_running` reads the cycle's one `ps` (now `pid,ppid,stat,comm`): a session-leading (`s`), live (not `Z`) DIRECT child of the seat's tool chain (one launcher/inner ancestor chain of the seat's kind; parallel roots are unknown) that is a non-shell command — a shell that exec-ed into it, as codex 0.167 does — or a shell with a live non-shell descendant, as claude 2.1.x keeps. An idle tool's MCP children are not session leaders and its session-leading MCP processes are grandchildren, so neither counts. Claude Code's own file watcher does not count either: a session-leading shell directly under `claude` with a `git` child is read once more per snapshot (one `ps -ww -o pid=,ppid=,stat=,args=` for all such candidates), and only the exact wrapper script over `git … fsmonitor--daemon run` is set aside, by dropping that one row's session flag; a failed or unconfirmed read keeps the job. A task is proven by readable rows alone (#312): a transient unreadable `ps` row (macOS `?N (ae)`, a process between fork/exec or exit) beneath the tool never voids a proven task, while an unreadable tool row, task root or witness — or an unreadable row beneath the tool when no task is proven — reads unknown. The lease runs from the first sighting of an unbroken run, for `CHILD_ACTIVITY_CAP` (24) × `idle_nudge_secs` — 2 h at the default, since a whole `just release` ran 82 min — and only a positively observed gap reopens it: output, events and declarations never renew it, an unknown reading keeps it without deferring. Past it the ordinary budget resumes. The verdict stays `Idle`; the legacy Unknown-frame stale reminder (branch 8) is deferred the same way and reads `Active`. Residual: a daemon restart grants at most one more cap.
8. **Unknown frame** — run the legacy hash/event heuristic: changed or recently changed is active; a recent ae event is active; otherwise send the legacy status check, then alert at the same maximum.

   The ordinary reminder count also applies to a lapsed wait. While the alert
   stands, the watchdog sends no more ordinary reminders, even after a restart
   that lost the count for a waiting seat. A memo preserves
   the count through the last allowed reminder. Once the watchdog raises the
   stale alert, the seat can end it with a memo or another record of its own.
   A message to the seat alone leaves the alert standing.
   When the watchdog sees that the alert has ended, it resets the exhausted
   count and skips the reminder for that cycle. An idle box starts a new
   `idle_nudge_secs` interval then, even if a different watchdog raised the alert.
   The unknown frame and a lapsed wait use their usual timing.

After the per-pane pass:

9. **Missing pane check** — agents registered in `meta` whose tmux panes have vanished. Alert once each.
   When a dead notice has an uncertain result, `ae brief` names the worker so the spawner
   can inspect its pane. A failed brief records `brief-gave-up` before ae removes the retry
   record. Its spawner gets the worker and the preserved path. For an unconfirmed instructions, charter or rules update with a paste receipt,
   the next cycle checks the box. A busy tool defers the check until idle. The watchdog
   spends the receipt before it presses Enter once. The entire pointer must be visible,
   alone and unchanged. A hidden row, an unknown frame or extra text bars the key.
   A confirmed submit settles the claim for that exact render and launch. If the check
   fails or the submit stays unconfirmed, the other lead gets one notice to inspect the
   pane. Without a mate the spawner receives it, then the owner if there is no spawner.
   An instructions update without a receipt keeps its immediate notice. These notices stay owed
   after a refusal. The first dead notice waits up to `AE_SEND_DEFER_SEC`
   (30 seconds by default) for a free box. Its retries, even after a restart,
   and all brief and instructions notices refuse a busy box immediately.
   A held paste stops automatic attempts.

   After a refusal before a paste, the watchdog checks the input box on each cycle.
   Two consecutive readings of the same tool start must show an empty box and no
   dialog or running turn. Two unknown starts count as the same start. A known start
   and an unknown one cannot pair. The delivery check can prove the box empty
   even when the frame reads `Unknown`. The watchdog then
   records “the box is free again” and resets the failed nudge count.
   An unconfirmed paste still needs proof of a later delivery.

   A death or missing pane hides an unreachable alert. When the seat returns
   with the same or an unknown tool start, the watchdog still checks for a free
   box before it retries. The return alone causes no second call to the owner.

   When an unreachable alert ends, the watchdog resets the failed delivery counts for
   that seat's ordinary nudges, done and wait challenges and notices about its wait
   target. A confirmed delivery to the seat or a new tool start ends the alert. So does
   the seat's own journal record, such as a declaration, memo or message. A record
   about the target alone keeps the waiter's counts. Without a standing unreachable alert, a memo
   preserves the failed delivery counts. A repeated declaration resets the ordinary nudge count
   and preserves the counts for challenges and notices. At the default bound three
   new refusals raise another alert.

   A watchdog restart preserves a partial count of refused ordinary nudges. If the
   count reached the limit and the alert has ended, the next cycle resets the count.
   The watchdog can try again on the following cycle.

10. **Recover pending session ids** — retry codex/gemini/opencode post-launch session capture for slots still marked `pending`.

The watchdog, `ae list` and `ae brief` use the latest successful session launch
as the recovery boundary. Durable watchdog alerts older than `started=` no
longer contribute `attn:dead`, `attn:stale`, `attn:limit` or `attn:throttled`.
The watchdog ignores earlier delivery failures. It keeps declarations,
confirmations and delivered questions. Alerts and failures in
the same second as the launch count toward the new session. If `started=` is
missing, the newest `launch_time.main` or `launch_time.worker.*` sets the boundary.
Without either clock, the readers use the full journal. The dead latch ignores
this boundary (branch 1).

### When every lead is dead

The session's watchdog starts a 15-minute clock when every lead has dropped
to a shell or lost its pane. A solo session has one lead. A lead pair has
two, even with live workers. The clock counts awake time. The watchdog
requires fresh proof on each pass. A failed pane listing, an unknown reading
of a lead's shell or an automatic move of a lead resets the wait. The wake
settle holds the row. A restarted watchdog starts the wait again.

At the deadline the watchdog writes one chat row with the session, the leads
and a command for the main seat. A shell permits `ae @<session> relaunch <agent>`.
A missing main pane needs `ae stop <session>` then `ae <session>`.
The running orchestrator gets the row when its role is proven. You can answer
there to authorize a stop and resume. Otherwise the affected session gets
the row locally. The watchdog retries a failed write on a later pass.

The affected session's journal holds the receipt `dead-owner-notice` until
either lead's death episode ends. A crash between the row and its receipt
can repeat the row. A login report can name the same seat first. The later
row reminds you that the session still has no working lead. If you quit the
tool by hand and leave the session open, the same rule applies. A session
without a live watchdog sends no row. The orchestrator's own recovery uses
its separate rules.

## First done challenge

The first challenge of a `done` episode is due six `idle_nudge_secs` periods after the declaration
(`watchdog::FIRST_DONE_CADENCES`): 30 minutes at the default 300 s, one hour at 600 s. There is no
cap and no key of its own. In one week the watchdog asked 394 times, and 392 answers were `done`
again. In a replay of that week, 148 of 376 first-question episodes (39 %) ended within 30 minutes
of the `done`: 124 (33 %) from outside, by a peer's ask or review or by a retirement, and 24 by the
seat's own record. This is an estimate, because the early question itself may have caused some of
those records. The cost: at the default the first question is due 25 minutes later than before, so
a premature `done` is found later. A busy seat can delay the delivery further.

An unchanged seat with completed requests can satisfy the first challenge without a paste.
A held confirmation keeps the declaration's anchor, so the next credit can follow in the next cycle.
A real answer starts a new period. A failed delivery leaves the challenge due in the
next cycle. An unanswered challenge lapses after one period. A repeated `done` before the first
challenge does not move the start. Waits start at one period. The daemon and `ae list` read the same
fold, so at the default settings the list cell stays `finished (unconfirmed 0/2)` during the 30 minutes:
the seat declared `done` and no proof is credited yet. The second number is `done_confirmations`;
zero in either setting confirms at once and shows plain `finished`. The cell does not show when the challenge comes.

## Unchanged proofs (#225)

A challenge whose answer is already known costs a turn and adds nothing: over the aedev journal
60 % of wait challenges came with no record since the seat's last declaration, and 28 % with
information only. The watchdog therefore usually asks only when something CHANGED since the seat's
last proof (its newest own declaration of the tracked state, credited or proactive), and every skip
still leaves a journal record. A wait gets its question once
`(OWN_WORK_AGE_CAP − 1)` cadences have passed since its proof, unless its target still qualifies
for a hold.

- **Journal half** — `watchdog::done_progress_proof` / `wait_progress_proof`, the same folds as
  `done_progress` / `wait_progress`, return a `ProofQuiet`: the proof, whether an ACTIONABLE record
  followed it (information and the watchdog's own records do not), and the settle point — the
  newest of the proof and any information after it. Information also keeps a wait's earned
  two-cadence spacing.
- **Pane half** — `watchdog_daemon::proof_frame_step`, daemon memory. One interval after the settle
  point (moved also by the watchdog's own newest painting delivery) the first non-Busy capture is
  the baseline; a later hash off it, or a Busy frame past the settle window, is motion, and motion
  STICKS until a new proof, a new incarnation or a restart. Information retakes the baseline but
  never forgets motion: while a frame that already had a clean baseline for this proof waits for
  the retaken one, it reads `Resettling`, which still proves it unchanged (#315), so one
  information record does not end a hold. A failed capture, a restart or a FIRST missing baseline
  (none taken yet for this proof) never proves the frame unchanged.
- **Waits** — a due wait challenge is HELD while both halves say unchanged and the proof is younger
  than `watchdog::quiet_ceiling` = `(OWN_WORK_AGE_CAP − 1) × idle_nudge_secs` (900 s at the
  default), measured from the proof and renewed only by a new proof. That lands the held challenge
  one cadence before the `waiting-agent` ceiling, so a healthy unchanged wait never reads `blocked`
  and a hung seat still meets a challenge, lapses and spends the nudge budget as before. Overflow
  falls back to one cadence.
- **Done** — a seat must have received at least one ask, review or assignment since the last
  retirement of its slot. If the journal is complete and the request ledger shows that all such
  requests have closed, the daemon can credit each due confirmation while both halves say
  unchanged. It writes one `done-held` row per credit instead of asking the seat. A missing request
  id, an open request, a missing baseline or unreadable evidence keeps the first question.
  With a complete journal but no request evidence, the last confirmation can still be held
  after a real answer.
  The fold checks the launch, the next `confirmation n/m` slot and the absence of an outstanding
  challenge. The row paints nothing and never counts as a delivery for `last_watchdog_delivery`.
- **Target hold** — a due `waiting-agent` challenge is also HELD while its seat's direct `--on` target
  works and moves (#225). `wait_on::held_on` names the target: the seat's current typed
  `waiting-agent` names a live seat of this session (bare or `<session>:<agent>`) that holds
  `working`; `@session`, `<other>:<agent>`, an untyped wait, an absent seat and a target in any other
  state never qualify, so a chain through a waiting seat surfaces as before. The target's motion is
  what the watchdog already trusts for it (`watchdog_daemon::target_motion`): its own newest record,
  its pane's carried motion (`PaneState::last_hash_change`, a Busy frame or a changed hash) and a live
  own task within its lease, read for every seat BEFORE any pane is accounted. The hold
  (`watchdog_daemon::target_held`) lasts while the newest motion is younger than `quiet_ceiling` and
  the wait is younger than `watchdog::wait_hold_cap` = the top rung's spacing, 8 cadences (2400 s at
  the default), measured from the proof and never renewed by the target's motion. It never starts
  once the episode's failed attempts reached `undelivered_max`; once an episode is target-held the
  unchanged hold no longer applies; a target hold that a challenge closed never reopens in that
  episode. So every end of a target hold pastes the challenge in the same cycle.
- **`wait-held`** — each hold is journaled once per reason and proof episode, never per cycle
  (actor `watchdog`, target the seat, ref the launch witness, summary `<state> held: unchanged` or
  `waiting-agent held: target on <agent>`, written by `watchdog::wait_held_summary` and read only
  through `Event::wait_held`, fuzzed in `events_parse`). An episode first held unchanged records once
  more when its target hold starts. The wait fold reads it as `WaitReading::held`, a `HoldWitness`:
  the strongest reason since the proof, and whether no `wait-challenge` record of this wait (an
  `[unconfirmed]` attempt included) follows the newest one. A newer own declaration, a reset or an
  inbound `retire` of the seat clears it. It is never a proof, attempt, news, transition or painting
  delivery.
- **Top rung after a target hold** — the watchdog and `ae list` use `watchdog::promoted_rung`
  to read the `waiting-agent` ceiling on rung 3 while the target hold stands. The seat keeps that
  rung when the hold ends, including at the cap, until the first question lapses one cadence
  after delivery. A failed delivery restores the seat's own rung on release. A new declaration
  clears the witness. The top ceiling still applies throughout (9 cadences, 2700 s by default,
  or 7200 s while the direct target holds a current `working` declaration). The daemon counts
  the hold it books this cycle. The list needs the journaled witness and can lag by one cycle.
- `ae list` needs no other change: its cells already read a due challenge as unconfirmed.

## Quiet states and how they're invalidated

`watchdog::quiet_reason` returns an agent's current quiet state (`done` / `waiting-user` / `waiting-agent` / `blocked`), or none. It reads the *latest relevant event* for the agent: a `state` declaration (or a `mark-done`/`done` event, mapped to `done`) stays current until a newer record ends it or a challenge footprint disqualifies it. ONE table, `watchdog::ends_quiet`, says which records are news against it. The seat's own re-declaration and the human's chat-bridge message (`telegram:`/`discord:` actors) end every quiet state. A reply to one of the seat's OWN asks or reviews (matched by `ref`) also ends `waiting-agent`. Any other ACTIONABLE record that is neither of the worker birth family (`worker-birth`, `worker-fact`) nor the watchdog's — the seat's own ask, review, spawn or accept, a peer's ask, review or reply, any action the table does not know — ends `done` alone: a wait outlives its own chasing and its peers' traffic. INFORMATION ends nothing (#225, F576; `watchdog::is_informational`, read only through this table and the two proof folds): a `send` addressed to the seat, and the seat's own `send`, `memo`, `reply`, `retire`, `cancel` or `desk` (a board update). A done seat that answers a status message or retires its workers therefore stays done and is not re-challenged; work that needs the receiver to act and answer goes as an `ask`, which the generated guidance says. Residual: a seat that takes new work from a `send` without declaring `working` keeps reading `done`. No watchdog record is news: alerts, `human-prompt`, the quota advisory and checkpoint (and their drops), and the orchestrator's overview prompt, booked as its own `sweep-nudge` action so a changed overview no longer lapses a provisional `done` (#145). Its challenge footprints still decide currency inside an episode (`watchdog::declaration_current`): a matching challenge or abandonment preserves its own episode, the idle `nudge` is the lapse mark of `done`, a crossed challenge disqualifies any declaration, and for `waiting-user` every challenge and abandoned challenge does. The folds read a challenge summary through ONE grammar, `watchdog::challenge_named`, fuzzed as `challenge_summary`. A challenge the send helper refuses BEFORE its paste is journaled as an `[unconfirmed]` attempt of that same challenge with `; refused pre-paste: <why>` appended, so both folds count it toward `undelivered_max` and the one unreachable alert fires (#148). Named residuals: an `AE_SENDER_OVERRIDE` can journal a bridge actor; a pane-less sender journals `human`, which is not human evidence; a `relay`'s chat ask is journaled as `console:local` in its target's ledger; sweep records an older core wrote as `nudge` still lapse a `done` for one cycle.

**A `--on` target's move is told once.** `wait_on::moved` (one pure fold, shared with `ae list`) replays the journal over a same-session `waiting-agent --on B` wait: B declaring `done` or `blocked` from a different state, or being retired while active, is one transition; B's own later chatter never re-arms it, a peer's inbound record that `ends_quiet` counts does, and a wait begun after the move does not see it. If B receives a later ask, review or assignment and then declares `working`, the daemon drops the old reminder and keeps the ordinal for the next move. The daemon books ordinal N as the watchdog record `target-moved` (`ref` N) and pastes the nudge through the send helper; the paste is owed while N exceeds the highest booked ordinal and the attempt count stays under `undelivered_max`, so a restart re-derives the same state from the journal and never tells twice. A due wait challenge yields only when a move paste is actually attempted. The nudge quotes B's reason through `seatpack::neutralise`, clipped to 200 cells, and ends no declaration. Named residuals: a target that never had a live pane before its `done` shows only its retire; a replaced agent of the same name; cross-session targets; a move booked before the waiter restarted is not re-told; a crash between the paste and the helper's journal append can repeat the nudge once after a restart.

**`done` is event-only.** Pane hash changes, terminal resizes, scrollback churn — none of these revive a done agent. That hash is taken over the pane view with the watchdog's OWN deliveries removed — `watchdog::quiet_filter` strips every shape the nudge generators emit, from the raw one-line form to the rendered block, so a delivered nudge is never read as pane motion. The historical "pane churn after done = agent kept working" heuristic was too noisy and was removed. Trade-off: silent work after `done` (output without ae helpers) is invisible to the watchdog. Acceptable — ae already requires helper discipline; a resuming agent should emit an ae event.

**Wait backoff and host sleep.** The spacing backs off (#225, I14, `watchdog::wait_reading`): each CREDITED proof — a same-state declaration answering a delivered challenge, or the re-arming Nth one — naming the same `--on` target as the proof before it climbs one rung, capped at 3; news (any relevant non-watchdog, non-informational record, own or addressed, that leaves the wait standing), an uncredited re-declaration or a changed target returns it to rung 0. Information and a changed reason text keep the rung. The rung sets both clocks of an unchanged wait, at the default 300 s cadence:

| Rung | Next challenge (`wait_rung_spacing`) | `waiting-agent` ceiling (`waiting_agent_ceiling_secs`) | Ceiling while the direct target works (`waiting_agent_ceiling_for`) |
|---|---|---|---|
| 0 | 1 cadence, 300 s | 4 cadences, 1200 s | 3600 s |
| 1 | 2 cadences, 600 s | 4 cadences, 1200 s | 3600 s |
| 2 | 4 cadences, 1200 s | 5 cadences, 1500 s | 4500 s |
| 3 (cap) | 8 cadences, 2400 s | 9 cadences, 2700 s | 7200 s |

A wait whose chain ends in another session has no ceiling (`wait_on::ends_elsewhere`), with one exception: a seat that waits DIRECTLY on the role word `@orchestrator` escalates at its ordinary ceiling, so an unanswered question reaches the human. A seat that waits on that seat keeps the exemption, so one question raises one alarm. A wait on the holder by its session name (`@boss`) is an ordinary session wait.

The orchestrator learns of such a wait from its own fleet read (`cycle_observe::pulse_items`), never from a paste. A seat of the lead pair (`main`, or `worker.0` in a `lead-pair` layout, read from the slot and layout of the same session record) whose CURRENT declaration waits on `@orchestrator` gives the change pulse one item, `needs-orchestrator`, fresh and past its ceiling alike, keyed by the digest of its whole question. Its change line names the seat only: `<session>:<agent> needs an orchestrator ruling: run ae brief <session>`, and `<session>:<agent> orchestrator wait changed or ended` when it leaves the set; the whole question is read in `ae brief`, and past the ceiling NEEDS YOU still shows the aged question whole. A current role wait of any other seat gives the ordinary `ceiling` item, and only past its ceiling; a superseded declaration gives no wait item, and an inexact card keeps the existing carry rules. A degraded session card (any duplicated meta key, `layout` included) keeps its whole-card carry: it gives no new item, and the standing line leaves its seats out. While such waits stand, every overview body carries `waiting on you: <session>:<agent> <age>, ...` (at most five, then `and <n> more`) after the relay line and before the stale-topic section, outside the semantic hash, so it never makes a turn due; an automatic reseat continuation that joins no overview carries that line alone, once. With `sweep_sec = 0` or a failed overview checkpoint there is no usable overview reading: neither the pulse nor a continuation names the wait, and the ceiling still escalates it.

A report to the orchestrator (`send ae/orchestrator '<text>'` from a seat of the lead pair) is an event-only `send` row in the reporter's own journal. The same fleet read gives each such row of the last 24 hours its own `report` item (`tracked::reports_in_window` over `tracked::report_rows`), keyed by session, seat and the fixed-shape `report-` id; its change line names ids only, `<session>:<agent> reported <id>: run ae brief <session>`, and the item leaves without a line. A told report item stays told while its row stands in the journal, also after the 24 hours (`pulse::kept_reports`), so an aged report never makes a turn; the end of its session retires it silently. The report text never enters a watchdog turn, the overview or its semantic hash: only `ae brief` reads it, capped, from the session's own `messages/`.

Overflow falls back to the base cadence; `idle_nudge_secs = 0` tracks no episode, so the rung is 0. The ceiling still runs from the newest declaration, so a backed-off wait has one cadence after its challenge to answer before it reads `blocked`. The challenge is one line — `Wait check: <state>[ on <target>], <age>m, confirmation <n>/<m>.`, the proof owed and the invitation — opened by `NUDGE_WAIT_OPEN` where a nudge has its sentence, so the footprint filter strips it; it quotes the session goal only when `watchdog::wait_goal_owed` says the seat has not seen it since the goal last changed (the first challenge of a launch, then only after a `goal` record; an unconfirmed paste is not seen).

**Host sleep (I15).** Every verdict cycle reads the wall clock and the monotonic clock (`std::time::Instant`: `CLOCK_UPTIME_RAW` on Apple, `CLOCK_MONOTONIC` on Linux; neither advances while the host is suspended). When the wall clock ran at least `3 × interval_secs` further than the monotonic one since the previous cycle, the daemon journals one `host-suspended` record (`watchdog::host_suspended`, before the cycle reads the journal, so the same cycle folds it). `watchdog::Suspensions` reads every such record as a wall span and subtracts the overlap from five clocks: the wait fold's challenge and lapse ages, the `waiting-agent` ceiling age (`watchdog_daemon::declaration_age` and `session::agent_entries` alike), the idle-nudge clock, the orchestrator limit probe clock and the API retry clock; the limit-versus-declaration tie reads both sides awake. Every other clock stays wall-clock, and no record's `ts` changes. A stall advances both clocks and records nothing; a restarted daemon misses a suspension it did not watch, and a declaration made between the previous cycle and the suspension can lose up to one interval of awake age. **Wake settle (#238).** The cycle that detects a suspension may run in a dark wake with no network, so it and the next stable cycle deliver nothing (`watchdog::settle`, `SETTLE_CYCLES` = 2, re-armed by every new suspension). `watchdog_daemon::account_settling` drops every effect `Effect::held_while_settling` names (nudge, done and wait challenges, `done-held`, target move, limit wake, limit probe, sweep prompt, trust answer; a held trust answer that was to name its prompt still names it), and `run` skips API retries, the quota pass, brief retries, session notices, the effort leg and auto reseat; a limit-release quota refresh requested inside the hold stays owed in the carry and runs on the first free cycle, cleared only after that refresh returns. Each counter is booked only when its delivery is applied, so nothing is spent and the first free cycle books the same deliveries again. A dark wake longer than two intervals still delivers on its third cycle.

**`waiting-user` / `waiting-agent` / `blocked` end on the human's input in the pane.** These states mean the agent is parked, but the unblocking input often arrives as the human typing *directly in the pane* — which produces no `events.jsonl` entry. The daemon reads the tmux clients once per cycle (`transport::observe_clients`, the send gate's own read) and keeps, per pane, the newest input of any client viewing it, keyed by the seat's identity so a reused pane id never inherits another seat's memory, and held across a detach; a failed read changes nothing. A wait ends when that input is STRICTLY newer than both the declaration and the watchdog's newest delivery to the seat that may have painted the pane — an idle or sweep nudge, a challenge, a quota advisory or checkpoint ask, unconfirmed ones included, never one refused before its paste (`watchdog::last_watchdog_delivery`, judged by `watchdog::human_input_ends_wait`). The delivery bound is what caps a stray input at one extra nudge: the nudge it lets through re-arms the hold. That nudge names the ended wait — the state, the age of the input and the fact that a client viewing the pane gave input, never that the human answered — in its text and in its journal summary (`watchdog_daemon::nudge_words`), so a seat whose wait still holds can re-declare it instead of reading the nudge as an unexplained lapse. Pane output, repaint and resize end no wait, and `done` never ends on input. Named residuals: stray client input — a click, a scroll, a status-line click or a window switch onto the pane — ends a wait early; a `waiting-user` outlives a seat that resumes work without re-declaring; the memory is lost on a daemon restart; input followed by a detach between two polls is never seen; `ae list` cannot see client activity. `waiting-agent` is the one quiet state with a CEILING: past `idle_nudge_secs * OWN_WORK_AGE_CAP` nudge periods (three times that, capped at 7200 s but never shortened, while its direct target holds a current `working` declaration) the seat reads as `blocked` — attention marker always; the human's input still ends the hold, and the nudge budget resumes only when `idle_nudge_secs > 0` and no active wait episode owns the next delivery (then the challenge is the one order). At `idle_nudge_secs = 0` the base ceiling falls back to the documented default cadence (1200 s) instead of the vacuous `0 * 4`, and the working-target extension applies to that base (3600 s): the deferral is about not nudging, and the marker must survive the knob that suppresses the nudge, or a quiet state that never claims the human becomes a silent stall.

Concretely:

- Agent emits `state blocked "Codex review blocks merge; lead unblocks req-Z. I ran local tests and recorded failures in .local/review.md."` → state event in `events.jsonl`.
- The watchdog skips it each cycle while nothing ends it (step 3 fires).
- Human types unblock info in the pane → a client viewing the pane reports input newer than the declaration and the watchdog's last delivery → the wait ends → normal state machine resumes; if the agent then hangs, it gets nudged.
- Another agent's message, or the agent's own sends and memos, leave it standing; the human's chat-bridge message, the agent's re-declaration and — for `waiting-agent` — a reply to one of its own asks end it.

### Bounded quiet period: `working --until`

A seat that waits on its own running job declares `state working --until <duration> '<reason>'`, at most 4h (`90m`, `4h`, `1h30m`; minutes and hours only, no seconds). The reason names your job and its log or exit file. The `state` record carries the absolute deadline as the lenient `quiet_until` member; an older core reads the same record as a plain `working` declaration. The helper answers `Marked <agent> working until <HH:MMZ>: <reason>`, and a bare `state` read adds `, quiet until <deadline>` inside its parenthesis while that declaration is the newest; a plain declaration keeps both old lines. The one wake at the bound runs even when idle nudges are off (`idle_nudge_secs = 0`).

- **One fold.** `watchdog::quietbound::quiet_bound` reads the seat's newest own declaration (bare `done` included). It is the bound when it is `working` with an accepted deadline (later than `ts`, at most 4h after it) and no `retire` of the seat (addressed to it, or naming its slot with no session key at all, which is the retire writer's own shape), `spawn` addressed to it or start record of the seat (`conversation-*`) follows: a start ends the process that the job ran under. Sends, asks, memos, pane output and turns leave it standing. The receipt is the first `quiet-expired` record that the `watchdog` actor routed to the seat after the declaration in append order; a record by any other actor spends nothing. Identity is that position, never a timestamp. A writer that acts on an earlier read compares the whole witness instead: the declaration's position, `ts`, deadline and reason, and for a release also the receipt position, ref and summary.
- **Before the bound** the seat's routine idle nudge is withheld, on a measured Idle frame and on the legacy path alike. Motion and turn clocks, every verdict, alert and transient notification stay as the accounting booked them.
- **At the bound** the first cycle books the `quiet-expired` receipt under every verdict, stamped with the cycle's wall time, after it reads the fold again under the journal lock and finds the same witness. It takes that cycle's nudge slot. A clear pane then gets one guarded `quiet-wake` delivery with `AE_SEND_DEFER_SEC=0`, also when `idle_nudge_secs = 0` turns idle nudges off and on a sweep-enabled orchestrator main. A held seat keeps its ordinary handling, and the receipt summary ends `; not pasted: <condition>` (`dead pane`, `pane missing`, `human-only prompt`, `usage limit`, `throttled`, `capture failed`, `busy`) and spends the wake. A helper refusal spends it too; nothing retries. A refusal before the paste (for example a pane that died after the capture) is journaled as the wake's unconfirmed `quiet-wake` record with `; refused pre-paste: <reason>`, which paints nothing. A delivered wake makes the nudge budget whole again, and on a measured Idle frame it restarts the idle clock, so the next ordinary nudge comes a whole cadence later. The legacy path for an unmeasured frame judges pane motion and the seat's own records, which a wake does not change, so it resumes on its own clocks.
- **Wake settle.** The receipt still lands while the settle holds deliveries. Only the daemon that appended it releases the held paste, on the first free cycle, after a fresh read proves the same witness and receipt. The release judges the seat as it is then: a condition that holds it writes one routed `quiet-wake-held` record (`; not pasted at release: <condition>`) and spends the wake. Either way the release takes that cycle's nudge slot. A newer declaration or a restart drops the paste. The receipt is durable before the paste, so a crash between them loses the paste and never repeats it.
- **Footprint.** The wake is one line of at most 120 reason characters, control characters flattened, so a hand-edited reason cannot widen it. `quiet_filter` strips it alone or behind the watchdog envelope, and strips the bounded echo `Marked <agent> working until HH:MMZ:`; prose with the same opener stays. A delivered or unconfirmed `quiet-wake` paints for `last_watchdog_delivery`; a refused one, the `quiet-expired` receipt and a `quiet-wake-held` record paint nothing.

Owners: `src/l2_model/state.rs` (grammar, writer, success and read lines), `src/l2_model/events.rs` (`quiet_until` reader), `src/l2_model/watchdog/quietbound.rs` (fold, witness, receipt and wake words), `src/l4_orchestration/watchdog_daemon/quietwake.rs` (nudge hold, receipt, wake, re-arm and settle carry).

### `done` dual-emit

`state done` (and its `mark-done` alias) emit both a `state ref=done` event and an `action=done` event; the watchdog reads either, so a watchdog process started before the `state` helper still recognizes completions.

## Throttle detection

Tool-specific patterns inside the watchdog body, split into the two classes: **transient** throttling (upstream recovers on its own) and the vendor's **usage limit** (persists until a window reset or a re-login). One classifier reads both, and a usage-limit phrase wins when both appear. Narrow phrases only — false positives compound badly.

Both classes require the tool's marker at column zero and a measured phrase after the spaces
or no-break spaces. A transcript quote does not count (#189, #193). The watchdog reads up
from the last non-blank row (Claude 20 rows, Codex 16, agy 12).

For a transient Claude error with the input box visible, the watchdog checks only the last
message above the box. It skips blank rows and Claude's notices beside the box,
including the effort, a pending update and the weekly usage warning.
It joins consecutive lines indented by two spaces before it checks the phrase.
At 40 columns, the code in `Request rejected (429)` can start the next line.
A later message, answer, completion, interruption or running turn clears the error.
A draft leaves the error visible and prevents automatic input.

The watchdog counts a 429, a 503, an overload or a connection failure as transient. It ignores a 500.

| Tool | Error row | Heads |
|---|---|---|
| `claude` | `∷`, `⏺`, `●` | `API Error: Server is temporarily limiting requests`, `API Error: Request rejected (429)`, `API Error: Repeated 529 Overloaded errors`, `API Error: 503 Service Unavailable`, `API Error: Overloaded`, `API Error: Can not reach the API server`, `API Error: Connection to the API was lost (ECONNRESET)`, `API Error: 529 Overloaded`, `API Error: Can't reach the API server`, `API Error: Connection refused`, `API Error: Connection dropped`, `API Error: Connection lost mid-response` |
| `codex` | `■` | `rate limit exceeded`, `exceeded retry limit, last status: 429 Too Many Requests` (and `503 Service Unavailable`), `unexpected status 429 Too Many Requests` (and `503 Service Unavailable`), `Selected model is at capacity`, `Rate limit exceeded`, `RateLimitError`, `ratelimit_exceeded` |
| `gemini`, `opencode`, others | *(none measured; opencode draws its error box like its user box)* | *(none)* |

Usage-limit phrases:

| Tool | Notice row | Patterns |
|---|---|---|
| `claude` | `  ⎿` | `You've hit your`, `You've reached your`, `You're out of usage credits`, `Your org is out of usage`, `usage limit reached` |
| `codex` | `■` | `You’ve hit your usage limit` (U+2019, as 0.156.1 draws it), `You've hit your usage limit`, `You've reached your usage limit`, `Usage limit reached. You've reached your usage limit`, `Quota exceeded. Check your plan` |
| `agy` | `⚠ ` (the glyph and one ASCII space, column 0) | `Individual quota reached` (agy 1.5.0; the head only, the rest of the sentence is server text). Its `Resets in <duration>` is relative and never read as an instant, so the reset is unknown. Credits, voice and retry lines are not limit rows |
| `gemini`, `opencode`, others | *(none measured)* | *(none)* |

When a transient row is detected:

1. Skip the nudge. Reset nudge counter (so a previously stale agent's count doesn't carry over).
2. First detection of a streak → emit `throttled` event.
3. After `THROTTLE_ALERT_CYCLES` consecutive throttled cycles → emit `alert` event + tmux banner. Once.
4. When the row no longer matches → emit `throttle-cleared` event, reset streak.

**Continuing after a connection error (#350).** For every live Claude or Codex seat,
including a waiting worker or the orchestrator, the watchdog checks the last turn.
Only a known error at its end qualifies. A later turn, a usage limit, an expired
login or a content refusal cannot start a retry. The watchdog skips seats that
are moving, stopped or retired.

The watchdog records the first sighting as `api-stall`. If it sees the same error
again after 120 awake seconds, it can send one new instruction. The instruction
asks the seat to check what already happened, including outside effects, before
it continues. The watchdog never repeats the original message or command.
It checks the launch, the tool, the error and the input box before the paste.
It checks the exact text before each Enter. A draft, voice input, a dialog or
a running turn prevents input.

The watchdog reserves each attempt in the journal as `api-attempt` before it
calls the send helper. At most one seat per session gets a retry in each cycle.
Each seat gets at most three attempts in six awake hours, at least 20 awake
minutes apart, across tool and watchdog restarts. The watchdog can try again
after a refusal before input. A new error below the echo of a confirmed
`api-retry` also permits another attempt. The echo must include the same
12-digit hexadecimal reference. If the watchdog sees a running turn after
the attempt, it records `api-turn-seen`. A Claude spinner or retry above
a draft counts here, as it does for the orchestrator's idle watch.
A later error then qualifies even if the echo has scrolled away.
An unreadable screen leaves the stall unchanged.
Without proof of what happened, the watchdog withholds another attempt.

The watchdog records one `api-stall-notice` when the seat exhausts its attempts,
input is uncertain or the box is still held 30 awake minutes after the first
sighting. The notice names the session, seat and pane. The agent that started
a worker gets its notice. If that agent has no seat, the local leads get it.
For a lead or colead, the watchdog tells the other lead, the orchestrator and
the owner's chat. For the orchestrator, it tells the owner's chat and the
reachable main leads of the other sessions. A running turn after the notice
ends that stall. The seat keeps its six-hour budget.

When a usage-limit phrase is detected:

1. Skip the nudge, the same way. Enter the per-pane limit latch.
2. First detection of an episode → emit exactly one `limit` event and one Notify naming the seat,
   both quoting the vendor's cell (it carries the reset time). The event reads as `attn:limit`
   (rank 3, exactly `blocked`'s) on `ae list` and in the digest, and draws the
   existing NeedsYou mark with the word `limit` on the pane border.
   If the write fails, the watchdog still shows the notice once and keeps the latch.
   Each cycle retries only the journal row while the limit stands.
   After a watchdog restart, the existing row still counts. After a new session start,
   a standing limit gets a new row because `ae list` ignores older alerts.
   For a vendor account or billing block, a restarted watchdog compares the refusal
   with the seat's latest `limit` summary. Changed words get one new `limit` row.
   For matching words, the watchdog skips the block write only if the seat's newest
   `vendorblock-written` after that row names the current scope. A missing receipt
   leaves the write due, even if the watchdog already recorded the limit.
3. Every later matching cycle keeps the verdict silently.
   A FAILED pane read is not a release: the latch holds and the verdict stays `limit` until a
   capture SUCCEEDS and lacks the notice (the same absence-of-evidence rule the dead latch follows).
4. When a cycle judges the pane and the phrase is gone (a dead pane never reaches this branch —
   it returns at step 1 of the branch order), the latch releases with one `alert-cleared`, and the
   sweep runs ONE immediate quota pass for the seat's client scope — the same refresh the cadence's
   due path calls, invoked directly and at most once per release, never through the due counter, so
   the cadence keeps its own schedule. A re-login that restores headroom is therefore visible on the
   next `ae list` instead of after `quota_every_secs`. The pass runs even when the cadence is
   disabled (`quota_every_secs = 0`); `quota = off` runs none.
   If the limit ended while the watchdog was down, the first clear read releases the
   open episode in the journal. A human-only prompt on the sweep seat defers this release.
   A newer turn below the limit row releases the latch too: a Claude turn row under the cell,
   or a Codex echo and then its answer. An echo alone, the output of a slash command, a limit
   footer or menu, or an unreadable Claude box keeps the mark. A later limit row sets it again.

A return to plain throttling after a limit episode emits a fresh `throttled` event: the limit
episode ends the transient streak.

**Who hears about a usage limit.** For a proven reset time the watchdog records `limit-reset`
for the seat, and `limit_reset_of` reads it for every process. The time comes from the seat's
quota reading, else from the clock on the limit row when it lies within the window plus ten
minutes, or within seven days and ten minutes when the row names no window. A Codex clock without
a date is a time of the day of the first sight, and names no time once that moment is past.
The owner gets one chat line per account pool, window and reset time of a session, on the route of
the login line. It names the seats, the client, the window and the time, and says which client
continues by itself, whom ae wakes and for whom the owner must act. ae promises a wake only when
the quota reading names the time and auto reseat will not move the seat. A line sent without a
time is not repeated for that limit, and a later window gets its own line.

The owner hears one voice. The limit line leaves a seat out once the automatic move wrote its own
line about that episode, or once an unconfirmed probe of the orchestrator was told after the first
sight of that limit. While the move judges a seat, the limit line waits for that line at most two
minutes after the first sight. A hold that the move only journals is no line. A later line of the
move still goes out. The limit line also waits while the orchestrator's probe is due or running,
until two minutes after the due time or the try.

A seat with an open request to a limited seat gets one `limit-waiting` turn per pool and window,
with the request ids. A seat that is limited itself gets it after its own reset, if the other seat
still stands, and it gets no quota advisory and no checkpoint ask. The turn waits as the line does,
and no turn goes out about a seat that the move has moved meanwhile. An account block gets no line
here: it has its own.

**An old limit row on the orchestrator.** When a limit holds the overview, only the
orchestrator's own watchdog sends a checked `limit-probe` turn to read `ae brief`.
It needs an idle, empty box with no question, limit menu, move or armed automatic resume.
If a turn starts before the paste, the watchdog withholds the probe. Before each Enter
it checks that the box holds only the whole probe. If that check fails, the watchdog
leaves the text in place and tells the owner once in chat which pane to check.
Before the first observed turn of a proven tool start, two awake minutes from that
start suffice, even after a watchdog update. Otherwise the row must stand for an
awake hour without a busy frame. A delivered or unconfirmed probe defers the next
one for six awake hours unless the tool starts again. The journal records each try
with the known start as its reference. After a refusal the watchdog waits at least
20 awake minutes before retrying, with at most three tries in six awake hours.
The first awake hour after a reset belongs to the limit wake alone. A later
reset wake still takes precedence over a probe in the same cycle.

**The limit wake.** A latched seat whose reset has passed gets ONE continuation turn from the
watchdog, without a human or peer. The reset is the seat's OWN spent scope's binding instant,
from the held quota reading (`autoreseat::leg::own_reset`: the latest reset of the fresh full
windows that bind its model family; none under a spend cap or when any of them states no reset),
never the notice's zone text. The latch carries it, because the row goes unknown once it passes.
From `LIMIT_WAKE_GRACE_SECS` (60 s) past it, on a cycle that READ the pane and finds it not busy,
drafted, prompting or mid-move (an unknown frame is woken: the guarded send refuses for itself),
the daemon delivers the nudge with one note naming the reset, as action `limit-wake` with the
reset epoch as its `ref`. The verdict stays `limit` and nothing else about the latch changes: the
release is still the clear capture of step 4. Each reset is woken at most once: a delivered or
unconfirmed wake spends it in the carry and, for a restarted daemon, in the journal; refusals are
bounded by `undelivered_max`; a re-hit wakes only on a NEW reset a fresh reading names. When
Claude Code arms its own resume (the `Continuing automatically at …` footer below its box) the
vendor owns that reset and ae never wakes it; a footer read gone BEFORE the reset is a cancel and
hands it back. Unknown reset, no wake. Residuals: a restart between the reset and the wake loses
that wake; tools with no quota parser never wake.

On the first throttle event only, the watchdog may append the worst row from its last scheduled
quota observation — never when quota-unaware, where there is no scheduled observation to read
from. The source must exactly match the seat's recorded config-home mode/base; Codex
also requires the recorded rollout id. Missing or legacy identity, another rollout, and expired or
silent rows leave the existing throttle event unchanged. This lookup uses the uncapped observation
and never reads a vendor cache from the throttle path.

The streak state per pane is a small machine:

```mermaid
stateDiagram-v2
    [*] --> NotThrottled
    NotThrottled --> Throttled : pattern matched<br/>emit "throttled"
    Throttled --> Throttled : still matching<br/>streak++
    Throttled --> Alerted : streak == THROTTLE_ALERT_CYCLES<br/>emit "alert" + tmux banner
    Alerted --> Alerted : still matching
    Throttled --> NotThrottled : pattern cleared<br/>emit "throttle-cleared"
    Alerted --> NotThrottled : pattern cleared<br/>emit "throttle-cleared"
```

There is no repeat-alert. Once an agent has been alerted for a streak, it stays in `Alerted` silently until the pattern clears. This is deliberate — paging once per streak is informative; paging every minute would be spam.

## Auto reseat

A seat proven stuck on its vendor usage limit can be moved to another profile
in place — the same move `ae reseat` makes. The decisions are `src/l4_orchestration/autoreseat.rs`'s;
this daemon contributes one step per cycle plus the forecast below. The full
path is [Moving a seat](reseat.md#automatic-reseat).

After the brief retry, the cycle's auto reseat step decides every latched seat
the switch admits, journals each hold and each overdue failure under that
seat's lock, and hands at most ONE due seat to the trigger through the one
exec site — the oldest episode, the slot breaking a tie. A hold is named once
per episode and reason; an attempt still open past 180 s is closed `failed`
with `failed: no outcome recorded`. The trigger re-derives the decision from a
fresh capture, so it may decline what this cycle's read decided; the cycle then
logs `ae: watchdog: auto reseat of <agent> not started this cycle` and the
next cycle asks again. This budget is the step's own, beside the brief-retry
rotation's one delivery per cycle. A limit move closed `refused` or `failed` is
due again 30 minutes later while the seat stays latched, and after its third
closing the step journals one `auto-reseat-held` saying ae gave up and tells the
pair ([Moving a seat](reseat.md#automatic-reseat)).

An attempt in flight holds the limit latch: the shell the move leaves is no
release, so no `alert-cleared` is booked for it, the verdict stays `limit`,
and the dead branch reads that shell as the move, not a death. A daemon that
restarts mid-move restores the latch from the existing `limit` event without repeating it.

At a limit's first sight the Notify gains one forecast line, and only then: the
`limit` record itself is byte-identical. `ae will move <agent> to <to> in
<grace>` names the candidate the chooser ranks first over this cycle's held
quota observation — its name followed by `, derived twin` or `, derived sibling`
when it is derived;
`, target already critical` is appended when that candidate is already
critical; `ae cannot move <agent>: <why>` names each candidate passed over and
why, a lead seat's candidate under the lead floor included
(`reseat.md`, the lead floor). It is a forecast — the legs choose again when
they act — and a seat the switch does not admit gets no line at all.

The same step also judges every eligible seat whose limit latch does not stand
against its own account, over the cycle's held quota observation, for the
HEADROOM path ([Moving a seat](reseat.md#headroom-episodes)): it books the
opener `auto-reseat-headroom` (its `ts` the key, its summary `headroom <pct>%
<window>`) at a crossing and the re-arm `auto-reseat-headroom-cleared` (`ref`
the key) on strict relief, each under the seat's lock, decides a due episode as
above only while its account reads at or past the current threshold (within 5
points below it the episode stays open and moves nothing, #311), and lets its due seats share the one trigger with the limit ones. An
attempt in flight of either kind decides its seat until it ends, so no second
attempt opens beside it, and a refusal or failure under either live key closes
both kinds. An unusable `auto_reseat_at`, `auto_reseat_lead_at` or `auto_reseat_lead_floor` is
journaled once per daemon start, each its own note. Each seat is decided on the threshold that applies to
it (`auto_acts_with` takes `Settings::policy_view` per seat). Both seats in a recorded lead pair
and any other `main` except a proven orchestrator use `auto_reseat_lead_at` when set. A
headroom attempt whose leg finds that threshold turned `off` since the trigger
moves nothing and closes `auto-reseat-held` (`ref` the key) with exactly
`ineligible: held: auto_reseat_at is off (headroom <pct>% <window>)`, naming
`auto_reseat_lead_at` instead for a lead seat whose own row supplied the `off`,
the parentheses quoting the episode's opener summary. A headroom attempt in flight
keeps its shell from reading as a death, and books no limit.

At a resume the same step moves an exhausted seat at once ([A resume on an
exhausted seat](reseat.md#a-resume-on-an-exhausted-seat)). `Cycle::settled` is
re-read every cycle, so a mark written while the daemon runs counts.
`run_quota_cadence` takes one follow-up pass 5 s after it, beside the regular
counter, never through it, and only with a seat in auto reseat's reach. The quota pass drops urgent seats from both recipient
sets before it books anything, and the effort step reads them as limited.

When a readable global config omits `auto_reseat`, only the orchestrator main
may move, and only at a proven usage limit. With `auto_reseat = off` or no
global file, the daemon books no auto-reseat record, takes no seat lock and
runs no leg. The `alert-cleared` rule stays unchanged.

## Delivery of owner notices

The watchdog looks for the orchestrator through `Journal::owner_target` (`watchdog_daemon/ownernotice.rs`).
`owner_seat` proves the role, also for a seat that records the linked spelling of its state home, and
`restore::notice_session_running` proves the running session on its recorded server.
It writes one targetless chat in the proven orchestrator and one `owner-receipt` in
the source session. Without that proof the source chat is its own receipt.
The target checks the same episode key before appending. A lost source receipt
therefore needs only a repair on the next observation. If the destination journal
is busy or unwritable, a standing notice remains due. A move or effort change
that ends here uses the source chat as its fallback.

## Unsent text in a lead's input box

After two consecutive sightings of unsent text in a lead, colead or orchestrator pane,
the watchdog reports the first sighting time once recent typing stops and a local
delivery has failed because of the text. A refusal up to one cycle before that
first sighting counts after the last empty box, seat start, conversation change
or successful delivery. A refusal from another session stays in the sender's journal.

An unreadable box breaks the streak. An empty box, a new seat or a new conversation
arms a new notice, even across a watchdog restart. ae never presses Enter for you.
Teams can omit the seat from a refusal, so its message can lack the input box help.

An unreachable lead, colead or orchestrator gets one owner notice even when the
alert predates this watchdog. The notice names the seat, alert time and visible
cause. It includes no draft. The notice waits while a person types in the box.
With an empty box, the owner hears only about a message whose submission ae
could not confirm. A refused watchdog notice does not count. The previous
attempt decides.
While the same text blocks the seat, a receipted box notice covers the failure.
An unreadable pane can signal a different cause.
An empty box or landed delivery lets a new draft earn its own notice. A local
chat from an older release outside the proven route cannot settle this debt.
A worker's seat alert still asks you in the brief and overview because no peer
gets that alert, but only the lead pair and orchestrator get the phone notice.

## Seat unreachable: refused deliveries (F9)

A peer's delivery that the send gate refuses is journaled as one `delivery-abandoned` record whose summary is `refused: <clause>; <sender words>`. Three refusals of one seat incarnation within ten minutes, on a pane that drew nothing since the first of them, book ONE standing `alert` that claims the human: `seat unreachable — 3 refused deliveries within 10m, <n> since the last delivery that landed; newest: <clause>`. `<n>` is the whole run since the last delivery that landed, and `<clause>` is the run's newest clause.

- **What counts.** Only the clauses `target stayed busy (composer unreadable)`, `target stayed busy (human-only prompt on the pane)` and `target stayed busy (codex service wait)` (`watchdog::reach::REACH_COUNTED`, `DeferHeld::describe()`'s spellings). A human at the pane, an occupied composer, a dictation, a running turn, an interrupt's Escape and an unproven notice never count. The watchdog's own refusals never count; they keep the `undelivered_max` rule. The actor must be in this session: a canonical `actor_session_id` decides by id, a record without one by its session name (absent or empty is a local legacy record), and a present but unusable id, an empty one included, is no session. Cross-session refusals never count; this is a named gap.
- **The incarnation.** The newest `spawn` or conversation start (valid or damaged) addressed to the seat is the cut; a record counts only when it stands after the cut and its second is strictly newer. The current start key `<slot>:<launch>:<pid>` of that conversation start must carry the launch id meta records for the slot now, and the daemon also requires the process table to prove the same start. A spawn cut, a damaged start or another launch id books nothing and stands nothing.
- **Landings end the run and the stand.** `watchdog::reach_landing` is its own set, independent of `events::landed`: a confirmed `send`, `ask`, `review`, `reply` or an `interrupt` with a body, and the watchdog's `nudge`, `sweep-nudge`, `desk-tick`, `done-challenge`, `wait-challenge`, `target-moved`, `quota-advisory`, `quota-checkpoint`, `quiet-wake`, `limit-wake`, `limit-probe`, `api-retry` and `auto-reseat-notice` with a uuid ref. A `limit-probe` or `api-retry` with `outcome=refused` never lands. Only positive proof that the submit reached the seat lands: a row with a structured `unverifiable` member (even an empty one), a `relay`, an `[unconfirmed]` row and a `refused:` row never land. An unverifiable or unconfirmed delivery also never counts as a refusal, even on a hand-edited row that joins the marker to a `refused:` summary. The `; refused pre-paste: ` marker blocks a landing only on the four watchdog actions that write it (`done-challenge`, `wait-challenge`, `target-moved`, `quiet-wake`; `watchdog::reach::PRE_PASTE_ACTIONS`, which `send::refused_before_paste` reads too), so a confirmed peer send that quotes the literal still lands. A landing with `target_launch_id` counts only for that launch; one without a pin only when its second is strictly newer than the cut.
- **Silence.** The watch-pane listing carries `#{window_panes}:#{window_activity}` (one more field in the existing listing, no second tmux call; the tmux 3.4 floor has both). Only a window that holds the seat's pane alone gives an activity second `A`; a shared window or an unreadable value books nothing. Only refusals strictly newer than `A` form the window, so pane output after a refusal removes it, and a tied second is excluded. Three consecutive ones in journal order must span at most 600 s.
- **The witness.** The cycle lists the panes before it reads its journal, so the booking judges only the PREVIOUS cycle's run (`PaneState::reach_witness`, memory only). This cycle's run and the fresh read under the journal lock may only veto: each witnessed row must stand at the same position with the same fields, under the same start key, with nothing standing. A fresh carry only witnesses, so a restarted daemon books on its second cycle at the earliest, and it books nothing while a booked row stands. A dead pane, a standing dead latch and the wake settle book nothing.
- **The read side.** The incumbent alert fold (`session::alerts_since_in`) skips every row with the `seat unreachable` head; the generic classifier still reads it `stale`. `watchdog::reach_stand` reads the booked row: the `watchdog` actor's routed `alert` whose `ref` is the current start key, after the cut and after the newest landing of the current incarnation. While it stands, the seat's reason is projected to `blocked` (a `waiting-user`, `dead` or other higher rank keeps its own reason), which reaches brief, overview, LIVE, `ae list` and the chat needs line. On a complete read the row is also one `blocked` candidate of the observed attention choice (`session::observed_attention`), ranked as the needs-you projection ranks: it beats a `stale` reading, a higher reason keeps its own, and a partial read names no record. So the brief needs line, the overview and desk LIVE lead with the booked summary, as the chat needs line does. The record carries `seat_unreachable`, so the brief seat need leads with the booked words even under a higher-ranked `waiting-user` declaration, whose question follows them; the observed reason stays `blocked` and the combined reason keeps `waiting-user`. A landing, a new conversation start, a launch id change, a retire (the roster drops the seat) and an ended journal end it. The seat's own activity, an incumbent `alert` and every incumbent clear leave it standing. The orchestrator main's sweep rule (`not sweeping`, `stale`) is unchanged and stands beside it.

Named gaps: cross-session refusals never count; a seat in a shared or unstamped window never books; between a reseat's meta rewrite with the same launch id and its new `_run` conversation record, a reader can still show the old alert (the daemon books nothing in that interval, because the process table proves another start).

Owners: `src/l2_model/watchdog/reach.rs` (counted clauses, cut, landing set, run, window, stand and summary), `src/l2_model/tmux.rs` (`WindowActivity`), `src/l4_orchestration/watchdog_daemon/reach.rs` (witness, admission and locked booking), `src/l3_services/session.rs` (projection), `src/l5_ui/console/needs.rs` (chat attribution).

## Human-only prompts

`watchdog::human_prompt_class` reads the seat's pane and recorded tool binary. The tool
adapter supplies the dialog evidence. Unknown binary names have no measured signature.

| Harness | Measured hold |
|---|---|
| Claude | Bypass Permissions consent, external CLAUDE.md imports, Autocompact, repository and folder trust, including the home-folder block and permission, settings, hook and MCP warnings |
| Codex | Folder and repository trust, login method chooser and Warnings panel |
| Agy | Folder trust and login method chooser |
| Muse | Workspace trust |
| Grok | Browser approval for login, folder trust, permission requests and questions from the model |
| OpenCode | Permission requests and questions from the model |

During a turn, OpenCode 2.6.7 draws a heading on a rail below any quoted input box.
Grok Build 1.0.122 draws the key hints on its last non-blank row.
The watchdog names each question once, even when a person moves the focus or types an answer.
Only a person may answer these questions or close them.

Grok centres its folder question in the pane and cuts the question at the right edge.
The watchdog reads the whole screen for the question followed by both choice rows.
A visible input box identifies quoted text. Only a person answers, even with `auto_trust` on.

The Autocompact capture in `tests/fixtures/claude-autocompact-question/` shows Claude Code
2.1.358 at 80 columns. Other widths are unmeasured. The Bypass Permissions captures in
`tests/fixtures/claude-bypass-consent/` cover 39 to 120 columns. The import question in
`tests/fixtures/claude-imports/` can appear when a worker starts below the checkout root.
Escape disables the imports for the project. Even an interrupt leaves the choice to the owner.
If any of these questions replaces folder trust after Enter, ae records the trust answer and stops.
When either consent blocks a brief, `ae spawn` and the brief retry name it.
On a short pane, ae checks the title in recent history when the choices and key hint remain visible.
The hint alone cannot identify the question.

The other startup fixtures and their provenance live in `tests/fixtures/dialogseat/`. The
Claude settings signature requires the ruled title, the stable trust paragraphs, the
selected choice and the final key hint. The classifier can use the watchdog's short
history to read a clipped title. The delivery gate reads that history when the visible
footer matches but the screen does not contain a complete dialog.

Launch and resume sample the roster before reporting success or attaching. They name
the seat, dialog kind, action and any warnings. An attached launch prints the line before
tmux redraws the terminal. The dialog stays visible in its seat after the redraw. The
watchdog names a held seat through its existing human-prompt verdict, including dialogs
that draw after the launch's eight samples. A delivery to a seat at trust or login refuses
at its guarded pane check before typing. Claude's warning summaries carry the vendor
warning text and permission count. Grok's browser code stays in its pane.

With `auto_trust` on, the last check at launch or resume can answer a measured trust question
unless ae already tried to answer it for that seat. With the watchdog enabled, ae records
each question it reports as a `human-prompt` before it attaches or returns. If the write
fails, ae names the seat on stderr and continues. The first clear read ends the mark.
The 300 s below start at the first record. The watchdog still sends its own notice.

By default, the watchdog names a question on an ordinary seat at its second consecutive
successful read, also when it replaces another
without a clear read; an unread capture keeps the count. A naming is a `human-prompt` record with its `Notify`
line. `auto_trust` may answer a trust question at first read; it is named only if no answer lands. A question seen
by only one successful read is not named. Until a successful clear read, in the same watchdog run and tool start,
a named question that returns directly after that one is not named again, and after a naming a later question gets
the prompt verdict on each successful read. Dead, unreachable, quiet, limit and throttle rank above that verdict;
when not quiet, limit and throttle also pause the count. An ordinary seat's Claude trust question redrawn at
another width keeps its naming while ae matches the measured question and keys and proves no other folder.

A named prompt that still stands 300 s after its naming uses the owner route above for one target-less `chat`
line `<agent> is waiting for you: <the naming's summary>` (`watchdog_daemon/heldprompt.rs`). The fold
reads the journal in append order: the age and the words come from the OLDEST naming since the newest
boundary, so a daemon restart repeats nothing and moves no age. A boundary is a `human-prompt-cleared`,
a completed trust answer or panel dismissal, or a `spawn`, `reseat` or `ae _run` start record
(`conversation-*`) addressed to the seat, by the session id where the record carries one, so a live
rename loses none. A naming with another question or other keys opens its own
episode, and the prompt drawn now must be the one the naming is about. The line is not the
naming: its 300 s run from the naming record in the journal, and its age follows the recorded
question and keys. A question named again after other words or keys has a new age and can get another line, while
two proven folders can name it twice with one age. A sweep seat's line at its naming
(`human-prompt:<slot>:…:<dialog>`) counts, whichever launch and start its `ref` names. Two limits: a tool start
without a record for the seat (a harness started by hand) is no boundary, also when a previous daemon
saw it, so the same prompt drawn again
without a clear read keeps the first age and its one line; and between two boundaries, namings that
write the same question and keys, with no naming of another question or other keys between them, are
one episode with the first age and its one line. A dead
seat, an unreadable capture and a prompt that is gone write nothing, and the line sends no key and no
Notify.

`reseat` and `relaunch` fail fast when two consecutive reads name the same prompt
during a pasted turn. A session launch keeps its full 45 s wait for a pasted turn so
the turn can still land if the human answers. Readiness wins if the prompt clears.

**`auto_trust`** (global, default `on`). `tool::TrustSpec` carries each tool's whole measured trust
block — heading, folder row, paragraphs, options in order, hint, trailer rows — and the detector
reports a `TrustSighting` (folder, arrow onto Yes) only when the match it chose is that block
exactly. `autotrust::due` asks, each cycle such a block is up, whether it is this seat's: the
recorded server, slot, session uuid, one pane for the slot, ONE live tool process under it
(the episode `<slot>:<launch_id>:<pid>`) and the recorded folder canonically equal to the drawn
one, and a STRICT journal read with no `auto-trust-reserved` for the episode; a journal ae cannot
read strictly is doubt, said once on stderr. From the bound, `book_human_prompt` books
`AnswerTrust` instead of the naming; `deliver::answer_trust` answers under the send-lock (two
equal reads, reservation read back, at most one arrow and two more reads, Enter, every key
re-proven and recorded), and an answer that does not land names the prompt as before. A busy
send-lock, or a client's input on the pane within `VIEW_GRACE` (4 s), spends nothing before the
reservation and is retried each later cycle without naming again; after it, that input stops the
answer before its next key as `auto-trust-failed`, and the start stays spent.

**Trust for the whole project.** In a linked worktree, Codex 0.180.0 and Claude Code 2.1.358
both save trust for the main checkout. Codex draws the worker folder, a note and the root.
The note can extend the 20-row window by one row at 39 to 41 columns.
Claude draws the root first. It can put `Opened from` on a row of its own.
Neither path may wrap. The captures are in `tests/fixtures/codex-trust/` and `tests/fixtures/claude-trust/`.

`TrustVariant::Repository` keeps the worker path in `TrustSighting::folder` and the project
path and layout in `block`. Only the selection may move. Before each key, `autotrust::prove`
checks both canonical paths for a spawned worker of a local session. The first entry of
`git worktree list --porcelain` must be the session root. Git must list
`<session root>-wt/<worker>` as a linked worktree there, whether started with `--worktree` or `--dir`.
A change to the set of paths stops the answer. A commit alone does not change that set.
The chat names the main checkout. In a plain subfolder, ae explains what Yes would trust and sends no key.

**Claude trust for a single folder** (owner ruling 2026-11-23, claude 2.1.330,
`tests/fixtures/claude-trust/` and `tests/fixtures/dialogseat/`). With `auto_trust` on, ae
answers like a human pressing Yes: the plain block; the home-folder block (claude 2.1.326 and
later replace the access paragraph with "… This is your home folder, so Yes lasts for this
session only."), which a default config home draws with no settings rows and another
`CLAUDE_CONFIG_DIR` draws with the hooks warning; and every settings-warning block whose source
row names `.claude/settings.json` alone ("Trusting this folder loads .claude/settings.json." or
"… (runs commands)."), with or without the permissions and hooks warnings, at home or not. The
sighting names its `TrustVariant` (`Plain`, `Home`, `Settings`, `HomeSettings`): `trust_block`
reads the first two, `startup::read` the settings ones, and `answer_prompt` takes a sighting from
either. Only the warning and source combinations captured as one frame are answered
(`TrustWarnings::answers`) and the permission list must parse as the measured entry list with its
count; anything else is named with its reason (lead ruling 2026-11-24).

**A folder longer than its row** (claude 2.1.332 and 2.1.330, `tests/fixtures/claude-trust/`). claude
cuts the folder two cells short of the rule, behind a one-cell indent, and drops a space at a cut, so
the rows of a folder with a space there are byte for byte the rows of the folder without it. Rows
therefore prove nothing alone. `TrustSpec::wrap` (claude only; codex and agy join no wrapped folder)
lets the detector join rows of printable ASCII without spaces whose every row but the last fills the
cut, and the sighting then carries `TrustSighting::wrapped`, the reason it is named with otherwise.
`autotrust::prove` answers such a sighting only when the join is the canonical seat folder as written
AND `autotrust::stands_in` holds, before the reservation and again before every key: the proven tool
pid leads the foreground process group of the pane's own terminal before and after the read, tmux's
`pane_current_path` is that folder, and on Linux `/proc/<pid>/cwd` is too (Linux tmux answers with the
session leader's directory when it cannot read the foreground leader's; macOS tmux has no fallback).
Anything unread, unequal or changed refuses with the row's own reason (lead rulings 2026-12-05). A
wrapped folder with a space or a non-ASCII character is always named.

**Two layouts, one sighting** (claude 2.1.332, `tests/fixtures/trustcompact/CAPTURES.md`). 2.1.332
draws the spaced block when it fits the pane's height and otherwise the whole COMPACT block: no blank
row but one before the options and one before the hint. 2.1.330 draws only the spaced one. Where
`TrustSpec::compact` is set (claude), both readers take a body drawn as ONE run as the same measured
paragraphs, each the exact rows joined with one space and starting on its own row, the permission
line, list, notice and hooks warning included. The compact frame is stricter than the spaced one: the
folder row or wrapped rows directly between heading and question, no blank but the ASCII space, the
hint exactly, and at most 25 rows from rule to hint (a settings block may add its wrapped folder's
further rows, and the home folder's hooks block two rows at 34 to 36 columns and one at 37 and 38,
where claude 2.1.337 wraps it taller: `SettingsShape::narrow`; one row less, with the heading directly above the question, for the home folder's hooks block that lost its folder row in a redraw: `SettingsShape::folder_row`, answered by `autotrust::nameless_home`). A block separated only in part, or whose words run on inside a row, is named.

**A third layout** (claude 2.1.354, `tests/fixtures/claude-trust/claude-trust-modal-2.1.354-120x40.txt`). 2.1.354
draws the block with no heading: the question row directly under a rule as wide as the block, the folder on one row
under the question, one paragraph, the two options without numbers with the selection on `No, exit`, and a lowercase
hint. Claude's `PromptSpec::also` names this layout, and `TrustSpec::folder` (`FolderAt::UnderQuestion`) reads the
folder under the question. It is answered only whole, by the same arrow onto `Yes` and Enter. `legacy_prompt` keeps
every complete shape of every layout and answers the first whole block, so a stray question row or a clipped older
header above the live block cannot mask it; with no whole block the first shape is named. The adapter's measured
release is 2.1.354 (display only).

Claude 2.1.358 adds a home-folder sentence to this layout. The four captures in
`tests/fixtures/claude-trust/claude-home-trust-2.1.358-*.txt` show one paragraph.
ae compares the complete home sentence, including its wrapped last row at 60 columns.
The sentence beginning “Files here can run code” must still occupy its own row.
No capture shows settings or hooks in this layout. Extra rows hold for the human.

The raw warning text rides in `TrustSighting::block`, so both reads and the read after the arrow
must show the same body. Every proof of `autotrust::due` above still holds; the config home is not consulted. A
home-folder Yes lasts one claude session, so every new or reseated seat in `HOME` is answered
again. Residual, accepted by the owner: a seat on another config home (a second Claude
Code login) that is answered in `HOME` loads `~/.claude/settings.json` and its hooks as
project settings for that session. `auto_trust = off` names every block and answers none.

In a wrapped Codex folder path, a line break can hide a space. If each break matches the
available width, ae says `the pane is too narrow for the folder path, widen it`.
ae leaves that question to the owner.

**A differing block is named with its reason.** When a prompt has a tool's folder-trust shape but
is not one measured block, the detector sets `HumanPrompt.differs` and the `human-prompt` event and
Notify line read "folder trust: dialog differs from the measured one (claude 2.1.332): <first
differing paragraph or reason>; attach to answer it in the pane". A measured block whose source row loads
more than `.claude/settings.json` (the `.mcp.json` row) is named the same way with that row. A claude
`paragraph N reads` reason quotes 26 characters on each side of the first differing scalar of both
texts, escapes that scalar unless it is printable ASCII, and draws any other such neighbour as `?`;
codex and agy quote each text's head. When `autotrust::due` declines a measured
block it returns `Due::Declined(<why>)`, and the naming appends "auto_trust did not answer:
<why>". No key is sent in either case.

**The account-consent dialog** (claude 2.1.353, the 2.1.354 Max and Team layouts:
`This session belongs to another account`, and the 2.1.358 organization form: `This session
belongs to another organization`, both cells an address, the login with its organization, and a
fourth option `Continue, and don't ask again for …` after the copy) is recognized whichever option is selected.
Claude breaks the login cell and the options between words where the pane ends
(measured from 60 to 220 columns), so ae reads them as whole words over their rows. A titled
conversation may draw its title rule directly under the hint: ae takes that one row only when it
is as wide as the block's own rule. After the start of a move ae looks for the dialog 20 times,
250 ms apart, and ends early on two equal idle frames. If the dialog holds after this check,
the command exits 3 and says
"stopped at the account-consent dialog", which `ae brief` and `ae list` show while the latch
stands. A reseat, a relaunch or the automatic leg whose every read of the pane fails after the
start is held too, with exit 3 and no key or turn, but it says "unverified start", only in the
command's output and the journal: no dialog, no latch and no lead notice. Only `[workspace] account_copy` (GLOBAL config only, default empty: never by default) lets
a reseat or the automatic leg that carried the conversation answer it (a relaunch and a resume
always hold), and only when ALL of these hold: the whole measured form is drawn, every row at its
measured place; ae made the move;
the source client is the unique global `[clients]` row whose canonical store equals the store the
seat recorded before the move (never the dialog text; a project config never votes); the target
client is found the same way, and both rows belong to the seat's tool; the two differ; and both
are listed. The seat's start is proven (`autotrust::start`) and bound to the carried conversation
before the first read, and again before the reservation and every key. The reservation
`account-copy-reserved`, referenced by the start, is decided from the journal read strictly and
read back exactly once. A selection already on the fourth option holds before the reservation,
with no key: that choice changes a setting of the owner for good, and ae never selects or
confirms it. ae then presses Down until `Copy to … and continue` is selected (never Up on this
first form), proving each step with two equal reads of the same block, then Enter. Claude 2.1.358
may then ask "Copy this session to <login>?": only when it names the same login and selects
Go Back, ae presses one Up, proves Continue with two equal reads and presses Enter; any other
second question holds, and the watchdog names a resting one for a human.
Two equal reads must then show an empty, idle composer or a complete measured trust block.
ae writes `account-copy` only after it proves that the same start opened a fork of the carried conversation and records that fork.
The journal names the two clients, never an account identity. A listed
name that no global `[clients]` row declares is an `ae doctor` warning and never matches.
`consentnotice.rs` tells the session's lead pair and every orchestrator session once per episode
(reservation `account-consent-notice`, before any byte, referenced by the proven start and the
seat's newest boundary), naming the seat's spawner; a refused recipient is booked
(`account-consent-undelivered` when the delivery itself books nothing) and not retried. A held orchestrator tells every other reachable session's lead and the
owner channel. The ready frames after both copies are measured (2.1.358).

**A carried automatic move of the orchestrator** may encounter these questions in either order.
With `auto_trust` on, the watchdog can answer a late account question while the move still owes its continuation.
A complete account form can replace trust immediately. Each answer has its own reservation and proof.
Before each copy key, ae checks both global clients again and proves the launch, pane, session, store and carried conversation.
After the answer, a new observation decides whether the seat can receive the turn.

The move can append one field to `reseat_continuation.main` after the launch ID.
For example, `owed:carried:<launch>:["fable5@cc-work","/a:x,y","implicit:/b","<conversation>"]` binds the profile left, both stores and the original conversation ID.
The field is a compact JSON array of four strings, at most 32 KiB.
Claim and reopen preserve it. An old row without this field permits no account answer.
A malformed field invalidates the entire row.

On restart the watchdog checks the journal under the pane lock. It never repeats a reserved copy.
After two consecutive failed watchdog observations, ae names the pane once per launch on the owner channel.
Reads during the answer do not count. A standing account question keeps its human-prompt event and verdict.
After the notice the watchdog retries on each idle cycle with no other delivery booked.
The held turn no longer blocks the sweep, charter, rules or another move.
A bare reservation or a foreign conversation cannot release the turn, even with an idle composer.
After `account-copy-failed`, fresh proof of a fork of the carried conversation can still release the one owed turn.
The reservation and result must name the same tool start. A later Claude process in the same pane and launch can prove the fork.
When no copy was attempted, an unchecked resume retains the usual continuation path.

**codex's Warnings panel**, under the same switch. `tool::PanelSpec` carries the measured panel
(codex-cli 0.163.0, `tests/fixtures/codex-warning/`): the title `Warnings` or
`Warnings · <i> of <n> · Startup` within its window above the exact key-hint row, which is the
last non-blank row, no composer, and its body rows joined into one of the measured whole bodies; the detector
reports it with `dismiss` set, and a drifted body is named only. Its naming is booked FIRST and
carries the tool start (`autotrust::start_of`) as `ref`; `autotrust::dismiss_due_at` reads the
journal for the run named for that start since its last clear, other naming or dead alert,
ages it from the OLDEST naming (a restarted daemon reads the same), and owes the run one Escape
only 60 s after that sight and 60 s after the pane's last client input (`client_activity`,
remembered across a detach; a future stamp holds) with no `auto-dismiss-reserved` keyed
`<start>@<first sight>`. `deliver::answer_trust(Ask::Panel)` takes the send-lock, reads two
equal WHOLE captures FRAME_GAP apart, checks `VIEW_GRACE`, reserves, presses Escape and records
`auto-dismiss-key`; the first of up to three reads with no panel writes `auto-dismiss`, anything else
`auto-dismiss-failed`, and the episode stays spent either way. A new tool start is a new episode,
named again.

Claude login past the theme picker, the legacy Gemini CLI adapter (superseded by agy), Claude's accessible `Enter y/n:` branch
and the fresh-home bypass acceptance screen have no measured signatures. At 30×12 the
full Claude settings variant can scroll past the short history. A folder path wrapped at
any column other than a measured wrap still prevents an automatic trust answer. A turnless relaunch and a carried reseat
continue to rely on the watchdog for reporting.

## Suspected login expiry

A Claude seat can answer a turn with
`Login reached its time limit · Please run /login` and stop, and a Codex seat with one of five
`Your access token could not be refreshed …` sentences. The watchdog
names that seat and holds its automatic moves. It never answers, never types a login command and
asks no vendor.

- **Recognition** (`watchdog::login::LOGIN_EXPIRED`, Claude only). The exact sentence must end
  the transcript, above any notices at the box. It starts with `⏺`, `●` or `∷` in the first
  column. Claude can wrap it once with a two-space indent. One colour must cover the whole message.
  The box is empty or shows the dim hint `Once fixed, resend your message` or
  `Once fixed, send a message`. The watchdog reads all six permission modes with or without
  a personal status line. An offer to interrupt blocks both recognition and proof of a finished turn.
  The fixtures reconstruct the layout from HTTP 401 responses in Claude Code 2.1.330 and 2.1.358.
  The 2.1.358 expiry screen remains unverified. A 401 alone never triggers this report.
- **Recognition, Codex** (`watchdog::login::CODEX_EXPIRED`). A `■ ` cell in the first column holds
  exactly one of the five sentences and wraps at column 0. It is the newest thing over the ruled
  box, which shows its dim placeholder, and one colour covers the cell. No ruled box, no mark. The
  words and the cell come from the Codex 0.180.0 source: no expired login was recorded.
- **Onset**. Two consecutive cycles must see the row on the same proven tool start. The second one
  also reads one styled, unjoined capture. The watchdog then journals `login-suspected` and one
  chat row (`<seat> may have an expired login (provisional): check its pane, run /login there,
  then send it one message`; for Codex the middle step reads `sign in again (codex login)`).
  The local chat or forwarding receipt carries the episode's ref.
  While that exact episode stands, the watchdog checks that ref under the source journal
  lock and repairs a missing delivery through the owner route above.
- **What stands**. `watchdog::login::standing` folds the journal: the newest `login-suspected`
  without its own `login-released`, and without a later `retire` of that slot or a `worker-birth`
  certificate in it that names this session's id or no id.
  The seat reads `needs you (login expired?)` on every surface that draws its state word, and it
  contributes the `blocked` reason. A dead seat reads `dead`. Alerts, their clears, the seat's own
  declaration and its own activity never end the episode.
- **Automatic moves**. A limit, a headroom move and a return of that seat each end in one named
  hold (`login-suspected: held: …`). No attempt is spent. A human `ae reseat` moves the seat as
  before.
- **No idle nudge**. While the episode stands, the seat gets no idle nudge.
- **Release**. Three proofs end the episode. One frame of one proven start shows the login row, a
  message below it and a finished turn newest, with no login row after that message. Or a cycle
  sees a running turn and a later cycle of the same start sees it finished, with no other message
  and no login row between. Both need an empty composer: the hint does not count as empty here. Or the recorded login source
  differs from the onset's, read again under the lock. The journal keeps a digest of the source,
  never its path. A new pid or launch id alone proves nothing. For Codex the message is the `›`
  row, the running turn the `Working` row and the finished turn the `Worked for` row, also `<1s`.
- **Commit rule**. An onset, a release and a chat repair are written only under the session's
  lifecycle lock, taken without waiting. An onset and a release first prove their evidence again:
  the same start, or the recorded source. A chat repair proves under the events lock that its exact
  episode stands and has no chat row. A move holds the lifecycle lock from its last admission check,
  so the two never interleave. A busy lock writes nothing and the next cycle tries again.

Residuals: other automatic turns, such as a done or wait question, can still run in such a seat. A resumed conversation that draws the
old row can show the finding once, until its next finished turn. The finding is provisional, so
no login scope is refused and `ae quota clear` is not involved.

## What the watchdog cannot do

- **Restart a dead agent.** Marks it dead and stops checking.
- **Detect CLI-internal hangs that produce no pane output.** The dead-check only fires when the foreground command drops to a shell.
- **Push notifications externally.** Alerts are tmux banners + `events.jsonl` entries. Passive.
- **Prove progress inside a long-lived Busy frame.** A stuck spinner still looks Busy; unsupported
  or ambiguous harness frames keep the conservative legacy hash/event fallback.

For overnight runs, pair the watchdog with an external tail process on `events.jsonl` if you actually need to be paged:

```sh
tail -F ~/.ae/sessions/<name>/events.jsonl \
  | grep --line-buffered '"action":"alert"' \
  | xargs -L1 -I{} <your-pager-cmd>
```

## Inspection

```sh
~/.ae/sessions/<name>/watchdog status         # is the watchdog running?
~/.ae/sessions/<name>/peek _watchdog 60       # last 60 lines of decisions
~/.ae/sessions/<name>/peek _events 60     # event stream
```

Or via tmux directly: `Ctrl+b w`, pick `ae-monitor`.
