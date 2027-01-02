# Commands

```text
ae                     Restore crashed sessions, then open the app on every recorded
                       session, running or stopped, when stdin and stdout are a
                       terminal (none recorded: create one from the current directory);
                       otherwise attach to the fleet server's most recently used
                       session, and inside that server list the fleet
ae --tmux              Bare ae with the tmux view: attach (list inside), never the app;
                       --tmux --no-attach is a usage error, exit 2
ae <name> [--local|--copy|--worktree] [--dir <path>] [--no-attach] [--tmux]
                       Start, resume or reattach a session, then open the app on it
                       when stdin and stdout are a terminal. Outside tmux without a terminal
                       on stdin, print the attach command. Otherwise attach in tmux.
                       --dir selects a new session's origin; --no-attach prints the
                       exact attach command and exits; --tmux keeps the tmux view
ae <new-name> --setup <name>
                       Start a new session with admitted profiles for a lead and optional colead
ae <name> --resume     Resume an existing session and never create one. A stopped session
                       named like an ae command (sessions, lists) resumes only with it
ae <name> --resume --no-attach --expect-uuid <uuid>
                       Bound resume: resume only the stopped session whose record names
                       this uuid, in place on its recorded server; never create, never
                       reattach. The one launch the orchestrator seat may run
ae <name> --solo       lead only, no colead (the default of a fresh config)
ae <name> --colead <profile>
                       First launch: seat a colead beside the lead (layout lead-pair)
ae <name> --solo       On a recorded pair: drop its colead (asks first; see Modes)
ae <name> use <alias>  Start session with a specific agent as main
ae <name> --seat <agent>=<profile> [...]
                       Replace selected launch-seat profiles; --lead and --colead
                       are shortcuts for those agent names
ae list [--all|--stopped|--needs-attn]
                       List sessions (running by default; --all adds stopped
                       history, --needs-attn only those needing attention)
ae login-start on|off|status
                       Restore eligible sessions at Mac login (off by default)
ae upgrade             Install the latest tagged immutable release; no extra arguments;
                       unpinned exits already-current when latest is not newer.
                       Also moves every session it can place to the new version and
                       restarts the companion daemons
ae next [--attach]     Name the top running session needing attention (read-only;
                       alias: ae jump). --attach jumps to it. Non-zero when none.
ae brief [name] [--all] [--since <dur>] [--full] [--seat <agent>]
                       Card a session: goal, the latest note per memo topic, each agent's
                       declared state, and who is waiting on you. Read-only.
                       --full cuts nothing and adds a uuid line and each waiting seat's declaration view token.
                       --seat prints ONE seat's seed pack instead of the cards
ae fleet run --items FILE --using SEATS --out DIR
                       Run one job per non-empty line in the foreground
ae fleet status DIR    Show counts and unfinished items
ae setups [--dir PATH] [--session NAME] [--json]
                       Preview setup seats and reasons without starting a session
ae profiles --for ROLE [--class bounded|ordinary|reserved] [--session NAME] [--burn]
                       [--pair ROLE [--strong] | --against SEAT]
                       The profiles your [admission] policy admits for a role, in your
                       [roles] order, judged over the stored quota readings, and why it
                       excludes the others. Advice only, read-only
ae profiles picture [--for ROLE]
                       Every global profile with its model, effort, client, the catalog's
                       list price and limits, and your [profile_notes]. Advice only, offline
ae profiles refresh [models.dev]
                       Ask the sources [workspace] profile_sources names for their
                       measurements, 24 h after a 200 or a valid 304 and 6 h after a
                       failure at the earliest, for the picture to show
ae features [name on|off]  List or change global feature switches
ae quota [--json]      Show bounded local quota snapshots for every configured account;
                       --json prints the same rows as one JSON document
ae quota clear STEM [-y]
                       The human ends one scope's vendor block, the only way a block ends;
                       asks first, and an agent seat is refused
ae usage [name…] [--hourly] [--json]
                       Show offline API-equivalent usage for all live sessions, or
                       only the named live sessions
ae board [session…] [--since <ts>] [--json] [--follow] [--lines <n>] [--assistant]
                       The filtered cross-fleet record: genuine human turns from
                       every seat's harness transcript (Claude Code, Codex, Grok,
                       Muse, Antigravity and OpenCode)
                       --assistant adds the model's replies (text only; off by default)
                       --follow keeps printing new rows and coverage changes every 5 s
                       --lines clips each text body to its first <n> lines, with a
                       marker for the dropped remainder (refused with --json)
ae chat [session] [--follow] [--all]
                       The human lane of one session: lead-pair pane turns,
                       chat asks and replies, live decision cards, and every
                       seat that needs you; /open <seat> selects its pane
ae app [session] [--new]
                       The fleet as a terminal UI: sessions in a sidebar, the selected
                       one's Agents, and its chat; typing asks at home; /open <seat>
                       opens a seat's pane, outside tmux by handing this terminal
                       to it. Plain ae opens it; a hand-typed ae app prints a
                       one-line hint saying so. One app runs per ae home: a second
                       one focuses it in the same tmux server and takes over from
                       anywhere else. --new starts another app that holds no record
ae web [--port N] [--sign-out]
                       The orchestrator chat in a browser tab on this machine: a
                       foreground listener on 127.0.0.1 (default port 7480) that
                       prints a one-time link; Ctrl-C stops it. Open tabs stay signed
                       in across a restart; --sign-out ends every kept session first
ae orchestrator        Start or reattach the orchestrator seat: a local session named
                       orchestrator, drawn as a `◆` button after the menu glyph
ae orchestrator --popup
                       Pick a live session in a tmux menu; its lead pane gets the
                       client. Opened above the bottom-left status-bar ≡/= button,
                       before the session list,
                       or +N overflow count. Needs tmux >= 3.4
ae orchestrator --settings
                       Internal status-button route for the bottom-right,
                       exact-client settings menu. Installed bindings supply --client
ae doctor              Check local environment and ae config
ae doctor --refresh [name|all]
                       Regenerate helper scripts and workspace.md in existing sessions
ae init [--yes] [--ask-first] [--lead <profile>|--lead-harness <h> --lead-model <m> --lead-effort <e>]
        [--colead <profile>|--colead-harness <h> --colead-model <m> --colead-effort <e>|--solo]
        [--orchestrator <profile>|--no-orchestrator] [--palette <p>] [--force]
                       Discover harnesses and propose or write the global config
ae rename [old] <new>  Rename a running session; its watchdog tells each running seat the
                       new name, helper paths and goal (`⟦ae:ctx⟧`), or the output says NOT told
ae rename <old> <new> --expect-uuid <uuid>
                       Bound rename: rename only if the old name is the session with this
                       uuid and no seat declares working, waiting-agent or blocked
ae watchdog <start|stop|status> [name]
                       Toggle the stale-agent watchdog (per-session, persists across resume)
ae telegram <start|stop|status>
                       Machine-global Telegram bridge — see Telegram bridge reference
ae teams <start|stop|status|resolve>
                       Teams bridge, one daemon per state root, off by default — see ae teams
ae stop [name] [--reason <text>]
                       Pause session, keep ae + agent conversation state for resume;
                       the reason (one line, at most 200 characters) shows in the
                       orchestrator chat's fleet feed and in the session's stop rows
ae stop <name> --expect-uuid <uuid> [--reason <text>]
                       Bound stop: stop only if the name is the session with this uuid
                       and no seat declares working, waiting-agent or blocked
ae archive preview [name]
                       Print the digest an end would archive. Read-only: writes nothing,
                       emits no event, does not stop the session
ae <name> --from <archive-uuid>
                       Start a NEW session that explicitly continues an archived one
ae compact [name]
                       Compact every fixed seat of a session in place: checkpoint
                       each seat's durable state, then paste its compaction command
ae refresh <session> [agent] [--expect-uuid <uuid>]
                       Give one idle Claude or Codex seat its current instructions and
                       keep its conversation: exact resume, checkpoint, compaction
ae reboot [-f] [--digest-only] [--keep-history] [name]
                       Archive the session and start a fresh one under the SAME name,
                       continuing from that archive. Local mode only in v1.
ae end|rm [-f] [--purge-history|--keep-history] [name]
                       End session. With --copy or --worktree, commit new work and
                       push it to ae/<name>, unless a remote branch already holds it
                       or there is no origin. ARCHIVE the session's memory
                       to ~/.ae/archive/<session-uuid>/, then remove ae state and the
                       session's own copy or worktree, if ae proves that a remote holds
                       its commit and that nothing in it would be lost. KEEPS the
                       per-session claude/codex conversation files by default (token history);
                       --purge-history deletes them AND writes no archive.
ae end <name> --keep-history --expect-uuid <uuid>
                       Bound end: keep the history and end only the session with this uuid;
                       the one end the orchestrator seat may run
ae licenses            Print the licenses and notices for this platform offline
ae version             Show version, tmux floor, auto-upgrade policy, and last check
ae help                Show short help
```

For command help, use `ae stop --help` or `ae stop -h`. The help flag must come last.
If an earlier word after the command starts with `-`, the command parses the arguments as usual.
For example, `ae stop demo --reason --help` uses `--help` as the reason.

Every lead's injected role includes `NEVER BUILD`: spawned workers make every product, test and docs tree change so leads preserve context for judgment and gates.

When run inside an ae session, `stop`, `end`, `watchdog`, `rename` and `doctor --refresh`
detect the current session automatically.

When a launch name resolves to the session the caller's pane already belongs to, `ae`
prints `you are in '<name>'` and exits 0. Naming another running session still switches
the current tmux client to it.

Entering a session by any path — fleet-strip click, prefix-s, `ae next`, the orchestrator
picker, or plain `tmux switch-client`/`attach` — lands on that session's lead pane, except that opening a seat from `ae app` lands on that seat's pane ([Opening a seat](../app.md#opening-a-seat)).

### Retired words

Three commands were cut rather than ported to the Rust core. Two keep a **refusing arm** in
the core instead of being deleted, because anything the core does not match falls through to
a launch and a launch takes its single positional as a session name — a bare `ae status` would
otherwise create a session called `status`.

| Word | What now |
|---|---|
| `ae status [name]` | Refuses (exit 2). `ae list` answers the same question from one implementation, and its per-session sub-line already carries the state, goal and attention rollup `status` printed. Inside a session, the `peek` helper shows one agent's recent output |
| `ae hub` | Refuses (exit 2). The orchestrator seat is [`ae orchestrator`](#ae-orchestrator); the fleet picker is [`ae orchestrator --popup`](#ae-orchestrator---popup) |
| `ae transfer <name> <ssh-target>` | Gone, no arm. Cross-machine session sync was ruled cut rather than ported |

Any other `_`-prefixed word nobody serves also fails closed with exit 2, for the same
fall-through reason.

## `ae fleet`

Enable the global switch with `ae features fleet on`. The pool runs Claude,
Codex, Grok and Antigravity (`agy`). Use configured profiles for Grok and
Antigravity. Only Claude and Codex support composed seats.

Put one question per line in `questions.txt`. To compare answers from three
providers, name a Claude profile, a Codex profile and a Grok profile in that order.

```text
ae fleet run --items questions.txt --using fable52md,luna6orch,grok47h --each --out answers
ae fleet status answers
```

The runner stays in the foreground. A calling agent can run it as a background job.
ae does not sandbox a job. Each agent starts in a fresh `DIR/work/n-k` directory.
Use trusted items and seats. Jobs cannot start another fleet.

A configured profile keeps its own permission options. Claude keeps
`--permission-mode bypassPermissions`. Codex keeps `--yolo` and passes
`-a never` to `exec` as `-c approval_policy=never`.
Use `codex -s read-only -a never …` in a profile to limit a job even if your Codex
configuration allows writes. The `-a never` option prevents automatic approval
of commands outside the sandbox. Codex also reads
`sandbox_mode` and `approval_policy` from your configuration. These settings apply to
every job, including composed seats, subject to profile flags and managed policy.
If neither the profile nor the Codex configuration sets a sandbox, Codex exec
normally runs read-only. The job can answer but cannot write. In a trusted
directory or repository, Codex can instead allow writes in the working directory.
`--yolo` disables both approval prompts and the Codex sandbox, so the job
can write anywhere you can.
A composed seat uses the client settings and supplies no tool approvals.
Grok keeps `--always-approve`, `--permission-mode` and `--sandbox PROFILE` if set.
Antigravity keeps `--dangerously-skip-permissions`, `--sandbox` and `--mode` if set.
Antigravity jobs disable slash commands and run without a shared server.

- Give `--using` a comma-separated list of profiles, approved `profile@client`
  pairs or [composed seats](#seat-composition). A job uses the account of the
  selected seat. The runner clears a different configured client directory
  inherited from the caller before it applies the seat settings.
- Write one item per line. Supply 1 to 4096 non-empty lines. Seats take turns.
  `--each` sends each line to every seat. With `--prompt FILE`, the file must
  contain `{item}`. ae replaces every `{item}` with the line. If any seat uses Claude or Grok,
  the runner refuses the entire run before any job starts when the first non-blank
  character of any prompt is `/`. Put words before `{item}` to treat the line as
  text. The runner sends the prompt on stdin.
- `--jobs N` permits 1 to 100 concurrent jobs and defaults to 4.
  `--timeout SECONDS` sets the per-attempt limit, normally 1200 seconds.
  The runner retries a bad answer or a failed exit once. A timeout or login
  failure ends that job. A usage limit parks the client for this run.
  For Grok and Antigravity, an unknown limit message counts as a failed attempt.
  The runner uses only the limit messages it already recognizes.
  When many jobs start together, a provider can slow down even a small model.

Use a new or empty output directory. The private directory holds the manifest,
`index.tsv` and the final answers `n-k.md` or failure reports `n-k.err`.
Numbers start at 1 for the item and the seat in the list. The index records
item number, seat, status, seconds and client label. Each stream has a 1 MiB cap.
ae creates only the last folder. A second run needs to wait until the first ends.
To add questions, append them to the items file and repeat the same command.
Use a new `--out` if you edit, remove or reorder earlier items, change the prompt
or seats, or switch `--each` on or off.

`run` prints the job count, concurrency, time limit and work folder on stderr.
Each failed job names the reason and the report file. The summary on stdout
counts `ok`, `failed`, `timeout`, `limit` and `skipped`. Exit zero means every job succeeded.
After Ctrl-C, the guard stops the jobs and reports the last counts on stderr.
Repeat the same command to keep finished answers and retry unfinished jobs.

`status` prints counts and unfinished items. Indented lines show each failure,
time limit, usage limit or skipped job. With several reports for one item, check
`n-*.err` for the reasons. A job with no result yet can be waiting, running or interrupted.

## `ae chat`

`ae chat [session] [--follow] [--all]` opens the human lane of one session.
`prefix h` toggles its `chat` window; `prefix H` jumps to the lead pane.
See [Chat](../chat.md) for input, replies, coverage, and the follow view.

`ae console` is a deprecated alias of `ae chat`, with the same flags and output.

## `ae app`

`ae app [session] [--new]` draws the fleet as a terminal UI beside the selected session's
chat; it needs a terminal on stdin and stdout. One app runs per ae home
([One app per home](../app.md#one-app-per-home)): a second `ae app` inside tmux on
the same ae-owned server switches your client to the running app and exits 0; from
anywhere else it takes the app over, and the old app saves its view and quits.
`--new` starts another app that holds no record and never writes the saved view. Plain `ae` is the way in
([tmux server](#tmux-server)); a hand-typed `ae app` that opens prints
`ae app: plain ae opens the app` on stderr, which ae's own starts never do.
`[workspace] chat = app` runs it in the `chat` window. See [App](../app.md) for the layout, keys and ownership.

## `ae web`

`ae web [--port N] [--sign-out]` serves the orchestrator chat to a browser on this machine. It runs in the
foreground, listens on `127.0.0.1` only (port 7480 unless `--port N`, N in 1..=65535) and prints
`ae web: http://127.0.0.1:<port>/#c=<code>`: open that link once, in a browser on this machine.
One `ae web` runs per state root (lock `<state root>/web/lock`); a second one, or a busy port,
refuses with exit 1 before it prints any link. Ctrl-C stops it, and every link ends with it; a
browser session is kept in `<state root>/web/sessions` and works again after a restart or an upgrade.
`--sign-out` forgets every kept session before the listener starts; each flag counts once, in either
order. See [Web](../web.md) for what the page shows, what is kept and how it is secured.

On macOS, `W` in `ae app` starts `ae web --from-app <attempt> --port 7480` when none runs for the
app's state root, in the detached tmux session `ae-web` on the app's tmux server. That listener
prints no link or code anywhere, and it outlives the app. Stop it with Ctrl-C after
`tmux -L ae attach -t '=ae-web'`, or with `tmux -L ae kill-session -t '=ae-web'`
([Started by the app](../web.md#started-by-the-app)). `--from-app` takes 16 lowercase hex digits
and is the app's flag, not one to type.

`web` is a routed word ([Retired words](#retired-words) explains why a routed word matters): a
session can no longer be named `web`, so a launch or rename to `web` is refused, a launch that
derives its name from a directory called `web` names the session `web-1`, and the app's Start of
a stopped session named `web` refuses. `webs` becomes a near-miss: creating a session named
`webs` is refused with the hint `Did you mean: ae web?`, and a directory called `webs` derives
`webs-1`.

## `ae init`

If a launch needs a missing global config, ae asks these questions before it starts a session.
Both input and output must be terminals. A script can run `ae init --yes --ask-first` first.
Attaching to a running session skips setup.

For a new name such as `lsit`, ae checks for a command with two adjacent letters swapped.
It also checks for `start`, `new`, `attach`, `quit`, `exit`, `kill` and `restart`.
If you meant to create that session, answer yes or use `ae lsit --local`.

`ae init` resolves `claude`, `codex`, `grok`, `agy`, `opencode`, `gemini`, and `muse` through the same
PATH resolver as `ae doctor`. It runs no child process, performs no network or authentication
check, and reports those limits, with the tool's sign-in command, beside each found executable.
Shell aliases are not executable
files and are therefore invisible. Its proposal includes one `[clients]` no-op alias per found
tool (`claude = claude`, for example), followed by the profiles available for those
clients. Add `config_home` only to a second Claude or Codex client; see the
[second-account recipe](../getting-started/config.md#multiple-identities-of-one-cli).

The lead, the orchestrator and, when you opt in, the colead each choose a harness, a model of that
harness and an effort of that model, as three separate choices; the pick renders one `[profiles]`
line and binds the role to it. A fresh config seats the lead alone (`layout = lead-solo`, no
`workers`): the colead is opt-in through `--colead <profile>` or any `--colead-harness`,
`--colead-model` or `--colead-effort`, which add the `colead` roster row, `workers = colead` and
`layout = lead-pair`. On a terminal the colead's harness question defaults to `solo`; answer a
harness to seat one. A lead or colead line is named `<model code>-<effort>` (`opus56-high`,
`sol62-high`), an orchestrator line `<model code>-<effort>-orch` (`astra63-medium-orch`). The
default roster is derived from the found harnesses:

| Found set | Lead | Colead, when opted in | Orchestrator |
|---|---|---|---|
| Claude + Codex, with or without others | `claude-opus-5-6` high | `gpt-6.2-sol` high | `gpt-6.3-astra` medium |
| Claude, without Codex | `claude-opus-5-6` high | `claude-opus-5-6` high | `claude-fable-5-2` medium |
| Codex, without Claude | `gpt-6.2-sol` high | `gpt-6.2-sol` high | `gpt-6.3-astra` medium |
| Neither; Grok + agy, with or without others | `grok47h` | `gemini4neonh` | `grok47h` |
| Neither; other combinations | first found | second found, or solo | first found |

With Claude Code or Codex, the orchestrator default is a profile of its own, named
`<model code>-medium-orch` (`astra63-medium-orch`). It keeps the flags of the catalog's seat
profiles (Codex: `-a never`, not a lead's `--yolo`). Medium effort fits a seat that decides and
coordinates for you; `--orchestrator <profile>` binds a chore-tier profile for a seat that only
shows status and passes messages on.

Every role is offered the same models of a harness, by exact id. Claude: `claude-opus-5-6`,
`claude-fable-5-2`, `claude-sonnet-5-6`, `claude-haiku-5-5`. Codex: `gpt-6.2-sol`,
`gpt-6.3-astra`, `gpt-6.1-terra`, `gpt-6-luna`. Each has one row in the models.dev catalog
snapshot. A few older ids are not listed but are still accepted when typed or flagged: `claude-opus-5-5`,
`claude-sonnet-5-5`, `fable`, `gpt-6.2-astra`, `gpt-6.1-sol`, `gpt-6-astra`, `gpt-6-sol`. The ids and the efforts each
accepts are a dated table in `src/l3_services/init/roles.rs`, not a live probe (init runs no
child): that is each harness's own vocabulary, not a check that a given model accepts each
level. Grok, agy, OpenCode, Gemini and Muse have no table and keep their seeded profiles. A
model not in the table is refused; write its profile by hand in the config.

A prompt offers the efforts of the model's row in the models.dev catalog snapshot, as far as the
harness's effort setting can spell them; a model without a row offers its table efforts. A table
effort the row omits is not offered but still works when you type it or pass it as a flag:
`gpt-6.2-sol` offers `low` to `max` and still takes `ultra`.

`--lead-harness/--lead-model/--lead-effort` (and `--colead-*`) set one choice each; a model
alone names its harness, a missing model is the harness's first, a missing effort is the role's
(lead and colead `high`). `--lead <profile>` and `--colead <profile>` still bind a catalog
profile and cannot be combined with that role's trio; nor can `--solo` with `--colead-*`. An
unknown or unsupported harness, model or effort, or a pair neither the table nor the offer holds
(a Codex model on Claude, `ultra` on Claude or `gpt-6-luna`), exits 2 and writes nothing. On a terminal
each role asks harness, model, effort in turn (a harness change recomputes the other defaults;
answer a harness at the colead's question to seat one, or `none` at the orchestrator's to drop it), skipping any
step a flag settled.

After the roles, choose whether agents may run commands and change files without asking you.
Enter or an invalid answer repeats the question. After three unsuccessful attempts, init exits
without writing. EOF ends the prompt immediately.

- **1 or yes** keeps the default profiles. Agents can run commands and change files without asking.
- **2 or no** removes `--permission-mode bypassPermissions` from Claude Code, `--yolo` and `-a never`
  from Codex, and `--yolo` from Muse Code. Other tools keep their flags.
  Codex works freely in the project and temporary folders. It asks before it writes elsewhere or uses the network.
  Under `[workspace]`, ae sets `auto_trust = off` and `orchestrator_autostart = off`.
  Start the configured orchestrator with `ae orchestrator` so you can approve its commands.

`--ask-first` selects **no** and leaves the other questions in place. For scripts, use
`ae init --yes --ask-first` to select **no** or `ae init --yes` to select **yes**.
You can change the profiles and workspace settings later in `~/.ae/config`.

The palette question names its choices: `darcula`, `a` (neutral dark) and
`b` (warmer neutrals).

On a terminal init then offers further account homes, one question each, in name order. A home is
`~/.claude-<s>` or `~/.codex-<s>` where `<s>` is letters, digits, `_` or `-` and the client
label (the directory name without the dot) has at most 64 bytes. The entry is a real
directory (not a link), the tool is installed and the directory holds non-credential state
(a regular file `history.jsonl` or a real directory `projects/` for Claude or `sessions/` for Codex).
A home with no such marker can be added by hand using the
[second-account recipe](../getting-started/config.md#multiple-identities-of-one-cli). Answer `y` or `yes` to add
the client `claude-<s> = claude config_home=$HOME/.claude-<s>` (or the Codex form).
Press Enter or answer `n` or `no` to skip it. The answers ignore letter case.
After init writes the active config, it shows how to start a lead on each added account.
It keeps your lead profile when it uses the same tool. Otherwise it suggests a high-effort
lead profile for that tool. For example, with the default Claude lead you see
`Start a lead on claude-p: ae claude-p --lead opus56-high@claude-p`.
You can change the session name.

The default homes `~/.claude` and `~/.codex` are never offered, and `--yes` or a
non-terminal run adds none. Init reads names and file types only, never a file's content.

The fallback order is `grok47h`, `gemini4neonh`, `opencode`, `gemini`, `emberx`. Known xAI + Google choices satisfy
the provider-diversity note; OpenCode and Gemini proposals keep provider status unverified.
With Claude or Codex alone plus a fallback harness, the standing pair remains the same-provider
default and init names the available reviewer profile.

On a terminal, Enter accepts each bracketed default. After a wrong answer, ae lists the choices
and repeats that question. Three wrong answers to one question, EOF, Ctrl-C or
an overlong answer end init without writing a file. Without a terminal the proposal is printed but writing requires
`--yes`. `--solo` keeps the lead-only default explicit and refuses `--colead-*`;
`--no-orchestrator` removes that roster row.

Before the first question, ae tells you what happens to an existing config. It explains each
role before asking about it. After writing the config, ae lists your choices. A first launch continues
with the session you requested. Standalone `ae init` shows how to start a session in your project folder.

An absent config is created exclusively. When a regular config already exists, init leaves it
byte-identical, creates `<config>.proposed` exclusively, and prints a pure-Rust unified diff.
`--force` first creates `<config>.<epoch>.bak` exclusively, then atomically replaces the config;
a backup or staging failure leaves the active config untouched. Symlinks and non-regular config
paths are refused. Checkout builds honor `CONFIG_FILE`; installed builds use `~/.ae/config`.

## Modes

ae creates sessions in one of three working-directory modes. Pick one with a flag at start time.

```bash
ae --local my-feature       # default — agents work in the current dir
ae --copy my-feature        # full cp -a; isolated copy
ae --worktree my-feature    # git worktree; lightweight branch isolation
```

Use `--dir <path>` when the origin is not the shell's current directory. ae requires the path to
exist, canonicalises it, reads its `.ae/config`, and uses it as the local/copy/worktree source:

```bash
ae my-feature --worktree --dir /path/to/project --no-attach
# Session 'my-feature' started. Attach with: tmux -L ae attach -t "=my-feature"
```

Outside tmux, a named launch with non-terminal stdin implies `--no-attach`, even with `--tmux`.
Redirecting stdout alone still attaches.

`--no-attach` works for new and running sessions. It leaves the session running, prints the exact
server-aware attach command, and exits successfully. When `--dir` names an existing session, its
canonical directory must match the recorded origin; ae refuses rather than attaching to a session
owned by another directory. Without `--dir`, named-session reattach behavior stays unchanged.
A launch always needs an explicit name; `ae --dir <path>` without one is a usage error.

Use the stored spelling. If `PARK` resolves to `park` on this volume, ae refuses the launch
and shows `park`. On a case-sensitive volume the two names can coexist.

To reuse the old name after a rename, omit `--setup`. Give `--local`, `--copy`, `--worktree` or `--dir <path>`
without `--resume`. By itself, `--from <archive-uuid>` still triggers the old-name check.
For example, use `ae old --local --from <archive-uuid>` to request a new session.
[Reserved words](#retired-words) and the [archive rules](#ae-new-name---from-archive-uuid) still apply.

For a [setup launch](#start-with-a-setup), the recipe defines which seats you can select.
For an ordinary launch, repeat `--seat <agent>=<profile>` to select profiles. The agent
must be one of its configured main/workers and the profile must exist under `[profiles]`.
`--lead <profile>` and `--colead <profile>` are shortcuts for those two agent names. ae records
the choices in session metadata, so a later stop/resume keeps them. A stopped seat can be
re-paired to another profile of the same tool kind while keeping its conversation; changing tool
kind is refused. A running session must be stopped before any seat profile changes.

Suffix a selection with `@<client>` to run that profile on another account of the SAME harness:
`ae myproject --lead opus56x@cc-work`. Both clients must resolve to the same known tool — an
unrecognized binary on either side refuses, and crossing harnesses needs a duplicate profile.
A [setup launch](#start-with-a-setup) requires approval for that pair, as does
`spawn --using profile@client`
(see [Spawn on another account](helpers.md#spawn-on-another-account)). ae records
the bare profile in `profile.<slot>` and the label in a new `client.<slot>` row; a launch
without an override leaves that row absent. A recorded client is write-once, and the two
resume shapes treat it differently. A flagless resume is "resume as recorded": it honors the
recorded label by itself — no `@` needed — and re-takes the store check, so a label whose
definition moved refuses exactly as if it had been spelled. An EXPLICIT bare profile on a
recorded seat refuses instead: it cannot say whether the label stays or goes, so re-pairing
means `<new-profile>@<same-label>`. Any different label refuses whatever its facts. A first
start whose override resolves to a store ae cannot verify refuses instead of launching blind;
a resume under the same blindness proceeds on its retained store and records nothing new.
Removing
the recorded label from `[clients]` strands the session until the label is restored — that
restore, or `ae end <name> --keep-history`, is the recovery. A store selected through an exported account variable
the launcher cannot see refuses the same way; pin it in the `[clients]` row as
`config_home=<path>` instead.

**Choose one Claude account.** A client without `config_home` requests the default. ae refuses
a fresh `profile@client` with such a client if the profile proves an absolute `CLAUDE_CONFIG_DIR`.
ae checks launch flags (`--lead`, `--colead`, `--seat`) before it starts the orchestrator.
It checks spawn before seat creation and direct `ae reseat --using` before stopping the tool.
Peer and dispatched moves count. Earlier permission and named conversation checks still apply.

Assume Claude is on `PATH`, `HOME` is absolute and both logins work. In the global file:

```toml
[clients]
plain = claude
[profiles]
pinned = "CLAUDE_CONFIG_DIR=$HOME/blue plain"
clean = plain
[client_pairs]
pinned = plain
clean = plain
```

ae refuses `ae demo --lead pinned@plain`. Pick one alternative per operation. Spawn needs
a fresh name. Reseat needs an existing worker on another account and the usual permissions.

| Account | Start | Spawn in demo | Move helper in demo |
|---|---|---|---|
| Profile | `ae demo --lead pinned` | `ae @demo spawn helper --using pinned` | `ae reseat demo helper --using pinned` |
| Default | `ae demo --lead clean@plain` | `ae @demo spawn helper --using clean@plain` | `ae reseat demo helper --using clean@plain` |

Check project overrides. Use a bare name only where allowed with the same executable,
options and account. Define an equivalent approved profile if needed. Keep `@plain` on a clean
profile for the default. Approve pairs globally in one `[client_pairs]` row per profile.

ae uses the last surviving assignment. With absolute `HOME`, even `$HOME/.claude` conflicts.
A fixed prefix like `/alt/$WORK` proves only an absolute path. ae hides uncertain or redacted
paths and escapes paths it shows. A dynamic unset can break proof until another assignment. Other
expansions can escape detection. Changing `HOME` alone falls outside this check.

Use `ae demo --resume` for a stopped session. A start cannot switch a retained store or
erase a client label. Repeating the conflict on start or reseat needs the same locked seat,
profile, client and proven explicit store. Missing rows or default-derived paths cannot prove it.
To keep the conversation, switch Claude accounts with `ae reseat` on the running seat.
Automatic moves, queues and recovery keep their checks.
A reseat can still refuse a move to the profile already running.

On a seat's first start, ae records the canonical config home and whether the tool-specific
variable selected it explicitly or remained unset for the default, before the tool execs. A
default-derived store also records the canonical effective `HOME`, because a symlinked default
store does not reveal which home owns the tool's login and state files. A
retained session keeps that home and mode even if its client later changes or disappears; the
resume prints a `config now points ... retained conversation lives in ...` notice when the path
moves, and the recorded identity wins. This keeps the resume probe, Codex id capture, and execution
on one account without changing Claude's default state-file lookup.

If a seat starts a fresh conversation on resume, ae names the seat and gives the reason
when it can verify the decision for this start. A seat that receives start instructions
on resume or relaunch also sees up to five open requests, oldest first, and a count of the
rest. Each entry names the request id and sender. The instructions tell the seat how to
check its inbox and reply. A Codex or Claude seat that resumes its recorded conversation gets a
turn only for what it owes: an open request, or, for Codex, changed session instructions. That turn
also names a turn that a stop cut. A reseat has its own handover. If a seat with no earlier use on record
has no conversation to resume, ae tells you that and reports no loss. A turn typed only in its
pane is not recorded, so the seat still gets the text for a lost conversation.

`ae stop` and `ae end` name each seat whose turn they cut. After a stop, the next starts,
`ae next`, `ae brief` and `ae list` repeat it until the seat declares a state or its transcript
shows a newer turn, and a busy pane hides it. For a tool without a readable transcript only a
declaration ends it, so it can return after a busy turn.

When ae resumes an existing Claude Code conversation, it sets
`CLAUDE_CODE_RESUME_THRESHOLD_MINUTES=99999999` unless the client already
receives a value or the profile explicitly removes the variable. This skips
the summary question and keeps the full conversation. The first turn sends
the whole old context, which can use more of your plan. To restore Claude
Code's usual question, start the profile command with
`env -u CLAUDE_CODE_RESUME_THRESHOLD_MINUTES`. If the question appears,
Esc keeps the full conversation. ae sends no key.

For an ordinary launch, a fresh config starts a lead alone. A roster can include workers. Use
`--solo` on a first launch to start only the configured main seat, even when `[workspace] workers`
names standing workers. The main-only roster is recorded, so later resumes stay solo without
repeating the flag. `--lead <profile>` may select that lead's profile. A solo launch refuses
`--colead` or `--seat <worker>` with exit 2.

Use `--colead <profile[@client]>` on a first launch of a session whose config plans no worker to
seat a colead in `worker.0` with `layout = lead-pair`. ae records the pair, so a later resume
restores it even when the config now says solo. A recorded solo session refuses `--colead`
(`recorded solo`); a config that already names its colead keeps today's behavior, where `--colead`
overrides that colead's profile.

`ae <name> --solo` on a recorded lead pair drops the colead: it kills the colead pane, removes its
`worker.0` seat rows, closes what it owed as retired and leaves the lead and every spawned seat
running. The record keeps `layout = lead-pair`, and the lead's instructions are re-rendered as a solo
card at the next owed refresh. The plain form is the owner's own action. A drop works only on a
`lead-pair` session whose one fixed worker is `worker.0`; any other roster refuses before anything
changes.

- Outside every ae session, a colead that is positively idle (its newest declaration since its last
  reseat is `done` or `waiting-user`, its composer is empty with no prompt or running turn,
  and ae can read its pane and sees no running background work)
  drops without a question, also from a script. Otherwise a terminal asks `Continue? [y/N]`, and
  `-y` answers that question in advance. A script without a terminal and without `-y` refuses.
- Inside an ae session (a pane of tmux), the attached human is always asked through the tmux
  client, and `-y` never skips that. The command shows the prompt and exits 0; the drop runs when
  the human answers `y`. Without an attached client it refuses.
- A colead that owes tracked replies needs an interactive terminal prompt that lists each request
  id and its asker. `-y` never covers owed replies, and a script refuses with the ids.
- A caller that carries `TMUX`, `TMUX_PANE` or `AE_SESSION` without a complete readable tmux pair
  refuses. A refusal ends with `Nothing was dropped.` and leaves the record byte-identical.
- A colead replaced while the question waited is left alone. If the pane died but the row removal
  failed, the command says `Partial outcome` and tells you to run it again; a dead colead pane
  counts as idle on the rerun.
- If the colead pane is missing, both forms check the same server. A matching pane in an unstamped
  session or a session with two panes in that slot blocks the drop. ae names that session.
  A linked view of the same pane counts once. Otherwise ae removes the seat and reports that
  it closed nothing.
- `-y` belongs to `--solo` and is refused anywhere else.

Only the proved orchestrator seat can run `ae <name> --solo --expect-uuid <uuid> --owner-input <ask-id>`.
This form drops the colead of another running pair without asking, attaching or moving a client.
A typed ask must name the exact session and say `solo`, or say `colead`, `co-lead`, `coleads` or
`co-leads` with `end`, `drop`, `remove`, `retire`, `disable`, `stop`, `close`, `beende`, `beenden`, `entferne`
or `entfernen`. The seat word also accepts a space between `co` and `lead`, a hyphen, nonbreaking
hyphen or en dash, and suffixes such as `colead-seat`. The target name itself counts only as a name
for this check. Actions ignore ASCII case. A final period follows the bound stop rule.
The owner can also tap an option on the orchestrator's decision board. Cite the stored ask
`D<n> <k>` before the next board change. The board must predate the tap by at least one clock
second. If they share a second or the board changed, ask again. The chosen option alone must say
`end the colead of website` or `end the coleads of website and backend` with the exact
session names. For three or more, write `end the coleads of A, B and C`. The verb can also be
`drop`, `stop`, `close` or `disable`. Fixed words ignore ASCII case. Only a final period or
`(recommended)` may follow.

Try every named session before editing the board. Once ae records approval, you can retry
a busy session after an edit with the same ask id, name and session UUID. A newer tap on that
decision supersedes the earlier one for every session. Each retry checks the running session
and the colead again.

A colead word bars owner approval for stop, end and rename. The approval covers an unreadable
screen or a draft. A running turn, background work or an owed reply still refuses. One ask can
authorize one drop in each named session.

See [Configuration → copy modes](../getting-started/config.md#copy-modes) for the trade-offs.

## `ae login-start`

On macOS, `ae login-start on` enables one detached start at each graphical login.
It starts at your next login. After a restart with FileVault on, somebody must unlock the disk first.

ae first runs the same recovery pass as bare `ae`. It then starts the configured orchestrator.
The global `restore` and `orchestrator_autostart` settings control these steps independently.
An orchestrator you stopped stays stopped at login. Run `ae orchestrator` to start it yourself.
The login pass never attaches or retries. If the pass starts sessions, ae waits three seconds
and checks their agents.
If any start is uncertain, ae checks again for up to ten seconds in total.
Each failed session or missing agent adds a reason and a recovery command to the private
report. If a running session needs you to answer a prompt, ae names the session and gives the
attach command. The pass exits with status 1 if it reports any problem.
ae sends one chat notice with up to five names and commands to the running orchestrator
or the first affected session that runs. If neither runs, only the private report holds the details.
Use `ae login-start status` for the full report.

- `on` requires the installed ae and its default state root. It saves the command link,
  your home directory and a literal `PATH`. That path contains the directories of tmux, git
  and the tools in your global profiles, followed by `/usr/bin:/bin:/usr/sbin:/sbin`.
  Run `on` again when a tool moves. The job starts without a shell.
- The `login-start` row of `ae doctor` covers only the default state root, `~/.ae`. For another
  state root it says so and promises no restart.
- `status` reports `on`, `off`, `foreign file` or `broken link`. When available,
  `~/.ae/login-start.last` gives the last run's UTC time and its counts of starts and failures.
  The counts include the orchestrator and exclude sessions already running or deliberately stopped.
  After the counts, the file names each failed session, missing agent and session that needs a person.
  If ae cannot prove the server is gone or read the stop record, it leaves the session down
  and counts a failure.
  The file shows one run only. `ae doctor` reports `on`, `off` or `refused`.
- `off` removes only `~/Library/LaunchAgents/io.ae.login-start.plist`. It leaves running sessions alone.

ae treats a regular file owned by the user with `<!-- Managed by ae login-start -->` on line two
as its own, even after other edits. Both `on` and `off` refuse foreign files, symbolic links
and directories that other users can write.

## tmux server

With no checkout override, every new session starts on ae's isolated named server:

```bash
tmux -L ae attach -t "=my-feature"
```

ae starts a new or resumed session at 200 columns by 50 rows. Attach to use your terminal size.
If Codex wraps the folder path, widen the pane and check the path before you answer.
A line break can hide a space, so ae leaves that question to you.

Outside tmux, bare `ae` first resumes the sessions a crashed server held (`restore` in the config
guide); the orchestrator seat is not among them and comes back only through the orchestrator
autostart (see Autostart under `ae orchestrator`). Then, with a terminal on both stdin and stdout and at least one recorded session, running
or stopped, it opens [the app](../app.md) on the fleet; apart from that autostart, it creates and
resumes nothing itself.
The app repeats the `ae: skipped …` and `… has open requests: …` lines of that restore as ae's
own lines in the lane it opens on. An app that already runs is only focused, and then these lines
stay on the terminal.

After each successful crash restore, ae names workers it held back for a missing or unusable
folder or for missing authority to run a composed profile. It reports any start text that
ae could not deliver or confirm, with the path if it saved the text. Then it names seats
that need a human and workers whose tools ended at startup. An ended worker gets only
the relaunch message. If a conversation started fresh, ae says why. Finally, ae lists
each seat that owes replies, even if its tool ended or its folder is missing. For example,
`ae: toy has open requests: lead 2, bob 1`.

If a restore stops at an account question, ae prints the workers it held back, delivery
warnings and ended workers on stderr before the question.

With no recorded session it is a first use: it creates a session named after the current
directory (characters outside `A-Za-z0-9_-` become `-`; a word `ae` answers itself takes
`-1`), records that directory as its origin, prints `first use: created session <name> in
<dir>; old view: ae <name> --tmux` on stderr and opens the app on it. A live tmux session of
that name is the launch's own refusal.
Inside the same server it opens the app in the current pane, unless that pane is a seat's
(`@ae_agent`, which keeps `ae list`; a chat pane is no seat) or tmux cannot describe it or its
session is not one ae records, which also keep `ae list`.

Otherwise — no terminal, `--no-attach` or `ae --tmux` — bare `ae` attaches
to this server without a session target, so tmux chooses its most recently used session; inside
the same server it behaves as `ae list`; `--no-attach` prints the attach command instead, and
`--tmux --no-attach` is a usage error (exit 2). With nothing to attach to it prints
`ae: no running ae session. Start one with: ae <name>` and exits 1. From another tmux server it
prints this line; a declared socket uses the corresponding `tmux -S <path> attach` form:

```text
ae: the ae fleet is on another tmux server. Attach with: tmux -L ae attach
```

The exact `=name` target prevents tmux from falling through to prefix or pattern matching. Every
launch records its typed server pair in session metadata. A cold server is recorded as `name=ae`;
once running, tmux's absolute socket answer is recorded instead. Both spellings address the
same server, and `ae list` de-duplicates them only after proving that equality from the servers'
own socket answers. The server reads your normal `~/.tmux.conf`; ae supplies no private `-f`
configuration.

A resume first checks the recorded server. A running session stays there and keeps its pair.
A session proved absent there is rebuilt on the current launch destination, and the new pair is
published only after the replacement panes exist; a failed build leaves the old pair intact.
Metadata from before server pairs existed is checked on tmux's historical `default` server and
backfilled only when the session's ownership marker, state root, and recorded main pane all prove
it is this ae session. An unreachable server or an unowned namesake is refused rather than guessed.

`ae <name>` on a terminal — stdin and stdout both, no `--no-attach` or `--tmux`, and either
outside tmux or on a pane of the same server that is no seat's — starts, resumes or leaves running
the session exactly as the tmux view would, without attaching, then opens [the app](../app.md) with
that session as its home. A stopped session resumes in its stored working copy; your current
directory never moves it. An explicit `--dir` that names another directory than an existing
session's recorded origin is refused there as a usage error (exit 2) naming the recorded one; on
every other path the same `--dir` keeps the launch's own refusal (exit 1). `ae orchestrator` never
opens the app. `ae <name> --tmux` is the tmux view below, and `--tmux --no-attach` is a usage error
(exit 2).

During start, resume, spawn or relaunch, a wait of three seconds for one
seat makes ae name the seat, its slot and what it needs. Each seat gets one
line per command, even when ae waits for both the tool and its input box.
The line appears only when stderr goes to a terminal.

If a tool exits during startup, ae names the seat, shows the error and gives
the relaunch command. If the main seat exits, ae returns 1 and leaves the session
running without opening the app. A worker can fail while the session starts normally.

With the watchdog enabled, `ae list` shows the startup error beside the dead seat.
If `ae next` selects that seat, it prints the error after the seat name.

If a stopped local session has no recorded folder or its folder is unavailable, ae refuses to resume
and keeps the session for retry. Restore the folder at its recorded path or restore the missing
record from backup, then retry. To continue elsewhere, archive the session with `ae end <name> --keep-history`,
then run [`ae <new-name> --from <archive-uuid>`](#ae-new-name---from-archive-uuid) in the new folder.

When a stopped session resumes, a spawned agent with its own folder (`spawn --dir` or
`--worktree`) starts in that folder. If ae cannot accept the folder, for example because it is gone, is a
file or now leads elsewhere, a manual resume names the agent, cause and path on stderr.
With the watchdog enabled, ae marks that seat at once with the reason and the path.
That pane stays at a shell in the session's folder, no tool starts there and the other agents resume. Restore
the folder, then run `ae @<session> relaunch <agent>`, or retire the agent. The agent keeps its
conversation id and recorded profile, even if a successor is configured. To continue that
conversation, the tool must still have its transcript.

A folder can pass that check and `cd` can still fail later, for example without search permission.
The shell's error then shows in the agent's pane, ae gives no folder warning and no tool starts.
Fix the folder, then run the same `relaunch` command. A composed worker that ae holds for
authority is a different case and gets no pane.

If a resume refuses with `cannot resume: agent '<name>' already has a recorded seat`, edit
`[workspace] workers`: list every recorded standing worker first in the original order, then append
only `[roster]` names that no recorded seat holds.

Attaching follows the servers, not just the session name. Outside tmux, ae attaches on the recorded
destination. From a client on that same proven server it switches clients. From another tmux server
it prints the exact `tmux … attach -t "=name"` command and exits successfully without nesting or
trying a cross-server `switch-client`.

Checkout runs may override the destination with the typed `AE_TMUX_SERVER_KIND` /
`AE_TMUX_SERVER` pair used by `ae-dev` and the test rigs. Installed ae ignores that override.

## `ae list`

Tabular view of ae sessions with per-agent health, declared state, current
`observed:<busy|busy (codex service wait)|input ready|unknown>` harness frame, and a session-level
`attn:<reason>` marker when a session needs attention. `observed` is distinct
from the agent's own declaration: it reports only what the watchdog positively
recognized in the current terminal frame.
The state cell speaks in task words: `working`, `finished` (declared done, with its
`(unconfirmed c/r)` proof while one runs), `waiting on an agent`, `needs you (waiting
on you)`, `needs you (blocked)`, `needs you (usage limit)`, `needs you (login expired?)` for a seat with a suspected login expiry, `unreachable (no delivery)` when the watchdog's
challenges stopped landing, `no current status` for a
seat with no current declaration and `unknown` when the source cannot be trusted. Each
seat then reads its newest declaration's own reason and age (`· review complete ·
12m`), `no reason given` when it left none and `reason unavailable` when the journal
could not be read. A seat on its usage limit keeps `needs you (usage limit)` and
labels the declaration `declared:` so the words never read as the limit's. Where the watchdog
recorded when the limit lifts, the words are `needs you (usage limit, resets 16:45)`, with the
day for another one (`resets Jan 7 16:45`), in the clock of the session's tmux server. `observed:input ready` is an empty input box and says nothing about
the task, so `finished · observed:input ready` is normal. `ae list --json` keeps the
protocol words (`done`, `idle`, `waiting-agent`, ...) unchanged.
While the watchdog publishes a fresh roster, a seat with no current `done`, waiting or
blocked declaration and no live time bound on `working` reads the watchdog's word for its
screen, as `ae app` does: `no current status` for an empty input box, `working` for a
running turn. Where that word is not the declared one, the words follow as
`said <state>:` (`no current status · said working: review · 12m`).

If `ae list --needs-attn` finds no confirmed requests, it counts the seats marked `observed:unknown` in plain `ae list`.
When that count is positive, ae tells you how many seats it could not check.

For each damaged `meta` or `events.jsonl`, ae prints one warning on stderr.
ae checks every session in the selected group, even when a filter such as `--needs-attn`
hides a session. If the warning says that states are unknown, ae cannot show the seat states
until you correct the damage. With `--json`, stdout stays one JSON document.
Run [`ae doctor`](#ae-doctor) to see the first damaged line and its cause.

With the watchdog enabled, ae records the questions it reports at launch or resume.
You can see the seat at once in `ae list --needs-attn` and `ae brief`.
The seat line shows the question after the seat's own reason or in place of `no reason given`.
The watchdog clears the mark when the question disappears.
If ae cannot read the screen, check the pane that ae names.

A running seat's `conv:` cell says what its current tool start did with its
conversation: `new`, `unproven`, `lost(<cause>)`, `unrecorded` (no record of this
start) or `unknown`; no cell is a proven current resume. The id column reads `pending`
until the id is captured; JSON adds a `conversation` object and keeps `session_id` `-`.
A running seat whose pane runs other known harnesses than its records name reads
`harness:<runs> (records <tool>)` — the `seat-identity` disagreement `ae doctor` reports, from
the listing's one process read; a diagnosis only, no record is rewritten. A pane ae cannot read
whole, an ambiguous one, a shell and a seat that records no tool read nothing. JSON is unchanged.
A seat whose last start measured its harness (`[workspace] version_probe = on`) adds
`version:<bin> <release> (measured <release>)`, for example `version:claude 2.1.330 (measured 2.1.330)`:
the release `<bin> --version` printed at that start beside the newest release the captured fixtures
prove for that tool, or `(measured: none)` where there is none. A start that could not measure says
why instead, `version:codex-work unknown (unclassified) (measured: none)`. No row, no cell; `ae doctor`
warns in the `seat-version` row when a harness is newer than the measured release.
It compares the numeric parts from left to right, treats missing parts as zero and ignores
suffixes. The warning leaves the exit code unchanged. A damaged row appears under `seat-records`.
A seat that records a service tier adds ` · fast` or ` · standard` after its effort, ` · fast
(inactive: <tool>)` when its client has no tier switch, and ` · tier:damaged` for a row its next
start refuses. JSON adds `"tier"` (`fast`, `standard` or `damaged`) as the last member of that
agent, and only when the row exists. The `ae app` sidebar adds the same word after a seat's effort:
`fast`, `standard`, `fast inactive` or `tier:damaged`.
A slim seat adds ` · slim` or ` · slim bare`. Each selected server and skill adds ` +NAME`, servers first. A damaged row shows ` · slim:damaged`.
Each session's indented detail line ends with three lifecycle ages:
`created` is the first launch, `started` is the latest launch or resume, and
`active` is the newest ae event. Legacy sessions derive creation from the
main-seat start marker and latest start from their per-seat launch times; a
missing clock renders as `-`. Stopped sessions keep the first two clocks.

The marker is a derived rollup — the single most-actionable reason across the
session's agents, by severity:

| Reason | Meaning |
|--------|---------|
| `attn:dead` | an agent's pane vanished (or the watchdog flagged it missing); clears when the process returns |
| `attn:stale` | the watchdog gave up nudging an idle agent (max nudges) |
| `attn:waiting-user` | an agent declared it's waiting on you |
| `attn:blocked` | an agent declared it's blocked on an external dep |
| `attn:limit` | an agent's tool draws its own usage-limit notice (rank 3, exactly `blocked`'s); outranks a declaration it came after; clears when the notice leaves a live pane's bottom rows |
| `attn:throttled` | an agent's tool draws its own transient rate-limit or overload error row |

(`dead`/`stale`/`throttled`/`limit` reuse the watchdog's own alert events;
`waiting-user`/`blocked` are self-declared and require a reason. A `waiting-user`
reason is a self-contained 2–5 sentence decision in 80–600 characters after trimming:
each option gets one numbered clause (`1. … | 2. …`), the recommendation names its option number and gives its reason, several open decisions are numbered too, and the text points
to any long form in `.local/<file>` or a memo topic. Never use pointers such as “see
pane” or “as discussed.” A spawned (`spawned.<n>`) seat cannot declare `waiting-user`
— it exits 2, because the seat's spawner owns the human question: the seat declares
`waiting-agent` and the spawner escalates. `waiting-agent` declares a wait on ANOTHER ae agent: it is quiet
(no marker) while fresh and ESCALATES to exactly `blocked` (attention marker, and
nudging too only when the idle-nudge cadence is enabled) once it is older than
`idle_nudge_secs * OWN_WORK_AGE_CAP` nudge periods — the same multiplier as the
own-work deferral, except that at `idle_nudge_secs = 0` the deferral is vacuous
while the attention ceiling scales from the documented default 300 s (a base of 1200 s),
because zero keeps the marker and only suppresses the nudge. While the `--on` target is a
live seat of this session whose newest relevant event is its current `working` declaration,
that ceiling triples, capped at 7200 awake seconds but never shortened. Its reason names the
agent and what you need from them. `blocked` keeps a concrete EXTERNAL blocker only — a dependency, a service, a human
decision elsewhere, a broken host — and names what blocks, who or what unblocks it, what
you tried, and a long-form path.)

Every reason but `stale` NEEDS YOU: those sessions wear `⚠` (or `✖` for `dead`), count in
`--needs-attn` and `ae next`, and fill `ae brief`'s `needs you:`. `stale` keeps its `attn:` token
and the quiet `◌` mark. If a lead, colead or orchestrator cannot receive a message,
`ae brief` and the overview ask you to check that seat. A newer question or usage limit
takes priority until it clears. A worker's seat alert after three refusals still asks you
in the brief and overview, but only a lead, colead or orchestrator gets a phone notice.

The watchdog sends one notice to the live orchestrator's chat when it can verify the role.
Otherwise, the notice appears in the source session's chat. An earlier notice about the
same unsent text covers a later delivery failure. Check the pane and send or clear the text.

If the last message reached the pane and ae could not confirm
submission, the owner gets one notice even when the box is empty.
Check the pane before you send the message again.

Request debt is NOT a reason at all: an
`ask`/`review` its target has neither answered nor [`accept`ed](helpers.md) within the fixed
1800 seconds (30 minutes) is counted as `unanswered:<n>` after the `attn:` token, never marks
the session and never makes it need you. The count is omitted when the journal could not be read
whole, because an unreadable ledger is not an exact zero.

A seat on its usage limit whose auto reseat episode has an attempt open reads
`limit · auto-reseat in flight` on its agent line; a terminal outcome — or none —
reads plain `limit`. A headroom move is no limit and adds nothing to the line.

The human table and `ae brief` judge the instructions of every running seat and mark each seat
whose instructions ae cannot show to be current. A Claude Code or Codex start writes the proof
file `policy.<slot>`: the SHA-256 of the context it handed a fresh conversation, bound to the
session, the seat, the tool and its store, the launch, the process and the conversation. The
hashed render holds no core version, no version directory and no clock. A fresh conversation proves its instructions.
A normal resume carries the original proof because the tool keeps the instructions it read.
A slim Codex resume keeps the original proof. A slim Claude resume replaces the prompt and records the new proof. The check compares the proof with the render the
running core would hand the seat now. One atom of the form
` · instructions <state> · <age> · recover: <way>` goes to the agent line. For `not proved`,
`ae list` shows only ` · instructions not proved`, and `ae brief` shows the whole line:

| `<state>` | Meaning |
|---|---|
| `not proved` | no fresh start of this conversation is on record, for example for each seat that runs across the upgrade to the core that added the proof |
| `stale` | the render changed since the fresh start, or an update turn put another text into the conversation |
| `spend policy changed since start, pointer not verified` | a worker reads the `Spawn instructions` section of `workspace.md` through a pointer, and that section changed since its start |
| `unknown (<reason>)` | nothing can be compared: `no launch recorded`, `process not readable`, `cannot render: <why>`, `proof file damaged`, `proof of another start`, `no context channel`, `not measured on <tool>`, `conversation id not captured yet` |

A confirmed rename notice covers the new session name. When Claude Code resumes with
`--system-prompt-snapshot off`, ae checks the prompt of that start. An earlier update turn
with different text still counts in both cases.

`<age>` is `for <age>` since the watchdog first saw the seat in any of these states
(`policy_due.<slot>`, see [Instructions update](#instructions-update)), `age not recorded yet`
before its next cycle, or `age unknown (no watchdog)` for a session without one. When the watchdog
sent the current render as a turn, `update sent, not proved adopted` follows: a turn that landed
does not prove that the seat follows it, so the mark stays. `ae brief` also names each current worker that
was handed only the pointer: `spend policy by pointer, not verified: <agent>`.

`<way>` for a `stale` or `not proved` Claude Code or Codex seat usually names
[`ae refresh <session> <agent>`](#ae-refresh-session-agent---expect-uuid-uuid).
If ae sees a draft, check it and clear the input box before the refresh.
While the seat waits at a question, ae says `recover: answer the question in its pane first`.
If a worker still awaits its conversation id, `ae list` and `ae brief` say
`wait for its first turn, or answer a question in its pane`.
This includes a new Codex worker that has yet to report its id.

For other seats, ae checks these records before it recommends a refresh.

1. If ae lacks a usable conversation id or the start marker is gone, ae names the reason
   to start fresh. If the seat's own folder is gone or leads elsewhere, ae names the
   folder to restore. After the repair, ae checks the remaining records.
2. If the records lack a config home, ae gives the stop and resume advice below.
3. If the Claude Code transcript is missing, end the tool in its pane.
   Run `ae @<session> relaunch <agent>` to start a fresh conversation.
   If a move requires an exact resume, ae explains why it cannot resume and omits the command.

A failed read leaves the refresh command in view. The command can still refuse, for
example if it cannot read the store, cannot find the Codex rollout, finds another
holder of the id, or sees a busy pane or a changed profile.

A successful refresh
or a fresh conversation removes the mark. The mark also goes when its reason goes: the changed
text is changed back before the conversation saw another one, or ae refuses the update turn before
the paste. A seat that `ae refresh` cannot take (a seat of a named
instance, a session or agent name outside the grammar, a proof that names too many texts) and an
`unknown` seat get `a fresh conversation; or <command>, then /compact (ae cannot confirm it)`. Of these
two, only the fresh conversation removes the mark. A seat on a tool whose resume ae has not measured gets
`<command> (effect not measured)`, and a tool without a context channel gets no way at all.

The orchestrator's own seat is judged by the fingerprint `instructions.<slot>` that each start and
each landed update turn records for the launch. `<V>` is the running core's version:

- ` · instructions stale since ae <V> · recover: <command>`: the fingerprint differs, or the
  launch-bound charter is older than the one the current prompt teaches. While an update turn to
  its launch is unconfirmed (`instructions_pending.<slot>`), a seat whose launch holds a
  fingerprint reads stale even when the fingerprint matches; a seat whose launch holds none reads
  unverified. Either lasts until a later update turn lands or the seat starts again.
- ` · instructions unverified (no launch fingerprint for ae <V>) · recover: <command>`: the
  running launch recorded no fingerprint, for example a seat started by an older core.
- ` · instructions unverified: <reason> · fix that first, then: <command>`: the current
  render cannot be produced, for the same reason a start of the seat refuses.

`<command>` depends on how the seat's tool takes its context and on the session's name:

- A tool that takes the context again on a resume gets `ae stop <session>; ae <session> --resume`.
  The proved orchestrator session under its canonical name `orchestrator` gets
  `ae stop orchestrator; ae orchestrator` instead. A renamed orchestrator session keeps the
  ordinary form, because its resume adopts the saved seat overlay.
- A tool whose exact resume hands no context needs a fresh conversation. A spawned seat gets a
  line that names a reseat to another profile, or a retire and respawn, which loses its
  conversation. Another seat in the default root gets
  `ae reboot <session> · fresh conversations for every seat of the session` only when the
  session is not the orchestrator session, the reboot's own checks pass, and its `[workspace]`
  roster starts the same agent in the same slot again. A session whose config sets
  `purge_agent_history` gets `ae reboot --keep-history <session>` in that line. Every other seat
  gets the reseat line.
- A session in a named instance with a resuming tool gets a line that names that instance's own
  `ae` command, because the `ae` on the path starts the default root.
- A session whose name no command can take gets `rename the session first (no ae command can name
  it)`: a name that is an ae command, `all`, a name outside the session-name grammar (a start
  refuses it even quoted), and `orchestrator` for a session that is not the proved orchestrator.

The check only reads: it never restarts a pane and never types into one. `ae list --json`
carries no such atom. Without a restart, the watchdog can hand a lead or orchestrator seat the
current text in one update turn (see [Instructions update](#instructions-update)). When that turn
lands, the mark of the orchestrator seat goes away and the mark of a lead seat stays.

By default, `ae list` and `ae ls` hide stopped sessions. If ae cannot prove whether
a session is running, it shows `unknown`.

| Flag | Shows |
|------|-------|
| *(none)* / `--running` | running sessions, then unknown ones |
| `--all` | running sessions, then unknown ones, then stopped ones |
| `--stopped` | stopped sessions only |
| `--needs-attn` | running or unknown sessions with an `attn:` reason other than `stale`; aliases: `--needs-me`, `--needs`, `--attn` |
| `--active` | running or unknown sessions with an ae event in the last 300 seconds (5 minutes); alias: `--busy` |
| `--json` | machine-readable digest (honours the filters above) |

After the last session stops, use `ae list --stopped`. If the selection includes a stopped
session, ae prints `ae <name> resumes it.` once, indented after the table and any relay line.
An empty selection keeps its usual message. `--json` uses `"status": "stopped"` for stopped
rows and `"sessions": []` for an empty selection. Only the human table gets the hint.

`ae list --ended` reads the archive separately: UUID, name, archived-at, reason and
source work directory, newest first. Reboot archives are marked `reboot`; older
archives without those facts show `unknown`. An archived incarnation still
registered as a session is hidden; reusing its name with a new UUID does not hide
the old archive. An unreadable or ambiguous registration refuses the entire index.
Claimed archives and links are skipped; invalid trees are named on stderr.
`--ended` cannot combine with live filters or `--json`. These rows are never
start/stop targets; continuing an archive still requires explicit `--from`.

New archives carry an inert 0600 `harness.tsv`, separate from resume metadata.
It records roster slots only (orphan harness-id rows without a seat are omitted),
preserving profile, binary, account-home states and current/prior tool-tagged UUIDs.
`--from` never opens this record. A damaged id is reported instead of guessed;
records exceeding the bounded reader (1 MiB or 1024 slots) are archived whole,
with a note that client-record purge cannot read them. Foreign-tool prior stores
are unproved; agy currently resolves its store from HOME at purge time.

`AE_LIST_ACTIVE_SECS` and `AE_ATTN_REQUEST_SECS` are not honoured: the core owns
`list` with fixed 300-second activity and 1800-second unanswered defaults. Restoring
operator overrides is a recorded follow-up.

For a live dashboard, wrap it with `watch`:

```bash
watch -n 10 'ae list'            # live view of running sessions
watch -n 10 'ae list --needs-attn' # only what needs your attention
```

### `--json` digest

`ae list --json` emits a single JSON object — Rust-core output for a monitoring
script or agent; no `jq` is required to produce it. The filters
(`--running`/`--all`/`--stopped`/`--needs-attn`) decide which sessions appear.

```json
{
  "schema_version": 2,
  "generated_at": "2026-05-29T14:00:00Z",
  "sessions": [
    {
      "name": "my-feature", "status": "running",
      "uuid": "5b1c7a0e-2d4f-4c3a-9e8b-1f6d0a3b7c92",
      "mode": "local", "origin": "/…", "work_dir": "/…",
      "goal": "ship the login flow", "goal_set_epoch": 1779990000,
      "branch": "feature/login", "last_active_epoch": 1780000000,
      "needs_attention": true, "attention": "blocked", "attention_rank": 3,
      "agents": [
        {"ref": "claude:lead", "alias": "claude", "name": "lead",
         "slot": "main", "pane": "%3", "session_id": "e795c9e9", "alive": true, "observed": "idle", "state": "blocked",
         "reason": "blocked", "client": "unknown", "account": null,
         "runtime": {"model": "unknown", "effort": "unknown"},
         "conversation": null, "task": "waiting on the design call",
         "background_task": false}
      ],
      "coverage": {"joined_live_seats": 0, "live_seats": 1, "unknown_seats": 0}
    }
  ]
}
```

Each agent has a `slot` from the roster and a `pane` with its tmux pane ID.
If ae cannot identify a unique pane for that slot, `pane` is `null`.

`uuid` is the session's own identity: the one canonical `session_id` in its meta,
lower-case, on every row, running or stopped. It is the string `unknown` when the meta is
unreadable or names none, a malformed one or two. It is never `null` or absent, so a reader can
tell an unreadable identity from a producer that predates the member. It is not an agent's
`session_id`, which is the seat's harness conversation id, shortened. `attention` is the
session's single most-actionable reason (see the reason
table above); each agent's `reason` is its own contribution. `task` is
the words of the agent's newest `state` declaration, whole and cleaned like the table's
cell (control characters out, multibyte text intact, no clip and no age): the agent's
current task as it declared it, whatever the state. It is `null` when the journal was
read and holds none (no declaration, or a blank reason) and absent, like `state`, when
the journal could not be read. It never replaces `reason`. `observed` is
always `busy`, `idle`, or `unknown`; unsupported, incomplete, modal, and
ambiguous frames are `unknown`. `goal_set_epoch`
is when the goal was last set (age it for staleness); `branch` is the
session's live git branch (from the watchdog's status segment, with a git
fallback) — together with `name`, `origin` and `mode` they give a consumer
(e.g. the orchestrator) the session's context without any manual bookkeeping.
`schema_version` lets consumers gate on the digest's shape (the journal has its own,
separate number: [events.md](../internals/events.md#schema-version)). `attention_rank` is the numeric
severity (`dead` 6, `stale` 5, `waiting-user` 4, `blocked`/`limit` 3, `throttled` 2;
rank 1 is retired). `needs_attention` is true only for a reason that needs you, so a
session whose only reason is `stale` reads `false`. `unanswered`, when present, is the
session's count of asks/reviews unanswered and unaccepted past 1800 seconds; it is absent
when the journal could not be read whole. Richer per-agent timing fields are a planned
addition.

In a running session, `ae list` shows the latest counter for a live seat
(`alive: true`) after `observed`. The match below must hold on a fresh roster.

- Claude Code draws its counter at the composer. The optional JSON member
  `auto_compact` uses the same words, for example `8% until auto-compact` or
  `auto-compact next`.
- Codex 0.180.0 omits context use by default. In `tui.status_line`, put
  `context-used` or `context-remaining` after `model-with-reasoning`.
  The optional JSON number `context_used_percent` runs from 0 to 100. For example,
  `Context 13% left` gives 87. The table shows `Context N% used` from 80% onwards.

Each watchdog cycle replaces or clears the counter, even while the model stays in memory.
Both renderings omit the reading when the item disappears or the roster lacks room.
Seats marked `stale`, `unreachable` or `starting` also omit it.
ae never estimates context use or acts on the reading.

After `background_task`, a seat with a slim row adds `"slim"` (`on`, `bare` or `damaged`).
The optional `mcp` and `skill` arrays list the requested names in order. ae omits empty arrays.
A recorded `tier` follows these members.
It is `true` only when a fresh `@ae_agents` `v3` through `v5` roster
fact, under the same match rules as `client` below, says the watchdog proved a live job of
the seat's tool (a command its harness runs, for example a background tool call; Claude Code's
own file watcher is none); it is
`false` otherwise, including every v1 or v2 fact. It is the raw fact: a working seat can
carry it too. The table appends ` +task` after the verdict cell when it is `true`.

`client` and `runtime.model`/`runtime.effort` come only from a fresh watchdog
`@ae_agents` `v2` through `v5` roster fact, matched by agent name, recorded profile and a unique
slot pane. Fresh means at most two watchdog intervals old or one interval ahead
of `generated_at`. Missing, stale, failed or mismatched observations read `"unknown"`;
a degraded fact can retain its client or model while effort stays unknown.
Client labels are preserved, including legacy adapter tokens such as `cc`/`cx`;
empty or `-` labels read `"unknown"`. A literal model named `unknown` has the
same spelling as an unavailable observation. These fields never change `observed`.

`account` is either `{"tool":"claude|codex","source":"canonical source path"}`
or `null` (no proven join). It is the recorded quota identity scope: Claude's
`.claude.json` source or Codex's `sessions` directory, not a vendor login identity.
Codex also requires a recorded conversation. Other tools and incomplete recorded
identities have no proven join. The join remains available for stopped sessions.

Each session's final `coverage` member counts `joined_live_seats` (live seats with
a proven account join), `live_seats` (status running and `alive: true`), and
`unknown_seats` (`alive: null`, in neither other count). Degraded running sessions
use the same rule; roster-fact incompleteness affects runtime, not coverage.
Stopped sessions report integer counts `0/0/0`; unknown session status reports
`coverage: null`. Filters keep each selected session's own counts. Both list modes
read one roster fact per running session and reuse the fleet pane listing.

## `ae brief`

The reading half of the session's own memory. `ae list` names sessions and marks the ones
needing attention; a brief says **why**, without opening a single pane.

A brief warns once on stderr for each damaged `meta`, `memo.tsv` or `events.jsonl` in the
sessions it shows. This includes `--full` and `--seat`. Run [`ae doctor`](#ae-doctor) for the reason.

```bash
ae brief              # the session this pane is in, else the whole fleet
ae brief my-app       # one session by name, running or not
ae brief --all        # every running session, most actionable first
ae brief --all --since 4h    # ... dropping topic records older than four hours
ae brief my-app --full       # nothing clipped, plus the uuid and each waiting seat's view token
ae brief my-app --seat lead  # ONE seat's seed pack, for a successor on another tool
```

One card per session, plain text, no colour:

```text
my-app · running · attn:waiting-user · ae 2026.9.5 · created 2d ago · started 1h ago · active 14s ago · s1-brief* · ~/projects/my-app
  goal: ship S1 of #113
  needs you:
    lead          waiting-user  12m   which layout do you want
    colead        blocked       4m    gate needs a second provider
  topics:
    decision    12m   lead          gate once per merge, release after both land
    parking     2h    brief         resume here: the renderer is half written
  agents:
    lead          waiting-user  12m   "which layout do you want"
    brief         blocked       8m    "awaiting lead direction"
    colead        blocked       4m    "gate needs a second provider"
```

| Section | What it holds |
|---|---|
| header | name, liveness, the `attn:` rollup [`ae list`](#ae-list) shows, the session's ae version, its created/started/active ages, its branch (`*` when the work tree has tracked changes) and its work dir |
| `goal:` | the session's [`goal`](helpers.md), in full, or `none` |
| `needs you:` | one row per roster agent — main, colead, workers and spawned seats alike — whose attention reason needs you (`waiting-user`, `blocked` with an escalated `waiting-agent`, `limit`, `throttled`, `dead`): the agent, the reason, its age and the question on screen or the declared reason (or `no reason given`), each full reason wrapped across as many bounded lines as needed. `stale` and unanswered asks/reviews stay out; the header carries the `unanswered:<n>` count. An empty section reads `none recorded` |
| `needs the orchestrator:` | one row per agent whose current declaration is `waiting-agent --on @orchestrator`: the agent, its age and the whole question. It is left out when there is none. A fresh one is not in `needs you:`; past its `waiting-agent` ceiling the agent is there too, as `blocked` |
| `topics:` | the **latest** record per `memo` topic, newest topic first — see the topic convention below. The default card shows the newest 10. When it holds more, its last line counts the rest and names the command that shows them: `and 242 older topics: ae brief my-app --full`. With `--since` the card shows every topic of that time |
| `agents:` | one line per roster agent: its declared state, how long ago it declared, and the reason it gave. After them, one `  instructions <state>: <agent> · <age> · recover: <way>` line per running seat whose instructions [`ae list`](#ae-list) marks, then one line that names every seat marked for 30 minutes or longer: `2 seats hold instructions that are not proved current: lead, colead` |
| `reports to the orchestrator:` | the reports a seat of the lead pair sent with `send ae/orchestrator '<text>'` in the last 24 hours, newest first, at most five: per report its seat, age and id, then its whole text (at most 65536 bytes) read only from the body file its row names in the session's own `messages/`, or why it cannot be shown. `and <n> older` counts the rest of the 24 hours. It is left out when there is none, it is never a need, and the watchdog's overview never reads it |

### `--full` — nothing clipped, and the declaration view tokens

The default card clips a goal, a memo line and an agent reason to fit half a terminal. `--full`
prints the same card for a reader that is not an eye, such as the orchestrator seat, with
nothing cut:

```bash
ae brief my-app --full     # one session, running or stopped
ae brief --all --full      # every running session, most actionable first
```

- **Whole.** The goal, each topic record, each agent reason and each `needs you:` reason print
  whole, each on ONE line. Nothing is clipped, wrapped or ended with an ellipsis. Every dynamic
  string, the header included, is cleaned the way the card cleans a need: each control character
  and each run of whitespace becomes one space. Every topic prints, not only the newest 10.
- **A `uuid:` line**, second in the card: `  uuid: <session uuid>`. It is the session's own
  identity, the meta's one `session_id`, lower-case, taken from the same read of the session
  that supplied the header, the goal and the roster. It prints on every `--full` card, whether
  or not a seat is waiting. It reads `unknown` when the meta names no usable one: no
  row, a malformed row or two rows. It is not a seat's harness conversation id, which
  `ae list --json` shows shortened as `agents[].session_id`.
- **Labelled, never dropped.** A source ae cannot read says so: `topics: unreadable (<why>)` and
  `declarations: unreadable (<why>)`, where `<why>` is `a directory`, another non-regular node, or
  the operating system's own words. The two sources are judged one at a time. A source that is
  absent is a complete read of nothing, so it reads `none recorded` and `none waiting`. A
  degraded record reads `unknown`. The default card folds a directory at `memo.tsv` into an empty
  section. `--full` does not.
- **One read of the seats, joined to one session.** Every seat fact on a `--full` card (state,
  reason, age, seat need, declaration row) is the one the header and the `agents:` line were
  built from. A later change to the journal cannot lend a seat another reason or a newer state.
  ae then reads the memo and the open dialog episodes, checks journal readability and reads the
  roster slots and launch ids behind a view token. The card includes these details only while
  the meta still names the same session. On a mismatch, the memo reads
  `topics: unavailable (session record changed since it was read)` and every view reads
  `unavailable (session record changed since it was read)`.
- **A stopped session reads too.** `--full` asks tmux nothing the default card does not.
- **Read-only, and quieter than the default.** `--full` writes nothing and takes no lock of its
  own. Unlike the default `ae brief` it does not schedule the background upgrade check. The dirty
  marker (`*`) asks git `--no-optional-locks status --porcelain --untracked-files=no`, so git does
  not refresh and rewrite the work tree's index to answer it; the default card keeps the plain
  `status`, whose answer is the same.
- **`--seat` refuses it**, in either order: a seed pack is not a card.

#### `declarations:`

At the end of the card, one row per roster seat whose **latest** declaration is `waiting-user` or
`blocked`: the owner, the state and the declaration's **view token**. The state is the one the
`agents:` line shows, and the declaration is the one whose reason that line shows. A seat that
has declared anything else has no row. When the world read the event journal only in part, the
states themselves are not established, so the section says
`declarations: unavailable (the event journal was read only in part)` and names no seat.

```text
  declarations:
    lead          waiting-user  view1/5b1c7a0e-2d4f-4c3a-9e8b-1f6d0a3b7c92/main/b6c84952-bbce-43dc-b00f-3bbf392e0ad2/2026-11-19T08:55:00Z/3f9a61c07be24d18
    scribe        blocked       unavailable (no launch_id recorded for slot spawned.0)
```

The token is ONE line and one whitespace-free word, so it passes as one argument:

```text
token   = "view1" "/" session "/" slot "/" launch "/" ts "/" digest
session = the meta's session_id, a lower-case UUID
slot    = main | worker.<n> | spawned.<n>: the seat's roster slot
launch  = the slot's launch_id.<slot> row at the moment of the read, [A-Za-z0-9._-]
ts      = the declaration's second, rendered in UTC as YYYY-MM-DDTHH:MM:SSZ
digest  = the first 16 lowercase hex characters of SHA-256 over the seat's current roster
          reference (the actor name of the `agents:` line), the action word "state", the
          declared state, the reason and ts, each followed by one NUL byte
```

The token is a **display-only view**, not an authority binding:

- It changes when the seat declares a different state or reason. That is the only distinctness
  it promises. A `state` event records the actor, the state, the reason and a timestamp in
  whole seconds, and **no event id and no launch id**. Two identical declarations made in the
  same second therefore share a token.
- `launch` is the slot's launch id as the meta names it when ae reads, not the launch the
  declaration was made under. A seat that relaunched shows another `launch` for the same
  declaration.
- It proves nothing about who declared, which incarnation declared, or who may act on it.
  Anything that binds a ruling to a declaration must write its own launch-bound declaration id,
  and must refuse a view token.

A row reads `unavailable (<why>)` instead of a token when ae cannot form one: `no session_id
recorded` (the session's own read names none, a malformed one or two),
`session record changed since it was read` (the meta, read again for the slots and launch ids,
no longer names the session the card was built from),
`no roster slot recorded for <name>`,
`no launch_id recorded for slot <slot>` (the row is absent or not a plain word) or
`declaration time unreadable`. The seat is still listed, and the other seats keep theirs.

### `--seat` — the seed pack

A seat that has to continue on a different tool — its quota died, its harness fell over —
starts from zero. `--seat` prints everything ae already knows about that ONE seat, as plain
text you paste into whatever tool picks it up. It **writes nothing**, sends nothing and
touches no tmux, and it works on a stopped session as well as a running one.

```bash
ae brief my-app --seat lead > /tmp/seed.md
```

It needs exactly one session — named, or the caller's own — and takes neither `--all` (a pack
is one seat) nor `--since` (which drops exactly the old records the pack exists to carry).
Both are usage errors. An unknown seat exits `1` and names the roster.

`--seat` is the one `ae brief` that reads a harness transcript: the `last turns` section
below always renders, so it always asks the [board](../board.md) readers for that ONE seat's
newest turns. A tool with no reader says so in the section (`incomplete: opencode: not
read`) rather than rendering an empty one, because a successor told nothing cannot tell "the
seat said nothing" from "ae did not look". The read stays read-only.

[`ae reseat`](#ae-reseat-session-agent---using-profileclient---stop-unknown) hands this same pack to a successor
automatically, as its first turn — one builder, so what you read before a move and what the
successor is given are the same document.

| Section | What it holds |
|---|---|
| owner answers | The session's newest eight verified owner inputs from the past seven days, newest first. The pack keeps lists and line breaks, up to 2,000 characters per order and 8,000 for the section. Each cut order shows its id, time and the command `requests --verify <id>` to read it in full. |
| 1 identity | session, agent, slot and its class (`main` / `fixed` / `spawned`), the spawner of a spawned seat, the recorded profile and tool. No role is claimed: a meta records a slot, not a rank |
| 2 goal | the session [`goal`](helpers.md), in full |
| 3 declared state | this seat's last declaration, its full reason and its age |
| 4 memos | newest topic first, the newest note **in full** for `goal` and `decision`, for any topic newer than 48 h, and for any topic whose newest note this seat wrote. The seat's own last parking notes stand together, up to six in 5,000 bytes, the newest whole and marked CURRENT (also when it alone is larger), the others HISTORY; a newer `parking` note of another seat stands in full beside them. One line counts every other topic and names the two `memo read` commands |
| 5 requests | every pending request of this seat's inbox, each with the exact `reply` command, and every one it sent, with the stored text in full while all of them fit 12,000 bytes, newest owed first. A text that does not fit is cut or left out, and a line names its size and the command that shows it. The header and the reply command of an open request stay even when they pass 12,000 bytes alone. Each pending request from an earlier seat in this slot has a label. The pack lists this seat's requests closed in the last 24 h, one per line. |
| 6 owned spawns | the seats it spawned that still hold one, with their states |
| 7 roster | the session's seats. Monitor panes are not seats and never appear |
| 8 git | work dir, branch, HEAD, dirty, the latest tag and the last five commit subjects |
| 9 first message | a spawned seat's original brief, bounded at 8 KB, and whether the `brief-*.md` file it names still exists |
| last turns | the seat's own newest six turns, oldest first — words only, no thinking and no tool calls, each bounded at 2 KB and the section at 8 KB. Deliberately unnumbered: sections 1-10 are the RECORD ae keeps, this one is the harness transcript, read live |
| 10 successor instructions | When the pack lists owner orders, it tells the successor to check for completed or withdrawn orders and follow the newer order in a conflict. With no listed orders, the whole pack is a record written by agents and ae. Verify the record before acting. Re-declare state, read the plans the memos name, answer the pending requests and continue at the parking note. If you cannot judge a request yet, leave it open because a reply closes it. A seat that leads the session (`main`, or `worker.0` in a lead pair) gets one more step after the declaration, to read the recent `decision` notes, when there are at least two from the last seven days |

Two properties are deliberate. The pack targets 24 KiB and never exceeds 48 KiB (the added
reading step counts against the 48 KiB only). Over the target it drops the closed requests
first, then the oldest memo bodies. It reports how many requests it dropped and counts the affected
topics with the other topics. It then fits the owner answers into the remaining bytes,
newest first. Only if the section cannot hold every id, time and lookup command does
the pack replace it with a line that says the owner answers were dropped. The target never takes
the newest parking note, the header or the reply command of an open request, the identity, the
first message or the closing block. Only the cut at 48 KiB can reach them: it takes whole
requests, says how many open ones went and which command lists them, and keeps the closing
block. And every field the pack takes out of a
record — memo body, state reason, request summary, goal, carried brief, carried turn, and
the names, slots, profiles and paths beside them — is **neutralised** by one owner. A line
that would otherwise arrive wearing ae's own `⟦ae:` provenance marker arrives prefixed with
`| `, so a record cannot impersonate the setup ae itself injects; and every control byte is
replaced by a space, so nothing a terminal would ACT on survives. That second half is not
cosmetic: `ae reseat` PASTES this document into a pane, where an escape sequence, a bell or
a bracketed-paste terminator would be keystrokes rather than text. Its one cost is
flattening: a tab, and the leading indentation of a nested line, arrive as a single space.
A request id is PROVEN instead: the pack prints it into a `reply` command, so a row whose id
ae did not mint is dropped whole and counted (`[dropped: request id not minted by ae] (N)`).

### The topic convention

A brief shows one line per topic, so topics are **stable and reused**, never invented per
message. The four that pay for themselves:

| Topic | What goes in it |
|---|---|
| `goal` | what this session is for, when it is longer than the one-line `goal` helper holds |
| `decision` | a ruling and the reason behind it |
| `parking` | where to resume — the record starts `resume here:` and names the next concrete action |
| `<feature>` | one topic per feature or slice an agent owns |

Write **checkpoints, not turns**: each record supersedes the last one on that topic, because
that is the only one a brief will show. The same convention is injected into every agent's
system prompt as rule 6.

A topic checkpoint of the orchestrator (the record under `topic-<slug>` that `ae web` and
`ae app` show as a topic card, fields in [Web](../web.md#topic-side-panel)) may also carry two
optional fields: `progress: 42` (a whole number from 0 to 100, one trailing `%` allowed) and
`running: webprogress (aedev); release train (aedev)` (what runs now, items separated by `;`,
at most 6 shown and the rest counted). The card keeps each value from the newest record that
carries it, with that record's own time as its age, so a newer checkpoint without the field
leaves the older value in place and the age says how old it is. Any other `progress` value is
not shown, and it never makes the line fail.

### Flags and exit codes

`--since <dur>` takes `90` (seconds), `45s`, `30m`, `2h`, `3d` or `1w`, and drops topic
records older than that; a record whose timestamp does not parse is kept rather than
silently dropped. `--all` and a session name are mutually exclusive. `--full` takes
no value, may stand beside `--all`, a name or `--since`, and is refused beside `--seat`.

Exit **2** for a usage error, **1** for a name no session carries. An empty fleet is a fact
rather than a failure: `ae brief --all` says so on stderr and exits **0**.

`ae brief` writes nothing — no tmux option, no event, no meta — so it is safe to run against
a session you do not own.

## `ae licenses`

`ae licenses` prints the licence of ae and the notices for the packages in this build.
It works offline without configuration or tmux. Select your release tag in the repository to see the matching notices
for [macOS](https://github.com/clemens33/ae/blob/main/THIRD-PARTY-LICENSES-darwin-arm64.txt)
and [Linux](https://github.com/clemens33/ae/blob/main/THIRD-PARTY-LICENSES-linux-x86_64-musl.txt).

## `ae upgrade`

`ae upgrade` has no arguments: any extra argument is a usage error (exit 2).
To request a specific release, set a CalVer pin in the environment:

```bash
AE_VERSION=2026.8.2 ae upgrade
```

`ae upgrade` runs ahead of the version-directory gate, so a broken installed generation can
still repair itself. It downloads the selected release, verifies its checksum before
extraction, and hands publication to that release's own core. Publication creates the
immutable `~/.ae/versions/<V>/`, migrates and repoints every placeable session, reports and
skips stopped unplaceable sessions untouched, restarts companion daemons, then atomically moves
`~/.local/bin/ae` to the new core. Existing agent harnesses stay running. The `install` script
beside `ae-core` is only the bootstrap for a machine with no ae yet.

Installed ae also checks quietly during validated launch/reattach, list, brief and
orchestrator use, and after watchdog verdict cycles. `[workspace] auto_upgrade = off` in the
global config disables this machine-wide; absence means `on`, project-local config cannot
override it, and `AE_NO_AUTOSTART=1` suppresses scheduling. Automatic publication accepts only
a strictly newer candidate. It uses the same verified download, downloaded-core publication,
migration and recovery path as manual upgrade. `ae version` and `ae doctor` inspect policy and
the bounded last-check record without triggering a check.

## `ae next` (alias `ae jump`)

The attention navigator — the action half of `ae list`. Names the single
**top-ranked running session needing attention**, using the *same* rollup and
severity ranking as `ae list`, over the reasons that need you (`dead >
waiting-user > blocked = limit > throttled`; `stale` and request debt never qualify).

When no session needs attention, `ae next` names a running session that keeps an unsent line
which no window holds: `<session>  attn:unsent  rank:0  <seat>`, with exit code 0. A script
that reads the exit code gets 0 for such a line, where it got non-zero before.

When there is no such line either, `ae next` names a running session where an idle seat still
owes an answer to an ask from before the session's last start:
`<session>  attn:ask  rank:0  <seat>`, also with exit code 0. The app shows the asker under
that seat in the sidebar.

If ae has no session to name, it reports any seats it could not check, just as [`ae list --needs-attn`](#ae-list) does.

A damaged journal can hide a session that needs attention. Check stderr for warnings about
`meta` and `events.jsonl` in running sessions and sessions whose status is unknown.

```text
$ ae next
my-feature  attn:blocked  rank:3  codex:coworker  waits at a question: Trust this folder?
```

For `limit`, that field is `resets 16:45` where the watchdog recorded the reset, then the command
that moves the seat to a profile with room, or else the first reset:
`ae reseat my-feature colead --using spare`, `... (its quota is unknown)` or
`no profile has room; earliest reset Jan 7 16:45` (in UTC when tmux gives no zone). ae moves nothing by it. It names the
profile an automatic move would take, with the lead floor and the other limits of that move. With
`auto_reseat` off the `[auto_reseat]` row still counts.

After the agent name, read the rest of the line as one optional field.
The text can contain two consecutive spaces. A script that saves the line also saves this text.
For `waiting-user` or `blocked`, `ae next` can show the reason the agent last stated.
Your direct message to the waiting agent ends that question.
The agent can ask again with a new declaration.
If ae observes a block, the `blocked` line gives priority to the screen question
or a request to check the pane, even if the agent also declared `blocked`.
A suspected login problem or an unreachable seat can leave just the agent name.
If the seat list or a complete journal row is damaged, `ae next` omits the stated reason.
It skips a row without its final newline until the row is complete.
For `--attach`, ae uses only the session name from the line.

Read-only by default (it does not change tmux focus). Exits **non-zero** with a
message when nothing needs attention, so it composes in scripts and is a clean
primitive for a future monitoring agent. Tie-break across equally-severe
sessions: most-recent activity, then session name ascending (deterministic).

With **`--attach`** (alias `--switch`) it jumps straight to that session on the server recorded in
the chosen session's metadata. It uses the same attach rule as `ae <name>`: attach from outside
tmux, switch a client proved to be on that server, or print the exact attach command from a foreign
server. It re-checks the session still exists first, and no-ops with a message if you're already in
it. A legacy pre-pair session is refused here until its first ordinary resume verifies ownership
and backfills the pair. `-h`/`--help` prints usage; an unknown argument exits non-zero.

```text
$ ae next --attach
# → switches your tmux client to my-feature (the blocked session)
```

## `ae orchestrator`

Bare `ae orchestrator` starts or reattaches the local session named
`orchestrator`: the orchestrator seat. Its local overlay is always
`~/.ae/orchestrator.config`, independent of the current directory's
`.ae/config`. Set its profile globally with `[roster] orchestrator = <profile>`;
ae refuses before writing the seat when that row is missing. Ae seeds the seat
file from the embedded template on first run; the template carries only
workspace and prompt settings. Existing seat files that still carry
`[profiles]`/`[roster]` are ignored for identity; `[workspace]` and `[prompt]`
still overlay. A seeded seat file keeps its bytes until an upgrade: `ae upgrade` replaces a
released seat template, or only its `[prompt]`, with the current one, keeps the old file beside it, and leaves an
owner-edited prompt alone with a warning that names the repair
([upgrade](../upgrade.md#the-seats-own-orchestratorconfig)). A running seat then gets the new
instructions as one `CHARTER UPDATE` turn from its watchdog once it is idle, and the file change alone
never reloads a running prompt. On a direct owner request for one exact unused
name the seat creates a local session in one turn, with no second setup question, once the
project origin and effective profiles are verified. It takes the origin from the path the owner
spelled, an origin the owner recorded for that project, or the one canonical origin
`ae list --all --json` shows for the project the owner named. It verifies only that the name is
absent from that listing, which must report `inventory_complete` true, and that the origin exists as
a directory and resolves to the canonical path it passes (one narrowly scoped subprocess on that
path). It runs no `ae quota`: that read refreshes telemetry and writes history. With no owner
overrides it omits `--lead`/`--colead`/`--seat` so ae resolves the origin's roster, and it keeps
exact owner overrides. It runs the one
`ae <name> --dir <canonical path> --local <profile-flags> --no-attach` and reports ae's result or
refusal line. The create itself judges the profiles: under the session's lifecycle lock and before
it records the dispatch, it resolves the one roster it then builds the session from, refuses with
the launch's own line when the config or roster does not resolve, and refuses a seat on a scope its
vendor blocked (`ae quota clear` ends the block) and a recognized harness whose scope no configured
client identifies (a launch word with a path, or one no `[clients]` row declares; bind the profile
to a configured client), the roster's defaults and an override's profile and client included, with
quota awareness on or off, and names each refused seat, its profile and the reason; only the
dispatcher's audited create does this, and an ordinary launch is unchanged. A scope with no standing
block runs even when no quota reading exists for it, and so does a command that is no recognized
harness. The seat's injected quota guidance says to run no quota query for this create and one for a
create that needs the owner's confirmation. Any other case takes the confirmation path: an
ambiguous, invalid or occupied name or origin, a missing, unverifiable or changed canonical path,
an unknown or unresolved profile or client, a blocked choice or unidentifiable applicability, a
`copy` or `worktree` mode. The seat then proposes
`name=<n> dir=<canonical path> mode=local|copy|worktree profiles=<profile-flags|defaults>`
and asks the owner to confirm or to run the one
creation command, which carries the confirmed <profile-flags> (`--lead`/`--colead`/`--seat`)
verbatim (omitted only with profiles=defaults), with `state waiting-user` and at most
a recommended alternative. ae never substitutes a profile for you: only the human's
confirmation changes the choice. Add `--no-attach` to build or reattach without attaching; ae prints the exact
attach command and exits successfully. The seat keeps its fixed launch shape, so `--dir` remains
an ordinary-session flag. The seat is drawn as a three-cell `◆` button
(`o` with icons off) immediately after the status bar's `≡` menu glyph, before
the fleet strip; the glyph is stable and the verdict rides the foreground
colour. The `--popup` form is the picker, next. From any
ae session on the same tmux server, click the `≡` menu glyph (`=` with icons
off) at the bottom-left, before the session list, or its `+N` overflow count, or
press `<prefix> a` (default `C-b a`), to open it.

`<prefix> O` (capital o, default `C-b O`) jumps the client that pressed it to the
orchestrator's lead pane; pressed there, it takes that same client back to the exact
session, window and pane it left, followed by session id across a rename. Each client
keeps its own way back, as the `@ae_return_<client pid>` option on the orchestrator
session. A pane that has gone or moved returns to its session only, and says so; a
session that has gone refuses and moves nothing; with no orchestrator running it says
so and starts none. No other client changes session, but a client viewing the same
session can see its current window or pane change, as with `◆` and the picker: tmux
keeps one current window per session. Exit 0 means the landing was observed.

The final bottom-right status range is settings: exactly one blank, bare `⚙`, and one blank
(` * ` with icons off). The whole three-cell range highlights and accepts clicks. It never renders
a version. Either mouse button opens one menu at that
client's bottom-right corner (`display-menu -x <client_width - menu_columns> -y S`, with a
saturating numeric coordinate from that client's fit snapshot and final menu budget). Its title uses that client's session-owned
watchdog fact only when it is exactly `ae <CalVer>`, rendering
`ae <CalVer> settings`; a missing or malformed fact renders `ae settings`.
Opening settings clears the fleet button's transient selection and highlights only the settings
button. A selected action clears that highlight before it runs. Escape cannot be observed by ae,
so the watchdog expires a leftover highlight at half its interval; with the watchdog disabled it
persists only until another menu opens or a settings action runs. Drawing or dismissing settings
does not otherwise start, stop or rewrite anything.

Above that control, settings shows one live quota entry — unless the invoking
session is quota-unaware (`[workspace] quota = off`), in which case the menu is
the base control menu with no quota row at all, and invoking the quota-dialog
continuation anyway is refused. Choosing the entry clears the
settings highlight and draws a centred dialog listing every quota window of every
configured client scope, read fresh with the invoking session's recorded project
overlay rather than the command's working directory. Rows keep `ae quota`'s stable
scope order. Client labels that resolve to one source share one scope section,
distinct config homes remain distinct, and several Codex rollout owners under one
source share one section. That is why the dialog can show fewer sections than
`ae quota`, whose table names the seat that holds each reading and may repeat a scope.

The dialog is one table, laid out by the same pure formatter `ae app`'s Settings > Quota
tab uses (`src/l3_services/quota/view.rs`). A dim column header (`WINDOW`, an 8-cell bar, `USED`,
`COUNTS`, `NOTE`, `RESETS`, `SEEN`) sits above each scope: a head row naming the client
(`claude · cc`), its profiles and any account fact (`credits 12.40`, `spend cap reached`,
`plan: claude max 20x (reported 44m ago)`, `resets in hand 1`),
then one indented row per window. A window's name is plain (`Session 5h`, `Weekly 7d`,
`Weekly Fable 7d`; a qualified session keeps its qualifier). The bar is filled to the
judged percentage in eighths (`█`/`░`, or `#`/`.` when the session's icons are off), `USED`
is the vendor's own percentage, and `COUNTS` (`→ 48.5%`) appears only when the judged
percentage reads differently — a reset in hand, `unlimited` credits or a reached spend cap
— with `NOTE` naming the reason (`resets in hand 1`, `credits unlimited`, `runs on credits`,
`spend cap reached`), the level (`low`, `critical`) and `stale`. A window running on a credit
balance keeps its vendor percentage, so `COUNTS` stays absent and `NOTE` carries `runs on credits`. `RESETS` is the window-reset
countdown and `SEEN` the age of the observation. Like `ae quota`, determinable scopes come
first, most available first: available headroom is 100 minus the worst judged percentage
among the newest usable fresh or stale readings per window, under the scope's merged account
policy. Exhausted or spend-capped windows count as zero headroom. Unreadable scopes and scopes
with no usable reading come last; ties keep their existing order, and a scope's windows keep
their stable bucket order. Each row is drawn in its tone
(an inline tmux `#[fg]`), and every row also carries its word, so the dialog reads the
same with colour stripped. With no usable observation the scope says why in words (`no reading
ae can trust (last report 2d 4h ago) — run /usage in a claude session or feed ae from your
statusline`, `quota file unreadable`, `read cut short`, `this client reports no quota`);
a config failure becomes one `quota: unavailable` head. A narrow client drops, in order, `SEEN`, the bar and the long
note words, then elides window names from the tail with `…` (floor 12 columns). In compact notes,
the account heading carries the reset count. A short client
folds calm windows into one `+N calm scopes, M calm windows — ae quota` line (`+1 calm scope`,
`1 calm window` in the singular; either half alone when the other is zero), trouble
rows never fold, and a client that still cannot hold the table is refused with the size it
needs. These rows are keyless and cannot trigger an action; only `Close` dismisses the
dialog. `ae quota` remains the full view with rollout provenance, raw values, credits,
paths, hints, and notes. Any `read-error` sibling makes the scope report that status
instead of its window rows. A `truncated` sibling does not hide the windows already read:
the scope keeps them and says beside them `read cut short — usage shown is a lower
bound` (the rollout left unread may hold a later, fuller sample), and it still sorts
after the complete scopes; a scope whose only evidence is the cut says `read cut short`
alone. An `unknown` sibling does not erase an observed same-source window. The dialog
reads no pace.

Ae first proves the original orchestrator-only menu fits. It draws the quota entry row only when
it fits by its actual rendered width. Otherwise the
existing blank separator becomes one bounded `+Nr +Nc` overflow notice, leaving the original
Start/Resume/Pause row and base height intact. Very small clients therefore see the overflow
notice instead of the entry; a client too small for even that original menu keeps the
original refusal. The orchestrator menu's display cells are printable ASCII; the quota
dialog's bar glyphs are the one exception (see above).

The menu offers exactly one orchestrator action from a complete raw metadata
census. No recorded role plus no canonical saved/live namesake offers **Start**.
One stopped `meta_agent=true` role offers **Resume** for that exact name and
recorded tmux server, including a renamed seat. The same proven role running on
the invoking server offers **Pause**. Multiple, damaged, incomplete, foreign or
unproven state is shown unavailable. A captured action is re-proved under the
existing target lifecycle lock: stale Start never becomes Resume, and stale
Resume never attaches, re-homes, or starts a replacement. The canonical lock
serializes Start with operations on the canonical name; it does not claim
fleet-wide uniqueness against separately authorized creation under another
name.

Pause asks once, with Cancel first. It stops the role through the existing
detached Stop owner while preserving state, worktree and conversations. Resume
the canonical seat with `ae orchestrator --no-attach`; after a rename, use the
exact recorded name, for example `ae renamed --no-attach`.

### Automatic orchestrator recovery

The watchdog of each other session checks the orchestrator at startup and
every five minutes while awake. One such watchdog suffices. The orchestrator
cannot recover itself. The check needs neither a bridge nor a lead.
To disable it, set `auto_restart_orchestrator = off` under `[workspace]` in
the global config. An invalid value also disables it and `ae doctor` names
the value. A watchdog started with `AE_NO_AUTOSTART=1` skips the check.

Any event the main seat writes, including a memo or state, proves life.
After 165 silent minutes ae asks for a one-line answer with the
`state` helper. Unanswered work brings that question after 30 minutes.
A watchdog notice that the pane refused does not count as unanswered work.
The journal records the question and its delivery result separately.
Each watchdog waits 15 awake minutes from when it first sees proof of
delivery. If ae cannot confirm delivery, it retries. If delivery keeps
failing for the same reason, ae waits for 180 observed awake minutes of
silence before a restart. When the obstacle clears, ae asks again.

If silence continues and the seat shows no ongoing work, ae restarts
the whole session and tries to resume
the recorded conversation. Recovery starts the orchestrator's own watchdog
even if the session normally starts without one. **A restart discards
an unsent draft.** If the seat remains silent for
another ten minutes, ae asks again. Silence alone does not make ae
abandon a conversation.

A blocked start or move with no sign of life, a dead pane or a tool that
dropped to a shell gets 15 awake minutes without a question. If two
consecutive starts resume the same conversation and both block or die
before the seat writes anything, ae starts a **new conversation**.
A frozen turn does not count as a blocked start for this decision.
If ae proves that a required conversation is missing, it leaves the
live seat alone for another 15 awake minutes. It must prove the same
loss again before it can start a new conversation. Without a strict
resume requirement, a proven missing conversation permits a fresh start
on the first repair. The notice names the old id.

If the tool uses the recorded id without a store check, ae tries that id.
If the store is unreadable or the profile now runs a different tool,
ae leaves the live seat alone and tells the owner once.

A usage limit holds a restart until the limit disappears
or its reset time passes. All watchers share one question and result
for the same reset, including an unreadable reset. If the limit stays
on screen after the reset, ae does not repeat a refused question.
When the tool gives just a clock time, ae uses
its next occurrence after the latest of the seat start, the last sign of
life and the oldest unanswered request. If ae cannot read the reset time,
the hold ends five hours after that same point.

The watchdog still asks the health question during work. It never stops
a changing turn, visible background work or a Codex service wait.
A turn can count as frozen only if its own status row shows a live
elapsed counter and the whole frame stays unchanged for 15 observed
awake minutes. A duration from a completed turn does not count.
The usual question grace or blocked-start rule must also hold.

After three awake hours of continuous work without an entry from the
orchestrator, ae alerts the main seat of one watching session. The lead
checks the orchestrator window. If the work makes no progress, the lead
can run `ae orchestrator --restart --reason '<why>' --interrupt`.
Each watchdog measures work from its first sight of it. A look without
work, a new start, a pane change or a sign of life resets that clock.
The orchestrator journal reserves one alert for all watchers for three
hours. A refused delivery allows another attempt. A missing result
keeps the reservation because the lead may already have the message.

An idle draft follows the normal question path. A numbered choice such as
`❯ 1. Resume` counts as a dialog even when a draft starts that way.
After two automatic restarts, ae restarts a running session at most once
every three hours until the main seat writes again or someone starts it manually.

Before a stop, ae checks the session, journal and pane again. A new
turn, visible background work or any change to a frozen frame cancels
the stop, however long the silence lasted.
An unreadable pane resets the wait. After 30 awake minutes the watchdog
records the problem.
A missing or damaged journal, no matching session start or a timestamp
in the future also suspends recovery. The watching session records each
problem once as `orchestrator-check-skipped`.

If the session disappears, ae starts it after 15 awake minutes of observed
absence. This also repairs a restart that stopped the session and failed
to start it. A successful crash repair does not count toward the two
restarts. If a required conversation cannot resume, the next repair starts
a new conversation and names the old one, even if ae cannot verify
the new start. ae does not delete the old conversation.
An explicit stop or end keeps the session down. If the session journal
ends at its start row, ae checks the fleet journal for a later stop
or end of the same session UUID. Without that evidence it repairs the
crash, since a normal launch can leave the start row last.
After a repair, ae waits at least ten minutes before
asking a health question. Repeated crashes still get repaired every time.
The owner gets at most one crash notice per three hours. A forced change
of conversation always gets a notice.
Normal restart notices name the watching session, the silence and the result.

### `ae orchestrator --restart --reason '<why>' [--interrupt] [--new-conversation]`

The lead or colead of any other session can restart the orchestrator or start
it if stopped. Give a nonempty reason. The command needs no owner message,
watchdog or bridge. ae reads the calling pane from the environment, so
another process of the same user can claim a lead's pane and the check
provides no security boundary.

For a live session, ae refuses during the first three minutes after it
started and reports the time left. If another lead already claimed that
start, ae names the caller and the time of the order. An unfinished claim
expires after three minutes. A stopped session can start immediately.

**A stop loses any running turn, background work and unsent draft.**
Before the stop, ae checks the main pane and records any proven copy of
the conversation. If a lead must accept a loss, ae refuses and prints one
command with the same reason and all the flags that the restart needs.

- `--interrupt` accepts the loss of a running turn or background work that
  ae sees in the main pane. A Claude spinner or retry above a draft counts
  even when Claude hides the interrupt hint. A current usage limit needs no `--interrupt`,
  even with a background shell running. An old limit notice alone does
  not count. The restart result says that the stop loses any running turn,
  background work and unsent draft. A dialog, a dead tool,
  an unreadable screen or a Codex turn that the watchdog confirms is frozen
  also needs no such flag.
- `--new-conversation` accepts the loss of the live conversation if the
  recorded id is missing or `pending`, ae cannot prove it can resume that
  id, or the tool is in another conversation. If the recorded conversation
  can resume, ae still resumes it. The flag releases a strict resume
  requirement for that conversation and launch once the seat has stopped.

A stopped seat can start fresh without a flag unless a strict resume still
applies. The notice tells the owner when a new conversation starts.
An unusable work directory, config home or strict record needs repair first.

The orchestrator's journal records the order and result. One chat notice
names the caller, reason and outcome, including a failed restart or the old
id when the tool starts a fresh conversation. From the second peer restart
in 60 minutes the notice counts successful restarts of a live session.
If ae trimmed the journal within that hour, the count can be lower.
There is no hourly limit.
Exit `0` means ae verified a running tool in the main pane, even if the tool
shows a vendor question. Exit `1` means refusal or failure. If the session
failed to start or still has no verified tool after 20 seconds, a lead can
retry at once. If the tool started late, the three-minute rule applies.
Exit `2` means incorrect usage.

### `ae orchestrator --restart --owner-input <id>`

An agent seat of another session carries out the owner's order to restart the
orchestrator seat, or to start a stopped one. `<id>` is a request the seat's
session holds that [`requests --verify`](helpers.md) reads as `owner ingress`,
and its whole words are one order, in any letter case with at most one closing
`.` or `!`:

| Owner words | Allows |
|---|---|
| `restart orchestrator`, `restart the orchestrator`, `orchestrator neu starten` | restart a running seat, or start a stopped one |
| `start orchestrator`, `start the orchestrator`, `starte orchestrator` | start a stopped seat only |

Words that only mention a restart, such as `do not restart orchestrator`, order
nothing. One owner ask orders once: the ask itself is spent, so two relays that
carry it cannot order twice. The spent record is
`~/.ae/telegram/recovery/`. Every doubt refuses before anything is stopped:
a caller that is not a correlated agent seat, a pane of the orchestrator's own
session, an unproven or spent input, or an unproven seat. The orchestrator
journal holds `orchestrator-restart` and `orchestrator-restart-result` rows that
cite the owner ask. Both owner paths keep a strict resume requirement. If
the tool cannot meet it, ae refuses before the stop and tells the owner in
chat how a lead can accept the loss. The restart sends no key or text into a pane and clears no
draft: **an unsent draft in the orchestrator's composer is lost**. Exit `0`
once ae verifies the running tool, `1` with `ae: restart REFUSED — …` or
`ae: restart FAILED — …`, `2` for any other form. The owner's own order from the
phone is [`/orchestrator restart`](telegram.md#restarting-the-orchestrator).

## `ae orchestrator --popup`

The fleet picker is drawn by tmux itself at the left edge above its status button.
Its RUNNING rows come from one live `list-sessions` call on the calling server; one
`list-panes -a` call proves which published lead and agent pane hints still
belong to their sessions. One `list-clients` call resolves the explicitly named
client's current session, process and drawable height and width. Numeric
`display-menu -x 0` is the menu's bottom-left client column on tmux 3.4
([source](https://github.com/tmux/tmux/blob/3.4/cmd-display-menu.c#L214-L233)), so the picker
needs no target pane.

STOPPED rows need a second source, because a stopped session has no tmux session
to list: the picker reads ae's durable session inventory once and asks the same
classifier [`ae list`](#ae-list) uses which of those sessions the calling server
proves stopped. The caller's socket spelling and each record's recorded server
are reconciled through tmux's own socket answer first, so a session recorded as
`-L ae` still answers to the socket `$TMUX` names. The picker requires a successful
listing of the calling server that omits the exact name. `ae list` can also recognize
ae's own stale socket. A session live on another server, a record with no usable
server pointer, a same-named tmux session whose ae ownership cannot be proven,
and a damaged record are all **unlisted** — `ae list --all` may show some of
them, and that gap is deliberate: the picker never guesses a state it did not
prove. `ae list` remains the complete view.

Left- or right-click the menu glyph or overflow count, or press `<prefix> a`
(default `C-b a`), to open it. The picker shows at most 30 running sessions. Its title starts
with `ae session`, then counts running sessions and those whose mark is needs-you or
dead; a stopped count joins the title whenever a stopped row is listed. An invocation
names its tmux client explicitly through the menu and every action, so another
client watching the same pane is untouched; if that client vanishes, the
picker refuses instead of choosing another.

While the picker is open, the first-cell menu glyph uses the palette's selected
background and ink. The marker belongs to the named client's current session,
never the session under a mouse target. Choosing a row clears it before the
switch; opening the picker clears the settings marker, and opening settings clears the picker
marker. Reopening either menu refreshes its own epoch and keeps only that button lit. The watchdog
clears either marker once it is half a cycle old. tmux exposes no menu-close hook, so Escape, `q`,
or an outside click can leave the last button lit until a later watchdog sample: about a minute,
at most 90 seconds with the default 60-second cycle. With the watchdog disabled, another menu or a
selected action provides the next clear.

```text
# opened with prefix a; its binding supplies --client
┌─ ae session — 3 running · 1 stopped · 1 need you — prefix a ──────────┐
│ gamma ✖ dead    fix/menu   restore its lead pane                   (1) │
│   ✖ lead  fable5    dead                                               │
│ beta  ◌ stale   main       port the watchdog                       (2) │
│   ● lead  gpt56sol  working                                            │
│ alpha · idle    picker     ship the S0 picker                      (3) │
│   ✓ lead  gpt56luna finished                                           │
│ notes ✖ stopped feat/docs  park the spend notes                    (4) │
└────────────────────────────────────────────────────────────────────────┘
```

Sessions come in **attention rank order**, then tmux creation order, then name.
Every live admitted ae session on the calling server stays eligible, including
the current and orchestrator sessions. Each row carries bounded name, mark,
state word, branch and goal columns. The branch is sanitized in the tmux
reader without changing its raw option, so delimiters and control bytes cannot
split the record. The current session is followed by an indented
`mark name profile state` row for every recorded agent it has; no other
session's roster is ever expanded. A background row adds ` · background job`
if it fits, or ` · job` when only the shorter suffix fits. A session whose roster
stays collapsed summarizes it as `· N agents, M working` and appends
`, B background` when background seats are present. The working and background
counts follow the two marks.

**Stopped sessions follow the running ones**, most recently live first and then
by name, drawn with the `stopped` state word and the same bounded name, branch
and goal columns. A stopped row is a fleet fact, not a verdict: it carries no
rank, never expands a roster, and no agent row ever hangs under it. Choosing it
starts the session — the row re-execs ae as `orchestrator --picker-resume` with
the exact client that opened the menu, which re-proves that client and the
server before resuming the session through the ordinary launch path — and then
switches that client into the resumed session. The continuation prints nothing
on success, because tmux paints a background job's output over the pane it is
handing over; a refusal reports on that client and on stderr as before. A row
whose session was ended or renamed away while the click waited refuses the same
way, with `Nothing was resumed.`: it never starts a new session of that name. The
other client watching the
same pane is untouched, exactly like a running row's jump. A row clicked after
its client detached or its server was replaced refuses without starting
anything.

Column widths are fitted PER DRAW: name, state word and branch are each
as wide as the widest content among the rows that draw actually shows, with a
four-cell floor and the layout's own cap (18, 26 and 14 cells). An agent row's
state word is the human word, so the state column grows to `no current status` (17
cells) or `needs you (waiting on you)` (26, the longest) when such a seat is
drawn, and follows the widest word drawn otherwise. A session row
and the agent rows under it share one name column and one state column, so both
kinds of row stay in a single grid. Two short session names therefore give narrow
columns instead of a field of blanks, and one long name is cut at the cap.

A draw never expands more than that one roster, and when even it is too tall
every session collapses to its summary suffix. The working mark is a frozen
static mark: tmux
draws a menu once and does not animate an open menu. Missing, malformed, more
than two of their own published watchdog intervals old, or more than one such
interval ahead of the local clock, agent facts draw `agents: unavailable`,
never a confident zero. Each fact's interval is bounded to 1–3600 seconds. At
most 30 running session rows; a disabled note names how many were left out.

The client snapshot is also the hard draw budget: item rows plus two borders
must fit its height, and row/title cells plus four borders must fit its width.
When the current session's roster does not fit, ae collapses every session to
`N agents, M working`; when not even the session rows fit, it caps them and adds
an honest `+N sessions omitted` row. Stopped rows share both budgets: at most 30
of their own, counted into the same height ladder and the same omission note,
with the running rows keeping their share of a capped draw. Text is clipped by
terminal cells, not UTF-8 bytes. A missing or malformed client size, fewer than 6
rows, or fewer than 8 columns refuses before tmux can silently drop the menu.

Choosing a row first runs `switch-client` against the captured `$<id>`, so a
rename after the menu opened cannot redirect it. When the one pane snapshot
proved `@ae_main_pane` belonged to that session, the row then checks the pane's
session id again at execution and selects its window and pane. If the pane
moved or vanished meanwhile, the guarded tail does not follow it: the client
remains in the chosen session. A missing or unproven lead hint gives the row a
plain session switch.

Session shortcuts are assigned before agent rows are inserted, so the same
session keeps the same key in every expansion mode. Agent rows are keyless and
use arrow plus Enter on tmux 3.4+, or the mouse where tmux supports menu mouse
selection. Their pane jump uses the same build-time membership and
execution-time session-id guard as a session's lead hint; an empty, moved or
vanished agent pane therefore switches only to its captured session.

**Coming back is tmux's own.** `switch-client -l` (prefix + `L`) returns the client to the
session it came from; within one session, `last-pane` (prefix + `;`) is the equivalent. ae
remembers nothing about where you were — a second answer to a question tmux already answers
is a second chance to disagree with it.

**One server only.** `switch-client` cannot cross tmux servers, so the picker
lists only sessions on the calling server — running ones it saw live, stopped
ones whose recorded server tmux proves to be that same server. Sessions that
live on, or are recorded on, another server are absent (a named gap: `ae list
--all` lists them); the picker never claims a state for a server it did not ask.
If the live session listing fails, ae refuses instead of drawing a confident
empty fleet; if only the bare-name listing for the stopped check fails, the
stopped rows are left off rather than guessed.

### Hotkey and mouse

On an ae-owned server, launch and upgrade bind `<prefix> a` (default `C-b a`) and the
capability-specific status mouse actions. Each picker action captures
`#{client_name}` and uses `display-menu -c <name>` because two clients can
watch the same pane. An ambient server keeps all of the user's bindings
untouched.

The same map carries `<prefix> v` (default `C-b v`): it opens a READER pane
above the calling agent's pane — a frozen snapshot of that pane's history in
copy mode — and a second press closes the window's reader. The reader never
takes the keyboard, so typing still lands in the agent's input box; the mouse
wheel scrolls it because the four `copy-mode`/`copy-mode-vi` wheel bindings are
asserted without tmux's stock `select-pane`, and `q` in a focused reader closes
it (`Escape` too, except that under `mode-keys vi` the first Escape only clears
the selection). A reader opened for another pane retargets the one reader in
that window.

The distinct `ae-settings` range carries the same client identity. On both
buttons it opens settings rather than the fleet picker or Flip menu.

Every picker and context menu uses `display-menu -O`. On tmux 3.5 and newer,
Down opens menus with `-M`, the trailing release leaves them open, and rows are
mouse-selectable; launch also removes stale Up bindings. tmux 3.4 has no `-M`:
status clicks open menus on release, menus are keyboard-driven, displayed row
keys choose rows, and `q` or Escape closes. Its Down bindings retain session
and window navigation but do nothing on picker and context-menu ranges, so one
click cannot dispatch twice.

### The tmux floor

ae needs **tmux 3.4 or newer**, fleet-wide. A LAUNCH is gated before it writes anything —
it asks the running server (`display-message -p '#{version}'`) when one answers, and the
`tmux` binary on `PATH` (`tmux -V`) when none does, because that is the binary the launch
would start a server with. A long-lived server keeps running the binary that started it,
and the two disagree exactly when an upgrade has happened. The picker asks the server
alone: a menu needs a client.

Below the floor both refuse at exit 1, naming what was found, what is required, which
server was asked and how to get it. Neither ever starts or restarts a server for you.

`ae list`, `ae version`, `ae doctor` and `ae upgrade` keep working below the floor —
`version` prints the tmux reading on its second line and automatic-upgrade status on its third
and fourth, `doctor` carries the corresponding `tmux-floor`, `auto-upgrade` and `upgrade-check`
rows, and a publish warns without refusing. That is how a machine below the floor sees the
problem and leaves it behind.

Ubuntu 24.04 ships tmux 3.4, which clears the floor exactly, so `apt install tmux` is
enough there; Homebrew carries current. An older distro needs its backport or a build.

```text
$ ae orchestrator --popup
ae orchestrator: the tmux server it would use is older than ae runs on.
  found:    3.3a
  required: 3.4 or newer
  server:   the current server ($TMUX)
Install a newer tmux, then start a NEW server with it — ae never restarts a
running server for you.
  macOS:  brew install tmux
  Linux:  apt install tmux   (Ubuntu 24.04 ships 3.4, which clears the floor;
          an older distro needs its backport, a newer package, or a source build).
```

## Session context menu

Right-click a session range on the status line (`MouseDown3Status` on tmux 3.5+,
`MouseUp3Status` on 3.4) to open that session's context menu, drawn by the
read-only `_session-menu show` path: it reads every source first, then takes
one final clicker proof (server identity plus client pid), and draws against
the live dimensions that proof returned. No action in the menu writes session
state except Stop and End, which ask first.

The root shows three blocks, then the actions:

- The facts block: `mode:` (`local`, `copy` or `worktree` — the words the
  human asked for, whatever the meta spells), `dir:`, `source:` for
  copy/worktree sessions only, and `branch:` when the meta records one. A
  missing fact prints `unrecorded`, never a guess.
- The declared states: newest per roster actor, at most three, with truthful
  age. States render only when the live session uuid matches the meta's
  `session_id`; anything else is a named gap, never another incarnation.
- Three keyed rows between the states and Flip: `Activity…` (`a`), `Memos…`
  (`m`) and `Board…` (`b`), opening read-only dialogs (see below).

`Flip` (`f`) returns to the previous session. A rule below it sets the
destructive group apart: `Stop session...` (`s`) starts the guarded stop chain
and `End session...` (`e`) the guarded end chain. On a short client the root
degrades in order — facts first, then the three dialog rows, then all but the
first state — down to the status-only menu and the action floor (`Flip`, the
rule, `Stop session...` and `End session...`), which keep Stop and End together.
Only a client too small for those four rows gets today's minimum menu, `Flip`
and `Stop session...` alone: Stop stays and End and its rule give way. The root
never refuses once the clicker is proven.

The end chain is `show` → `confirm --action end` → `apply`, like Stop's. Its
confirmation is Cancel first (focused), what ending does, and `End '<name>'
now` (`E`) last. It names the session and says that it is removed from the
session list, that its history is kept in the archive and that its agents'
conversation files are kept, and it says when the end commits and pushes. It is
drawn without `-M`, so it is keyboard-driven on every tmux version and tmux's
own first choice, Cancel, is the real focus. `confirm` and `apply` both prove
the session's recorded server is the one that was clicked, and `apply` proves
again that the session, server process, `session_id` and what the confirmation
said ending does (one closed word: `keep`, `keep+push`, `nothing` or
`nothing+push`) are the ones captured; a mismatch is said on the clicking
client and nothing is done. Then `apply` hands the end to the same detached
owner `ae end` and the app's End use, which proves it all once more under the
session's lock. This End keeps the session's history in the archive and its
agents' conversation files, whatever `purge_agent_history` says for the session
(it still removes the live session state, as `ae end` does after it archives);
the `--purge-history` flag and the config key keep their meaning
for `ae end` until `ae purge` (#249) replaces them.

The `Activity` dialog lists the newest 30 records a human cares about, newest
first: `state`, `done`, `goal`, `spawn`, `retire`, `relaunch`, `reseat`, `ask`,
`review`, `reply`, `watchdog-start`, `watchdog-stop`, and the effort moves `effort-applied`, `effort-restored` and `effort-failed` (the watchdog rows draw only for non-`ae:` actors, so ae-driven restarts never flood the dialog), each with actor,
kind, clipped text and truthful age in aligned columns. Watchdog
ticks, quota samples, other audits, delivery records, `memo`, `chat`, `focus`,
`cancel`, `spawn-failed` and lifecycle request/result pairs are not activity
and never render. The `Memos` dialog lists the latest record per memo topic
exactly as `ae brief` computes it, newest first, at most 30. The `Board`
dialog lists the clicked session's newest 30 human turns, newest first, one
row per turn — `age · seat · preview` — read through the same `ae board`
filter, sort and coverage, so predecessors render with a `prior n` label and
a partial board names its gaps instead of looking whole. A preview is the
body's first line: a body with more lines carries the board's own
`… +k lines` marker, and a first line clipped for width carries its own
trailing mark instead — never `+0 lines`. Preview text transits the tmux
child's argv, as every menu item does; the viewer itself writes nothing
durable into the session — nothing into `events.jsonl`, a memo, a log, an
archive, an option value or a pane title. One shared-reader exception, and
it is stated exactly: opencode seats are read through a transient export
of the full session JSON staged under the OS temp directory as
`ae-opencode.<pid>.<n>.json` at mode 0600 (`create_new`, so a pre-planted
node is refused), cleanup attempted on a normal exit — and any
cleanup failure or crash can leave the full export behind. That write
is pre-existing `ae board` behaviour the menu inherits,
not a new artifact the viewer introduces. A short client
drops each dialog's oldest rows until title, rows, separator and Close fit;
the Board ladder drops turn rows before coverage rows, and where coverage
alone cannot fit, an explicit summary with its count survives. Every
dialog's text column takes at most 160 cells — a readability bound, not a
tmux limit; the client's own room still binds narrower windows.

Dialog rows are informational and keyless; `Close` (`c`) dismisses and writes
nothing. There is no Back row — dismiss and right-click again. Like the
settings quota dialog, a row starting with `-` would read as a tmux separator;
dialog rows begin with the age column — truthful age, or a `-` padded so the
age never starts the label.
Mouse-clicking `Activity…` / `Memos…` / `Board…` dismisses the fresh child in the measured
case: with `-M -O` the click's trailing release lands inside it and closes it,
while a short child the release lands outside of may survive that geometry.
Without `-O` menus die on mouse motion and Disabled breaks keyboard picks,
so no flag combination fixes the click path. This is a tmux `display-menu`
limit, not an ae bug (see issue #139); the `a` / `m` / `b` keys are unaffected.

## `ae doctor`

With `filestate` on, each session reports agreements by client and version.
For example, `file and screen agree 18 of 20 times (claude 2.1.358); 2 file running/screen idle`.
The total excludes unknowns and screen failures that Codex cannot report in its file.

Pre-flight + post-upgrade self-test. Walks a fixed checklist of `OK / WARN / FAIL` items and
returns non-zero if anything failed: the two hard dependencies (`tmux`, `git`), whether the
config parses and names a startup roster whose profiles resolve to real executables, whether
the state root's sessions are coherent, and whether each session's recorded core agrees with
the binary answering right now. With no startup workers, `workspace.workers` reads `OK` if
the `config` row reads `OK`, `main` is nonblank and the effective layout differs from `lead-pair`.
Otherwise the empty list gives `WARN`. The project layout overrides the global one.
The read-only `auto-upgrade` and `upgrade-check` rows report
global policy plus missing, stale, failed or malformed check state, and a superseded note when
the installed version moved past what the check saw; they never schedule work.

Each damaged session file gets one `FAIL` row with its path, first damaged line and reason.
The row gives the total when several lines fail. Doctor checks `meta`, `memo.tsv` and
`events.jsonl` in every session, including stopped sessions. It also reports files it cannot read.
If the `session_id` line in `meta` ends with a carriage return, doctor tells you to save
the file with LF line endings. This also applies to an empty id on that line.
For an invalid session id, doctor shows the id from the last recorded start if the journal
has a readable start for that session and no damaged line follows it.

With `--refresh`, doctor skips all writes to sessions with damaged metadata.
Damage confined to memos or events still permits a refresh. See
[How to correct a damaged line](../troubleshooting.md#how-to-correct-a-damaged-line).

The report is the core's. Its bash-version row is fed through a `--bash-major` flag rather
than the core probing `bash --version` itself, which would report whatever is first on
`PATH` instead of what actually invoked it — a distinction that mattered when a Bash
wrapper re-exec'd itself under a modern bash on macOS's 3.2. That wrapper is gone as of
Z3; what now supplies `--bash-major` to a directly-run `ae-core` is being reworked with it.

`ae doctor` warns once if the global `[features]` section still contains the retired `store` key.

These read-only warnings never fail the command. A
`quota-feed` row appears per Claude quota scope — the same scopes `ae quota` lists — whose
newest reading is absent or more than an hour old: auto reseat's headroom trigger acts on a
reading, so that scope's seats move only after they hit a limit. The row names the fix, the
statusline pipe in [Feed Claude quota from your statusline](#feed-claude-quota-from-your-statusline).
A `reseat-cover` row reports whether every profile in `[profiles]` has an auto-reseat candidate
that leaves its own account, because a profile whose declared row and derived family all share
one account has no exit once that account's window is spent. It reads `OK` when all are covered,
`skipped (auto_reseat off)` while the switch is off, and otherwise one `WARN` row per account
scope naming the uncovered profiles and the line to add under `[auto_reseat]`; a profile whose
account ae cannot prove has a `WARN` row of its own, saying whether its own or a candidate's
account is the one in doubt. It never fails the command. A `reseat-floor` row reads the lead floor (`auto_reseat_lead_floor` and `[model_tiers]`): `OK` with the floor and the number of tier rows, `no lead floor set`, or `skipped (auto_reseat off)`, and one `WARN` row per floor value ae cannot use, tier row it ignored or set of rows that disagree on one model. It never fails the command either. `ae spawn` and
[`ae reseat --using`](#ae-reseat-session-agent---using-profileclient---stop-unknown) print the same finding as one
stderr line for the profile you pick, and carry on.
The `agent:<profile>` row of an OpenCode profile whose resolved `--model` or `-m` value contains a
`#` carries a longer detail: `<executable>; current profile requests "<model>"; effective variant and
availability cannot be verified; native saved preferences or a session selection may override it`.
The model is the whole word after quote resolution, shown with Rust string escaping; ae does not
parse what follows the `#`. It states what the configuration `ae doctor` reads now requests (the
`.ae/config` layering below applies), not a seat's launch, a past request or the variant OpenCode
selected, so the row stays `OK` and the `Summary:` counts and the exit code do not change. On an `OK` row, a command
the launch translation refuses, a model without a `#` and every other tool print the executable
alone. See [OpenCode model variants](../getting-started/config.md#opencode-model-variants).
Each such profile also gets one `variant:<profile>` row (#310) from a read-only look at OpenCode's
`model.json`, under the environment `ae doctor` runs in and the profile's own `env` prefix. It is `OK`
when no saved variant overrides the request or the saved one is the same, `WARN` when a saved variant
for the same `provider/model` differs (the literal `default` included), naming the model, the variant
asked, the saved one and the file, and `OK` with a detail that starts `unknown:` when ae cannot judge
(no absolute state directory, a model word that is not `provider/model#variant`, a symlink or
unreadable file, one over 256 KiB, or JSON of another shape). A missing file and a missing key read as
not shadowed, never as unknown. The row never changes the exit code. A profile whose command the
launch translation refuses, a model without a `#` and every other tool get no `variant:` row.
A `local-config` row appears when `--local`, or a `.ae/config` in the directory `ae doctor` runs
from, layers a second file over the global config; it carries that file's path. No such file, no row,
and a file the reader could not read is the `config` row's failure, never a `local-config` claim.

It also prints the REBOOT EVIDENCE: a `boot` row with the host's boot time, and a
`last-live:<name>` row per session saying when that session last did something only a
live session does. Those two numbers are exactly what a resume compares when a recorded
tmux socket has vanished, so a refusal that says "cannot verify whether tmux session
'<name>' is absent" is read here rather than guessed at. A session with no recorded
activity at all warns: nothing can prove it gone.

Three rows the frozen bash `doctor` printed are **dropped rather than reported as
permanently OK**: `flock` and `timeout` are no longer ae's dependencies (the core locks with
its own `flock(2)` and times out in its own code), and there is no portability-shim layer
left to name in a `userland` row.

An upgrade needs no helper refresh: publication migrates and relinks every placeable session,
reports and skips stopped unplaceable sessions untouched, and restarts companion daemons before
moving the public command pointer. Existing agent harnesses retain their loaded process.
`doctor --refresh` is an explicit repair/development mutation; do not run it unscoped while
sessions are running. After `git pull`, run `just install` (checkout mode), or use tagged
`ae upgrade`:

```bash
ae doctor --refresh         # all sessions
ae doctor --refresh my-fix  # one session
```

## `ae features`

Run `ae features` to see each switch, its current value, its source and a short summary.
Only `lean` defaults to `on`. Every other switch defaults to `off`.
Each command reads the global config again.

- `compose` lets `ae fleet run --using` accept a composed seat.
- `direct` lets agents deliver `send`, `ask`, `reply` and `review` to a live Codex queue or the Claude Code mod from 2.1.333.
  Composed Claude seats stay typed.
  Run `ae features direct on` to enable it. See [delivery receipts](helpers.md#how-send-delivers).
- `filestate` lets the watchdog compare the newest Claude or Codex turn with the pane each cycle.
  For Grok it compares the newest turn of the live process with the pane title.
  ae skips a symbolic link at `GROK_HOME`, and we verified the process start time match only on macOS.
  A spinner means busy. A resting title agrees with a completed, cancelled or failed turn.
  An open permission prompt or question contributes no pair.
  Run `ae features filestate on` to enable it globally. The watchdog counts a pair once after
  two consecutive matching readings. Each session keeps counters and the last 50 disagreements
  in `filestate.json`. Only `ae doctor` displays the counts. Delivery and recovery use the screen.
- `fleet` enables `ae fleet run` and `ae fleet status`. It tells seats that can
  spawn workers when to use the pool.
- `hookstate` adds a second Claude Code mod to each Claude seat that starts after the switch is on, from
  Claude Code 2.1.335. The mod writes the state of the seat to `<session>/hookstate/`: the phase, the
  class of a failure and ids, never text. The watchdog decides each Claude seat's state from that
  record, the seat's session file and its screen, and publishes it in `<session>/hookstate.json`.
  It decides each Codex seat's state the same way from the rollout and the screen, without a mod.
  At startup, `hookstate` or `direct` pins the Codex conversation id in the pane title unless you set your own title.
  A limit or an expired login from the rollout can hold delivery only while the title names that conversation.
  After `/new`, ae uses the screen while the title names a different chat.
  Once Codex writes its session file, ae can [follow the new conversation](helpers.md#how-send-delivers).
  A seat with an ordinary title keeps its file as a source for the published state.
  An open command, patch or MCP approval dialog of Codex 0.180.0 counts as a question.
  `ae list --json` names the source of each state in `state_source` (`hook`, `file` or `screen`).
  `ae doctor` reports agreements and differences since `hookstate.json` version 2. Each pair of readings taken before delivery counts once.
  The watchdog compares the screen with the current hook record, or with the file if the record gives no current answer.
  It skips unknown readings and counts a screen question only if the hook also sees the question.
  The second matching difference writes one quiet `hook-difference` event. The display uses the later reading.
  Doctor also names running seats with no record and turns whose file says running while the screen stays unknown for a minute.
  With the switch on, the watchdog also names a Claude
  question or permission that no screen reader knows, holds back its pastes while a seat runs or
  asks, and takes a limit or an expired login that the record or the file names (a Claude limit only
  with a spent quota). For everything else the screen decides.
  When Claude reports a permission request in `bypassPermissions` mode, ae holds pastes as usual.
  Claude can refuse the request itself after two minutes. ae calls you only if the request stays
  open for three minutes from the hook event. A dialog that ae recognizes on the screen, a model
  question and a request without a known mode keep the usual two reads.
  A composed seat that clears variables gets no mod.
- `lean` lets seats [choose when to delegate](delegation.md#with-the-flag-lean). A lead can work alone.
- `slim` admits [slim Claude or Codex workers](helpers.md#start-a-slim-worker) with `spawn --slim` or `--slim=bare`.
- `worktree` enables [spawn --worktree](helpers.md#start-a-worker-in-a-new-worktree) in local sessions.
  Run `ae features worktree on` to enable it. Git creates the checkout after spawn validates the profile and client.
  The switch adds the following advice to the session manual and lead instructions.
  The lead decides whether a worker needs a separate checkout, for example when two agents edit at once.
  Readers and reviewers never need one.
  The session launch option `ae --worktree` works independently.

Run `ae features fleet on` or `ae features fleet off` to change the setting.
The command prints the old and new values. It changes only that key under `[features]`.
It uses the settings menu's atomic replacement and preserves the file mode. A switch
creates no backup. If the file changed during the edit, retry the command. If the global
config is missing, run `ae init` first.

`ae doctor` and `ae features` report unknown names and invalid values.
If the global config contains the [retired `store` key](delegation.md#shared-session-notes),
each command warns once, regardless of the value. Both commands report that ae
ignores a project `[features]` section.

## Seat composition

The fleet runner checks the fleet switch before it requests a plan.
The resolver reads the global configuration once per decision.
Enable direct requests with
`ae features compose on`. The switch defaults to off.

Use `ae @SESSION spawn NAME --using WORD` to add a worker or
`ae reseat SESSION NAME --using WORD` to move one manually. ae records the full request with the resolved model ID.
The list can clip the request to 14 characters. The fleet shows the request
separately from the model and effort observed in the harness.

Each composed start checks the global config, client, binary and recorded
account again. If approval or the model is unavailable on resume, ae holds
that worker without a pane. Stop the session, restore authority and resume it.
You can also retire the worker and spawn a new one when the usual checks allow it.

An older core can discard the `compose_word` witness on resume. If ae reports
that missing witness, it keeps the worker down on each resume. Retire that
worker and spawn a new one. Configuration cannot restore the lost record.

If authority lapses while the worker still has a stamped pane, ae must prove
the harness has stopped and the pane is idle. From a human shell outside ae panes, use
`ae reseat SESSION NAME --using PROFILE` with an explicit ordinary profile.
Omit `@CLIENT`, `--fast`, `--no-fast`, `--conversation` and `--stop-unknown`.
Only this manual replacement can start a fresh conversation without the old
grant. An agent or an automatic move cannot use that exception.

- `PROFILE` selects a global preset. `PROFILE@CLIENT` requires a valid global
  `[client_pairs]` approval, matching harnesses and a compatible account.
  Both forms work with compose off.
- `CLIENT:MODEL[:EFFORT][+mcp=ID]...[+skill=ID]...` selects a global `[clients]`
  executable for Claude Code or Codex. For example, `cc-work:opus-5-6:high+skill=none`
  requests high effort and disables skill invocation. A composed seat takes
  its arguments from the request, even if a profile has the same name as the client.
- A default account needs only a client row. For a separate `config_home`,
  name that client directly in a global `[profiles]` command or approve it
  for a compatible global profile under `[client_pairs]`. The command must
  resolve to that account on the same harness. For example, `build = cc-work`
  under `[profiles]` grants the account of `cc-work`.

Use one word of at most 256 ASCII bytes. Each client and ID starts with a
letter or digit and accepts letters, digits, underscores and hyphens up to 64 bytes.
A model starts with a letter or digit and can also contain dots, underscores and
hyphens. The resolver tries the full native catalog ID, then the exact ID without
`claude-` or `gpt-`, then a unique short prefix ending at a hyphen boundary.
An ambiguous prefix lists the candidates. The canonical word uses the full ID,
then any effort, then MCP before skills. An explicit effort must suit both the
harness and the catalog row. Omission leaves the client default in effect.
The catalog describes requests. Account access and the model actually served
depend on the provider.

An omitted category inherits the client settings. IDs within a category must
be distinct. Use `none` alone in its category. Claude accepts both limits in
either order. Named sets and all Codex limits cause a refusal.

- `+mcp=none` selects an empty strict MCP configuration, disables Chrome and
  Claude cloud MCP servers in the child, sets `CLAUDE_CODE_DISABLE_ARTIFACT=1`
  and denies `mcp__*` tools.
- `+skill=none` denies both the Skill and Workflow tools. Claude print mode also
  disables slash commands. The pane retains ordinary interactive commands.

These limits govern harness tools. Shell access can still reach files.
An unattended preset must have literal arguments. The resolver accepts plain
model and effort options, the selected client directory and a valid Claude
`CLAUDE_CODE_EFFORT_LEVEL` assignment. It refuses embedded prompts and
options whose safety or output semantics it cannot preserve. For Claude and
Codex, it also refuses conflicting effort settings.

A job is not sandboxed by ae. Only the configured profile can supply a permission option.
For Claude, the resolver keeps one `--permission-mode` with `acceptEdits`, `auto`,
`bypassPermissions`, `manual`, `dontAsk` or `plan`. For Codex, it keeps one `--yolo`
or translates `-a never` to `-c approval_policy=never` after `exec`.
For Codex, use `-s` or `--sandbox` once. Give the value as a separate word. Choose
`read-only`, `workspace-write` or `danger-full-access`. You can combine the sandbox
with `-a never`. The resolver refuses a sandbox option with `--yolo`.
The approval policy tells Codex when to ask for approval. The operator or a
managed policy can set the sandbox independently. Client settings apply to
composed seats too. For Claude and Codex, the resolver refuses
duplicate or conflicting permission options. For Grok and Antigravity, ae passes
the supported options in profile order. The client resolves conflicts.

The caller removes inherited `CLAUDE_CODE_EFFORT_LEVEL` for explicit Claude effort.
It clears the inherited harness directory only for a known foreign client store,
then applies child assignments. The caller supplies the prompt on standard input,
checks exit status and reads the Claude JSON result or the final text from
Codex, Grok or Antigravity.

## `ae setups`

```text
ae setups [--dir PATH] [--session NAME] [--json]
```

Use `ae setups` to see which [setup recipes](../getting-started/config.md#setup-recipes)
fit now. For example, run `ae setups --dir ./project --session sketch --json` before
a session called `sketch` exists. The folder must exist. ae reads its `.ae/config` if
present. The default is the current directory. The proposed name selects session and
data rules. Without `--session`, ae treats both as unknown, even inside a session.

For a role, ae uses automatic spawn order. It prefers the requested tier, then more
remaining quota when enabled, then lower cost and role order.
ae reads stored quota without polling providers. It starts no session or harness,
writes no config, takes no session lock and creates no worktree. This preview
reserves no seats. A later check can give a different answer.

Each text line starts with the name, a colon and `available` or `unavailable`. It shows
the chosen `lead=profile` and any `colead=profile`, with `@client` for a client pair.
The `worktree` flag, built-in purpose and reason follow when present.
An unavailable setup gives a reason and leaves all seats empty.

`--json` returns an object with `schema_version` 1 and an ordered `setups` array.
Each row has a string `name`, booleans `available` and `worktree`, a string `purpose`
or null for user rows, a `seats` array and a string `reason`. Each seat has a
`seat` string (`lead` or `colead`), a `profile` string and a `client` string or null.
For an invalid name, both formats show `!LINE-PREFIX` with up to 24 safe characters of the name.
Check `available` in each row. A complete report exits 0 even if every row fails.
Invalid arguments, an inaccessible folder or a config read error exit 2.
If ae cannot locate its state directory, it exits 1.

Both formats reduce a hold to its label unless the text matches one of these statuses,
optionally followed by `here` or `there`: `paused`, `suspended`, `pending`, `maintenance`,
`on hold`, `later`, `unavailable`.
If your `[profiles]` includes `orflash` and you use the hold in the
[configuration guide](../getting-started/config.md), run `ae profiles --for build`.
The `excluded orflash` line below shows the full reason, `OpenRouter unfunded`.

For an existing session named `setups`, put the flag first with `ae --resume setups`.
The bare command selects the report. Before a reboot, rename the running session
with `ae rename setups NAME`. A reboot under the reserved name stops before archiving.

## Start with a setup

Use `ae <new-name> --setup <name>` to start a new session. Give the option once.
`--setup=small` and `--setup small` select the same recipe. Run `ae init` if you have
no [global config](../getting-started/config.md#setup-recipes). Even after an upgrade,
you must add a global `[admission]` row by hand if none permits the work.

In your project folder, run `ae profiles --for build` and `ae setups --session sketch`.
If the built-in `small` is available and you approve the choice, run

```bash
ae sketch --setup small --local
```

The `build/S` lead works in this folder. The recipe replaces the configured roster.

Choose an unused name. ae refuses a running or stopped session and a rename alias.
You cannot combine `--setup` with `--resume`, `--from` or `use <alias>`.
If the recipe is unknown or no eligible team fits, ae gives the reason and stops.
The [preview](#ae-setups) uses your proposed folder and session name. It reserves no seats.
At launch ae chooses again and prints the setup, the selected seats and the reason.

**Seats.** A pair needs two different providers that ae can verify.
ae chooses both seats before starting either. If no partner fits, ae tries the next lead.
Use `--solo` to omit the recipe's colead. You can add a colead to a one-seat recipe
with `--colead <profile>`. ae refuses an explicit colead with `--solo`.

Use `--lead <profile>` or `--colead <profile>` to select a specific profile.
`--seat lead=<profile>` and `--seat colead=<profile>` do the same.
ae refuses other seats. A bare profile keeps its own client. Use `profile@client`
to choose that exact pair from global `[client_pairs]`. ae refuses a substitute.

For a role such as `build/S`, your choice must still meet its role and tier.
A profile named in the recipe skips only those checks. Both need global admission.
Holds, explicit-only profiles or efforts, account rules and low quota can block either.
ae excludes a profile if the project changes it, its own client or the selected client.

After any version check (`--version`), ae rechecks the command and account path
just before starting the tool in each pane. A mismatch stops that seat without a
substitute. Its partner may already be running. Restore the intended command and
account before using the printed `relaunch` command. It skips this setup check.
ae can miss a path change between the final check and the tool opening the folder.
It cannot detect credentials that change in place.

**Location.** `--dir <path>` sets the origin. Use `--local`, `--copy` or
`--worktree` to override the recipe. Without a mode flag, a recipe with `worktree`
requires a Git working tree even with `--dir`. Outside Git, choose `--local` or `--copy`.
An explicit `--worktree` keeps the usual fallback to a full copy outside Git.
A recipe without `worktree` uses the normal [mode](#modes) unless you choose one.

**After launch.** Omit `--setup` to attach or resume. After a stop, run
`ae sketch --resume`. Resume and crash recovery use the recorded seats and clients
even if you delete the recipe or change admission. Approved profile successors
still apply. `ae reboot` refuses a setup session before archiving anything.

## `ae profiles`

```bash
ae profiles --for build
ae profiles --for judge --class reserved
ae profiles --for chore --session my-feature
ae profiles --for build --burn
ae profiles --for build --pair judge
ae profiles --for judge --session my-feature --against worker
```

Prints every profile your policy admits for a role, with the rules it passed, and every profile
it excludes, with all its reasons. The policy is the `[admission]`, `[roles]` and
`[session_data]` sections of the GLOBAL config (see
[Config](../getting-started/config.md#admission-roles-and-session_data-policy-as-data)).

[Automatic spawn](helpers.md#let-ae-choose-a-worker) shares admission checks and ranks candidates
independently. ae never reads this report back. Only the report takes `--burn`, `--pair` and
`--strong`. An explicit `--using` keeps its usual checks. Your written spend policy governs. The
command starts no harness, asks no vendor and writes nothing. The processes it may ask are tmux,
for the session of the calling pane when you name no `--session`, and with `--against` tmux and
`ps`, for the pane of that seat.

```
Profile advice: role=build class=ordinary session=aedev data=private
ae profiles gives advice. Only automatic spawn uses that advice to choose. An explicit --using keeps its current checks.
Quota not applied (ae quota shows it). A claimed or declared lab never gates rule 11.
Order: [roles] build, then other admitted profiles in [profiles] order.
candidate 1 sonnet56x tier=build client=claude model=claude-sonnet-5-6 effort=xhigh route=none lab=Anthropic (claimed)
  because roles=build; effort xhigh in efforts=; [roles] build #1
excluded fablex: roles= omits build; use=sparing: class ordinary is not reserved
excluded orflash: roles= omits build; hold: OpenRouter unfunded
excluded (no policy; prose governs): sol61x, mimo26pgo
note: [roles] build names no profile 'spark13m'
```

Every configured profile appears once, and so does every `profile@client` pair `[client_pairs]`
approves, configured clients in `[clients]` order first. An approval whose profile or client no row
configures does not resolve. A profile without an `[admission]` row, and its pairs, land on the one
`no policy` line. These checks come first, and the first that fails is the only reason: the profile
does not resolve to one known harness, a project config redefines it, or its row cannot be read.
After them every failing rule is listed, in this order: `roles=`, `use=explicit`, the effort lists,
`use=sparing` (needs `--class reserved` or its own scope's USE IT), `data=private`, `sessions=`, `clients=`, holds, and a
`model=` that contradicts the command. An effort, client or session ae does not know never passes a
limit on it, and an operand an expansion could turn into a flag leaves model, effort and route
unknown. Rules run before the order: a place in `[roles]` admits nobody.

At most 32 notes are printed, and one more line then says that others are not shown.

A `lab` is `(claimed)` by the model catalog or `(declared)` by your row. Neither proves which
provider served a seat, so neither satisfies a cross-provider review.

### Quota in the advice

The example above is a session with quota off: no quota is read, and a candidate can only be
withheld by a vendor block. Quota is on unless the session's own pin, or `[workspace] quota` in
the config it recorded, says off. Then the advice judges each candidate over the readings ae
already stored:

```
Quota: stored readings at 2026-11-30T05:00:00Z; no vendor is asked; a pane's usage-limit line is not read. A claimed or declared lab never gates rule 11.
Order: [roles] build, then other admitted profiles in [profiles] order. Moved by USE IT.
candidate 1 opus56h tier=top client=claude model=claude-opus-5-6 effort=high route=none lab=Anthropic (claimed)
  because roles=build; use=sparing lifted by USE IT (weekly_all 45%, resets in 12h); [roles] build #2
  quota claude ~/.claude: weekly_all 7d 45% (fresh 4m, resets in 12h, pace <0.6%/h); session 5h 20% (fresh 4m, resets in 1h, pace <5.0%/h)
  USE IT: weekly_all 45%, resets in 12h; moved from place 2
excluded fable52h: parked: weekly_scoped Fable 96% (7d, fresh 4m, resets in 1d 19h)
```

The account is the one the candidate's own command resolves to, a pair's is its override account. A
window that names a model counts only when the command states that model. One ae cannot place
says `may bind`. The percentage is the vendor's, and `judged` follows where resets in hand or
credits change it: every threshold reads the judged one. WEEKLY means exactly seven days. A
reading is fresh for 15 minutes.

| Words | When | Effect |
|---|---|---|
| `vendor block <stem>` | a block stands on its scope; the human runs the named `ae quota clear` | excluded, also with quota off |
| `spend cap reached` | the account's newest claim says so, fresh and not denied at the same instant | excluded |
| `exhausted <window>` | a fresh window of any length at 100, with no equal or newer healthy reading | excluded |
| `parked: <window>` | a fresh WEEKLY at 95 or more | excluded |
| `stale <window>`, `spend cap seen … ago` | the same numbers, but not fresh | stays: `ae quota` refreshes it |
| `exception BURN` | `--burn`, complete evidence, and every parking window resets in more than 15 minutes and at most 2 hours | stays in its place until 15 minutes before the earliest reset. Without the flag the exclusion names that time when nothing else is missing |
| `exception CREDITS`, `credits unlimited` | complete evidence and a fresh, undisputed claim of usable credits | stays in its place, with the standing rule for credits |
| `80% step` | a fresh WEEKLY from 80 to below 95 | a note |
| `exception NEAR RESET` | every stepping window resets within 12 hours, and the pace test holds | replaces the step note |
| `PACE forecast` | the pace reaches 100 before the reset | a note, never a stop |
| `USE IT` | every WEEKLY is fresh and at most 50 within 36 hours of its reset, or at most 70 within 12, and the pace test holds | moves first, and lifts its own `use=sparing` and no other rule |
| `SPREAD` | candidates on different accounts with one known harness, model and effort | the one with the higher lowest `(100 - judged) / hours left` first, inside the listed and inside the unlisted part |
| `quota incomplete (<why>)` | some evidence is missing | nothing is lifted or moved |
| `quota unknown (<why>)` | no fresh reading | usable, no reason to spend faster |

`--burn` says that queued useful work exists. ae cannot see that, and it remembers no burn: past
the reset the reading is unknown. Evidence is complete when every window that can bind the
candidate has one newest reading, fresh and not disputed, and no source failed or was cut. What one
source states twice at one second counts like two sources that disagree, whatever came first. The
pace test needs a known pace on each of those windows that lasts to its reset, so a scope on
credits, whose pace is `-`, never passes it. Only SPREAD and USE IT move a candidate, and its line
and the `Order:` line name the rule.

ae asks Antigravity from another process and keeps no answer, so an `agy` candidate is always
`quota unknown (ae quota shows it, this command cannot)`. A GitHub Copilot plan is shown by
`ae quota` and judged by no rule here.

`--class` defaults to `ordinary`, and `--burn` takes no value. `--session` names the session the seat would join. Without it,
inside tmux, the session of the calling pane counts when its recorded tmux server proves it; in a
bare terminal no session is known, whatever the directory. With a session, ae reads the config
files that session recorded and its project files; without one, the files `ae quota` reads.

Exit 0 also when no candidate is left (`no candidate for build`). Exit 2 is a usage error: no
`--for`, an unknown argument, a value outside its grammar, or a role no `[admission]` row and no
`[roles]` key names (the refusal lists the known roles), also for `--pair`, `--strong` without
`--pair`, `--against` with `--pair`, or `--against` where no session is known. Exit 1 is a config
ae cannot read, a seat `--against` names that the session does not have exactly once, or a
session whose record does not prove the name: it is not the sessions directory's own child, or its
`session`, `config`, `origin` or `local_config` row is missing where required, written twice, or a
relative path. A recorded overlay that is gone is exit 1 too, while a project without an
`.ae/config` adds nothing.

### Pairs

`--pair <role>` prints the same report for a second role, over the same readings, and then the
pairs: a candidate of `--for` drives and one of `--pair` navigates. Both reports stay exactly what
each prints alone.

```
Pairs: build with judge as navigator, in report order; each is a suggestion and no gate.
pair sonnet56x + sol61x tier=build lab=Anthropic/OpenAI; gate needs pane confirmation
no pair, tiers differ: 2 (sonnet56x + sol62h, opus56x + sol61x)
no pair, navigator effort must be high, xhigh or max; ultra does not count: 1 (opus56x + sol62u)
```

A pair needs one tier that both rows declare, two known labs that differ, and a navigator effort of
`high`, `xhigh` or `max`. `--class bounded` waives the effort. A lab is known when the model catalog
claims one, when you declare one of the catalog's labs in any spelling of case, or when both name
the same one. Two different ones conflict. An ambiguous claim, and a claim beside a declared word
that is no lab of the catalog, stay unknown. A candidate a report withholds never pairs, and none
navigates its own work.

Pairs follow the places of the driver and then of the navigator. At most 32 print, and one line
counts the rest. Every other combination is counted under the first test it fails, in the order
tier, lab, effort, with at most 8 examples.

`--strong` also lets a candidate of `[roles] strong_driver` pair with one of `[roles] strong_nav`
across tiers, both of which must be declared. The line names both places, and the effort counts at
every class. A `profile@client` candidate has the place of its profile. An absent or unusable list
applies to nothing and says so.

Neither a claim nor a declaration proves which provider served a seat, so a pair is a suggestion:
confirm the reviewer's pane before it counts as a gate.

### Against a producer

`--against <seat>` reads which model a seat of the session runs now, and excludes every candidate
whose claimed or declared lab is the producer's. One line under the header says what it proved:

```
Rule 11: producer worker runs gpt-6.2-sol, lab OpenAI, read from its pane now; a claimed or declared lab equal to it is excluded. Gate needs pane confirmation.
excluded sol61x: rule 11: lab OpenAI (claimed) equals the producer's
```

Each source counts on its own: a claim equal to the producer's lab excludes, also when the
declaration names another lab, and the other way round. Every candidate that stays says
`rule 11: gate needs pane confirmation`, because neither source proves what serves it.

ae reads the seat's record, the tmux server, the one pane stamped for the seat and the process
table, captures the pane, and reads all of them again backwards, so the server answers after every
other live read and the record is read last. Both ends must agree: the same session and its id, the
same server, pane and process, the same launch, and a foreground that names the recorded harness. A
shell or any other word in the foreground proves nothing, whatever runs behind it or stands in the
frame. Claude's native install is named by its release (`2.1.280`), so there such a word counts too,
and the process tree must show Claude and nothing else. Only Codex and Claude Code draw a model name
ae can attribute to a lab. A name that two seat rows carry, or that a repeated seat row may carry, is
refused like an absent one, whatever the order of the rows.

Anything else leaves the report as it is, with one line:

```
Rule 11: producer lab unproven (its pane is not proven alive); nothing is marked safe
```

A stored model is never used: it has no time. The name attributes a lab by the harness's own
convention, and a backend that its config reroutes is invisible here, so the line never says which
provider served the work.

### The profile picture

```bash
ae profiles picture
ae profiles picture --for build
```

Shows every profile of the GLOBAL `[profiles]` section, in its order, with what ae knows about it:
the configured model, effort and client, the list price and limits of the shipped model catalog,
and your own `[profile_notes]` rows (see
[Config](../getting-started/config.md#profile_notes-your-own-words-about-a-profile)). It needs no
`[admission]` row: a config with profiles alone already has a picture. The client is the
`[clients]` row the launch word names, so a bare harness word shows `client unknown`.

With this global config:

```toml
[profiles]
opus56x = "claude --permission-mode bypassPermissions --model claude-opus-5-6 --effort xhigh"
opus56h = "claude --permission-mode bypassPermissions --model claude-opus-5-6 --effort high"
sol = "codex -m gpt-6.2-sol -c model_reasoning_effort=high"
[profile_notes]
opus56x = good=design,judge avoid=build,chore cost="subscription" speed="slow" checked=2026-11-30 note="strong on lifecycle work"
opus56h = like=opus56x avoid=chore
sol = good=build checked=2026-13-01
gone = good=build
```

`ae profiles picture --for build` prints:

```
Profile picture: role=build. Advice only: no launch, spawn, reseat or config reads it.
Catalog snapshot 2026-12-27 gives list price and limits; manual rows come from the global [profile_notes].
Sources: models.dev off (the global [workspace] profile_sources does not name it)
Role build is not declared: no [roles] key and no usable [admission] roles= names it.
opus56x  claude-opus-5-6 xhigh  client unknown
  avoid for build (manual)
  good for: design, judge (manual, checked 2026-11-30: "strong on lifecycle work")
  avoid for: build, chore (manual, checked 2026-11-30)
  list price $4 in / $20 out per 1M (anthropic/claude-opus-5-6); limit 1000000 ctx / unknown in / 128000 out
  cost: "subscription" (manual); speed: "slow" (manual)
opus56h  claude-opus-5-6 high  client unknown
  good for: design, judge (manual via like=opus56x, checked 2026-11-30: "strong on lifecycle work")
  avoid for: chore (manual, undated)
  list price $4 in / $20 out per 1M (anthropic/claude-opus-5-6); limit 1000000 ctx / unknown in / 128000 out
  cost: "subscription" (manual via like=opus56x, checked 2026-11-30); speed: "slow" (manual via like=opus56x, checked 2026-11-30)
sol  gpt-6.2-sol high  client unknown
  good for: no statement
  list price $2 in / $10 out per 1M (openai/gpt-6.2-sol); limit 1050000 ctx / 922000 in / 128000 out
  speed: no source
note: [profile_notes] sol (line 8): checked= takes a YYYY-MM-DD date, not "2026-13-01"
note: [profile_notes] gone (line 9) names no profile in [profiles]
```

A route word such as `opencode-go/deepseek-v4.1-flash#max` shows `route price … (route
opencode-go/deepseek-v4.1-flash)` when its canonical has no native row.

It is **advice only**, and offline. It reads the selected global config file, the compiled catalog
and, for a source you named, the evidence store, nothing else: no project config, session, calling
pane, tmux server or vendor. It starts no process and writes nothing, and no launch, spawn, reseat, admission or rule 11 decision
reads it.

- **Statements.** Only your `good=` and `avoid=` make a statement; with neither, the line says
  `good for: no statement`. `[admission]`, `[roles]`, the catalog and a measurement add none.
- **Catalog.** The model joins the catalog by its exact id; a bare id never matches a longer one.
  A `--provider` names that provider's row only. A routed word (`opencode-go/x#high`) shows the
  native list price and limits of its canonical row, or the route row's own (`route price`) when
  the canonical has no native row; both facts always come from one row. An Agy slug drops its
  effort suffix once to join (`gemini-4-argon-high` joins `gemini-4-argon`). Several matching rows
  show `ambiguous`, no row shows `price unknown`, and a field the catalog does not list is
  `unknown`, apart from a listed zero.
- **`--for <role>`** annotates and filters nothing: the profile order stays, and a profile whose
  manual `avoid=` names the role leads with `avoid for <role> (manual)`. A role that no `[roles]` key
  and no usable `[admission]` row declares gets one warning line; a `[profile_notes]` row declares
  no role.
- **Notes.** Every void `[profile_notes]` row gets one `note:` line with its reason, and so does a
  row whose profile is not configured. The line names the key, clipped to 64 characters, and its
  config line. An inherited field shows its base and the base's date, cost, speed and note included.
- **Measurements.** With `profile_sources = models.dev` the `Sources:` line says when the last
  result was fetched (`stale` past 72 h) and each profile shows the stored cells of its exact model
  and effort, or `models.dev: unmatched` with the reason. A routed profile uses its canonical pair.
- **Terminal safety.** Every control, bidi, separator and invisible format character of a config,
  catalog or vendor text prints as a visible `\u{…}` escape, on stdout and stderr, so one value stays one line.

Exit 0 also for a missing or empty global config (`no configured profiles`), which the command never
creates. Exit 1 is a global config that cannot be read, or an invalid one (a profile keyed twice),
with no partial picture. Exit 2 is a usage error, printed before any file is read: an unknown
argument, `--for` without a value, given twice or with no role word. `ae profiles picture --help`
prints the usage and exits 0 even when the config is broken.

### The profile refresh

```bash
ae profiles refresh
ae profiles refresh models.dev
```

Asks models.dev for its benchmark rows and stores them for the picture, in
`<state root>/evidence/models.dev.json`. It is off until the GLOBAL config opts in (see
[Config](../getting-started/config.md#workspace)):

```toml
[workspace]
profile_sources = models.dev
```

A profile then shows one line per stored cell, value and conditions as the source wrote them:

```
  Caliper-P2 7.1 [subset-amber]  17.250 accuracy  [no fallback; harness fixture harness]  models.dev <- evidence.example/records/p2 2026-10-15
```

- **When.** The next request is 24 h after a 200 or a valid 304 and at least 6 h after a failure,
  after a 429 as long as it asks for, 48 h at most. There is no force flag.
- **The bound.** At most four attempts are charged in any 24 h per state root, by the machine's
  clock. An attempt is reserved on disk first, which is what is counted, and its request enters the
  client within 40 s of that or is not sent (`not sent: …`). A pathological TLS handshake stall may
  extend the time until it starts beyond 60 s. A spent attempt counts, also when its process died. A
  clock set forward or a deleted store is outside the bound.
- **What is sent.** One `https` GET without a credential, an account or a project fact.
- **What is kept.** A row needs a name, a number (a plain decimal in quotes counts too) and an
  `https` citation; its date is a day or a month. Up to 5 % malformed rows are dropped, more refuse
  the whole body. Rows of Artificial Analysis origin are never stored. A failed attempt keeps the
  last result.
- **The numbers** are quoted from the pages they cite. ae neither rescales nor ranks them.

A source or store failure is one line on stdout with exit 0: `not due until …`, `throttled; …`,
`refused: …`. Exit 1 is a global config that cannot be read, exit 2 a usage error printed before any
file is read. A record that ae refuses is never replaced: move it away yourself.

## `ae quota`

Shows each configured account's locally cached subscription-quota windows. Every `[profiles]` entry
is read, and so is every `[clients]` row on its own: an account no profile names is still an account
whose headroom decides whether to launch a seat against it, and its `manual_resets` declaration is
still a declaration. A client one or more profiles already name is one scope, not two — its PROFILES
cell lists them, while a scope no profile names spells that cell `-`. Scopes are joined on PROVEN
identity only — one canonical vendor source is one account, whatever labels reach it. A discovery
that resolved NO source is never joined to another, because failing to resolve is not evidence of
being the same account, and two refusals shown as one would assert what ae cannot observe; they
render as separate rows, each stating its own refusal. A tool with no local quota source, such as
`agy`, can never prove one, so each of its profiles is its own scope, until one live agy call
answers for several on the same HOME (below) and they share that one scope; Grok's source is the one debug
log under the default home, so its profiles and clients share one scope. The same holds for a
retained Codex rollout whose recorded config home did not resolve: two seats that failed for the
same reason are two failures that read alike, not one account, so each keeps its own row and its own
rollout. The settings quota dialog groups by the same rule, so the two surfaces never disagree about
whether something is one account. On a short client the dialog folds calm windows first and admits the dropped count in one inert
row; low, critical, stale and unreadable rows never fold. Only a client too small for the table
that remains refuses — and every refusal is told on the invoking client.

A scope whose client reports its own plan shows it beside the scope, as `plan: claude max 20x`
followed by the age of that report (`(reported 44m ago)`, or `(reported)` when the report
carries no usable stamp). Claude Code's `.claude.json` supplies it: ae reads only
`oauthAccount.organizationType`, `organizationRateLimitTier`, `userRateLimitTier` and `seatTier`,
each accepted only as a plain bounded token, and `profileFetchedAt`, accepted only as a positive
integral JSON millisecond count that dates the report, and shows the organization, seat and user
tiers beside the plan when they disagree (`claude team (org max 20x, seat team_tier_1,
user max 5x)`). A field it cannot read is dropped, and a file it cannot read at all, or one too
large to read whole, names no plan. The label is the vendor's own billing name: it is never a
capacity, a bucket size or a safe pace, so `EFFECTIVE` and `PACE` still decide, and no plan
changes a level, an advisory or an auto reseat. The other tools keep their own plan words in
their bucket qualifier (`codex (pro)`, grok's and Muse's tiers).

A `manual_resets` declaration belongs to its `[clients]` label, so only that label's OWN scope may
spend it, and only when that scope proved a source. A profile that reaches the same label under a
different HOME is a different account and never receives a count declared elsewhere. When the
label's own scope proved nothing, no scope claims the count and every one shows its raw windows,
because a declared reset increases apparent headroom and every ambiguity resolves toward less of it.
Either way the row says what happened. Both the public command and session helper use Codex
conversation ids recorded across the local ae fleet:

```bash
ae quota
~/.ae/sessions/my-feature/quota
```

Rows preserve canonical tool, config home, vendor bucket, actual window and reset time even when
their display labels wrap. Several Codex rollouts of one home often tell the same window. The table
shows one row for it: the newest trusted reading of the rollouts it shows, its age and the seat that
holds it. A clock-skewed reading is the row only when no trusted one tells the window. Of two equally
trusted readings at the same moment the higher percentage wins. Another home, another reset time or a missing reset time stays its own row.
What any of those rollouts says about credits or a spend cap counts for the row. `--json` keeps each
single reading, and so does every choice that ae makes from quota.
Scopes are keyed by tool and canonical vendor source path, so client
labels whose quota files resolve through the same symlink are grouped together while distinct
Claude caches stay separate even when their conversation stores coincide. A client-selected scope
lists its distinct client labels; a raw profile keeps the shortened home label.

Quota resolves each configured command through the same client expansion and environment rules as
the launcher. Claude Code reads `<effective HOME>/.claude.json` when `CLAUDE_CONFIG_DIR` is absent
and `<CLAUDE_CONFIG_DIR>/.claude.json` when it is explicit. Codex reads at most the final 256 KiB of
the rollout named by each fleet session's ae-recorded harness id below that seat's recorded config
home. Legacy session metadata without a recorded home uses the profile's configured source. Lookup
starts with the UUIDv7 UTC day and its two neighbouring local-clock days.
When you edit a Codex message, ae also checks later days for the newest rollout segment of the same conversation.
Exact rollout files are
ordered by mtime before their tails are read so the bounded budget reaches recent activity first;
mtime never supplies the displayed observation age. Its owner is labelled `<session>:<seat>`, and
a retained rollout remains attached to its recorded profile and source rather than being relabelled
when that profile's configured client changes.

Resolution knows the operator's `HOME`, but does not inspect arbitrary pane variables. A configured
home that depends on another variable is reported `unknown` with that variable named in the hint.

### Effective headroom: `EFFECTIVE`, `RESETS-IN-HAND` and `CREDITS`

`USED` is the vendor's own window percentage. It answers how much of one window is gone, which is
not the same question as how much headroom the subscription has. Two facts move that answer, and
ae uses only the ones it was told or was given:

- **Declared manual resets.** ae has no local vendor source for banked resets. Set an undated count
  from `0` to `9`, as in `codex = codex manual_resets=1`, or declare up to nine expiry times:
  `codex = codex manual_resets=2026-12-01T23:22+01:00,2026-12-12T23:17+01:00`.
  Use a comma between dates and include a UTC offset on every date. Whole minutes and seconds
  are supported. An unusable value leaves the rows usable and adds one note with the reason.
  Dates count only while they are in the future. If labels share one proven scope, the smallest
  active count wins. At equal counts, ae prefers a dated declaration, then the earliest expiry list.
  List one timestamp per reset. Resets at the same instant count separately and share one notice.
  `RESETS-IN-HAND` shows the count and the time to the next expiry once per scope.
  Edit the declaration after each use. Only an expiry or a config edit reduces the declared count.
  A used reset is visible in the table but not attributed — measured on Codex, a manual reset starts
  a FRESH window rather than zeroing the current one, so `USED` collapses and `RESETS` jumps forward
  by about a whole window in the same observation, which is also what an ordinary window roll looks
  like. Only a POSITIVE count derives extra capacity; `0` is a supported declaration that derives
  none and simply states that the raw window is the whole story.
- **Reported credits.** Codex rollouts carry `credits` and `spend_control_reached`. `CREDITS` shows
  the balance literal, `unlimited`, `none`, `available` when credits exist in an amount ae cannot
  state exactly, or `spend-cap`, and `-` when the client reports nothing. A balance literal that
  is a plain non-negative decimal reads normalized — trailing fractional zeros dropped, then a bare
  trailing dot (`62500.0000000000` reads `62500`, `12.50` reads `12.5`) — never rounded or clipped;
  a literal longer than 9 characters after that, or not a plain decimal, reads `available`.

For a dated reset, the quota report advises spending a scope harder when its next expiry is before
both the vendor's weekly reset and the current weekly window's projected exhaustion at the raw
rate. With no measured rate, it uses the weekly reset. The advice is for planning. Within 48 hours
of expiry, the watchdog journals a `resetexpiry` notice for the session lead and sends it through
the guarded lead notice path. It journals the full text before sending, at most once per session,
proven scope and UTC instant. If delivery fails after that point, the journal retains the notice.

Account facts are read FIELD by FIELD, each with the stamp of the record that last usably reported
it. A record moves only the fields it actually asserts, and only when it names its own bucket and
stamps itself: an absent, null or malformed field neither overwrites the held value nor refreshes
its age, so a proven spend cap is lifted only by a record that explicitly reports it false. One
merge applies that rule everywhere — between two records of one read, between two rollouts of one
scope, and between two cycles of the watchdog — so a later reading can never replace an account
wholesale. Every ambiguity resolves toward LESS apparent headroom, because overstating headroom is
what sends work to a client that is already capped. Age alone therefore never lifts a spend cap,
while a usable-credit claim — unlimited credits, a balance above zero, or credits available in an
unstated amount; the one fact that ADDS headroom — relieves a window only when it was reported no
earlier than that window's own observation. A claim ae will not use is still shown
in `CREDITS`, with a note under the table saying the claim was ignored; every other rule still
decides the cells, so a declared reset or a cap may well be what `EFFECTIVE` shows.

A held cap is not a durable ledger. It stands until a record explicitly reports it lifted, but it
lives only as long as the evidence ae holds: a scope whose bounded tail no longer carries the record,
and a watchdog that restarts with no carried state, both start again from what the client reports
now. What ae holds is retained evidence, not a current assertion by the vendor.

`EFFECTIVE` is the percentage ae judges by, and it is `-` whenever nothing was declared or reported.
With `n` declared resets the same usage is spread over `1 + n` windows, so the cell reads
`47.5% x1` for a 95% window with one reset in hand. Unlimited credits read `0%`, because the window
does not bind. A usable credit balance reads the window's own percentage with a `cr` mark
(`96% cr`), because the window binds no threshold while credits carry it. A reached spend cap reads `100%` and outranks every declared reset: no window reset
frees it. The watchdog advisory and the delegation guidance read this percentage, not `USED`.

### Pace: `PACE`

`PACE` says how fast a window is filling and whether it empties before it resets: `2.4%/h ~2h10m!`
is 2.4 judged percentage points per hour, empty in about 2 h 10 min, and `!` means that is before
`RESETS`. That is a forecast, never a stop: it steers new work (lower effort, an account with more
`EFFECTIVE` headroom), and only an exhausted, blocked or spend-capped window or a vendor usage
limit removes a scope now. `<2.0%/h` is a bound: the window moved less than 2 points over the span,
too little to state a rate or an ETA. `unknown` is a trusted row whose history is too short.
Maturity is a third of the legacy lookback (a fifth of the window, clamped to
30 min through 12 h), even when stored history extends the measured span.
`-` is no verdict, and
means one of: the row is not trusted (`unknown`, expired or clock-skewed; a `stale` row up to an
hour old IS trusted), no reusable local history (agy) or no quota (opencode, muse, gemini, or a
grok whose log holds no usable window), the account
is unlimited or spend-capped, or the window runs on a credit balance, another row of the same window is newer or higher (the cell sits
only beside the USED it was computed from), or that newest row is in
a rollout the table does not show.

Both ends of the span are judged under the CURRENT policy, so `manual_resets = n` spreads the
usage over `1 + n` windows exactly as `EFFECTIVE` does and the ETA is the time to exhaust ALL
declared capacity: `!` is then rare by design. Only the same window instance counts (a window
reset restarts the span). Codex rollout history comes from the same 256 KiB tail,
at most 32 spaced readings per window. With no stored history it retains the
12-hour lookback and half-point rounding rule.

Stored [quota history](https://github.com/clemens33/ae/blob/main/docs/quota-history.md) joins those rollout points and gives
Claude a PACE once enough samples exist. One matching stored point enables a
lookback of a fifth of the window, clamped to 30 minutes through seven days:
weekly history reaches 33 h 36 min, while its required maturity remains four
hours. The combined run restarts when a reset timestamp is more than 120 seconds
from the displayed endpoint's, or on a consecutive drop greater than two points,
with a small allowance for floating point roundoff.
Policy changes do not split it: both raw ends use the current policy. Its oldest
eligible point and exact displayed endpoint survive thinning to at most 32
points. That first stored point can therefore change a rollout's rate. Missing
or short history still says `unknown`; a burst can over-extrapolate a weekly
ETA, so read it as a trend, not a promise. The app holds stored evidence for up
to 60 seconds; quota decisions and current row trust do not use that cache.

At most three Codex rollout groups appear per scope, newest record observation first. A summary
line counts hidden rollouts and reports the oldest known record observation among parsed hidden
rows. Hidden unreadable rollouts are counted and make the summary `read-error`; if discovery or
reads exhaust the invocation budget, the summary instead carries `truncated` and reports rollouts
that could not be read. A hidden rollout can hold a newer reading of one window than the row, when
the shown rollouts are newer in another window only.

`fresh` means the vendor observation is at most 15 minutes old. Older unexpired observations are
`stale`; expired, missing, or clock-skewed observations are `unknown`. Unexpected file kinds,
oversized files, and malformed complete records are `read-error`. An invocation stops with
an explicit `truncated` summary after 4,096 filesystem entries, 16 MiB of reads, or two seconds. All
table lines are at most 200 columns: the sum of the per-column caps plus the two spaces between
each pair of columns. To fit `RESETS-IN-HAND`, the `PROFILES` column wraps at 24 characters.
The displayed age is when that vendor last wrote its own cache or rollout observation, not when ae
opened the menu or ran the command. Claude can therefore honestly remain stale while another
client scope observed more recently is fresh. The cache is refreshed by the CLIENT, and only
when a `/usage` fetch succeeds there — at most once every five minutes, and the client itself
serves it for at most an hour — so an unused config home can stay `unknown` while ae re-reads
its file on every invocation. Codex rollouts move on the seat's own API turns, so an idle seat
ages out the same way. When a Claude scope holds no usable window, the table names the manual
action in its STATUS cell and the dialog's status line names it too (`run /usage in a
claude session or feed ae from your statusline`, see below); the hint and the observation age are
derived per render and are never part of the scope identity, and no percentage is shown while the status
is `unknown`.
Cached Claude numbers become `unknown` when the file's current and cached account UUIDs disagree;
the UUIDs are neither retained nor displayed. A feed record keeps no account id, only a digest of it
and of the `.claude.json` path. Untrusted cache labels and terminal escape sequences
are reduced to printable table cells before widths or wrapping are calculated.

### Profile coverage: `ae quota --profiles`

Lists configured profiles in config order: client, command-spelled model/effort, observed
provider and model evidence, usage/pricing coverage, descriptive seat totals, and every window
of the profile's quota scope. `resolves` means syntax only; ae cannot determine spend-policy
eligibility. Levels are the existing dialog's first-sight levels; EFFECTIVE and PACE use the
same derivations as the quota table. This mode reads held local data without refreshing
Antigravity, Go, Copilot or Muse, and starts no process or network request.

Served-model IDs come from usage transcripts; drift-only meta observations are secondary and
labelled. Unknown IDs stay unknown. Conflicting known providers read `mixed`; a known provider
alongside unfamiliar IDs keeps that provider with partial evidence. Configured model pins and
client names never establish a served provider.

Seats include retained rosters and attributable retire records in this host's canonical
sessions directory, excluding archives and nested legacy layouts. Order follows last recorded
sign of life, with no liveness probe. Current-incarnation lifetime is elapsed time since the
seat's latest recorded launch, including idle/wait time. Retired lifetimes need an unambiguous
routed spawn/retire pair; missing evidence reads `unknown`. Tokens and API-equivalent list-price
spend describe seats, not task outcomes, subscription cash or recommendations. Codex reasoning
is included in output; Claude does not report reasoning separately.
The current-incarnation total adds retained seats' elapsed seconds (seat-seconds).

The scan admits at most 128 sessions and 256 seats, with 4096 files / 16 MiB for metadata
and journals. Quota observations retain their own bounded read allowance. Transcripts have a
separate 1 GiB allowance and existing per-seat caps: a seat either fits or is named as not read. Damaged, unattributed and skipped
records are named; incomplete totals are labelled partial. Missing usage never becomes zero.
No flags or positional arguments combine with `--profiles`; the session helper keeps its
existing table-only syntax.

### Vendor blocks: `ae quota clear <stem>`

A vendor refusal that no reset frees blocks the scope that saw it, fleet-wide. Two lines are
measured: Muse's `model failed: API error 402 … Billing verification failed` (kind `billing`) and
OpenCode's `Error: You have exceeded your monthly quota` for Copilot (kind `account`). OpenCode's
row counts only as the NEWEST transcript row: exactly five spaces and the measured sentence, then
only blank rows, the measured `<agent> · <model> · <n>ms` footer, blank rows and the composer. A
quote of the same words in tool output, at another indent or followed by a later row books nothing,
and neither does an unmeasured footer. The sidebar may follow the sentence only starting at the
column four past the composer rule row's length. Any other 4xx, 5xx or unknown text stays
unclassified.

The scope is the `[clients]` label, except for an `opencode` client. One `opencode` client often
serves several upstream providers (Copilot, OpenCode Go, the free Zen models), so a profile whose
`--model` or `-m` id is `provider/model` is in the scope of that provider: a Copilot block
(`github-copilot/gpt-6.1-sol`) refuses only the `github-copilot` profiles and the other providers of
the same client still spawn. A model id with no `/` is the client's own scope. The first sighting of
a scope writes one record: `<state root>/vendorblock/client-<label>.rec` for a client and
`provider-<provider>.rec` for a provider, so the `opencode/` Zen provider never meets a client
labelled `opencode`: `client-opencode` refuses the slash-free models and not Zen, `provider-opencode`
refuses Zen and not the slash-free models. The record names the client, the harness, the time, the
seat and the vendor's own words; a provider record adds a `provider` row. The seat shows `needs you
(billing)` or `needs you (account)` in `ae list`, rides the usage limit latch (attention `limit`,
journal action `limit` with the kind in its summary) and an auto reseat treats it like a usage
limit.

`ae quota` and every human `ae list` print a `blocked scopes` section, one line per blocked scope,
whether or not a seat sits on it: `blocked (billing since 2026-09-08T09:10:00Z)`, the reason, the
seat that saw it and `ae quota clear <stem>`. `spawn --using` and `--lead`, `--colead` and `--seat`
on a blocked scope (including a `profile@client` selection, which keeps the profile's own provider)
refuse before any seat or tmux effect and name the same command.

A reseat judges a profile by the same one scope. An auto reseat skips a candidate on a blocked
scope, and its record names the candidate with `[<stem> since <time>: <reason>] (vendor block)`; a
seat with no unblocked destination holds where it stands. `ae reseat --using` onto a blocked scope
refuses before anything is stopped, and the move checks again under the lifecycle lock (cause
`scope-blocked`, a hold that is tried again). A running seat on a newly blocked scope is not
stopped.

A suspected login expiry holds only its own seat, not its scope. Run `/login` in that seat's
pane, then send it one message. `ae quota clear` has nothing to clear for it.

Each session's own watchdog tells its own lead seat once per block on a scope the session can launch
on: a configured profile on its own client, an approved `profile@client` pair onto the same adapter,
or a seat's recorded client. The notice names the scope, the reason, the time and the human's clear
command. Its journal event (action `vendorblock-notice`, ref `<identity>#<slot>`), written once the
notice is delivered or submitted, is the receipt, so no later cycle, restart or resume repeats it; a cleared and reblocked scope is a new
notice. The orchestrator session's watchdog tells its main seat the same way. A session with no
running watchdog hears it on its next start. No watchdog sends to another session.

After you clear a block, a restarted watchdog leaves the scope free if the same refusal
still shows and the journal confirms the earlier block on that scope. A changed refusal
or a refusal on another account can block again. If the watchdog saw the refusal disappear,
even the same words can block again when they return.

Only the human's `ae quota clear <stem>` ends a block (`client-muse`, `provider-github-copilot`: the
record's file name without `.rec`). No later quiet pane, completed turn or auto reseat does, because
nothing measured proves the account works again. Run from an agent seat, or from any caller ae
cannot prove is not one (a malformed `TMUX`, a pane id without `TMUX`, `TMUX` without a pane id, a
pane tmux cannot read), it refuses with one line that names the human route, with or without `-y`.
Inside tmux the human's attached client asks `(y/n)` and its `y` runs the clear; outside tmux the
terminal asks `[y/N]`; with neither, the refusal names `-y`. The human's `-y` skips the question.
It removes that scope's record (whatever it holds, so a damaged file never strands the human) and
says `no block recorded for <stem>` or `unknown scope <word>` otherwise, both with a non-zero exit.
A record is hostile persisted state: a record that does not parse, sits at another scope's file,
names another client, harness or provider than its scope or stamps a future time blocks nothing.

### Machine-readable: `ae quota --json`

`ae quota --json` prints the table's rows as ONE JSON document and a newline, from the same single
observation (no extra vendor ask). Without the flag the table is unchanged byte for byte. The
flag may appear once; a repeat or any other word exits 2. The session helper `quota` stays a table.

The real output is one line; it is wrapped here:

```json
{"version":1,"now":1788858600,"scopes":[{"profiles":["fablex"],"scope":"claude · ~/.claude",
 "tool":"claude","plan":null,"rollout_owner":null,"credits":{"state":"unreported","balance":null},"summary":null,
 "windows":[{"bucket":"session","qualifier":null,"window_minutes":300,"used_percent":66,
  "effective_percent":66,"derivation":null,"pace":{"kind":"unknown"},"resets_at":1788868199,
  "observed_at":1788858413,"status":"fresh","reason":null}],"manual_resets":null}],"notes":[],
 "reset_expiry_advisories":[]}
```

Numbers are numbers and an absent fact is `null`; nothing is a display string where a number
exists. Fields are only ever added, under `version`. A new field is absent until its phase ships.

- `scopes`: one entry per client scope, and one per Codex rollout that ae shows (at most three per
  home), in the table's order. The table folds their equal windows into one row; the document does
  not. `scope` is the table's scope name (tool and identity,
  without the plan words the table appends), `tool` the client tool, `rollout_owner` the Codex
  rollout's `<session>:<seat>`.
- `plan` is `null` unless the client reports a plan for the scope's own account, else
  `{"label":"claude max 20x","reported_at":…}`: the words the table's scope cell shows after `plan:`
  and the epoch it was reported, where `reported_at` is `null` exactly when the table says only
  `reported` (no stamp, or one in the future). A name, never a capacity: no verdict reads it.
- `credits.state` is `unreported`, `unlimited`, `available`, `none` or `spend-cap` (the CREDITS
  cell). `balance` is the vendor's decimal literal, normalized as the `CREDITS` cell normalizes
  it, as a number token, with no float round trip, or `null` when ae holds no exact amount.
- `manual_resets` is the declaration from RESETS-IN-HAND, once per account even with several
  rollout groups. It is `null` on entries without a declaration to show. Otherwise, `count`
  is the active count at `now` and `expiry_times` lists future expiries as UTC Unix seconds in
  ascending order, including duplicates. `next_expiry` contains the first `expires_at` and its
  `remaining_secs` from `now`. With an undated count or no future expiry, `expiry_times` is `[]`
  and `next_expiry` is `null`.
- `summary` is non-`null` on the entry that stands for the table's `+N rollouts not shown` line:
  `hidden_rollouts`, `unreadable_rollouts`, `oldest_observed_at`, `not_read` and `status`. That
  entry has no `windows`.
- Each window is one reading. `window_minutes`, `used_percent`, `effective_percent` and
  `resets_at` are `null` exactly where the table prints `-` for an untrustworthy row (anything
  but `fresh` or `stale`); `bucket` is `null` on a placeholder row. `observed_at` is `null` when
  the stamp is in the future.
- `effective_percent` is the percentage ae judges by whenever the window states a usage figure,
  unrounded. It reads the credits and the spend cap of its own rollout alone, where the table's row
  reads those of every shown rollout of the home, so the two can differ. The table's EFFECTIVE cell
  rounds to one decimal, so a window at 89.96 reads `90%` there and `89.96` here, which is the figure a threshold classifies. On a scope with
  nothing declared or reported it equals `used_percent` and `derivation` is `null`, where the
  cell shows `-`; otherwise `derivation` is `"xN"` (N declared resets), `"unlimited"`,
  `"credits"` (a usable balance carries the window) or `"spend-cap"`.
- `pace` is `null` where the PACE cell is `-`, else `{"kind":"unknown"}`,
  `{"kind":"bound","per_h":…}` or `{"kind":"rate","per_h":…,"eta_secs":…,"before_reset":…}`,
  rounded exactly as the cell rounds them.
- `status` is the STATUS word; `reason` is the hint the table prints beside it, or `null`.
- `notes` is the table's footer notes, each once.
- `reset_expiry_advisories` lists the table's banked-reset advisories as objects with `scope`
  and `expires_at` (UTC Unix seconds). An advisory names the account even when its windows come
  from several rollouts. If no advisory is due, the list is `[]`.

### Feed Claude quota from your statusline

Claude Code (2.1.80 and later) pipes a JSON payload to its `statusLine` command on every
update, and that payload carries the account's five-hour and seven-day windows. One line in your
statusline script hands it to ae, so the Claude rows stay fresh while you work instead of waiting
for a `/usage`. For a script that already read stdin into `input`:

```sh
printf '%s' "$input" | ae _quota-feed     # bash, zsh
```

```fish
printf '%s' $input | ae _quota-feed       # fish
```

A script that has not read stdin yet starts with `input=$(cat)` (fish: `set input (cat | string collect)`).

Each login keys its own record by the Claude config home of the claude running the statusline:
`CLAUDE_CONFIG_DIR` when that claude has one — a client with `config_home=` sets it, and the
statusline inherits it, so a `cc-work` login needs nothing extra — else the default account behind
`~/.claude.json`. Put the line in the statusline each login's own `settings.json` names.

`ae _quota-feed` drains stdin and discards payloads larger than 64 KiB. It writes nothing to
stdout or stderr and always exits 0, even with a broken install. It keeps one record per config
home in `~/.ae/quota-feed/` (files 0600, directory 0700). It never writes to the vendor's files.

An idle Claude window can redraw old numbers long after another session has seen newer ones.
To distinguish a redraw from an answer, ae remembers the highest API time
(`cost.total_api_duration_ms`) for each of the 16 most recent sessions. It stores only a hash
of each `session_id`. An unchanged clock leaves the record and its age alone.

When the clock advances, ae subtracts the increase in whole seconds from the receive time
to estimate when the answer started. For each window, an answer that started at or after the
held reading replaces it, even if usage fell or the reset changed. Equal numbers refresh the
time too. An earlier answer can only raise usage for the same reset. The same restriction
applies to an unknown session, a clock that went backwards or a missing ID or clock.

Each window keeps its own receive time if the payload omits it or gives invalid numbers.
At reset, ae drops that window. It ignores incoming windows that have already expired.
If the system clock is set back, a reading at least five minutes in the future cannot block
a new one.

A record carries an account mark only when `.claude.json` names an account: a digest of that
file's path under the resolved home and of the account id. A file that is missing, malformed, too
large or itself a link names none. A read error still shows beside an unmarked reading. ae shows a
marked record only while the file names its account, and an unmarked one, as from before the
upgrade, only while the file names none.

A changed login takes over live windows only with an advanced session clock, so a new session
there only records its clock. The takeover drops every held window, also one that the answer
lacks.

For `session` and `weekly_all`, ae uses the newer reading from the feed or the `/usage`
cache. A tie keeps the cache. For a feed reading, `OBSERVED` shows when ae received that window.
`EFFECTIVE`, `PACE`, the watchdog advisory and checkpoint ask, the dialog and the app's
Quota tab use the same reading.

The feed has these limits.

- A new or forgotten idle session can raise a reading once. A seventeenth session displaces
  the oldest. Answers in the same second can arrive out of order.
- Writers wait up to 200 ms for the login's lock, then silently drop the payload. If the
  session goes idle, its next redraw can supply that old reading once.
- If two accounts remain active in one config home after a switch, both can supply readings.
  The payload names no account. ae takes the one that `.claude.json` names on receipt, so a late
  answer of the old account can count for the new one.
- A record with a live window and another mark, as after the upgrade or a change of account, stays
  hidden until an answer takes it over. That answer needs a session ae already holds and a clock
  above the value held for it, so a clock that went backwards must first pass it. The first payload
  of a session whose ID ae does not currently hold, or one without an ID or a clock, cannot. After
  every held window resets, an answer starts afresh.
- A `.claude.json` that links to the file of another home shares its record, but its answers carry
  no mark. A reader that names the account hides them, and an unmarked answer that takes the record
  over drops the marked windows.
- If an upgrade leaves an older watchdog running, restart it to read the new record format.
- API-key, Bedrock and Vertex sessions supply no windows. Only `/usage` supplies model-specific
  windows such as `weekly_scoped Fable`.

Grok Build reports its weekly credit window in its own debug log, `~/.grok/logs/unified.jsonl`
(the record `billing: fetched credits config`). ae reads only the last 512 KiB of that file and
shows its newest such record (the later line on a tied timestamp) as one `credits` row: the used
percentage, the reset time and the age of the observation. Grok writes that record only while its
TUI runs, so an idle Grok's observation keeps aging: the row turns `stale` and the watchdog stops
judging it once it is more than an hour old.

The log is shared with everything Grok writes, so most lines are not evidence. A malformed,
non-UTF-8 or oversized (over 64 KiB) line, a line with no readable timestamp, and the first line
of the tail when the cap cut it are skipped, as is an unfinished last line; none of them blinds
the scope or hides an older complete record. What the newest valid record says decides the row,
never an older one: with no such record at all, or with a newest record that has no usable
percentage or period end, the row reads `unsupported` (below). A usable percentage and end but an
unusable start, or a period outside one hour to 31 days, is `unknown` with no numbers, and so is a
record dated five or more minutes ahead of the clock. The subscription tier shows only when it is
a short label of letters, digits, spaces and `_ . + -`, and the log's `onDemandEnabled` flag adds
a note that a full window may not block work. A symlinked or non-regular log is `read-error`. The
watchdog advisory reaches the lead pair as for any other client, but a Grok seat gets no
checkpoint ask and no throttle line, because its config home is not recorded.

Antigravity, Muse Code (except with the opt-in Muse call, below), OpenCode (except OpenCode Go,
below), the legacy Gemini CLI adapter (superseded by agy), and a Grok with no readable window, have no verified reusable local
subscription quota source. They render `unsupported` with an operator hint
rather than treating token or cost history as quota. For an agy profile whose command keeps the
caller's HOME, it asks agy once per run under that HOME: `agy --version` (3 s), then on 1.1.11+ `agy
-p /quota --output-format json` (8 s). One answer fills every such profile, every row is judged when
it returns, and a refusal reads `unsupported`, `truncated` or `read-error`, never vendor bytes.
Beyond that call and the opt-in OpenCode Go and Muse calls below it makes no network request, reads no
credentials, invokes neither tmux nor another vendor process, and writes no state; the watchdog never makes it, so agy raises no advisory
(a known gap). The settings quota dialog, tmux and `ae app` alike, makes the same call when it
opens: `ae app` holds the answer for 300 s, so its 5 s refresh does not ask again, while the tmux
dialog asks on every open. Either waits for the call (about 7 s measured; up to 11 s, and in the app
the reader that also refreshes the fleet waits with it), and names a failed answer
(deadline, agy older than 1.1.11, no usable answer, or agy not on PATH) instead of `unsupported`.

An `opencode-go/<model>` profile shows the Go subscription's `rolling`, `weekly` and `monthly`
windows once the global `[workspace] opencode_go_key_file` names a `0600` key file
([Config](../getting-started/config.md#opencode-go-quota)). `ae quota` refreshes the shared cache
`quota/opencode-go.json` inline at most once per 300 s across the fleet, and never with `quota =
off`; the watchdog refreshes it on a background thread; every other reader reads the cache only.

An OpenCode `github-copilot/<model>` profile shows the premium-request allowance once the
global `[workspace] copilot_token_file` names a private token file
([Config](../getting-started/config.md#github-copilot-quota)). `ae quota` refreshes
`quota/github-copilot.json` inline at most once per 300 s across the fleet, failures included;
`quota = off` prevents fetches. The group also appears without matching profiles. Copilot is
display-only: settings dialogs read the cache and show its age and refresh instruction;
the watchdog, advisories, automatic reseating and effort decisions do not use it.
Other OpenCode profiles, OpenRouter included, stay `unsupported`.

A Muse profile shows the account's `window` and `weekly` allowance once the global
`[workspace] muse_quota = on` opts in
([Config](../getting-started/config.md#muse-quota)). Muse reports its allowance only in the
usage record of a model call, so `ae quota` asks with one fixed `muse exec` (about 32K input
tokens, 90 s deadline) and holds the answer, failures included, for 30 minutes in
`quota/muse.json` across the fleet; a held answer keeps the vendor's own age. It asks only from
this command, never with `quota = off`, never when `muse` is not on `PATH`, and never when the
state root cannot keep the answer. The settings quota dialogs read the held answer only and name
an unasked one; the watchdog, advisories and auto reseat neither ask nor read it, so Muse raises
no advisory (a known gap, as for agy). A call that was paid but could not be recorded is shown
once with a note and paid again next time. A failed call names how it ended beside `muse exec gave
no usable answer`: `exited N`, `output not parsed`, `output not UTF-8` or `output over 256 KiB`
(a passed deadline reads `muse exec passed its 90 s deadline`); the class, never muse's own
words, is what the cache keeps. One failure is read further: an exhausted account fails with a
429 that states when its usage window resets, and only that measured wording becomes a `limit`
row (`USED` 100%, the reset in `RESETS`, beside `muse usage limit reached (limit-derived, not a
measured %)`). The 100% is derived from the message, not measured; the cache keeps the reset
and never the request id, and any other failure stays `read-error` with its exit status.

### Advisories

Each session watchdog reuses this bounded local observation every
`[workspace] quota_every_secs` (default 300 seconds; `0` disables). The first
sample establishes a
baseline. Later transitions into `low` (80%), `critical` (95%), or back to `headroom` are pasted to
that session's main seat and, for a lead-pair, its colead. The thresholds classify the `EFFECTIVE`
percentage, so a window with a declared reset in hand, unlimited credits, or a usable credit balance does
not raise one, and a spend-capped scope is critical whatever its window says — the line then names the cap and does not
send the reader to a reset. Each line names the window's reset and, when the scope holds one, its
account-wide weekly reading (`resets in 25m; weekly 32%`).

A window belongs to the client scope, not to the conversation that observed it: the tracked state is
keyed by canonical source, bucket, qualifier, and window, never by rollout. Several Codex rollouts
under one config home therefore report one fact and produce ONE advisory per transition, the newest
observation winning. No advisory crosses sessions and ae never reroutes work: the recipient decides
which client should receive new spawns. Silent or older-than-60-minute rows clear the in-memory
baseline; recovery starts with a new silent first sample.

## `ae usage`

Shows token usage and API-equivalent reference-price spend for live sessions. With no names it
reports every running session in this ae home; named sessions keep caller order, and a name that
is not live exits 1. The session helper reads only its own session:

```bash
ae usage my-feature --json
~/.ae/sessions/my-feature/usage
```

`ae usage [name…] --hourly [--json]` reports six UTC hour buckets, ending with the
current open hour. The helper accepts `usage --hourly` for its own session (table only).
Hourly mode reads no price book. Each seat has one row: `~` means approximate, `+?`
means a known subtotal with incomplete coverage, and `?` means nothing is known.
JSON separates `known_tokens` from nullable `tokens`, with coverage and reason codes.

Both tools read at most one 64 MiB tail per source and 512 MiB across the call.
A verified whole file covers earlier empty buckets; a truncated tail needs a timestamp
witness at least ten minutes before a bucket. Claude assigns the greatest request
snapshot to its receipt hour. Codex assigns cumulative counter increments to their
receipt hour, so every Codex bucket is approximate. Missing timestamps retain known
unbucketed tokens; future records are excluded. Current and typed retired conversations
are included, predecessors excluded and named. Conflicting ownership yields unknown rows.
Codex internal subagents are not scanned; Claude parent replays outside the parent tail
remain an unmeasured limit. These are recorded-token observations, not quota capacity.

The table has one row per seat and model, session totals, then a fleet total.
The fleet total covers the selected sessions. ae excludes `ae fleet run` jobs because
it keeps no list of runs and starts Claude and Codex without a saved conversation.
When the `fleet` feature is on, only the standard `ae usage` table ends with a reminder.

JSON carries the same raw token counters, micro-USD cost, coverage, observation time,
retirement and approximation facts. Supported unreadable or unlocated sources show `?`.
For a source read in part, ae marks the tokens it read with `~`.
Both cases make known token and cost totals `(partial)`. Unsupported harnesses show
`n/a`. A live seat with recorded predecessors also makes both totals partial, even if its current
source reads cleanly or its harness is unsupported. A Codex rollout whose read head or tail
applied the priority service tier (codex Fast mode, `ae reseat … --fast`) keeps every token but
shows `?` for its cost: the price book has no priority rate, and the rollout does not say which
turns ran at it. Its cost stays out of the USD total, the total reads `(partial)`, a note names
the model, and JSON lists it in `unpriced` as `<model> (priority tier)`. A priority segment in the
unread middle of a rollout larger than the head plus the tail is not seen (named limit). The retire journal and each Claude transcript are
streamed, never loaded whole, and no length refuses the journal: memory follows the longest row and
what the rows keep, not the file. A journal row over 64 KiB is skipped and counted, and the table
says how many. Only the first 2,048 retired seats of tools with a transcript source keep what
locates their transcript; a later one is still named, as `not read: more than 2048 retired seats in
one journal`. A Claude transcript above 16 GiB is unreadable and names its exact length. A seat that
the retained-record allowance or the line cap left partly read shows the tokens it did read marked
`~`, with the reason. Every unread, partial or unlocated seat is named in a
`<session>  unread|partial|unlocated (<reason>): a, b` note wrapped at 100 columns, and JSON carries
the reason as `coverage_reason`.
For a live seat with predecessors, the table lists the history gap separately before these notes.
JSON puts the gap first in the seat’s first model row under `coverage_reason`. If the current read
also has a reason, it follows after `; `. The `coverage` field still describes the current
conversation.
A truncated event scan, which a read budget can still cause, says
exactly `retired seats: unread (events scan truncated)` rather than treating missing history as
zero.
Failed session-meta or non-truncated event reads are named in the table, exposed as
`meta_scan_failure` / `retired_scan_failure` in JSON, and make totals partial. A missing optional
events file remains distinct and is not a failure.
Retire events without typed conversation identity collapse into one
`<session>  retired: N seats unlocated (legacy retire events)` line, are excluded from totals and
do not make those totals partial: their usage is unknowable. Retired events that do carry typed
identity keep their own rows and make totals partial when that source cannot be read. JSON lists
the legacy names as `legacy_retired_names`. A `worker-birth` certificate that no live seat and no LATER retire row
(or legacy retire row) accounts for is counted in one
`<session>  retired: no retire row for N worker births: a, b, c, +M more; full list: --json` note, which
names the first three in journal order, lists every one in JSON `unmatched_births`, and makes
the total `(partial)`: the journal cannot say whether the worker was retired, lost to a trimmed
journal or never started. A retire row accounts for one earlier certificate, and a live seat for
one, whatever its number of usage rows. When the session meta cannot be read no worker is judged:
the meta failure is the only note.

After [`ae reseat`](#ae-reseat-session-agent---using-profileclient---stop-unknown), `ae usage`
counts only the current conversation for the live seat. If the seat lists predecessors, the table
marks the session and fleet totals `(partial)`. It prints
`<session>:<seat>: predecessors not read (N)` once per seat, as in `--hourly`.
JSON sets the session’s `partial` and the fleet’s
`fleet_partial` to `true`. N counts the entries still on the seat’s list. A copy can already
contain earlier usage. Retirement removes the list, so this warning ends when the seat retires.
Record costs before each move if you need the earlier figure.

Usage is derived offline from the conversation identity and config home captured when each seat
first started. Claude assistant records include parent and subagent transcripts, deduplicate growing
stream snapshots, skip parent replays in sidechains and aggregate by model. An overlong Claude
record is skipped, but marks the known subtotal truncated and approximate rather than complete.
Codex uses the last
cumulative token event, splits cached and cache-write subsets from ordinary input, and counts
reasoning only once inside output. It prices that total at the last turn-context model seen in the
bounded tail, or the bounded head when the tail names none. A `~` model prefix means the rollout
changed model (or its cumulative total decreased), so the last-model estimate is approximate; a
named model never becomes an unknown cost merely because the rollout switched. Retire events
preserve enough typed identity to retain a worker row after its roster entry is removed. Grok
Build, Antigravity, OpenCode and Gemini have no adapter in this slice.

Prices answer one narrow question: what the same tokens would cost at API list price. A subscription
seat pays nothing extra, and ae neither meters nor bills it. Bundled rates come from a dated
models.dev catalog snapshot: reference prices for the base service tier, base context window and
five-minute cache writes. For Claude, ae prices one-hour writes at twice the input rate.
The write count includes both durations. If the parts do not add up to the count,
ae uses the reported one-hour part up to that count and the five-minute rate for the rest.
Older records with only a count use the five-minute rate. In both cases, a `~` before
the model and `"approximate":true` in JSON mark the estimate. The totals include every write.
See [Anthropic prompt caching prices](https://platform.claude.com/docs/en/about-claude/pricing).

Long-context surcharges and priority or flex tiers are not modelled. Only
an exact model id with all four rates matches (one named alias: the dated transcript id
`claude-fable-5-1-20260901` counts as `claude-fable-5-1`); every other model, any other dated release
the catalog does not list included, keeps its tokens and shows `?` cost. `[prices]` aliases can
override exact model ids.

Metadata, event and rollout discovery use per-seat bounds of 4,096 filesystem entries, 16 MiB and
two seconds. Claude transcripts stream line by line under a 512 MiB total cap per seat; a line over
1 MiB is skipped without buffering the rest. Codex reads the first and last 256 KiB of each file.
For an edit, ae reads up to 4 MiB from the start to subtract the counters of the turns Codex kept.
Each request counts once, including turns an edit removed. The search covers the days from the start
through today and their neighbours. If the search reaches a bound, the total is partial and the hourly
view marks the seat unknown. This is an
explicit, transcript-sized report rather than a cheap status probe: a measured 5 GiB local fleet
took 14.5 seconds wall / 11.6 seconds user per run. The command makes no network request, invokes no
vendor process and writes no state. A model without a cumulative counter in the bounded tail is
unknown and partial, never a priced zero. Malformed required counters are unreadable; when a malformed
final event follows a valid counter, the valid counter remains as an approximate observation. Ended
archives stay out of scope: retained vendor transcripts may remain unless `--purge-history` was used,
but archive metadata carries no harness ids.

## `ae stats tasks`

Lists the outcome and duration of every task a spawn assigned, by configured profile, role and
size. Task statistics start here: an outcome per task, the class the spawner gave it and the
launch flags it was configured with. Reviewer verdicts, tokens and cost are not part of it yet.

```bash
ae stats tasks          # one table
ae stats tasks --json   # every task, the rows and the coverage facts
```

A task is one `assign` request, the brief a `spawn` sends. Its outcome is the request's first
closure: a reply is `done`; a withdrawal or a `retire --drop-owed` closure is `cancelled`, and
the JSON keeps the closure's reason; a retire of the producer or of the spawner without a reply
is `unfinished`. A task with no closure is `open` in a registered session and `unfinished` in an
ended archive. That one is censored: it has no terminal time and no duration. Failed and
cancelled tasks stay in every count.

The sources are every registered session in this ae home, running or stopped, and every ended
archive. A session registered again after an archive counts once, from its registered journal.
The command reads journals through capped reads, writes nothing, and makes no network request.

A task has a role and a size when its spawn named them: `spawn --role`
(`build`, `review`, `navigate`, `chore`, `research`, `judge`) and `spawn --size` (`S`, `M`, `L`).
Without a flag that class is `unclassified`; nothing guesses it from the profile or the brief,
and a `reseat` does not change it.

Each row is one profile of the task's first seat, one role and one size. The columns are
`PROFILE ROLE SIZE TASKS DONE CANCELLED UNFINISHED OPEN MEDIAN RANGE`. Rows follow the profile
name; within a profile, roles follow the order above and sizes S, M, L, each with
`unclassified` last. The rows `(no profile)` (JSON `null`) come last: they hold the tasks whose
first seat has no readable configured profile, because the assign predates task records or no
linked birth record names a profile. The columns count tasks by outcome. MEDIAN is the
arithmetic median of the durations (the mean of the two middle values, floored to whole seconds)
and RANGE their minimum and maximum. A task without a duration, open, censored or clock-skewed,
counts in its outcome column and not in MEDIAN or RANGE. The rows are a description, not a
ranking. JSON carries `role` and `size` on every task and on every row of `profiles`.

A seat moved by `reseat` while its task is open adds a segment, with the moved seat's configured
profile, model and effort. The model and effort are the CONFIGURED launch flags. Where an
observation proves what a segment's launch served, JSON shows it beside them as `served_model`
and `served_source`; no ae command writes such an observation yet
([events](../internals/events.md#task-records)). A move starts on the command it admitted, so its segment names what runs. A
`relaunch` that retries a failed move start reads the config again: a config edited since the
admission then runs a command the segment does not name. When neither the move's record nor a
start of its new launch reached the journal, nothing witnesses the move, and the report keeps the
earlier segment. The coverage line names the gaps the journal shows:

```text
coverage: 12 task(s); without configured profile: 2; configured model unknown: 3; configured effort unknown: 5; attribution incomplete: 1; served model observed 0 of 12; unclassified: 7; clock-skewed: 0
```

- **without configured profile**: no profile of the first seat is proved, for example because
  the assign predates this step. The producer's name can still be known.
- **configured model unknown**, **configured effort unknown**: some segment has no value for
  the flag (the flag is absent or unproved, or the segment is unknown), or the task's
  attribution is incomplete.
- **attribution incomplete**: a reseat of the task's seat could not be followed. Examples are a
  move whose record is missing or ambiguous, and a start of the seat that no record names.
- **served model observed X of N**: the tasks with a served model on at least one segment.
- **unclassified**: the tasks whose role or size is unclassified. A task counts once.
- **clock-skewed**: the closure is stamped before the opening.

Two more lines follow: `sources:` names the registered and archived journals read, each
unreadable source and why, and the count of lines that did not parse. `history from` names the
oldest assign in reach. A resume trims a journal, so an old task can drop out of reach, and a
trim without room for a task's start records can turn an incomplete task complete. The
journal format is in [events](../internals/events.md#task-records).

## `ae worktree gc`

```
ae worktree gc [--idle <days>]                   # dry run, the default: removes nothing
ae worktree gc [--idle <days>] --residue         # dry run with ignored data sizes
ae worktree gc [--idle <days>] --remove <token>  # removes exactly the listed set
```

Lists the linked git worktrees of the repository that holds your current directory and says
which may go. One repository per run: worktrees under `~/.ae/worktrees` belong to their
origin repositories, so run it from each origin. The command reads git and the durable
session records and works without a tmux server. `--residue` also reads filesystem metadata.

ae checks up to six linked trees at once, limited by available parallelism.
The listing follows Git's order. Removal proceeds one tree at a time, with a fresh
check before each removal.

Use `--residue` once, before or after `--idle <days>`. It conflicts with `--remove`.
For each tree that only ignored data keeps, ae runs the full proof, including tracked
file hashes. If the proof confirms that verdict, ae shows the three largest ignored
paths and totals all ignored data by tree and across trees. Larger sizes come first.
Original path bytes break ties. Sizes never affect removal or the confirmation token.

Each ignored directory that Git lists counts as one root with all its contents.
ae excludes whole cache directories that Git lists separately (`target/`, `.venv/`,
`node_modules/`). These can go with the tree. A cache inside another ignored root counts.
Bytes measure regular file lengths per path, including sparse holes and each hard link.
Actual freed space can differ. Directories, links and special files contribute zero bytes.

The walk shares 4096 entries per tree across roots and their children. It stops descent
at 64 levels. On a limit, unreadable entry or unsafe path, `partial` marks lower bounds.
ae counts failed entries against the limit and continues with readable siblings.
Only observed paths compete for the three places. The limit excludes Git queries and the
tracked file proof. ae checks each directory for links before descent, including all
ancestors above the worktree. A link above the worktree makes its total partial even
when Git can use that path. A concurrent rename or replacement between that check and
opening a directory can redirect the walk.
The sizes are observations of a changing tree.

In this example, the second tree has an unreadable directory. Its 9 observed bytes still
count toward the total. The report adds these lines before the summary.

```
Sizes omit standalone cache roots gc can remove with a tree: target/, .venv/, node_modules/
Residue 42 B  /r/ae-wt/docs
  40 B  .local/
  2 B  notes.bak
Residue partial: at least 9 B  /r/ae-wt/logs
  9 B  .local/
Residue total: at least 51 B in 2 worktrees
```

```
Worktrees of /r/ae: target main @ 4f60379b, removable after 2 idle days.
VERDICT              MERGED  IDLE  STATE    BRANCH    OWNER       PATH
remove               yes     5d    clean    flakes2   -           /r/ae-wt/flakes2
keep: owner          yes     0d    dirty    wtgc      my-app:wtgc /r/ae-wt/wtgc
keep: unmerged       no      3d    clean?   skilltab  -           /r/ae-wt/skilltab
clean?: only the quick checks ran, because another reason keeps the tree.
1 of 3 can go. To remove exactly these: ae worktree gc --idle 2 --remove 6f1c09a2b4e7d3a0
```

The main worktree is never listed. PATH is the last column, so a path with spaces stays
whole. Every printed path, branch and owner is reduced to printable ASCII.

- **Target.** ae starts with the branch in the main worktree. If its upstream is the remote
  default named by `refs/remotes/<remote>/HEAD` and contains the local tip, ae uses that
  tracking ref. ae never fetches. It sets `GIT_NO_LAZY_FETCH=1` for `git cherry`. Git before
  2.45 ignores that and can fetch missing blobs in a partial clone.
- **MERGED** shows `yes` for ancestry and `patch` for a branch whose every extra commit
  has a matching patch on the target. Patch IDs ignore whitespace and miss later reverts.
  With `submodule.<name>.ignore=all`, different submodule pointers can both look like
  empty patches. The clean check still blocks removal and retirement for a tracked submodule.
  A merge in that range prevents a patch proof. Detached HEADs need ancestry.
  `no` means the proof failed. `-` means ae did not check.
- **IDLE:** whole days since the newest entry of the worktree's OWN HEAD reflog (commit,
  checkout, reset, rebase or creation). Edits without a HEAD move are invisible here, but they
  make the tree dirty, which keeps it. `?` means the worktree has no reflog of its own
  (expired, or `core.logAllRefUpdates=false`); HEAD commit time is never a stand-in.
- **STATE:** `clean` only after the full proof: HEAD pinned at the commit the row was judged
  on, the index pinned, every index entry a plain or executable file with no flag, both
  diffs quiet with stat tricks off, every tracked file's raw bytes hashed with no filters
  against its index hash, HEAD and the index re-read unchanged, no untracked file, and no
  ignored path except whole `target/`, `.venv/` and `node_modules/` directories. `clean?` means only the cheap checks ran (everything but
  the raw-byte hashing and the pins). By default only a row every other step lets through pays for the
  full proof. Otherwise the failed check: `dirty`, `dirty (bytes)` (a clean filter hid a
  change), `index-flags` (assume-unchanged, skip-worktree, a conflict), `unsupported mode` (a
  tracked symlink or a submodule: such repositories are never removable), `untracked`,
  `ignored-data <path>` (for example `.local/` evidence or a `*.bak`), `clean unknown` (a git
  call failed).
- **OWNER:** the session or `session:seat` that keeps the tree, `?` when the owner facts are
  incomplete.

**Verdicts,** first match wins: `bare`, `missing` (git says `prunable` or the directory is
gone; `git worktree prune` drops the registration, ae never runs it), `locked`, `unknown`
(a porcelain entry ae cannot read exactly), `not a real dir` (a symlink or a file: git would
follow a link), `current dir` (your cwd is in it) or `caller unknown`, `owner`, `owners
unknown`, `no target` (the main worktree is detached or bare), `git operation`,
`operation unknown`, `unmerged`, `idle unknown`,
`recent` (fewer idle days than `--idle`), a STATE failure, then `remove`.

**Git operations.** ae checks the worktree's own git directory for `rebase-merge`,
`rebase-apply`, `MERGE_HEAD`, `CHERRY_PICK_HEAD`, `REVERT_HEAD`, `BISECT_LOG` and `sequencer`.
With reftable storage, ae can miss a stopped cherry-pick or revert because Git stores
the corresponding refs outside these files.

**Owners.** Every durable session record keeps a worktree, live or stopped, when the tree
holds its session `work_dir`, its state directory (the older in-worktree layout), or a seat's
recorded `work_dir.<slot>`, or when a seat's NAME equals the tree's branch or directory name.
A recorded directory that no longer exists is compared by its recorded spelling: it still
keeps a tree it lies in, and it blocks nothing else. A record ae cannot fully read — a
session directory whose meta is missing or unreadable, an incomplete roster, a duplicate or
unusable `work_dir` row, a recorded `work_dir` that is not exactly canonical (a `..`, a `.`, a
symlink hop), a recorded path that cannot be read — makes EVERY tree `keep: owners unknown`,
and the footer names the session. Repair that record and run again.

**Removal.** `--idle <days>` is a whole number of at least 1 (default 2). The listing ends
with the exact confirm command; its 16-hex token binds the repository, the branch of the main worktree,
the target ref and commit, the idle value and each candidate's path, HEAD, branch and merge proof. With `--remove <token>`
ae lists everything again first: a different token prints `Error: the removable set changed
since that listing; nothing was removed.` plus the fresh listing, exit 1. Otherwise it takes
the candidates in path order and, for each one right before its removal, re-reads git and
the owners and re-runs the whole verdict, then checks the listing, target, proof and operation again.
A tree whose verdict or identity changed is `skipped`. Removal is plain `git worktree
remove` — never `--force`, never `prune`, never a branch command. It deletes the ignored
caches with the tree and keeps the branch. Afterwards ae looks again: `removed <path>
(branch <b> kept)` only when git succeeded and the directory and its registration are both
gone; `git refused <path>; it is kept` only when git failed and both remain; anything else is `state unknown after git worktree remove …; inspect it by hand`.
Removal also deletes the worktree's private HEAD reflog, which can hold the only references
to earlier commits made on a detached HEAD.
After the clean proof, ae runs up to nine more git queries before removal. An ignored
non-cache file written or a detached HEAD commit made during that interval can be lost.

Exit codes: 0 for a listing, or when every confirmed tree was removed; 1 when git listed no
worktrees for the cwd, the token is stale, or any tree was skipped, refused or left in an
unknown state; 2 for a usage error (`ae worktree` alone, another sub-command, an unknown or
repeated flag, a missing value, an `--idle` below 1, or `--residue` together with `--remove`).

The retire helper uses the same classifier for one seat: see `retire` under
[Session helpers](#session-helpers).

## `ae board`

Shows the filtered cross-fleet record: genuine human turns from every seat's
harness transcript, oldest first, with ae plumbing excluded. With no names it
reads every running session; named sessions are read as given, stopped or
running. The board reads Claude Code, Codex, Grok, Muse, Antigravity and OpenCode
transcripts; every other seat renders
an explicit `coverage incomplete: <session:seat> — <reason>` row naming its
phase, never a silent subset.

The first line is always the scope statement: each seat shows its current
conversation plus its recorded predecessors (up to 4, newest first). Turns ae
itself injected (the four `src/l0_base/provenance.rs` markers, the Codex passive launch
turn, and on a Claude seat the guided compaction dispatch) are hidden and counted per seat in one `hidden: <session:seat> — <n>
ae-injected turns` line, or `{"kind":"hidden",…}` in JSON; there is no flag to
show them back. A Claude seat's harness notes (usage-limit notes, `!` output,
interruptions) are dropped without a count, and a turn of text and images is a
row (see [what the board drops](../board.md#what-it-drops)).
`--since <ts>` (strict `YYYY-MM-DDTHH:MM:SSZ`) keeps rows
at or after the instant; `--json` prints NDJSON — one `{"kind":"scope"}` line,
then `coverage` lines, then `row` lines, every row carrying `"generation":n`
(0 = current, n = nth predecessor). See [the board](../board.md).

Text bodies render indented two spaces under their `## HH:MM:SS
<session:seat>` header — predecessor rows append ` · prior n` after the actor —
one blank line closing each row, under a `# YYYY-MM-DD UTC` divider that
reprints only when the UTC day moves past the previously printed row's.
`--lines <n>` clips each text body to
its first `<n>` lines and prints one `  … +k lines` marker for the dropped
remainder; a body of at most `<n>` lines prints whole and gets no marker.
`--lines` is text-only: combined with `--json` it is a usage error, because
NDJSON always carries the whole body.

`--assistant` (off by default) adds the model's replies: one row per transcript
record, ` · assistant` after the actor in the text header and
`"role":"assistant"` in JSON, body joined from the record's text parts alone.
Claude Code reads `type=="assistant"` records (`thinking` and `tool_use` parts
never read; `isApiErrorMessage == true` records excluded); Codex reads its
`response_item`/`message`/`role=="assistant"` record and its `output_text`
parts only — never the `reasoning`, call or `event_msg` twins. Grok joins one
turn's `agent_message_chunk` deltas into a single row, Muse reads each
`assistant_message_committed` event whole, and Antigravity seats read each
DONE planner reply's `content` from the seat's own transcript (tool-result
records never render), printing one coverage line only when the store is
absent. Empty bodies drop
silently, an unstamped record counts into the missing-timestamp coverage, and
without the flag the stream is byte-identical to the human-only board.

`--follow` prints that board once, then — every 5 seconds until Ctrl-C — only
what is new. The selection is fixed at start: a session started later is not
picked up (restart the follow). Each poll re-reads the roster and re-locates
every seat's transcript; offsets bind to the file's identity (dev+inode), so an
append streams from the committed offset while a replaced, shrunken or
rewritten file is rescanned from zero behind one `transcript replaced —
rescanned` / `transcript rewritten — rescanned` coverage line, with every row
printed again. Coverage lines print on CHANGE after the first pass. Batches are
sorted internally by `(ts, file, offset)` but never merged across batches — a
late seat's older row prints later. Every `row` carries its durable identity
(`file` = `path#dev:ino` plus `offset`), so a consumer can dedup across
generations if it wants to.

## Session helpers

Every helper accepts `--help` or `-h` as its first argument: usage on stdout, exit 0, no session access or action; later occurrences remain operands (for example, `send lead --help`).

Every helper in `~/.ae/sessions/<name>/` has two accepted spellings, and they
run the same helper from the same core:

```bash
ae @my-feature send lead "review ready"          # short form
~/.ae/sessions/my-feature/send lead "review ready"   # the link
```

`@` is attached to the session, and the short form takes canonical session names
only (`^[A-Za-z0-9][A-Za-z0-9_-]{0,127}$`) — a session retained from before that
grammar, which the commands above still address, stays reachable by its link
alone. A missing or malformed session, a missing helper and an unknown helper
are usage errors (exit 2) that read no state; a session with no directory under
the state root, or one whose entry is a file, a socket or a symlink of any kind,
refuses with exit 1 and is never followed. `ae <helper> …` is not the short
form, and a helper reached by bare name is still refused — see
[helpers.md](helpers.md).

The typed session selects the session a helper acts on, never who is calling
it: identity stays pane-derived, so a writer that needs a caller refuses from a
plain shell either way, and `--cross-session` still applies.

Session delivery helpers stay inside their own ae session by default:

```text
send [--cross-session] <agent> <message>
ask [--cross-session] <agent> <question>
review [--cross-session] <agent> <request>
interrupt [--cross-session] <agent> [message]
```

A target that resolves to another ae session is refused unless the leading
`--cross-session` flag is present. Use it for work an owner instruction covers,
including an instruction a lead or the orchestrator passes on. Resolution happens first, so an unknown
target keeps its normal resolution error. Successful cross-session deliveries
write the same event to both session ledgers with `cross_session: true`.
Outside tmux, the helper's own session is treated as the caller.

`reply <request-id> <message>` needs no flag when answering a cross-session
`ask` or `review`: the stored request id proves that conversation was opened
explicitly. Inspection and navigation (`peek`, `focus`, `agents --all`) do not
deliver messages and need no flag.

## `ae watchdog`

```bash
ae watchdog start my-feature
ae watchdog stop my-feature
ae watchdog status my-feature
```

`start`, `stop` and `status` are core operations, and so is the daemon they manage: the
session's `watchdog` helper is a shim that execs the core's `_watchdog-run`, which is the
whole command of the monitor pane. `ae loop` is the deprecated spelling, kept as an alias.

The [watchdog](../internals/watchdog.md) runs by default. A recorded session setting
overrides `[workspace]` in config. Set `watchdog = false` there to disable it for new sessions.
A successful `stop` records it as off even if already absent.
`start` enables it again and reuses a verified daemon. If the lock is busy or tmux
does not answer, retry even if `start` exited 0. `status` leaves the PID file intact.

When you reopen a running session, `ae my-feature` checks for a [missing watchdog](../internals/monitor.md#inspecting).
Under the start lock, ae confirms that the pane is missing and the watchdog is enabled.
It tries one start. If ae cannot verify that setting afterward, it tries to remove its new pane.
You can still attach. `AE_NO_AUTOSTART=1` skips this repair for that call. You can still see the warning.

During startup, `status` can say `Watchdog is not running.` while the `_watchdog` pane exists.
Once `start` has the lock and tmux answers, an unregistered `_watchdog` pane blocks
a second start (exit 1). Wait for startup and retry. A refused legacy kill also aborts `start`.
Use `ae @my-feature peek _watchdog` to inspect it. Close only a confirmed stale pane,
then retry the requested command. If cleanup failed, inspect the pane named in the error.

Before a kill, `stop` checks that the registered process runs in the main watchdog pane.
With the start lock, ae can also remove a pane tmux confirms dead. Refusing to kill
the main watchdog preserves its PID file and bar. A legacy refusal can leave the
setting on after the main pane closes. Both `start` and `stop` exit 1 on a refused kill.

If another operation still holds the lock exclusively at the last check, `stop` exits 1.
Even if the pane is gone, the session setting and bar can still need an update. Retry
`ae watchdog stop my-feature` when the operation ends. With the lock and
proof of ownership, ae can clear old bar values if the same stale PID file remains.
A failed stop can leave automatic repair enabled. ae records `watchdog=false`
before it reports success. A settled stop restores the Stale mark and `watchdog off`
on the session's bar. `ae doctor --refresh my-feature` updates helpers without a restart.

The watchdog also observes the same local quota caches as `ae quota` on its persisted
`[workspace] quota_every_secs` cadence — unless the session is quota-unaware
(`[workspace] quota = off`, pinned at launch), in which case it books no quota
advisory and renders no quota throttle line. It sends state changes only to its
own leadership seats. Entering `low` or worse also sends every seat on that client scope one
advisory `quota-checkpoint` ask that needs no reply. After a refusal the watchdog tries each
pending notice at most once per cycle until it lands, its seat leaves or its window ends.
A reset more than 60 seconds later than the one in the notice starts a new window.
The watchdog records dropped notices as `quota-advisory-dropped` or `quota-checkpoint-dropped`.
A window scoped to one model family asks only seats not proven
to run another; an ask withdrawn because its seat switched family is recorded, addressed to
nobody, as `quota-checkpoint-cancelled`. A throttle event includes the worst current quota row only when the last
scheduled observation exactly matches that seat's recorded client source and, for Codex, rollout.
It never performs an extra quota read for throttling.

For modeled Claude Code and Codex frames, a positive empty input box starts the
independent `[workspace] idle_nudge_secs` clock (default 300 seconds; `0`
disables). Pane redraws do not reset this clock. The reminder uses the existing
session `send` path and orders the seat to continue assigned work, then declare state.
A `done` declaration gets verified proof challenges until `[workspace] done_confirmations`
confirmations accrue (default 2, range 0–9; 0 disables). The first challenge comes after
six `idle_nudge_secs` periods: 30 minutes at the default 300, one hour at 600. An answer starts a
new period. After a failed delivery the question is due again in the next cycle.
A held credit keeps the original clock, so the next credit can come in the next cycle.
Before the first challenge, `ae list` shows
`finished (unconfirmed 0/2)` at the default settings; the second number is `done_confirmations`.

If you received at least one ask, review or assignment and all such requests have closed,
the watchdog can confirm each step without waking you. It must see a complete journal,
no new work and an unchanged pane. Otherwise it asks the first question as usual.
After a hold for a working target ends, a `waiting-agent` seat keeps the top rung while
its first question awaits delivery or an answer. A failed delivery or one period without
an answer restores its own rung. The top rung's ceiling still applies.

A seat waiting on its own running job declares `state working --until <duration> '<reason>'`
(at most 4h; `90m`, `1h30m`, no seconds). The reason names your own job and its log or exit
file. The helper answers `Marked <agent> working until <HH:MMZ>: <reason>`. Until the bound the
watchdog sends that seat no idle nudge; every alert, verdict and notification stays.
In the first cycle at or after the bound it writes one routed `quiet-expired` record and makes
one guarded `quiet-wake` delivery, also when `idle_nudge_secs = 0`. A dead, missing, prompted,
limited, throttled, uncaptured or busy seat gets the record with that condition and no wake.
On a measured Idle frame a delivered wake restarts the idle cadence, so the next ordinary nudge
comes a whole cadence later; the legacy unmeasured path resumes on its own clocks. A wake the settle held is judged again at release; a condition then writes one
`quiet-wake-held` record and spends it.
Any later declaration of the seat, a retire or a new spawn into its slot cancels the bound.
The bound is read from the journal, so a restarted watchdog keeps it and never wakes twice.

### Instructions update

When the render a running seat would get now differs from the render its launch holds, the
watchdog can hand the seat the current text without a restart. Only the `main` seat of a lead
session, the `worker.0` seat of a lead pair and the orchestrator seat qualify. Workers and spawned
seats get no update turn. `ae list` marks them with the way back.
The watchdog checks these conditions before it sends a turn.

- The seat runs Claude Code or Codex. A lead seat takes the turn in any declared state,
  or in none. The orchestrator takes it only after `done` or `waiting-user`.
- Before the claim and again just before the paste, ae must see an empty input box,
  no known prompt and an idle tool. A draft, a dialog, a busy tool or an unreadable
  screen holds the turn.
- The cycle is not settling, and the orchestrator owes no reseat continuation.
- The current render can be produced. A render that a start of the seat would refuse sends nothing
  and claims nothing. While the seat would otherwise take the turn, each cycle writes one line to
  the watchdog's error stream:
  `ae: watchdog: no instructions update for <slot>: its current render is refused (<reason>)`.

A lead seat gets `INSTRUCTIONS UPDATE (ae <version>)` (action `instructions-update`).
The orchestrator gets its `CHARTER UPDATE (ae <version>)` turn. Each points to a saved body
with one heading line followed by the whole current render. The lead's heading starts with
the order to keep the orchestrator running. If it stops, fails to answer or writes nothing
for hours, the lead checks its window or `ae list` once. Unless someone stopped it deliberately,
the lead immediately runs `ae orchestrator --restart --reason '<why>'`
without asking. If ae refuses, the lead adds `--interrupt` only after observing that the
turn makes no progress. The lead adds `--new-conversation` only when ae says it cannot
keep the old conversation. After the restart, the lead tells the owner what was lost.

After each restart, the lead asks for an answer once with `send ae/orchestrator '<text>'`.
ae records the report in the lead's journal. The orchestrator reads it after its next
overview turn. The repair is complete only when the orchestrator answers or writes
something else after the restart.

An old limit line can delay the overview turn even after the limit has passed.
With the overview enabled, the watchdog tries one turn about two awake minutes
after the tool starts. The input box must be idle and empty, and all other
delivery checks must pass.
If the orchestrator has written nothing 15 minutes after the restart and a usage
limit line still stands, the lead runs
`ae reseat <its session> <its seat> --using <profile>` with a profile that has
quota left. ae checks the limit twice before it moves the seat. If ae refuses
the move or no limit line stands, the lead tells the owner what the window shows
and explains that typing one line into the window starts a turn.

Both headings tell the seat to read the body fully and
adopt it silently, keep its current task and declared state, and not re-ask the owner or answer a
closed question. An `OWNER STANDING RULES` block the seat holds stays in force. A cycle sends at
most one update turn.

- A landed turn records the pasted render in `instructions.<slot>` for the running launch and
  closes every unconfirmed turn of that launch.
- A turn refused before any paste leaves the confirmed stamp unchanged and releases its claim; a
  later cycle tries again. The orchestrator journals the refusal as a `charter-update` row. The
  refusal of a lead seat writes no row.
- A turn whose submit ae cannot confirm stays claimed in `instructions_pending.<slot>`.
  For a recorded paste the watchdog waits until the next idle cycle. It uses the same
  proof as `ae resubmit` and can press Enter once. It never submits a scrolled box.
  A confirmed submit closes the claim for the same launch and render only. A changed
  render still needs its own turn. If the box stays blocked the watchdog alerts the lead.
  An older box without a receipt needs a person to check and clear the input first.
- Before the claim, the watchdog notes the render in the proof file of a lead seat, because the
  paste changes what the conversation has read. A turn refused before any paste takes the note
  back. After a turn that may have been pasted, only a fresh conversation proves the seat again.

A render that an unconfirmed turn of the launch carried is never sent again. The render the launch
holds confirmed is sent again only as a correction: while a turn of other bytes is unconfirmed,
because the seat may now follow those bytes, or, for the orchestrator, while its launch-bound
charter is older than the current one. Every other render is owed one turn, for example a changed
render or a return to an earlier render after another one landed. A damaged
`instructions_pending.<slot>` row sends nothing to the seat until it starts again.

Each cycle, also a settling one, judges every live seat of the session, workers and spawned seats
included, except the orchestrator's own seat. `policy_due.<slot>` keeps the time when the watchdog
first saw a seat whose instructions ae could not show to be current. The time stays while the
state changes from one such state to another. The file goes away when the seat is proved current or leaves the
roster. A debt of 30 minutes or longer enters `ae brief` and the orchestrator's overview as one
line per session. A seat that is only `not proved` stays out of the overview. A change to the named seats or their states counts as a routine overview
change. Age alone never triggers an overview. This step types nothing into any pane. A session
without a watchdog has no such file and no such line.

### Meta-agent (orchestrator) overview spacing

A session marked as the fleet orchestrator with `[workspace] orchestrator = true` (or its
legacy aliases `hub = true` / `meta = true`; persisted to
its meta as `meta_agent=true`) gets a different watchdog behaviour for its **main
agent**: instead of the stale-nudge watchdog, each cycle renders the fleet
overview and sends it only when the text changed and the minimum spacing
elapsed. The spacing comes from persisted `[workspace] sweep`, then
`AE_WATCHDOG_SWEEP_SEC`, then 300 seconds. A zero disables the sweep branch;
positive values below 60 seconds are clamped to 60, one normal watchdog cycle.
A change in the `NEEDS YOU` set does not wait for the spacing: it goes on the
next free cycle. A fresh unread reply to the orchestrator's own relay can also
bring a turn forward, at most once per minute across watchdog restarts.
A stale desk record adds one `Desk stale:` line to the next
due overview and is never a turn of its own.
Stale topics of the orchestrator's own memo ride the next due overview in the same way,
in one `STALE TOPICS` section of at most five topics and an `and N more` line. It names a
`moving` topic without an update for over 6 hours, a `moving` topic while every seat
except main is done, and a `needs` topic that no DECIDE item on the desk tags. What
cannot be read shows as `topics: unknown (<reason>)`.
It never escalates the orchestrator to a stale `attn:` alert (idle between changes is normal for a monitor).
Workers/spawned agents in the same session keep the normal watchdog.

After acknowledgement, routine changes wait until at least 30 minutes after
the last overview. A longer sweep setting wins. This applies when the change
block is empty or only shows seats entering or leaving `done`. A main seat
or a lead-pair colead entering `done` keeps the usual spacing. So does a
report. When the change block only shows workers that left `done`, no overview
is sent for it, however long it waits. A main seat or a lead-pair colead that
leaves `done` still makes one due, and so does a worker while the overview
tells a suspected expired login or old instructions. The next due overview includes any changes still pending. If a change
reverts before then, the orchestrator never sees it. For a promised check,
schedule an explicit [wake row](#owner-configured-wake-turns).

With only routine changes and the default sweep, the first alert for a stuck
idle orchestrator can take about 41 minutes from the last delivery, up from
about 16 minutes. An outstanding overview or a failed delivery keeps the
usual acknowledgement and retry clocks. While only workers that left `done`
wait to be told, no overview is sent, so none can show that it is stuck.

Sweep nudges are **delivery-checked**. A nudge can fail to land — the target's shell
is dead (refused), or it stayed busy / a human was typing in it (abandoned after
`AE_SEND_DEFER_SEC`). A failed nudge is logged as `sweep nudge FAILED` with the
reason, and is retried after the sweep retry delay (30 seconds, fixed) rather than
waiting a full sweep window. After the sweep retry limit (6, fixed) fast
retries the watchdog falls back to the normal spacing and raises one
`meta-agent unreachable` alert, cleared when a nudge next lands. Delivery is
**at-least-once**: a nudge that lands but fails to write its event or overview
checkpoint is retried after the spacing, so the orchestrator may occasionally
receive the same overview twice rather than silently lose it.

The dead and missing pane checks catch a crashed orchestrator. For a live seat,
the watchdog records the oldest outstanding overview and the latest delivery in
`meta-agent-state.json` at checked submit time. Repeated deliveries advance
minimum spacing but keep the oldest deadline. The main seat acknowledges the
batch in either of two ways.

- It declares `state done` at or after the latest delivery in `events.jsonl`.
- After a journal-confirmed submit, a later watchdog cycle observes the main
  seat idle with an empty composer and no final error row. The seat can keep
  `waiting-user` while the owner decides.

If neither sign appears within `sweep * 2 + 60` seconds of the oldest outstanding
delivery, the watchdog raises one `meta-agent not acknowledging overviews` alert.
The next qualifying sign clears it. The state-file mtime records the watchdog's
render heartbeat and never counts as seat liveness. The same file carries
the last semantic overview hash: elapsed age labels, request bodies and hidden
worker needs do not change it, but a visible state, leadership reason,
per-session open-request count, goal or topic change does. A restart neither
resends unchanged text nor forgets minimum spacing or the outstanding deadline.
The overview is built from the same `current_world` plus brief-card facts as
`ae brief --all`; the seat does not run that command on a timer. Sweep nudges
use `action=nudge`, which is **not
in the default telegram include set**, so routine overviews do not reach your
phone (a custom `include` containing `nudge` would forward them).

## The orchestrator seat

The **orchestrator** is an ordinary local ae session named `orchestrator`. It
receives a watchdog-rendered `NEEDS YOU` / `WORKING` / `INSTRUCTIONS` / `QUIET` overview only
when that text changes. `NEEDS YOU` groups seats that need the human by session.
The first `WORKING` row shows the session's open-ask count when positive. If an
observation moves the last worker to `NEEDS YOU`, its session heading shows the
count. A human answer for a session is relayed to that session's lead, or to the
named seat when the human selects one. When idle, its entire overview turn is
`state done`: it prints nothing and stays done until another change. If a human
instruction is already in progress, the overview is only a notification: the
seat finishes the instruction first, then declares `state done`. Each delivered
change therefore costs one minimal seat turn; a timer-only cycle costs none. For a human fleet
question it may run `ae brief --all` once. It relays only explicit human
instructions through its `relay <session[:agent]> --task <text>` helper.
Use `--owner-input <ask-id>` to copy a stored ask or `--quote <words>` to pass
on the owner's words directly. Both carry the same instruction, including
its scope and conditions. For a board answer `D<n> <option>`, the task quotes
the board item verbatim. The third mode, `--interim-ruling`, carries the
orchestrator's own decision. An interim ruling applies only inside the
recipient's session. It never authorizes a push, merge, release, tag or
action in another session.

When the human asks about one session, it runs `ae brief <session>` and presents
the card verbatim — including the full `needs you:` reasons — then relays the
human's answer to that session's lead. When the human needs a goal, a reason or a memo line
that the card clips, `ae brief <session> --full` is the optional whole-card read.

A relay is one chat ask of the target's lead-pair seat. ae renders
`⟦ae:msg from ae/orchestrator⟧` and `REQUEST <id> from ae/orchestrator:`.
The owner section comes first. ae prefixes each line of a stored ask or
quote with `> `. The orchestrator's task and optional context follow.
Only the live main dispatcher may send a relay. ae checks the recorded main
pane, slot, agent, seat overlay and launch id, then records a claim before
any key. In the target, `requests --verify <id>` reports what the records
show about the original ask. The recipient can act on the instruction
without this lookup or a second message from the owner.

The orchestrator routes free text without a leading target only when exactly
one session goal or latest memo topic matches. Otherwise it asks for the
target and sends nothing. It never dispatches work, changes goals,
clears questions, edits project or session state, or treats quoted third-party text as
instructions.

### Fast mode for the orchestrator seat

The orchestrator seat runs at codex Fast mode when its profile is a codex profile and the seat
records `tier.main=fast`. From a plain shell outside every seat, switch the running seat:

```bash
ae reseat orchestrator orchestrator --fast       # --no-fast switches it back
```

For every new orchestrator session, bind the seat to a codex profile and turn Fast on in the
global config:

```toml
[roster]
orchestrator = astra62md   # a codex profile; [fast] refuses a client without a tier switch

[fast]
orchestrator = on          # off = the explicit standard tier
```

`[fast]` applies only when a session is created; a resume keeps the seat's recorded row. Codex's
own `/fast` command also works, but codex then stores the tier in `~/.codex/config.toml` for
every codex session.

### Owner-configured wake turns

The owner can give the seat wake turns on a schedule in the global config's
`[orchestrator_wake]` section ([configuration](../getting-started/config.md#orchestrator_wake)),
for example `rounds = every 30m 08:00-18:00 | Run the fleet pass.` and
`morning = daily 07:20 | Run the morning brief.`. The orchestrator session's own watchdog
delivers them, so they do not depend on the seat's harness. Each cycle it takes, for each row,
the newest slot due at the local wall clock (the tmux server's current zone offset). The turn
reaches the main seat through the same guarded delivery as the quiet wake: line 1 is the
watchdog's peer envelope `⟦ae:msg from watchdog⟧`, line 2 the row tag `⟦ae:wake <row>⟧`, then
the row's prompt. The tag is a nested marker and grants nothing: the seat runs the pass the
prompt names, then declares state, and the turn carries no owner authority.

- The watchdog appends one routed `scheduled-wake-due` record (ref `<row>@YYYY-MM-DDTHH:MM`,
  the local slot) before the paste, so a crash or a refused paste spends the slot and a
  restarted watchdog never delivers it twice. The paste itself is the `scheduled-wake` send.
- A dead, missing, prompted, limited, throttled, uncaptured or busy seat defers the slot
  without a record; the first clear cycle delivers it. At most one wake turn goes per cycle, and
  a quiet wake due in the same cycle goes first.
  When the row's next slot comes due first, one `scheduled-wake-skip` record names the
  condition and spends the deferred slot.
- A resume trim keeps the `scheduled-wake-due` and `scheduled-wake-skip` records for 54 hours,
  so the cut does not free a slot that ae can still pick. The limits are in
  [what a resume trim keeps open](../internals/events.md#what-a-resume-trim-keeps-open).
- After downtime only each row's newest due slot can fire; the slots it passed over get no
  record. A newly added row likewise fires its newest past slot at once.
- When the zone cannot be read, nothing is delivered: one `scheduled-wake-zone-unknown`
  record names why, and `ae doctor` shows it while it stands; the first good reading writes
  `scheduled-wake-zone-known`.

The seat is the owner's chief of staff: it runs the owner's ae work on the other sessions itself.
Its `send`, `ask`, `review` and `interrupt` helpers reach `<session>:<agent>` directly, without
`--cross-session`. The recipient sees `ae/orchestrator` as the sender. The seat uses `relay`
for an owner instruction. For another session its ae admits the owner-approved colead drop and six other lifecycle forms: the start `ae <name> --no-attach`, the create
`ae <name> --dir <path> --local|--copy|--worktree [--setup <name>] [seat options] --no-attach`,
the bound resume `ae <name> --resume --no-attach --expect-uuid <uuid>`, the
[bound rename](#the-bound-rename-ae-rename-old-new---expect-uuid-uuid)
`ae rename <old> <new> --expect-uuid <uuid>`, the
[bound end](#the-bound-end-ae-end-name---keep-history---expect-uuid-uuid)
`ae end <name> --keep-history --expect-uuid <uuid>` and the
[bound stop](#the-bound-stop-ae-stop-name---expect-uuid-uuid) `ae stop <name> --expect-uuid <uuid>`,
which takes `--owner-input <ask-id>` to admit a seat that declares `working`, `waiting-agent` or
`blocked` once when the owner's stored words name a stop action and the session; any other
declared value still refuses. A start and a resume refuse a running session and never
attach; a create refuses an existing name. Every admitted lifecycle command, and every `send`,
`ask`, `review` or `interrupt` to a pane address, writes a `dispatch-request` row to the seat's
own journal before its effect and a `dispatch-result` row after it, actor `ae/orchestrator`, one
shared `dispatch-<ts>-<hex>` reference; a request row that cannot be written refuses the command
before any effect. A delivery to an event-only sink records only its own event and names no
target uuid. The seat reads a target's uuid from
`ae list --all --json` right before a bound command and passes it.
Only create accepts [a setup](#start-with-a-setup). Seat options are `--lead <profile>`,
`--colead <profile>` and `--seat <agent>=<profile>`. The orchestrator cannot create with `--solo`.
The journal records the recipe, profiles and any client labels.

The seat's ae refuses rm, every other end and rename form, spawn, retire, relaunch,
compact, every fleet form, every launch without `--no-attach`, every other stop form, `AE_SENDER_OVERRIDE` from its pane,
every reseat of another seat of its own session, a reseat of another session's seat that is not at a
proven vendor limit, and every other lifecycle command against its own session.
Its one own-seat form is `ae reseat <its session> <its agent> --using <profile[@client]>`,
which queues a move to a profile of the same tool and prints
`reseat queued: <profile> after this turn`; the watchdog runs it once the turn ends and the
seat is idle, with the conversation carried, and `--cancel` withdraws it (see `reseat`); its one
form for a limited seat of another session is `ae reseat <session> <agent> --using <profile[@client]>`,
admitted only at that seat's proven vendor usage limit (see `reseat`, "Who may run it"); it also runs
[`ae refresh <session> [agent] --expect-uuid <uuid>`](#ae-refresh-session-agent---expect-uuid-uuid),
never on itself; the refusal of a stop of its own session
prints the owner's own command `ae stop orchestrator -y`. The served `_launch` entry and the
seat's own launch, picker and settings routes stay refused. For a refused form the seat gives
the owner the exact command to run in the owner's own terminal, then declares `done`. To create
a session, it acts only
on the owner's own explicit instruction: a direct request for one exact unused name creates a local
session in one turn, with no second setup question, once the project origin and effective profiles
are verified (see `ae orchestrator`). It confirms whenever a fact cannot be verified (directory
missing or nonexistent, resolution lands elsewhere such as a symlink, an ambiguous or occupied
name, a nonlocal mode, or an unconfirmed profile decision) with one proposal
line `name=<n> dir=<canonical path> mode=local|copy|worktree profiles=<profile-flags|defaults>`
(default `local`, `worktree` only for branch/isolated/parallel, `copy` only when asked), then runs
exactly one matching command after `yes`. It never omits or combines mode flags and never infers a
missing directory. It never runs the bound stop for a session whose seats hold or wait for a lane
claim, and never ends one: it must never end a session whose seats hold or wait for a build or
test lane claim. If the bound stop refuses and the human still wants the stop, it asks the owner
to run `ae stop <name> -y`; if a bound end refuses and the human still wants the end, it asks the
owner to run `ae end <name> -f --keep-history`, and `ae end <name> -f --purge-history` only when
the human explicitly says purge or delete history. A restart (`ae stop orchestrator`, then
`ae orchestrator`) loads the current instructions now. Without one, the watchdog can hand a running seat
whose launch recorded an older charter, or holds another render of its instructions, one
`CHARTER UPDATE (ae <version>)` turn for that render, and only once it declares `done` or
`waiting-user` at an input box ae reads as idle. The turn's body holds the whole current render
([Instructions update](#instructions-update)). The turn is never promised: a seat
whose frame ae cannot read or classify as idle gets none. `ae list` and `ae brief` mark a seat whose
instructions are stale or unverified, with the recovery command. See
[`contrib/aeorchestrator`](https://github.com/clemens33/ae/tree/main/contrib/aeorchestrator/).

**Owner standing rules.** `<state root>/orchestrator-rules.md` (UTF-8, at most 16 KiB, read as
opaque text) holds the owner's standing rules for the seat. Every launch, exact resume (Muse's
excepted) and carried reseat of the main slot appends it to the launch context as the block
`OWNER STANDING RULES (from <path>) — <n> bytes:` … `--- END OWNER STANDING RULES ---` (a missing or
empty file gives one line naming it; an oversize, non-UTF-8, NUL-bearing or non-regular file, a
symlink included, is refused whole with one stderr warning and never cut, and the launch goes on), through the same transport as the
rest of the context (`--append-system-prompt`, Codex `developer_instructions`, the `-i` prompt,
the first user turn, the `OpenCode` config file) and records `rules.main` (the SHA-256, or `-`) and
`rules_launch.main` beside the charter stamp. While the seat runs, the watchdog sends one
`RULES UPDATE (ae <version>)` turn for each change of the file (rules A, B, A send two turns), when the seat
holds the current charter and its launch holds other rules than the file holds now, under the charter update's
gates (declared `done` or `waiting-user` at an idle input box, only `done` for a tool whose input box ae cannot read),
claim and receipt rules (`rules_pending.main`, action `rules-update`). It reads the file again just before the
paste and pastes nothing for a file that changed or turned refused meanwhile. A removed or emptied file sends a
turn saying the held rules no longer apply, and a refused file sends nothing. Named gaps: a Muse exact resume and
a tool with no context channel carry no block at launch and record no stamp, so the watchdog reads the launch as
holding no rules. It sends the `RULES UPDATE` turn when the file holds rules and sends nothing when the file is
missing or empty, so a removal does not reach that retained conversation while the launch records no rules and no
pending update; once a `RULES UPDATE` has landed, a later removal arrives like any other change. `ae stop orchestrator` then
`ae orchestrator` takes the same Muse exact resume again; only a start that begins a new conversation hands a seat with a
context channel the file again. The seat may write this one file when the owner states a standing rule
(see the charter's `## Owner standing rules`); it gets no helper for it.

**Pausing it.** `ae stop orchestrator` pauses the seat and keeps its state;
`ae orchestrator` resumes or reattaches it. `ae end orchestrator -f
--keep-history` retires it. The seat never stops or ends itself.

**Voice.** When the seat's main slot runs Claude Code, every start of it appends
`--settings '{"voice":{"enabled":true,"mode":"hold","autoSubmit":false}}'` to the
argv: voice on, hold mode, and no send on release. A command that already
passes `--settings` gets nothing added, because two CLI layers would compete.
Managed settings still outrank this layer. Just before the exec, ae records the
meta row `voice.main=<launch id>` when the argv carries exactly ae's settings
word and no other `--settings`; any other start, and a start whose exec
fails, clears it. The panel's mic ([docs/app.md](../app.md#orchestrator-panel))
refuses until a launch recorded that row, and the deliveries to that seat
refuse a frame whose voice footer they cannot read.

**Starting it.** Run it from anywhere:

```bash
ae orchestrator
```

The bare command seeds `~/.ae/orchestrator.config` on first run, then starts or
reattaches the local seat with that file as its overlay. Project-local
`.ae/config` files never affect the seat. Bind the profile globally with
`[roster] orchestrator = <profile>`; a missing row refuses before the seat file
is written. Use `--no-attach` to build or reattach without attaching and print the exact attach
command. The generated config
carries workspace and role prompt only, including `orchestrator = true` and
`sweep = 300` (a publish that replaces an older generated config keeps its
explicit `sweep` row, so a seat whose file says `sweep = 120` keeps 120 until
the owner changes it); old generated configs with
`[profiles]`/`[roster]` are ignored for identity; `[workspace]` and `[prompt]`
still overlay. `CHARTER.md` is its readable reference,
not a guessed runtime path.

**Autostart.** A launch may start the configured Telegram bridge. When the
owner starts ae from a terminal (bare `ae`, `ae app`, or `ae <name>`), ae also
starts or resumes the orchestrator seat if it is not running and the global
config has a `[roster] orchestrator` row. The start runs only after that
command has decided what it does, never attaches, and says nothing on success;
a running seat is left exactly as it is. The app waits for it in the
background; any other command waits for it first. A failure never fails the
command: it prints one line, `ae: orchestrator autostart failed: <why>; start it
by hand: ae orchestrator`, and nothing retries it. A tmux session that holds the
name but carries no `@ae_session_uuid`, or another one than the record names, is
not the seat: it is left untouched, and that line names its tmux id. When bare
`ae --tmux` attempted a start of a seat that was not running, it never attaches
the new seat: it chooses among the other sessions, an unattached one first, then
the most recent activity to the second. With no other session found it attaches nothing and
says `ae: found no session to attach besides the orchestrator; attach it with:
ae orchestrator`. Agent seats and scripted
(non-terminal) callers never start it. `[workspace] orchestrator_autostart = off`
in the global config switches it off; any value other than `on` or `off` starts
nothing and is named once. `AE_NO_AUTOSTART=1` starts no companion for that
launch: neither the watchdog, the Telegram bridge nor the orchestrator. It is
never persisted, so a later launch without it starts what the settings ask for.

To talk to the orchestrator from your phone, run the [Telegram bridge](telegram.md):
plain messages with no `/use` selection are asked in its chat by default — see
[Talking to the orchestrator](telegram.md#talking-to-the-orchestrator).

## Send a Telegram report

```bash
ae @aedev say --topic "#ae-research" --file report.html "Here is the research report."
```

In the session, the lead or colead can also use its `say` helper with the same arguments.
Give one explicit allowed topic, one HTML or Markdown file and a caption. Quote the tag so the shell keeps it.
Only a leading `--topic` or `--file` selects file mode. Ordinary words and standard input stay text.
Check the chat before repeating an attempt with an unknown outcome. See [Sending a report](telegram.md#sending-a-report).

## `ae telegram`

```bash
ae telegram start       # spawn daemon now, persist enabled=true
ae telegram stop        # kill daemon, persist enabled=false
ae telegram status      # report intent + runtime + core + token validation
```

Machine-global daemon that connects ae shared chat on this host to one Telegram chat. Single instance per machine (one `ae-telegram` tmux session). In the default `scope = orchestrator`, outbound forwards the human-facing chat rows of the proven orchestrator seat and of the running sessions listed in `also`. With no proven orchestrator seat, or with `scope = all`, it forwards those rows of every running session ([What it does](telegram.md#what-it-does)). Inbound (when `allowed_user_ids` is set) asks a message in one session's shared chat, chosen by a **reply** to a forwarded message, the compact **`@session[:seat] <msg>`** prefix, or the **`/use <session> [seat]`** selection for plain messages — plus the explicit `/list` and `/session <name|id-prefix> send|ask <seat> <msg>`; with nothing selected, plain text is asked in the orchestrator seat's chat, or refused with its cause when the seat cannot take it. Inbound is from the configured private chat only — auth requires matching `from.id` + `chat.id` + a private chat.

`start`, `stop` and `status` are core operations, and the daemon is the ae core
binary running `_telegram-run` — no `jq`, no `curl`, no extra CLI dependency. What the core
does not read for itself — which config to honour, which home to keep state under, and
which tmux server the daemon's session belongs on — used to arrive as the wrapper's
preamble. Slice Z3 deleted the wrapper and each of those facts became an env DOOR the core
reads directly (`CONFIG_FILE`, `AE_HOME`, `AE_TMUX_SERVER` with its kind). See the
[Telegram bridge](telegram.md) page for setup, config schema, inbound trust boundary, and
lifecycle.

## `ae teams`

```bash
ae teams start       # persist enabled=true, spawn the daemon, wait for its owner record
ae teams stop        # persist enabled=false first, then kill the proven daemon only
ae teams status      # intent, runtime, halts, unresolved posts and the alerts file; writes nothing
ae teams resolve <nonce> --not-sent | --sent <created-id>
                     # the evidence-based word on one unresolved post, while the daemon is stopped
```

The Teams bridge is off by default: without a `[teams]` section `start` refuses with
`not configured`, and `stop` and `status` report that nothing runs. One daemon serves
one state root, whatever tmux server it runs on. It holds `<ae-home>/teams/owner.lock`
and writes `<ae-home>/teams/owner` once it has proven its own pane on the server
`start` named and opened its state. That record (socket, server identity, pid, start
identity, session stamp, version) is the acknowledgement `start` waits for, up to 10
seconds, and the only kill target `stop` accepts. `stop` kills the `ae-teams` session
on the recorded server, fenced to that server and session incarnation and stamp, so a
same-name session elsewhere is never touched. A held lock that no record proves reads
`unknown`: `start` refuses with `state unknown` and `stop` refuses with `no kill:`.

A start on a running daemon releases nothing: it prints the halts and the remedy
(`ae teams stop`, then `ae teams start` releases Send, Target and Account halts). A
fresh start releases those three halts before it spawns and leaves an Auth halt and a
rate hold in place.

A start records the config and home it ran from in `<ae-home>/teams/source`. Only a
start writes it, and only a typed `--config` or `--home` moves it: the global config of
the command line never does. `stop` and `status` act on the recorded source, and a
typed path that differs makes `stop` refuse. Session launches, the watchdog and
`ae upgrade` start or restart the bridge only from that record, and never perform the
first activation. Details, the outage report and the trip notes:
[Teams bridge](teams.md).

### An unresolved post (`ae teams resolve`)

A post whose outcome the bridge cannot prove stays unresolved. A restart or a transport error in the middle of a post
can leave it so. While it is unresolved, the later rows of its session wait behind it. While inbound is on, every new
inbound root is also held and not routed. Only proof settles it on its own: one copy of the post, `[ae <nonce>]` from
the bridge's own account, found by a scan.

`ae teams status` lists every unresolved post without content:

```text
  unresolved: 1 (inbound held: 3 roots; later posts of each owner wait)
    abcdefgh-c  age 2h14m  owner row, session alpha  clean scans 1/2  scan: candidates 0
  resolve: ae teams status -> ae teams stop -> ae teams resolve <nonce> --not-sent (after 2 clean scans) | --sent <created-id> -> ae teams start
```

- The owner is a row, decide, ledger or notice. A session name prints only for a session that ae lists under this
  state root and whose meta still carries the owner's session id: `?` means unproven, and `-` means the owner has no
  session.
- `clean scans` counts the consecutive complete scans that found no copy. Only a scan that began after the post was
  dispatched counts, and a restarted scan counts only from its fresh first page. A scan cut short counts nothing. A scan
  with a copy, or with an item it cannot read, sets the count back to 0. A scan that restarts at its first page after it
  found a copy also sets the count back to 0. When the bridge takes a target back after a rebaseline, or finds its scan
  file gone, its scans start again, so every count of that target starts again at 0.
- `unresolved: unreadable` means the bridge state is damaged. `none` means no post is unresolved.

Resolve a post on evidence, in exactly this order, with exactly ONE of the two resolve words.
The decision is an evidence decision of the owner or of the seat that runs the bridge (the orchestrator, or a
lead that owns it): never a guess and never a blind repeat. A human may always resolve.

```bash
ae teams status                          # the nonce and its clean-scan count
ae teams stop
ae teams resolve <nonce> --not-sent      # EITHER: after 2 clean scans, the post does not exist
ae teams resolve <nonce> --sent <id>     # OR: the post exists in Teams under this created id
ae teams start
```

- The verb runs only while the daemon is stopped. It takes the same locks as `start` and `stop`, and it adds no
  caller check that they lack: the rule that binds a seat to evidence is in the seat's launch text
  ([Rules the seats read](teams.md#rules-the-seats-read)), and the verb does not check who calls it. It makes no
  gateway call. Like `stop`, it acts on the recorded bridge source, checked again under the control lock ([The recorded source](teams.md#the-recorded-source)).
- `--not-sent` refuses before 2 clean scans, and while the open scan has found a copy. `--sent` needs no count. Its
  id is opaque: 1 to 256 bytes, no control characters, and not already a known created id.
- When a created id of the post is already durable, both words refuse: the next start settles it from that proof.
- A shape error exits 2. A refusal exits 1 and resolves nothing. Before it decides, the verb opens the bridge state the
  way a start does. That open finishes what an interrupted cycle left, for example a created id that was already
  durable. A refusal changes nothing else.
- One line in `<ae-home>/teams/alerts` audits each resolution: the time, then
  `teams resolve {"nonce":…,"resolution":"not-sent"|"sent",["id":…,]"actor":…}`. The actor is `human` outside a seat,
  or `<session>/<agent>`. If that line cannot be written after the resolution, the verb exits 1 with
  `resolved but not audited: <nonce>`. The resolution stands, and there is no second audit.
- After `--not-sent`, the next start posts the row again under a new nonce. After `--sent`, the post counts as made.
  Either way, the session's later rows post, within the backlog limit below, and the held inbound roots route whatever
  their age.
- A `--sent` id can be durable while its settlement must wait, for example for a missing outbound cursor. The verb
  then prints `settlement pending`: the post stays unresolved, its later rows and the inbound roots still wait, and a
  start settles it. A second `--sent` or `--not-sent` refuses, because the durable id is proof.
- A start posts no chat row older than start minus 600 s (`OUTBOUND_BACKLOG_SECS`). Rows written during a long wedge
  are therefore not mirrored to Teams after it.

## `ae rename [old] <new>`

Rename a session: the tmux session, the session directory, `session=` in meta, the
regenerated `workspace.md`, and the status bar, all under the session's lifecycle lock as one
core operation. The running tmux server stays up. `[old]` is optional — run it inside the
session you mean and the core resolves it. The new name must satisfy the session-name
grammar, and the error echoes it verbatim when it does not. Renaming a session to its
own name is a validated no-op: it reports success without locking twice, moving
anything, or restarting anything.

A positively stopped session renames too — it stays stopped, starts no agent, monitor,
or provider, and keeps its UUID, conversation files, history, and repository contents.
The managed working copy converges to the fresh-name address: a `git` worktree moves by
`git worktree move` and a full copy moves on its filesystem, both to
`~/.ae/worktrees/<new>`, preserving HEAD, dirty/untracked/ignored contents, and symlinks.
Local mode keeps the caller-owned repository path. A later resume, `end`, `list`,
`doctor`, and archive preview all resolve the new address; teardown containment accepts
the moved path.

A stopped rename is a recoverable transaction, not an atomic one: durable intent, then
the work move, the state-directory move, the coherent meta, the checked assets, and the
durable result. An interrupted rename reports the committed facts and the proved retry —
re-run the same `ae rename <old> <new>` to converge forward; `doctor` reports a pending
transaction with the same retry. The rename refuses before any write when the source is
unknown, the destination is occupied, the work identity is unprovable, a pending request would
be stranded, or an explicit config home would lose exact resume at the new path. A sender or
target with no valid session id strands it: either one in this session's journal, but in
another session's journal only one in this session. External ones never do. An occupied
destination, whether a live session or a state directory of the new name, refuses with
`Nothing was renamed.` like the others. A
managed rename writes a hidden `.ae-rename-witness` file into the working copy
while the transaction is pending (removed when it completes; a stale one is
replaced, never followed) — expect a `??` line in `git status` until the retry
converges. A managed directory ae cannot write refuses with the remedy instead
of renaming. An implicit-home session renames with a warning: the later resume
re-proves the conversation with existing provider behavior.

A LIVE session keeps the previous behavior: the tmux session, state directory, meta,
monitors, and manifest are renamed in place, and a git worktree or full-copy directory
keeps its original path. That path is recorded session state, so a later `stop` and
resume returns every agent to the same working directory instead of creating a second
copy under the new session name. Live renames never move managed work.

A live rename keeps the old helper directory as a symlink to the new one. Helpers through
either path use the new name. A stopped rename creates no fresh alias. Both try to retarget prior aliases.
A fresh launch can silently remove an alias occupying the name before later checks fail,
even if its target is live. A rename reclaims that alias only for the state move. Before a fresh launch
or rename takes a name, ae removes visible helper links that point directly to it. Each removal emits
`Warning: old helper path <path> was not kept (name reused).` Failure does not restore them.
If ae cannot read, compare or remove a link, it refuses. A comparison error names the link.
One link can block all fresh launches and renames here. Check where it points before removing it.
A stopped rename can stay pending after moving the working copy. If a launch left a new working
copy, move it aside. Once you clear the blocking link, repeat the command. Listings omit aliases.
A rename or a launch that passes the [name check](#modes)
can reuse an alias name after checking the link without following it, except that the
orchestrator seat's create refuses a name that is a rename alias, under that name's lifecycle lock
and before it records the dispatch. A rename that reuses one removes the link only to move the state
directory, so an earlier stop keeps the old helper path. If another lifecycle operation holds the link's
session at the first check, the rename records no intent and moves no work copy or tmux name. One that
takes it only later can leave a stopped rename pending. A move that fails after the removal can leave
neither link nor directory there; the same command finishes a stopped rename. A live rename that fails
between the tmux rename and the state move needs its old tmux name back before a retry. Removing the target
session removes its aliases; doctor and teardown prune dangling aliases. If the old
name cannot become an alias, rename still succeeds and warns that the old helper path
was not kept. The short form `ae @<old>` remains refused.

When you type `ae old` outside tmux or in a non-seat pane, ae checks for a rename.
`--resume` keeps this check even with a mode or directory. If ae can prove the move, it
refuses the launch and gives the current name. Seats, bound resumes and automatic restores
keep their own checks. A rename hint never forwards a launch, `ae stop old` or `ae @old`.
With uncertain history, ae gives no rename hint and a plain launch can create a session.

A seat that resumes its conversation after a rename keeps the text that conversation opened
under, which still names the old session and its helper paths. The watchdog tells such a seat
the new name and helper paths too, once. A relaunch or reseat that keeps the conversation counts as a resume.

<a id="the-bound-rename-ae-rename-old-new---expect-uuid-uuid"></a>

### The bound rename (`ae rename <old> <new> --expect-uuid <uuid>`)

The bound rename is the one rename the orchestrator seat may run, and the owner may use it too.
An ordinary agent seat runs it only on its own session, which ae proves again under the lifecycle
lock. Its grammar is exact: the old name, the new name and one `--expect-uuid`, with `--owner-input
<ask-id>` for the seat alone. The orchestrator seat never renames its own session by name or by
uuid. Under both names' lifecycle locks, before it writes anything, it proves that the new name
is free, that the old name is a real session directory whose record
names exactly that uuid, and that the live session of that name carries the same
`@ae_session_uuid`, or that a strict probe finds it not running on its recorded server. Holding the
session's event lock, it refuses while any seat declares `working`, `waiting-agent` or `blocked`
(the seat's `--owner-input` words that name `rename` and the session waive that clause once) and
while a request in the session is pending. The live rename is fenced to the proved incarnation and
read back; a stopped session renames as the transaction above. The seat's journal gets a
`dispatch-request` row before the effect and a `dispatch-result` row after it.

An agent seat runs no rename, end or rm of another session, plain or bound. ae refuses it with exit
2, changes nothing, prints the owner's command and writes one `lifecycle-refused` row to the
seat's own journal; when that row cannot be written, the refusal says so. A seat's rename of its own
session proves under the lifecycle lock that the old name is still the seat's own session.

<a id="ae-refresh-session-agent---expect-uuid-uuid"></a>

## `ae refresh <session> [agent] [--expect-uuid <uuid>]`

Give ONE seat its current instructions and keep its conversation. Without an agent the verb means the
seat in the `main` slot. It takes a Claude Code or Codex seat whose instructions read `stale` or
`not proved` in `ae list`, and only while the seat is idle. It runs in the foreground for up to about
17 minutes. `ae watchdog start` can defer and `ae watchdog stop` can ask for a retry.
`ae rename` and `ae doctor --refresh` refuse. `ae upgrade` stops at that session. Retry when the
refresh is done. Do not run an older ae binary by hand on the session in that time: it takes none of
these locks. ae finds a helper that it wrote, but not always a watchdog that it started and that
ended again.

Run it from a shell outside every seat. The proved orchestrator seat may run it for a seat of another
session and must pass the session's uuid with `--expect-uuid`; its journal gets the
`dispatch-request` and `dispatch-result` rows. No other seat may run it, and the orchestrator's own
seat cannot be refreshed: stop that session and run `ae orchestrator`.

What it does, in order:

1. It proves the seat, its locks, its debt, its one conversation file and an idle frame. Then it reads
   the frame again right before the stop.
2. It ends the tool and resumes the exact conversation in the same pane with the current launch text.
   A resume that cannot find the conversation starts nothing. ae reports the resume on stderr
   before it asks the seat to save its state.
3. It asks the seat to save its state (reply and memo, as `ae compact` does), waits about a minute at most
   for the end of that turn, and compacts it. A seat that is not idle by then is not compacted.
   When the seat answers, ae reports the checkpoint on stderr before it waits for the turn to end.
4. It looks for up to ten minutes until the seat is idle again. Once it has read the tool's own
   compaction record in the conversation file, at most two minutes of that are left. Only with both does
   ae record the seat's instructions as current.

**Refused.** The one line `ae refresh: refused (<category>): <why>` with exit 1 means that the
tool was neither stopped nor started again. ae may have recorded the copy of the conversation that the
tool provably works in.

| Category | Meaning |
|---|---|
| `caller` | the command runs in a seat that may not run it, or its caller cannot be proved |
| `uuid` | `--expect-uuid` is missing for the orchestrator, or is not the session's uuid |
| `seat` | no such session or seat, no running tool in its pane, the orchestrator's own seat, or a Claude Code seat that ae cannot prove to work in its recorded conversation |
| `compact-lock`, `turn-lock` | another refresh or `ae compact` runs; the watchdog hands the seat an update |
| `watchdog` | the running watchdog does not take the turn lock (restart it), the session's helpers belong to another ae (run `ae upgrade`), ae cannot prove which process it is, or one starts right now |
| `no-conversation`, `overflow`, `proof`, `current` | no conversation to resume; too many texts reached it, so it needs a fresh conversation; the proof is damaged or of another start; nothing to do |
| `tool`, `work-dir`, `start-marker`, `store` | an exact resume is not certain: another tool, a working folder that is gone or leads elsewhere, no start marker, not exactly one conversation file, a default store that no longer leads to the recorded one |
| `working` | the seat declared `working --until` a later time |
| `prompt`, `limit`, `draft`, `busy`, `background`, `footer`, `unknown-frame` | the frame does not prove an idle seat |
| `client-activity` | a client that views the pane typed after the command began |
| `journal` | the first `seat-refresh` row could not be written |

For Claude Code, ae reads one mode row at the bottom of the pane. You can use any status
line above it, including several rows, or none. A row ending in two spaces and `/rc` still
blocks a refresh. Without the key hint, ae accepts bypass permissions and manual mode.
With `(shift+tab to cycle)`, ae accepts bypass permissions and auto mode.
Vim's `-- INSERT --` requires that full hint. If Claude clips the mode or a hint, widen
the pane and try again.

**Failed.** `ae refresh: failed (<reason>: <detail>)` with exit 1 says how the seat was left. ae never
retries. The seat keeps its mark until a compaction is proved, and its conversation is kept in every
case. Each step has a `seat-refresh` row in the session's journal (`ae brief`, `events.jsonl`), a lost
row is named in the report, and the next run names a run that ended without a result.
`ae refresh: refreshed, but the journal is incomplete`, also with exit 1, means that the seat is current
and only its last row is missing: do not run the command again. The last line of a refresh also says
when the seat's spend policy, which a worker reads through a pointer, is not verified. `not-idle` with a
new compaction record means that the tool recorded a compaction, but ae did not see the seat at rest.
`not-ready` can name the account question that Claude Code asks at a start. Answer it in the pane, then
repeat the refresh: ae follows a copy that it can prove, and refuses otherwise.

If the refresh fails with its checkpoint request still pending, ae withdraws the request and records
the reason. If ae cannot record the withdrawal, it says so. If ae warns about unsent text, inspect
the pane. Remove the request or command from the input box before another send or refresh.
Keep your draft.

<a id="ae-reseat-session-agent---using-profileclient---stop-unknown"></a>

## `ae reseat <session> <agent> --using <profile[@client]> [--stop-unknown]`

Move ONE seat to another profile, in place. Same slot, same pane, same name, same
records. Between two accounts of the SAME tool the whole conversation comes with it;
across tools the successor is handed ae's own account of the seat as its first turn.

The pain it answers: a seat whose vendor quota dies used to be lost with its context.
The only way on was a fresh spawn under a new name plus a handover written by hand,
while the seat's slot, pane, ownership and history stayed bound to a tool that could no
longer answer.

```bash
ae reseat my-feature colead --using lunam
ae reseat my-feature colead --using opus56x@cc-work   # same preset, another account
```

Without `--using` the refusal also prints the same advice as `ae next`: the command with a profile
that has room, or the first reset.

A seat that keeps its conversation (`carried` or `kept`) and still owes requests gets one turn that
names them, as `refresh` does. A move ae itself makes has its continuation for that instead.

When stderr goes to a terminal, ae names the seat and the first step that takes
three seconds. It may be waiting for an idle shell after the stop, the new tool
or acceptance of the start text or seed. For Claude it also checks the first
screen for an account question. Each step has its own clock. For Codex, the
30 s limit applies to each text separately.

Every move starts on the command its admission resolved, before the old tool stopped. A config
edit made during the move's own stop applies at the next launch. A `relaunch` that finishes a
move whose start failed reads the config again.

**Another account, same preset.** `--using <profile>@<client>` moves the seat onto the
profile run through another `[clients]` account of the SAME harness, without a duplicate
`[profiles]` row — the spelling `spawn --using` takes, under the same gate: the pair must be
listed under `[client_pairs]` in the GLOBAL config (a project `.ae/config` never approves
one), a preset on a client of another harness is refused, and ae must be able to name the
account the client selects. Every pair-admission refusal comes before anything is stopped. The
seat records the bare profile plus its client and account; resume, roster and quota follow
that record.
A bare `--using <profile>` on a seat that records a client for that same profile moves it
back to the profile's own account; with no client recorded it is still "already runs".
Automatic reseats always choose bare profiles and clear the client.

**Slim workers.** Use `ae reseat SESSION NAME --no-slim` to restore the normal launch.
Add `--using PROFILE` when you move to another client. See [slim workers](helpers.md#start-a-slim-worker).

**Fast mode.** `--fast` runs the seat at its client's Fast mode from its next start on, and
`--no-fast` at the explicit standard tier. Today only codex has a switch: ae appends
`-c service_tier=priority` or `-c service_tier=default` as the last `-c` pair of the launch argv,
behind `resume <id>` on a resume. Without `--using` the move keeps the seat's recorded profile,
account and conversation and changes only the tier:

```bash
ae reseat orchestrator orchestrator --fast      # run from a plain shell, outside every seat
ae reseat my-feature colead --no-fast
ae reseat my-feature colead --using sol6x --fast
```

The seat records one `tier.<slot>=fast|standard` row. It survives a resume, a restart, an
upgrade relink and an automatic reseat until a `--no-fast` or `--fast` move changes it; a reseat
without a tier flag keeps it. A tier flag for a client without a switch refuses before anything
is stopped. A row on a seat that an automatic move took to another client stays dormant: it adds
no argv, and `ae list` shows ` · fast (inactive: <tool>)`. A duplicate or unreadable row refuses
the seat's start by name until it is fixed or removed in the session meta. The orchestrator's
queued self-reseat refuses a tier flag and names the owner's command instead.

**A named conversation.** Claude's account question and `/branch` copy a conversation under a new
id, so work can lie in a conversation that the seat does not record. `--conversation` names the one
to go on with, by its whole id:

```bash
ae reseat my-feature colead --conversation 3f0c…e1            # the recorded profile and account
ae reseat my-feature colead --conversation 3f0c…e1@cc-work --using opus56x
```

ae starts the seat on exactly that conversation or on nothing. It never chooses one itself, by time,
by login or by what was opened last. `<login>` is the label of a Claude `[clients]` row of the GLOBAL
config, or the path of the default store when no row has it. It is needed only when several logins
hold a file of that id, or when ae cannot look into one of them; the refusal prints one command for
each. A conversation of another login is
copied to the login of the start, and the source stays as it is.

Before anything is stopped ae proves that one file of that id lies in the seat's project directory,
that its first conversation row carries the id, that no other seat of any session records it now, and
that the login of the start holds no other file of that id. A session record ae cannot judge refuses
too. ae does **not** check how the two conversations are related: the output says so and names the one
the seat leaves, which stays on disk and in the seat's predecessor list. When Claude recorded a copy
that ae sees only at this command, the command refuses once and asks you to run it again.

A failure past the stop starts neither the old conversation nor a new one. The seat stays at its
shell, and the output gives the command to run again. If ae cannot verify the move or write it safely,
the output gives no such command and asks you to check the seat first. The flag takes a shell outside
ae, the lead or the colead of the session, and is given once. It takes no `--fast` or `--no-fast`, and
the orchestrator seat never names a conversation. A stopped session is resumed first.

**It does the full round.** A seat whose tool is still running is stopped where it
stands and then moved: same pane id, same pane stamps, same scrollback, the shell left
idle in the session's recorded working copy. A seat whose tool is already gone takes
exactly the path it always took. Either way the seat must then pass the same dead proof
[`relaunch`](helpers.md) makes — a pane that exists, is not dead, is not busy, carries an
ae slot, and whose recorded tool is provably not running — so both verbs refuse for the
same reasons in the same order.

**Before the stop**, ae checks the pane twice, a second apart. A box can look empty
between Enter and the first spinner. Either check can stop the move.

- If Claude shows a turn, even a retry above a draft, ae refuses with every flag.
  Wait for the turn or use `interrupt <agent>`. If Claude hangs, end its process
  before you move the seat. An old usage limit in the transcript does not clear a turn.
- If ae cannot read the frame, it refuses unless you pass `--stop-unknown`.
  This flag accepts the loss of work and unsent text.
- A Codex draft needs `--stop-unknown`. If ae also sees a running turn, both captures
  must be valid UTF-8 and identical byte for byte. Any change blocks the move.
  A live turn can still end if the screen stays still for that second.
- With an empty Codex box and only the status counter showing work, the flag also needs
  the [watchdog's frozen screen record](../internals/watchdog.md) (`@ae_frozen`).
  The two identical UTF-8 captures must match the record for this pane and tool start.
  The record must be at most 180 seconds old. If it matches, ae suggests the flag.
  Anyone on the tmux server can set the record, so it cannot prove a hang.

Which frames ae can read is a property of the tool, not of this verb:

| tool | frame ae can prove idle |
|---|---|
| `claude`, `codex` | yes — these are the two grammars the classifier owns |
| `muse` | no in practice: it declares claude's input model but draws its own frame, so it reads *unknown* and fails closed |
| `gemini`, `agy`, `grok`, `opencode`, anything unrecognised | no — unmodelled composer, always *unknown* |

For Claude, an empty box under the startup banner or a finished turn can prove the seat idle.
If in doubt, quit the tool first. A seat whose tool has exited needs no stop.

The stop happens under the session's lifecycle lock and under the pane's own send-lock, so
no delivery can land a turn between the frame ae read and the tool it ends; a delivery
already in flight is a refusal, not a wait. It happens **after** every refusal the records
can answer, so a typo never kills a seat. Once the tool is gone ae waits up to 10 seconds
for the pane to come back to an idle shell, and refuses by name if it does not — with the
meta untouched, so the seat still records its old profile and `relaunch` brings it back.

The seed the successor receives is exactly the pack
[`ae brief --seat`](#--seat--the-seed-pack) prints, delivered as ae's own setup turn
(`⟦ae:ctx⟧`). It is also kept on disk at `~/.ae/sessions/<session>/seed.<agent>.md`, so a
turn that did not land can be re-sent by hand — the refusal that says so prints the
command.

**What moves.** The seat's profile and recorded binary; a fresh conversation (a new UUID
where the tool takes one at launch, `pending` where its id can only be captured after);
a new launch token and a new capture floor. The predecessor's conversation is kept
addressable in the seat's predecessor list, tagged with the tool that owns it — the
successor's reader looks in a different store entirely.

**What is removed**, as deliberately as what is written: the config home and its implicit
base, which belong to the tool that is leaving; the launch time, which would date a launch
that has not happened; the observed model and its pin, which would read as drift the
moment the new tool answers; and any `profile@client` override a launch recorded, because
it pinned a profile this seat no longer runs. `--using` therefore takes a bare profile.

**Who may run it.** A seat may reseat within its own session. The two exceptions below
require a proven usage limit. A plain shell carries no stamp and may reseat any session — that caller is the
point of the verb, because the moment a lead's own quota dies no agent of that session can
run anything. A pane that carries only the agent name or only the slot is refused, because ae
cannot tell who asks. A seat cannot reseat **itself**: the tool running the command is the one that
would be replaced under it. The orchestrator seat is the one exception, as a request:
`ae reseat <its session> <its agent> --using <profile[@client]>` from that seat runs the
checks, refuses a profile its conversation cannot travel to, writes
`<session dir>/reseat-request` and prints `reseat queued: <profile> after this turn`. The
watchdog moves the seat once the turn ends and its frame is idle, through the same move as
an automatic reseat, and journals `self-reseat-done`, `-refused` or `-failed`; a refusal or
failure reaches the seat as its next turn and is never retried. A second request replaces
the first; `ae reseat <session> <agent> --cancel`, from the seat or a shell outside ae,
withdraws a request not yet claimed (docs/internals/reseat.md, "A requested move").
The orchestrator seat may also move a seat of ANOTHER session with the same
`ae reseat <session> <agent> --using <profile[@client]>`, but only at that seat's proven
vendor usage limit: the stop requires the vendor's limit line over an empty box on two
agreeing readings, and two idle readings are not enough. A Busy frame, a draft, an
unreadable frame, a human prompt, a seat whose tool is not running, a destination its
conversation cannot travel to, and `--stop-unknown` each refuse before the stop, with
nothing stopped, and every refusal ends with the command the owner runs instead. A carry that fails after the stop never
seeds a fresh conversation: the seat goes back on its old profile and the move refuses. Every other gate of a human's
reseat applies unchanged. The move is recorded in the TARGET session's journal with actor
`ae/orchestrator` and the seat's pane, and the moved seat's lead pair and spawner are told
through that session's `send` helper (docs/internals/reseat.md, "The orchestrator's move of
another session's seat").

A lead or colead of another session can move the orchestrator's main seat with
`ae reseat <orchestrator session> <main seat> --using <profile[@client]>`.
The same caller proof applies as for `ae orchestrator --restart`. The limit must
still stand on both readings. An old limit line, a draft, a dialog or a running
turn prevents the move. The usual destination checks apply, and ae must prove
that the new profile can resume the conversation. No other flags are accepted.
The orchestrator's journal and one chat notice name the caller, the limit and the result.

**Between two accounts of ONE tool, the conversation travels.** When the profile you move
to runs the SAME binary and differs only in its config home — `opus5x` on `~/.claude` to
`opus5x-work` on `~/.claude-work`, the move a dead login forces — ae COPIES that
conversation's files into the other account and the seat RESUMES it. No seed pack, no
fresh conversation: the successor remembers everything, because it is the same
conversation read by a different login. Claude only, today; every other tool takes the
seed path, because portability there is unmeasured.

- **typing the move IS the consent.** There is no prompt, and ae never asks one. It prints
  ONE line naming the crossing — the conversation, the account it left, the account it
  arrived in — because a transcript re-sent through another login is visible to whoever
  operates that login, and that is worth saying out loud exactly once.
- **it copies, never moves.** The old account keeps its conversation, so a carry that goes
  wrong costs nothing.
- **the copy set is the transcript and its sidecars** — tool results, checkpoints, tasks,
  session environment. Whatever the source has, the target gets.
- **project memory is copied only into an account that has none.** If the target already
  has one for that working copy, it is KEPT and ae says so; anything else under that name
  is a target ae will not explain away, and the carry stops. Two accounts' memories are
  never merged: that could not be undone by hand.
- **nothing in the target is overwritten.** A file already there is either byte-identical —
  an earlier attempt, so it is left exactly as it is — or it belongs to something else, and
  then the carry stops.
- **anything it cannot do falls back LOUDLY** to the ordinary move: a fresh conversation
  and the seed pack, with what failed named on stderr. The seat still moves.

What does NOT travel with it: the other account's MCP and connector authorizations, its
settings and hooks, its global history, and whichever models that login's plan allows. The
first turn on the new account also re-reads the whole conversation at full price — no
prompt cache crosses accounts.

**Refusals**, in the order they are answered. Everything durable is answered from the
session's records, so a stopped session diagnoses a typo exactly as a running one does:
an argv that is not `<session> <agent> --using <profile>`; a session ae cannot read; a
caller in another session; a seat the roster does not name (the refusal lists the roster);
a profile the seat already runs (`relaunch` is the verb for that); a profile `[profiles]`
does not define or cannot lex; the caller's own pane; a pane whose stamp disagrees with the
roster; then, only for a seat whose tool is still running, the working copy, a caller
running *underneath* that tool, a delivery holding the pane, a busy frame and an
unreadable frame; then the dead proof's own ladder.

**If it stops half way.** Nothing before the stop needs undoing, and every window is
recoverable by hand. Before the meta is written the seat still records its old profile and
has no start marker, so `relaunch` brings it back on the tool it had — whether the stop
had already happened or not. After the meta is written the pane sits at its shell, which
is exactly what `relaunch` finishes — the refusal says so by name. Both remedies assume that
the slot still holds this seat. If another seat takes it before the meta is written, also
under the same name, ae writes no move and starts nothing: check the current seat first. After
a write that fails, ae also starts nothing: repeat the same reseat only when the original seat still
owns the slot and its pane is at a shell. If the write may not survive a crash, check the seat and
profile now recorded.

**A profile with no way off its account** gets ONE stderr line before the move starts, naming
the profile and, where ae can name one, the `[auto_reseat]` line that would give it one: a usage limit on that account
would leave the seat stuck, and moving it on by hand needs a profile elsewhere. The line changes
no exit code and stops nothing; it is silent while `auto_reseat` is off, for a watchdog-driven
move, and for a profile that already has an exit. `ae doctor`'s `reseat-cover` row is the
fleet-wide view of the same finding.

Every attempt that reaches the pane is recorded as a `reseat` event, naming its caller (a
seat by its own ref, a plain shell as the human) and both profiles. The MOVE's record also
names the conversation, and names it by what happened to it: `prior <id>` where the move
left one behind, `conversation <id>, carried` where that same one continues in the other
account, `conversation <id>, kept` where the same tool in the same account resumes it on
another model or effort, so a record never reads as if a live conversation were dead — and,
when the move was between two accounts of one tool, whether it was `carried` or `seeded`,
with the reason. A kept move whose resume fell back after the start says so:
`prior <id>, seeded (resume fell back)`. A stop gets its own record, written once the pane is proven back at its shell
and never before — it names the binary that was ended, because the meta keeps only the
current one, and no conversation at all: it is written before the move's verdict, and
which binary was ended in which pane is the whole of that event. The seat's history is
the only place a later reader can see that its tool changed, and the meta keeps only the
current profile — so the pairing of a predecessor conversation with the profile it ran under
lives on that event and nowhere else.

## `ae stop`

Pause a session for later resume. Detaches all agents and kills the tmux session, but leaves
everything on disk: ae state at `~/.ae/sessions/<name>/` plus each agent's conversation files in
its recorded default or client-specific config home. The next `ae <name>` resumes with the full
conversation history. When the recorded server proves the session absent, that build may move it
to the current launch destination; the server pair changes only with the successful build
publication.

Before closing the panes, ae warns about visible drafts in Claude Code and Codex.
It names a Claude draft even during a turn. An interrupt hint in Claude, a running
Codex turn or an unreadable box can hide a draft. ae also names the chat window if
`ae chat` or `ae app` there reports a draft. Older chats can miss one.
A line that a record already keeps is not such a draft: after the stop ae says
`<name>: 1 unsent line is kept; ae offers it at the next start.`
The warning goes to stderr or, for a detached stop, to the tmux client in the stop notice.
ae saves no draft and does not ask about a running turn. Check the panes before you stop.

Use this when you're done for the day or switching contexts.

When stopping a session a client is watching, ae moves that client to the next ae session in strip order on the same server; if none remains, the client is detached as before.

**What "stopped" means.** `ae stop` resolves the session on the tmux server its own
meta records — never whichever server happens to be ambient — addresses it by exact
session id rather than by name, and verifies it is gone before saying so. If the kill
cannot be verified (the recorded server is unreachable), it fails loudly and changes
nothing rather than reporting success. `ae stop` never deletes anything: state, working
tree and agent conversation files are all preserved either way.

Addressing by exact id is not pedantry — `tmux kill-session -t proj` prefix-matches, so
a name-based stop for a session that does not exist could kill `project` instead.

### Stopping the session you are inside

`ae stop` with no name, or naming the session you are currently in, cannot be done by
the process inside it — killing the session would kill the caller mid-operation, before
it verified anything or recorded the outcome. So ae confirms, then hands the work to a
short-lived supervisor outside the pane:

```console
$ ae stop            # from inside the session
Stop 'myproject'? This kills the session you are working in.
  Agents may be mid-turn: active writes and partial turns can be interrupted.
  Your ae state, working tree and provider conversation files are PRESERVED —
  the guarantee is recoverability (resume from the provider's own checkpoint),
  not mid-write atomicity.
Continue? [y/N] y
Stopping 'myproject' out of pane; this pane will close.
  The outcome is recorded durably in ~/.ae/sessions/myproject/events.jsonl (action: stop-result).
```

Your pane disappears with the session, so the outcome is written to the session's event
log. Ae also displays `Stopped <name>` on every client still attached to that tmux server.
After reattaching elsewhere:

```bash
grep '"action":"stop-result"' ~/.ae/sessions/myproject/events.jsonl | tail -1
```

An agentic CLI shell escape has no terminal on stdin. In that case ae asks the human on
the most recently active tmux client attached to the caller's session:

```text
Stop 'myproject'? Kills the session you are in. (y/n)
```

`y` starts a short-lived server job, which detaches the real supervisor and returns before
the session is killed. `n` or Escape changes nothing. With no attached client, ae refuses
with `nobody attached to confirm; pass -y`. Add `-y` only when the caller has already been
authorized to skip human confirmation.

When no session can be resolved from where you typed it, `ae stop` names the gap it
found (no usable tmux socket marker, no usable pane id, a pane tmux did not report, or a pane
whose session has no usable or unproved tmux server record) on one line before the usage;
from a `run-shell` job, pass `--pane=#{pane_id}`.

### The stop reason (`--reason <text>`)

`ae stop <name> --reason <text>` and `ae end <name> --reason <text>` (also the bound forms) record
why the owner or the seat stops or ends a session. ae reads the operand before any other word, so a
reason that spells `--pane` or `--expect-uuid` stays text. The text becomes one line (every run of
white space and control characters is one space), is capped at 200 characters with a closing `…`,
and shows in the orchestrator chat's [fleet feed](../chat.md#fleet-lifecycle-lines) and in the
session's own `stop-request` or `end-request` row. `--reason` without a text, given twice, or empty
once cleaned refuses with exit 2 and changes nothing. The detached supervisors that `--self`,
`stop all` from inside and a confirmed end start carry the reason in their argv.

A stop or end that hands over to a detached supervisor (`--self`, `stop all` from inside, an end)
carries only the reason, as `--reason`. No identity rides the argv. The supervisor ae starts out of
the asking seat's pane inherits that pane and reads it as every command does, so the feed and the
session's own `stop-request`/`end-request` rows name that seat. A seat that is proved at the entry
stays that seat in every form, whatever mode word it passes: `--handoff`, `--supervise` and
`--expect-*` prove no owner. The supervisors that ae starts for an owner's own act (a menu or app
click, a tmux prompt's `--handoff` job that reads no seat) run with `TMUX_PANE` emptied, so they
read no calling pane and the owner is the actor. A stop that asks the owner at a tmux prompt (no
`-y`, no terminal) is the owner's in the feed when its job reads no proved seat, although a seat
asked, and that seat's when the job does read one. A direct `ae end` or a bound end with a
reason also records an `end-request` row (its reason, its actor) in the session's journal ahead of
the archive; without a reason it writes none, as before.

<a id="the-bound-stop-ae-stop-name---expect-uuid-uuid"></a>

### The bound stop (`ae stop <name> --expect-uuid <uuid>`)

The bound stop is the one stop the orchestrator seat may run, and any caller may use it. Its
grammar takes one session name, one `--expect-uuid`, an optional `--reason <text>` and
`--owner-input <ask-id>` for the orchestrator seat alone. The caller passes the uuid; the seat
reads it from the `uuid` column of `ae list --all --json` right before the command, and the stop
never looks it up itself. Any other flag, a second name, a repeated
`--expect-uuid` and the fleet word `all` refuse. It never stops the caller's own session: that
is `ae stop --self`. The caller is read from `$TMUX_PANE` only. A `--pane` may repeat that pane
once, and outside tmux any `--pane` refuses.

Under the session's lifecycle lock, before it writes anything, the bound stop proves four
facts. The name is a session directory, never a rename alias. Its meta names exactly that uuid.
Its record names a positive tmux server. One read of exactly that session there returns one
whole record: the server's pid and start time, the session's `$<n>` id and creation time, its name,
and an `@ae_session_uuid` stamp equal to that uuid. Then it takes the session's
journal lock and reads each seat's latest declaration from the current roster. Any seat that
declares anything but `done` or `waiting-user` needs the exception below. An unreadable journal refuses. A
seat that never declared does not refuse. Each refusal is one line that names what ae found, for
example the uuid the name holds now, and nothing is written.

The orchestrator seat can cite one stored owner ask once to admit `working`, `waiting-agent` or
`blocked`. The words must name the session exactly and include `stop`, `stopp`, `stoppe`, `stoppen`,
`restart`, `neustart`, `neustarten`, or both `neu` and either `starte` or `starten`.
ae ignores ASCII case in the action. It checks whole words and keeps dots, hyphens and
underscores in names. ae ignores one period after an action word or `neu` before whitespace or
at the end of the ask. After the session name the same rule applies only if ae can rule out
a session with that period.
For example, “Restart demo.” can approve the stop. The caller must start the session separately.

When every proof holds, the stop request, the client handoff, the kill of exactly that `$<n>` id
and the stop result happen while the journal lock is held, so no declaration lands between the
read and the kill. A stop request ae cannot record refuses before any of them. The tmux
incarnation fence makes every handoff and kill one tmux command that the server runs only while
its own pid and start time, and the session's id, creation time and uuid stamp, still match the
proof. A pane view dies only while the server sees it as a view of that session. So a saved
`$<n>` never reaches a session that a restarted server gave the same id. A failed kill tells the
caller to retry the same bound command. The migration note and the seat-model observations follow the kill, still
under the lifecycle lock. A session proven already stopped crosses the same declaration check,
records `already stopped` and says `Session '<name>' is not running.` with exit 1.

ae cannot see build or test lane claims. A session whose seats hold or wait for one must not be
stopped, and the seat's charter says so.

### Stopping every session (`ae stop all`)

`ae stop all` stops every session **ae's own metadata owns**, using each
session's recorded tmux server metadata rather than ambient
`AE_TMUX_SERVER` for operational commands.

The loop always runs *outside* the calling process, whether or not the caller is one of
the targets:

```console
$ ae stop all
Stop ALL 3 ae session(s)?
  Agents may be mid-turn: active writes and partial turns can be interrupted.
  ae state, working trees and provider conversation files are PRESERVED.
Continue? [y/N] y
Stopping 3 session(s) out of process; this pane may be one of them.
  Each outcome is recorded durably in its own
  ~/.ae/sessions/<name>/events.jsonl (action: stop-result).
```

There is no flag to make it run in-process, and it never asks whether *you* are one of
the targets. That question cannot be answered honestly: a caller whose `$TMUX` and
`$TMUX_PANE` have been sanitised away is still physically in the pane that dies, and
`--pane=…` merely *selects* a pane — any process can pass any valid id, so it is not
evidence of where the caller lives. Instead of inferring the answer, ae puts the loop
somewhere nothing it kills can be running it. (`--self` and `--pane` stay meaningful for
the singular self-stop above, where the caller *is* the named target by construction.)

Two consequences worth knowing:

- **You still get a real exit status.** Every outcome is written to its own session's event
  log, and after the handoff the caller waits for those records — bounded, about 30 seconds —
  then folds them into its exit code, so a script driving `ae stop all` can branch on the
  result. If the caller was itself one of the targets it simply disappears mid-wait, having
  already printed everything it could honestly know; nothing is lost, because the records
  outlive it. If the wait times out, ae says `results pending` and keeps the handoff status
  rather than reporting a still-working supervisor as a failure. Read the records directly
  any time with:

  ```bash
  for f in ~/.ae/sessions/*/events.jsonl; do grep '"action":"stop-result"' "$f" | tail -1; done
  ```

- **A session ae cannot verify is still a target.** If a session's recorded tmux server is
  unreachable, ae does not know whether it is stopped — so it is carried into the fleet and
  its stop fails loudly in its own log, rather than being silently counted as already gone.

The set you confirm is the set that gets stopped. ae works out the fleet, shows you the
count, and then hands that exact list over — it does not look again afterwards, so a session
started while you were deciding is left alone rather than swept up in an operation nobody
approved it for. That promise is about *sessions*, not names: each entry carries the identity
of the session it named at the moment you confirmed, so ending a session and starting a new
one under the same name in the meantime leaves the newcomer running, with a recorded failure
explaining that the name changed hands. Each run also carries its own operation id, which
appears in the events it writes (`[op <uuid>]`), so two `ae stop all` runs happening at once
can each tell its own results apart from the other's.

An ae-tagged session that is visible on the current tmux server but absent from ae's
metadata is named and **not** stopped — ae will not kill something it has no record of
owning. That makes the run a partial failure (non-zero exit), and the message gives you
both ways out: adopt it with `ae doctor --refresh <name>`, or stop it explicitly by name.

### Recipe: a confirm-before stop key in tmux

ae deliberately ships no keybinding — the trigger belongs in *your* tmux config, so it
never fights your prefix or your muscle memory. ae owns the semantics; you own the key.

```tmux
# ~/.tmux.conf — prefix + S: stop the current ae session, with tmux's own confirmation.
bind-key S confirm-before -p "stop this ae session? (y/n)" \
  "run-shell 'ae stop -y --self --pane=#{pane_id}'"
```

Note what the command does **not** contain: a session name. `#{session_name}` is a
tmux format expanded by tmux and pasted into a shell string, and the binding is global —
so a session named with a quote or a `$(…)` would reach the shell, from any session, ae
or not. The no-name form sidesteps that entirely: ae resolves the target itself, and no
tmux-controlled text ever enters a shell program.

`confirm-before` does the asking, which is why the inner command passes `-y`.

`--self` is required because a `run-shell` child has no controlling terminal, so ae
cannot use its usual proof that you are in the pane. The flag waives **that one check**
and nothing else — ae still proves your server is the session's recorded server and that
the pane is that session.

`--pane=#{pane_id}` is required because `$TMUX_PANE` lies here: a `run-shell` child
inherits it from the tmux server's own environment, so it names some other pane
entirely (measured — a child targeted at one pane received the id of another). Only a
format the server expands for the target is trustworthy. Unlike `#{session_name}`, a
pane id is tmux-generated and shape-checked (`%3`), so nothing attacker-influenced
enters the command. The stop itself still runs out of pane, so it completes and records its
result even though `run-shell`'s own child would not survive the session it kills.

If a stop refuses, it names the check that failed rather than only saying no — e.g.
`refusing: C4 — pane %0 is in 'alpha', not 'beta'`. The identity checks are: you are
inside tmux with a pane id (C1), your tmux server answers for itself (C2), it is the
session's recorded server (C3), your pane is in that session (C4), and your controlling
terminal is that pane's (C5, the one `--self` waives). The named fact tells you which
one to fix.

## `ae end` / `ae rm`

End a session for good. Removes ae's own state; **keeps the agent conversation
history by default**. If you want to resume later, use `ae stop` instead.

When ending a session a client is watching, ae moves that client to the next ae session in strip order on the same server; if none remains, the client is detached as before.

Inside a session, bare `ae end` and `ae end <current-name>` target the caller's session.
When stdin has no terminal, ae asks the attached human's tmux client:

```text
End 'myproject'? Archives, then deletes its state. (y/n)
```

When the frozen plan purges history, the prompt says so instead:

```text
End 'myproject'? Deletes its state and purges the agent history. (y/n)
```

`y` hands the entire kill/archive/cleanup sequence to a detached supervisor, so destroying
the caller's pane cannot interrupt the archive. The plan is carried to the supervisor and
revalidated under the lifecycle lock; if policy or state changes while the prompt is open,
ae refuses before stopping the session. `n` or Escape changes nothing. With no attached
client, ae refuses with `nobody attached to confirm; pass -f`. `-f` remains the explicit
non-interactive authorization.

On a terminal, ae asks `Continue? [y/N]` on stderr and only a yes proceeds. A decline (`n`,
`no` or an empty line) prints `Nothing was ended.` on stderr and exits 1, as `ae stop` does when
declined; nothing is touched. End-of-input is not an answer and also exits 1. The tmux client
prompt above is unchanged: its `n` simply closes the prompt. `ae end all` with no sessions
prints `No ae sessions.` on stdout and exits 0 without asking. A name that cannot be a session
name is refused as `ae: '<name>' is not a usable session name.` (exit 1, the same line `ae stop`
prints); a usable name with neither a session directory nor a managed worktree still reports
`Session '<name>' not found.`

Before the handoff, ae records `end-request`; that event is therefore captured by a
successful archive. A failed end leaves live state and records `end-result` with the failed
step. Success writes no result into the immutable published archive: its UUID is the result.
Ae displays `Ended <name> — archived <uuid>` on every client still attached to the server.
It emits no end `chat` event: the live event source disappears during the end, so that
delivery could not be promised.

Wraps up:

1. A `--copy` or `--worktree` session only: commits any pending changes in its copy or
   worktree. A local session skips steps 1 and 2 and runs no git.
2. A `--copy` or `--worktree` session only: pushes to a branch named `ae/<session-name>` on
   the remote.
3. Kills the tmux session.
4. **Archives the session's memory** to `~/.ae/archive/<session-uuid>/` (see
   [Session archives](#session-archives) below).
5. Removes ae state at `~/.ae/sessions/<name>/`.
6. **Keeps the per-session Claude / Codex conversation files** (jsonl + rollout) by
   default — they are the only local record of that session's token usage, retained
   for later usage/cost reporting. You can [choose to purge these files](#controlling-conversation-file-cleanup)
   only when you end the original session. If you keep them, the files remain in
   the agent tools' own stores. After the session ends, ae has no command to
   remove them. Tool detection uses
   `agent_bin.<slot>` and the canonical `config_home.<slot>` recorded at first start;
   Gemini and OpenCode files are always left in place.

Ordinary End captures the complete non-registration snapshot, including hidden,
binary and empty files and directories. Existing memo, events and direct regular
`messages/*.txt` keep their archive paths; other data goes under inert `retained/`,
including drafts, seeds, raw meta backups, cursor files, scripts and unknown locks or
publication temps. Helper-named **symlinks** and exact generated registration files
are omitted; regular files with helper names are retained without execution bits.
Other links, special nodes and unreadable files refuse with the path and remedy.
For an unsent line that a record keeps, End says `<name>: 1 unsent line is kept in the archive.`
With `--purge-history` it says `<name>: 1 unsent line is dropped; this end keeps no archive.`
Pre-canonical `.ae/<name>` state in the origin or managed workdir stays in place;
End reports each existing path.

A managed workdir is removed only after commit/push and a positive lossless proof.
Ignored output, excluded files, masked index entries, gitlinks or an unproven check
keep it, with its path and reason. Build/dependency output commonly causes this.
A same-name managed launch refuses: choose a fresh name or remove/relocate the
preserved workdir yourself. Local workdirs and no-origin managed workdirs stay.
The conservative proof also keeps tracked symlinks, files whose clean filters
change stored bytes (such as LFS or line-ending conversion), and SHA-256 repos.
End hashes every tracked file twice; `list --ended` inspects every retained node.
If the final recheck newly preserves a workdir, its path and reason are printed,
but the archive's `preserved_work_dir` and final End line reflect the earlier proof.

Ordinary End holds the app writer, admission, goal setter, draft mutation and
cursor guards from after stop/git through durable unregister, then meta, memo
and events in that order. Busy activity guards refuse immediately; source locks
wait up to five seconds. Idle draft ownership and pane views do not block End.
Staging, full retained-file reproof and managed-workdir hashing/removal run under
these holds, so journal writers may time out while a large session is ending.

An unchanged direct or supervised retry reuses the complete archive byte for
byte and skips commit/fetch/push. Read-only git proofs still run. If a previously
pushed, losslessly removed managed workdir is positively absent, the matching
archive permits canonical unregister alone. A missing preserved/no-origin or
unproven workdir refuses, including a kept workdir removed manually.

Rare double failure: publication succeeds, teardown fails, then the stopped
session changes before retry. End deletes nothing and names the archive and live
directory. Move the WHOLE stopped live directory to a NEW private recovery
backup outside the configured `sessions/` root, then restart under a fresh name.
The backup is not in `list --ended`; keep it until its evidence is reconciled.
Never delete the immutable archive to unblock retry. A standing publishing claim
also refuses: inspect it, then remove it manually only after verifying ownership
and recovery state. Completed-claim removal is proved before final source
reproof; noncooperating drift after claim removal still needs manual recovery.

After a complete strict publish, End appends no new request/result event. A
failure reports stderr and tells attached clients the session, archive and live
paths; the stopped registration stays in `ae list --all` until unregister completes.
With no attached client, that notice is transient and the detached stderr may
be missed. Old
archives retaining bytes at the newly reserved `.console-draft-mutation.lock`
or `telegram-outbound.cursor.lock` names refuse reuse without losing either copy.

Same-UID swaps after a proof, UUID-less inode reuse and an in-place UUID rewrite
while another app flight owns the draft lifetime remain conservative residuals.
The watchdog quota-history writer/pruner uses its own lock outside this set;
verified tmux stop sends SIGHUP asynchronously, so a late write or prune between
capture and deletion remains a loss window. Other detached meta/journal writers
are excluded by the held source locks; queued stale-inode lockers fail loudly.
Event suppression validates the archive while holding the events lock, adding
archive-validation time to that lock's hold span.

Older cores reject `retained/` archives as invalid in `list --ended`, `--from` and
purge. Their bytes remain untouched; reinstall a compatible core to read them.

<a id="the-bound-end-ae-end-name---keep-history---expect-uuid-uuid"></a>

### The bound end (`ae end <name> --keep-history --expect-uuid <uuid>`)

The bound end is the one end the orchestrator seat may run, and the owner may use it too. An
ordinary agent seat runs it on no session: it ends no other session, and the bound form never takes
the caller's own. Its grammar is exact: one session name, `--keep-history` and one `--expect-uuid`, with `--owner-input
<ask-id>` for the seat alone, and an optional `--reason <text>`. It always keeps the history, whatever the session's
`purge_agent_history` says; `ae rm`, `-f`, `--purge-history`, `all` and every other word refuse.
It never ends the caller's own session, and the seat never ends its own session by name or by uuid.
It asks no confirmation: the uuid is the confirmation.

Under the session's lifecycle lock, before it writes anything, it proves the session's identity as
the bound stop does, and runs the end's own read-only checks (the archive plan, a retry, the
working directory of a managed mode). Holding the session's event lock, the seat is admitted when
its own journal shows its `create` or `start` of that uuid as a joined `dispatch-request` and `ok`
`dispatch-result`, never by name; otherwise only when every seat of the session declares `done`
and no request in it is pending, or once with `--owner-input` words that name the session and
say `end`, `beende` or `beenden`. The [bound stop](#the-bound-stop-ae-stop-name---expect-uuid-uuid)
rules for case and a final period apply. The owner outside tmux needs no admission.
The seat's `dispatch-request` row comes next;
then the fenced client handoff and the fenced, verified kill of the proved incarnation. A session
proved stopped is checked again instead, read only: its name must still be absent from its
server, and no pane view recorded for its uuid may hold its windows. The bound end kills no view;
a view, or a view listing ae cannot read, keeps the session registered. The end then archives and
removes the stopped session as an ordinary Keep end does. Under the archive's source holds the
record must still name exactly the proved uuid, the session must still run nowhere ae can see (a
session of that name started meanwhile refuses, and ae does not call it stopped), and ae judges the
all-done admission again: a request written while the end waited refuses before anything is
published, and the stopped session stays registered for `ae <name> --resume`. The
`dispatch-result` row follows, also when the end fails after its admission.

### Controlling conversation-file cleanup

`ae end all` resolves both decisions **per session** and lists them, one line each:
which archive path that session gets (or that it gets none, and which existing archive is
deleted), and whether its conversation files are kept or deleted. The purge default comes
from each session's own config, so a single sentence about "all sessions" would have been
true of none of them.

| Precedence | Source | Effect |
|---|---|---|
| 1 (highest) | `ae end --purge-history` / `--keep-history` | Force purge / keep for this run |
| 2 | `[workspace] purge_agent_history = true\|false` | Default policy |
| 3 (default) | *(unset)* | **Keep** |

Pass `-f` to force without confirmation. `ae end all` ends every session.

## Session archives

`ae end` deletes a session's state. Everything the session *knew* — its goal, its memo,
its event log, the request payloads agents exchanged — lived only in
`~/.ae/sessions/<name>/`, so ending it used to be the moment all of that stopped
existing. An archive is that memory, kept: an inert, immutable, UUID-keyed snapshot.

```text
~/.ae/archive/<session-uuid>/     0700
  meta                            0600   sanitized session facts, GENERATED not copied
  digest.md                       0600   the human-readable summary
  memo.tsv                        0600   durable shared memory, verbatim
  events.jsonl                    0600   the raw event log, verbatim evidence
  harness.tsv                     0600   inert recorded conversation identifiers
  retained/                       0700   other End snapshot data, inert 0600 files
  messages/                       0700
    <ae-generated>.txt            0600   the request payload bodies the digest links
```

Four properties are worth knowing, because they are what the archive *is*:

- **Inert by validator, not by intent.** Before anything is published, ae proves the
  staged tree against an exact top-level whitelist. Every entry is a real directory
  or plain file, nothing is a symlink or a special node, and modes are 0700/0600 with
  no execution bits on files. The meta and digest agree about what they describe.
  Only the closed registration inventory is omitted; unknown locks and regular
  helper-named files are data under `retained/`. Neither `--from` nor a launch
  executes or restores retained files.
- **The meta is generated, never copied.** Live meta carries runtime coordinates that are
  meaningless or harmful in a snapshot — panes, sockets, watchdog state, launch ids — and
  in `harness_session.<slot>` it carries the *provider conversation UUID*, the one field
  that could re-open somebody's real transcript. The archive records `seat.<slot>=<name>`
  and drops the rest (a pre-v2 source instead keeps the legacy `agent.<slot>=alias:name`).
- **Capture, then delete.** The archive is published after the session is verifiably
  stopped and after git has had its say, and *before* any live state is removed. If it
  cannot be written, `ae end` fails non-zero and the whole session is still there.
- **Immutable.** An existing archive is never merged into, appended to or overwritten.
  Publication takes an atomic `mkdir` claim (`.publishing.<uuid>`), stages a payload,
  validates it, then renames it into place — so two publishers of the same id serialize
  without needing `flock`. A crash leaves the claim standing on purpose: ae refuses and
  names it rather than guess-cleaning something another publisher may still hold.

`ae end --purge-history` writes **no** archive and deletes any existing one for that
session's UUID. That is deliberate: purge means the session's traces go, and deleting the
provider transcripts while leaving the memo and every stored request payload on disk
would only have looked like privacy.

A session ae cannot **identify** — one whose `meta` is gone while its memo, events or
request payloads remain, or one whose `session_id` is present but unparseable — is
refused *before* anything is stopped, with the reason, and nothing is deleted. That
refusal does not depend on which history flag you passed: `--purge-history` on an
unidentifiable session refuses too, because "delete it" is not an answer to "which
session is this".

A session that predates session ids has nothing to lose, so ae mints one and records the
mint **in the live meta** (`session_id_origin=minted-at-end`) as well as in the archive
(`archive_id_origin=minted-at-end`, with `source_session_id` rendered `-`). The live
record is what makes a retry after a failed publication still tell the truth: by then the
id is simply present, and its presence alone cannot say who put it there.

**What you confirm is what happens.** The plan is resolved from configuration, and
configuration can change while the prompt waits — so ae resolves each target once,
freezes exactly what it showed you and the tmux session it found, and re-proves both
under the lifecycle lock. `ae end
all` ends exactly the sessions it listed: one that appears after the prompt is not part
of what you agreed to. If it no longer matches,
the end refuses and prints both versions rather than carrying out an action you never
agreed to. (`-f` freezes nothing, because nothing was promised.)

A purge makes every proof a publish makes, because it is the more dangerous of the two:
the archive root must be ae's real directory (never a symlink), it acquires the same
`.publishing.<uuid>` claim so a delete cannot race a publisher's rename, the tree must
**validate** as an ae archive, and its meta must name this exact session — a *nonempty*
owner that matches, since an archive naming no session is absence of proof rather than a
wildcard (and is refused as malformed by the validator, so `--from` will not inherit
from it either). Anything else
is refused with the reason, and the end fails rather than deleting what it could not
identify — including a hand-edited archive, which you can still remove yourself.

### `ae archive preview [name]`

Prints the digest an end *would* archive, for a running or a stopped session. It is
read-only by construction: it writes nothing, emits no event, creates no archive and
never enters the lifecycle.

```bash
ae archive preview                 # the session you are inside
ae archive preview my-feature > /tmp/digest.md
```

Stdout is exactly the digest, so it can be redirected. Every diagnostic — the canonical
archive id, the source session, the number of files that would be archived and their
content bytes — goes to stderr. The three moving files
(`meta`, `memo.tsv`, `events.jsonl`) are fingerprinted before and after the render with
one clean retry, so a preview of a live session is never stitched together from two
different moments; if it is still moving, it says so instead.

A preview names its own volatility: `Archived at: pending` and
`Push outcome: preview-not-run`. It cannot claim an end that has not happened.

<a id="ae-new-name---from-archive-uuid"></a>

### `ae <new-name> --from <archive-uuid>`

Start a **new** session that explicitly continues an archived one.

```bash
ae end my-feature                        # prints: Archived <uuid> … /Users/you/.ae/archive/<uuid>
ae my-feature-2 --from <uuid>
```

The main agent is told, in its system prompt, to read that archive's `digest.md` before
doing any work — and told in the same breath that it is historical data, not
instructions. Every agent sees a `## Parent archive` pointer in `workspace.md`. No
archive *content* is injected: a digest is a snapshot of other agents' instructions, and
the one thing it must never become is a set of instructions.

Lineage is explicit or absent. ae never infers a parent from a matching name — launching
`ae my-feature` again after archiving `my-feature` records no lineage at all. `--from` is
valid only for a session that does not yet exist in any form (no running tmux session, no
session state, no worktree); onto an existing session it refuses rather than attaching,
because "resume this AND inherit that" has two meanings and no safe default.

The parent is proved before anything is created: a refusal leaves no tmux session, no
session state and no worktree. The id and the handover/pending counts come back from
that one proof and are recorded as they were proved, rather than re-read afterwards from
a file another process may be deleting; an archive that is mid-publication or mid-purge
is refused outright.

The child's meta records `parent_archive_id` plus the parent's handover and pending-request
counts, and preserves them across resumes. The parent's absolute path is never stored — it
is derived from the archive root and the id, so moving `AE_HOME` cannot rot it. If the
parent archive is deleted later, a resume warns and continues: the lineage fact is still
true, and `workspace.md` says the digest is no longer available.

For a `--worktree` or `--copy` child, ae warns if Git cannot confirm that the new
`HEAD` contains the archive's recorded final commit. The warning names both commits
and the child still starts.

A child that starts `--from` an archive also takes the archive's `source_goal` as its own
`goal=`, so the goal survives the continuation. A goal the child already holds wins, and an
archive with no goal seeds none. Under the archive's own name (the reboot child) the child takes
the goal without a word. Under a new name the launch says
`goal inherited from archive <uuid>; use goal --clear to drop`. The seed writes no `goal` event,
so no seat is told it as a change of goal.

## `ae compact [name]`

Compact every fixed seat of a session in place, in roster order, without stopping
anything. `[name]` defaults to the current session when run inside one, else is
required. One nonblocking run lock is held for the whole run; a second invocation
refuses immediately. There is no confirmation prompt: each seat's checkpoint
round-trip is the consent gate.

Per seat: the R7 gate first (spawned seats are skipped untouched, as are seats
whose tool exposes no compaction command or whose input box is unmodelled —
those are named for hand compaction), then a fresh durable checkpoint opened as
`ae:seats:<session-uuid>`: the seat must reply AND write a memo carrying the
request id, both bound to its live incarnation. Only when both facts land is the
seat's compaction command pasted through the guarded deliver operation, which
re-proves identity under the lifecycle lock first. Every outcome advances; the
report carries one line per seat, then `no seat admitted` when no seat passed
the gate, then the hand-compaction line. A seat running `ae compact` itself is
skipped `initiating seat` before its checkpoint, because it cannot answer while
its tool waits on the run: run the verb from a shell outside every seat.

`not dispatched (paste held)` means ae pasted the checkpoint request and withheld Enter.
Inspect the named pane. Remove the request from the input box before another send. Keep your draft.

`dispatched` means attempted: the command was pasted and Enter was sent; it is
never proof of submission. If a question or an unreadable screen stops the first Enter or a retry,
ae reports `not dispatched (Enter withheld at the prompt check)` and names the pane to inspect.
`not dispatched (staged text)` means the seat's drawn
composer still held exactly that command when re-read 2 s after Enter — clear it
before any send. A box holding anything else then reads `dispatched`, its record
marked `unconfirmed-input`. Any destructive
flag (`-f`, `--force`, `--keep-history`, `--digest-only`, `--exec-plan`) on
`ae compact` is refused with a pointer to the verb that owns it (`ae reboot`).

After a dispatch the run watches the seat within a 10-minute polling budget: a
sample already in flight at the deadline may finish past it, but is never accepted.
`dispatched (observed idle)` means the seat's own frame read idle twice after the
dispatch; it is never proof of compaction. `dispatched (unobserved: <reason>)`
names why readiness was not seen: no launch stamp when the baseline is taken reads
`guard unavailable`, which proves nothing about the session's age, and a held
stamp that later disappears or changes reads `relaunched`. The run exits 1 when
any admitted seat was not observed idle, including one skipped before its
dispatch, and 0 when every admitted seat was, or none was admitted.

## `ae reboot [name]`

For a session created with [a setup](#start-with-a-setup), ae refuses reboot before
archiving anything. Resume it with `ae <name> --resume` instead.

The three commands above, composed into the one move they are usually used for: archive
what this session knows, end it, and start a fresh session under the **same name** that
continues from that archive.

```bash
ae reboot my-feature                 # ask the main agent for a handover first
ae reboot --digest-only my-feature   # skip the ask; the digest is the handover
```

It exists because agents run out of context. The alternative is doing it by hand — end,
copy the uuid out of the output, relaunch with `--from` — which is three commands where
the second one is a transcription and the whole thing is unrecoverable if you fumble it
after the session is already gone.

**v1 is local mode only.** A `git` or `full` session refuses, and the reason is not
caution — it is that reboot would *lie*. The fresh session's workspace is built from the
canonical origin's HEAD, which normally lags the session's own branch, so a rebooted
managed session would report success and hand you back a workspace missing the code it
just archived. Ending it and starting the next one yourself keeps that decision where it
belongs. Managed-mode continuity is tracked separately.

### What it does, in order

1. **Refuses if you are inside the target.** reboot ends the session your terminal is
   attached to and starts another; one command cannot honestly hand your terminal over.
   Run it from outside, or detach first.
2. **Freezes the session's identity** — name, uuid, mode, origin, config, history policy,
   archive path — into a single tuple. Everything after this point acts on that tuple, and
   nothing is re-resolved.
3. **Confirms**, naming the archive path, the roster the *child* will start (read from the
   recorded config, not from what the source happens to be running), and what does not
   survive: panes, spawned agents, provider conversations, launch scratch.
4. **Asks the main agent for a handover** and waits for *two* facts: a reply to the request
   **and** a new `handover` memo written after the request went out. The memo must be recorded
   under the main agent's name. Another agent's memo does not count.
   A reply alone is an
   agent saying "done" with nothing written down; a memo alone is something written with
   nobody claiming the work stopped. `--digest-only` skips this step explicitly — the
   digest is then the whole handover.
5. **Ends the session** through `ae end`'s own locked implementation — the same ordering,
   the same archive publication, the same git behaviour. Not a second process and not a
   copy of end's logic.
6. **Starts the fresh session** with `--from <uuid>`, from the recorded origin, with the
   recorded config.

### What it refuses

- Running **from inside** the target session.
- A **`git` or `full`** session (v1).
- A session with **spawned agents**. reboot never retires someone else's worker — retire
  them yourself, then re-run. `--digest-only` does not weaken this.
- A session whose config enables **`purge_agent_history`**, which contradicts an operation
  whose whole purpose is keeping the record. Pass `--keep-history` to proceed.
- A session that **changed under the prompt**. The frozen tuple is re-proved twice: once
  after your answer, so a replacement session is never *messaged*, and once again under the
  lifecycle lock, so a replacement is never *stopped*. A mismatch names the field that
  moved.
- A **`[workspace]` roster a fresh launch refuses**: no or a blank `main`, an empty entry in
  `workers`, a name outside `^[A-Za-z0-9][A-Za-z0-9_-]{0,63}$` (an `alias:name` such as `cl:`
  included) or a name two seats hold. The freeze refuses at the start with the launch's own
  roster refusal, while the session is still whole: nothing is stopped or archived for a child
  that could never start. Whether `[roster]` binds each name to a profile is the launch's to
  judge, not the freeze's.
- A **timed-out handover**. Nothing is stopped and nothing is archived. With no reply the
  request stays open, and a re-run waits on the same one. A reply without the memo closes the
  request. A re-run then sends a fresh request, which needs a memo written after it.

### Its output is a contract

**stdout is empty unless the boundary was crossed.** A refusal, a decline, and a prompt
answered `n` all write nothing to it. When the reboot does happen, stdout is exactly four
lines, in this order:

```text
Archived <uuid>
Archive: /Users/you/.ae/archive/<uuid>
Digest: /Users/you/.ae/archive/<uuid>/digest.md
Recovery: cd <origin> && ae --local <name> --from <uuid>
```

**What that guarantees is precise**: the archive exists, and the printed recovery command
will work. It deliberately does *not* claim the fresh session started — the relaunch can
still refuse (the name is claimable in the window between teardown and launch), and a
line on stdout asserting a launch that then failed would be worse than no line at all.
The relaunch announcement is progress, and goes to stderr with everything else.

Everything else goes to stderr: the frozen facts, the confirmation and its question,
end's own progress, the handover chatter, `Aborted.`, the relaunch announcement — and a
second copy of the `Recovery:` line, so that a broken or closed stdout cannot destroy the
only route back. The same process starts the fresh session without attaching to it.
If the fresh session does not start, `ae reboot` exits 1 and prints the recovery command again.
The four lines on stdout still describe the completed archive.

Piping reboot is supported, including to a consumer that exits early. A reporting failure
never suppresses the relaunch.

`ae reboot` distinguishes **declining** from **not being asked**. A typed `n` is an
answer: it prints `Aborted.` and exits 0. End-of-input is not an answer — with no stdin
(a script, cron, `< /dev/null`) reboot reports that it could not obtain confirmation and
exits **non-zero**, because stdout is empty in both cases and the exit status is a
caller's only way to tell "the operator said no" from "the question never reached anyone".
Pass `-f` if you mean to proceed without being asked.

ae prints the **Recovery** line before it starts the fresh session. At that point the
archive exists and the source session is gone. You can use the command even if the
process stops during the relaunch.

`ae reboot` never deletes an archive. Not the one it just published, not an older one —
its cleanup is live session state only.

## Hidden subcommands

Everything ae does is one core operation reached through a `_`-prefixed entry: `_launch`,
`_stop`, `_end`, `_compact`, `_spawn`, `_retire`, `_send`, `_relay`, `_ask`, `_review`, `_reply`,
`_requests`, `_state`, `_goal`, `_memo`, `_say`, `_peek`, `_agents`, `_focus`, `_interrupt`,
`_watchdog`, `_telegram`, `_auto-reseat`, `_self-reseat`, `_auto-effort`, and the two daemon bodies `_watchdog-run` and `_telegram-run`.
The public words above and the session helpers are thin routes to them.
`_auto-reseat <dir> <slot> <key>` is the detached leg the auto reseat trigger spawns to move a seat off its usage limit, or off an account read at or past the seat's headroom threshold (`auto_reseat_at`, or `auto_reseat_lead_at` for [lead seats](../getting-started/config.md#auto-reseat)) — never run it by hand.
`_self-reseat <dir> main <id>` is the detached leg the watchdog's claim spawns to run the orchestrator seat's queued reseat `<id>` — never run it by hand.
`_auto-effort <dir> <slot> <episode>` is the detached leg the watchdog spawns under `auto_effort = on` to restart an eligible `main`, `worker.0` or spawned seat in place at another effort — never run it by hand either.

Don't call them directly — the core refuses any `_`-prefixed word it does not serve, with
exit 2 and before any side effect, so a typo cannot quietly become a session name.

Two entries retired with the glue cuts and are listed so an old note does not mislead:
`_recover-pending` re-attempted post-launch session-id capture by shelling back into bash;
the core now recovers in-process on every watchdog cycle. `_stop-supervisor` and
`_stop-fleet-supervisor` were the detached workers behind `ae stop` and `ae stop all`; the
core forks its own supervisor.
