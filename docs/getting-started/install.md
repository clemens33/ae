# Install

Read [Before you start](before-you-start.md) first. It says what agents may do without asking you.

ae has one public command: `~/.local/bin/ae` is a symlink straight to an immutable,
versioned Rust core binary. There is no wrapper in between.

## Requirements

- [tmux](https://github.com/tmux/tmux) 3.4 or newer (Ubuntu 24.04 and Homebrew both package one that clears the floor)
- On tmux 3.8, `ae doctor` warns: a right-click menu shows on every terminal that views its window ([details](../troubleshooting.md))
- [git](https://git-scm.com/)
- `curl`, `tar` and `sha256sum` or `shasum`, for the installer; any bash runs it, including macOS's stock 3.2
- At least one AI coding agent CLI on `PATH` (Claude Code, Codex, agy (Antigravity), Grok (Grok Build), OpenCode, Muse (Muse Code), or any other)

## One-line release install

```bash
curl -fsSL https://raw.githubusercontent.com/clemens33/ae/main/install | bash
```

It supports macOS Apple Silicon (`darwin-arm64`) and Linux x86_64, including
WSL2. Intel macOS, Linux ARM, and Windows/MSYS are rejected. The bundle and
`SHA256SUMS` are downloaded to temporary files and verified before extraction;
the matched three-member set — `ae-core`, `install`, and `SHA256SUMS` — is then
published read-only under `~/.ae/versions/<V>/` (the version directory and its
executable members 0555, the manifest 0444, so nothing can write through them
once installed), and `~/.local/bin/ae` is pointed straight at that version's
`ae-core` — a plain symlink, and the only pointer: there is no separate
`core/current` or `~/.ae/current` to keep in sync. Switching versions later is
one atomic rename of that symlink. Make sure `~/.local/bin` is on your `PATH`.
To install a specific release, put the version on the right of the pipe.

```bash
curl -fsSL https://raw.githubusercontent.com/clemens33/ae/main/install | AE_VERSION=2026.8.2 bash
```

Discover installed agent harnesses and write the starting config:

```bash
ae init
```

The command resolves only the six supported client executables and the legacy Gemini CLI executable, superseded by agy (`claude`, `codex`, `grok`,
`agy`, `opencode`, `gemini`, `muse`) on `PATH`; it exits 1 when none is found. It does not run a
harness, inspect login state, access the network, or infer model availability. It asks for a harness, model and
effort for the lead, the optional colead and the orchestrator. Next you choose whether agents
may run commands and change files without asking you. Then you choose a palette.
With Claude Code and Codex installed, Enter selects `claude-opus-5-6` at `high` for the lead,
no colead and `gpt-6.3-astra` at `medium` for the orchestrator. You can edit these choices in
`~/.ae/config`. In a non-interactive shell, `ae init --yes` lets agents act without asking you.
Use `ae init --yes --ask-first` to use each tool’s own safety rules.
Codex works freely in the project and temporary folders. It asks before it writes elsewhere or uses the network.
Use `--lead-*`, `--colead-*`, `--orchestrator` and `--palette` to select the seats and palette.

By default ae answers the folder-trust question of Claude Code, Codex and agy for you. If a client asks for something else on first launch, run `ae my-app --tmux` and answer in its pane.

## Build from source

Prerequisites: [rustup](https://rustup.rs/) and [just](https://github.com/casey/just) installed; then run `just rust-setup` once to provision the pinned toolchain.

```bash
git clone https://github.com/clemens33/ae.git ~/.local/share/ae
cd ~/.local/share/ae
just install
```

`just install` builds and installs on any supported machine, a MacBook included.

This runs the same canonical installer from a checkout, publishing a versioned immutable artifact under `~/.ae/versions` and atomically pointing `~/.local/bin/ae` at that version's `ae-core`. It compiles a native binary for this machine; the Linux release bundle is a static musl build.

## Verify

```bash
ae doctor
```

Walks a fixed checklist: tmux/git on `PATH`, config file, registered agent executables, sessions directory, and so on. The bash-version row went with ae's last bash; what doctor checks about the core itself is that a PUBLISHED one is not writable. Prints `OK / WARN / FAIL` per line and exits non-zero if anything failed.

## Start sessions at Mac login

This option is off by default. Run `ae login-start on` with the installed command to
restore eligible sessions and start the configured orchestrator without opening a terminal.
It starts at your next login. After a restart with FileVault on, somebody must unlock the disk first.

Use [`ae login-start status`](../reference/commands.md#ae-login-start) to check the last run.
Run `ae login-start off` to remove the login item before you uninstall ae. Running sessions continue.

## Upgrading

```bash
ae upgrade
```

`ae upgrade` downloads the latest release (or an `AE_VERSION` pin), verifies checksums before extraction, publishes a new immutable version read-only under `~/.ae/versions/<V>/`, then atomically repoints `~/.local/bin/ae` directly at that version's `ae-core`. The whole of that is the core's own code — it needs nothing on the machine but `tar`, and works on an installed generation that is otherwise too broken to run.

Sessions, running or stopped, are migrated and relinked in the same publish (see [upgrade](../upgrade.md)): their helper links re-render, and the watchdog and Telegram bridge restart on the new core. A stopped session the migration chain cannot place is reported and skipped untouched. Agent panes are never touched.

## Uninstall

On macOS, if you enabled [login start](#start-sessions-at-mac-login), run `ae login-start off` first.

Stop any active bridges with `ae telegram stop` or `ae teams stop`.
Stop `ae web` with Ctrl+C in its terminal. If you started it from the app, [attach to its session](../web.md#started-by-the-app) first.

Wait for your agents to finish. From a terminal outside ae, stop all sessions and confirm with `y`:

```bash
ae stop all
ae list
```

Continue only when `ae list` confirms that no sessions are running. Remove the command:

```bash
rm ~/.local/bin/ae
```

To free the disk space too, give yourself write permission on the read-only versions and remove them:

```bash
chmod -R u+w ~/.ae/versions
rm -r ~/.ae/versions
```

Your config, session history and shared memory stay in `~/.ae/`.
