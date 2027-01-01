# Claude copy-session prompt fixture

`claude-copy-session-account-2026-12-21-80col.txt` is the prompt Claude Code 2.1.353
draws when a conversation carried to another account is resumed there (an ae
reseat from one Claude account to another), 80 columns, captured 2026-12-21 on a
disposable seat. The account addresses are replaced by `user@example.com`.

| Row | Meaning |
|---|---|
| `✻ Sautéed for 2s · done 12:11 PM` | the finished turn above the prompt |
| 80 × `▔` | the prompt's own full-width rule |
| `This session belongs to another account` | its title |
| `Started as …` / `Logged in as …` | the two accounts |
| `❯ Exit Claude Code` | the DEFAULT selection: a bare Enter exits the tool |
| `Change login` / `Copy to user@example.com and continue` | the other two options |
| `enter to confirm · esc to exit` | the key hint, the LAST non-blank row |

The watchdog names the prompt as a human decision (`DialogKind::AccountSession`)
for every selection. Since v2026.12.102, ae may confirm only the measured Copy
option after its own move between two distinct listed clients. Ordinary delivery
always holds. The fourth option in the organization form never gets confirmed.

## Claude Code 2.1.358, 24 December 2026

The six 80-column captures run from the rule through the key hint on disposable
seats. The names abbreviate claude-p as p and claude-work as work. The two
directions between claude and work show **organization**. All four routes
involving p show **account**. The 99-column resume starts with the older weekly
limit and preserves the blank row before the live organization question.

The local parts of user@example.com and other@example.com have x padding
to the measured address lengths. We cut Example Data Processing Co to the
measured organization width. The literal "(another organization)" is vendor
text. Each organization capture has the same address in both cells.
The reset time and zone are examples. The last blank row is measured.

Copy is third. The fourth option changes a lasting preference. An authorized
move can reach Copy from Exit or Change login or confirm Copy in place. If
the fourth option is selected, ae must hold. The proof follows the rows at
any width. Only the closing word of Copy can wrap alone. The fourth choice
always breaks immediately after the arrow in these captures.

For the refresh regression, compare `git diff e279aeb6b..851d5489a -- src/l2_model/watchdog.rs`.
The .101 reader knew only the account title. The .102 reader also names the
organization title, so the existing prompt check already wins over the old
limit. The refusal must tell the operator which dialog is live.

### Copy confirmation and ready composer

The 120col account and 80col organization fixtures come from two disposable
Claude Code 2.1.358 conversations on 24 December 2026. Each series starts at
the first rule with Copy already selected (3). Enter shows Go Back (3b).
One Up highlights Continue (3c). Enter there shows the Copied notice above
the empty ready (Branch) composer (5). The option markers and the paragraph
and title breaks are measured. The integration playback tests the visible
transition only. The session file and its successor ID are outside this proof.

We kept the dialog through its final hint and the ready frame from the copy
notice through the last status row. We removed earlier conversation rows and
trailing empty space. The address uses the same width-preserving x padding
as above. Example Data Services Firm has the measured width and the notice
wraps before Firm. Both directory and branch labels now read sample.

The 80-column ready fixture has fewer blank rows above the composer than the
live pane. Its height is not a measurement.

### Account questions with a conversation title (copytitle)

Claude Code 2.1.358, 25 December 2026. The masked organization captures
start at the dialog rule and stop at the title, omitting trailing blank rows.
At 80 columns the title is cut. At 120 it fits. The first selection here is
Copy. The second question starts on Go Back and one Up selects Continue.
The account login drew a ▔ rule without a title. The account cases with a
─ rule and a title are synthetic, using a measured title of the same width.
The ready composer with a colour reset is a replay of the style transition
on the measured plain composer, with a synthetic title and status.
