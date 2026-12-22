# Claude titled composer and auto-compaction captures

Captures of Claude Code 2.1.353 and 2.1.354 on tmux 3.7b on 2026-12-22.
The fixture names record the renderer, CLI release and pane dimensions.
A is the auto-compact counter, B the titled upper rule, C the idle-compaction
notice. `foot` is the narrow classic footer counter, `status` the wide
classic status-row counter, `cut` the truncated title. Except C, these are
private vendor-only tmux probes, plain or styled as their suffix indicates.
Synthetic user prompts and masked project, path, title and accounting text
are retained only to preserve the drawn shape. C is the sanitized bottom
portion of two real idle vendor seats. Its trailing blank rows are not
independently proven capture bytes. No live session or credentials are
required to run the tests.

The six 160-column width captures are from Claude 2.1.354 with tmux 3.7b.
The two wide-symbol groups contain 37 measured double-cell symbols each.
Variation-selector-16 warning, ZWJ and narrow pictograph widths are currently
unproved by the scalar-width table and the corresponding title frames refuse.

Tests compose the previously measured login and usage-limit fixtures with
these title/counter shapes, use a measured done row over startup title
geometry for width checks, and mutate rows for negative controls. These
compositions and adversarial draft rows are synthetic, not new live captures.
