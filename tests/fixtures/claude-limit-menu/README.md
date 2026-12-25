# Claude usage-limit menu fixture

`claude-limit-menu-39col.txt` is the real `/rate-limit-options` dialog of a Claude
Code seat whose account was at its weekly limit (100%), the `cc-work` login, drawn
in a 39-column pane. Captured 2026-10-15 ~15:32Z from a live ae seat with `peek`
(bottom rows, plain text, the pane's own trailing blanks kept); only the
capture's one comment line was dropped. No account name, email or path appears.

| Row | Meaning |
|---|---|
| `✻ Sautéed for 6s · done Tuesday 3:03 PM` | the finished turn above the echo |
| `❯ /rate-limit-options` | the command echo; the input box is NOT drawn |
| 39 × `─` | the dialog's own full-width rule |
| `What do you want to do?` | its title |
| `❯ 1. Stop and wait for limit to reset` | the selected option |
| `2. Wait here, then continue` / `automatically at Oct 18 at 2am` | option 2, wrapped at 39 columns; the reset time |
| `3. Switch to usage credits` | option 3 |
| `Enter to confirm · Esc to cancel` | the key hint, the LAST non-blank row |

**Load-bearing:** the full-width rule under which the title sits, no composer
anywhere, one `❯`-selected option, the `Stop and wait for limit to reset`
option, and the hint as the last non-blank row. Options 2 and 3 are the
account's and are not matched. Only this one frame was measured: a wider pane
draws option 2 on one row, and the reader's tests build that variant (and the
others) from this frame rather than treat it as measured.

## The 2026-12-21 dialog

`claude-limit-menu-2026-12-21-39col.txt` is the same dialog as Claude Code 2.1.353
draws it on a seat at its weekly limit, 39 columns, captured 2026-12-21 and
sanitized to the dialog and the notice above it: the 14 bottom rows, the pane's
own trailing blanks kept. No account name, email or path appears.

| Row | Meaning |
|---|---|
| `⎿  You've hit your weekly limit ·` / `resets Dec 23 at 12am` / `(Europe/Vienna)` | the vendor's limit notice, wrapped over three rows; it books the limit on its own |
| 39 × `▔` | the dialog's own full-width rule, now in `▔` (U+2594) |
| `What do you want to do?` | its title |
| (blank) | a blank row between the title and the options |
| `❯ 1. Stop and wait for limit to` / `reset` | the selected option, wrapped at 39 columns |
| `2. Wait here, then continue` / `automatically at Dec 23 at` / `12am` | option 2, wrapped; the reset time |
| `3. Switch to usage credits` | option 3 |
| `enter to confirm · esc to cancel` | the key hint in lower case, the LAST non-blank row |

**Load-bearing here too:** one rule glyph throughout the rule, the stop option read
across its own wrapped rows (never into the next numbered option), the hint
compared without ASCII case. No key is answered in the dialog: a reseat stops
the tool with `respawn-pane -k`.

## The answered dialog

`claude-limit-after-answer-2026-12-21-100col.txt` is the same Claude Code 2.1.353
seat after its human answered the dialog with a wait choice (the key is unseen; the
text matches option 2), about 100 columns, 11 rows from the command echo down;
the footer folder name is sanitized to `project`.

| Row | Meaning |
|---|---|
| `❯ /rate-limit-options` | the command echo |
| `⎿  Claude Code will continue automatically at …` (two rows) | the answer's own transcript row: no limit phrase |
| rule, `❯` with a no-break space, rule | the empty box |
| `⚠ Usage limit reached · limit resets Dec 23 at 12am` | the LIVE footer's limit row: what books the limit here |
| `Continuing automatically at Dec 23 at 12am · esc to cancel · …` | the armed resume; it does not hold a move |
| `🧠 …` / `⏵⏵ …` | the footer's model and mode rows |

**Load-bearing:** the limit row counts only in the footer under the bare empty box
with footer furniture only and no running turn; the same words above the box,
a draft in the box, or a footer with no box book nothing.

## The 2026-12-25 dialog of the orchestrator

`claude-limit-menu-fable-2026-12-25-180col.txt` holds the 11 bottom rows that an
orchestrator seat (Claude Code 2.1.35x, about 180 columns) showed for six hours on
2026-12-25. The rows were rebuilt from the written incident account, not copied
from a capture: the wording and the indents are the account's, the rule is drawn
at 180 columns, and the rows above the notice are not known.

| Row | Meaning |
|---|---|
| `⎿  You've hit your Fable limit · resets Dec 28 at 3am (Europe/Vienna)` | the vendor's notice, naming one model |
| `Use your limit reset to reset it now: …` | a second notice row |
| 180 × `▔` | the dialog's own full-width rule |
| `What do you want to do?`, a blank row, options 1 to 4 | the dialog, with a fourth option `Upgrade your plan` |
| `enter to confirm · esc to cancel` | the key hint, the LAST non-blank row |
