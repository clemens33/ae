# Codex start frames

The real codex 0.180.0 between its first frame and the moment it takes a turn, captured 2026-12-26 with
`capture-pane -p -e`: a private tmux server, a fresh git folder, a scratch `CODEX_HOME` with a local stub as model
provider, no login, `codex --yolo -c model_reasoning_effort=high -c developer_instructions=probe`.

| Fixture | Frame |
|---|---|
| `codex-start-0.180.0-<size>.esc` | still starting: the empty ruled box and `? for shortcuts` under it, no model footer |
| `codex-ready-0.180.0-<size>.esc` | ready, in a trusted folder: the header row `permissions:`, the empty box and the model footer; at 39 columns the footer wraps inside the path |
| `codex-ready-default-0.180.0-80x24.esc` | ready with no `-c model_reasoning_effort`: the footer says `default` |
| `codex-ready-nova-0.180.0-<size>.esc` | ready with `-m gpt-6.9-nova`, a model name that ae does not know |
| `codex-ready-probe-0.180.0-80x24.esc` | the same with `-m ae-probe-nova` |
| `codex-ready-folder-0.180.0-80x24.esc` | ready with `status_line = ["current-dir"]`: under the box the folder stands alone |
| `codex-ready-plain-0.180.0-200x50.esc` | ready with `status_line = []`: under the box only the hint row stands, with `100% context left` |
| `codex-draft-plain-0.180.0-200x50.esc` | the same with `half a thought` in the box: the hints are gone, the right part of that row stays |

The last six were captured on 2026-12-30 with a provider that does not answer. The footer says `default` then, and
`high` 2 to 9 s later.

Sizes: 80×24, 200×50 and 39×23; `nova` has the last two. The random part of the probe folder's name is replaced by a text of the same
length, so no row changed its width or wrap. No account, user name or home path appears.

**Measured (52 starts):** codex draws the starting frame at about 0.5 s. At one moment, 0.5 to 6 s after the start, it
is replaced by the ready frame or, in a folder codex does not know, by its trust question (`../codex-trust/`). The
question never came after the footer (0 of 42). After the question is answered the starting frame can stand again for
about 0.2 s. A paste on the question is lost, and an Enter on it accepts it. A paste while starting may be drawn up to
1.6 s late.

**Measured (2026-12-30):** in 21 starts, with a status line of three kinds, only `? for shortcuts` stood under the
empty box until codex was ready or asked its question. With a text in the box nothing stood there until then (3 starts).
A second codex in the same pane clears the screen first, so no older box stands above its starting frame (3 starts).

`tests/it/codexfake.rs` replays these frames.
