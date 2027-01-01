# Claude folder-trust modal fixtures

Frozen frames of the real Claude Code folder-trust modal, drawn in a fresh,
never-trusted directory. The 80×24 and 200×50 frames (claude 2.1.281) were
captured 2026-09-24 in a private tmux server with the status line off, pane at
the exact size named, `claude` started with no prompt from `/bin/sh`, once two
1 s captures in a row were equal (~+3 s). The modal was then dismissed with Esc
("No, exit"); nothing was ever accepted. The 39×23 frame has its own
provenance, in its table row.

| Fixture | Frame |
|---|---|
| `claude-trust-modal-80x24.txt` | the modal at 80×24, `capture-pane -p` |
| `claude-trust-modal-200x50.txt` | the modal at 200×50, `capture-pane -p` |
| `claude-trust-modal-39x23.txt` | the modal at 39×23 on claude 2.1.306 (a lead-pair pane, 2026-10-22), `capture-pane -p`; only the folder is scrubbed to `/tmp/claude-trust-probe` |
| `claude-trust-modal-80x24.esc` | the 80×24 frame with SGR/OSC escapes (`capture-pane -p -e`) |
| `claude-trust-modal-200x50.esc` | the 200×50 frame with escapes |
| `claude-trust-modal-2.1.322-80x24.txt` | claude 2.1.322 (2026-11-10), started directly as the pane command (no shell rows above), 80×24, `capture-pane -p` at ~+6 s; below its first blank row it is byte-identical to the 2.1.281 frame |
| `claude-trust-modal-2.1.322-200x50.txt` | claude 2.1.322 at 200×50, the same way |
| `claude-trust-modal-2.1.322-200x50.esc` | the 2.1.322 200×50 frame with escapes |

The same four captures were taken with `claude --permission-mode
bypassPermissions`: every row below the launch line is byte-identical, so the
bare frames stand for both. `capture-pane -p -J` equals `-p` apart from the
launch line's trailing space: Ink wraps the paragraph with hard newlines.

Scrubbed: the probe directory `/private/tmp/trust157.<random>` →
`/tmp/claude-trust-probe`. No account email, user name or home path appears.
In the 80×24 and 200×50 frames the five rows above the modal are the probe
shell's own scrollback (a config home check, `claude --version`, the launch
line), kept as captured.

**Load-bearing:** the full-width `─` rule on top and NO composer anywhere; the
question row opening with `Quick safety check:` and its `?` mid-row, not at
the end; the selected row `❯ No, exit` (not bold) above `Yes, I trust this
folder`; and the key-hint row `Enter to confirm · Esc to cancel` as the LAST
non-blank row, eleven (80×24) or ten (200×50) rows below the question row.

## Claude 2.1.330 home-folder frames

Captured on macOS on 2026-11-23 with each named pane size, in a private tmux
server with the status line off. The Claude working directory was `$HOME`.
The probes sent no keys. The folder row alone is scrubbed to
`/tmp/claude-home-trust-probe`.

| Fixture | Launch environment and observed rows |
|---|---|
| `claude-home-trust-2.1.330-default-108x44.txt` | Scratch HOME, `CLAUDE_CONFIG_DIR` unset, a hook in `~/.claude/settings.json`. The home sentence appears with no settings rows. |
| `claude-home-trust-2.1.330-default-80x24.txt` | The same setup at 80×24. The home sentence wraps after “This is your”. |
| `claude-home-trust-2.1.330-hooks-108x44.txt` | `CLAUDE_CONFIG_DIR=~/.claude-work`, hooks in `~/.claude/settings.json`. The home sentence, hooks warning and settings source row all appear. |

## Claude 2.1.332 folder rows, short and wrapped

Captured on macOS on 2026-12-05 in private probes: a private tmux server, status
off, an empty environment with a scratch HOME and `CLAUDE_CONFIG_DIR` that never
trusted the folder, `capture-pane -p` at the named size (`.history.txt` with
`-S -`). No key was sent and no model was called. The probe path prefix is
scrubbed to `/private/tmp/claude-trust-probe/width-faithful-00`, a string of the
SAME length, so every row keeps its measured cells.

