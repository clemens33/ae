# Compact claude folder-trust frames (39 columns, 2.1.332)

The compact layout is a claude 2.1.332 rendering. 2.1.330 draws ONLY the spaced
layout (144 frames with and 72 without `CLAUDE_CODE_NO_FLICKER=1`); 2.1.332
draws the spaced block when it fits the pane height and the whole compact block
otherwise, so the layout depends on height and width together (for this
home+hooks block: 120x20 compact, 39x32 spaced). The incident seat ran 2.1.332;
the stale `TrustSpec.measured` string printed 2.1.330.

| Frame | Source and provenance |
|---|---|
| `claude-compact-plain-39.txt` | byte-equal to the real 2.1.332 39-column frame (leading blank and folder aside) |
| `claude-compact-home-default-39.txt` | byte-equal to the real 2.1.332 39-column frame |
| `claude-compact-home-hooks-39.txt` | byte-equal to the real 2.1.332 39-column frame |
| `claude-compact-home-hooks-yes-39.txt` | byte-equal to the real 2.1.332 after-Down 39-column frame |
| `claude-compact-settings-permissions-39.txt` | the REAL 2.1.332 `settings-2.1.332-39x24.history.txt` frame, folder scrubbed to `/tmp/claude-trust-probe` |
| `claude-compact-settings-misaligned-39.txt` | the old DERIVED settings frame: joined-equal to the measured text but the permission list and notice share rows. It is the row-misalignment control and must never be answered. |

The captures are in `.local/trustcompact/captures/`; their `FINDINGS.md` records
the version, the height rule, the byte comparison and the row identities. The
real settings frame keeps `   Bash(ls:*)` on its own row and starts the notice
on a new row; the old derived fixture re-wrapped them. Trimmed and joined with
one space both texts are identical, so the frozen sighting and block are right,
but only the real row identity is answerable.

Row rules: every measured paragraph starts on its own row, `Security guide` is
always its own row, and the permission list and the notice each start their own
row. The settings frame is exactly 25 rows from its rule to its hint; a 26th
row is outside the `PromptSpec.window`. The folder is scrubbed to
`/tmp/claude-trust-probe` (plain/settings) or `/tmp/claude-home-trust-probe`
(home); no account name, home path or email appears.
