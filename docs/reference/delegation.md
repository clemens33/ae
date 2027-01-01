# Delegation — leads, tiers, and spawned workers

With `lean` on by default, a lead can work alone or delegate. Run `ae features lean off` to restore the earlier rules.
With `lean` off, leads stay on judgment-tier models. They give bounded tasks
to workers on cheaper or faster tiers and retire them after review.
The orchestrator seat has [its own rule](#the-tiers).

A fresh config starts with the `lead` alone. Choose a standing peer during setup
(`ae init --colead <profile>`) or use `--colead <profile>` at first launch with no configured
workers. A recorded pair resumes together. `ae <name> --solo` drops its colead.

For a second read, the solo lead spawns a worker on another provider. Verify who served
each model. A different login or model name alone does not count. If you cannot prove a
different provider, report the gap. A required review blocks the commit until it passes
or the human explicitly authorizes the no-review fallback.
Replace `PROFILE` with a qualifying profile. Run `spawn critic --using PROFILE --role review --size M`,
then `review critic 'Check the plan and reply with a verdict.'`. Read the reply before `retire critic`.

In a recorded `lead-pair` with both seats present, the two standing agents — `lead` and
`colead` — are **equal leadership peers**: interchangeable, same level, no
implicit seniority. Both interface with the human, triage, decide, delegate,
gate, and review. With `lean` off, both leave implementation to workers.
Every decision gets one explicitly
assigned owner (whoever opens a topic proposes its owner); the other peer
challenges once, concretely, with evidence — then the owner rules and both
commit. Escalate to the human only when ownership itself is unclear or
disputed, or when safety/irreversibility warrants it. The `main` slot remains
the *technical* lifecycle anchor (reboot handover, non-retirable) — that is
infrastructure, not rank. Each peer owns review and retirement of its own
spawns. "The lead" below therefore means *whichever peer spawned the worker*.

Honest economics up front: multi-agent work can cost *more* tokens in total —
Anthropic's own numbers ([multi-agent research system](https://www.anthropic.com/engineering/multi-agent-research-system))
put a lead+workers setup at ~15× the tokens of a single chat while beating
single-agent quality by ~90% on their internal research eval. What you are buying is
**context hygiene** (a worker burns tens of thousands of tokens exploring and
returns a 1–2K distilled summary — the lead's strategic context stays clean)
and **parallelism**. The cheap tiers keep that affordable; they are the tuning
knob, not the point.

For independent items with one written answer each, use [`ae fleet run`](commands.md#ae-fleet).
Each worker starts in a fresh directory and can use the caller’s credentials. Jobs are not sandboxed.
Use `spawn` for a worker who needs a conversation or a session worktree.

## The tiers

[Automatic spawn](helpers.md#let-ae-choose-a-worker) needs a `tier=` in global `[admission]`. Role and size use
[the automatic tier table](../getting-started/config.md#automatic-spawn-tiers). Your spend and review rules still apply.
Use the guidance below and the [model tiers](../getting-started/config.md#model-tiers-recommended-profiles) to choose by hand.
Role guidance:

| Role | Tier |
|---|---|
| Session leads (lead + colead): plans, rulings, hard debugging | **BRAINPOWER:** a judgment-tier profile |
| Build slices | **STRONG DEV:** a strong build profile |
| Chores, test runners, CI/CD, scouts | **CHORES:** a chore-tier profile |
| Cross-model review | **REVIEWER:** a different provider than the builder (different blind spots) |

**Orchestrator seat:** a strong model at medium effort when it decides and
coordinates for you (recommended); a chore-tier profile only when it merely
shows status and passes messages on.

**OpenCode Go seats (only if listed in workspace.md Available profiles or
configured [profiles]):** such a profile ranks by the model it serves, not by
the client. A strong served model is a peer of the strong build profiles for
build slices and judgment work; a fast served model is the fast alternative for
bounded build slices and review lanes. A shared OpenCode scope proves nothing
about provider — declare the served provider for rule 11. With `lean` off, chores still go to
the chore-tier profile; simple work never takes a judgment-tier profile. Which
concrete profile fills each role comes from your spend policy (`[prompt]
instructions`) and the configured profiles, never from this page.

## With the flag lean

With `lean` on, a lead can write product code. Instructions vary by role.
Start alone and add seats for independent checks, files or sources.
Each worker may spawn up to three helpers for its own brief and must retire them.
Leads have no such limit. The orchestrator chooses the setup to ask a lead for.
It never spawns or retires workers. The existing review gates apply.
You may use internal subagents for short work on one provider. Use `ae spawn` for work
that needs another provider, that the human should see or that outlives the turn.
A review that counts as the second provider always needs an ae seat.

When `lean` changes, the watchdog can update leads, coleads and the orchestrator on Claude Code or Codex.
Other seats get it at their next start. You can also refresh idle Claude Code or Codex workers. The same applies to leads and workers
when you change `fleet`. See [Instructions update](commands.md#instructions-update).

## Shared session notes

ae has retired the `store` switch. Existing sessions keep their `shared.db` file.
At `ae end`, Keep saves the file in the archive under `retained/`.
Purge removes it with the session directory.

## When to spawn a worker

With `lean` off, use these defaults. Run slices in parallel only if they share no file and no open decision. Keep
coupled work with one worker, one step at a time. Aim for 3 to 5 active
drivers. Join finished slices before opening new ones.
Keep one writer per file. If two changes need the same decision about a
public interface, one worker makes both changes in sequence.

With `lean` off, leads delegate by default. Keep only the judgment: architecture, ambiguous
debugging, final integration, user-facing decisions, or a task whose brief
would require half your conversation (the hygiene gain is gone). A worker
starts with fresh context and one brief, preserving the lead's judgment
context; lower tiers tune shared quota, never create separate headroom. Read
headroom from `ae quota`'s `EFFECTIVE` column when it is filled in, not from
the raw window: a declared manual reset, unlimited credits, or a usable credit
balance means the client is not at its limit, while a `spend-cap` scope is
blocked until the cap or the credits change. A scope that runs on credits spends
a paid balance: choose it only when no scope with window headroom fits the task
and the review rules, and step effort down there. (All of this
quota guidance assumes the default `[workspace] quota = on`; with `quota = off`
ae neither tells agents about quota nor advises on it.) With `lean` off, give every
independent slice a fresh worker; return fix rounds to the worker and reviewer who
already hold its context.

When quota awareness is on, query `ae quota` once before choosing profiles for
a delegation batch, session creation, init choice, or later independent spawn;
query again after throttling. One result covers that whole batch or creation,
not every fan-out worker. Apply it to every selected surface: launch
`--lead`, `--colead`, and `--seat`; init's lead, colead, and orchestrator
choices; and `spawn --using`. Never knowingly choose a profile whose applicable
effective window is exhausted or blocked. If configured defaults are unsuitable,
pass explicit profile overrides; ae never substitutes a profile for you. Missing,
stale, ambiguous, or uncorrelated evidence is unknown: report it, and treat an
unknown quota as usable, for every client alike: a profile whose scope ae
cannot read (unsupported, stale, no window) is chosen like one with headroom
until its own pane shows a usage limit; then step away from it. Correlation
remains agent inference, not product mapping: an account-wide window applies
to all profiles on its client scope; a
model-scoped qualifier applies only when it clearly matches the selected
profile's model family. An unclear qualifier neither proves nor blocks
headroom.

Use workers for work describable in ~10 lines with a clear stop condition and
a result verifiable by tests, grep, or focused review. That is the brief floor,
not a threshold:

- test/CI runs ("run `just test-unit`; report failures only")
- read-heavy scans ("find every caller of X; reply file:line list")
- scoped mechanical edits (renames, doc-table updates, fixture refreshes)
- log/bug triage, reproduction, exact-failure collection
- independent review lanes (security, test-gaps, API compatibility)

With `lean` off, **prefer ae `spawn` over your harness's in-process subagents** (e.g. Claude
Code's Task tool) for anything beyond a quick — or
bursty read-only — lookup/fan-out consumed immediately (a ten-window
parallel scan is noise; harness-native fan-out is the right tool there):
ae workers are visible to the human (own window), orchestrator-monitored,
messageable, and
survive the lead's context compaction — in-process subagents are invisible
to everyone but the lead. They remain fine for fast same-harness reads whose
result the lead consumes immediately.

## The contracts

**Naming**: name = role, profile = tier. `tests`, `callers`, `docs-sync`, `slice7`
— never `worker`, `helper-3`. Pick the tier per spawn: `spawn tests --using <chore-profile>`.

**Brief** (what the spawner sends): objective; scope (files, base commit,
absolute worktree path, expected HEAD); edit/commit/push authority; non-goals;
rulings, including decided mechanisms; verification plan (defined below); proof
and reply shape; stop condition; cap. Name the pain and invariant; leave
unspecified implementation open.

Verification plan: named checkpoint and candidate; required commands; who runs
them; reviewer's independent checks; runtime/resource owner; evidence path and
what invalidates it. Reuse a run only where repo policy explicitly permits. A
seat change alone is no new checkpoint; changed inputs or a required gate may
need a new run. Never omit a task or shipping gate. Name who owns the final
gate, and mark each required command scoped (a targeted check) or final (the
gate itself).

**Result** (what the worker replies): `Outcome / Changed / Verified (command +
result) / Risks / Need from spawner`. No raw logs unless asked.

**Lifecycle**: worker declares `state working` on start, `state done` when
finished, then waits. The spawner reviews the output/diff, then `retire <name>`.
Workers never self-retire — the pane must survive until reviewed. `memo` is
for durable findings that outlive the pane, never chat transcripts.

**File ownership**: one writer per file. In `--local` mode the leads assign
scope; for parallel write-heavy work use separate worktrees or sessions.

## Example round-trip

```bash
# spawner (either peer):
~/.ae/sessions/myfeat/spawn tests --using <chore-profile> "Objective: run 'just test'; report
failures only, format: Outcome/Verified/Risks. Read-only — no edits."
# worker (when done): declares 'state done', replies with the summary
# spawner: reviews, then
~/.ae/sessions/myfeat/retire tests
```

## Loop maturity levels (vocabulary)

Borrowed from [loop-engineering](https://github.com/cobusgreyling/loop-engineering)
to name what ae already does — useful when judging how much autonomy a loop
(watchdog, orchestrator, delegation round-trip) actually has:

- **L0 — intent only**: a documented loop nobody runs.
- **L1 — report**: the loop observes and reports; humans act. (Watchdog
  alerts; orchestrator overviews.)
- **L2 — assisted, gated**: the loop proposes concrete actions and a human
  (or a *different* agent) verifies before anything changes. (The
  spawner→worker round-trip — the spawner is the checker.)
- **L3 — unattended**: the loop acts without a gate. **ae ships no unattended
  project work by design** — the orchestrator routes the owner's instructions
  and spawns no worker, workers never self-retire, nothing auto-merges. It does
  act on its own on session lifecycle: its
  [charter](https://github.com/clemens33/ae/blob/main/contrib/aeorchestrator/CHARTER.md#boundaries) lets it start a
  session with parked work and stop a parked one, and ae refuses that stop while
  a seat there declares `working`, `waiting-agent` or `blocked`.

Two hard rules from the same playbook, already implicit in the contracts
above, now explicit:

- **Verifier ≠ implementer.** The agent that did the work never accepts it —
  the spawner reviews the worker's diff/output before `retire`; cross-model
  review gates commits. Reviewers never edit the subject. A BLOCKER names the input or state,
  wrong result and command or test that would fail. Without all three, mark
  the finding unproven. It cannot block alone.
- **Attempt cap.** A worker stuck after **3 fix attempts** on the same
  failure stops and reports (`Need from spawner: …`) instead of looping. The
  spawner escalates or re-scopes; nobody grinds silently.

Named smells when reviewing a loop/charter/config change: *"same agent
implements and verifies"*, *"no kill switch"* (every ae loop has one:
`watchdog stop`, `snooze`/`drop objective`, `retire`), *"notifies
regardless of findings"* (the orchestrator gets only changed overviews, spaced
by `sweep`, precisely against this).

## What ae deliberately does NOT do

No model router or auto-selection beyond [automatic spawn](helpers.md#let-ae-choose-a-worker), no cost tracking,
no auto-retire (destroys inspectability), and
the orchestrator spawns no worker and does no project work. It routes your
instructions and reports.
Auto-merge allowlists, attempt-count bookkeeping, and cost tracking are
**deliberate non-goals** (see AGENTS.md "What ae is NOT"), not gaps — agents
and humans own those judgments.
