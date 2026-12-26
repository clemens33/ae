# Claude Code's resume question ("Resume from summary")

Captured on macOS on 2026-12-26 with the real client in private probes: a private
tmux server (`-S`), status off, `env -i` with a scratch HOME and `CLAUDE_CONFIG_DIR`,
a synthetic conversation of four turns with a synthetic saved summary, no real login
and no real API. `capture-pane -p` once two 1 s captures in a row were equal. The
random suffix of the probe folder is scrubbed to `0000`, the same length.

| Fixture | Frame |
|---|---|
| `claude-resume-summary-2.1.358-{39x23,80x24,120x40,180x50}.txt` | the question, first option selected; rule to hint 14, 11, 10 and 10 rows |
| `claude-resume-summary-down-2.1.358-80x24.txt` | after ONE Down key: only `❯` moves |
| `claude-resume-summary-entered-2.1.358-80x24.txt` | after Enter on option 1: compacted, empty composer |
| `claude-resume-summary-full-2.1.358-80x24.txt` | after Down and Enter: the full conversation, empty composer |
| `claude-resume-summary-2.1.{352,357}-120x40.txt` | the same question in two older clients |

The client asks when the conversation has a saved summary, its last message is at
least 70 minutes old and it holds at least 100,000 tokens. Esc keeps the full
conversation. A bare digit chooses at once, so nothing may be typed into this screen.

**Load-bearing:** one full-width `─` rule and no composer; the title row
`This session is <age> old and <n>k tokens.`, whose age and size vary and which wraps
at 39 columns; three NUMBERED options; the hint `enter to confirm · esc to cancel` as
the last non-blank row. Other Claude dialogs end on that hint too, so it proves
nothing alone.
