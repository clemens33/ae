# Composers that hold a pasted payload

Each `<name>.esc` is the `capture-pane -p -e` of a harness composer after ae's own paste path (`load-buffer`, then
`paste-buffer -d -p`), before any Enter. `<name>.txt` is the exact payload, synthetic text. Pane 120x40, private tmux
server, scratch config, no login, 2026-11-28: claude 2.1.332 and codex 0.172.0.

| Frame | What it shows |
|---|---|
| `*-words` | soft wraps at blanks: the one blank is not drawn |
| `*-longtoken` | a token longer than a row: claude cuts it after the words before it, codex starts it on a new row |
| `*-exact` | a first row that ends at the last text column (claude keeps two columns free, codex one) |
| `*-blank`, `*-lead` | a blank line, and a line that starts with blanks |
| `codex-hyphen`, `codex-slash`, `codex-dbl` | codex also ends a row after `-`, `/` and an em dash when the next piece does not fit; two blanks at a wrap are not drawn |
| `codex-wide` | two-cell characters |
| `codex-limit` | 1421 characters, drawn as the chip `[Pasted Content 1421 chars]` |

The chip counts behind `tool::PasteChip`, measured the same way: claude counts CR plus LF characters (LF, trailing LF,
CRLF and lone CR payloads) and folds above two of them; codex counts Unicode scalar values (umlauts, emoji and CRLF).

## Where a row ends (`wraps-*`, `breaks-*`)

Recorded in the same way on 30 December 2026: private tmux server, scratch config, no login, a paste without Enter. The
clients are claude 2.1.358 and codex 0.180.0, in panes of 39, 40, 80, 100 and 160 columns.

| File | What it holds |
|---|---|
| `wraps-<client>-<version>.txt` | texts, and the rows that the client drew for each of them |
| `breaks-codex-0.180.0.txt` | the signs beside which codex ends a row, in 40 columns |
| `<client>-<text>-<version>-<columns>x<rows>.esc` | four whole screens. Their texts are in `wraps-*` under `real` |

A text in `wraps-*` has a head `@ <columns> <family> <name>`, then `> <text>|` with `\n` for a line break, then `| <row>`
for each row, or `|` for an empty one. Texts of one family differ in few places. Blanks at the end of a row are not
drawn, so they are not in the rows.

A line in `breaks-*` has four parts with a tab between them: `<room>`, `<probe>`, `<kept>` and `<signs>`. The pasted text
was a word of `z` that leaves `<room>` cells of the row after one blank, then the probe with one of the signs in place of
`¤`, then ` ab`. `<kept>` is the part of the probe that stayed on the first row.
