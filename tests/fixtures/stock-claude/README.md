# Claude Code without the status line of the owner

Captured on macOS on 2026-12-30: Claude Code 2.1.358, tmux 3.8, a private pane with a scratch home
and a local stub for the model. The two `first-mail` frames come from a real login. The size in a
name is columns by rows. `tests/it/stockclaude_spec.rs` reads every `.txt` except `draft-shellmode`,
which `tests/it/dialogseat_live_spec.rs` draws. `tests/it/gateread_spec.rs` reads the two `.esc`.
`src/l2_model/harness_state/stockclaude_spec.rs` reads the frames with vim keys too.

A `.txt` is what the watchdog reads: `capture-pane -p -J -S -40 -E -`, plain text with the rows that
scrolled away. The frames with `status`, `odd`, `plan` and `question` in their name show the screen
alone, except those with vim keys. An `.esc` is the visible screen with its colors. Blanks at the
end of a row are cut. The no-break space after `❯` stays, except in `hook-long`, `hook-wide` and
`stopped-tool-45x23`. The project path reads `~/work` and the plan reads `Claude Pro`.

| Frames | Screen |
|---|---|
| `first-*` | the first screen before any turn, in the default renderer and the classic one |
| `first-consented`, `first-mail` | the same right after the consent for Bypass Permissions, and with the mail notice |
| `done-*` | a finished turn, empty box |
| `shell-*` | the same with a shell in the background and the hint of a deleted draft |
| `bare-*`, `bare-tip` | a running turn before its counter, and with a tip of several rows |
| `turn-*` | a running turn with its counter; `turn-draft` with typed text, `turn-queued` with a queued message |
| `hook-*` | a running turn while a hook of the person writes its message into the status, which wraps |
| `compacting`, `compacted` | a running compaction, and its notice, which wraps |
| `draft-*` | typed text at rest; `draft-shellmode` is a command of the shell mode |
| `verbose-*` | a finished turn in verbose mode, which counts tokens beside the box |
| `stopped-*` | a turn that a person stopped with Esc, in text and in a tool; `stopped-resumed` was killed in a tool and then resumed |
| `stopping` | the moment of an Esc: the tool still runs, without a spinner |
| `unanswered`, `failed` | a resumed conversation whose last message has no answer, and a turn that ended with an API error |
| `retry-*`, `shellmode`, `calm` | running, without the usual spinner: a retry after an API error, a command of the shell mode, reduced motion |
| `question`, `refused` | a permission question in manual mode, and the screen after its refusal |
| `quoted-consent` | an answer that quotes the consent for Bypass Permissions |
| `*-status-*` | the person has a status line of one or three rows |
| `*-odd-*` | a status line that prints `❯`, `⏵⏵`, a finished row and `esc to interrupt` |
| `draft-box` | typed text over a status line that draws an empty box |
| `*-plan-*` | plan mode |
| `insert-*` | the same screens for a person with vim keys, whose box starts in INSERT |
| `visual-*` | vim keys after `v` or, in `visual-line`, `V`: over an empty box and over typed text |

**Load-bearing:** two rules from the first column with `❯` between them; the mode row as the last row
below them; the rows of a status line between box and mode row, indented by two; the effort notice at
the right end of the row above the box, or below the mode row in the classic renderer; the spinner in
the first column.

2.1.358 also drew the row of each mode in `MODES`, except `auto mode`, which comes from 2.1.317.
With vim keys the row starts with `-- INSERT -- `, `-- VISUAL -- ` or `-- VISUAL LINE -- ` and offers
no interrupt. In NORMAL it is the usual row. ae reads the mode behind the first sign and leaves the
two others unread. In bypass mode `-- INSERT -- ` leaves no room for the count of shells at 40 to 44
columns and cuts it at 45 to 50.

Below 25 columns the usual mode row reads `⏵⏵ bypass`. The count of shells still follows it after a
gap, and at 20 and 21 only its `·`. No frame here shows that.

**Not measured:** anything else below 39 columns, any other state of the vim keys, a notice that
this account did not draw, a status line of more than four rows.