| Fixture | Folder (under the scrubbed prefix) and rows |
|---|---|
| `claude-trust-modal-2.1.332-{80x24,108x44,200x50}.txt` | `…/s`, one row |
| `claude-trust-longpath-2.1.332-80x24.txt` | `…/l/<130 letters and digits>`: rows of 78, 78 and 26 cells |
| `claude-trust-longpath-2.1.332-108x44.txt` | the same folder: rows of 106 and the rest |
| `claude-trust-longpath-2.1.332-200x50.txt` | `…/m/…`: rows of 198 and the rest |
| `claude-trust-longpath-2.1.332-{80x15.history,108x15,39x23}.txt` | the compact layout with a wrapped folder |
| `claude-trust-longpath-2.1.332-40x30.txt` | five folder rows; rule to hint is exactly 25 rows |
| `claude-home-trust-longpath-2.1.332-{80x24,80x15.history}.txt` | the same long folder as HOME |
| `claude-trust-longpath-settings-2.1.332-{80x24,80x50}.txt` | the settings block with one permission, compact and spaced |
| `claude-trust-wordbreak-2.1.332-80x24.txt` | a space inside the path: claude breaks there and DROPS it, so the row before is short |
| `claude-trust-wordbreak-twospaces-2.1.332-80x24.txt` | two spaces: one stays, as a deeper indent |
| `claude-trust-wordbreak-fullword-2.1.332-80x24.txt` | a word of the full cut after a full row and a space: a blank row between them |
| `claude-trust-wordbreak-fullrow-2.1.332-80x24.txt` | `…/e/ABCDEFGHIJKLMNOPQRSTUVWXYZ tail` with the space at the cut: byte for byte, escapes included, the frame of `…/e/ABCDEFGHIJKLMNOPQRSTUVWXYZtail` |

**Load-bearing:** the folder row has a one-cell indent; a path without spaces is
cut at the frame width less two (78 at 80, 106 at 108, 198 at 200, 38 at 40, 32
at 34); `/ - . _` do not break a row; a space at the cut leaves no trace. A
joined folder therefore proves nothing by itself: `auto_trust` answers it only
while claude stands in it.

## Claude 2.1.337 home hooks block, narrow panes

Captured on macOS on 2026-12-06 in private probes: a private tmux server (`-S`),
status off, `env -i` with a scratch HOME and a `CLAUDE_CONFIG_DIR` elsewhere, so
the home folder's `.claude/settings.json` (one hook) is project settings and the
block draws the hooks rows. `capture-pane -p -J -S -40 -E -`, ae's own read form,
at the named size, 30 rows tall (compact: the spaced block does not fit). No key
was sent and no model was called. The scratch HOME is `/private/tmp/u/ck`, the
folder row's text.

| Fixture | Rule to hint |
|---|---|
| `claude-home-trust-hooks-2.1.337-{34,35,36}x30.txt` | 27 rows (below 34 columns the hint wraps too) |
| `claude-home-trust-hooks-2.1.337-{37,38}x30.txt` | 26 rows |
| `claude-home-trust-hooks-2.1.337-39x30.txt` | 25 rows, the 2.1.332 bound |

Every capture draws the folder row directly under `Accessing workspace:`. The
reader allows the extra rows per width through `SettingsShape::narrow`, for this
combination alone.

`claude-home-trust-hooks-yes-2.1.337-{34,38}x30.txt` are the same blocks after ONE
Down key in the private probe: only the two option rows change, `❯` moves to
`Yes, I trust this folder`. The Enter key was never sent.

## Claude 2.1.337 home hooks block that lost one row in a redraw

The live lead pane of the `workflows` session (39x23, work dir the home folder, a
`.claude/settings.json` with hooks) drew `Accessing workspace:` directly above
`Quick safety check`: no folder row. Cause, reproduced on 2026-12-06: ae's tmux
window is first 24 rows tall, claude draws the block (25 rows from rule to hint, more
with the leading blank, so taller than the pane), and the status line then makes the
window 23 rows. claude redraws on that resize and the redraw LOSES ONE ROW at the
pane's edge. Which row depends on the new height, never on the folder.

