# The main box of Codex beside an open side chat

Frames of codex-cli 0.180.0, read by `tests/it/sidesplit_spec.rs`,
`tests/it/deliver/ownenter_spec/sidesplit_spec.rs`, `src/l3_services/deliver/sidesplit_spec.rs`
and `tests/it/reseat/shellmark_spec.rs`. Each was captured 2026-12-29 with `capture-pane -p -e`
from the real client in a private tmux server. A local stand-in played its model service, so no
account was involved.

`/side` opens a second conversation. From 100 columns on it stands to the right of the main
thread, behind a divider `│`, and the main thread keeps 63 cells of 100, 79 of 120 and 133 of
200. Below 100 columns Codex shows one conversation at a time. `⌃/` moves the focus.

The names are `codex-<scene>-0.180.0-<columns>x30.esc`. Every frame has all 30 rows,
only the blank last one of `quote-own` is cut. In a scene without `focus` the main thread has the
focus.

| Scene | What it shows |
|---|---|
| `alone` | the client before `/side` |
| `main` | the side chat is open, and both boxes are empty |
| `main-draft` | words of a person in the main box |
| `side-draft`, `side-draft-rows` | words of a person in the side box, on one row and on three |
| `main-busy`, `side-busy` | a turn of that conversation runs |
| `main-dialog`, `side-dialog` | that conversation asks for an approval. Codex draws both questions in the half with the focus, so both stand on the left here |
| `own-<payload>` | a payload of ae in the main box: `../own-enter/<payload>.txt`, and `note` is the pointer to a long body |
| `side-draft-own`, `main-busy-own`, `side-busy-own` | the payload `plain` in the main box, beside that state |
| `own-sent` | after the Enter: the message is a turn of the main thread |
| `side-draft-own-sent` | the same beside words of a person in the side box |
| `side-own` | the payload landed in the side box, and the focus is back in the main box |
| `search-own` | the history search (`⌃r`) of the main thread holds the payload |
| `rich-main`, `rich-own-emoji`, `rich-own-emoji-sent` | emoji and a table in both conversations: empty box, payload `emoji` in it, after the Enter |
| `own-flags-sent`, `own-hindi`, `own-hindi-sent` | the payloads `flags` and `hindi`, one after the other. The terminal draws their letters in fewer cells than a count of the characters says |
| `warn-main`, `warn-main-draft` | as `main` and `main-draft`, and Codex shows a warning. Its cell stands at the right end of the row that names the side chat, and at 72 columns one blank is left between them |
| `quote-clear`, `quote-own`, `quote-sent` | no side chat. The payload `quote.txt` quotes the tab bar of one: the box before the paste, with it, and after the Enter |
| `focus` | the side chat has the focus, and both boxes are empty |
| `focus-draft`, `focus-main-draft` | the same with words of a person in the side box, and in the main box |
| `focus-own-plain`, `focus-own-note` | a payload in the main box, and the person went on to the side chat |
| `focus-side-own` | the payload `plain` landed in the side box |
| `focus-side-busy` | a turn of the side chat runs |
| `focus-dialog` | the side chat asks for an approval, on the right |
| `focus-dialog-of-main` | the main thread asks for one. Codex shows the question only once the main thread has the focus |
| `focus-archive` | `⌃c` in the side chat: the question whether to archive it, across both halves |

Codex draws a tall payload without its first rows and puts `↑` beside the divider (`own-rows`).
The footer of the side chat wraps, so its box can stand on another row than the main box.

The frames of one width and one scene family are one session in time order, so
`side-draft`, `side-draft-own` and `main-draft` show an exchange and what the person typed after
it. The warning in `warn-main` is about the name of the model, which is made up. No user name,
host, account or home path appears. The ids of the agents are random.
