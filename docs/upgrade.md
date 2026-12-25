# What an upgrade does to your sessions

`ae upgrade` and `ae _install` are the same publish. Since the migration chain landed it is
not only a binary swap, and the reasoning behind that is here rather than in
[AGENTS.md](../AGENTS.md), which carries the rule and not the argument.

## Automatic orchestrator recovery

By default, the watchdog of another session can now restart a silent or
stuck orchestrator and start one that crashed. A restart can interrupt
work and discard unsent text. To disable [automatic recovery](reference/commands.md#automatic-orchestrator-recovery),
set `auto_restart_orchestrator = off` under `[workspace]` in the global config.

## Automatic moves after an upgrade

If your global config omits `auto_reseat`, the watchdog can now move the
orchestrator's main seat to another profile at a usage limit. Other seats
stay where they are. A missing global config file keeps automatic moves off.

By default, ae can change the orchestrator's model and effort level even
on the same login. Under `[workspace]`, `auto_reseat_orchestrator = same-model`
keeps the model, but the effort level can still change. Set `auto_reseat = off`
to stop all automatic moves.

To let ae derive a destination on another login, list both global clients in `[workspace]`
`account_copy`. You can also name a destination explicitly in the
[`[auto_reseat]` map](getting-started/config.md#auto-reseat).

With `auto_reseat = all`, open requests no longer delay an automatic move.
The watchdog waits for an active send to finish. The continuation tells
the agent to check the journal before acting on open requests.

## The shape row

Every session meta carries `meta_version=<N>`, written at launch. The current N is
`src/l4_orchestration/migrate.rs::CURRENT`; the chain steps a meta from N to N+1, and also holds the version
check and the refusals. Each shape change is a step with a fixture beside it, not a rewrite
of every reader.

The row is younger than the sessions. On the machine this was written for, 28 of 28 live
sessions had none — what they had was `schema=2`, which is the same statement about the same
shape in the word ae used before the chain existed. So a meta with `schema=2` and no row is
PLACED at 2 and the row is stamped in silently on first touch. Only a meta that says neither
has told us nothing, and that one is refused. Getting this backwards would have made the
release that added the chain the release that made every running session unresumable.

`src/l4_orchestration/migrate.rs::placed` owns the rule, and both readers call it — the chain, which acts on
the answer, and `ae list`, which only reports it. One question, one answer.

## The sweep

Between the new version directory and the repointed command link, the publish asks every
session whether the chain can place it, and only then writes. Every placeable session gets the
chain, the core rows rewritten as one locked document, all helper links re-rendered, and for a
running session a live watchdog restarted on the new core, while a missing enabled watchdog is
started there. An explicitly disabled watchdog stays absent. The Telegram bridge is restarted
once per server. Agent panes are never touched — they run the agent tool, not ae. Their launch
lines survive too: on an installed machine a seat's pane line names the command
link, so a re-run after the prune lands on the new core.

Nothing is written until every session has been asked, and ONE census of every root answers it:
the default root and each named instance root are read once, and the sweeps act on those
verdicts. A stopped ordinary session the chain cannot place has no live helpers to protect, so
the publish reports it and skips its directory untouched. An unplaceable running session still
aborts the publish by name with the old link intact.

The orchestrator seat is the one session whose helpers must move with the command, so it is
never skipped. A session whose meta is present but cannot be read, is not UTF-8 or has a
malformed line, and a session that records the orchestrator role (`meta_agent`, damaged or not)
and cannot be placed or relinked, stop the whole upgrade in any root, running or not, before the
first repoint and before the command link moves. The refusal names the session and says to
repair or end it. A named root that a doubt about an ordinary session holds stays held, unless
the hold would strand a planned orchestrator session: then the publish refuses. A change to a
planned orchestrator session's meta between the census and its repoint is a late refusal naming
the sessions that already moved.

### The seat's own `orchestrator.config`

The publish reconciles each root's `orchestrator.config` once it is committed (the journal is
gone, so a publish that rolled back changes no seat file and reports none), with or without an
orchestrator session, for the default root and every named root it did not hold. ae keeps a ledger of every released seat template
(`src/l4_orchestration/migrate/seat_config.rs`, `LEDGER`: the SHA-256 of the whole file and of its
`[prompt]` stanza, one row per distinct template, the current one last). A file byte-equal to an
earlier template is replaced by the current template, even when that template shares its
`[prompt]` stanza with the current one. That replacement keeps the earlier file's explicit
`[workspace] sweep` row, so a seat keeps the overview spacing it ran with. A file whose `[prompt]` stanza is
byte-equal to an earlier stanza gets only its prompt row replaced, so the owner's other edits
stay. Either way the old file is kept first at `orchestrator.config.pre-v<new version>` (then
`-2`, `-3` when a name is taken, and nothing is overwritten), and ONE `ae:` line names both paths.
When the replacement raises the charter, the line names `ae stop orchestrator` and then
`ae orchestrator`, which load the whole file now. It says that without a restart the watchdog can
hand the running seat a `CHARTER UPDATE` turn only once the seat declares `done` or `waiting-user`
at an input box ae reads as idle, never that the turn will come, and that `ae list` marks a seat
whose instructions are stale or unverified and gives the recovery command. Otherwise it says to
restart the seat with those two commands. Charter version 6 adds the `## Focus` and `## Owner standing rules`
sections of the seeded prompt; its `CHARTER UPDATE` turn's first line says that an
`OWNER STANDING RULES` block the seat holds stays in force, because the rules file
(`<state root>/orchestrator-rules.md`, never touched by an upgrade) reaches the seat through its launch
context and its own `RULES UPDATE` turn, not through the charter. Charter version 7 adds the topic
`progress:` and `running:` sentences and the reseat of another session's seat at a vendor usage limit;
its `CHARTER UPDATE` turn is subject to the same delivery conditions as version 6's. Charter version 8 teaches the owner-configured
wake turn (`⟦ae:wake <row>⟧` inside a watchdog peer turn) and retires the sentence that a timer never
wakes the seat; its update turn is subject to the same delivery conditions. Charter version 9 teaches the maintenance turn: an
overview turn that opens with `⟦ae:changes <n>⟧` names the fleet changes since the last one, and the seat
updates its topics and desk with no owner authority; its update turn is subject to the same delivery conditions. Charter version 10 drops the reserved-item category: the prompt says that stored owner words which `requests --verify` proves authorize any act they approve, and a board answer `D<n> <option>` arrives with the item quoted in the relay TASK; its update turn is subject to the same delivery conditions. Charter version 11 lets the seat create an ordinary local session in one turn, without a second setup question, on the owner's direct request for one exact unused name once the project origin and effective profiles are verified; every unverified fact, a nonlocal mode and a rename alias keep their refusal or confirmation, and its update turn is subject to the same delivery conditions. Charter version 12 stops the seat from relaying pane words as an attestation for an act that needs proof: it relays an existing stored owner ask for that exact act and target with `--owner-input`, or else asks the owner at once, in one pane line, to send the act and target in ae web, ae app, ae chat or Telegram; its update turn is subject to the same delivery conditions. Charter version 13 lets a maintenance turn lead to one act: the change line `<session>:<agent> needs an orchestrator ruling: run ae brief <session>`, which a lead-pair seat earns with `state waiting-agent --on @orchestrator`, permits exactly one relay to that seat, an interim ruling on a local act or a stored owner answer, reported to the owner and recorded in memo `rulings`; the same words anywhere else and the overview line `waiting on you:` permit nothing; its update turn is subject to the same delivery conditions. The upgrade never stops or starts the seat. A prompt that already
teaches the bound owner words and the current charter stays exactly as it is, owner edits included,
and the upgrade says nothing. A prompt that teaches the bound owner words with an older charter also
stays as it is, and the relay keeps accepting it, but it gets one warning line with the repair
below, because its watchdog sends no `CHARTER UPDATE` turn. A custom prompt that still carries the earlier owner-words sentence (it begins "A reserved item requires bound owner words") counts as teaching the bound owner words, so the relay keeps accepting it and it is not a stale prompt. Its charter version still comes from the ordered charter markers it carries and can be below 9; the retired sentence only keeps it out of the stale class. Any other file, and a file that is not a
regular file, is over 1 MiB or is not UTF-8, changes nothing and gets one warning line with the
repair: one `sh -c` command that refuses an occupied backup name, moves the file aside and runs
`ae stop orchestrator` and `ae orchestrator`, so the launch seeds the current template. A directory
at that path gets a `mkdir` of the backup name and a `mv` into it, in place of the hard link a
directory cannot take; `mkdir` fails for a name that exists, so nothing occupied is used as a
container. The relay refusal for a stale seat prompt prints the same repair. A change to
`contrib/aeorchestrator/orchestrator.config` appends its row to the ledger in the same commit; a
guard test fails otherwise. A named instance's lines carry its name and give no command of the default instance
(`ae stop orchestrator`, `ae orchestrator`), because the one on the path starts the default root:
they send the owner to that instance's own `ae` command, for `ae list` too. The automatic upgrade (`ae _autoupgrade`)
writes these lines to the upgrade log only, so the relay refusal is what an owner sees there.

### Running leads and coleads

When an upgrade changes the instructions for a lead or colead, the watchdog compares
the new text with the fingerprint recorded for that seat. It sends an
[instructions update](reference/commands.md#instructions-update) once per change,
even if the seat declared `working` or has never declared a state. Before the claim
and again before the paste, ae must see an idle tool, an empty input box and no prompt.
The saved body starts with the order to keep the orchestrator running.
This update leaves the relay context stamp unchanged.

### Running lead seats without a relay context stamp

A lead seat's `context.<slot>` row records the version of the relay context turn its conversation
was handed. After the sweeps of all roots ONE `ae:` line lists every running lead seat of the
default root and of every named root (its session exists and a pane stamped with its slot is
alive, not dead and not at a shell) whose row is absent, malformed or older than this core's
`CONTEXT_VERSION`. The line has one entry per session and a remedy for each affected slot,
because the two lead seats of a pair can run different tools. A seat whose tool keeps the
conversation on resume needs a stop and resume: `ae stop <session>; ae <session> --resume`
(`--resume` also resumes a stopped session whose name looks like an `ae` command), the session name
single-quoted when it is outside the ordinary grammar. A seat whose exact resume carries no context
turn (Muse) needs a fresh conversation, since a resume records no stamp for it. A session name that
cannot go through both commands (`all`, which makes `ae stop` stop the whole fleet, a name that
starts with `-`, which neither command reads as a name, or one with a control character) is shown
escaped, with "by hand" in place of a command. A named instance's entries read
`instance <name>/<session>` and name no `ae` command. A tool with no context channel is not listed.
The rows prove compatibility, not a transition: the line repeats on every upgrade while a seat
stays stale, which also covers a fleet upgraded in stages. The relay
refusal names the same remedy for its target's tool.

An abort later than that names the sessions that did move rather than claiming none did.

`ae upgrade` hands the publish to the DOWNLOADED core, as the `install` bootstrap already
does. The steps for versions N..M belong to the core being installed; a publish run in-process
by the old core would migrate with the rules of the release it is replacing, and on the first
real schema change would have no step to run. One consequence is unavoidable and one-time:
upgrading FROM a core older than the chain runs that core's publish, which has no sweep, so
those sessions arrive unmigrated.

## The version sweep

After the journal is removed — not before, because the journal's `link_old` names the
directory a rollback would relink to — every `versions/<V>` no session records is deleted.
One installed version is the consequence, and so is the loss of relink-to-yesterday.

Three things guard it. A publisher lock is held from before the first mutation until after
the sweep: the journal is rollback state and is gone by then, so exclusion cannot rest on it,
and without the lock one publisher could prune another's freshly published version out from
under the live command link. The session census is TYPED as well as fallible: a state root
with no `sessions/` directory answers "none", every other failure — including one entry that
vanished mid-walk — is an error that skips the whole sweep with a warning, because a keep-set
built from a partial reading authorises deleting the core a session is running on.

And the sweep never deletes the directory the command link resolves into, read immediately
before the deletions rather than with the rest of the keep-set. That floor is there for the
one publisher the lock cannot exclude: a core older than the lock does not take it, so during
the release that introduces it a second, older publish could repoint the command in the
middle of this one. Everything else a stale keep-set gets wrong costs disk space. That would
cost the command.

## Why a live probe does not go in `ae-dev`

A publish is `$HOME`-pinned end to end: the version directories are `$HOME/.ae/versions`, the
command link is `$HOME/.local/bin/ae`, and the sessions it migrates are `$HOME/.ae/sessions`.
`AE_HOME` does not move any of that, and it cannot — the command link has to be the one on
`PATH`.

So there is no `ae-dev`-scoped publish, and a checkout build whose state root points
elsewhere now REFUSES `ae upgrade` before it downloads anything, naming both roots. Before
that refusal existed, `ae-dev upgrade` would have reached straight past its own namespace and
migrated, repointed and pruned the real fleet.

A live upgrade probe therefore runs against a sandboxed `$HOME` — its own `HOME`, its own
`AE_HOME` pointing at that home's `.ae`, and its own tmux socket. That is the same isolation
`ae-dev` gives for everything else, arranged so the one door `ae-dev` cannot close stays shut.

## Automatic checks

The release that introduces this updater must be installed manually once; every later
auto-capable release can hand its own publication to the next downloaded core.

An installed core schedules quiet automatic checks during validated use and after a
watchdog verdict cycle. Checkout and displaced cores never do. The machine-wide policy is
global `[workspace] auto_upgrade = on|off`; absence means `on`, project-local config gets no
vote, and an invalid explicit value disables scheduling and is reported by `ae version` and
`ae doctor`. `AE_NO_AUTOSTART=1` suppresses scheduling. Status reads never trigger a check.

A running installed `ae app` follows the command link without starting a check. With each
fleet read (every 5 s) it compares the version the link names with its own; any other valid
version, newer or older, counts. A checkout or displaced app never looks. Under the policy
above, an app restarts itself once idle: no draft in any composer, nothing queued or held,
not writing, Settings closed, no turn marked, no armed key and no key for 5 s. How depends
on its own pane's `@ae_console` stamp:

- A stamped pane is a chat window. Proven its session's chat window — stamped with the
  session's uuid, the meta agreeing, the session still `chat = app` — the app restores the
  terminal, releases its writer lease, and has tmux respawn its own pane with the argv
  `prefix h` starts, so the pane and its stamp stay. A chat window whose proof fails only
  hints, and never execs.
- An unstamped pane, or no tmux at all — an app you started by hand — replaces its own
  process with the command link: `<link> app [session]`, your operands as typed, the
  environment and working directory unchanged. Exec keeps the pid, so the shell that started
  it is still its parent and gets its prompt back when the new app quits. The terminal is put
  back exactly as on quit first. An exec that fails takes the same terminal back, says
  `could not restart into ae <V> - <why>` on the hint row, and never tries that version again.
  An app whose first look already finds the link naming another version did not start from
  that link: an exec would land in this same core again, so it never execs into that version
  and only hints.
- A pane tmux does not answer for only hints.

ae's own app starts carry the internal `--app-own` marker (the landings, an exec restart
with no view), a view carrier, or a stamped chat pane; only a human-typed `ae app` prints
its one-line stderr hint.

Until then the hint row says `ae <V> installed - restarts when idle`; an app that will not
restart, and any app under `auto_upgrade = off` or `AE_NO_AUTOSTART`, says `ae <V>
installed - restart ae app to use it`.

Scheduling only starts a fixed detached `_autoupgrade` argv through the existing process
door. It has null standard streams, clears inherited `AE_VERSION`, and is reaped by a small
wait thread; a direct `_autoupgrade` ignores any pin because only manual `ae upgrade` reads
one. The child takes `.ae-upgrade.lock` without waiting, rechecks policy and cadence under
that lock, and stamps `upgrade.check` before its one manifest request. Successful/current
checks wait 900 seconds; failed or interrupted attempts back off 3600 seconds. Bounded
`upgrade.check` and `upgrade.log` are the diagnostic surface.

Manual `ae upgrade` shares the outer lock for its whole operation and waits for it. The
automatic latest manifest request has a two-second global deadline; manual latest and exact
pins retain the normal transfer budget. Latest is only discovery: archives are fetched from
their immutable `releases/download/v<V>/...` route and verified before delegation. An unpinned
manual upgrade whose latest resolves not-newer than the installed version stops after the
manifest: it prints provenance and installs nothing.

Only automatic publication carries the internal newer-only flag. The downloaded core takes
the existing install lock, recovers an interrupted publish, then repeats the numeric
strictly-newer comparison before it creates a journal or mutates anything. A PINNED manual
upgrade still permits an explicit reinstall or downgrade. The publisher then migrates and relinks
every placeable session before moving the public command pointer, reports and skips stopped
unplaceable sessions, and prunes only afterward. Running agent harnesses stay alive; helpers
and companion daemons move to the new core, subject to the same partial-failure diagnostics as
a manual publish.
