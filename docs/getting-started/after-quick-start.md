# After the quick start

The [quick start](quick-start.md) ends with a running session called `my-app`. This page shows what you can do with it next.

## Check on agents without attaching

```bash
ae list                 # running sessions with per-agent health
ae list --needs-attn    # only the ones needing you
ae next                 # name the top session needing attention
```

`ae @my-app peek reader` prints the recent output of the agent `reader`.

## Finish up

```bash
ae end my-app      # archive its memory, then remove its state
ae rm my-app       # the same command under another name
```

Session state is in `~/.ae/sessions/`, not in your project.
A session that you started with `--copy` or `--worktree` also commits new work. If `origin` exists, ae pushes it to the branch `ae/my-app`.

Before it removes that state, `ae end` **archives the session's memory** — goal, memo,
event log, request payloads — to `~/.ae/archive/<session-uuid>/`, and prints the id and
path. The archive is mandatory: if it cannot be written, the end fails and nothing is
deleted. See what it would contain first, without ending anything:

```bash
ae archive preview my-app      # stdout is the digest; writes nothing
```

Pick it up later in a fresh session — the new lead is told to read the digest before it
starts:

```bash
ae my-app --from <archive-uuid>
```

When the agent is out of context but the *work* isn't, do both in one move — archive, end,
and relaunch the same name continuing from that archive:

```bash
ae reboot my-app                # asks the main agent for a handover first
ae reboot --digest-only my-app  # skip the ask; the digest is the handover
```

ae refuses a reboot while the session has an agent that you or the lead added later, such as `reader`.
Ask the lead to retire it first.

(`ae compact` is the in-place seat compaction; the destructive handover above is
`ae reboot`.)

It runs from *outside* the session (it ends the one you would be sitting in), local mode
only for now, and prints a `Recovery:` line before the relaunch so you can start the fresh
session by hand if anything goes wrong after the archive is published.

`ae end --purge-history` is the opposite intent: no archive is written, and any existing
one for that session is deleted along with the agent conversation files.

## Watch the event stream

Every ae session has a hidden `ae-monitor` tmux window with an `_events` pane streaming `events.jsonl`:

- `Ctrl+b w` → pick `ae-monitor`
- `ae @my-app peek _events 80` → snapshot from any terminal

The optional [watchdog](../internals/watchdog.md) shares that window — when enabled it adds a `_watchdog` pane with per-cycle decisions.

## Multi-agent at start

If you want more than one agent up immediately, list workers in config:

```toml title="~/.ae/config"
[roster]
lead = fable52h
reviewer = astra63h
tester = sonnet56x

[workspace]
main = lead
workers = reviewer, tester
```

Or just tell your main agent to spawn them once you're attached. Either way, every agent gets the session's workspace context through its harness's supported launch channel.
