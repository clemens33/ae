# Claude "/clear to save" hint capture

`H-idle-classic-2.1.354-80cols.txt` is the bottom of a real idle Claude seat
(Opus 5.5, classic renderer, 80 columns, tmux 3.7b) read through a read-only
pane capture on 2026-12-23 at about 03:27 UTC. The Claude Code release is the
installed binary's (`claude --version` says 2.1.354); the seat's own release
was not read. The seat had finished its turn and its input box was empty.

Claude draws the hint `new task? /clear to save <n> tokens` right aligned in
the row directly under the mode row. It ends two cells before the right edge of
the rules, exactly where the auto-compact counter ends (`unknownframe/`).

The transcript text, the cost and the percentages are synthetic or masked and
kept only to preserve the drawn shape. The status row stays cut at 80 columns
as drawn. The hint row is verbatim, including its count (`173.4k`).

Not measured: the same hint ABOVE the input box rule. A second seat drew it
there at about 03:25 UTC (with a background shell running), but its capture
was not taken before the hint went away. That placement stays unread, and the
tests pin it as unknown.
