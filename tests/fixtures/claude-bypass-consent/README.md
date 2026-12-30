# Claude Code's consent for Bypass Permissions

Captured on macOS on 2026-12-30: Claude Code 2.1.358, tmux 3.8, a private pane with a scratch home
that never accepted this mode. No login, no real conversation. The size in a name is columns by rows.

| Fixture | Frame |
|---|---|
| `consent-{120x40,80x24,40x23,39x12}-2.1.358.txt` | first option selected, plain text with 40 rows of history: what the watchdog reads |
| `consent-yes-{80x24,40x23}-2.1.358.txt` | the same with the second option selected |
| `consent-{80x24,40x23}-2.1.358.esc` | the visible screen alone, with its colors: what a delivery reads first |

**Load-bearing:** one full-width `─` rule and no composer; the title
`WARNING: Claude Code running in Bypass Permissions mode` under it, in two rows at 40 and 39 columns;
two options without numbers, one of them selected; the hint `enter to confirm · esc to cancel` as the
last row. At 40x23 the rule and the title have scrolled away: only the history still shows them.

The question of a resumed conversation ends with the same hint, so the hint alone proves nothing. The
answer accepts a risk for the person: ae names the question and never answers it.

No file here is narrower than 39 columns. At 30 columns the hint wraps too.
