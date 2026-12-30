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
| `429-*`, `529-*`, `503-*`, `refused-*`, `host-*`, `dropped-*`, `lost-*` | the turn ended on an error that passes by itself: three answers of the server, a refused connection, an unknown host, a reset connection, and a stream that broke in the middle of an answer |
| `429-notice`, `529-classic`, `529-100x50` | the same with the effort notice right below the error, in the classic renderer, and in a large pane with 35 blank rows below the error |
| `500-*`, `malformed`, `400`, `401`, `403`, `404`, `413`, `token` | the turn ended on another error; `token` is a 401 for a dummy login token |
| `retry-*`, `stream` | Claude waits for its next try; in `stream` it goes on without streaming |
| `after-*` | the next turn after a 503 worked |
| `hint-send-*` | an empty box with the grey words `Send a message to try again`, after a 503 |
| `hint-fixed-*` | an empty box with the grey words `Once fixed, send a message`, after a 401 |
| `typed-end-*`, `typed-home-*` | the words of `hint-send` typed by a person, the cursor behind them or on the first letter |

**Load-bearing:** the sign `∷` in the first column, the wrap with an indent of two, and no row of a
finished turn below an error. The hint is one cell with the cursor (`ESC[7m`) and then faint text
(`ESC[0;2m`). Typed text is never faint, also where the cursor stands on its first letter.

**Not measured:** Linux, a login that really expired, and a pane so narrow that a hint wraps.
