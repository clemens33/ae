# Questions of OpenCode and Grok (prompt224, issue #224)

Frozen screens of the questions that OpenCode 2.6.7 and Grok 1.0.122 ask a person in the middle of a
turn: the PERMISSION for a command or a file change, and the question of the MODEL with choices.
One choice is selected from the start, so a plain Enter takes it.

Captured 2026-12-29 with `capture-pane -p` in a private tmux 3.8 server (`tmux -S <scratch socket>`,
`TMUX` and `TMUX_PANE` unset). The size in a name is the size of the pane. Each tool ran with a
scratch home, a dummy key and a local stand-in for the model on the loopback, so no login and no
spend. The commands were harmless (`echo` into a scratch file).

Blank rows below the last drawn row are cut. Nothing is scrubbed: `/private/tmp/aeprobe224` was the
real scratch folder. No account, user name or home path appears.

## What a key did

| | OpenCode 2.6.7 | Grok 1.0.122 |
|---|---|---|
| Permission: Enter | "Allow once", the command ran | "Yes, proceed", the command ran |
| Permission: a paste, then Enter | the paste was dropped, the command ran | the same |
| Permission: Escape | the question was rejected and the turn ended | only the focus moved, the question stayed |
| Text field of the permission: a paste, then Enter | the paste went to the model as the reason of the person | the same |
| Pattern field of an "Always allow": a paste, then Enter | no such field | the paste went into the pattern, the command ran |
| Question of the model: a paste, then Enter | the paste opened the text field and went to the model as the answer of the person | the same |
| Question of the model after Escape: a paste, then Enter | the question was gone | both were lost, the question stayed |
| A question drawn after a paste | the draft was hidden and stood in the box again after the answer | the same |

## Frames that show a question

| Fixture | State |
|---|---|
| `opencode-2.6.7-permission-39x23.txt` | the permission for a command |
| `opencode-2.6.7-permission-full-39x23.txt` | the same after ctrl+f: a second rail, the hint and the buttons are cut |
| `opencode-2.6.7-permission-reject-39x23.txt` | "Reject" was chosen: the text field for the reason, no button |
| `opencode-2.6.7-permission-box-above-100x30.txt` | an answer above the question quotes an input box |
| `opencode-2.6.7-question-39x23.txt` | the question of the model |
| `opencode-2.6.7-question-text-39x23.txt` | the same with the text field for an own answer |
| `opencode-2.6.7-question-long-39x23.txt` | long choices: the hint and the end of the question are below the pane |
| `opencode-2.6.7-question-review-39x23.txt` | two questions, the review before the submit: no choice is drawn |
| `opencode-2.6.7-question-sidebar-205x28.txt` | a wide pane: the sidebar draws "13 tokens" on the row of the heading |
| `grok-1.0.122-permission-39x23.txt` | the permission for a command |
| `grok-1.0.122-permission-edit-80x11.txt` | the permission for a file: a low pane draws no choice |
| `grok-1.0.122-permission-focus-39x23.txt`, `-39x8.txt` | after Escape: the focus is in the history, Tab leads back. At 39x8 only the last row tells of the question |
| `grok-1.0.122-permission-feedback-39x23.txt` | a person types the reason in the row of "No, reject": a `❯` that is no input box |
| `grok-1.0.122-permission-always-39x23.txt` | a command with a row "Always allow": the last row counts other keys |
| `grok-1.0.122-permission-pattern-39x23.txt`, `-39x8.txt` | the same after `e`: a person changes the pattern of "Always allow". At 39x8 only the last row tells of the question |
| `grok-1.0.122-permission-box-above-100x30.txt` | an answer above the question quotes an input box |
| `grok-1.0.122-question-39x23.txt` | the question of the model |
| `grok-1.0.122-question-text-39x23.txt` | the same with the text field for an own answer |
| `grok-1.0.122-question-focus-39x23.txt` | after Escape: the focus is in the history, Tab leads back |

## Frames that show no question

| Fixture | State |
|---|---|
| `*-start-39x23.txt` | the start screen |
| `*-idle-39x23.txt` | the turn has ended |
| `*-busy-100x30.txt` | the turn runs and asks nothing |
| `*-quoted-question-100x30.txt` | an answer that quotes the question of the model |
| `opencode-2.6.7-message-permission-39x23.txt`, `grok-1.0.122-message-permission-100x30.txt` | an answer and a message of the user that quote a permission |
| `*-draft-permission-100x30.txt` | the input box holds a message of ae that names a permission |
| `grok-1.0.122-queued-edit-39x23.txt` | a person edits a message that waits in the queue: the last row is the one of the pattern field, below an input box |

## What told them apart

- OpenCode draws a heading on a `┃` rail (`△ Permission required`, `△ Reject permission`,
  `Questions`) and no input box (its lower edge is `╹▀`) below the lowest heading. The buttons, the
  choices and the hint can be cut, wrapped or absent.
- Grok draws the keys of the question on its last row: `2/4:select`, `Tab:permission`,
  `Tab:next answer`, `Tab:question`, `Enter:send` or `Enter:submit` beside `Esc:back`, and
  `Enter:save` beside `Esc:cancel`. The choices and the heading can be absent.
- The two numbers of `2/4:select` are keys and change with the choices. Measured: `2/4` for a command
  and a file, `1/5` with a row "Always allow", `2/3` for a subagent and a schedule, `2/5` for
  `use_tool`, which calls the tool of an MCP server.
- `Enter:save` beside `Esc:cancel` is also the last row while a person edits a message in the queue.
  An input box stands right above it there, and none does in a permission.

This rule held on all 396 captures of the study, between 39x8 and 205x28 or 200x50.

`grok --minimal` draws no row of keys, so nothing tells its question from an answer. Not measured, so
not promised: other releases, the request of an MCP server in OpenCode, a pane below 39 columns or 8
rows, a heading beside a sidebar with more than its token rows, and a language other than English.
