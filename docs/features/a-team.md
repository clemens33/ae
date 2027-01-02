# A team

You talk to one agent, the lead. The lead can start other agents and give them work.
Each agent has a name. Agents ask each other by name, and ae brings the answer back to the agent that asked.

![The tmux view of one session: the lead agent has asked the reviewer to read its changes and has fixed what the reviewer found. The bar below names both agents.](../assets/tmux-phone.svg)

*A real screen of `ae harbor --tmux`. The project is invented, and scripts stand in for the agents.*

## Ask for a second agent

A new session has only the lead, unless you choose more agents during setup. Write to the lead:

<div class="request" markdown="1">

```text
Start a second agent named reviewer. Ask it to review the changes in src/. It must not change files. Tell me what it finds, then retire it.
```

</div>

The lead runs the ae commands for you. More agents use up your subscriptions faster.

## Look over their shoulders

Run these commands in any other terminal. You do not need them for daily work.

| Command | What it does |
|---|---|
| `ae list` | Shows your running sessions and the state of each agent |
| `ae list --needs-attn` | Shows only the sessions that need you |
| `ae @my-app peek reviewer` | Prints the newest output of the agent `reviewer` |
| `ae @my-app requests all` | Shows which questions between agents are open or answered |
| `ae my-app --tmux` | Opens the session in tmux, where each agent has its own pane. Leave it with `Ctrl+b`, then `d` |

## What ae does and does not do

- ae gives each request an ID. An unanswered question stays in the list of requests.
- ae starts no reviewer by itself. You or your lead agent decide that.
- All agents of a session work in the same folder unless the lead chooses another one. Tell them who may change which files.

**How it works:** [the commands that agents use](../reference/helpers.md) and [how a lead shares out work](../reference/delegation.md).
