# Text in the input box of Claude Code during a turn

Captured on macOS on 2026-12-30: Claude Code 2.1.358, tmux 3.8, a private pane with a scratch home
and a local stub for the model. The size in a name is columns by rows. While text stands in the box,
Claude offers no interrupt. Only its own row above the box shows the turn.

A `.txt` is what the watchdog reads: `capture-pane -p -J -S -40 -E -`. An `.esc` is the visible
screen with its colors. Blanks at the end of a row are cut and the no-break space after `❯` stays.
The project path reads `~/work`.

| Frames | Screen |
|---|---|
| `text`, `insert` | one row of text, with the usual keys and with vim keys in INSERT |
| `rows`, `scrolled`, `short` | more text: a notice at the right edge below the spinner, a box that scrolls, and one that fills a pane of 12 rows, so that no mode row is visible |
| `tasks`, `tasks-empty`, `tasks-hidden` | an open task list, the same over an empty box, and the list hidden with ctrl+t, where the spinner wraps too |
| `name`, `name-alone`, `name-calm` | the spinner carries a long task name. At 40 columns it wraps at any letter, and the sign can stand alone. `calm` is reduced motion |
| `name-hook` | a hook runs below a task name that fills its row, so the bracket starts the next row, in column 0 or 1. `insert` has an empty box and vim keys in INSERT |
| `calm` | reduced motion: `●` in place of the spinner |
| `shell` | a command in shell mode: no `❯` and no mode row |
| `retry` | the wait for the next try after an API error, wrapped |
| `refused`, `offline` | the same wait after a lost connection, at a width where the row ends behind the bracket of the cause |
| `tasks-done`, `stopped`, `gaveup` | the same text at rest: after the turn, after Esc, and after the last failed try |

**Load-bearing:** the live row in the first column and its wrapped rows in column 0 or 1; the two
blanks before every row that hangs below it; the empty row below a sign that stands alone.

**Not measured:** below 40 columns, Linux, and a turn behind an open slash or `@` menu, which stands
in place of the spinner.
