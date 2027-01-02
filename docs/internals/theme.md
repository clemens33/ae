# The session look

ae draws its own sessions: two status lines, a terminal title, named agents in
every window entry, a title on every pane border, and a style for the menu the picker opens. All of it is
**session-scoped**. A tmux server can hold ae sessions and your own side by
side, and yours keeps your theme.

`src/l2_model/theme.rs` is pure — colours, glyphs and format strings in, format strings
out. Who writes them and when is the launch's and the watchdog's business.

## Three rules

**Opt-out, not opt-in.** `[workspace] theme = off` leaves `status-format`, the
pane borders and the menu styles exactly as your own tmux configuration left
them. ae still publishes every `@ae_*` value, so a hand-written `status-right`
can carry ae's facts in your own layout. `motion = off` freezes the working `●`
at its accent colour. Both knobs are session-scoped like everything else here.

**Session-scoped, never global.** `status`, `status-style`,
`window-status-separator`, `set-titles`, `set-titles-string` and the two
`status-format` indices are session options, so
ae writes them on its own sessions. The pane borders, the window entries and the menu and popup styles are
**window** options — measured on tmux 3.7b, `set-option -t <session>` on one of
those lands on that session's *current* window and silently leaves the others on
the global table — so ae stamps each window individually and never touches `-g`.
The launch also stamps, by main-pane ID, a session-scoped `client-session-changed[0]`
hook guarded by its captured session ID that selects the lead window and pane by
pane id; it is a focus rule, not a look option, and is present when `theme = off`
too. It touches index 0 alone: the watchdog's cycle batch owns index 9 of the same
hook, a `wait-for -S` on the session's wake channel, and is no look option either.
In a lead pair the launch also stamps a window-scoped resize hook. Neither
hook is ever stamped by name or globally. Input rules cannot be
session-scoped: on a positively selected ae-owned server, launch binds
`prefix a` and `prefix v` and installs one capability-canonical status map
plus the no-select `copy-mode`/`copy-mode-vi` wheel map. That map also binds root
`F12` and `C-]`, which detach only the client the session's `@ae_view_client` names (the
`ae app` seat view outside tmux) and send the key on for every other client. tmux 3.5+ uses
`MouseDown1Status` and `MouseDown3Status` for menus and removes stale Up
bindings. On either capability, ae removes tmux's stock right-click pane,
window, and session menus, while keeping its own `MouseDown3Status` action.
tmux 3.4 keeps window and session navigation on Down but makes menu
ranges no-ops there; `MouseUp1Status` opens the picker and `MouseUp3Status`
opens the picker or session context menu, exactly once after release.
The context menu targets the clicked session's current window; its Flip action
swaps an unzoomed two-pane window. The guard's format hashes are escaped
through menu construction, so pane count and zoom are read when the row is
chosen, not frozen when the menu opens. With a launcher the binding draws
nothing itself: it hands the same seven captured facts to the read-only
`_session-menu show`, which proves the click (server identity and client pid)
and draws the root centred on the invoking client. Every source is read
BEFORE that one final clicker proof, so the fit and the draw use the live
dimensions the proof returned and nothing reads the world after it; the root
refuses neither enrichment nor fit — it reselects full → facts-dropped →
rows-dropped → status-only → today's exact floor (title, Flip, Stop), and below
the floor tmux trims the way it always has. A draw tmux itself refuses is still
reported and exits nonzero. The root it draws is a facts block
(mode/dir/source/branch, `unrecorded` never a guess) above the declared states
— the newest declaration per roster actor, at most three, with a truthful
age and a reason clipped by the one `event_text::display_cell` projection — and
a correlation gap is named rather than filled: `state: unavailable (…)` for a
missing, invalid or mismatched identity and `state: unreadable (events: …)` for
a container that exists and cannot be read. Between the states and Flip sit three
keyed rows, `Activity…`, `Memos…` and `Board…`, each re-invoking the same `show` path
with one new word (`--activity` / `--memos` / `--board`): same seven facts, same final
proof, no new binding. Each opens a read-only dialog shaped like the settings
quota dialog — keyless informational rows, one blank separator, `Close` — with
the newest 30 activity records (`state`, `done`, `goal`, `spawn`, `retire`,
`relaunch`, `reseat`, `ask`, `review`, `reply`, `watchdog-start`, `watchdog-stop`,
`effort-applied`, `effort-restored`, `effort-failed`),
the latest memo per topic exactly as `ae brief` computes it, or the clicked
session's newest 30 human turns newest first through the board's own
filter/sort/coverage, at most 30 rows
each; columns share one width per dialog and every cell is clipped by the one
`event_text::clip_to_width` cutter, so rows align. A short client drops the
oldest rows until the dialog fits; the Board ladder drops turns before
coverage and summarizes coverage with its count when the gaps alone overflow.
Correlation is the session-scoped
`@ae_session_uuid` read through argv-only `show-options` and the `session_id`
of the clicked session's `meta`, from one read: a same-name recreation gets a
new tmux id and floors, and a replaced state directory renders the mismatch
instead of another incarnation's declarations. The binding never splices that
mutable option into its command — it carries no user option at all — and the
watchdog never writes it. A session's launch seeds it, write-once-if-vacant,
from the meta document it just published; the upgrade sweep backfills an absent
legacy fact at the same membership-proven site that stamps `@ae_main_pane`. The
no-launcher path keeps today's direct native draw byte for byte. A status click also carries
`#{client_name}` into either `ae orchestrator --popup --client` or
`ae orchestrator --settings --client`, and each menu and its actions retain it:
two clients may watch one pane, so `$TMUX_PANE`
cannot identify the one that clicked. One `list-clients` snapshot resolves that
exact client's current session, height and width; the mouse target's
`#{session_id}` may name a different session and is never used for the open
marker. The picker uses
`display-menu -x 0 -y S`: tmux 3.4 expands numeric `-x` as its bottom-left
position, so column zero anchors it at the client left without a pane read
([`cmd-display-menu.c`](https://github.com/tmux/tmux/blob/3.4/cmd-display-menu.c#L214-L233)). Launch never
writes these server-global bindings on an ambient server, where the key
table belongs to the user. Every launch and upgrade of a running session on an
owned server reasserts the same bindings, so the writes are idempotent and
pre-release servers adopt them without a session rebuild. These bindings remain
when `theme = off`; like the focus and resize hooks, they are input rules, not
part of the look. An installed binding launches the public `~/.local/bin/ae`
pointer so pruning an old core cannot strand it; a checkout binding carries its
own state, config and tmux-server namespace to its absolute checkout core.

**Three writers, one job each.** A launch writes the layout, the look facts and
the attention seed. A rename rewrites the layout and the facts, and leaves every
verdict alone. The watchdog owns the verdicts, refreshing them each cycle, and
rewrites the layout only when the look stamp says the look changed underneath
it. Every format references `@ae_*` rather than a fact of its own, so nothing
polls and no format ever contains `#()`, which would run a shell command on
every redraw.

The stamp is what makes the knobs live. Each cycle compares it with the look the
session's own options now declare, so turning one on a running session rewrites
the bar instead of leaving half of it behind. Turning the look off UNSETS the
session options rather than blanking them, which is how tmux falls back to the
user's own global status line. The stamp only advances once every write in that
pass has landed, so a partial repaint is retried rather than remembered as done.

**Spaces, not commas, inside `#[…]`.** A `#{W:a,b}` or `#{?c,a,b}` splits on
commas, so a comma-separated style list inside one tears the format in half.
tmux reads a space-separated style list identically, and its own default
`status-format[0]` is written that way for exactly this reason.

## The eight marks

One vocabulary, shared by the status bar, the window entries, the pane borders
and the `ae orchestrator` picker. Every mark has its own glyph as well as its
own accent, so a reader who cannot separate two of the colours still reads two
different characters.

| Mark | Glyph | ASCII | Means |
|---|---|---|---|
| dead | `✖` | `x` | the process behind the pane is gone |
| needs-you | `⚠` | `!` | waiting-user, blocked, limit, throttled — a session reads it when ANY seat does, whatever another seat's severity |
| working | `●` | `*` | active within the watchdog's liveness window |
| background | `◉` | `&` | quiet (waiting-agent, done or idle) while a job of the seat's own tool still runs; static, never pulsed |
| waiting-agent | `◔` | `~` | waiting on another agent. The border names the declared target when available. The seat stays quiet and escalates to needs-you past its ceiling |
| done | `✓` | `+` | declared complete or paused |
| stale / unknown | `◌` | `?` | silent past the window, or a fact ae could not establish |
| idle | `·` | `-` | no agent, or no verdict yet |

The waiting-agent and background glyphs come from Geometric Shapes, the block the other marks already draw from, so terminals render them from the same font instead of a mismatched fallback.

Background is the eighth mark by human ruling (2026-11-12). The
watchdog shows it when its one `ps` snapshot per cycle proves a live job under the seat's
tool: a session-leading command shell, for example a harness background tool call. Claude
Code's own file watcher (`git fsmonitor--daemon run`, which it keeps for as long as it runs) is
no job. The mark replaces only the quiet marks — waiting-agent, done and idle — so needs-you,
dead, stale and working are never hidden, and the border word keeps the state.
The app sidebar, the tmux picker and the web fleet count background seats
separately from working seats. The app sidebar and picker seat rows add
` · background job` where the state and suffix fit. The mark publishes rank 2
like working, and its accent is the palette's own text
colour. A job detached with
`nohup … &`, `disown` or `setsid` is seen only while it is still under the seat's tool: once
the shell that started it exits, the job is reparented away from the seat and is not seen.

Dead keeps its own mark because "this will never move again" is not the news
that "this is waiting for you" is, and a gone process must never be drawn like a
session that finished. Stale and unknown share a glyph and never a WORD: the
reason beside the mark says which of the two it was.

A ticker runs between the watchdog's 60-second verdict cycles. Every attached
pane whose latest verdict mark is working gets one pulsing `●` frame every
200 ms: its foreground breathes from a dim working accent to a bright working accent
over two seconds, ten frames that step through every second phase of the pulse.
Each tick is ONE tmux invocation: it reads the pane and fleet observations, then
writes the frame for the pane border, window entry and fleet strip, drawn from the
observation the tick before committed. The read commits whenever it completes; the
frame's phase advances only when tmux took the writes, so a refused frame is drawn
again from the fresh observation. A tick with nothing to draw starts no process
until the last observation is 500 ms old. Detached sessions receive no
ticker writes: the first tick that reads a detached session still lands the frame
it carried, and the next draws nothing. A last visible frame can remain cached
until the next verdict cycle republishes the static working glyph, but no client
can see it. While a session is detached, has no adopted peer
([watchdog.md](watchdog.md)) and its cycle proved the wake hook, the
ticker holds one tmux waiter instead of observing every two seconds; an attach
or a switch into the session wakes it within the interval. With healthy tmux, an
attach to the armed waiter starts its first frame within 0.5 s. An attach during
stale-wake re-arm or adopted-peer polling can take up to 2.5 s. The
pulse declares the cached verdict; it does not infer terminal motion.
Liveness belongs to the 60-second verdict
cycle, which changes an inactive pane to stale. Tmux redraws changed user
options for every attached client without waiting for `status-interval`, so no
format polls and no status-interval setting participates in animation.
A pane spawned after the last verdict cycle has no cached verdict yet, so it
starts animating from the next cycle.

The pulse is subordinate to the state: it stands in for the working glyph and
nothing else, so done, needs-you, dead, stale, background, waiting-agent and idle panes stay still.
`[workspace] icons = off` selects the ASCII column. `theme = off` disables the ticker; `motion = off`
freezes the pulse but the ticker keeps re-observing the fleet at the observation cadence (0.5 s attached, 2 s
detached) and republishes the strip on change, in the same invocation as the next observation. The watchdog re-reads the look every cycle, so flipping either
knob on a live session takes effect on the next one.

## What goes when the bar runs out of room

One order, everywhere. The path first, because it is the one fact the reader's
own shell prompt already carries. Then the calmest fleet entries, never the ones
asking for something, and the strip says `+N` for what it dropped. A pane border
title is only ever the agent's name and its state; the profile behind the seat is
a pane fact (`@ae_profile`) for a reader that asks, never a drawn word.

The bar is a hierarchy: the session, its windows and its agents come first, and
the watch counters step out of it while everything is healthy. The moment a pane
is dead or stale the counts come back in that mark's accent, because then they
are the news.

## Colour is never the only signal

Every foreground the look draws on a ground it owns clears its WCAG 2.1 contrast
bar: 3.0:1 for a mark cell and 4.5:1 for text. The owner is `src/l2_model/theme.rs`'s
`every_drawn_pair_clears_its_wcag_contrast_bar`, which measures every mark
accent on both the bar's ground and the selection ground at two decimals, and
measures the working pulse as a class at its peak frame: its dim trough is the
pulse's own design, not a legibility claim. Darcula's tokens are FROZEN — every
one is the JetBrains IDE's own — so the pairs that theme cannot clear (needs-you,
stale, done and idle on its `selected` navy) are NAMED in that test with their
measured ratio rather than repaired.

Each accent is paired with a glyph, and each glyph with a reason word on the
pane border. Measured against these palettes, dark text on an accent clears
4.25:1 at best. That is fine for a glyph and thin for a word, so the accent
carries the badge and every essential WORD stays as text on a neutral ground.

## The two status lines

`status-format[0]` — the windows. Each window leads with its live mark and then names its agent
(`0:✓lead`) or separates multiple agents with their marks
(`0:✓lead ●colead`); a window with no agent panes falls back to its tmux name.
Adjacent windows have a two-space separator. `Z` stays because a zoomed pane
hides the rest of the window.
The selected window uses the palette's selection ground and ink. The right
side carries the branch, goal, shortened path and watch segment. The session
name is shown once in the fleet strip below.

`status-format[1]` — the bottom-left menu glyph comes first, then the
**fleet strip**: every non-orchestrator ae
session in the order it was created,
each drawn as its live glyph, one blank, then its name. A session keeps its
place while its attention changes, so a click never moves the thing that was
clicked; the current session uses the palette's selection ground, ink and
weight, never extra leading or trailing blanks, so selection never changes row
width. One published rank is shared: waiting-agent ties with working at 2, so
another session's strip shows a waiting-agent session as working while its own
border, list line and picker rows show `◔`. The orchestrator is drawn nowhere
on the strip line: no row and no button (human ruling 1a, 2026-11-17), as the
`ae app` session list never lists it. Its own session's strip lists the other
sessions, and `prefix O` jumps to the control seat. Each strip entry is a tmux
`range=session` region, so
ae's root left-click binding sends it through tmux's default
`switch-client -t #{session_id}` action. Window ranges use
`select-window -t #{window_id}`. The right-click binding opens the context menu
for the clicked session's current window. The bindings are the server-global
exception described above and are installed only on an ae-owned server.
The bottom-left menu button is always the first user range `ae`; it reads only
`≡` (`=` in ASCII mode), one space before the fleet strip. U+2261 is one
cell wide in tmux's width table, so the button and that single space are all the
status line spends before the strip; a trigram mark such as U+2630 is
double-width there and tmux pads a further cell in. Its `+N` overflow
counter is the user range `ae-more`. The button inherits the line's dim style
while quiet; while `@ae_menu_open` is set it uses the palette's selected
background and ink. Either mouse button on either range, or `<prefix> a`
(default `C-b a`; it does not collide with stock tmux's pane keys), opens the same
fleet picker at the left edge above the
status line with `display-menu -x 0 -y S`. Its title starts with `ae session`.
The final three cells on the right are the distinct user range `ae-settings`: exactly
` ⚙ ` (` * ` in ASCII mode). The selected style starts before the leading blank and remains through
the trailing blank, so all three clickable cells highlight. It never carries version text. Either mouse button
opens the settings menu at the exact invoking client's bottom-right corner with
numeric `display-menu -x <client_width - menu_columns> -y S`, computed from
the same client snapshot and final menu budget used for fit. Its title reads
that client's session-owned `@ae_version` fact when it is exactly `ae <CalVer>`:
`ae <CalVer> settings`; an absent or malformed fact honestly leaves `ae settings`.
While `@ae_settings_open` is set, the settings button uses the same palette selection colours as
the fleet button uses under `@ae_menu_open`. Opening either menu clears the other's marker before
setting its own. A selected row clears its menu's marker first; a failed draw retracts the marker
it just published. Because tmux exposes no close hook, Escape can leave one marker until the
watchdog expires it at half an interval. With the watchdog disabled, it remains transient UI state
until the other menu opens or a selectable row clears it.
The settings menu's quota projection is also exact-client state. The same
`list-clients` row carries validated session name, session id, pid and client dimensions; the
session name selects that durable session directory's recorded local overlay. `quota.rs` then
renders each client scope as one header row plus one printable-ASCII, fixed-bound,
two-space-indented row per quota window, every percentage read from the existing derivation.
Long scope and bucket cells keep visibly elided head and tail;
generated percentage, window reset, age and freshness fields remain whole. Literal `#` stays data
while widths are measured and is doubled only by the final tmux argv renderer.
Windows list in a stable bucket/qualifier/window order no input order can change.
A `read-error` sibling suppresses that scope's windows behind its status. A `truncated`
sibling keeps the windows already read and adds the note `read cut short — usage shown is a
lower bound` beside them; a scope whose only evidence is the cut says `read cut short` alone.
`unknown` may coexist with a proven same-source reading.

Menu fit is staged. The original three-item orchestrator menu must fit first. The quota projection
is added only when every row fits by its actual rendered width and height; otherwise the original
blank separator becomes one bounded overflow notice, preserving the base item count and selectable
action. If even the base menu does not fit, settings keeps its original visible refusal. The full
`ae quota` table remains separate: it names the seat that holds each reading, which the
dialog merges into one scope section.
Every menu uses `display-menu -O`. On tmux 3.5 and newer, Down
opens it with `-M`, the trailing release leaves it open, and rows are
mouse-selectable. On the supported 3.4 floor, status clicks open on release,
menus are keyboard-driven, session-row shortcut keys choose, keyless agent rows
use arrows plus Enter, and `q` closes. Each session row shows bounded name,
mark, state word, branch and goal columns; only the current session is followed
by indented frozen mark/name/model/state rows from the watchdog's `@ae_agents`
snapshot. The model cell names the seat's client and the model its own frame
drew, with that frame's effort while the width allows one. A seat whose model
has not been re-proven — a turn in flight, a draft sitting in the box, or a
harness ae does not observe at all — falls back to its DECLARED profile behind a
`~`, so the row never guesses; that is also what a seat reads as once the
watchdog's 30-cycle hold on its last proven identity expires. A carried drift
mark is drawn glued to the model cell's last drawn cell — after the effort at
full fidelity, after the model when the effort is dropped — and never on a
declared-fallback cell, where no observed model names a disagreement. Those
column widths are fitted per draw — the widest content among the drawn rows,
floored at four cells and capped at the layout's name 18, state 26 and branch 14
— and a session row
shares its name and state columns with the agent rows under it. The model block
is three sub-columns, capped at client 12, model 16 and effort 6 cells, plus one
drift cell. The model column
is chosen in a second pass, after those shared columns are final: one fidelity
rung for the whole menu, dropping the effort before the model is clipped, and
never the client; the one-cell drift mark survives the effort drop. The tmux reader
strips pipes and control bytes from the branch field
without changing the raw session option, preserving the record boundary.
Choosing a row switches to its
captured session id and then selects its published lead pane only while that
pane still belongs to the chosen session; the session's own focus hook, which
tmux runs after that select, has the last word and lands the client on the
live chat, else the lead. An agent row's select waits in `run-shell -C` until
that hook has run, so the client rests on that agent's pane, again only while
it still belongs to the chosen session.

Before drawing, the picker fits its title and rows to the captured client in
terminal cells. It draws the current session's roster or collapses every agent
row, then caps session rows with an honest omitted count. A missing or hostile
agent fact draws `agents: unavailable`; a missing or too-small client dimension
refuses instead of asking tmux to silently reject an oversized menu.

One connection carries the picker's whole read, so the pre-draw does not pay one
round trip per question. The picker issues ONE tmux invocation whose
`;`-separated command list carries the invoking client's `list-clients` snapshot,
the picker's `list-sessions` rows, its `list-panes -a` membership snapshot, the
bare session-name list the stopped rows are classified against, the server's
identity pair and socket path, and — last, because it is the only command that
can fail while the server is alive — the invoking client's own look, each behind
its own `ae-picker:<kind>|` line prefix and followed by its `ae-picker!<kind>`
completion marker. A non-empty line carrying neither vocabulary is refused, never
read as a partial roster, and a section whose marker never arrived stays unknown
rather than empty. Three things stay separate calls: the tmux-floor probe before
anything else, the `@ae_menu_open` marker write (a write does not ride a read),
and one socket-path probe per further server spelling a durable record names,
because it addresses another server selection. Measured in the `ae-dev` namespace
(2026-09-17, 48 stopped metas, a two-session fleet, load average ~20): 12 tmux
invocations before the draw at a 245 ms median became 6 at 130 ms; the remaining
calls are this batch, the floor probe, the marker write, two entry-path reads and
that spelling probe. The rows, keys, widths and degrade ladder are unchanged —
the same fixture fleet renders a byte-identical `display-menu` argv, pinned by
`the_batched_read_draws_the_fixture_fleet_byte_identically`.

The picker writes `@ae_menu_open=<epoch>` on the explicitly named client's
current session before drawing. Every reopen refreshes that epoch and stays lit;
every row clears it before switching; the watchdog clears it once it is half a
cycle old. tmux gives `display-menu` no close callback, so Escape, `q`, and
outside-click dismissal run no clear command. With the default 60-second cycle,
the next eligible sample clears it in about a minute and no later than 90
seconds. This transient marker is not part of `@ae_look_stamp`.

The ticker refreshes the strip from one `list-sessions` call every 500 ms and
rewrites it only when a rank, name, order or working frame changed. Each
session's watchdog publishes its own `@ae_attn_rank`, and every other session
reads it back and draws the glyph in its OWN vocabulary — so no session walks
another session's state, and a session running the ASCII fallback never
inherits someone else's braille. Dead, needs-you and stale outrank a working
agent in the session rollup, so attention always stops that session's pulse.

One snapshot feeds every surface. The marks the agent strip draws, the mark the
session publishes for other sessions to sort on, and the words on the pane
borders all come from the same cycle's judgement, including the slots whose pane
has gone missing. A missing agent has no window entry to name it: it remains
visible only through the session mark (the fleet-strip glyph and terminal title)
and through `ae list` or the session brief.

### Terminal titles

When the look is on, ae enables tmux terminal titles and sets
`set-titles-string` to `#{@ae_attn_glyph} ae`. A terminal that exposes tmux's title
therefore shows the session's current attention glyph and the word `ae`, nothing
more: the fleet strip names the current session, and the tab is not asked to.
Titles are session-scoped and follow the same look-stamp repaint as the status
lines; `[workspace] theme = off` leaves the user's title settings untouched.

## The `@ae_*` interface

| Option | Scope | Written by |
|---|---|---|
| `@ae_palette`, `@ae_icons`, `@ae_look`, `@ae_motion` | session | launch, rename |
| `@ae_look_stamp`, `@ae_paths` | session | launch, rename, watchdog |
| `@ae_attn_glyph`, `@ae_attn_rank`, `@ae_attn_style` | session | launch seeds them once, watchdog owns them after |
| `@ae_fleet_strip`, `@ae_watchdog_status` | session | watchdog |
| `@ae_agents` | session | watchdog |
| `@ae_goal_status` | session | watchdog |
| `@ae_version` | session | watchdog (the core it runs on, `ae <version>`; the exact client session's settings-menu title) |
| `@ae_menu_open` | session | picker sets/refreshes it; settings open, picker rows and watchdog clear it |
| `@ae_settings_open` | session | settings sets/refreshes it; picker open, settings rows and watchdog clear it |
| `@ae_main_pane` | session | launch, resume, upgrade (after membership proof) |
| `@ae_orchestrator_strip`, `@ae_orchestrator_id` | session | RETIRED, no writer since FORMAT_VERSION 23; the watchdog retraction still unsets them on sessions an older core dressed |
| `@ae_branch_status`, `@ae_branch_name` | session | watchdog |
| `@ae_window_agents` | window | watchdog |
| `@ae_window_plumbing` | monitor window | launch, watchdog lifecycle |
| `@ae_theme` | window | launch, spawn, watchdog |
| `@ae_agent`, `@ae_slot`, `@ae_profile` | pane | launch, spawn |
| `@ae_agent_label` | pane | launch, spawn, watchdog |
| `@ae_pane_state`, `@ae_pane_accent` | pane | watchdog |

`@ae_agent` is the pane's IDENTITY — the roster, the monitor's own names and
every pane lookup match on it, so it is stored exactly as it was given.
`@ae_agent_label` is the same name as the border DRAWS it, and it is the one the
format reads. The watchdog rewrites the label every cycle from the identity
beside it, which is how a session upgraded in place gets one without being
relaunched.

`@ae_agents` is one atomic, watchdog-owned verdict snapshot:
`v3;<epoch>;<interval_secs>;<name>:<profile>:<state>:<pane>:<client>:<model>:<effort>:<drift>:<task>;…`.
Entries follow recorded roster order, include missing seats as `dead` with an
empty pane, and exclude monitor panes. The v2 cells carry the full `[clients]`
label, model, effort and drift. In v3, `task` is `1` for a proven live job
of the seat's tool and empty otherwise. When a
native counter is present and the full roster fits, `v4` adds `:<counter>`
to every entry. With Codex context use, `v5` tags that reading with `u` in the same cell.
The picker validates the cell. Only `ae list` displays it.
The watchdog drops that column first if space runs short, then
follows the [roster fallback rules](watchdog.md) down to v1.
The writer and hostile-state parser cap it at
4 KiB and 64 agents; the parser also requires a known version word with its own
field count, a 1–3600-second interval, allowlisted identities and states,
printable ASCII without tmux style/format bytes, and a valid `%pane` or empty
hint. A fact older
than twice its own interval or ahead by more than one interval is unavailable.
The snapshot is a verdict fact, not a look fact, so it does not change
`@ae_look_stamp` or `FORMAT_VERSION`.

The attention trio is the one place where "launch writes it" and "the watchdog
owns it" meet. A launch SEEDS it, so a session says something true in the
seconds before the first cycle, and nothing writes it again — a rename
re-renders the layout and the facts and leaves the verdicts alone, because every
other session on the server draws its fleet-strip glyphs from them and sheds on
them when the strip overflows.

`@ae_theme` carries the option set's version and the look the window was dressed
in, so a window dressed in another palette does not read as dressed. Nothing
stamps a window in a look ae did not actually read: a failed probe leaves the
window alone rather than standing the default in.

A tmux option **value** interpolates literally: `##` renders as two characters
and `#{…}` is not re-expanded. What the drawer *does* read out of a value is
`#[…]`, which is how the watchdog publishes colour. So values carry styles and
are never format-escaped, while text baked into a FORMAT — the session name in
the fleet strip — is escaped through `tmux::format_literal`.

That leaves free text nowhere to hide, so it is dropped rather than escaped:
the goal, an agent's name on the strip, a pane's profile and the shortened path
all lose their `#` on the way into their option. A fleet row is proven before it
is drawn — the name against the session grammar, the id against `$<digits>`, the
rank against the marks that exist — so a session ae did not create cannot
restyle another session's strip.

## Colour

Every colour is a six-digit hex, and tmux down-converts RGB to the nearest
256-colour entry when the terminal does not report `RGB`. So one spelling serves
both without the look changing `terminal-features`. On ae-owned servers, the
input setup separately adds `xterm-ghostty:hyperlinks`, preserving existing
entries; the user's own tmux is untouched.

**Darcula** is the default, and every one of its tokens is the JetBrains IDE's
own: the accents are its syntax colours, so a mark reads the way the code in the
pane below it already does. Two further variants, `a` (neutral dark) and `b`
(warmer), differ from each other only in their neutrals.

Every palette's `selected` ground is DEEP — darcula's `#214283` navy, `a`'s
blue-grey, `b`'s brown-grey — with a light `selected_ink` on it. That is what
keeps the contrast invariant true on `a` and `b`: their accents are light, so
the light teal selection ground of the first draft swallowed every one of them,
and a current row lost its verdict. The ground is dark on all three palettes;
only its hue differs.

`[workspace] palette = darcula | a | b`.
