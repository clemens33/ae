# Captured compact claude folder-trust frames (2.1.332)

`claude-2.1.332-<variant>-<columns>x<rows>.history.txt` are REAL frames, captured on macOS on 2026-11-30 in a
private tmux 3.7b server (status off), `capture-pane -p` with scrollback. Each started claude 2.1.332 in a scratch,
never-trusted folder with a scratch HOME and config home, with no login and no model turn, and was closed with Esc.
Yes was never confirmed. Only the folder row is scrubbed, to `/tmp/claude-trust-probe` or
`/tmp/claude-home-trust-probe`.

| Variant | Launch environment |
|---|---|
| `plain` | a project folder with no settings |
| `home` | cwd is HOME, default config home, a hook in `~/.claude/settings.json` |
| `homehooks` | cwd is HOME, `CLAUDE_CONFIG_DIR` elsewhere, the same hook |
| `homehooks-…-yes` | the same after one Down, then closed with Esc |
| `settings` | a project folder whose `.claude/settings.json` allows `Bash(ls:*)` |

**What 2.1.332 does.** It draws the spaced block when that block fits the pane's height, and otherwise the whole
compact block: no blank row between the heading and the options, one before the options, one before the hint. In 240
frames (four variants, 30, 39, 50, 60, 80 and 120 columns, ten heights from 15 to 40 rows) no frame separates only some
paragraphs. Every paragraph starts on its own row, so do the permission list, its notice and the hooks warning, and
`Security guide` is its own row. The words are those of 2.1.330, which draws the spaced block at every size (216
frames). At 30 columns the hint wraps, in both layouts.

The files without a version in their name are the frozen acceptance frames (`README.md`).
