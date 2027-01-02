---
title: Run a team of coding agents in tmux
description: ae runs Claude Code, Codex and other agent CLIs side by side in tmux. They message each other by name and tell you when they need you.
template: home.html
hide:
  - navigation
  - toc
  - path
---

# ae

**Run several coding agents. See at once who needs you.**

[![Release: 2027.1.12](https://img.shields.io/badge/release-2027.1.12-blue.svg)](https://github.com/clemens33/ae/releases)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](https://github.com/clemens33/ae/blob/main/LICENSE)

ae runs Claude Code, Codex and other agent CLIs side by side in [tmux](https://github.com/tmux/tmux).
The agents know each other by name, send each other work, and tell you when they need a decision.

![The ae app: three sessions on the left, one marked as needing you. On the right, the chat with the lead agent and a question with two numbered options.](assets/app.svg)

A real screen of `ae app`. The project is invented, and scripts stand in for the agents.

> `ae init` asks **“May agents run commands and change files without asking you?”**
> Choose **2** or run `ae init --ask-first` to use each tool’s own safety rules.
> Codex works freely in the project and temporary folders. It asks before it writes elsewhere or uses the network.
> By default ae also confirms the folder-trust question for you, starts a second agent (the orchestrator), and updates itself.
> [Before you start](getting-started/before-you-start.md) shows how to change each of these.

## Why ae

- **One screen.** [`ae app`](features/one-screen.md) lists your sessions, their agents and your chat with the lead agent. It marks who waits for you.
- **Agents talk to each other.** They [send messages by name](features/a-team.md), ask each other questions and can start new agents.
- **Work that lasts.** Stop a session or reboot, then start it again by name. Conversations continue where the agent CLI can resume them.
- **One agent over all sessions.** The [orchestrator](reference/commands.md#ae-orchestrator) reads your sessions and relays for you. With the optional [Telegram bridge](reference/telegram.md#talking-to-the-orchestrator) you can talk to it from your phone.
- **A clean project.** ae keeps its files in `~/.ae/`, not in your project.

## Works with

- [Claude Code](https://docs.anthropic.com/en/docs/claude-code)
- [Codex](https://github.com/openai/codex)
- agy (Antigravity), the successor of Gemini CLI
- [Grok Build](https://github.com/xai-org/grok-build)
- Muse Code
- [OpenCode](https://github.com/anomalyco/opencode)
- Other agent CLIs, with a config by hand and without most integrations

[Your models](features/your-models.md) shows what each tool can do.

## Next

- [Before you start](getting-started/before-you-start.md)
- [Install ae](getting-started/install.md)
- [Quick start](getting-started/quick-start.md)
- [Configuration](getting-started/config.md)
- [The app](app.md), [the chat](chat.md) and the [message board](board.md)
- [Everyday commands](reference/everyday-commands.md) and [all commands](reference/commands.md)
- [Status and support](project/status.md)
