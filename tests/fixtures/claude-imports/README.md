# Claude Code's question about CLAUDE.md imports

Frames of the real claude 2.1.358, captured on macOS on 2026-12-30 in private probes: a private tmux
3.8 server, status off, `env -i` with a scratch HOME and `CLAUDE_CONFIG_DIR`, the pane's own `TERM`,
`TERM_PROGRAM`, `TERM_PROGRAM_VERSION`, `TMUX` and `TMUX_PANE`, no login and no turn. claude was
started in the subfolder `sub` of `/private/tmp/wttrust/proj`, whose `CLAUDE.md` holds the one row
`@AGENTS.md`. The scratch settings already trusted that project. It was made for the capture, so
nothing is scrubbed. The blank rows below the hint are cut.

| Fixture | Frame |
|---|---|
| `claude-imports-2.1.358-{39x23,80x24,120x40,160x50}.txt` | `capture-pane -p` at that size |
| `claude-imports-2.1.358-39x23.history.txt` | the same pane, `capture-pane -p -J -S -40 -E -`: the rule stands in the history |
| `claude-imports-yes-2.1.358-80x24.txt` | the 80 column frame after ONE Down key |
| `claude-imports-two-2.1.358-39x40.txt` | a `CLAUDE.md` that imports two files |

**Load-bearing:** a full-width rule, the title, the paragraph about files outside the folder, one row
for each file, the warning, two options without numbers and the hint `enter to confirm · esc to
disable` as the last row. claude asked in the subfolder, and it did not ask in the root folder of the
checkout or of a linked worktree. No and Esc both save the answer for the project, and claude does not
ask again.
