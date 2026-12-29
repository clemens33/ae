# The context use in the status line of Codex

Plain captures (`capture-pane -p`, the text the watchdog reads) of codex-cli 0.180.0, read by
`tests/it/codexcontext_list_spec.rs`. Each was taken on 2026-12-29 from the real client in a private
tmux server. A local stand-in played its model service and reported the token counts, so no account
and no real conversation was involved. Do not edit a frame by hand.

The names are `codex-<scene>-0.180.0-<columns>x<rows>.txt`. A frame has all its rows. Only blanks at
the end of a row and blank rows at the end are cut.

Most scenes have a status line with the items `model-with-reasoning`, `current-dir`, `git-branch`,
`context-used`, `estimated-thread-cost`, `five-hour-limit` and `weekly-limit`. The client leaves out
an item whose value it does not know. It is at 87% unless the table says something else.

| Scene | What it shows |
|---|---|
| `idle` | the box at rest, from one row (120 and 80 columns) to three. The wrap falls inside the item at 52 and 44 columns, and at 24 the line is cut after it |
| `last` | the same while the client knows no limit: the item ends the line, and the hint row follows it. At 21 columns the first row ends after the effort |
| `cut` | a long branch name. The line stops after three rows with `…`: after the item (36 columns), inside it (32, 31, 28) |
| `busy`, `busy-draft`, `queued` | a turn runs: an empty box, words of a person in it, the same words queued |
| `compacting`, `compacted` | `/compact` runs, and after it: 2% |
| `draft`, `draft-rows` | words of a person in the box at rest. The second text quotes the item with 99% |
| `shortcuts`, `slash`, `plan`, `shell` | the list of `?`, the list of `/`, Plan mode, and Shell mode, whose box starts with `!` |
| `full` | 100% |
| `left`, `both` | the item `context-remaining` alone, and beside `context-used` |
| `shaded`, `shaded-busy`, `shaded-draft` | the box without rules, which the client draws when the terminal tells it the background colour |
| `side-main` | a side chat is open and the main thread has the focus. From 100 columns on both stand side by side |
| `side-focus`, `side-draft`, `side-busy` | the side chat has the focus: at rest, with words of a person, with a running turn. It is at 20% and the main thread at 87% |
| `side-cut` | as `side-draft`, in a longer path: the line stops before its last word `Agent`, and only the tabs on top name the side chat |
| `approval` | the client asks whether it may run a command |
| `quote` | an answer quotes another box with 99%. The client itself is at 88% |
| `quote-approval` | the same quote above the question for a command |
| `status`, `statusline`, `model` | the card of `/status`, the settings of the status line with their preview, the list of models |
| `default-line` | no setting for the status line: the third item is the title of the conversation |
| `tokens` | `context-window-size` and `used-tokens`, but no `context-used` |
| `empty-line` | an empty setting: the client draws `13% context left` on the hint row |
| `item-first`, `no-effort`, `item-alone` | settings whose line does not start with the model and its effort |
| `title` | the title of the conversation is `Context 99% used`, before the item |
| `start` | before the first turn: 0%, and the word `default` for the effort |

`context-used` and `context-remaining` added up to 100 on each of the 101 steps from 0% to 100%.
