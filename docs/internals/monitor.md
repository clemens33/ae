# Monitor window

Every ae session has a hidden tmux window named `ae-monitor`. It exists from session start, regardless of whether the watchdog is enabled.

## Panes

| Pane tag | Always present? | What it shows |
|---|---|---|
| `_events` | Yes | Live formatted tail of `events.jsonl` via the `events-tail` helper. |
| `_watchdog` | Only when watchdog is running | Per-cycle decision log from the watchdog body. |

Both panes have input disabled (`tmux select-pane -d`) — read-only inspection only.

## Lifecycle

```mermaid
sequenceDiagram
    participant Launch as ae #lt;name#gt;
    participant Monitor as ae-monitor window
    participant Events as _events pane
    participant Watchdog as _watchdog pane

    Launch->>Monitor: _ensure-monitor (idempotent)
    Monitor->>Events: new-window -d + events-tail
    Note over Monitor,Watchdog: ...time passes...
    Launch->>Watchdog: watchdog start (if enabled)
    Watchdog->>Monitor: split-window above _events
    Note over Watchdog: cycles run, log to pane
    Launch->>Watchdog: watchdog stop
    Watchdog->>Monitor: kill _watchdog pane
    Note over Events: _events keeps streaming
```

## Why the events pane always exists

Earlier the entire `ae-monitor` window was created by `watchdog start` and destroyed by `watchdog stop`. That meant `peek _events` only worked when the watchdog was active. Decoupling them ensures:

- The event stream is always inspectable, even with the watchdog disabled.
- Toggling the watchdog is purely additive — split a pane in, kill a pane out.
- Resume-after-detach always reaches a known state (`_events` pane present).

## Inspecting

`ae next` checks all running sessions. `ae brief` checks the selected sessions only.
`ae list` checks its scope before attention filters. `ae list --stopped` skips running sessions.
Each confirmed gap produces one line on stderr, even with `ae list --json` or `ae list --needs-attn`:

```text
ae: 'my-feature' has no watchdog; run ae watchdog start my-feature.
```

`ae doctor` prints the command in a `watchdog` WARN row on stdout. The checks only warn.
The first three keep stdout, JSON fields, filters and selection. All four keep their exit codes.

ae needs a running session on the recorded server with one `watchdog=true` entry.
If the key is absent, ae checks the older `loop=true` entry. A stale PID file
cannot hide a gap by itself. Two complete tmux listings must agree on panes and tags.
Even a dead pane tagged `_watchdog`, `_shepherd` or `_loop` prevents both the warning
and automatic repair. ae skips both when the setting is off or missing, the start
lock is busy or tmux cannot confirm the gap.

From your terminal:

```text
Ctrl+b w   →   pick ae-monitor
```

From any pane via helpers:

```bash
~/.ae/sessions/<name>/peek _events 80   # snapshot
~/.ae/sessions/<name>/peek _watchdog 80     # inspect the tagged pane
```

The session's `agents` helper also lists `_events` and `_watchdog` as agents (with `_`-prefixed names) so they show up alongside the real agents.

## Status bar

The status bar is **owned by ae** — `_ae_apply_status_bar` bakes both halves at
session creation, resume, rename, and `doctor --refresh`; the watchdog never rewrites
the bar, it only feeds tmux **user options** (interpolated literally — no shell job,
no `#()` parsing — so any branch/status text is safe with zero escaping). Shape:

```text
[ae my-app]  0:leads 1:workers 99:ae-monitor  [~/projects/my-app main*] [watch ● 2/2]
```

- **`status-left`** is the session **name only** (`[ae <session>] `) — tmux's window
  list renders after it over the role-named windows. The name is user text in tmux
  format syntax and is escaped (`#` → `##`, `%` → `%%`), so a session `a#b` renders
  verbatim.
- **`status-right`** carries **location + git branch + watchdog health**:
  `[<path><branch>] [watch …]`. The path(s) (by mode: local one path, copy `→`,
  worktree `⌁`) are static escaped text; the branch + tracked-dirty marker arrives
  live via the `@ae_branch_status` user option (watchdog, each cycle; empty when the
  watchdog is off or outside a repository). The last segment reads
  `@ae_watchdog_status`. After a successful stop it says `watchdog off`. `$HOME` is
  abbreviated to `~`; long paths are left-truncated with a leading `…`; `main*` is
  the branch (or detached short commit), `*` = tracked changes.
- A **second status line** shows the focused pane's `@ae_agent`: tmux renders pane
  borders (which carry the agent name) only in windows with 2+ panes, so a lone
  agent in its own window would otherwise have no visible identity.

The `[watch …]` bracket is watchdog health:

| Glyph | Meaning |
|---|---|
| `●` | All registered agents look healthy |
| `⚠` | One or more agents are stale (waiting in nudge / max-nudges) |
| `✖` | One or more agents are dead |

`2/2` means two watched agent panes are currently okay out of two total. Monitor
panes such as `_watchdog` and `_events` are excluded.

A successful `watchdog stop` restores the Stale mark for the session.
If ae asks you to retry, the bar can still show old values.

## Restarting

`ae doctor --refresh <name>` updates the helpers on disk. Wait for refresh to finish.
To load the new code, start the watchdog again after a successful stop.

```bash
~/.ae/sessions/<name>/watchdog stop
~/.ae/sessions/<name>/watchdog start
```

The `_events` pane survives the restart because `watchdog stop` only kills the `_watchdog` pane.
