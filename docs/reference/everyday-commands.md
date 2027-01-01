# Everyday commands

These 15 commands are enough for most days. The [full list](commands.md) has every command and option.

## Start

| Command | What it does |
|---|---|
| `ae init` | Finds your agent CLIs and proposes or writes the config |
| `ae my-app` | Starts, resumes or reattaches the session `my-app` and opens the app on it |
| `ae my-app --tmux` | The same, in the tmux view, where each agent has its own pane |
| `ae` | Restores crashed sessions and opens the app on all your sessions |

## See what happens

| Command | What it does |
|---|---|
| `ae list --needs-attn` | Lists the sessions that need attention |
| `ae next --attach` | Jumps to the first session that needs attention |
| `ae brief my-app` | Shows the goal, the newest notes, each agent's state and who waits for you |
| `ae chat my-app` | Shows the chat of one session as text |
| `ae quota` | Shows the stored quota readings of your configured accounts |

## Change a session

| Command | What it does |
|---|---|
| `ae stop my-app` | Pauses the session. `ae my-app` resumes it |
| `ae end my-app` | Ends the session for good: archives its memory and removes its state. If the session started with `--copy` or `--worktree`, ae also [commits new work, and pushes it if `origin` exists](commands.md#ae-end--ae-rm) |
| `ae orchestrator` | Starts or reattaches the one agent that looks after all sessions |

## Look after ae

| Command | What it does |
|---|---|
| `ae doctor` | Checks your machine and the config |
| `ae upgrade` | Installs the newest release. Running agents stay |
| `ae version` | Shows the installed version |
