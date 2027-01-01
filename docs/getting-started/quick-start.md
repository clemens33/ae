# Quick start

`ae init` asks “May agents run commands and change files without asking you?”
Choose **2** or run `ae init --ask-first` to use each tool’s own safety rules.
Codex works freely in the project and temporary folders. It asks before it writes elsewhere or uses the network.
With **1**, ae also confirms folder trust for you.
[Before you start](before-you-start.md#agents-can-act-without-asking) explains both choices.

## Start a session

Use a fresh folder for this example. First [install ae](install.md) and sign in to a supported agent CLI.
If you already ran `ae init`, skip that line. This example assumes you have no session called `my-app` yet.

```bash
cd "$(mktemp -d "$HOME/ae-demo.XXXXXX")"
printf '%s\n' 'Hello from my-app.' > greeting.txt
ae init
ae my-app
```

Select `my-app` in the app. Press **Enter** to write to the lead. Paste this request, then press **Enter** to send it.

<div class="request" markdown="1">

```text
Start a second agent named reader. Ask it to read only greeting.txt and tell me the first line. Neither of you should change any files.
```

</div>

Watch for `reader` under `my-app`. Compare the answer with `Hello from my-app.`
In another terminal, check whether an agent needs you:

```bash
ae list --needs-attn
```

This list shows requests for you. To see all running agents, including any that ae could not check, run `ae list`.

On its first launch, a client may ask you a question. Run `ae my-app --tmux` and answer in that agent's pane.

Leave the app with `qq` (or `^C`); with `--tmux`, detach with `Ctrl+b d`. Agents keep running.

## Reattach

```bash
ae                # open the app on all sessions
ae my-app         # return to the same folder and chat
```

Helpers and `workspace.md` regenerate from the currently-installed ae on every start, so upgrades propagate for free.

## Ask agents to collaborate

Give the lead a second task in the same chat:

<div class="request" markdown="1">

```text
Ask a new agent named checker to count the words in greeting.txt. Have it read only that file. Tell me the count, then retire checker. Change nothing.
```

</div>

The answer should be **three**. The lead chooses a profile and runs the commands for you.

<details markdown="1">
<summary>How the lead and the worker exchange a message</summary>

This example uses a session whose lead has the Claude Code profile `opus56-high`.
These are the commands the lead runs to start the worker and check the request:

```bash
ae @my-app spawn checker --using opus56-high -- "Read only greeting.txt. Count its words. Change nothing."
ae @my-app requests
```

The worker uses the reply command at the end of its task. ae supplies the request ID.
Once the lead receives the answer, it can close the worker’s pane:

```bash
ae @my-app retire checker
```

The [spawn helper](../reference/helpers.md) uses the session folder unless you choose another with `--dir <absolute path>`.
Outside a session, a helper needs a session name. If no session has the name `state`, the bare helper `ae state` exits with code 2.

</details>

## Check on agents without attaching

```bash
ae list                 # running sessions with per-agent health
ae list --needs-attn    # only the ones needing you
ae next                 # name the top session needing attention
```

Inside a session, `peek <agent>` shows one agent's recent output.

## Finish up

```bash
ae end my-feature       # archive its memory, then clean up (a --copy/--worktree session commits and pushes to ae/my-feature first)
ae rm my-experiment     # same as ae end
```

Both forms leave the working directory clean — session state was always in `~/.ae/sessions/`, not in your repo.

Before it removes that state, `ae end` **archives the session's memory** — goal, memo,
event log, request payloads — to `~/.ae/archive/<session-uuid>/`, and prints the id and
path. The archive is mandatory: if it cannot be written, the end fails and nothing is
deleted. See what it would contain first, without ending anything:

```bash
ae archive preview my-feature      # stdout is the digest; writes nothing
```

Pick it up later in a fresh session — the new lead is told to read the digest before it
starts:

```bash
ae my-feature-2 --from <archive-uuid>
```

When the agent is out of context but the *work* isn't, do both in one move — archive, end,
and relaunch the same name continuing from that archive:

```bash
ae reboot my-feature              # asks the main agent for a handover first
ae reboot --digest-only my-feature  # skip the ask; the digest is the handover
```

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
- `~/.ae/sessions/<name>/peek _events 80` → snapshot view from any pane

The optional [watchdog](../internals/watchdog.md) shares that window — when enabled it adds a `_watchdog` pane with per-cycle decisions.

## Multi-agent at start

If you want more than one agent up immediately, list workers in config:

```toml title="~/.ae/config"
[roster]
lead = fable52h
reviewer = astra63h
tester = opencode

[workspace]
main = lead
workers = reviewer, tester
```

Or just tell your main agent to spawn them once you're attached. Either way, every agent gets the session's workspace context through its harness's supported launch channel.
