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

The Claude Code and Codex profiles that `ae init` writes turn permission prompts off. For Claude Code the flag is
`--permission-mode bypassPermissions`. For Codex it is `--yolo`, which also turns the Codex sandbox off.
Such an agent can run commands and change files without asking you first. ae does not put agents in a sandbox.

To keep the prompts, open `~/.ae/config` after `ae init` and before the first session.
Add a profile without the flag. Then replace the `lead` line and add two lines under `[workspace]`.
This example uses Claude Code. If you have only Codex, write `careful = "codex"`:

```toml title="~/.ae/config"
[profiles]
careful = "claude --model claude-opus-5-6 --effort high"

[roster]
lead = careful

[workspace]
auto_trust = off
orchestrator_autostart = off
```

Codex without the flag asks less than you may expect. In a git project that you trust, it still edits files and runs commands in its workspace without asking: the project folder and temporary folders such as `/tmp`.
It asks before it edits files outside that workspace or runs a command that needs the network. This is the default of Codex; your own Codex settings can change it. See [the Codex page on approvals](https://learn.chatgpt.com/docs/agent-approvals-security).

- `auto_trust = off`: you answer the question "Do you trust this folder?" yourself. By default ae says yes for you.
- `orchestrator_autostart = off`: no second agent starts with your first session. By default the orchestrator does, and its profile does not ask either.
- An agent that your lead starts uses its own profile. Remove the flag there too.
- Check the project too. If it has a file `.ae/config`, its `[roster]` and `[profiles]` entries replace yours. Read that file before you start ae in a project from somebody else.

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
