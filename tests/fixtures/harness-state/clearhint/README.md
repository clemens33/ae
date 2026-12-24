# Claude "/clear to save" hint captures

Claude draws the hint `new task? /clear to save <n> tokens` right aligned at
its input box. It ends two cells before the right edge of the rules, exactly
where the auto-compact counter ends (`unknownframe/`). The renderer decides the
row, as measured with Claude Code 2.1.354 and 2.1.357 at 80 columns:

- The classic renderer draws it in the row directly under the mode row.
- The fullscreen renderer draws it in the row directly above the upper rule,
  with no blank row between.

## Under the mode row

`H-idle-classic-2.1.354-80cols.txt` is the bottom of a real idle Claude seat
(Opus 5.5, classic renderer, 80 columns, tmux 3.7b) read through a read-only
pane capture on 2026-12-23 at about 03:27 UTC. The Claude Code release is the
installed binary's (`claude --version` says 2.1.354); the seat's own release
was not read. The seat had finished its turn and its input box was empty.

The transcript text, the cost and the percentages are synthetic or masked and
kept only to preserve the drawn shape. The status row stays cut at 80 columns
as drawn. The hint row is verbatim, including its count (`173.4k`).

## Above the box

The six `above-*.esc` files are raw, unedited `capture-pane -p -e` output of
2026-12-23 (tmux 3.8, fullscreen renderer). Each name gives the state, the
Claude Code release and the pane size. No row is masked, and a background shell
was running only in the last one.

- `above-idle-fullscreen-2.1.354-80x24.esc`: finished turn, empty box.
- `above-idle-fullscreen-2.1.354-120x40.esc`: the same, wide.
- `above-idle-fullscreen-2.1.357-80x24.esc`: the same, newer release.
- `above-draft-fullscreen-2.1.354-80x24.esc`: a draft typed after the hint.
- `above-shellmode-fullscreen-2.1.354-120x40.esc`: `!` typed after the hint.
- `above-shell-running-fullscreen-2.1.354-80x24.esc`: finished turn, empty box,
  one background shell (`sleep`) still running. With or without the hint,
  `classify` returns `Idle` so the seat can receive messages. The stop proof
  and the auto reseat hold both read the `N shell` cell of the mode row.

The unmodified installed vendor binary drew them in a private tmux server, with
a scratch home and config directory and without a login:

- A dummy API key and `ANTHROPIC_BASE_URL` pointed it at a small stub server on
  127.0.0.1. The stub streamed the synthetic reply and reported 173400 input
  tokens. The hint text comes from the binary, not from the stub.
- `CLAUDE_CODE_IDLE_THRESHOLD_MINUTES=1` and
  `CLAUDE_CODE_IDLE_TOKEN_THRESHOLD=1000` made the hint appear after about one
  minute. The default thresholds were not measured.
- The `🧠` status row is synthetic text that a `statusLine` command in the
  scratch `settings.json` printed. The binary drew the frame around it.

Limits of these captures:

- A live seat with a login could draw the row differently.
- There is no running frame with the hint: the binary removed it in a running
  turn and in the `/model` dialog. No usage limit was provoked.

The tests therefore compose the busy, dialog, usage-limit, titled and
quoted-hint frames from measured frames plus the measured hint row.
Those compositions are synthetic, not captures.
