# Before you start

Read this page once. It takes two minutes.

## What you need

- A Mac with Apple Silicon, or Linux on x86_64. WSL2 works too.
- [tmux](https://github.com/tmux/tmux) 3.4 or newer, and git.
- For the installer: bash, `curl`, `tar`, and `sha256sum` or `shasum`.
- `~/.local/bin` on your `PATH`.
- At least one agent CLI: Claude Code, Codex, Antigravity, Grok Build, OpenCode or Muse Code. Other CLIs need a config by hand.
- A login in each CLI that you use, and access to the model that you choose. `ae init` checks neither. If Claude Code and Codex are both installed, it proposes Claude Code for the lead and Codex for the orchestrator.

ae brings no model and no account. Your agents use your own subscriptions or API keys, and they use them up.
More agents use more.

## Agents can act without asking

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

With **2**, you decide whether to trust the folder (`auto_trust = off`).
ae also sets `orchestrator_autostart = off`. Run `ae orchestrator` yourself so you can approve its commands.
Other tools keep their own permission settings.

Codex without the flag asks less than you may expect. In a git project that you trust, it still edits files and runs commands in its workspace without asking: the project folder and temporary folders such as `/tmp`.
It asks before it edits files outside that workspace or runs a command that needs the network. This is the default of Codex; your own Codex settings can change it. See [the Codex page on approvals](https://learn.chatgpt.com/docs/agent-approvals-security).

With **1**, the default Claude Code profiles use `--permission-mode bypassPermissions`. Codex and Muse Code use `--yolo`.
In Codex, this also turns the sandbox off. The default Codex orchestrator uses `-a never` to skip approvals.
For scripts, `ae init --yes` selects **1** and `ae init --yes --ask-first` selects **2**.

To change your choice later, edit `~/.ae/config`. Check each profile under `[profiles]` and both switches under `[workspace]`.
Check the project's `.ae/config` too. Its `[roster]` and `[profiles]` entries can replace yours.

Answer the prompts in the agent's own pane: open it with `ae my-app --tmux`.
Start with a project that is in git and that you can restore.

## What ae sends over the network

- ae looks for new releases on GitHub and installs them by itself. Set `auto_upgrade = off` under `[workspace]` in `~/.ae/config` to stop that.
- The Telegram and Teams bridges send chat text to those services. Both are off until you set them up.
- Some quota sources ask the vendor. Each one that needs a key or costs a model call is off until you turn it on.
- Your agents talk to their own model providers, as they do without ae.

ae sends no usage statistics.

## Where ae keeps its files

Session state, messages and archives are in `~/.ae/`. ae does not write them into your project.
By default, `ae end` archives the goal, memos and events of a session before it removes the session.
A session that you started with `--copy` or `--worktree` works in its own copy of the repository. For such a session, `ae end` also commits new work. If the repository has an `origin` and no remote branch has that commit yet, ae pushes it to the branch `ae/<name>`.

Next: [install ae](install.md).
