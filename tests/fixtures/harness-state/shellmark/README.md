# Claude Code with a background shell

Frames of a finished turn with an empty box while a background shell still runs
and the controls after the shell ended. The `shellmark` specs read them.

Raw `capture-pane -p -e` output of the whole screen, unedited. No row is masked.
The file names do not start with the tool word on purpose:
`tests/it/toolversion_spec.rs` takes each adapter's measured release from names
that do, and no reader has proved 2.1.357 yet.

| Fixture | Renderer, size | Frame | Verdict of `classify` at d4974a611 (read from the code, not run) |
|---|---|---|---|
| `shell1-fullscreen-2.1.357-80x24.esc` | fullscreen, 80x24 | one shell: `· 1 shell · ↓ to manage` on the mode row, `· 1 shell still running` on the done row | Idle |
| `shell1-classic-2.1.357-120x40.esc` | classic, 120x40 | the same | Idle |
| `shell1-hint-statusrow-classic-2.1.357-120x40.esc` | classic, 120x40 | the classic seat after a minute idle: the `/clear` hint, right-aligned on the status row | Idle |
| `shell1-hint-moderow-nostatusline-classic-2.1.357-120x40.esc` | classic, 120x40 | the same with NO status line: the hint on the mode row, beside the shell cell | Unknown (no status row) |
| `shell2-fullscreen-2.1.357-80x24.esc` | fullscreen, 80x24 | two shells: `· 2 shells · ↓ to manage`; only the newest done row says `2 shells still running` | Idle |
| `shell-ended-fullscreen-2.1.357-80x24.esc` | fullscreen, 80x24 | control: both shells ended. No cell on the mode row, and no done row keeps `still running` | Idle |
| `shell-ended-classic-2.1.357-120x40.esc` | classic, 120x40 | control: the classic seat after its shell ended | Idle |
| `shell1-fullscreen-2.1.357-37x24.esc` | fullscreen, 37x24 | one shell, the cell cut: the mode row ends `· 1 shel`; the done row wraps | Unknown (wrapped done row) |
| `shell10-fullscreen-2.1.357-39x24.esc` | fullscreen, 39x24 | ten shells, the cell cut: the mode row ends `· 10 shell`; the done row wraps | Unknown (wrapped done row) |
| `shell-none-fullscreen-2.1.357-39x24.esc` | fullscreen, 39x24 | control: no shell ever ran. The mode row ends with the mode, without `(shift+tab to cycle)` | Idle |

Where the hint stands: with a status line, Claude Code 2.1.357 drew it on the
status row. Without one it drew it on the mode row. ae recognizes a Claude box
only with a status row, so the second frame is not one ae can prove today.

## The mode row of a narrow pane

Measured with one shell in one fullscreen pane, resized to each width. 2.1.358
drew the same rows. The row is cut, never wrapped.

| Columns | Mode row after `⏵⏵ bypass permissions on` |
|---|---|
| 39, 38 | ` · 1 shell` |
| 37 | ` · 1 shel` |
| 36 | ` · 1 she` |
| 35 to 32 | ` · 1` |
| 31, 30 | ` ·` |
| 29, 28 | nothing: the same row as an idle seat |

An idle seat drew nothing after the mode at every width from 39 to 28. The cuts
` · 1 sh` and ` · 1 s` in the `shellmark` specs are derived: no measured width
drew them.

## How the frames were made

- Claude Code 2.1.357, the unmodified installed binary, with
  `--dangerously-skip-permissions`. The banner's model name is the binary's
  default; no model answered.
- tmux 3.8, a private server (`tmux -S <scratch>/sock -f /dev/null`), one
  session per pane size.
- Renderer: the `tui` setting in the scratch `settings.json`, `fullscreen` or
  `default` (classic).
- Status row: SYNTHETIC text. A `statusLine` command in the scratch home prints
  `🧠 Haiku 5.5 (medium)  📁 xx  🌿 main  $0.00`. The vendor binary draws the
  frame, the shell cell and the hint.
- Stub: a local server for `POST /v1/messages` with a dummy API key. It answers
  a prompt `RUNBG<n>` with one `Bash` call with `run_in_background`, running
  `until [ -f release<n> ]; do sleep 1; done`, and everything else with one line
  of text. It reports 173400 input tokens. Its answers carry neither the shell
  cell nor the hint text. The shell was ended by creating `release<n>`.
- Environment (`env -i`): scratch `HOME` and `CLAUDE_CONFIG_DIR` (onboarding and
  folder trust pre-answered), `PATH=/usr/bin:/bin:/usr/sbin:/sbin`,
  `TERM=tmux-256color`, `LANG=en_US.UTF-8`, `SHELL=/bin/zsh`,
  `ANTHROPIC_API_KEY` (dummy), `ANTHROPIC_BASE_URL`, `DISABLE_AUTOUPDATER=1`,
  `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1`.
- Thresholds: the classic seats also had `CLAUDE_CODE_IDLE_THRESHOLD_MINUTES=1`
  and `CLAUDE_CODE_IDLE_TOKEN_THRESHOLD=1000`, which bring the hint up after
  about a minute. The fullscreen seat had neither.
- The 37 and 39 column frames came from a second session with the same method.
  There every shell ran `sleep 613` and was stopped with the seat, and ten
  prompts started the ten shells.

## Limit

No login was used. A live seat with a login could draw these rows differently.

At 29 columns and below nothing of the cell is left, so the mode row cannot tell
a running shell from none.
