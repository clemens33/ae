# One screen

`ae app` shows all your sessions in one terminal window. A session is one piece of work with its own agents.
You see who works, who is finished and who waits for you. You write to the lead agent of a session in the same window.

[![The ae app: three sessions on the left, one marked as needing you. On the right, the chat with the lead agent and a question with two numbered options.](../assets/app.svg)](../assets/app.svg)

*Real screens of `ae app`. The project is invented, and scripts stand in for the agents.*

## Open it

```bash
ae my-app    # start or resume this session
ae           # see all your sessions
```

The list of sessions needs a window of at least 90 columns and 20 rows. A smaller window shows only the chat, down to 40 columns and 8 rows:

![The ae app in a narrow window: only the chat of one session, with the lead agent's answer and its question.](../assets/app-phone.svg)

## Five keys

| Key | What it does |
|---|---|
| `↓` / `↑` | Selects the next or previous session |
| `!` | Goes to the next session that needs you |
| `Enter` | Starts a message to the lead agent. While you write, it sends the message |
| `Esc` | Stops writing. The app keeps your text |
| `qq` | Leaves the app. Your agents keep running |

While you write, letters are text. So press `Esc` until the last row says `Enter writes`, then press `q` twice within two seconds.
Press `?` outside the write box for the list of all keys.

## When an agent needs you

The session gets the mark `⚠`, and the top of its chat shows the question. Press `!`, then `Enter`, and write your answer.
Some questions come from the agent CLI itself, for example a login. Answer those in the agent's own pane: run `ae my-app --tmux`.

**How it works:** [the app in full](../app.md), with every key, mark and setting.
