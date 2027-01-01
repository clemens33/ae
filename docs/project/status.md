# Status and support

## In one paragraph

ae is young and changes fast. One main author builds it. There is a new release on most days.
There is no promise that commands or the config stay the same.

## What to expect from each part

| Part | State |
|---|---|
| Sessions, messages between agents, `ae app`, `ae list`, resume, archives | In regular use |
| macOS on Apple Silicon, Linux on x86_64 | Tested before a release |
| WSL2 | Supported by the installer, no test run of its own before a release |
| Claude Code and Codex | The deepest support |
| Antigravity, Grok Build, OpenCode, Muse Code | Supported, each with gaps ([table](https://github.com/clemens33/ae/blob/main/docs/reference/contract.md#agent-tool-capabilities)) |
| Telegram and Teams bridges, automatic effort steps | Off until you turn them on |
| `ae web` | Early: one chat, one machine |
| Intel Macs, Linux on ARM, Windows without WSL2 | Not supported |

## Versions

A version is a date and a counter: `2027.1.4` is the fourth release of January 2027.
ae upgrades itself by default. Your agents keep running during an upgrade.
To stay on one version, set `auto_upgrade = off` under `[workspace]` in `~/.ae/config`, and install that version:

```bash
curl -fsSL https://raw.githubusercontent.com/clemens33/ae/main/install | AE_VERSION=2027.1.4 bash
```

## Help

- Something is broken: run `ae doctor`, then open a [bug report](https://github.com/clemens33/ae/issues/new/choose).
- One person answers. An answer can take a while, and some requests get a no.
- A security problem: do not open an issue. Use [private reporting](https://github.com/clemens33/ae/security/advisories/new).

## Licence

ae is free and open source under the [MIT licence](https://github.com/clemens33/ae/blob/main/LICENSE).