Private probes, macOS, `capture-pane -p -J -S -40 -E -`, no model called:

- The shrink recipe: a private tmux server (`-S`), `env -i` with a scratch HOME that
  is also the cwd (`/private/tmp/qNNNN/example`, so the block is the home one), its
  `.claude/settings.json` one hook, `CLAUDE_CONFIG_DIR` elsewhere, window `W x (H+1)`,
  four seconds for the first draw, `resize-window -y H`, three seconds, capture.
  Scripts: `.local/trusthome2/probe-scripts/p3.sh` and `sweep.sh`.
- A launch by the released ae 2026.12.37 under a scratch HOME (`aeprobe.sh`): the lead
  pane is 39x23, lead-pair layout, claude 2.1.337 on `claude-work`, the frame equals the
  live pane's from the heading down, byte for byte, four launches of four.

| Fixture | What it is |
|---|---|
| `claude-home-trust-hooks-folderless-2.1.337-{34x25,36x25,37x24,38x24,39x23,40x22,45x20}.txt` | the shrink recipe at each size where the FOLDER row is the lost one: rule to hint 26, 26, 25, 25, 24, 23 and 21 rows |
| `claude-home-trust-hooks-folderless-yes-2.1.337-{34x25,38x24,39x23,45x20}.txt` | the same frames after ONE Down key (private server only): only the two option rows change |
| `claude-home-trust-hooks-folderless-live-2.1.337-39x23.txt` | the orchestrator's read-only peek of the live pane, unedited, with the shell's rows above the block |
| `claude-home-trust-hooks-folderless-ae-launch-2.1.337-39x23.txt` | the released ae's own launch under a scratch HOME |
| `claude-home-trust-hooks-lostrow-{rule-39x25,heading-39x24,quick-39x22}.txt` | the same recipe at 39 columns where ANOTHER row is lost: the rule, the heading, the first row of the question. They stay refused |

At 39 columns the lost row by pane height is: 26 or more none, 25 the rule, 24 the
heading, 23 the folder row, 22 the first row of the question, 21 and fewer none. The
default-config home block (no hooks, 20 rows from rule to hint) loses its folder row
only in a pane 17 or 18 rows tall; it is not read without its folder row.

## Claude 2.1.358 home-folder block in the heading-less layout

Captured on macOS on 2026-12-25, started in the home folder, `capture-pane -p` at
the named size. The home path is replaced by `/tmp/claude-home-trust-probe`. No other
row is changed. Claude draws this block at every start in the home folder, because
its Yes lasts for one session.

`claude-home-trust-2.1.358-{120x40,180x50,80x24,60x40}.txt`: the 2.1.354 layout with one
more sentence in its paragraph run. "This is your home folder, so Yes lasts for this
session only." starts its own row directly above "Files here can run code without
asking. Learn more", with no blank row between them. At 60 columns it wraps.
The selection stands on `No, exit`.

## Claude 2.1.358 wrapped folder in the heading-less layout

Captured on macOS on 2026-12-27 in private probes: a private tmux 3.8 server
(own `TMUX_TMPDIR` and `-S` socket), status off, `env -i` with a scratch HOME and
a `CLAUDE_CONFIG_DIR` that holds only `hasCompletedOnboarding` and a theme, the
pane's own `TERM`, `TERM_PROGRAM`, `TERM_PROGRAM_VERSION`, `TMUX` and
`TMUX_PANE`, no login, `capture-pane -p` at the named size once two 1 s captures
were equal. `capture-pane -p -J -S -40 -E -`, ae's own read form, draws the same
rows. The claude was closed with Esc; Enter was never sent. Every folder is a
neutral probe folder under `/private/tmp/claude-trust-probe`, so no row is
scrubbed. (Without the tmux variables claude writes the `Learn more` link out as
a URL, which is not the block a seat draws.)

