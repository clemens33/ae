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
| `codex-start-shaded-0.180.0-<size>.esc` | still starting while a terminal looks at the session: a box without rules, a blank row, the hint |
| `codex-ready-shaded-0.180.0-200x50.esc` | that box, ready with no `-c model_reasoning_effort` |
| `codex-<state>-shaded-<setting>-0.180.0-<size>.esc` | that box with the settings `nova`, `folder` and `plain` from above |

The frames from `nova` on were captured on 2026-12-30 with a provider that does not answer. The footer says `default`
then, and `high` 2 to 9 s later. For the `shaded` ones a terminal was attached to the session. It answered the question
for its background with `rgb:1c1c/1c1c/1c1c`.

Sizes: 80×24, 200×50 and 39×23; `nova` and `start-shaded` have the last two. The random part of the probe folder's name
is replaced by a text of the same length, so no row changed its width or wrap. No account, user name or home path
appears.

**Measured (52 starts):** codex draws the starting frame at about 0.5 s. At one moment, 0.5 to 6 s after the start, it
is replaced by the ready frame or, in a folder codex does not know, by its trust question (`../codex-trust/`). The
question never came after the footer (0 of 42). After the question is answered the starting frame can stand again for
about 0.2 s. A paste on the question is lost, and an Enter on it accepts it. A paste while starting may be drawn up to
1.6 s late.

**Measured (2026-12-30):** in 21 starts, with a status line of three kinds, only `? for shortcuts` stood under the
empty box until codex was ready or asked its question. With a text in the box nothing stood there until then (3 starts).
A second codex in the same pane clears the screen first, so no older box stands above its starting frame (3 starts).
As soon as codex learns the background colour, it draws the box without rules: in 21 starts with a terminal attached to
the session, and in one with a `window-style` of tmux. The rows under that box are the same, behind a blank row.

`tests/it/codexfake.rs` replays these frames.
