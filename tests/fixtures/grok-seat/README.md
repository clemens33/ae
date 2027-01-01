# The session record of real Grok seats

`meta` is the record of one session of ae 2027.1.4 with a lead and one spawned worker, both
Grok 1.0.122 against a local stand-in of the model API, without a login and without spend.
Recorded on 2027-01-01 in a private tmux server with its own `HOME`, `AE_HOME`, `CONFIG_FILE` and
`GROK_HOME`, with `version_probe = on`. The folder of the run is written `<root>`.

**Load-bearing:** a Grok seat has no `launched.<slot>`, `launched_model.<slot>`,
`launched_effort.<slot>` or `launch_time.<slot>` row, because ae records these only for a client
whose model it reads or whose conversation it captures after the start. `config_home.<slot>` is
`absent`. The `grokstate187` cells build each seat from the rows of the spawned worker.

Also measured in that run: `pid_start` in `active_sessions.json` is the kernel's start time of the
process in microseconds (macOS), and the process that Grok records is the one `grok` child of the
pane's shell.
