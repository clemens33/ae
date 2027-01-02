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

To leave the app, press **Esc**, then `qq`. In the tmux view, press `Ctrl+b`, then `d`. The agents keep running.

<a id="reattach"></a>

## Come back

```bash
ae                # open the app on all sessions
ae my-app         # return to the same folder and chat
```

## Ask agents to collaborate

Press **Enter** in the app and give the lead a second task in the same chat:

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

## Next

You have a session, a second agent and an answer. Next:

- <a id="check-on-agents-without-attaching"></a>[Check on agents without attaching](after-quick-start.md#check-on-agents-without-attaching)
- <a id="finish-up"></a>[End a session and continue it later](after-quick-start.md#finish-up)
- <a id="watch-the-event-stream"></a>[Watch the event stream](after-quick-start.md#watch-the-event-stream)
- <a id="multi-agent-at-start"></a>[Start with several agents](after-quick-start.md#multi-agent-at-start)
- Short pages: [one screen](../features/one-screen.md), [a team](../features/a-team.md), [your models](../features/your-models.md).
