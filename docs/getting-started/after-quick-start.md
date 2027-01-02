# After the quick start

The [quick start](quick-start.md) ends with a running session called `my-app`. This page shows what you can do with it next.

## Check on agents without attaching

```bash
ae list                 # running sessions with per-agent health
ae list --needs-attn    # only the ones needing you
ae next                 # name the session to look at next
```

`ae @my-app peek reader` prints the recent output of the agent `reader`.

## Finish up

First see what ae would archive. This ends nothing and writes nothing:

```bash
ae archive preview my-app
```

Then end the session:

```bash
ae end my-app --keep-history    # archive its memory, then remove its state
```

`ae rm` is the same command under another name.
ae archives the goal, memo, event log and request payloads to `~/.ae/archive/<session-uuid>/` and prints the ID and the path.
If ae cannot write the archive, the end fails and ae deletes nothing.
Without `--keep-history`, the setting `purge_agent_history = true` skips the archive and deletes the conversation files that ae can identify and remove. It is off by default.

Session state is in `~/.ae/sessions/`, not in your project.
A session that you started with `--copy` or `--worktree` also commits new work.
If `origin` exists and no remote branch has that commit yet, ae pushes it to the branch `ae/my-app`.

To continue later, go back to the project folder and start a new session from the archive:

```bash
cd <your project folder>
ae my-app --from <archive-uuid>
```

The archive gives the new session its memory and goal, not its folder. ae tells the new lead to read the archive first.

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
