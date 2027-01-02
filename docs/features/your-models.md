# Your models

One session can mix agents from different providers. For example, Claude Code leads and Codex reviews.
ae brings no model. It starts the agent CLIs that you installed, with your own logins.

## Choose at the start

`ae init` finds the installed tools and asks which one leads. From a real run with Claude Code and Codex installed, shortened:

```text
Lead: the agent you talk to
Lead harness [claude] (claude, codex):
Lead model [claude-opus-5-6] (claude-opus-5-6, …):
Lead effort [high] (low, medium, high, xhigh, max):
```

It saves each choice as a *profile*: a name for one tool, one model and one effort, for example `opus56-high`.
You use this name when you want a certain model: “Start a reviewer with the profile `astra63h`.”

## Five commands

| Command | What it does |
|---|---|
| `ae init` | Finds your tools and writes the first config |
| `ae init --colead <profile>` | The same, with a second lead on the profile that you name |
| `ae profiles picture` | Lists your profiles with model and effort |
| `ae quota` | Shows the stored quota readings of your accounts |
| `ae doctor` | Checks your machine and the config |

## What each tool can do

| Tool | Continues a conversation after a stop | ae checks its input box before it sends |
|---|---|---|
| Claude Code | yes | yes |
| Codex | yes | yes |
| Muse Code | yes | yes |
| Antigravity | yes | no |
| Grok Build | yes | no |
| OpenCode | yes | no |

If ae cannot find the old conversation, the agent starts a new one.
Where ae cannot check the input box, a message can meet text that you typed there but did not send.
Claude Code and Codex have the deepest support. CLIs that `ae init` does not recognize need a [profile by hand](../getting-started/config.md#profiles) and get fewer features.

**How it works:** [the full table per tool](https://github.com/clemens33/ae/blob/main/docs/reference/contract.md#agent-tool-capabilities) and the [configuration](../getting-started/config.md).
