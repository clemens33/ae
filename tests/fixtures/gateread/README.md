# What the delivery gate reads on a measured screen

Styled captures (`capture-pane -p -e`) of private panes on 2026-12-28: scratch home, a local stub
for the model, no login and no real conversation. `tests/it/gateread_spec.rs` reads them. The size in
a name is columns by rows. Do not edit a frame by hand.

| Frame | Screen |
|---|---|
| `claude-draft-quote-2.1.358-120x40.esc` | a draft of two rows, the second one is a quote mark alone |
| `claude-status-arrow-2.1.358-120x40.esc` | empty box, the status line of the user starts with `❯` |
| `claude-status-invoice-2.1.358-120x40.esc` | empty box, the status line of the user names a folder `invoice-service` |
| `claude-agent-invoice-2.1.358-100x30.esc` | empty box, a background agent `Review the invoice export` runs |
| `claude-hindi-line-2.1.358-80x40.esc` | empty box under a line of Hindi: more characters than cells |
| `codex-side-focused-0.180.0-*.esc` | `/side`: the side chat has the focus. Up to 80 columns it hides the main thread; up to 50 columns no row says `Side from main thread`; below 27 columns the hint in the box is cut |
| `codex-main-0.180.0-24x30.esc` | the same pane before `/side`: the empty box of the agent, its hint is cut as well |
| `codex-side-used-0.180.0-40x30.esc` | the same after a first message: the tab has another name |
| `codex-side-main-0.180.0-*.esc` | `ctrl-/` back to the main thread, its box is empty. From 100 columns on the side chat stays beside it |
| `codex-side-main-draft-0.180.0-100x30.esc` | the same with `half a thought` typed into the main box |
| `codex-side-main-table-0.180.0-100x30.esc` | the same with three pasted rows: a table row with `│`, a line that ends in `│`, and `›` |

`readings.txt` holds one line for each measured frame of Claude, Codex and Muse in `tests/fixtures`:
frame, tool, verdict of the gate, content cells, rows of these cells, state that the watchdog reads,
`draft` or `-`, dictation. The gate column says `Dialog` where the screen shows a dialog and no input
box: the gate reads it as occupied, and the count of its cells and rows is left open. The values are
those of ae 2026.12.134 with the change of `region.rs` in 2026.12.135. Copies of the reading rules
computed them. The watchdog of the released binary read the same state on a private pane that showed
each frame.
Fourteen frames of Claude have a newer state, draft or dictation, and the `stock-claude` frames are
new: since then the mode row closes a box without the status line of the owner, and a finished row
may wrap.
Left out are the frames that the spec names itself, and two screens in `login-expiry/` whose rule
somebody shortened by hand: their reading may change from occupied to empty.
