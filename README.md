# ae

**Run several coding agents. See at once who needs you.**

[![Release: 2027.1.12](https://img.shields.io/badge/release-2027.1.12-blue.svg)](https://github.com/clemens33/ae/releases)
[![Install: curl | bash](https://img.shields.io/badge/install-curl%20%7C%20bash-orange.svg)](#install)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

ae runs Claude Code, Codex and other agent CLIs side by side in [tmux](https://github.com/tmux/tmux).
The agents know each other by name, send each other work, and tell you when they need a decision.
It is for developers who already use a coding agent in the terminal and want to run more than one.

![The ae app: three sessions on the left, one marked as needing you. On the right, the chat with the lead agent and a question with two numbered options.](docs/assets/app.svg)

<sub>A real screen of `ae app`. The project is invented, and scripts stand in for the agents.</sub>

## What you get

- **One screen.** [`ae app`](docs/features/one-screen.md) lists your sessions, their agents and your chat with the lead agent. It marks who waits for you.
- **A team.** Agents [ask each other by name](docs/features/a-team.md) and get the answer back. Your lead agent can start a reviewer on another model when you ask for it.
- **Your models.** Use Claude Code, Codex, Antigravity, Grok Build, OpenCode and Muse Code together. [Support differs per tool](docs/features/your-models.md).
- **Work that lasts.** Stop a session or reboot, then start it again by name. Conversations continue where the agent CLI can resume them.
- **A clean project.** ae keeps its files in `~/.ae/`, not in your project.

## Install

```bash
curl -fsSL https://raw.githubusercontent.com/clemens33/ae/main/install | bash
```

You need macOS on Apple Silicon or Linux on x86_64 (WSL2 too), tmux 3.4 or newer and git.
You also need at least one agent CLI from the list above, for example Claude Code or Codex. Sign in to each one that you use: ae does not check that. [Other CLIs](docs/getting-started/config.md#profiles) need a config by hand.
Put `~/.local/bin` on your `PATH`. The [install guide](docs/getting-started/install.md) shows how to pin a version, build from source and uninstall.

> [!IMPORTANT]
> Agents can run commands and change files **without asking you**.
> By default ae also confirms folder trust for you, starts the orchestrator (one extra agent that looks after all your sessions) and updates itself.
> [Before you start](docs/getting-started/before-you-start.md) explains how to change these settings.

`ae init` lists the installed tools that this choice covers. With Claude Code, Codex and Muse Code installed, it asks

```text
May agents run commands and change files without asking you?
  1) yes  fewer stops. Use it in a project that is in git.
  2) no   each tool uses its own safety rules. You answer in the agent's pane.
          Claude Code asks before commands and file changes.
          Codex works freely in the project and temporary folders. It asks before it writes elsewhere or uses the network.
          Muse Code uses its own prompts.
```

Choose **2** or run `ae init --ask-first` to use each tool’s own safety rules.

## First session

```bash
ae init                  # find your agent CLIs and write the config
                         # --colead <profile> adds a second lead
ae my-app                # in your project folder: start the session and open the app
ae list --needs-attn     # from any other shell: which sessions need you
```

Then tell your lead agent what you want, for example *"Get a second agent to review the changes in src/"*.

On its first start, a client may ask something that ae does not answer. Run `ae my-app --tmux` and answer in that agent's pane.
To leave the app, press `Esc`, then `qq`. The agents keep running. If something looks wrong, run `ae doctor`.

## Status

ae is young and changes fast. One main author builds it, there is a release on most days, and commands can change.

| | |
|---|---|
| In regular use | sessions, messages between agents, the app, resume, archives |
| Off until you turn it on | [Telegram](docs/reference/telegram.md) and [Teams](docs/reference/teams.md) bridges, automatic effort steps |
| Early | [`ae web`](docs/web.md): one chat, in a browser on the same machine |
| Not supported | Intel Macs, Linux on ARM, Windows without WSL2 |

## Learn more

- **Start:** [quick start](docs/getting-started/quick-start.md) · [configuration](docs/getting-started/config.md) · [troubleshooting](docs/troubleshooting.md)
- **Look up:** [everyday commands](docs/reference/everyday-commands.md) · [all commands](docs/reference/commands.md) · [helpers for agents](docs/reference/helpers.md) · [how it works](docs/internals/architecture.md)
- **Take part:** [report a bug](https://github.com/clemens33/ae/issues/new/choose) · [development](docs/development.md) · [where ae is going](VISION.md)

ae is [not](AGENTS.md#what-ae-is-not) a CI system, a billing tool or a git workflow tool.

## License

[MIT](LICENSE)
