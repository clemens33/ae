# A turn of Claude Code that ended on an error

Captured on macOS on 2026-12-30: Claude Code 2.1.358, tmux 3.8, a private pane with a scratch home, a
dummy key and a local stub for the model that answered with the errors. The size in a name is columns
by rows. `tests/it/errsign_spec.rs` reads the screens, and `tests/it/deliver/errhint_spec.rs` draws
the `.esc` in a pane and sends messages to it.

A `.txt` is what the watchdog reads: `capture-pane -p -J -S -40`, plain text. An `.esc` is the visible
screen with its colors. Blanks at the end of a row are cut in a `.txt`, and the no-break space after
`❯` stays. The port of the stub reads 54815 everywhere.

| Frames | Screen |
|---|---|
| `hint-send-*` | an empty box with the grey words `Send a message to try again`, after a 503 |
| `hint-fixed-*` | an empty box with the grey words `Once fixed, send a message`, after a 401 |
| `typed-end-*`, `typed-home-*` | the words of `hint-send` typed by a person, the cursor behind them or on the first letter |

**Load-bearing:** the hint is one cell with the cursor (`ESC[7m`) and then faint text (`ESC[0;2m`).
Typed text is never faint, also where the cursor stands on its first letter.

**Not measured:** Linux, and a pane so narrow that a hint wraps.
