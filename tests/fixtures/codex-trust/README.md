# Codex folder-trust modal fixtures

Frozen frames of the real codex 0.167.0 folder-trust modal ("Folder access"),
drawn in a fresh, never-trusted git folder (`git init`; codex drew no modal in a
plain non-git temp folder). Captured 2026-11-10. The modal was never answered:
each probe server was killed with the modal still drawn.

| Fixture | Frame |
|---|---|
| `codex-trust-modal-80x24.txt` | `codex --yolo` in a private tmux server, status line off, pane 80×24, `capture-pane -p` at ~+8 s |
| `codex-trust-modal-80x24.esc` | the same frame with SGR escapes (`capture-pane -p -e`) |
| `codex-trust-modal-200x50.txt` | the same at 200×50 (a fresh start at 200×50 and an 80×24 pane resized to 200×50 drew identical frames) |
| `codex-trust-modal-200x50.esc` | the 200×50 frame with escapes |
| `codex-trust-modal-39x23.txt` | the worker seat pane (39×23) of a private `ae` probe session, `codex --yolo` started by ae, `capture-pane -p` |

Scrubbed: the probe folder (`/private/tmp/<probe>.<random>/cfolder` or `/folder`) →
`/tmp/codex-trust-probe`. In the `.esc` frames the folder row is drawn dim and
padded with trailing spaces to the pane width; the scrub shortens that padding.
No account, user name or home path appears.

**Load-bearing:** no rule above the title; `Folder access` directly above the ONE
folder row, which sits directly above the paragraph opening `Trust this folder?`;
the selected row `› 1. Trust and continue` (bold + reverse in the `.esc` frames)
above `2. Back to Agent Command Center`, so trust-yes is preselected and the
answer is Enter alone; and the key-hint row `enter continue · esc back` as the
LAST non-blank row. A live codex composer (`› Ask Codex …`) is also a `›` row, but
always with a footer under it, which is why the hint must be the last row.

## codex 0.180.0

`codex-trust-modal-0.180.0-<size>.txt` and `.esc` at 80×24, 200×50 and 39×23,
captured 2026-12-26: `codex --yolo` in a private tmux server, in a fresh git
folder, with a scratch `CODEX_HOME` whose only settings name a dummy local model
provider, so no login is asked. The captured panes were never answered. The
folder is scrubbed as above.

The block is the 0.167.0 one except for its LAST row, which is now
`enter continue · esc back · ⌃c quit`.

One more difference is not in these frames: 0.180.0 draws its composer first, at
about 0.5 s, and replaces it with this question 0.1 to 6 s later. A message
pasted and entered before that is held (`Waiting for startup`), and codex sends
it itself once the question is answered. A paste that lands on the question is
lost, and an Enter on the question accepts it.

### A folder that does not fit on one row

Captured 2026-12-30 with the setup of the 0.180.0 frames above and `capture-pane -p`. The panes were
never answered. The folders were made for the capture below `/private/tmp/codex-trust-wrap`, so nothing
is scrubbed. The blank rows below the key hint are cut: the height of the pane stands only in the name.

| Fixture | Folder rows |
|---|---|
| `codex-trust-longpath-0.180.0-39x23.txt` | two, cut at the pane edge |
| `codex-trust-longpath-rows-0.180.0-39x23.txt` | four, cut at the pane edge |
| `codex-trust-longpath-0.180.0-99x49.txt` | two in half of a 200×50 window |
| `codex-trust-spacepath-0.180.0-39x23.txt` | two, broken at a space |

Every folder row starts with the two-cell indent, and a cut row ends two cells before the pane edge
(37 of 39 cells, 97 of 99). codex breaks at a space where the path has one and **drops that space**.
So a full row does not prove the path: `north` over `-office` is `north-office` here, and
`north -office` would draw the same two rows. ae does not join them. It says that the pane is too
narrow.

### A folder inside a Git project

Captured 2026-12-30 with the same setup, `codex --yolo --no-daemon` and a project made for the capture:
`/private/tmp/wttrust/proj`, a linked worktree `/private/tmp/wttrust/proj-wt/bob` and, for the narrow
panes, projects with a longer name. The panes were never answered and nothing is scrubbed.

| Fixture | Pane |
|---|---|
| `codex-trust-worktree-0.180.0-{39x23,80x24,120x40,160x50,200x50}.txt` | the linked worktree |
| `codex-trust-worktree-0.180.0-80x17.txt` | the same in a low pane, which drops every blank row |
| `codex-trust-worktree-longpaths-0.180.0-39x40.txt` | both folders are cut at the pane edge |
| `codex-trust-worktree-longpath-0.180.0-39x40.txt` | only the folder of the worktree is cut |

codex draws the note `You’re in a subdirectory of a Git project. Trusting will apply to the repository
root:` with a second folder under it, the main checkout. It draws the same block in a plain subfolder.
Heading to hint is 21 rows at 39 columns, 16 at 80 and 14 at 120. A yes in a worktree saves one row in
`config.toml`, `[projects."<main checkout>"]` with `trust_level = "trusted"`, and nothing about the
worktree. codex then asks in no other folder of that project.
