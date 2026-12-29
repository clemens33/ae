# What a box holds between ae's paste and its Enter

Frames of Claude Code 2.1.358 and codex-cli 0.180.0, read by
`tests/it/deliver/ownenter_spec.rs`. Each was captured 2026-12-28 or 2026-12-29 with
`capture-pane -p -e` from the real client in a private tmux server. A local stand-in
played its model service, so no account was involved.

The pasted text is ae's own payload for a `send` from an agent named `tui`: the
line `⟦ae:msg from tui⟧`, a line break, and the words. It was pasted as ae does it,
bracketed. The `.txt` files hold the payloads byte for byte, and the spec proves
that ae pastes exactly these bytes.

Panes are 120x40. The `tall` and `-small` frames are 80x24, the `narrow` ones 28x40 and the
`-slim` ones 16x40. Blank rows at the end are cut.

| Payload | Words |
|---|---|
| `plain.txt` | three short words |
| `wrapped.txt` | one paragraph that wraps |
| `long.txt` | many lines, which both clients fold into a chip |
| `single.txt` | one paragraph of 872 characters. With ae's own line above it the payload has one line break, and Claude folds it into `[Pasted text #1 +1 line]`, in the singular |
| `wide.txt`, `emoji.txt`, `rtl.txt` | CJK, emoji, right-to-left |
| `slash.txt` | words that begin like a command |
| `tall.txt` | more rows than an 80x24 box of Claude shows: it clips them |
| `indent.txt`, `list.txt`, `request.txt` | rows that begin with blanks after a line break; `request.txt` has the layout of a review request |
| `ask.txt` | a wrapped row, a blank line and a last row, the layout of a question |
| `rows.txt` | 25 short rows. Codex shows the last 24, or 14 at 80x24, and draws `↑` at the end of the first one |
| `tab.txt`, `tabline.txt`, `columns.txt` | tabs, and runs of blanks that meet a wrap. Claude draws a tab as four blanks, Codex as one |
| `unseen.txt` | a zero-width blank, a mark of direction, a soft hyphen, a no-break blank. No client draws the first three |
| `accents.txt`, `hindi.txt`, `thai.txt` | combining marks. Claude draws the composed letters of `accents.txt`, and neither client draws `hindi.txt` as it was pasted |
| `flags.txt`, `words.txt`, `table.txt` | emoji of several characters; a link and a word that Claude colours; a table |
| `keycap.txt` | two rows that begin with the emoji of a digit. Both clients draw it as pasted |
| `kana.txt`, `hangul.txt` | Japanese and Korean spelled with combining parts, as macOS spells file names. Claude draws the composed letters |
| `bengali.txt`, `tamil.txt`, `telugu.txt`, `gujarati.txt`, `kannada.txt`, `malayalam.txt`, `punjabi.txt`, `sinhala.txt`, `burmese.txt`, `khmer.txt` | scripts whose signs join. Codex leaves letters of its placeholder between them |
| `ohm.txt`, `arabic.txt`, `polytonic.txt`, `compat.txt` | characters that Unicode spells in a second way: the ohm sign, Arabic as macOS spells file names, Greek with an acute, two old forms of kanji. Claude draws the usual spelling |
| `tibetan.txt`, `javanese.txt` | two more scripts whose signs join, for Codex |
| `ansi.txt` | a log line with a colour code. tmux 3.8 draws the escape character as `^[` |
| `code.txt` | a question with a code span and a bold word |

| Frame | What it shows |
|---|---|
| `<tool>-<payload>.esc` | the payload in the box of an idle client |
| `<tool>-clear.esc` | the idle client after that turn, its box empty |
| `<tool>-tall-clear.esc`, `-after.esc` | the same two moments at 80x24 |
| `<tool>-<payload>-small.esc` | the payload in the box at 80x24 |
| `<tool>-narrow-clear.esc`, `<tool>-long-narrow.esc` | the empty box at 28x40, and `long.txt` in it. Its chip does not fit on one row, and each client breaks it at a blank |
| `<tool>-long-slim.esc` | the same chip at 16x40, on three rows |
| `<tool>-long-narrow-words.esc`, `-two.esc`, `-break.esc` | the chip at 28x40, and behind it a word that a person typed, a second text that a person pasted, or a typed line break |
| `claude-unseen-removed.esc` | after the first Enter: Claude took three characters out, kept the rest in the box and asks for a second Enter |
| `<tool>-busy*.esc` | a turn runs: before the paste (`-clear`), pasted, after the Enter (`-after`) |
| `<tool>-compact*.esc` | the client compacts: the same three moments |
| `claude-stash*.esc` | a person stashed a draft (`-clear`), ae pasted, and after the Enter Claude put the draft back (`-after`). The turn stands above it |
| `claude-stash-busy*.esc` | the same while a turn runs. The message is queued, and Claude says so |
| `claude-stash-ask*.esc`, `claude-stash-request*.esc` | a stashed draft again, with a message of many rows |
| `codex-typed-ask*.esc`, `codex-typed-request*.esc` | the same messages in Codex. A person typed new words right after the Enter (`-after`) |
| `claude-stash-code*.esc`, `codex-typed-code*.esc` | the same two exchanges with `code.txt`. The turn stands there without the marks of Markdown |
| `claude-question*.esc` | the question panel opened between the look at the empty box (`-clear`) and the paste. `-closed`: Escape closed it, and the paste stands in the box |
| `codex-approval*.esc` | the approval of a command, at the same moments. Codex drops the paste |
| `codex-search*.esc` | the history search of Codex. It holds the paste in its own field, and Escape drops it |
| `codex-person-chip.esc` | a folded paste of a person, 1919 characters |
| `claude-words-before.esc`, `claude-words-after.esc`, `codex-words-before.esc` | a person typed at that end of ae's paste |
| `claude-keycap-words.esc`, `codex-keycap-words.esc` | the same with `keycap.txt`: words before it in Claude, behind it in Codex |

**Scrubbed:** the random parts of the probe's temporary folder, by text of the same
length, so no row moved. No user name, host, account or home path appears.

**Load-bearing:** the bytes of the prompt row (`❯` and a no-break space in Claude,
bold `›` and a space in Codex), Claude's two rules around the box, the dim
placeholder of an empty Codex box, the text and count of each chip, and where each
row wraps.