| Fixture | Folder (under the probe prefix) and rows |
|---|---|
| `claude-trust-onerow-2.1.358-40x30.txt` | `n/ab`, 36 cells: one row, no gutter |
| `claude-trust-onecellover-2.1.358-40x30.txt` | `n/abc`, 37 cells: two gutter rows, 36 and 1 |
| `claude-trust-fullrows-2.1.358-40x30.txt` | 72 cells: two full rows |
| `claude-trust-longpath-2.1.358-{39x30,40x30,60x30,80x30}.txt` | `long/<62 letters and digits>`: rows of 35, 36, 56 and 76 cells |
| `claude-trust-longpath-yes-2.1.358-40x30.txt` | the 40 column frame after ONE Down key |
| `claude-trust-longpath-fiverows-2.1.358-40x30.txt` | 170 cells: four full rows and 26 |
| `claude-trust-longpath-settings-2.1.358-40x40.txt` | `long-settings/…` with a hook and a permission in `.claude/settings.json`: the same block, no settings rows |
| `claude-home-trust-longpath-2.1.358-{40x30,60x30}.txt` | `long-home/…` as HOME: the folder wraps and the home sentence follows |
| `claude-trust-wordbreak-2.1.358-40x30.txt` | `n/A tail…`: claude breaks at the space and drops it, so the first row is short |
| `claude-trust-wordbreak-twospaces-2.1.358-40x30.txt` | `n/AB  tail`: the second space stays, as a deeper indent |
| `claude-trust-wordbreak-fullword-2.1.358-40x30.txt` | `n/AB <36 letters and digits>`: an empty gutter row between |
| `claude-trust-wordbreak-fullrow-2.1.358-40x30.txt` | `n/AB tail`, the space at the cut: the rows of `n/ABtail` |

The same home folder with a user hook and an alternate config home draws the
`claude-home-trust-longpath-2.1.358-40x30.txt` block too.

**Load-bearing:** a path of at most the frame width less four is one row with a
one-cell indent. A longer one has at least two rows, each behind a one-cell
indent, `│` and a space; every row but the last holds exactly the frame width
less four (35 at 39, 36 at 40, 56 at 60, 76 at 80). `/ - . _` do not break a
row. A space at the cut leaves no trace, so a joined folder proves nothing by
itself, as in the 2.1.332 layout.

## Claude 2.1.358 in a folder of a Git project

Captured on macOS on 2026-12-30 in the private probes of the section above. The project was made for
the capture: `/private/tmp/wttrust/proj` with a linked worktree `/private/tmp/wttrust/proj-wt/bob`,
and projects with a longer name for the narrow panes. Nothing is scrubbed, and the blank rows below
the hint are cut.

| Fixture | Pane |
|---|---|
| `claude-trust-repo-worktree-2.1.358-{39x23,40x40,48x40,80x24,120x40,160x50,200x50}.txt` | the linked worktree |
| `claude-trust-repo-worktree-yes-2.1.358-80x24.txt` | the 80 column frame after ONE Down key |
| `claude-trust-repo-worktree-apart-yes-2.1.358-95x40.txt` | a worktree folder of 80 letters after ONE Down key; from 96 columns on it stands beside `Opened from` |
| `claude-trust-repo-worktree-2.1.358-120x12.txt` | a low pane: only the blank row at the top is left |
| `claude-trust-repo-worktree-2.1.358-120x10.txt` | a lower pane: one more row under the hint |
| `claude-trust-repo-worktree-longpaths-2.1.358-39x40.txt` | both folders are cut at the frame |
| `claude-trust-repo-worktree-longpath-2.1.358-39x40.txt` | only the folder of the worktree is cut |
| `claude-trust-repo-subfolder-2.1.358-200x50.txt` | a plain subfolder of the project |

**Load-bearing:** the question is `Trust this repository?`, the first folder is the main checkout and
the second one, behind `Opened from`, is the folder claude stands in. A plain subfolder draws no
`Opened from`. When one folder row does not fit into the frame width less four, all of them stand
behind the bar. `Opened from` then stands alone when the whole folder fits into the next row. Else the
folder starts behind `Opened from` and is cut. A yes saves `hasTrustDialogAccepted` for the main
checkout alone, and nothing about the worktree. Esc ends claude.
