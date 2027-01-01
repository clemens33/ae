# The app

Plain `ae` opens the app; `ae app [session]` is its explicit command. The app
draws the fleet as a terminal UI: every session in a sidebar, the selected session's Agents beside it, and the selected
session's chat on the right. It is a second view of the data [the chat](chat.md)
already reads, through the same owners, and it writes nothing into any session
but the asks you type into the selected one; opening a seat only moves a tmux
client ([Opening a seat](#opening-a-seat)). `ae chat` is unchanged beside it.

It needs a terminal on both stdin and stdout. Without one it prints
`ae app draws a terminal UI; use ae chat to print the lane` on stderr and exits 1.
A hand-typed `ae app` that opens prints one stderr line first, `ae app: plain ae
opens the app`. ae's own starts never do: the landings of plain `ae` and `ae
<name>`, the `chat = app` window, and a restart into a newer core.

Plain `ae` opens it: on a terminal, with at least one recorded session,
running or stopped, bare `ae` restores what a crashed tmux server held and then
lands here, creating and resuming nothing; inside ae's tmux server it lands in
the current pane unless that pane is a seat's, which keeps `ae list`. With no
recorded session, outside tmux, the first `ae` creates one named after the current
directory and lands on it (`first use: created session <name> in <dir>; old view: ae
<name> --tmux` on stderr); a pane inside ae's tmux server with none recorded still
lists. Without a
terminal, with `--no-attach` or as `ae --tmux` it keeps the tmux view
([tmux server](reference/commands.md#tmux-server)).

`ae <name>` lands here the same way, with `<name>` as the home: a running session
is opened as it is, a stopped one is resumed in its stored working copy first, and
an unknown name is started in the current directory first. From inside ae's tmux
server it lands from any pane that is not a seat's. `ae <name> --tmux` keeps the
tmux view.

## Home

The **home** session is the one the app opens on and `Esc` returns to: the
`session` argument, else the session whose pane runs the app. You can type into
whichever session is selected (see [Ownership](#ownership)); typing reaches that
session's lead pair, never the session the app runs in unless it is selected. Outside any session
and with no argument there is no home and the first session is selected; with
no session at all the composer says `read-only · start a session: ae <name>`. A named
session ae cannot find refuses, exit 1.

`[workspace] chat = app` makes a new or resumed session's `chat` window run
`ae app <session>` instead of `ae chat`, so `prefix h` opens the app. `on` and
`off` keep their meaning; the key is read as `chat` always was, the session's
recorded config first.

## Layout

- **Sidebar** (44 cells from 140 wide, 34 from 90x20): first the
  orchestrator's [sidebar entry](#sidebar-entry), then one blank row, then a
  one-line summary on the sidebar ground, with regular counts and dim labels.
  The full line reads `Agents 32 · ● 8 working · ◉ 3 background · ⚠ Needs you 1`.
  It counts live agents of running sessions, working seats, background seats
  and sessions that need you. Unknown running rosters add `+?` to the three
  seat counts. As room shrinks, the line uses `◈ 32 · ● 8 working · ◉ 3 background · ⚠ 1`,
  then `◈ 32 ● 8 ◉ 3 ⚠ 1`, then `⚠ 1`. Each number stays whole.
  The marks are `@ * & !` with `icons = off`. The list follows
  the summary: one row per running session, the selected one too, with its mark, its
  name, `◂` (`<` with `icons = off`) after the name of the window's own
  session, and at the right end its seat tally (`●3 ◔1 ✓2`; a stopped session
  says `stopped <age>`, a running one with no seats `no agents`, one whose
  seats are unknown `?`). No row number is drawn; `1`-`9` still select the Nth
  session of the list.
  A stopped session has a dim `■` (`#` with icons off). Its age in both the
  header and the list starts at the latest verified stop since launch.
  Without that proof the list says `stopped`. The header can still name the
  last activity, as in `stopped · active 3d`. Press `s` to start the session.
  Stopped sessions are hidden behind one line after the running ones,
  `▸ Stopped (3)` (`> Stopped (3)` with `icons = off`): `z` or a click opens
  them as rows (`▾`, `v`) with the start and resume controls they always had,
  and again closes them. The group is this window's memory only, closed at every
  start and never saved. No key, digit or click reaches a hidden row and the
  digits count the sessions listed; closing the group while a stopped session is
  selected selects the home session when it is listed, else the first listed
  session, else none. A fleet read opens the group when the selected session
  turned stopped, so it never leaves the list under you, and when it brings back
  a handed-over view of a stopped session. The counts of the summary do not
  change with the group, and neither does where the Agents section starts: the
  list keeps the rows the open group needs (up to its share of the pane) while
  the group is closed. What a session or seat waits on is told in the chat
  header, never under a row. A narrow row gives up the glyph first, then the
  tally down to its most urgent count, then the name's tail. `↑` / `↓` at the summary line's right end show needy
  rows outside the list, and `!` reaches the next one. The `Agents N` heading
  under the list keeps its raised panel band. Running sessions come in
  this order: the sessions your `[workspace]
  fleet_order` names (the pins), then the rest by their newest AI answer to
  you, newest first, and a session with none after them in creation order;
  stopped ones come last, newest stop first. A session with no verified stop
  takes its place by its last start. The orchestrator is never a row, running or
  stopped, and no count, digit, cue or pin reaches it: it has its own
  [entry](#sidebar-entry) above the summary and its own panel
  ([Orchestrator panel](#orchestrator-panel)). The orchestrator is the session
  whose meta records the role (`meta_agent=true`) and the seat overlay
  `orchestrator.config`; any other session, whatever its name, is an ordinary
  row. Your own input never reorders the list. A needy row says so by its `⚠` mark, with no edge, and `!` reaches it. One row is lifted: the one the chat column shows, the selected session while its shared chat is and a seat only while that seat's screen is. It wears a `▸` (`>` with `icons = off`) in its first cell and the selected ground over its one row; with `theme = off` the row is reversed. While a seat's screen is shown its session is a context row: no lift, its name keeps the title ink. A session that answered you while you looked elsewhere carries a `▸` (`>` with `icons = off`) in the blank cell left of its status mark, from the next fleet read until you select it; the home session and the selected one never carry it. The order is unchanged: the cue only says which row answered, the same newest AI answer that orders the list. The wheel moves a list that does not fit one session a notch; a
  selection key brings the selection back into view, a click keeps the list
  where it is.
- **Agents** under the list: every seat of the selected session: its mark, its
  name, its client (the `[clients]` label, so two seats on one model under
  different subscriptions read apart), the model its own frame drew and the
  effort that frame drew, each only when known, never the profile name, and its state
  at the right end (from the watchdog's published roster), in words a person
  reads: `working`, `finished` (only a seat that declared done), `waiting on an
  agent`, `needs you (waiting on you)` / `(blocked)` / `(throttled)` / `(usage
  limit)` / `(prompt)` / `(login expired?)`, `unknown` and `dead`. In a narrow sidebar the
  parenthetical goes first (`needs you (blocked)` reads `needs you`) so the
  client, model and effort keep their row, and the head word stays. A seat whose input box is empty
  with no current done, waiting or blocked declaration reads `no current status`.
  When a new ask ends a declaration, `ae list` shows the same words.
  While the watchdog runs, `ae list` also gives the app's `working` or
  `no current status` to a seat that said `working` or whose declaration ended, and
  keeps its words as `said working: …`.
  The JSON `state` keeps the seat’s declaration.
  An empty box tells you that the harness accepts input. The seat can still have work. A dim row
  under each seat carries its newest declaration's own reason and the age of the
  declaration (`colimafix result · 12m`); `no reason given` when it left none,
  `reason unavailable` when the journal could not be read, never a reason ae
  made up. A seat that is idle and still owes an answer to an ask from before the session's last
  start gets one more dim row, `open ask from <name>`. A seat at its usage limit whose reset
  the watchdog recorded has a row `resets 16:45` directly under its name. The tmux picker and pane border omit the reason and age. The picker
  says `waiting on an agent`. The border names the target when the seat declared
  one. In the 44-cell sidebar a long state such as `needs you (waiting on you)`
  can move the label to its second row. A seat with the
  background mark adds ` · background job` to its state on the same row.
  As room shrinks, that suffix becomes ` · job` and then only the state and
  mark remain. A seat's label takes one row
  when its whole label fits beside its name and state, with the labels of the
  one-row seats lined up in one column; otherwise a second label row carries the
  label under the name, and the dim detail row follows either. That row drops the effort only when it cannot hold both, and
  cuts the model on `…` only when the model alone is longer than the row (24
  cells at the narrowest sidebar). A click on either row is a click on that
  seat; `n` / `p` step seat by seat and the wheel scrolls rows. Short of room the name's tail
  goes, last the state. The fixed seats (`main`, `worker.N`) come first, in roster
  order. A session with spawned seats (roster slot `spawned.N`) shows one dim group
  line after them, `▾ Spawned (3)` (`v Spawned (3)` with `icons = off`), and the spawned
  seats sit under it. `Z` or a click on the line folds them into it, `▸ Spawned (3)
  ⚠1 ●2` (`>` with `icons = off`), and again shows them. The count is every spawned
  seat of the roster, in any state. The roster slot makes a seat spawned, never its
  name. The folded line carries the hidden seats' marks and counts in the session
  tally's order and letters (`⚠B1` for a blocked seat), so a seat that needs you is
  never out of sight; a line too narrow for them cuts them like a session row does.
  The fold is this window's memory only: open at every start, never saved, one flag for
  every session. A session with no spawned seat draws no line, and `Z` does nothing
  there. A folded seat is out of reach: `n` / `p`, `o`, `v` and a click act only on
  seats the body draws, and folding clears a seat cursor on a spawned seat and closes
  the peek of one back to the chat, like `Esc`. The `Agents N` heading and the summary
  count every seat, the `↑ a · ↓ b more rows` line and the wheel count the drawn rows,
  and the chat header still names a seat that needs you, folded or not. An ask from a
  seat the roster lacks stays after the seats, outside the group. A seat that waits on the human is told in the chat header (`⚠ <seat>:
  <reason> · <age>`: the viewed seat's ask, else the cursor seat's, else
  the first; the orchestrator panel's header names the work of the fleet
  instead, see [Orchestrator panel](#orchestrator-panel)), not under the seat: the open request text stays in the header,
  while the seat's own declaration reason sits in its detail row. If the agent
  died in its pane, the header shows the cause and how to relaunch the agent
  in place of the usual reason and age. A reason from
  a seat the roster lacks is drawn as a row of its own after the roster, so no
  ask is lost. If seat facts are missing, the sidebar says whether ae confirmed
  another tmux server, could not confirm the server, or saw no watchdog report.
  The body that does not fit gives its last row to the rows
  it hides, `↑ a · ↓ b more rows`, and the wheel moves it three rows a notch;
  another session starts at its first row.
- **Chat** column: the selected session's lane, newest at the bottom, with its
  coverage rows, then the composer. The chat follows new turns at the bottom.
  While you scroll back, arrivals stay below the viewport, including while
  you write. A resize or a growing draft keeps the first visible entry where
  the lane can still fill the viewport from that entry. The session chat and
  orchestrator panel scroll independently. The oldest turn stops the scroll.
  The composer is its address row and one input row while
  browsing; while writing the input grows with the draft to ten rows, taking
  them from the lane, which keeps at least three rows: a short pane shrinks
  the composer first, to one input row at least. A resize sizes it again, and
  leaving writing gives the rows back. While the codex busy steer of the
  orchestrator's main seat is off, the line that says why
  ([chat.md](chat.md#waiting-lines)) stands above the composer, and no scroll hides
  it. Its rows come first: a short pane shrinks the draft for it, and the
  smallest panes give it the lane's rows and the rules as well. One exception: at
  40 columns and under 11 rows, a codex release word longer than about 16
  characters can cut the end of the line.

The session list takes two thirds of the rows it shares with the Agents body,
and never fewer than the 11 rows (18 from 40 high) it once had, though never
more than the rows it shares (10 at 90x20, which leaves the body one row);
it is sized to its sessions when they need fewer, so 24 one-row sessions show
22 and a more row at 160x45, where two-row cards showed 11. The chat header names the selected session's
recorded working dir beside its name, your `$HOME` as `~`, cut from the left
with `…` when the row is short so the leaf stays; it comes from the same
listing the sidebar row comes from, not from a second read of the session's
record, and a session with none recorded (or none in the listing) draws none.
A session replaced between two reads of its record can therefore show the
previous incarnation's dir for at most one refresh (5 seconds).

Every border can be dragged with the mouse. A press on a rule, or on the plain
cell on either side of it, takes it: a tab label, a link or any other click
target beside a rule keeps its click. The rule between the sidebar and
the chat sets the sidebar's width: at least 30 cells, and the chat keeps at
least 40. The rule under the `Agents` heading moves the split between the session
list and the body: the list keeps one session and its more row, the body three rows (or
as few as it had undragged). The left border of the side-by-side
[orchestrator panel](#orchestrator-panel) sets its width. The two chat columns
each keep at least 40 cells. The rule of the panel carries a heavier grip on its
middle rows, in the rule's own colour. `<` and `>` size the side panel without
the mouse: each press narrows or widens it by 4 cells, within the limits of a
drag; the keys are text while you write. A rule takes the title colour while you drag it, or
reverses with `theme = off`. Letting go ends the drag. [Zoom](#zoom) hides the
sidebar and its rules. A smaller pane limits the sizes temporarily. The dragged
and stepped sizes are part of the saved view: a fresh `ae app` draws them again
([What survives a quit](#what-survives-a-quit)).

Below 90x20 the sidebar goes and the chat takes the pane. When the sidebar
is hidden, the second row counts agents who need you across sessions, including
the orchestrator. `⚠ 3 need you · ! goes there` means press `!` to visit the next
session. While writing or held, press `Esc` first. If everyone who needs you
is here, the row says so. Below 40x8 the app
shows the size it needs. Below 40 columns it also suggests `ae chat`.
Colours come from the session's own look
(home first, then the selected session, then the default palette); with
`theme = off` it draws no colour, and the selected name is bold and reversed.

### Order

A session's place in the sidebar is its newest AI answer to you: the newest
reply an agent addressed to your chat or your bridge. Nothing you do moves a
row: not a question you ask, not typing, attaching, switching, clicking or
scrolling. An answer a lead gives only in its pane, without a reply record,
moves no row either, and neither do ae's own commands. A new read of the
fleet can move a row, and
only when a frame is drawn: a key or click always acts on the row it showed,
even one the terminal splits over several reads; a click whose frame is gone
when it completes is not taken, and the hint row says so.
The status strip and the picker keep their own order.

## Reading

A background reader does every read — the fleet, each session's lane, the
looks, whether the session being written is still proven — so no key waits on one. It reads the
fleet first, then a lane the composer just wrote into, the selected session,
the fleet again every 5 seconds, home, the sessions one and then two rows from
the selection, and the rest in sidebar order, keeping at most 64 lanes; the
selected session and home are read again every 5 seconds. Until the first
fleet read the list says `loading`, and a key read until then is not lost: `q` and
`^C` act at once, and so do `,` and `?`, which open Settings on the next frame
and hand it the rest of what was typed; the digits, `!`, `j`, `k`, the arrows,
the page keys and `Esc` wait (64 at most, the oldest go first) and replay on
that read, a `,` or `?` typed behind them waits too, and so does every key
after it, for the overlay it opens; anything else is dropped under one hint,
`input before sessions loaded was dropped`. If Settings opens with no selected
or home session, it reads Instructions for the fleet's first selection. A session whose lane was not read yet
shows one dim `loading` row, and one read before shows its last lane at once.
A lane fills in stages, each its own read: the session's journal first, then
the lead pair's current conversations, then — for the selected session only —
their earlier conversations. Until the last stage lands the lane carries one
coverage row, `pane turns — loading: …`, naming the turns still to come; a
seat a stage could not read keeps its own coverage row after that. A session
that is not selected stops after its current conversations, and selecting it
reads the earlier ones next.
An answer that lands after you moved on is kept for its own session and never
drawn under another.

The reader keeps each listed session's parsed journal and memo between reads
and reuses one only while the file's identity is the one it was read at:
device, inode, length, modification and change times to the nanosecond, type
and mode, read through a link. Any change reads the whole file again, and a
file that is not a regular file, or could not be read, is never kept; a session
that leaves the fleet takes its files with it. A fleet read's "needs you"
sections use that read's own records and its own tmux listing of each running
session's panes. Nothing tmux says is kept from one read to the next.

## Keys

Browsing:

| Key | Does |
|---|---|
| `1`-`9` | select the Nth session of the list, counted by position (no number is drawn) |
| `j` / `k`, `↓` / `↑` | next / previous session; `k` or `↑` on the first session reaches the orchestrator's [sidebar entry](#sidebar-entry) |
| `!` | the next session that needs you |
| `O`, click `◆` | open the orchestrator panel beside the chat, or hide it ([Orchestrator panel](#orchestrator-panel)) |
| `Enter` on the sidebar entry, click the entry | what `O` does ([Sidebar entry](#sidebar-entry)) |
| `W`, click `ae web` in the panel header | while the orchestrator panel is open: open the web view in your browser, signed in; text while writing ([Web link](#web-link)) |
| `F`, click `F full` / `F side` | the open panel over the whole frame, the sidebar hidden, or side by side again ([Zoom](#zoom)) |
| `X`, click `X zoom` / `X unzoom` | the column that holds the keys over the whole frame, the sidebar hidden, or back; text while writing ([Zoom](#zoom)) |
| `T`, click `T hide` / `T topics` | with the orchestrator panel over the whole frame: fold the topic list left of its chat, or show it again; text while writing ([Topic list](#topic-list)) |
| `D`, click `D hide` / `D decisions` | with the orchestrator panel over the whole frame: fold the topic detail right of its chat, or show it again; text while writing ([Topic detail](#topic-detail)) |
| `Tab` | with the orchestrator panel over the whole frame: the panel's keys to the topic list, the detail, the chat in turn ([Topic detail](#topic-detail)) |
| `a` | while the orchestrator panel over the whole frame cuts its chat to a topic: show all of it again; text while writing ([Topic chat](#topic-chat)) |
| `oo`, click `pane` in the panel header | open the highlighted seat's pane: the first `o` only arms (`o again to open <seat>`), the second within 2 seconds opens that same seat. While the orchestrator panel holds the keys, `oo` and the click open the orchestrator's pane ([Orchestrator panel](#orchestrator-panel)) |
| `m`, right-click a card | the session menu on that card ([Session menu](#session-menu)) |
| Click a seat, or `v` on the highlighted seat | inside tmux: watch that seat's live screen in the chat column, read-only ([Peeking at an agent](#peeking-at-an-agent)); outside tmux a click works in the seat itself ([Working in a seat](#working-in-a-seat)) |
| `n` / `p` | step the seat cursor (`▹`, `-` with `icons = off`) to the next / previous seat the body shows; with no cursor `n` lands on the first seat and `p` on the last, and both wrap |
| `PgUp` / `PgDn` | scroll the focused chat a page |
| `G` / `End` | scroll the chat to its newest turn |
| Click the hint under a scrolled-up chat | return to the newest turn. The hint counts the turns that start below the viewport, for example `↓ 3 newer turns · End` or `v 3 newer turns - End` with `icons = off`. A click also works while writing and keeps the draft |
| `[` / `]` | mark the next older / newer turn; with none marked, the newest turn the chat shows. At the oldest or newest turn the frame produced nothing moves and the mark stays |
| `y` | copy the marked turn ([Copying a turn](#copying-a-turn)) |
| `r` | read the first file link of the marked turn in the chat column ([Reading a linked file](#reading-a-linked-file)) |
| Click a turn | mark it; clicking the marked turn again unmarks it |
| Click a fold row, or `Enter` with a marked turn that has one | show that turn whole or fold it again ([Long turns](#long-turns)) |
| Click session row | select that session |
| Click the `Stopped (N)` line | open or close the stopped sessions |
| Click the `Spawned (N)` line | fold or show the selected session's spawned seats |
| Click a seat row | highlight that seat |
| Wheel over chat or the Agents body | scroll three rows per notch, also while writing |
| Wheel over the session list | scroll one session per notch, also while writing |
| Drag a border | resize the sidebar, session list or orchestrator panel, also while writing |
| `<` / `>` | narrow / widen the side panel by 4 cells, within the limits of a drag; text while writing; saved with the view ([What survives a quit](#what-survives-a-quit)) |
| Click composer | write the selected session, when no other app writes it |
| `Esc` | clear the seat cursor, else back to home |
| `Enter` or `i` | write the selected session, when no other app writes it |
| `s` | start the selected session if it is stopped, else ask to stop it ([Session menu](#session-menu)) |
| `z` | show or hide the stopped sessions (the `Stopped (N)` line) |
| `Z` | fold or show the selected session's spawned seats (the `Spawned (N)` line); text while writing, and nothing while a seat's screen is viewed |
| `,` | open Settings |
| `?` | open Settings on its Keys tab, the list of every key |
| Click the gear at the hint row's right end | open Settings, also while writing |
| Click a Settings tab title | show that tab, like `Tab` and `1`-`6` |
| Click `Esc close` at the Settings title row's right end, or the gear | close Settings, like `Esc` |
| `qq` | quit: the first `q` only arms (`q again to quit`), the second within 2 seconds quits |
| `^C` | quit, at once; over a draft Esc kept it clears the draft first |
| `Esc` while writing | clear a selection, dismiss a target warning, or return to browsing |
| `Alt+o` while writing | send the warned ask to the orchestrator's lead if the warning offers it and still applies (Option as Meta) |
| `Alt+y` while writing | copy the whole draft (Option as Meta) |
| `^V` while writing | save a clipboard PNG and insert it as an `[Image #N]` token; Enter sends its path |

No single printable key quits or moves your client: an armed `q` or `o` is
disarmed by any other key or when its 2 seconds pass, so typing a word
while browsing leaves the app up and no key reaches another pane. The
closed frame's hint row carries the composer's hint and the mode's keys
(`? keys` while browsing, which lists every key; while writing
`Enter sends · Alt+Enter ^J newline · Esc browses`; none while held, which
takes every key), and at its right end `ae <version>` and the gear. A
pending line — an armed key, a refused paste, an ask on its way —
replaces the composer's hint in full ink; the `·` separator and the
mode's keys follow only when they fit in full. While writing, the app keeps
room for the gear. If the full list is too wide, it shows
`Enter sends · Esc browses` when that fits.
Settings and a viewed seat keep one footer row with the mode word
(`settings`, `viewing`), its hint (`Esc close` in Settings, `Esc chat`
while viewing), the version and the gear (no gear while viewing). The
gear's click covers the gear and the blank before it, as the status
line's settings button pads its glyph. Narrowing drops the version first,
then the gear. While browsing, the app keeps `? keys` as long as it fits.

`^V` does nothing while browsing. While writing it reads an image without
blocking typing. During the read, the app ignores another `^V`. Enter and
`Alt+o` keep your draft and cursor in place. Press Enter again when the image
appears. If you leave with Esc, the app keeps your draft and discards the
pending clipboard result.
The app accepts PNG up to 20 MiB, saved at 0600 under the written session's `messages/`.
Refusals keep the draft. The composer shows the image as one `[Image #N]` unit
(the chat's token, see [chat image paste](chat.md#input) for editing, the sent
`[Image #N: "/abs/path"]` form, tools and client support). A copy of the history
takes the label as drawn; the stored ask keeps the path.

A bracketed paste that is nothing but absolute file paths (separated by line
breaks or spaces, a `\ ` or one level of quotes around a name read back) with a
known extension (png, jpg, jpeg, gif, webp, heic, bmp, tiff become `[Image #N]`;
pdf, docx, xlsx, pptx, csv become `[File: name]`) shows as those tokens, and Enter
sends `[File: "/abs/path"]` for a file. ae reads nothing of the file: a path that
does not exist is sent all the same, and the file is never deleted by ae. Any
other paste stays text, and so does one over 16 KiB. The whole paste is judged
again with each fragment, so the draft is the same however the terminal splits
it; anything else you do to the draft in between ends that paste's run.

A paste while browsing is never read as keys. On a writable session it starts
writing with the paste as the draft, every fragment of it kept and nothing in
it acting: a pasted line break (CR, CRLF or LF) is a line break in the draft, and the draft is sent only by
your own `Enter`. On a read-only session or with the composer held it takes
nothing, and the hint row says why for a few seconds (`paste not taken: …`);
the Settings overlay swallows a paste silently.

While you write, the app [routes a plain line](#routing-a-line) to the session's lead or colead.
Use `@<seat> text` to pick either seat for one line. `/close` withdraws your newest open ask.
`!<command>` runs that line as your own command ([Running a command](#running-a-command)).
You can have ten open asks. An eleventh waits (`waiting: cap-full`). See [Input](chat.md#input). `Alt+Enter` and `^J` put a line break in the draft, `Enter` sends or asks you to [confirm a choice](#routing-a-line), and Shift+Enter is `Enter` (tmux hands the app a plain CR for it). A refusal keeps the line in the composer. When the app takes your send, the chat returns to the bottom and follows new turns. Writing stays on after a send. `PgUp` and `PgDn` scroll the chat one page while you write.
`Home` and `End` (`^A` and `^E`) move to the ends of the current line.
Up and Down move between line breaks at the same column, or to the end of a shorter line.
In an empty draft, Up recalls the newest of up to 20 whole asks from your chat.
Up recalls older ones. Down returns to newer ones and then to an empty draft.
An edit or a cursor move ends recall. The app skips relays, gaps and attachment labels.
It keeps an explicit address for the other seat and adds one to protect command-like text.
`/help` opens Settings on Keys. While browsing, the first unknown key points to `?`.
 The composer shows the
whole draft as the chat does — the same wrap, each pasted line break its own
row, all of it under the address row from the column's left edge, and past its rows the window
around the cursor with `… +N lines above` and `… +N lines below` among them
(no markers below three rows) — and the terminal cursor sits where the next
character goes. The cursor shows only while writing with the composer drawn:
browsing, a held composer and Settings hide it. The address row, every draft row
and the note row under them are one click target. While writing, drag over draft
text to copy the drawn rows, or press `Alt+y` to copy the whole draft. See
[Selecting text](#selecting-text). `Enter` sends after any required confirmation, `Esc` goes back to browsing
and keeps the draft. `^C` over any text in the composer — typed, or kept by `Esc`, also under an open Settings or peek — clears it whole and never quits (`draft cleared · ^Y brings it back` on the hint row); over an empty composer it quits at once when no line waits (a quit while lines wait is below) — except within 2 seconds of a clear (by `^C` or `^U`), where the first `^C` only arms (`^C again to quit · ^Y brings draft back`) and a further one quits, so a `^C` meant for the text never ends the app; any other key disarms. `^U` clears the whole draft the same way, every line. `^W` erases the word before the cursor (back to whitespace), `Opt+Backspace` (`ESC DEL`; the terminal must send Option as Meta) the one before it up to a non-letter, non-digit, and `^K` the rest of the cursor's line, or its line break when nothing is left on it. `^Y` puts the last cleared draft or erased text back at the cursor, once: a send ends it, a newer clear or erase replaces it (an erase of nothing does not), and a draft with no room for it keeps it waiting; an erase that empties the draft guards the quit like `^U`. While there is text the hint row also reads `^C clears`. `/open <seat>` opens that seat of the selected session
([Opening a seat](#opening-a-seat)). `Enter` hands the line to the app's
[waiting lines](chat.md#waiting-lines) once the frame that names its target is
drawn; the hint row reads `sending to <seat>…` until then, until the line's row
shows, and while its delivery runs. Delivery runs off
the app's loop, which keeps drawing and taking keys. Up to 50 lines and 1 MiB
may wait in one app (`not queued: 50 messages wait`, `not queued: 1 MiB of
messages wait`). Each line shows its row at the bottom of the lane of the session
that sent it, or of the selected lane when that session is no longer recorded,
and `/close <id>` and `/retry <id>` act on them. `/quit` belongs to the tmux
chat; the app quits with `^C` over an empty composer. While lines wait or are
being saved or sent, a first quit stops every new line and waits up to 30
seconds; the hint row says `quitting: waiting for <n> messages` (`1 message` for
one). The app
leaves by itself once the records are saved and the running attempt ends, or at
the deadline when every record is saved; the waiting lines stay kept for the
next start. A second quit before the deadline does not shorten the wait. A
record still unsaved at the deadline holds the app as it holds
[the chat](chat.md#waiting-lines); the draft fallback needs every composer of
the app free. After the terminal is restored, an app that ends with a delivery
running says `ae app: finishing the delivery to <seat> (^C stops it)`. That
wait ends with the attempt or at the quit's 30-second deadline, so a quit that
already reached the deadline does not wait again. Only an exit that unsaved
records hold past the deadline can reach the 35-second cap; it then says `ae
app: the delivery to <seat> was not over in 35s` if the delivery still runs.
While a line is being
delivered and none waits, a bare `/close` refuses: `the ask to <seat> is still
being delivered; /close waits for it`. Each outcome shows once, as an `ae` line
in the lane of the session it is about; a line about a session no longer
recorded shows in whichever lane is selected.

Writing starts the moment `Enter`, `i` or a paste enters the composer; it takes
no writer or admission lock, so any number of `ae app` windows write the same
session at once, each with its own draft. An earlier window's
[kept-line offer](chat.md#input) is accepted only on a fresh Enter, which
fills the composer; the next Enter sends or asks you to confirm. Esc discards that
offered line. Browsing keeps an undecided offer and its exclusive claim until
this app exits. Each window's own kept lines stay private while it lives.

Keys read before writing starts — the rest of the read that started writing included — are
dropped, and one `ae` line says `dropped the keys typed before writing
started`; `Esc` and `^C` are never dropped. A send while another window is
sending to the same session waits: its row says `queued (0 ahead, waiting: held)`,
followed by ` · held at <holder session>:<window>` when the writer lease itself is the
lock held and its holder left a record that reads (nothing more when it left none,
or when only the admission is held), and it goes once that window lets go.
A `/close` of an open ask then is refused
at once, never waited for: one `ae` line in the lane says `refused: another window is sending to <session>
(held at <holder session>:<window>) — Enter retries`, `(holder unknown)` in place
of the place when the holder left no record that reads, or without the place
while only the chat's admission is busy (the owner `ae chat` or a chat bridge
delivering). The `/close` stays in the composer, writing stays on, and the next
`Enter` tries again. A lease lock file that is not a regular file refuses the
same way, `refused: the writer lease is not a regular file`. A start the session's own facts refuse holds the composer
as `not writing: <why> · Esc browses`: every key is swallowed until `Esc`
browses, `^C` quits, a click acts or `Enter` tries again; while the session is
not proven, `Enter` stays held.

While writing, clicking a session row returns to browsing and keeps the
draft, then selects the row (a turn: marks it). Blank rows and the "more" row do nothing.
A press within a cell of a border grabs it unless a row is drawn there.
Any key, paste, press or wheel notch ends a drag whose release never arrived,
then acts as it always does.

## Opening a seat

`o` takes your tmux client to the highlighted seat's pane, in any session you
selected, home or not; `/open <seat>` in the composer does the same for a named
seat of the selected session, and the orchestrator panel's `pane` word and `oo`
do the same for the orchestrator ([Orchestrator panel](#orchestrator-panel)).
It makes the proof `ae chat`'s `/open` makes,
then moves one tmux client into a view of the seat: nothing is typed into the
seat and no record is written. An app that runs outside tmux has no client to
move: `/open`, `o` / `oo` and the panel's `pane` word hand this terminal to the
seat's pane instead, as a click on a seat does there ([Working in a
seat](#working-in-a-seat)).

The highlight is the seat cursor: one `▹` (`-` with `icons = off`) in the first
column of the seat's row, never a state colour. No seat carries it at first;
`n` lands on the first seat drawn and `p` on the last, then they step through
the drawn seats and wrap, and changing session resets it. `Esc` clears it
before it goes home, and `o` / `v` with no cursor act on the first seat drawn.
A click on a seat row, or `v`, shows that seat's screen instead, and the
lifted `▸` marks the seat shown. Rows scrolled out of the body are not stepped
to; wheel first. `Enter` still writes.

A key acts on the seats the last frame drew, as it drew them: the seat's slot
and name, and the session incarnation they were read from. A roster that moved
the seat to another slot, a session replaced under the same name, a pane
restamped for another agent, a dead pane or one the server no longer lists in
the session refuses; so does a selection that changed since that frame
(`the view changed`). Nothing is selected on any refusal.

Which client moves. Only a tmux client whose ACTIVE pane is the app's own pane
can have pressed the key, and only that one client moves: every other client
keeps its session, its window and its status line, the seat's session included.

- The client is handed to a clean view of the seat: a session of its own
  (`_aeview-…`) grouped with the seat's session, so it shares that session's
  windows and none of its options. It shows the seat's pane under one status
  line naming the session and the seat and the way back, with no window list
  and no ae bar; what you type reaches the seat's tool. `ae list`, the fleet
  strip, the picker and the session inventory never show the view.
- With several clients on the app, the one with the newest input is the one
  that pressed the key; two last active in the same second refuse (`two clients
  showing this app were active in the same second`) and move nothing, whether
  the seat is in the app's own session or another. A control-mode client never
  records input, so two of them always tie.
- No client shows the app (`no tmux client is showing this app`): refused. An
  app outside tmux needs no client: see [Working in a seat](#working-in-a-seat).
- One app views a session at a time (`another ae app is viewing <session>`),
  and a session on your own tmux rather than an ae-owned server is refused
  (`pane view needs an ae-owned tmux server; <session> runs on your own tmux`).
- When tmux refuses the view part-way, the client is taken back to the app and
  the view destroyed; the terminal is never detached (`refused: /open <seat>:
  tmux refused the view`).

A stopped session refuses and names `ae <session>`, which resumes it; the app
never resumes one. A session recorded on another tmux server than the one this
app's pane lives on, or whose server ae cannot prove, refuses the same way
(`run ae <session>`). The server is the app's own (`$TMUX`), never the one a
launch would use.

Getting back. `F12` or `C-]` takes the viewing client back to the app: to the
app's pane while it is still the pane of the app's window, else to the app's
session with nothing selected; the view is destroyed with it. The lane says
`viewing <seat> · F12 or C-] back to ae app`, and the view's status line says
the same. For every other client both keys reach the pane unchanged.
`prefix d`, `prefix L` or any other switch also leaves the view, which is
destroyed once no client shows it; that client's `F12` or `C-]` in the seat's
session still goes back to the app, and the next open does not wait on it. A
seat's session that ends while viewed takes the client back to the app within
about a second.

Named limits. The client list is read last, right before the move; a client
that detaches in that instant refuses the open. If the app dies while a client
views a seat, `F12` and `C-]` still go back, but nothing takes the client back
when the seat's session ends meanwhile. The cursor steps only through the rows
drawn.

## Zoom

The column that holds the keys fills the whole frame: the sidebar, its rule
and its fleet summary are not drawn, and they record no click, right-click or
drag target. The column that takes their cells handles a press there as it
does anywhere else in its own cells. Row 0, the header, stays and carries the
way back. The main column and the orchestrator panel each have their own zoom:

- `X` zooms the column that holds the keys, or ends its zoom. With the panel
  holding the keys it is `F`. The main column's header ends in `X zoom`, or
  `X unzoom` while the frame is zoomed, a click target that works while writing
  and keeps the draft and the writing; the click does what the label names. A
  zoomed chat column shows the reader `r` opens and the seat view
  `v` opens, and `X` reaches the zoom from both. The sidebar is not drawn then,
  so a seat view opens only on a seat the last frame drew (`v` otherwise says
  `refused: peek …`) and a click on a seat has no target.
- `F` or `F full` zooms the open panel, `F side` ends it. It acts on the zoom
  the human asked for, so the narrow fallback (the panel filling the chat column
  when a side panel does not fit) is not a zoom: `F full` there zooms the panel,
  and a wider frame leaves the zoom on.
- The two zooms are independent. `F side` ends the panel's zoom and leaves the
  main column's stored: while the side panel holds the keys the frame shows the
  split, and when the main column holds the keys again, by a click on it or by
  `Esc` hiding the panel, its zoom shows.
- A zoomed main column covers an open panel, which stays open behind it as in
  the narrow fallback. `O`, the `◆` button and `!` to the orchestrator hand the
  panel the keys zoomed, so the frame keeps its look; `Esc` hides the panel and
  shows the zoomed main column again. A zoomed panel that is hidden takes its
  zoom with it.
- `Esc` ends writing, clears a selection, closes the reader or the seat view,
  or hides the panel. It preserves the current zoom.
- `j` / `k`, the arrows, `1`-`9` and `!` select sessions as ever, over the
  hidden list; the header names the session. A zoomed panel turns side first.
- `s` and `m` act on the card the last frame drew for the selection. With the
  sidebar hidden none was drawn, and the keys keep their refusal: the hint row
  says `menu not opened: no card is on screen for it` and nothing starts, stops
  or opens. `X` shows the sidebar again.
- `X` is text while writing, as `F` and `O` are.

A zoom change, also one that hands the zoom from the main column to the panel
or back, draws other cells under the coordinates of the last frame, so a press
made before it is not taken, in either column (`click not taken: its frame is gone`, or
`menu not opened: its frame is gone`), and it ends a selection. A restart
carries both zooms: the main column's zoom in the handed view, the panel's with
its mode. The tmux status line and the tmux options are not touched.

## Orchestrator panel

The orchestrator is no row of the list. It has two controls: the
[sidebar entry](#sidebar-entry) at the top of the sidebar, and the `◆` (`O`
with `icons = off`) at the hint row's left end, in the gutter before the first
hint, while the version and the gear keep the right end. A click on either, or
`O`, opens the panel and the same click or `O` hides it; the orchestrator keeps
running either way. The button wears the orchestrator's needs-you mark while
it waits on you, and `!` reaches it first in its ring of the needy, opening
the panel when it is hidden.

The panel is a second chat column on the orchestrator, drawn by the chat's
own renderer with its own composer, scroll, marked turn and draft. It hides
the raw relay answer line (`reply <nonce> from <seat>: …`) behind one coverage
row, and draws the orchestrator's own words and the receipt of each relay; the
answer stays whole in `relay --status <id>`. `[workspace] relay_replies = on` in
the global config draws the line again, read with every lane read
([Chat](chat.md#what-it-shows)). Side by side
it takes the right half of the chat column, each half at least 40 cells, until
you drag its left border; the width you dragged stays while the panel is hidden
or full screen, and a restart carries it.
Narrower, the column that holds the keys fills the chat column: the panel, its
header saying `side needs <N> columns`, or the main column, so a writer, the
reader `r` opens and the session `!` selects stay on screen. The panel stays
open behind the main column and stands beside it again when the frame
widens; `O` or the button then hands it the keys, and it fills the chat column.
`F` or a click on its header's `F full` / `F side` switches the panel between
side and its zoom ([Zoom](#zoom)): it fills the whole frame, the sidebar not
drawn, and holds the keys. `1`-`9`, `j` / `k` or an arrow turns the panel side
with the keys on the main column, so the selection shows. In the narrow fallback
`F` still zooms the panel, the label saying `F full` until it does. Side by side a click gives the keys to the column it lands on, and the
focused column's name is in the title ink
(`▸` before it with `theme = off`). Any change of focus ends writing as `Esc`
does and keeps each draft. While the panel holds the keys, `Esc` (not writing)
hides it, `1`-`9`, `j` / `k` and the arrows still step the list beside a side
panel (a full one turns side first), `v` does nothing, `oo` opens the orchestrator's pane (below), `r` opens
the reader in the main column, and the rest acts on the panel's chat; `O` and
`F` are plain text while writing.

The panel's header. A panel bound to a running orchestrator names the session and
its pair, then the work of the whole fleet, in place of the open ask the other
headers name: `fleet ● 7 working · ⚠ 2 wait you · ≡ 4 sessions`. The marks are the ones the sidebar's summary band wears (`●` working, `⚠` waits on you, `≡` sessions; `*`, `!` and `=` with `icons = off`), each in its accent, counts in the text ink and labels dim, and a wait-you count above 0 in the needs-you tone. The counts come from
the fleet listing that `ae list` reads, so they cover every running session on
every server it reads, the orchestrator included, and they refresh with the
app's fleet refresh. `working` counts the seats whose recorded declaration is
`working` and `wait you` the seats that declared `waiting-user`; both leave out
a seat whose pane is known to be dead, and a seat whose pane the listing could
not establish still counts. They are the seats' declarations, not what each
harness shows now. `sessions` counts the running sessions (`1 session` for one).
A stopped session counts nothing, and a zero stays visible as `0`. When a session's liveness is
unknown or a source of the listing failed, the two seat counts are lower bounds
and carry a `+` (`fleet ● 5+ working · ⚠ 2+ wait you · ≡ 5 sessions`). The segment is
not the sidebar's Working count, which counts the watchdog verdicts of this
app's tmux server alone, so the two can differ. The segment shortens in whole
steps, the longest that fits: `fleet ● 7 working · ⚠ 2 wait you · ≡ 4 sessions`, then
`● 7 working · ⚠ 2 wait you · ≡ 4 sessions`, then `● 7 · ⚠ 2 · ≡ 4`, then
`● 7 · ⚠ 2`. It is never cut, and it disappears when the shortest step no longer
fits, before the header drops the session and agent names. The activity word
keeps its place and the segment takes the room it leaves, the branch giving way
to a longer step first. The right end of the header holds `F full` / `F side`,
`pane` and `ae web`, two blank cells apart, and then the activity word; a mic or
the note of a narrow layout takes room of its own and raises every width below.
With one seat named `lead`, single-digit counts, no mic and the 44-cell sidebar
of a terminal 140 columns wide or more, the side panel loses its parts in this
order as the terminal narrows: the `fleet` word below about 257 columns (261 in
the lower-bound form), the words below 245 (249), the session count below 193
(197), the whole segment below 181 (185), and the activity word below 157. At
the 200 columns of the default layout the side panel therefore shows the third
step beside the activity word, for example `● 7 · ⚠ 2 · ≡ 4  active -`. The
zoomed panel shows the first step from about 105 columns. The agent name is cut
next, below about 127 columns. `ae web` goes only where the title would be cut,
which a layout with the note of a narrow terminal reaches below about 61 cells
([Web link](#web-link)). `F full` / `F side` and `pane` stay on the right.

The panel's pane. A panel bound to a running orchestrator draws the word
`pane` in its header, left of `F full` / `F side` and plain with any
`icons` setting. A click on it, or `oo` while the panel holds the keys, opens
the orchestrator's real pane exactly as `oo` opens a seat ([Opening a
seat](#opening-a-seat)): the same proof, the same single tmux client moved into
a clean `_aeview-…` view, nothing typed and no record written; outside tmux the
app's terminal goes to the orchestrator's pane on the server its record names,
and the panel's draft and scroll are as they were on return ([Working in a
seat](#working-in-a-seat)). Use it for what only the harness's own screen has,
such as its native voice input. The first
`o` arms (`o again to open orchestrator`) and the second within 2 seconds
opens; a click opens at once. Both act on what the panel's last frame
drew: the incarnation the panel is bound to and the main seat that
incarnation's roster named then, never a fresh lookup by name. An incarnation
that was replaced or stopped since refuses with the seat-open wording (`this
session was replaced`, `orchestrator is stopped`), and a roster that no longer
seats the main seat there refuses too. A status column (`waiting for the
orchestrator seat`, `orchestrator unproven: …`, `orchestrator stopped; O starts
it`, `orchestrator replaced; O reopens`) draws no `pane`, and `oo` there
refuses on the hint row with its line, never starting or resuming the seat.

The panel's mic. A panel bound to a running orchestrator draws a mic left of
`pane`: `🎤` (the word `mic` with `icons = off`) and one state word from the
newest fresh read of the seat's pane. `n/a` means the seat's tool has no
dictation ae drives: only Claude Code has one, and Codex CLI 0.172.0 has
live voice but no dictation. `?` means the read proved no state; a frame
without a voice word proves nothing, so the mic never reads as off. `…`
and `rec` come from Claude's voice frame, which ae measured on Claude Code
2.1.332 with the owner's microphone. The hold-mode warmup ends the mode row
with ` · keep holding…` and reads `…`. The other states draw one row directly
above the composer's upper border, alone and right-aligned. A hold recording
draws `listening…` there, and in the composer one waveform bar after `❯` in
a one-row composer, or the interim transcript in gray (`38;5;246`) with the
waveform directly after its last character, in a colour of its own, over one
or more composer rows (continuations indented two columns). Both read `rec`.
The mic reads the styled capture, because only the colours tell interim text
from the waveform after it. A finished insert, which Claude draws in the
default colour, is no recording. A tap recording draws `⏺ REC · tap to send` and
reads `rec`. `Transcribing…` there reads `…`. The hold label without its bar
(reduced motion, or a draft in the composer) and any voice word in the
`⏵` or `⏸` mode row also read `…`. An agent task or a status line can say
`invoice` without blocking the seat. No key starts the mic: `v` stays Peek.

A click on the mic starts a hold-mode dictation in the orchestrator's Claude.
Each check below refuses with its own line in the panel and sends no key. The
checks run in this order: the panel's incarnation and its proven main pane, the
pane's send lock (`refused: another delivery to the orchestrator is in flight;
no key was sent`), the same proof again under that lock, the seat's tool, and
this launch's hold-mode proof (`refused: this launch lacks ae's hold-mode
dictation proof (docs/app.md)`). The proof is the `voice.main` row that ae
records when it launches Claude with exactly its own hold-mode `--settings`
layer ([commands](reference/commands.md)). Managed settings outrank that
layer, and a managed `autoSubmit` can send the transcript on release
([managed settings](https://code.claude.com/docs/en/managed-settings)). So the
mic refuses with `managed Claude settings present; ae cannot prove the
dictation stays unsent; no key was sent` when anything exists at
`managed-settings.json` or `managed-settings.d` in Claude's managed directory:
`/Library/Application Support/ClaudeCode` on macOS, `/etc/claude-code` on
Linux. ae checks existence only and reads neither, and on any other system it
always refuses. Then one fresh
capture must show no dictation, an empty composer, a readable voice footer and
a Claude that the dictation start reads as idle. A busy Claude refuses with
`refused: dictation waits until Claude is idle; it is busy now`. A frame that
the grammar cannot place refuses with `refused: the orchestrator pane state is
not recognized; no key was sent`. Dictation uses the same idle check as the watchdog.
At startup, ae treats rows above a complete Claude banner as history. Only
recognized startup notices may stand between the banner and the empty composer.
An unfamiliar row there or an incomplete banner stops the probe before ae
sends a key.

ae then attaches one tmux control client of its own to the proven
orchestrator session, with `TERM=ae-dictation` and `-f no-output,ignore-size`.
Before it attaches, it reads the session's and the global `client-attached`,
`client-session-changed` and `client-detached` hooks. A `client-detached` hook,
a global hook on those names, or a session hook without ae's human-client guard
refuses with `refused: dictation cannot attach safely with these tmux hooks
(docs/app.md)`. Every read on that client is one capture that tmux prints
only while the pane belongs to the proved session and runs the proved process.
Every key is one Space that tmux sends only to that pane, process and live
pane.

The first read on the client must again show an empty idle composer. Right
after that read, ae checks the two managed-settings paths once more, and a
managed node that appeared since the click refuses with the same notice before
any Space. The start sends two Spaces. Claude's hold warmup must show within 60 ms of the
first. Three more Spaces follow, then one Space for each fresh frame that
proves the recording, at least 80 ms apart and at most 150 ms after the one
before. The hold ends after 5 minutes at the latest. A second click stops it:
`dictation: stopping; no Space is sent after this`. The stop waits for a Space
that ae is writing at that moment, and after it returns ae writes no new
Space. A Space that ae wrote just before the stop can still be on its way to
Claude when the line shows. ae then only reads, on the
same client, for at most 15 seconds: Claude's `Transcribing…`, then two equal
reads of the composer. It says `dictation: the text is in the orchestrator
input, not sent`, `dictation: no text is visible in the orchestrator input`
or `ae could not verify the result; check the orchestrator input`. Then it
closes the client. A slow read, a missed deadline or a key that tmux did not
acknowledge ends the hold at once: ae kills and reaps the client and reads
nothing more. Leaving the app, closing the panel or a replaced orchestrator
does the same. The send lock is held from the start's proof until the client
is gone, so a delivery to the orchestrator waits for the dictation or gives
up. ae never presses Enter and never clears the composer for a dictation.

What this leaves:

- Two Spaces. The two start Spaces go out before Claude shows its warmup.
  When no warmup shows in time, or a second click stops the start first, ae
  waits 150 ms and reads the pane once more. If that read shows exactly the two
  Spaces in an otherwise empty composer, ae says `Claude showed no hold
  warmup; two Spaces may stay in the orchestrator input`. Otherwise, and after
  a slow read, a missed deadline or an unacknowledged key, where ae reads
  nothing more, it says `refused: dictation did not start; check the
  orchestrator input`. It removes nothing.
- Session recency. The control client's attach updates the session's
  `session_activity` like any client. A measured dictation moved the
  orchestrator from 3472 to 3474, past a peer session at 3473. So an attach
  without a session target can choose the orchestrator afterwards: a plain
  `tmux attach`, and bare `ae` or `ae --tmux` when they attach without one.
  ae's own client readers filter the control client from their client lists
  and attachment counts by `client_control_mode` and its terminal name. That
  filter does not restore the activity order.
- Launches without the proof. An ordinary Claude orchestrator that started
  before v2026.11.125 has no `voice.main` row, so the mic refuses with the
  missing-proof line. Stop and resume it once to record the row: `ae stop
  orchestrator && ae orchestrator`. A profile command with its own
  `--settings` gets no hold-mode layer and no row, so its mic keeps refusing.
  A managed-settings file refuses the mic even when the row is there.
- Hooks of a running orchestrator. ae's two client hooks carry the
  human-client guard from this release on. In a running session, the
  watchdog rewrites the wake hook on its next cycle. The focus hook changes
  with the fleet migration of `ae upgrade` and with the restamp of a
  reattach. Until both changed, the mic refuses with the hook line. Relaunch
  the orchestrator once to apply both at once: `ae stop orchestrator && ae
  orchestrator`.
- Hold length. A real hold with speech is proved for 9.2 s. The voice-off
  replay proves the controller for 36 scenarios, one of them a 20.09 s hold.
  A longer real hold is not proved. A frame that the grammar does not know
  ends the hold early and fails closed with one of the lines above.
- Early submit. One run measured a redraw lag of 68 ms, 592 ms from the last
  Space to the visible insert, and 323 ms from the visible `Transcribing…` to
  the insert. These are single observations, not bounds. A stale redraw that
  is slow enough, together with a fast insert, can let two Spaces reach Claude
  after the release and submit the transcript early. This residual is
  accepted.
- Managed settings ae cannot see. The managed-settings check looks at two
  filesystem paths only and reads neither. ae does not inspect a macOS
  configuration profile for the managed preferences domain
  `com.anthropic.claudecode`, server-managed settings from the Claude admin
  console or a gateway, or the computed output of a `policyHelper` that such
  a profile declares
  ([policyHelper](https://code.claude.com/docs/en/settings-reference#policyhelper)).
  Each can set `autoSubmit` above ae's own layer. A `policyHelper` declared in
  the managed file refuses with that file.
- Direct typing. Text typed straight into the orchestrator's Claude during or
  after a dictation can move Claude's insert anchor, and Claude can then drop
  the transcript. The send lock holds ae's deliveries, not typing, and ae
  cannot tell spoken text from typed text in the composer.

A dictation in a Claude pane holds ae's deliveries to it. Before each paste,
Enter and Escape, ae reads the pane once more under its send lock. A frame
that shows the warmup, a measured recording or transcribing row above the
composer (read on its printed rows, where interim text before the bar reads
as the label alone), the hold label alone, or a voice word in the mode row refuses
that effect with `Claude dictation on the pane`. On the orchestrator seat that
a hold-mode launch proved, a frame whose voice footer ae cannot read refuses
as well. Claude's `paste again to expand` row, drawn in place of the `⏵` mode
row while a fresh paste chip sits in the box, is a readable footer: without it
ae's own paste would never get its Enter. Claude Code 2.1.336 scrolls a draft
taller than the composer and draws its borders as `─── ↑ N more ───` (the `❯`
row hidden above) and `─── ↓ N more ───`. ae reads them as the composer's
borders, so a long paste on a small pane still gets its Enter, and a label above
the scrolled border still refuses it. A dictation the human starts after that last read and before the key
lands is not seen: the read narrows the window, it does not close it.

The panel opens on the orchestrator incarnation the last fleet read proved:
its live `@ae_session_uuid`, its meta, the one `session_id` that meta records
and its seat overlay `orchestrator.config`. It shows and writes that
incarnation only. When no orchestrator runs, opening the panel starts the seat
as `ae orchestrator` does, and a stopped seat resumes its own session. A start
creates the launch server when its socket does not exist yet; a socket path
that exists but does not answer starts nothing. A seat stopped by a host reboot
resumes on the same last-live proof as `ae <name>`; the
panel says `waiting for the orchestrator seat` until a fleet read proves it,
and a start that fails says why, never a note the start wrote before it. A
role claim without the seat overlay starts and resumes nothing: the panel says
so on its line. A panel bound to no running orchestrator is a
status column: its header names `orchestrator`, its body holds one line, its
composer row says `read-only`, and it acts on nothing. The line is the start's
own, `orchestrator unproven: <why>`, the session that holds the orchestrator
role under another name with the `ae <name>` command that reaches it,
`orchestrator stopped; O starts it` when the seat it showed stops (the panel
never starts it again by itself), or `orchestrator replaced; O reopens` when
another incarnation took the name while it was open. To start that stopped seat
or bind a replacement, hide and reopen the panel.

If the panel says `orchestrator not started: a live canonical namesake exists
without proven orchestrator state`, it stays read-only until a fleet read proves
the seat. The open panel then binds the seat without another start.

An app started on the orchestrator (`ae app orchestrator`, or a handed-over
view of it) opens the panel full screen when the seat runs.

The app also starts the orchestrator when the owner starts ae: bare `ae`, a
launch that lands in the app, or `ae app` typed outside tmux or in an ordinary
pane (see Autostart under [`ae orchestrator`](reference/commands.md#ae-orchestrator)).
The start runs in the background after the app has taken the terminal, and the
app never waits for it. A start that succeeds shows nothing. A start that fails,
or a seat that waits on a login, shows its one line as a notice, once. An app
opened by a session, handed over on a restart or started in an agent seat starts
nothing. `[workspace] orchestrator_autostart = off` and `AE_NO_AUTOSTART=1`
switch it off.

### Sidebar entry

The sidebar's first row is the orchestrator's entry: `◆ ae orchestrator`
(`O ae orchestrator` with `icons = off`). The label is display only: the
session is still named `orchestrator`. One blank row separates the entry from
the summary and the sessions below it, so the summary stays directly above the
list. The blank row is no click target. It is no session row: the summary's
counts, the digits, the order and the `Stopped (N)` group leave it out. It
carries the needs-you mark (`⚠`, `!` with `icons = off`) while the
orchestrator waits on you. The row comes out of the Agents body: the list keeps
the rows it had, and the Agents block starts one row lower and is one row
shorter.

- A click on it does what `O` does, and the same click again hides the
  panel. A right-click opens no menu.
- `k` or `↑` on the first session puts the keyboard cursor on it. The row is
  lifted and the selected session stays selected. `Enter` there does what `O`
  does, and `Enter` again hides the panel. `j` or `↓` returns to the first
  session. The first `Esc` only leaves the entry. Every other key, and a press
  of either button, leaves the entry and then does what it always did. `!`
  keeps its ring and does not start from the entry.
- The cursor reaches the entry only while the sidebar is on screen.
- While no orchestrator runs, the entry says
  `ae orchestrator stopped; O starts it`; a narrower sidebar says
  `ae orchestrator  O starts it`, and a narrower one `ae orchestrator`. While
  an open panel waits for the seat or cannot prove it, the entry says the
  panel's words where they fit, else the label alone. Before the first fleet
  read it says the label alone.

### Web link

Every open panel, bound to a seat or not, draws `ae web` in its header,
left of the mic, `pane` and the note of a narrow layout. The control yields to
the panel's title: a header with no room left of it for the whole word
`orchestrator` draws no control, and `W` still works there. The agent names
behind the title are cut for the control, as they are for `pane` and the mic.
A click on the control, or `W` while the panel is open, asks the `ae web` of
this state root to open the web view in your default browser, signed in
([Web](web.md#a-link-from-the-app)). The hint row
then says `ae web opened in your browser`,
``ae web is not running · start it with `ae web` `` or
`open the newest link from the ae web terminal`. The last one is what Linux
shows, where `ae web` opens nothing and prints the link in its own terminal.
macOS shows it when the opener fails and within 10 s of the last opening. While
writing, `W` is text.

On macOS, with no `ae web` running for this state root, the app starts one and
then asks it as above ([Web](web.md#started-by-the-app)). The hint row says
`starting ae web…` and then `ae web opened in your browser`. A second `W` while
the start runs says `ae web is starting…` and starts nothing more. A start that
fails says why on one line: `ae web did not start: …` with the cause (another
`ae web` holds the state root, the port is in use, or the start command's own
error), `ae web stopped during its start`, or
`ae web did not become ready in 10 s`. Within 10 s of its last opening, an
`ae web` that the app started answers
`ae web opened no browser · press W again in 10 s`. A running `ae web` is
always reused: the app never starts a second one or restarts it. Linux starts
nothing and keeps the text above.

### Topic list

With the orchestrator panel over the whole frame (`F`), and only then, a
column of 32 cells left of its chat lists the orchestrator's topics: the
same read the [web page](web.md) shows (`web::topics::collect`), never a
second reader of the memo or the board. Its heading is `Topics N · All`;
below it the groups Needs you, Moving and Unreadable, each topic on one row with its
dot (`●` `◐` `?`, `!` `>` `?` with `icons = off`), its title (the slug when it
has none) and, right-aligned, the DECIDE items that tag it and still need you
(`2 decisions`). A topic stands under Needs you as on the page: its state is
`needs`, or such a decision tags it. Your own open ask and a delivered answer
leave a topic in the group of its state. Under Needs you, a row
`1 decision without a topic` counts the ones that tag none; a click on it
shows All in the detail, also when the detail was folded. One difference from
the page stays: dead seats do not stand in this list, the [sidebar](#layout)
marks their session.
Quiet and parked topics stand folded under `▸ Quiet, parked (N)` (`+` with
`icons = off`); a click opens or closes that fold. Closed topics are not
listed. The wheel over the list scrolls it, and no click or wheel there
reaches the chat. `T` or a click on the panel header's `T hide` folds the list
and gives the chat its width back; `T` or `T topics` shows it again. The fold
lasts while the app runs, through `F` and through hiding the panel.

The list draws only while the panel is bound to its running seat and the
newest read is of that same incarnation and lists a topic; otherwise the
panel is the one it was without it. It needs a frame of 92 columns and 20
rows: the chat keeps 60. Smaller, the header says `topics need 92` or
`topics need 20 rows`. A side panel, its narrow fallback, the zoomed main
column and a closed panel draw no list, and `T` and `D` do nothing there. The
read runs on a thread of its own, every 5 seconds and one at a time, only
while a topic column is wanted: the panel full and bound, the list or the
detail not folded and no settings overlay open. No key and no lane read
waits on it.

#### Topic detail

Right of the chat, a column of 44 cells shows the selected topic, or All
while the heading row `Topics N · All` is selected, which it is at first.
All is headed `Decisions N` and lists every DECIDE item of the board once, in
board order, also those that tag no topic: its id (`D4`), its question, its
numbered options with `recommended` beside the recommended one, the topics it
tags (a legacy `#reserved` that is the last word is not shown); with none it
says `No decisions`. N counts the ones that still need you, and an item whose
answer was delivered says so (`Answered: 1) Yes`). A
topic shows its title, `#slug · group` and `reviewed <age>`, then its
Decisions (`Answered` when none needs you) and its open Asks with their request
ids, an unreadable checkpoint's raw text, its fields (State, What, Last, Next,
Sources, Closed because) and its earlier records, the newest 20 with their
session and age.
Every control and bidirectional character draws as a blank. One body stops
after 200 rows or its first 8 KiB with `… more not shown`, and nothing after
that is read. The detail stands while the read lists
a topic or the board holds a decision, so a board with no topic still shows
All without a list.

At 136 columns or wider both columns stand beside the chat, which keeps 60.
From 92 to 135 one slot of 32 cells at the left shows one of them: the column
that holds the keys, else the one it showed last. `D` or a click on the
header's `D hide` folds the detail; `D` or `D decisions` shows it again. With
both folded the read stops.

`Tab` gives the panel's keys to the list, the detail and the chat in turn,
past a column that does not stand; with none standing, or in a frame too
small for the columns, it does nothing. A column that holds the keys gives
them back to the chat when the frame becomes too small for it. With
the list holding them, `j`/`k`, the arrows and `PgUp`/`PgDn` move the
selection over All and each topic row, and the detail and the
[topic chat](#topic-chat) follow at once; the panel stays full, nothing is sent
and the draft stays as it was. `Enter` gives the keys to the detail, where the
same keys scroll it. `Esc` gives them back to the chat; a second `Esc` hides the
panel as before. A click on a row selects it, a click in either column gives it
the keys, a click on the chat gives them back, and the wheel scrolls the column
under it. While a draft is written, `Tab` does nothing, `T` and `D` are draft
text, and a click in a column selects but keeps the keys with the draft. A
refresh keeps the selected topic, also when it changes group; one the newest
read no longer lists falls back to All. A click selects the topic its own frame
drew under it.

#### Topic chat

While a topic is selected, the full panel's chat shows the turns whose own text
tags it, every turn from the moment the topic was selected on, tagged or not,
oldest first, and ae's own lines about what this app did. So an ask, an answer
or a `say` that arrives while a topic stands is never hidden; the untagged
history from before the pick stays cut. Each new pick starts that moment again,
and a side panel and back keeps it. The tag is the one the [web page](web.md)
reads for its chat: `#slug` standing as a word in the first 512 bytes of the
turn's text. The rule under the header says
`only #slug · a shows all`; while a draft is written or the keys are held it
says `only #slug · Esc, then a shows all`. `a`, a click on the heading
`Topics N · All` or `k` up to All brings the whole chat back, and so does a
read that no longer lists the topic. A topic that no turn tags says
`no turns tagged #slug in what the app holds`; until the first read of the chat
lands, it says `loading` instead. The `coverage incomplete` and `loading` rows
stay, because they name turns the app has not read.

The app cuts only the turns it holds: the session's journal, the lead pair's
current conversations and then their earlier ones ([Reading](#reading)). It
reads nothing older for a topic. The 500 turns the web page carries are no limit
here.

A change of topic shows the newest turn and drops the turn mark. Until the new
chat is drawn, a press on a turn, its links or a fold row, and `[` / `]`, read
after the change do nothing: the old frame's turns moved or went. Writing and
sending work as under All: the line goes out as typed, with no tag added, and
the draft stays. The sent ask is a row of the whole chat and of the topic's
chat, because it is sent after the topic was selected; its outcome, `sent`,
`uncertain: …` or `not delivered`, also shows on the hint row. A side panel, its narrow fallback
and the main column always show the whole chat. The selection stays, so the
full panel cuts the chat again. Under 92 columns, and with both topic columns
folded, the full panel still cuts it.

### Orchestrator board

The orchestrator's board is one record of what needs the human, in its session
directory (`desk-record`), always replaced whole and never edited in place.
Only the orchestrator seat writes it, with its `desk` helper
([Helpers](reference/helpers.md#board)); the chat and the Telegram bridge only
read it. It has five sections in this order: DECIDE, COMING, RUNNING, WAITING ON OTHERS and
LINKS, with items `D1` to `L99` of at most 160 characters and up to three links
each, a web URL or an absolute path. It holds at most 16 items in all and, inside
that total, at most 12 DECIDE, 6 COMING, 6 RUNNING, 6 WAITING ON OTHERS and 4 LINKS
items. `desk set` reports each refused input line with its reason. Run `desk set --dry-run`
with the same input to validate it without writing the board.
The chat's `/board` opens the board outside the chat lane ([Chat](chat.md#what-it-shows)).
Telegram shows a pin and answers `/board` with the full board ([Telegram bridge](reference/telegram.md#the-board-message)).
All three views show LIVE beneath the board. When `desk check` finds obligations
missing from the board, the first LIVE row shows `unboarded: N, oldest <age>`.
The age is measured at the LIVE sample time. The chat counts the fleet.
Telegram counts sessions in its outbound scope, including both ends of a relay.
A strict evidence gap in a session omits the count in views that include it.
A relay gap omits the count in views that include both endpoints. A count of
zero omits the line. A standing observed condition leads its seat's row with the watchdog's detail and time,
when known. Otherwise the row shows the declaration. The chat's `/board` keeps the
declared state as a suffix when the observation leads. The pin shows the
seat's time as `since HH:MM` (UTC) and fits whole rows within 3,900 UTF-16 units.
The fleet overview uses the combined attention reason for human needs. When
an observation supplies that reason, the need uses its detail and age. A LIVE
`human prompt` can give a `blocked` need. An absent pane with no alert time
shows `-` for age and leads dated needs. When an observation leads, a declared
block or waiting-user question follows its detail. This includes a stale seat
with one of those declarations. When an observation moves the last worker to
NEEDS YOU, the open-ask count moves to that section's session heading. The web
state exposes fleet counts and has no per-seat roster.

The backlog holds what the orchestrator parks on purpose: up to 30 items of the same
shape with ids `B1` to `B99`, in a second record of the same directory
(`desk-backlog`), replaced whole by `desk backlog set`. The readers are `desk backlog show`,
the chat's `/board` and `/board backlog`, and Telegram's `/board backlog`.
It is a record of its own because an older core
that meets a `B` line or a 17th item refuses the board record and then replaces it:
the board's record keeps the grammar and the limits that core reads, so a rollback
never erases a parked item. The core stamps each backlog item with the date its id first
appeared (a kept id keeps its date, a returning id gets a new one), which the chat shows
and the orchestrator never writes. The Telegram pin, the web column and the
app never show the backlog.

This app draws no board column, board tab, board keys or `desk` cue: its
header names the work of the fleet ([Orchestrator panel](#orchestrator-panel)),
and in full mode the [topic list](#topic-list) counts the DECIDE items per
topic and the [topic detail](#topic-detail) lists them. The `desk` helper and
the watchdog still use the board record. A view saved by a core that still
drew the column may carry its width, its hidden state and its tab. The app reads
such a view whole, keeps every other setting and writes it back without them.

`desk check [--all]` reads the board and the fleet and lists what ae itself owes the
owner: an open ask of the owner, a relay whose target has not answered, a seat
waiting on the owner. It writes nothing. A board item matches an obligation only
when its text or link carries the obligation's exact typed id (the request id,
or `session:agent`) as a whole token, and even then the match is only a hint.
Every line under `unboarded` is a candidate, not a finding: the board may name
it in other words, so the orchestrator judges each one by hand. A stopped,
missing or unreadable target, a lost fleet source and a seat whose launch the
record cannot prove stay `unresolved coverage`, never answered
([Helpers](reference/helpers.md#board)).

When a changed fleet overview carries the watchdog's `Desk stale` line, the
line gives the count from the same check and shows up to three candidate ids.
It shows `+M more` when it omits candidates and points the orchestrator to
`desk check` for the full report. With zero candidates, the line simply asks
the orchestrator to refresh the record. If the fleet count is unavailable,
the line says `Unboarded: unknown` and still points to `desk check`.
Below it, each shown id that is an open question of the owner gets a line of its own,
which says since when the question is unanswered.

When the board session's journal ties a DECIDE item that still stands to a choice of the
owner, `desk check` ends with `answered on the board (N)`, one line for each such item, and
prints no such section otherwise. The owner's choice is the bare line `D<n> <k>` with `<k>` an
option the item's text offers. Each line says `held` when nothing relayed the choice, `sent`
when a relay bound to it, quoting the item as it stands, has a receipt, `stop` when a relay of the
same item has no known receipt, was not delivered or sent another answer, and `unknown` when the
evidence cannot be tied to the item as it stands: a reused id is a new item, a choice made before
the item last changed was made on other words, and a journal that is not whole proves nothing. A
line is advice. It never closes the item, replays a choice or changes the exit status, and `sent`
claims delivery to the target only. The orchestrator decides what to do with the item.

The owner's standing rules for the orchestrator are one file, `orchestrator-rules.md` in ae's state
root. State a rule in the panel's composer in your own words and the orchestrator writes it into the
file with the id of your input beside it; or edit the file yourself. A launch hands the orchestrator
the file's content, and the watchdog sends a running orchestrator one `RULES UPDATE` turn when the file
changes ([Owner standing rules](https://github.com/clemens33/ae/blob/main/contrib/aeorchestrator/README.md#owner-standing-rules),
[commands](reference/commands.md#the-orchestrator-seat)).

## Session menu

While browsing, `m` opens a menu on the selected session's card; a right press
opens it on the card under the pointer, also while writing or held; the draft
or the held reason is still there when it closes. The safe rows come first:
`Start` on a stopped session or `Relaunch <seat>` for a dead agent with a pane,
then `Activity…` and `Memos…` on either. A rule
separates them from the destructive rows below it: `Stop…` (`Stop...` with
`icons = off`) on a running session, and `End…` on either. The orchestrator has
no menu. The first row is focused when the menu opens, so `Enter` right away
never asks a destructive question. `s`, `r`, `a`, `o` or `e` or a click acts,
`Enter` chooses, and `Esc`, `^C`, `m`, a right press or a press outside close
it. Opening it makes no choice for you and selects no card. Browsing, `s` does the Start-or-Stop item at
once on the selected session: it starts a stopped session, and on a running one
asks the Stop question below.

If an agent dies in its pane, press `m` then `r` to relaunch it at once.
The header reads `⚠ <seat>: <cause> · m relaunches it`. While writing,
press `Esc` first. Where the menu cannot act, the header gives the command
`ae @<session> relaunch <seat>`. A narrow header shortens the cause first.
If the cause does not fit and has fewer than twelve cells, the header says `dead`.
The menu names the highlighted dead agent or the first dead agent with a pane.
The app checks the session record again. The command refuses a living agent.
If the agent stays dead, run `ae @<session> relaunch <seat>` to see why.
A line that says `waits for relaunch` can go to the same launch only.
If the agent gets a new launch, the line comes back. Read it before you send it again.

`Activity…` and `Memos…` open the same two read-only dialogs the tmux session
menu draws, with the same rows: the newest 30 curated journal records
(`state`, `done`, `goal`, `spawn`, `retire`, `relaunch`, `reseat`, `ask`,
`review`, `reply`, the watchdog's start and stop for non-`ae:` actors and the
effort records), or the latest memo per topic in `ae brief`'s order, at most 30.
They work on running and stopped sessions, inside tmux or not, and also on a
card the menu refuses to act on. The loader reads the rows once, off the
draw loop; the menu stays up, with `reading Activity of <name>…` on the hint
row, until they land, and a menu closed before then drops the answer. The rows
belong to the incarnation the card drew: a running session's live
`@ae_session_uuid` must equal the record's `session_id`, a stopped one is
proved by the card's own `session_id`. When that proof, the events or the memo
file is missing, damaged or another incarnation's, the dialog names the gap
(`activity|memos: unavailable (…)`) and shows no row. Every drawn cell is
neutralised first. `j` / `k`, `↓` / `↑`, `Tab`, `PgDn` / `PgUp`, `Home` and
`End` scroll a dialog taller than the window, `q`, `Esc` or `^C` close it, and a
window too small for it (16×7) closes it with a hint.

The menu acts on the card as that frame drew it. A card in an
unknown state, on another tmux server, or whose record names no single
`session_id` shows why in the menu, and its item refuses with that reason. A
record that no longer names the session the menu was drawn from refuses too.

`Start` is the fleet picker's own stopped-row job — the ordinary launch owner
behind the same captured-client proofs, run in the background by tmux — so it
resumes the session and then moves this client to it. Outside tmux there is no
client to move: `Start` resumes the session the same way with nothing attached
(`Starting '<session>'.`), after proving the record is still the incarnation the
card drew. A stopped session recorded on another tmux server refuses. `Stop…`
asks first; outside tmux it asks about the session on its recorded server (a
record naming no tmux server refuses, `its record names no tmux server`), and the
answer re-proves that server, the session's id and the deadline under the stop's
own lock. The question
says what a stop does and, on the app's own session, that this app closes;
`Cancel` is focused. `s` / `c`, `←` / `→` or `Tab` move the focus, `Enter`
presses it, `y` stops and `n`, `q` or `Esc` cancels. The answer is proven again
against what the question captured: its deadline, the session's record and
the client you asked from. The stop is then handed to the same guarded owner
the tmux session menu's Stop uses, which proves the tmux session, its server
and that client again under its lock. `Stopping '<name>'.` means it was handed
over, not that it finished.

`End…` asks first, in the app's own modal, inside tmux or not, with nobody
attached. An agent never answers it. The question is built from the record and
from the server the record names, never from a client: the menu's archive plan
(`It is removed from the session list.` and `Its history is kept in the
archive.`; a session with no history says `It has no history to archive.`),
what happens to its agents' conversation files (kept), the commit
and push of a git-mode session, and on the app's own session that this app
closes. A menu End keeps the session's history in the archive and its agents'
conversation files, whatever the session's config default for
`purge_agent_history` says, and the owner proves that plan again under the
lock. It still removes the live session state after it archives, as `ae end`
does. A record naming no tmux server refuses, as does one that
no longer names the session the card drew or names a `mode` ae does not know. A server that does not answer
refuses with `its tmux server did not answer; if it is stopped: ae end
--assume-stopped --keep-history <name>`, except on a stopped card whose server is proved gone
by the host's reboot: that question says `Server gone; proven stopped by the
host reboot.`. `Cancel` is focused. `e` / `c`, `←` / `→` or `Tab` move the focus,
`Enter` presses it, `y` ends and `n`, `q` or `Esc` cancels.

The answer hands the end to a detached owner, so it finishes after this app's
own pane is gone; `Ending '<name>'.` means it was handed over. Everything the question froze travels with it (the session's
`session_id`, its server and that server's process, the plan, whether it
commits and pushes, the deadline) and is proved again under the session's lifecycle lock before anything is written; a
session that changed is refused and left running. The target is that one
session: one named `all` ends only itself. The order is `ae end`'s: stop, git,
archive, delete. When the archive cannot be published after the session has
stopped, nothing is deleted and the journal says `FAILED: session STOPPED, not
ended: <reason>`; the session is resumable. The hint row is what comes back:
`Ended <name>`, `End <name>: <that line>`, or, two minutes on with neither seen,
`End of <name>: no result yet; see ae list`. That last line claims nothing: it
also stands for a refusal that wrote no journal line. `Ended` means its record
directory is positively gone; a directory that was replaced or cannot be read
tells nothing.

A menu or question takes only input made after a frame showing it was written:
a key typed before then is dropped and the hint row says to press again. One
that does not fit the window closes, and the hint row says so.

## Working in a seat

Outside tmux, a click on a seat, `/open <seat>`, `o` / `oo` on the highlighted
seat and the orchestrator panel's `pane` word hand the app's terminal to that
seat's pane: the app steps aside and tmux attaches this terminal to the seat's
session with the seat's pane selected, so you type into the seat, colours and
resize included, and `^C` reaches the seat's tool. The status line names the way
back: `F12` or `C-]` returns to `ae app` (`prefix d` works too), and the app
redraws where it was, with its draft, its scroll and its selection as they
were. `v` outside tmux still refuses (`refused: peek …`); inside tmux a click
keeps opening the read-only peek below and `/open` moves your tmux client
([Opening a seat](#opening-a-seat)).

The seat is proved as `oo` proves it, on the server the session's record names,
and only one app views a session at a time: a second one is refused before it
attaches (`refused: view <seat>: another ae app is viewing <session>`). The
proof runs again after the app's input is parked and right before tmux
attaches, and a pane that no longer proves refuses in the first proof's words
(`its pane carries another agent`), one that proves as another pane or
incarnation with `its pane changed after the proof`, and a session record that
now names another tmux server with `<session>'s recorded tmux server changed
after the proof`. The return
keys act only for the terminal the app handed over; anyone else's `F12` or
`C-]` reaches their pane as before. If the seat's pane cannot be selected once
attached, the terminal detaches straight back. On return the session's window
and pane are put back as they were, but only when nobody moved them meanwhile.

A refusal says why on the hint row: `refused: view <seat>: <why>` for a click,
and the chat's own line for `/open`, `o` and `pane` (`refused: /open <seat>:
<why>; nothing selected` for a failed proof or a stopped session, as inside
tmux). A session on your own tmux rather than an ae-owned server is refused
there too (`pane view needs an ae-owned tmux server; <session> runs on your own
tmux`). When tmux cannot attach, the app comes straight back with the reason
tmux gave: the first line tmux wrote on stderr, cut at 100 characters
(`refused: /open <seat>: tmux: no server running on …`), or only the exit code
when it wrote nothing (`tmux ended with 1`); `tmux did not start` and `tmux was
stopped by a signal` are said as they are. tmux's words go into a scratch file,
never onto the terminal; when ae cannot make one the view is refused before the
terminal moves (`ae cannot make a scratch file for tmux's words`). The terminal is always back in the
app's raw mode, screen and mouse reporting before that line shows, and the
return of a view that ran says `back from <seat>`.

## Peeking at an agent

Click a seat in the sidebar, or `v` on the highlighted seat, and that seat's
live screen replaces the chat where the chat lane is: the seat's screen and
recent history as plain text. The sidebar stays drawn and clickable (a [zoom](#zoom) hides it, and `X` reaches the zoom from the view), and
clicking another seat retargets the view. Nothing is typed into the seat, no
record is written and no client moves. The seat is the one `oo` would open,
as the last frame drew it; with no session selected or none highlighted, in a
stopped session, with no readable record directory, or outside tmux, the click
or the key opens nothing and the hint row says why (`refused: peek <seat>:
<why>`, or `refused: peek: no session is selected`).

Every capture, the first included, proves the pane as `oo` does: the session is
on the server the app runs on, the roster still seats that name in that slot,
the pane carries it, is alive and is listed in the session. A pane that fails
the proof is not read; the view shows the refusal by name (`refused: peek
<seat>: <why>`) in place of any earlier text. A capture tmux did not return
shows `capture failed: tmux did not return the pane's screen`, an empty screen
`(the pane shows nothing)`; the status line then reads `not captured`.

The reader captures again every 500 milliseconds: 200 lines of history above
the screen, the newest 400 kept, at most 2000 characters a line (`…` ends a cut
one). Pane text is hostile, so each line is neutralised when painted (a
control character or escape shows as `�`) and then wrapped to the chat column,
each continuation row two cells in. No colour is requested.

The column header and rule stay; under the rule a status: `loading` until the
first answer, then `captured Ns ago · R rows`, led by `STALE · ` from 5 seconds
on. `j` / `k`, `↓` / `↑` scroll a line, `PgUp` / `PgDn` a page; the wheel
moves one session a notch over the session list, three rows a notch over the
Agents body or the viewed screen, and nothing anywhere else. Scrolled back,
the view is paused: a newer capture waits
(`paused · B back · newer waiting`) and is shown once you are back at the
newest row; a refusal or a failed capture shows at once and returns to the
newest row. `Esc`, `q`, `v` close it (`q` here is no `qq`), `^C` quits at once;
so do a click on the selected session's row and any session switch, which land
back in that session's chat. Every other key, a paste and every other press is
swallowed, so none reaches the pane; session keys wait for `Esc` first. An
upgrade restart waits while a seat is viewed.

While a seat is viewed the composer writes nowhere: its row reads `viewing
<seat> · read-only · Esc chat`, and the keys row `viewing   Esc chat`. `y`
copies nothing here: it only shows the note `drag to copy text`. A mouse drag
over the viewed text copies as in the chat, and the outcome note rides the
keys row.

Named limits. The pane can change between the proof and the capture of one
cycle; the view only displays, so nothing is moved or typed on that account.
A capture is plain text: styling and images the seat's tool draws are not
shown.

## Reading a linked file

A plain press and release on any file-link cell opens that occurrence in the
chat column, read-only, with the sidebar still live unless the frame is [zoomed](#zoom) (`X` zooms and unzooms with the reader open). Wrapped links and wide
characters work on every covered cell. A press changes no mark or draft; dragging
selects text instead. Another press, key, wheel notch or changed view cancels the
pending click. A stale link says `refused: read: the view changed`. Web links keep
the ordinary turn-mark toggle and show the link hint ([Links](#links)).

`r` on a marked turn (`[` / `]`, or a click outside a file link) opens its first
file link. Both paths use the same list over every displayed part, including
options and evidence, before folding, clipping or scrolling. Duplicate occurrences
stay separate; web URLs are omitted. Closed asks use the displayed excerpt;
Accepted turns have no links. A turn with no file link says `no file link in that
turn`. With no mark the hint row says `no turn marked - click one or press [ ]`,
and a mark the lane no longer holds is cleared (`that turn changed or left the
lane - mark it again`).

In the reader, `n` / `p` visit the next / previous file occurrence and stop at the
ends. Each step opens at the top in that link's default mode. More than one link
adds `first of N links` or `K of N links` to the header, including while loading
or refused. One link has no position suffix.

The file is read once, off the UI thread, and only when it is a regular file
whose real path lies under the session's work dir or your home: a path that
leaves both by `..` or a symlink, a missing file, a FIFO or device, a file over
1 MiB or 50,000 lines, and a file with a NUL byte in its first 8192 bytes are not
shown, and the panel says why (`refused: read <path>: <why>`) where the file
would be. The terminal's own link still opens such a path. Text is decoded
lossily; every line is neutralised when painted (a control character or escape
shows as `�`), a tab expands and a line wraps to the column with its
continuation rows two cells in. A line over 2000 characters ends in `…`.

A link to a folder under the same two roots shows the folder's tree, read-only
and without line numbers: folders first, then names in byte order, each entry
once under `tree`-style branches with an `ls -F` mark (`/` folder, `@` link,
`|` FIFO, `=` socket). The tree is listed off the UI thread and never opens an
entry: a symlink is a link entry and is never followed, and a FIFO or device is
named, never opened. It lists three levels, 300 entries and reads at most
10,000 entries in all (one more is fetched, unread, to tell whether a count is
exact), level by level, so a cut falls on the deepest and last
folders: a folder whose entries were cut ends in `+N more` (`+N or more, not all
read` when the read bound ran out inside it), and a folder not listed, at the
third level or once the bounds are spent, ends in `…`. `.git` and `target` are
named with `…` and never listed. A name is one row: a control character, tab,
newline or bidi control in it shows as `�`. A folder that cannot be listed is
refused by its error; a deeper one that cannot be listed says `(unreadable:
<why>)`. Named limit: a folder named like a visual file (`site.html`, say) gets
that file's note below, not a tree, because the extension decides before any
read. A child folder is listed in turn only if its real path is still where its
parent listed it; one that was swapped for a symlink says `(changed while
listed)` and is not descended. Named limit: a process running as you that swaps
a child folder for a symlink in the instant between that check and the listing
gets the names under the link's target shown, even outside both roots; contents
are never read.

A link to a file a browser opens is not read at all. The extension decides, without
regard to case and before any read: `.html`, `.htm`, `.xhtml`, `.svg`, `.png`,
`.jpg`, `.jpeg`, `.gif`, `.webp`, `.avif`, `.bmp`, `.ico` and `.pdf` (a `:line`
suffix does not hide it). For these the reader shows neither the raw markup nor
`binary file (NUL byte)`. The header says `not read`, and the panel names the kind
and the one action that opens it, with the hint row's own words for the platform:
`HTML page: ae does not render this file. Press Esc, then on the link:
Shift+Cmd+click to open link. Your system opens it in your browser or default app.`
(`SVG image`, `image` and `PDF document` are the other kinds; elsewhere the hint is
`Ctrl+click or Shift+click to open link`, and [Links](#links) has the modifier per
terminal). A click, `r` and `n` / `p` give the same note, and `Esc` returns to the
lane, where the link is still the same terminal hyperlink. ae opens nothing itself,
does not check that the file exists and never looks inside it, so a file with
another name or extension, such as an unlisted binary, keeps today's answer.

Markdown files (`.md` or `.markdown`, case-insensitive) open rendered: headings,
nested lists, emphasis, code, quotes, rules and tables. One blank row separates
blocks, but not the items of a tight list. Link targets remain dim
text, images show as `[image: alt](target)`, and HTML stays literal. Nothing is
fetched or opened. `m` switches between rendered and raw Markdown without another
read; switching or resizing keeps the top source block in view. Other files keep
their raw view, where `m` does nothing.

The chat lane draws what an agent wrote through the same Markdown: an assistant
turn, a seat's line, a whole answer and each part of a decision card, with the
reader's headings, lists, quotes, code, rules and tables. A line break in the
source stays a row break there, where the reader joins it. A card keeps its
labels, bullets and hanging rows, and its option words are rendered. Your own
lines, ae's notices, journal summaries and a turn that is only a flattened
summary stay plain. A turn is drawn whole or not at all: if any part of it
cannot be rendered, or it is over 64 KiB of source, 2000 rows or 200,000 cells,
or the column is under 20 cells wide, the turn shows the text it always did,
unmarked. A file path in a rendered turn is as clickable and as readable with
`r` as before, in the order it is drawn. Link targets stay text and OSC 8 is
unchanged. A drag copies what is drawn, and `y` copies the turn's source. `ae
chat` prints the same turns without their Markdown marks
([Formatting](web.md#formatting)).

A decision card that stopped standing stays in the lane as a closed card, drawn
like the standing one (same layout, same Markdown, same fold) but headed
`DECISION · closed`, at the time it was declared, with your reply below it in
order. It never says which option you took, and it is history, not a need:
the sidebar, the badges and Needs you read the seat's verdict, which a closed
card does not touch. See [Closed decisions](chat.md#what-it-shows).

Markdown headers add `rendered` or `raw` before `rows A-B/N`. Other files keep
`Read · <path>[:line] · rows A-B/N`. Raw lines are numbered in a gutter. Any
`:line` link opens raw, jumps with three rows of context above the line and
shows its number in bold; `m` can then render it. `j` / `k`, `↓` / `↑` scroll a row, `PgUp` /
`PgDn` a page, `g` / `Home` the top and `G` / `End` the bottom, and the wheel
three rows a notch. `Esc`, `q` or `r` close it and the lane comes back as it
was, with the mark, the scroll and any kept draft untouched; `^C` clears a kept
draft first and quits when there is none, as in the lane. A click on the selected session's row closes it too; a click on another
session or a seat leaves it. Every other key and a paste is swallowed. Nothing
is typed, written or journaled, and ae never opens a web URL itself. An upgrade
restart waits while a file is read.

Rendered output has limits: 50,000 rows, 2,000,000 cells including code padding,
32 table columns, and 32 nested quote/list items. A block beyond the column or
nesting limit appears raw after one note. Past the row or cell limit, the whole
document opens raw. The header and `m` say why.

In the reader and the chat lane, a table can use up to 240 cells across.
When space runs short, the widest columns wrap and a dashed line separates rows.
If a column would have to shrink below six cells, each row becomes a list of
headings and values. In the chat lane, you can open a wrapped path or URL
from any piece.

Named limits. The file can change between the check and the open, or after it
is read; the panel shows the bytes it read. A terminal that reports Cmd-click as
an ordinary press lets ae handle it. Closed-ask excerpts stop at 80 characters:
any file token touching the synthetic `…` is omitted from the reader list and
click cells, even a path ending exactly at character 80 when more text follows.
Its legacy terminal hyperlink remains; those cells keep the turn-mark toggle and
show the link hint.

## Long turns

A turn of more than thirty rows, as the app draws them at the chat's width, shows its first
24 and a dim row `... N more lines · click or [ Enter`; thirty rows or fewer show whole. A fold must save at
least one rendered row; the fold row is one row here, so that rule never moves the
thirty-row line. The fold row is a
click target and `Enter` on a marked turn that has one toggles it too, the mark kept;
the unfolded turn ends in `show fewer lines`. Enter with no mark, on a short turn or
over a composed draft keeps its usual job and never puts the draft aside. A decision
card, standing or closed, folds after its options are split. Which turns you opened lives only in this
app's memory, per session incarnation: a different session, a replaced one or a
restart shows every turn folded, and a new turn starts folded. A sent ask's header
reads `to <seat> · sent`; a failed outcome keeps its alert line. The ask body is the
stored whole text; one that could not be read shows its summary and the reason in
the header ([Residuals](#residuals)). `/more` is the tmux chat's: typed here it is
refused with a hint to use the fold row.

## Day separators

A turn's header shows its time as `HH:MM`, in the last zone the app read from tmux for the session.
If the app has no usable zone, the rule above the turns says `times in UTC` or `UTC`. A dim
row `── Tue 2026-11-03 ──` (weekday and ISO date, same zone) stands above a turn whose day differs
from the turn before it, and above the lane's first turn unless that turn is from today. The row
belongs to no turn: a click on it marks nothing, and it never counts in a turn's rows.

## Copying a turn

To copy text you drag over it ([Selecting text](#selecting-text)). To copy one
whole turn out of the chat, mark it and press `y`.

A turn is marked by a click on it, or by `[` / `]` in browse mode (they are
draft text while writing and swallowed in Settings). The mark shows as a bar in
the first cell of each body row (`|` with icons off) and the speaker restyled,
and the chat scrolls to keep the turn in view. It stays after a copy, so `y`
repeats, and clears when you select another session; opening and closing
Settings keeps it, and `Esc` keeps its usual job. A click while writing returns to
browsing, keeps the draft, then marks.

`y` copies the turn's body only, not its `speaker time` line: the recorded text
with every control byte except line breaks and tabs shown as U+FFFD, and
nothing added. It goes to tmux's default paste buffer (`prefix ]` pastes it)
with `tmux load-buffer`, and also to the terminal clipboard (OSC 52) of the one
client provably showing the app: the clients whose active pane is the app's,
the one with the newest input. None or a tie names nobody, and the buffer is
still loaded. Outside tmux there is no buffer and no client: the app writes the
text to its own terminal as an OSC 52 write, up to 65536 bytes. The hint row
says what happened for a few seconds, and never that the clipboard was
reached, because neither tmux nor the terminal gives an acknowledgement:

| Hint row | Meaning |
|---|---|
| `copied N lines to the tmux buffer; terminal clipboard if your terminal allows it` | loaded, with a client named |
| `copied N lines to the tmux buffer only - <why>` | loaded, no client named: `no tmux client is showing this app`, `two clients showing this app were active in the same second`, `the tmux clients did not answer` or `the client name failed its grammar` |
| `copied N lines (preview only: <why>) to the tmux buffer…` | the text is not the whole body ([Residuals](#residuals)) |
| `copy failed: …` | tmux refused the load |
| `sent N lines to the terminal clipboard - unconfirmed` | the app is not inside tmux: it wrote the text to its own terminal as an OSC 52 write, which nothing acknowledges |
| `not copied: N bytes is over the 65536-byte clipboard limit` | outside tmux only: the text is refused whole, never cut |
| `no turn marked - click one or press [ ]`, `nothing to copy: that turn has no text`, `that turn changed or left the lane - mark it again` | nothing was copied; the last one also clears the mark |

The terminal must take OSC 52, and inside tmux let tmux use it. iTerm2: Settings > General >
Selection > "Applications in terminal may access clipboard". Terminal.app has
no OSC 52. Alacritty with `TERM=alacritty` needs
`set -as terminal-features ',alacritty*:clipboard'` in tmux (with `TERM=xterm*`
tmux's default `terminal-features` already carry the clipboard). Inside tmux the
paste buffer works regardless; outside tmux the OSC 52 write is all there is.

## Selecting text

Drag over drawn text with the left button in the chat, the composer while
writing, a viewed seat, the session list or the Agents body. The cells light up
while you drag. Reverse video makes already reversed text show its inverse.
Releasing the button copies exactly the lit text the way `y` does. The hint row answers with the same
`copied N lines to the tmux buffer; …` words (outside tmux,
`sent N lines to the terminal clipboard - unconfirmed`); while a seat is
viewed the answer rides the keys row instead, for a few seconds.

The text is the drawn cells, row by row, each row cut at its last character
and the rows joined by a newline (an empty row stays, nothing follows the last
one). A wide character is taken whole from either of its cells, a control byte
reads as the blank the terminal gets, and a marked turn's bar is never part of
it. A drag stays inside the panel where it began. The sidebar rule and header
are outside those regions. In the composer only the rows
between the address and the hint are selectable. The elision rows copy as blank
lines. Typing or editing clears the selection and updates the draft as usual.
The draft preview in browse mode still opens the composer on click.

Press `Alt+y` while writing to copy the logical draft, including text offscreen,
line breaks, tabs and spaces. The copy uses attachment labels and replaces other
control characters with U+FFFD. On macOS, configure the terminal to send Option
as Meta for `Option+y`. Copying leaves the draft and cursor in place. An empty
draft reports `nothing to copy: the draft is empty`.

If the app redraws between your press and the start of the drag, the drag
can still start when the panel under the press has the same size, position
and selectable text. Changes in other panels do not cancel the press.

A press with no motion is the click it always was, a border still grabs first,
and the wheel is unchanged. `Esc` with a selection held only clears it (a second
`Esc` does what it always did); so does the next press. The selection also
goes, copying nothing, when what you selected changes before the copy leaves:
another session, Settings or a seat view, a resize, or the cells under
it. While the button is down and until the copy is out, a new read of the chat,
the session list or the looks waits (a seat capture, in its column), the
header's ask age stands still and a restart into a new core waits; they land just
after the copy, so the copy is the cells you saw. A drag with no mouse input for
10 s is cleared (`selection cleared: no mouse input for 10 s`). A copy leaves
only after the frame that shows it.

## Links

A web URL (`http://` or `https://`) or a repo-style path in a turn is a real
terminal hyperlink. ae never opens one itself, and ae and tmux hold the mouse,
so a plain click goes to ae and the terminal never sees it. Clicking a web link
(or a file link the reader does not open, such as a clipped excerpt path) keeps
the turn-mark toggle and, on release, says `Shift+Cmd+click to open link` (macOS) or
`Ctrl+click or Shift+click to open link` (elsewhere) on the hint row for five
seconds; a drag still selects text. To open it, hold the modifier your
terminal reserves for links: Shift bypasses the mouse capture where the
terminal needs it.

| Terminal | Open a link while ae holds the mouse |
|---|---|
| Ghostty, macOS | Shift+Cmd+click. `mouse-shift-capture` defaults to `false`, so Shift is not sent to ae (verified on Ghostty 1.3.1). No option makes a plain Cmd+click work under mouse reporting; `mouse-reporting = false` would stop ae's own clicks |
| Ghostty, Linux | Shift+Ctrl+click: the same `mouse-shift-capture` logic, and Ghostty's link modifier is Ctrl on Linux (its config docs, not tried here), so the hint's "Ctrl+click or Shift+click" alone does not open it |
| GNOME Terminal / VTE | Ctrl+click (measured on Ubuntu's default terminal) |
| iTerm2 | Option+Cmd+click (vendor docs, not verified here) |
| WezTerm | Shift+click (vendor docs, not verified here) |
| Kitty | Ctrl+Shift+click (vendor docs, not verified here) |
| Alacritty | Shift+Cmd+click on macOS, Shift+Ctrl+click elsewhere (vendor docs, not verified here) |
| Windows Terminal | Ctrl+click (vendor docs, not verified here) |

The text is underlined while a look is drawn. A path is one of

- `src/…`, `docs/…`, `tests/…` or `.local/…`, against the work dir the session's
  meta records,
- `~/…`, against your home,
- an absolute `/…` with at least two segments (`/open` and `/close` are
  commands, not paths),

with an optional `:line` or `:line:col` that stays in the text and out of the
link; the terminal opens the file, not the line. A relative path in a session
whose meta records no work dir stays text. Nothing else links: not a bare word,
a `memo` topic or a request id. The link is `file://` with an empty host and the
path percent-encoded; ae does not check that the file exists, does not
normalise `..`, and never links a path with a space in it.

Only the chat column's turns are linked, the orchestrator panel's turns as the main
column's, in the side, full and zoomed panel alike (the Settings About tab's addresses and the
seat view stay text), and the underline needs a drawn look. The visible text, the wrapping and the fold counts are the same with or without a
link, and a link a wrap cuts is two links with one id, so a terminal that
lights a link under the mouse lights both rows. The app writes the pair around exactly the cells
of the link, closing it before any cursor jump, and redraws a link's cells
every frame so a moved or dropped link never keeps a stale one on the terminal. Every body is neutralised
before it is scanned, and a URL is written only as printable ASCII with
anything else percent-encoded, so no record can end a link early, open a
second one or smuggle a control into it.

OSC 8 must reach your terminal. Terminal.app has no hyperlinks. Inside tmux
(3.4 and later, ae's floor), `terminal-features` must declare hyperlink support.
On its own servers, ae adds `xterm-ghostty:hyperlinks` at launch and upgrade,
including with `theme = off`, preserving existing entries. Detach and reattach
once so an already-attached client learns the capability. Your own tmux is
untouched. For other terminals, verify OSC 8 support and configure a matching
`terminal-features` entry in your tmux setup; unforwarded links show plain text.
Following a file link inside ae uses a plain click or
[`r`](#reading-a-linked-file) on a marked turn; memos and request threads have no
reader. For an HTML, SVG, image or PDF file the reader shows the note that names this
hint instead of the file. Dragging over a link selects and copies the visible text, as ever.

## Settings

`,` opens the Settings overlay (read-only but for the orchestrator profile row of the Config tab) over the whole pane, as does the
gear (`*` with `icons = off`) at the hint row's right end — the gear also
while writing, where `,` stays draft text; `Esc`, `q` or `,` closes it, `^C`
quits. While open the overlay owns every key and click: `Tab`, `1`-`7` and a
click on a tab title switch tabs, a click on the drawn `Esc close` label or on
the gear closes it like `Esc`, `j` / `k` and `↓` / `↑` scroll a line, the
wheel three rows per notch, `PgUp` / `PgDn` a page, everything else is
swallowed (every other click too), and a draft being written is kept untouched
until it closes. Six
tabs: Keys lists what each of the nine marks means (`✖` dead, `⚠` needs you,
`◌` unknown, `●` working, `◉` background, `◔` waiting on an agent, `✓` finished,
`·` no current status, `■` stopped; the `icons = off` letters when icons are off) and then every key of
browsing, writing, a held composer, Settings and the mouse
(`?` opens it while browsing); Quota draws the same table as the tmux quota dialog from one formatter — a column
header, a head per scope, then per window a name, an 8-cell bar, `USED`, `COUNTS`, `NOTE`,
`RESETS` and `SEEN`, determinable scopes first, most available first, unreadable scopes last —
laid out at the pane's width: `SEEN` and then the bar
drop first on a narrow pane, `#`/`.` replace the bar glyphs with icons off, and a pane
narrower than the table's floor clips each row at its edge; Config shows every
`[workspace]` key the SELECTED session (else home) runs, or the current global
alone when neither exists,
with and where each came from — `launch` (pinned in its meta), `session` (its
origin overlay), `global` (the meta-recorded file, the current global only
when that row is empty) or `default` — with `global only` on the keys that
read the current global alone. Each row shows the declared value and does not
apply the policy of the reader that owns the key. A declaration outside the
entry grammar shows `unusable`. An undeclared `main` or `workers` reads
`(unset)`, and an undeclared `fleet_order` reads `(none)`. Below them the tab shows the orchestrator row:
`[roster] orchestrator` of the current global (`global`), the profile the saved
orchestrator session recorded (`recorded orchestrator`, `(no session)` when none is saved, or `(unknown: …)` when the record cannot be read), and
that a pick applies at the next fresh start (after `ae end --keep-history`) while Pause/Resume
keeps the recorded profile. `o` opens a picker over the `[profiles]` a launch
accepts, in config order, on the configured one; `j` / `k` move, `Enter` writes
the pick into that one row and `Esc` cancels, one write at a time. The write changes only that value:
every other byte stays, the old file is kept as `<config>.<epoch>.bak`, and ae
refuses, with the reason drawn under the row, a file that changed since it was
shown, a symlink, a copy it could not give the file's owner, group and mode, or
an edit past the 1 MiB config limit; a row ae cannot place exactly (absent,
repeated, a quoted value with a trailing comment) says why and offers no picker;
About names the versions, the state root, the
config file, the recorded server and the repo links; Instructions shows what ae
tells the agents of the SELECTED session (the one selected when Settings opened),
from its records alone, so a stopped session shows too: the custom `[prompt]
instructions` in force with the file they come from — `global` (the meta-recorded
file) or `session` (its local overlay), the last file declaring the key wins even
when empty, and a last line with no closing newline, other than a `"""` closer,
is not read — or a line saying there are none; then each generic rule text a
launch hands out, ONCE, under its audience — every seat, workers, the lead
pair — as the one renderer produces it now, with `<session>`, `<helpers>` and
`<owner line>` standing for what a launch fills in per seat; then one line per
roster seat, `name · slot · lead` or `worker`, naming the rules it receives.
Everything wraps to the pane. A session, config file or seat ae cannot render
from shows a named `gap` instead of a guess: no records, an unreadable meta or
config (the whole tab), an unknown slot. Clients, the sixth tab (`6`), summarizes
the existing live-seat snapshot: total seats, activity, clients, models and
model + effort, sorted by descending count then name. Unproved clients and models count as
unknown. Unknown-liveness seats are counted separately and excluded from live
totals; an incomplete snapshot marks the counts partial. The summary wraps to
the pane width, above the seats grouped by account. Its aligned columns keep session:agent,
profile, model, effort, observed activity and declared state distinct. Busy rows
use the working color; unknown activity is dim, account gaps use the stale color.
The text keeps its meaning with the theme off. Narrow panes clip each row with
an omission mark and omit the column header; the tab titles shorten to keep all
seven clickable. Unknown accounts, unknown liveness, an incomplete snapshot and
the snapshot age remain visible. Quota contains the quota table alone.

Statistics, the seventh tab (`7`), counts recorded worker spawns from the
journals retained in this state root: live sessions and validated kept
archives. `ae app` keeps those counts in the Statistics store under
`<root>/stats/` on its own thread, and a spawn counts its own records as it
journals them. The tab reads only the store's small view files, never a
journal: at once when the tab is shown, then every 5 seconds while it stays
shown, so a build in progress and its end land in the open tab. A hidden tab or
a closed Settings reads nothing. `m` switches the same read between All
retained and This session, the session Settings opened on; a session with no
session id shows nothing rather than borrow All retained. One spawn is one
`worker-birth` certificate, or one linked `spawn` whose certificate is lost,
keyed by session id and birth id, so a journal seen live and archived, or under
two names, counts once; a resume, a relaunch or a reseat writes none. A `spawn`
with no link is legacy: one spawn of unknown route, and the total is then a
lower bound. Harness, Client, Model + effort and Joint show the configured launch
selection as resolved at spawn. `none set` is no flag in the command, never a
claim about the model the harness chose; `direct` is no `[clients]` label, a
route and not an account; `unproved` is a command that proves neither a value
nor an absence; `unknown` is no trusted record. No current meta or profile fills
a cell. A live journal's last record counts once its line ends; an archive's
last line counts as it is.

One line counts outcomes per spawn: `Brief undelivered: <a> · Start failed: <b>
· Start unproved: <c>`. A spawn whose brief never landed appends a
`brief-failed` fact; `_run` appends `start-attempted` right before it execs a
new worker's tool and `start-failed` when that exec returns. A spawn counts as
start failed when its last start fact is `start-failed`; every other spawn is
start unproved, because an attempt never proves the tool ran. A brief failure is
counted apart from the start. A spawn recorded before these facts existed has
none, so it reads unproved, its observed identity stays unknown, and nothing is
backfilled. A spawn whose sources conflict, or whose certificate is lost, counts
no outcome.

`Coverage: complete` means every source the store registered is up to date,
every source was read and every record trusted. Otherwise the numbers as last
published stay drawn under a `Partial` line: `Partial: <k> of <n> sources not
yet up to date` while the store catches up, `Partial: an update is in progress`
while a publication is in flight, and `Partial: covers <range>` with one line
per gap, each naming its source: a missing, oversized, invalid or claimed
source, a malformed or damaged record, a lost certificate, a conflict. `<n>`
counts the sources the store has registered, not a census of the state root. An
unproved flag and a live seat with no birth are notes, not gaps in coverage.
Before the first publication the tab says `Statistics are being built: no
source read yet`; a damaged or oversized view says `Statistics are being built:
<file> <reason>`, an unreadable one `Statistics cannot be read: <why>`, and
neither draws a number. A session the store has not registered yet, or whose own
view is damaged, shows that under This session while All retained keeps its
numbers. A purge removes its archive's counts at once; a deleted session or
archive drops out at the next update.

`r` on the tab rebuilds the store from the journals: the upkeep thread swaps the
store for an empty one under its lock and builds it again, and the tab says
`Statistics are being built` until the first publication. A lock still held
after 1 second leaves every file as it was and says `Statistics: the store is
busy; nothing was removed. Press r again.` An `r` while no upkeep thread runs,
across a restart, says `rebuild waits: statistics upkeep is not running` and
runs once when one runs again; an app that exits first drops it. Only the
Settings open that asked draws the outcome. If the app finds a store file
damaged, it flashes `Statistics: <file> was damaged (<reason>); rebuilding the
store` and rebuilds the store once. Damage met again during that rebuild flashes
`Statistics: the store was damaged again (<reason>); upkeep stopped`, and the
upkeep stays stopped until `r` or the next `ae app` run. While it is stopped, the
tab keeps `Upkeep stopped: numbers may be stale; restart ae app.` and the reason
above every number, on every open of Settings.

The outcome line changed the shape of the store's root and session documents
and of its view, so each carries a new version. The first `ae app` after the upgrade
reads every older document as damaged, says so once, and rebuilds the store once
from the journals; no count is lost or invented, because the journals hold every
record. An `ae app` still running the older version reads the new documents as
damaged in the same way, and once its upkeep stops it stays stopped until that
app restarts.

One row of three inner tabs, `Agents`, `Skills` and `Tools`, stands directly
under the Settings tab row while Statistics is shown. It has one form at every
width, so it holds on the smallest pane, and each title is clickable. The Left
and Right arrows step the row and wrap. Agents shows the spawn counts above,
Skills the skill table, and Tools the MCP server and tool tables. A Settings
open shows Agents first, and a later visit to the tab keeps the inner tab
until Settings closes. The tab has four pages: Spawns (Agents), Skills,
MCP servers and Tools (the last two both under Tools). `n` and `p` page
between the four, and the row follows the page. The three tool pages count
observed skill loads, MCP calls and tool calls in the Claude and Codex
conversations of the seats this state root recorded. Other harnesses are not
read and show as `unsupported harness (<tool>: <n> conversations not read)`.
`m` switches between All retained and This session as on Spawns. `]` and `[`
step to the next or previous filter the shown numbers offer: `all` first, then
a harness, client, model or effort value. Each page draws its table with a
Total row and a more line when rows were left out. It adds Detail (item by
harness, client, model and effort) when the page has detail rows and at least
40 columns after its left margin. Once the numbers have loaded, notes under
the table say what is and is not read: `No observed use in covered sources !=
unused.`

`ae app` keeps the tool counts in the same store, under `<root>/stats/tools/`,
on the same upkeep thread, the only thread that reads a transcript. The first
build reads every conversation once, in steps of at most 4 MiB and 256 file
status reads, and says `Partial: <k> of <n> conversations read` until it
ends. A later update of a grown file reads the gained bytes, plus at most
1 MiB to check the last block it read before and at most 1 MiB of a record
that had no line end yet. A file whose size stayed the same but whose status
changed is checked block by block over everything read before. A file that
was rewritten, truncated or replaced, or that fails that check, is read again
from its start, and `recounting <n> changed` says so while that runs. One
limit is accepted: an edit before the last checked block together with growth
in the same round is not seen, because histories are appended to, never
edited. The page reads only the small store files: at once when it is shown,
then while it stays shown. `Covers <n> conversations, <first> .. <last>` names
what the numbers cover. One line per gap follows, each a count and never a
path, for example `line over cap <n>`, `malformed <n>`, `source gone <n>` or
`view over cap <n>`.

The store keeps counts and identities, never transcript text: no prompt,
argument, result or credential, and no path a transcript named (those are
kept only as digests). It keeps tool, skill and server names, conversation and
session ids, slots and client labels. The one kind of path it keeps is a root
ae itself recorded for a seat (the store root, config home and work dir), in
`tools/sources`. A deleted transcript keeps its counts and shows as
`source gone <n>`. `r` on the Spawns page rebuilds the whole store from what
exists, so the counts of deleted transcripts are lost then; on a tool page
`r` does nothing. The same loss happens without `r` when a conversation's own
stored record is damaged or in another format: that conversation is rebuilt
from its present sources, and the page says `rebuilt from source: <n>
conversations (counts of deleted sources there are lost)` until the next `r`.

Quota and Clients show retained values at once, under a line `last updated <age> ago — refreshing` (the first open of a run says `loading`), and replace them in place when the read lands, the line going with them; a read that fails outright keeps the values under `refresh failed · showing values from <age> ago`. The existing snapshots refresh while Settings is open; config, about and instructions read
once per open. A torn config shows one honest row naming the file. The
Instructions head states the residual below: this is today's render, not what
a running seat was handed.

## Routing a line

Each writable composer names its session in the session's colour. The orchestrator
uses an accent and carries the `[orchestrator]` marker even with `theme = off`.
A selection or focus change that switches targets adds one `Target:` line
to the new target's lane.

In an ordinary session, a whole board ID such as `D44` or the full name of
another running session of at least three characters requires confirmation.
After the warning, Enter sends to the current target and Esc dismisses the
warning while you keep writing. A draft edit resets the confirmation. If
the warning offers `Alt+o` (Option as Meta), that key sends one ask to the
orchestrator's lead and keeps the current composer open. A refusal before the
ask reaches the pane returns the draft to its composer. If delivery is
uncertain, recovery stays in the recipient's session. Check the orchestrator's
pane before resending.
For an unchanged choice below, `Enter` or `Alt+o` warns again if the seat or full question changes.
An edit starts a new check. The question warning replaces the name offer. Only a fresh `Enter` confirms it.

On your phone in `ae app`, you type `1` for the lead's "1 test, 2 wait". The seat changes.
`colead asks now: 1 ship, 2 wait. Enter sends 1 to colead, Esc keeps the text`
Check the seat and question, if any. Edit your draft or press `Esc` to keep it.
A plain line of one letter or digit also asks first while another seat of the
pair has a standing card:
`lead is asking. Enter sends 1 to colead, Esc keeps the text; @lead 1 answers lead`
A line with `@seat` and longer text send as before.
The app checks digits alone or one ASCII letter it saw offered in this session
(same UUID), now or earlier, even after `@seat`. With no first view or with restored
text, it asks you to confirm digits or any single ASCII letter, even one never offered.
To skip this warning, the app must have shown the whole current question for that seat
when it read your first typed or pasted character. The question must offer your letter.
A plain line must keep its seat. The same seat, words and second count as one question. A later second makes it new.
If the question was cut off, show it in full, press `^U` and type again. You can miss all or part of the warning.
You can reply twice before the chat updates. Once the line joins the queue, the app stops checking the question.

A leading `@lead` or `@colead` picks the seat for this line only. For a plain line,
the address row shows the seat chosen at the last redraw. The journal can change
before Enter. The app can keep the displayed seat or refuse a stale address.
The app tries these rules in order. Busy seats can queue lines. It skips seats
that `ae list` shows as not running, out of quota, blocked or in error.

1. If exactly one seat of the pair has a standing `waiting-user` card, it gets
   the line if available, even under quota pressure.
2. The seat of your newest open ask comes next if it belongs to the pair and
   can take the line. This holds even with two cards and has no age limit.
3. With no standing card, an available seat of the pair can keep the next line.
   The latest thread entry in journal order must be that seat's own answer to
   your newest ask. You must have asked it directly. The seat must have answered
   before closure, without a recorded seat change since you asked. Each reply
   to that ask restarts the clock. The answer must be 0 to 600 seconds old,
   inclusive, at the displayed fleet sample. The app checks the session ID when
   known and matches the seat's name and slot in the lane and fleet. A replacement
   can keep those details and go unseen. Quota counts the answerer first and free.

A later thread entry, even a closed ask, ends step 3. So does a lane message or
card at or after the answer, even a closed card. Fleet updates and app notes do not.
If this app has lines pending for this session, the newest must target that seat.
When a line leaves the queue, step 3 pauses in its session until the lane shows
the ask or its delivery failure, five seconds pass or another line lands in any session.

These rules add no prefix. A card adds no note. When the colead gets the line,
step 2 shows `sent to colead (your open ask is with colead)` and step 3 shows
`sent to colead (colead answered you last)`.

Otherwise the lead gets the line. A free colead takes over for a busy or unavailable
lead. A busy colead takes over only when the lead is unavailable. In either case
the lane gives the reason and the ask starts with it. For a busy lead you see
`sent to colead (lead busy)` and the colead sees `(routed to you: lead busy)`.
If both are busy, the line waits for the lead (`queued for lead (both busy)`).
If both are unavailable, the line waits for the lead and the lane gives both reasons.
Replies are unchanged.

A line that goes to a seat at its usage limit is accepted like any other. The lane then says
`lead is out of quota, resets 16:45; your message waits` when you send it, in place of the
routing note, and leaves the time out when none is recorded.

If both seats are free and none of the three rules picks a seat, quota breaks the tie.
Each seat's pressure is the effective percentage `ae quota` judges (never
the raw one) of the worst usable window of its own account proven at least a day
long, per window its newest usable reading; an account whose spend cap is reached reads 100%. The lead keeps the line
unless that reads 80% or more (the doctrine's step-down line) and the colead's
reads at least 20 points lower; then the colead takes it, with the same quiet note (`sent to colead (lead quota 86%)`) and the same
opening line (`(routed to you: lead quota 86%)`). A quota ae cannot read — no
proven account, no usable long window, `quota = off`, a read not landed yet — is no
evidence, and the lead keeps the line. The app reads quota at most
once a minute per session and starts no process.

## Running a command

`!<command>` in a window that writes runs that one line as your own command, in
the selected session's recorded work dir, and writes nothing to the session: no
journal row, no kept draft, no ask, no seat and no Telegram message — the
outcome appears in `ae` lines in this window's lane only. Inside tmux it opens the same
popup [`ae chat`'s `!`](chat.md#run-a-command) opens, on the client whose active pane is
this app, and says `! <command> - popup started`. Outside tmux there is no popup:
ae starts `/bin/sh -c <command>` itself — the program fixed, the line one argument,
no `$SHELL` read — in its own process group with standard input from `/dev/null`. You can keep
writing while the chat says `! <command> - running in <dir>`. When the command ends,
the chat shows `done` or the failure and exit code. It shows the first 20 lines
of combined output and errors, up to 64 KiB. If you quit, the command keeps
running and the app loses its output. The command writes to a private, unlinked
temporary file that can grow until the last writer closes it. Redirect long-running
output to a file you manage. An automatic restart waits for running commands.

The session is proven first, as a send proves it: a session replaced since
writing started ends the writing and puts the line back as a held draft. Any other
refusal keeps writing on and the line in the composer: `refused: ! <command>:
<why>` — the session records no work dir, its work dir is gone, tmux did not
answer, the tmux clients did not answer, or no client (or two equally recent ones)
shows this app. The composer's address row names no seat for a `!` line, and
`@<seat> !text` sends the text to that seat as an ordinary ask. `!` while
browsing still steps to the next session that needs you; only a draft line that
starts with it runs.

## Ownership

Every `ae app` window writes the selected session on its own, in any pane or
outside tmux, holding no writer or admission lock while it composes: each window
keeps its own draft and its own binding to the session. Only a send or
`/close` takes the session's **writer lease**, the lock file `.console-writer.lock`, and then the
chat's admission lock, both without waiting; the lease stays with an ask until
its delivery ends, so one window's ask is admitted and delivered at a time per
session, in no promised order, and the ten-open cap counts every window's
asks. The holding app writes `1 <session> <window index>` into the lease while
it holds it, which is what a refusal names. No key or
wheel notch moves the selection while writing; a click on a session row leaves
writing first. The composer shows `to <session> · <seat> (auto)` or `(named)`
when you pick the seat with `@<seat>` ([Routing a line](#routing-a-line)).
For a plain line, the app keeps the seat shown when it reads `Enter`, even if
the route changes before it handles the key. If the route changes and that seat
can no longer take the line, the chat shows why and keeps your draft. Check the
new address and press `Enter` again to send there or see a new warning. A stopped session,
one with no recorded `session_id`, one whose lead pair cannot be read and one
not recorded in this state root are read-only and say why.

Every way out of writing ends this window's entry and keeps its draft — `Esc`,
`^C`, a click on a session row, opening a seat view, and a read that finds the
session no longer proven — and Settings keeps it while open. An ask still being
delivered keeps the lease whatever happens to the writing. The view keeps the draft it
interrupted: `Esc` returns to the chat and `Enter` writes again to
continue it. Each ask and `/close` goes through the chat's
admission, which re-reads the meta's `session_id` and
lead pair against those this window's entry proved, then asks as `console:local` in that
session under the same ten-open cap; the ask reaches the session's own recorded
tmux server, and one whose recorded server cannot be named is refused in the
delivery's own words. A session replaced under its name, a changed lead pair, a
meta that is gone or a server that cannot be named refuses the ask and ends the
writing: the locks are released and the composer is held as
`not writing: <why> · Esc browses`, the refused line back in the draft (a
`/close` as `/close` or `/close <id>`), kept for this session, and every key
swallowed as above. Without a key, the read every 5 seconds re-proves the
writer's `session_id` and lead pair against the meta and ends the writing the
same way when the session was replaced, its pair changed or its meta is gone; a
fleet read that proves the session stopped ends it too, held as
`<session> is stopped`, and so does a complete read that no longer lists it,
held as `<session> is no longer listed`. A state ae could not read, or an
incomplete read that leaves the session out, ends nothing and keeps the
selection; no read ever ends the writing into browsing. An entry
already held, a refused start included, takes its reason from each fleet read
of the selection — replaced or gone, stopped, no `session_id`, a lead pair
unreadable or changed, a meta that is gone — and stays held. After `Esc` the
composer reads `read-only · <why>` until a read proves the
session again; `<why>` names only what works for that reason, so a stopped
session reads `<name> is stopped; s starts it`.

Each session keeps its own draft in memory, per incarnation, so
moving between sessions keeps it. Its lead pair is fixed the first time this
run of the app writes it: a different pair refuses as above, and the original
pair coming back writes again with the kept draft. A fleet read that proves a
session replaced under its name (a new `session_id`) or gone drops its draft
from memory, once, with one `ae` line `draft for <session> dropped: <why>`; an
id ae could not read drops nothing.

The app saves unsent text for each session about two seconds after the last edit
and at exit, including a takeover. A lost connection can cost the latest edits.
The exit names each saved draft and any save error. A line starting with `!` stays
out of the saved text. Each draft has its own private file, up to 65536 bytes.
When you start writing with an empty composer, the app restores your unsent text
at once. A paste follows it. A fresh Enter sends it to the address you see or asks you to confirm a choice.
A line starting with `@`, an old recovery file or a line that may have reached
a seat gets the `Kept line, maybe already sent` banner, which names a way to check the target pair from the app (the
Agents: `n` / `p`, `oo` opens a seat), never `prefix H`, which jumps the
host's own pair; a line that ae proves was queued and never typed says `queued, never sent` and gets no banner; a draft kept in memory wins, never merged. The owner `ae chat`
tries the lease inside its own admission: while an app is sending to its
session, it refuses its sends and `/close`. A window's `/close` withdraws the
session's newest open ask whichever window or bridge sent it, and every
window's lane shows the close as `you  <time>  closed an ask to <seat>` over
`<id>: <the ask's first words>`.

## Leaving

Every way the app ends, a stopped background reader included, restores the terminal and leaves one plain line
on the normal screen: `ae app closed - run: ae app (in a chat window, prefix h
reopens it)` inside tmux, `ae app closed - run: ae app` outside it. A reader
that stopped says so on the line above.

A restart into another installed core ([upgrade.md](upgrade.md#automatic-checks))
leaves no line. In a chat window tmux replaces the app in the same pane, and a restart
tmux refuses ends the app with `ae app: could not restart into ae <V> - <why>` above the
usual line. Anywhere else the app replaces its own process, so the shell you started it
from stays; an exec that fails keeps the app running with `could not restart into ae <V>
- <why>` on the hint row, and only when the terminal cannot be taken back does it end
with that line.

The restart keeps your view. Just before the respawn the old app sets one
session option, `@ae_app_view`: the selected session (with its uuid),
the seat highlight, the dragged sizes and the scroll. The new app, once it
proves it is the chat window of its session, reads the option and unsets it,
whatever it held. It uses it only for the same pane, its own version, within
60 s, and only on a fleet read that lists that session with that uuid. A
complete read that omits it, or lists another uuid, drops the view; an
incomplete one that cannot say waits for the next. Anything else, any key or
click before it applies included, leaves the default view. Settings, a viewed
seat, drafts and marked turns never carry: they hold a restart back. A core without this feature ignores the option, and a leftover
one is refused and cleared by the next app that reads it or dies with the
tmux server.

A live orchestrator panel carries its side or full mode, focus, and scroll
with the selected session's view. The new app opens the panel when the
orchestrator proof confirms the same incarnation within the same 60 s.
The panel needs a selected session whose view the new app can adopt.
An older core that receives the open-panel format on respawn starts with
its default view. This handover lasts 60 s and serves one restart of one pane;
the file in [What survives a quit](#what-survives-a-quit) serves every later start.

An app that execs carries the same line as an internal argument,
`--app-view <view>`, after your operands — not in the usage text, never typed
by hand — bound to its own process id instead of a pane, since exec keeps
it. The new app adopts it only for that pid, its own version and within 60 s,
under the same fleet-read rules; anything else, typed or stale, is ignored and
leaves the default view. A view that names another version means the exec
landed in a core the link did not name: that app shows the hint and never
restarts again. Only a newer core is handed the view, since an older one may
not know the argument.

## One app per home

One `ae app` runs per ae home. The running app holds a kernel lock, the file
`app-instance.lock`, and says who it is in `app-instance`: its process id, its
start identity (`ps -o lstart=`), the tmux server it sits on and its session,
window and pane. A second `ae app` reads that record:

- Inside tmux on the same ae-owned server, it switches your client to the running
  app's pane and exits 0 with one line, `ae app is already open at %N; switched
  to it`. A home you named is not applied, and the line says so. When tmux cannot
  name that one client (none, or two on the same pane), it refuses and takes
  nothing over.
- From anywhere else (outside tmux, another server), it asks the running app to
  hand over, through the file `app-takeover`. The running app saves its view,
  saves and releases unsent drafts, acknowledges in `app-takeover-ack`, quits, prints `ae app: another terminal took over` and
  lets go of the lock. The new app then opens with that saved view. If nothing
  acknowledges within 5 seconds, the new app refuses and names the pid. It never
  signals a process.
- A record whose process is gone, or whose pid was reused by another process, is
  reclaimed silently when the lock is free.
- Any other doubt refuses with the reason and takes nothing: a lock held by a
  process the record does not name, an unreadable or damaged record, or a pane
  whose `@ae_console` stamp tmux did not answer.

A pane that carries a non-empty `@ae_console` stamp, which is a session's `chat =
app` window, neither holds nor consults the record, so each such window keeps its
own app, and so does a start on a machine that has not made its ae home yet (no
app can have held a record there). Plain `ae`, `ae <name>` and a typed `ae app` are governed. An exec restart
keeps its pid and start identity, so it keeps the record; one that finds another
app holding the lock runs as `--new` does.

`ae app --new [session]` starts another app beside the running one. It takes no
lock and no record, reads the saved view once and never writes it, and it prints
no hint, because plain `ae` could not have started it. It does not combine with
`--app-own` or `--app-view`.

## What survives a quit

The app keeps its view in one private file, `app-view`, directly in the ae
home (`~/.ae/app-view`, mode 0600), and a fresh `ae` or `ae app` restores it.
The file belongs to the ae home and not to one terminal. One app runs per home
([One app per home](#one-app-per-home)), so one app writes it. An app started with
`--new` never writes it.

**What it holds.** The selected session and its seat highlight, the panel open
or closed and its mode (side with the panel holding the keys, side with the main
chat holding them, or full, also when the orchestrator is the only session), the
dragged sizes and the main column's zoom.
Scroll positions are hints that ride along. Settings, a viewed seat, drafts,
marked turns and the stopped group never persist. The per-invocation flags
(`--tmux`, `--attach`, `--no-attach`, `--no-autostart`) are never saved.

**When it is written.** After a change you make, at most once every 2 seconds,
and once more, before the app ends or restarts into a newer core, when you
changed the view in that run. Only your own change counts: a fleet read, a proof
of the orchestrator or a session that vanished never writes. Wheel scrolling
alone does not write; the scroll is saved with your next change. An app in which
you changed nothing, such as a chat window you only read, leaves the file
alone, and an app that ended before its first fleet read writes nothing. A
failed write says so once on the hint row, and a failed final write says so once
on stderr; the app goes on. A link, a directory or any other node already at
that path is never replaced or written through.

**When it is read.** Once, when an app starts, unless that start already holds a
restart handover ([Leaving](#leaving)): an exec restart's `--app-view` argument,
or an admitted `@ae_app_view` option, wins whatever it holds, and the file is not
read then. A missing, damaged, oversized, foreign-version or symlinked file, a
node that is not a regular file, or a file that cannot be read is ignored: it
costs the restore, never the start. The file has no age limit and outlives an
upgrade. The selected session's uuid binds the selection to that incarnation.

**What it restores.**

- The sizes and the zoom apply at once, even
  when the saved session is gone. Only the selection then falls back to the
  fleet view.
- The selection applies when you name no home: plain `ae`, or `ae app` with no
  session outside a session's windows. A named or own home (`ae app web`,
  `ae web`, a session's chat window) keeps that home selected and takes the
  layout and the panel from the file. The saved seat focus and scroll apply to
  such a home only when the file's selection is that same session, with the
  same uuid.
- The panel reopens in its saved mode only when the first proof of the
  orchestrator at start shows the seat running, whichever incarnation; its scroll
  applies only to the incarnation it was made on. A panel left closed stays
  closed, also for an app homed on the orchestrator. With the seat absent or
  unproven the app opens as it does without a file: closed, or full when homed on
  the orchestrator. A key or click before that proof leaves the default view.
- A saved panel mode is lost when the seat was absent at start and you change
  the layout in that run: the next write says closed.

## Residuals

- A `!` line runs with ae's own permissions, its command line visible in `ps`
  while it runs; outside tmux its output is discarded and nothing reports its exit,
  and inside tmux the popup's caveats are [the chat's](chat.md#run-a-command).
- Typing in the app counts as activity in the session that hosts it, so that
  session rises while you work in the app. A key typed in the same second a
  session was created leaves it unknown. A stray click counts as activity too.
- A list scrolled with the wheel keeps its row positions across a reorder, so
  it can show different sessions after one.
- The Instructions tab renders from the records NOW: a running seat received the
  text of its own launch time, so a config or ae upgrade since then shows here
  and not in that seat. The generic rules carry no seat's work dir or
  identity; the roster below them names each seat.
- Settings shows the launch-pinned values for `layout`, `quota`,
  `quota_every_secs`, `idle_nudge_secs` and `done_confirmations`: a running
  session keeps what it launched with even after the config changes.
- A SIGKILL or SIGTERM leaves the terminal in raw mode on the alternate screen
  (`reset` restores it). In the `chat` window `remain-on-exit` keeps the dead
  pane on screen and `prefix h` respawns it; any other tmux pane closes with
  the process. Every exit ae controls, a panic included, puts the terminal back.
- A lone `Esc` waits 50 ms to tell itself from an escape sequence.
- A restart keeps the view only for an untouched app: a key or a click
  before it applies, or a session that left or was replaced, shows the
  default view. A key typed between the last idle check and the respawn is
  lost. The hint follows the fleet read, so it can be up to 5 s behind the
  link.
- An exec restart into an OLDER core (a rollback) starts with a fresh view.
  A key read but not yet handled at the exec is lost, and a tmux query the
  app had in flight finishes as an orphan of the new app (one zombie process
  until that app exits). The internal `--app-view` argument is visible in
  `ps` while the new app runs: session name, uuid, highlighted seat and
  scroll.
- An app started by a core's own path while the link names another version,
  or one an upgrade overtakes before its first fleet read, only hints for
  that version and never execs into it: it cannot tell either from a link
  whose core is not the version the link names.
- `^Z` and `^\` are dropped and never suspend or quit.
- The panic hook that restores the terminal stays installed after the app
  leaves its screen; it would only restore the same mode again.
- Truecolour only; no 256-colour fallback.
- A session replaced under the same name can show its previous lane until the
  next fleet read notices.
- A journal or memo rewritten in place to the same length inside one
  filesystem timestamp tick (1 ms on Linux before multigrain timestamps, so
  before 6.13) keeps every identity field, and its old contents show until the
  file next changes.
- After `Esc` from an entry its admission refused, the composer can offer
  writing until the next fleet read reads the change; entering is refused again.
- `Enter` in the up to 5 seconds between a session's stop and the next fleet
  read still asks: the admission reads no liveness, only that read does.
- One very long turn is wrapped whole whenever any of its rows is on screen.
- A copy of one key stream read by a second app later than the first app's
  whole write session can submit twice.
- An app left writing, or with Settings open over a draft, keeps the owner chat
  and every other app from writing until it leaves writing or quits.
- A drag selects what the app drew, not the pane's text beyond it, and cannot
  cross panels or scroll for you: wheel first, then drag. Hold Shift (Option in
  iTerm) for the terminal's own selection. An upgrade restart does not wait for
  a selection.
- Dragging a border needs button-event mouse reports (`?1002h`) in SGR form;
  a terminal that sends only legacy X10 reports gets no drag. Inside tmux a
  binding that replaces the default `MouseDrag1Pane` keeps drags from the app.
- Dragged sizes are not remembered when the app quits.
- A copy is the whole recorded body for transcript turns, an admitted answer, an ask whose stored text was read and a short `say` line. An ask whose text could not be read, a bridge message, a not-delivered line and a card (standing or closed) or needs-you line copy the journal's summary (line breaks flattened, 600 characters), a `say` of 3500 characters or more its capped summary, a bridge reply nothing (the record keeps no body) and an unadmitted reply stays a preview; the hint row says `preview only` for each. An answer whose body could not be read copies its summary with the reason.
- A turn is named by a 64-bit fingerprint of its record, so two identical records mark together. `[` / `]` stop at the oldest row the last frame produced; a second press after the next frame goes on. tmux keeps 50 buffers by default, so the 51st copy drops the oldest.
- A Stop answered in the app is checked against the tmux session id the menu
  was drawn with only by the stop's own owner, after the app already said
  `Stopping '<name>'.`; a refusal then shows on the asking client's status line.
- The unread cue is memory in the running app: a restart shows no marks, and a session met for the first time is shown as already seen. A session absent from one fleet read loses its mark and is seen afresh when it returns. A mark needs an answer strictly newer than the last moment the app showed that session selected, whole seconds, so an answer in the second you left it is not marked. It appears with the next fleet read (up to 5 s).
- The holder named in a writer refusal is the place the holding app's pane had when it took the lease (`<session>:<window index>`, as tmux answered), not a liveness proof: a crashed app leaves its record behind, so a refusal that meets it can name a place that has let go, and a window renumbered since is named by its old index. A holder outside tmux, one tmux did not answer for, one whose session name is not an ae session name, the owner chat's probe and an app of an older core leave no record: the refusal says `holder unknown`, as it does for a record cut short by an app still writing it.
- The refusal row is one line, clipped from the right: a chat column narrower than `not writing: an ae app is writing to <session> (held at <session>:<window>) · Esc browses` loses `Esc browses` first. `Esc` still browses.
