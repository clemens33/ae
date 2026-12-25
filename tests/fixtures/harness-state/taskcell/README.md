# Claude Code background tasks

These are whole, unedited `tmux capture-pane -p -e` frames from Claude Code
2.1.358. Each pair shows the same work at two widths after the main turn
returned. Claude displays a waiting message while the agent runs.

| Work | 120 columns | Narrow pane |
|---|---|---|
| Monitor | `1 monitor` | 38 columns, `1 monit` |
| Shell and monitor | `1 shell, 1 monitor` | 47 columns, `1 shell, 1 monit` |
| Agent and shell | `2 background tasks` and an agent block | 38 columns, `2 backg` and the block |
| Agent alone | No count. Below the mode row, `⏺ main` then `◯ general-purpose  Wait for timer` and elapsed time | 38 columns, the description ends in `Wait for t…` |
| Agent finished | The block disappears. The mode row ends in `/tasks to see subagents` | 62 columns, `/tasks to…`. At 51 columns only the separator remains after the key hint. |

The private tmux 3.8 server used a scratch home for each session, fullscreen
rendering and a synthetic status line. The installed CLI used a loopback
Messages stub with dummy credentials. No account or model supplied the text.
The stub requested a background Bash sleep, a Monitor sleep or a background
Agent with a delayed reply, alone or in pairs. The completion control used
a 12-second reply delay. The clock, task IDs and elapsed times are as drawn.

## Agent controls

The second probe supplied a custom agent type named `timer-probe` through
`--agents`. The lone agent still drew `⏺ main` and `◯ timer-probe`. With two
agents, the first agent to finish disappeared from the block. The other
agent stayed below `main` beside a mode row that also offered `/tasks`.

The chooser replaces the mode row. Its cursor moves from `❯ ⏺ main` to
`❯ ◯ timer-probe`. Opening the agent reverses the marks to `◯ main` and
`❯ ⏺ timer-probe`. Even after the reply, the open view keeps both rows and
the stop stays on hold. Returning to main removes the block.

After completion in the main view, we resized one pane from 50 through 28
columns, one column at a time. At 50 and 49 the key hint stood alone.
At 48 through 33 the pane cut the `/tasks` hint. At 32 only `· …` remained.
At 31 and 30 the mode ended with a bare `·`, indistinguishable from a cut
shell count. **The bare separator holds a stop even after completion.**
At 29 and 28 the mode stood alone. The 31 and 32 column frames pin the boundary.
