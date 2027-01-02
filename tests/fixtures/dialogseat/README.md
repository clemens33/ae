# Harness start-dialog fixtures (dialogseat)

Frozen frames of real harness start dialogs, captured 2026-11-21 in private
tmux servers (`tmux -S <scratch socket>`, `TMUX` and `TMUX_PANE` unset, status
line off, pane at the size named), each harness started directly as the pane
command in a never-trusted scratch directory. No dialog was ever answered: the
servers were killed with the dialog still drawn.

`.history.txt` is `capture-pane -p -S -` of a pane SHORTER than the modal: the
rule and the title scrolled into history, which is what a visible-screen
capture misses. Every other `.txt` is `capture-pane -p` of a pane that holds
the whole frame.

| Fixture | Harness | Frame |
|---|---|---|
| `claude-2.1.330-plain-80x24.txt` | claude 2.1.330 | the folder-trust modal, no project settings: the measured shape, still answerable |
| `claude-2.1.330-settings-80x24.txt` | claude 2.1.330 | `.claude/settings.json` with 1 permission: one `⚠` warning and the "Trusting this folder loads" row |
| `claude-2.1.330-settings-40x12.history.txt` | claude 2.1.330 | the same at 40x12, history read; title and question above the screen. Its folder rows were first scrubbed to a shorter path, which left a 25-cell first row claude never draws; repaired 2026-12-05 to a same-width scrub, `…/scrubbed-dir/proj` (38 cells) and `ect` |
| `claude-2.1.330-settings-only-120x40.txt` | claude 2.1.330 | a settings file with no permission or hook: only the "Trusting this folder loads" row |
| `claude-2.1.330-hooks-80x24.history.txt` | claude 2.1.330 | 6 permissions and a `PreToolUse` hook at 80x24, history read; rule to hint is 25 rows |
| `claude-2.1.330-hooks-80x50.txt` | claude 2.1.330 | the same at 80x50, whole on screen |
| `claude-2.1.330-hooks-200x50.txt` | claude 2.1.330 | the same at 200x50 |
| `claude-2.1.330-mcp40-80x24.history.txt` | claude 2.1.330 | 40 permissions, a hook and a project `.mcp.json` at 80x24, history read: Claude lists 8 and draws "and 32 more"; rule to hint is 27 rows |
| `claude-2.1.330-mcp40-34x12.history.txt` | claude 2.1.330 | the same settings at 34x12, `-S -40` history read; rule to hint is 47 rows (captured by dialogseat) |
| `codex-0.171.0-login-120x40.txt` | codex 0.171.0 | the sign-in method chooser of a logged-out home |
| `agy-1.5.14-login-120x40.txt` | agy 1.5.14 | the login method chooser of a signed-out home |
| `muse-1.4.24-trust-120x40.txt` | muse 1.4.24 | the workspace-trust question |
| `grok-1.0.92-login-120x40.txt` | grok 1.0.92 | the browser sign-in wait; the one-time code is scrubbed to `ABCD-WXYZ` |
| `opencode-2.3.2-composer-120x40.txt` | opencode 2.3.2 | a READY composer: the control, no dialog |
| `grok-1.0.116-trust-80x24.txt`, `-200x50.txt` | grok 1.0.116 | the folder trust question, whole |
| `grok-1.0.116-trust-39x23.txt`, `-30x20.txt`, `-26x23.txt` | grok 1.0.116 | the same in narrow panes: grok CUTS the question row at the pane edge and does not wrap it |
| `grok-1.0.116-ready-80x24.txt`, `-200x50.txt`, `-39x23.txt` | grok 1.0.116 | the start screen of a folder that is already trusted: what follows the answer |
| `grok-1.0.116-quoted-80x24.txt`, `-200x50.txt` | grok 1.0.116 | an answer that quotes the question above the drawn input box; at 80x24 the question row is scrolled away |

Scrubbed: probe directories to `/tmp/claude-trust-probe`, `/tmp/ae-dialog-probe/…`
and `/tmp/ae-harness-probe/…`; the 34x12 frame keeps its random
`/private/tmp/ae-trust-width.*` scratch path. No account, user name or home path
appears.

The `grok-1.0.116` frames were captured 2026-12-27 the same way, with a scratch
home, a dummy key and a local stub in place of the model. No question was
answered: the trusted folder stood in the scratch home's own list from the start.
The scratch path is scrubbed to `/private/tmp/aeprob` at the same width, and the
blank rows below the last drawn row are cut.

Not measured, so not promised: a Claude login past its theme picker, the
Gemini CLI (absent on the capture host), and any Claude settings modal taller
than the history read (at 30x12 the full warning set loses its title even
with `-S -40`).

The two agy 1.6.7 frames are the bottom of the same private 120×40 pane, from row 23.
The 2 January 2027 recording of `ask_question` shows the picker and then the answer in
history with a live input box (frames 128 and 130, counting from zero). The request and
earlier history above it are omitted. Only the single question and Enter were measured.

The other status row comes from frame 127. The slash menu in frame 214 uses
`tab complete` in place of `esc skip`. The line breaks in the question and
option and the move to the second option in the tests are synthetic.
