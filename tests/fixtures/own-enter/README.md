# What a box holds between ae's paste and its Enter

Frames of Claude Code 2.1.358 and codex-cli 0.180.0, read by
`tests/it/deliver/ownenter_spec.rs`. Each was captured 2026-12-28 with
`capture-pane -p -e` from the real client in a private tmux server. A local stand-in
played its model service, so no account was involved.

The pasted text is ae's own payload for a `send` from an agent named `tui`: the
line `⟦ae:msg from tui⟧`, a line break, and the words. It was pasted as ae does it,
bracketed. The `.txt` files hold the payloads byte for byte, and the spec proves
that ae pastes exactly these bytes.

Panes are 120x40. The `tall` frames are 80x24. Blank rows at the end are cut.

| Payload | Words |
|---|---|
| `plain.txt` | three short words |
| `wrapped.txt` | one paragraph that wraps |
| `long.txt` | many lines, which both clients fold into a chip |
| `wide.txt`, `emoji.txt`, `rtl.txt` | CJK, emoji, right-to-left |
| `slash.txt` | words that begin like a command |
| `tall.txt` | more rows than an 80x24 box of Claude shows: it clips them |

| Frame | What it shows |
|---|---|
| `<tool>-<payload>.esc` | the payload in the box of an idle client |
| `<tool>-clear.esc` | the idle client after that turn, its box empty |
| `<tool>-tall-clear.esc`, `-after.esc` | the same two moments at 80x24 |
| `<tool>-busy*.esc` | a turn runs: before the paste (`-clear`), pasted, after the Enter (`-after`) |
| `<tool>-compact*.esc` | the client compacts: the same three moments |
| `claude-stash*.esc` | a person stashed a draft (`-clear`), ae pasted, and after the Enter Claude put the draft back (`-after`). The turn stands above it |
| `claude-stash-busy*.esc` | the same while a turn runs. The message is queued, and Claude says so |
| `claude-question*.esc` | the question panel opened between the look at the empty box (`-clear`) and the paste. `-closed`: Escape closed it, and the paste stands in the box |
| `codex-approval*.esc` | the approval of a command, at the same moments. Codex drops the paste |
| `codex-search*.esc` | the history search of Codex. It holds the paste in its own field, and Escape drops it |
| `codex-person-chip.esc` | a folded paste of a person, 1919 characters |
| `claude-words-before.esc`, `claude-words-after.esc`, `codex-words-before.esc` | a person typed at that end of ae's paste |

**Scrubbed:** the random parts of the probe's temporary folder, by text of the same
length, so no row moved. No user name, host, account or home path appears.

**Load-bearing:** the bytes of the prompt row (`❯` and a no-break space in Claude,
bold `›` and a space in Codex), Claude's two rules around the box, the dim
placeholder of an empty Codex box, the text and count of each chip, and where each
row wraps.
