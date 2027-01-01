# The chat

`ae chat [session] [--follow] [--all]` is the human's lane of one session
as text: what the lead pair said to you and what it needs from you. It is a
labelled **preview of data ae already keeps**, every field passing the board's
terminal renderer; only its [input](#input) writes an event.

A new or resumed session opens it as its **first window**, `chat`, after the
seats, and attaching lands there (`[workspace] chat = off` keeps the old
layout). Running sessions are not changed by an upgrade; `prefix h` gives them
the window on demand. See [Keys](#keys).
`ae app` draws the same lane beside the whole fleet as a terminal UI; see [App](app.md).

## What it shows

- **Pane turns** of both lead-pair seats, from their transcripts, as
  `<seat> pane (transcript)` (` · prior n` for a recorded predecessor).
  A Claude turn whose content is a readable part list shows as one row: the text
  parts joined with a line feed, each image as `[image]`.
  Workers are not mirrored; an ae-injected turn never renders as one.
- **Replies to your pane lines**: the lead pair's assistant text, as
  `<seat> assistant (transcript)`, only while it answers a line you typed in
  that pane: from your line up to the next user turn of any kind (an agent
  message, a chat ask, a watchdog challenge, launch context), so an answer
  to an agent never shows. Claude, Codex, Muse and Grok seats give replies;
  OpenCode and Antigravity seats give none by default (an OpenCode export
  carries no proven order, Antigravity keeps prompts and replies in separate
  stores). A transcript line the reader cannot classify closes the window, and
  a Claude turn that carries an image hides its reply. Text parts only; tool
  calls and thinking never show.
- **Chat-bridge asks and replies** (`telegram:` / `discord:`), every thread
  with its target named. A reply is the journal's 600-character summary,
  tagged `preview (600-char summary)`. The Telegram bridge writes these no
  more. A [phone message](#telegram) enters the session as a chat ask.
- **Chat asks** as `you → <seat>`, each ask and each answer whole from its
  stored body (at most 65536 bytes, read only from the session's own
  `messages/`; an ask's file is the delivered message, and its text is what
  that envelope wraps), and each `/close` as `you closed an ask`. A body that
  cannot be read shows the journal's 600-character summary and names why in
  the header and a coverage row (`full text not shown: stored message over 64
  KiB`, `body missing`, `body refused: …`); an ask an older core recorded has
  no stored text and names nothing. An ask that went through says so in its
  header, `you → <seat> · sent`, not on a line of its own. No row
  draws a request id: the journal keeps it, the chat pairs by it. An answer
  counts only from the slot, session, server, pane and session uuid the ask
  reached; any other reply shows as `not admitted: stale|unproven <field>`.
  Answers after a reseat of the asked seat add `speaker <seat> now <profile>`,
  the profile the roster records NOW: a move back to the ask-time profile still
  labels, and a move whose start failed before any record, finished by
  `relaunch`, does not.
- **`say` lines** as `said <seat>` (or `ae` for ae's own notices); a worker's
  is counted in a coverage row, never shown. An orchestrator's chat also reads
  a `say` written with the seat's slot and no session key, which is how `say`
  writes it, as that seat's own; another session's chat keeps the stricter
  rule.
- **Relay answers** (an orchestrator's chat only). `relay --status <id>`
  journals the receipt of a relay (`routed to <session>: …`, drawn as `said
  ae`) and, for each answer it reads back, a raw line `reply <nonce> from
  <seat>: <excerpt>`. The raw line is hidden by default: the orchestrator's
  own summary says the same. One coverage row, `relay — answer echoes hidden
  (…)`, says so. It names no count, so a followed chat prints it once. The
  answer stays whole in `relay --status <id>` and the journal keeps the line.
  `[workspace] relay_replies = on` in the global config draws the line again,
  and `ae chat --all` does so for one run. `ae chat` reads the setting when it
  starts; `ae app` reads it with every lane read. Only a session that records
  `meta_agent=true` hides the line: another session's chat draws every such
  row as before. The [Telegram bridge](#telegram) follows the same setting.
- **Decision cards**: a lead-pair seat's CURRENT `waiting-user` declaration as
  `DECISION <seat>`, the watchdog's `human-prompt` as `NEEDS YOU <seat>`.
  After a resume, only prompts from the launch second onward count, while
  an unanswered decision still stands.
  In chat and `ae app` a card's reason is laid out for reading, every word kept
  and in its order: the question on its own lines, each ` | `-separated option
  on its own line behind its `1.`/`1 `/`a)` label or a bullet (`•`, `-` when icons
  are off or on a plain pipe) with wrapped rows hanging under its words, the
  prose after it one sentence per line, and a trailing evidence pointer
  (`.local/…`, `details:`, `Evidence:`, `memo <topic>`, a bare `file:line`)
  last, dim where the look is drawn. One empty row separates those blocks. A
  reason with no ` | ` is split into sentences the same way. The seat guidance
  (`STATE_GUIDANCE`) asks for numbered options, `1. … | 2. …`, with the
  recommendation naming its number, so you answer by number; with several open
  decisions it asks for numbered decisions that hold their numbered choices in
  one parenthesis. The first label stays when the question ends in `:`, `.`,
  `?` or `!`.
  `--follow` prints `-- closed: …` when one stops standing.
- **Closed decisions**: a card that stopped standing stays in the chat, whole
  and in the same layout, at the time it was declared, headed `DECISION <seat>
  · closed`, so you can look back at the question and its options. A card
  stops standing when the seat declares anything else, when you send it a
  direct chat ask or a Telegram or Discord message, or when the watchdog's challenge
  crosses it. An orchestrator relay leaves the question open, even when it quotes
  you. If the seat repeats the question while it stands, `--follow` stays quiet.
  If you write to the seat and it asks again, you see the question again.
  The closing line names a direct ask or a replacement question.
  A closed question also loses its mark in the list and the chat footer.
  The journal records no selection: a closed card never
  says which option you took or that it was answered, and your reply stands
  below it in order. It is history, not a need: it has no verdict, no row in
  [Needs you](#needs-you) and no badge. One entry stands for consecutive
  declarations of the same words by one seat (the watchdog's challenge makes it
  declare again); different words, or a declaration after another state, is
  another entry. Only the lead pair's own declarations count, as for a
  standing card, and a declaration with no words is skipped. `--follow` prints
  a card once: one it showed while it stood is not shown again as closed, only
  its `-- closed:` line is; a fresh start shows the closed cards in history
  order. A needs-you prompt keeps no history.
- <a id="fleet-lifecycle-lines"></a>**Fleet lifecycle lines** (an orchestrator's chat only): one dim line
  for each session-level event of every session in the state root, as
  `HH:MM <session> <event> by <actor> — <reason>`. The events are `created`,
  `resumed`, `stopped`, `ended` and `renamed`; a plain start of a stopped session is
  `resumed`. A reseat, a dead-seat relaunch and every refused, failed or already-done
  operation write nothing. The time is the minute alone, in the viewer's zone, and the
  reason is left out when there is none. A resume names what the session parked
  when it filed a `parking` memo, `— parked: <excerpt>`; a rename names the old name,
  `<new> renamed (was <old>) by <actor>`. `<actor>` is `owner` (the owner's terminal, any pane that is not an agent seat, or a
  menu or prompt the owner confirmed), `orchestrator`, `reboot`, or the display name of the
  agent seat that ran the command (`slot:<slot>` when it has none; a stop or end that a
  supervisor finishes keeps the seat that started it, and one an owner's click started, or a
  tmux prompt's job that reads no proved seat, is the owner's). `ae stop <name> --reason <text>` and `ae end <name> --reason <text>`
  give the reason: one line of at most 200 characters, which the orchestrator charter tells
  the seat to always pass. A chat shows the newest 10 lines of the last 24 hours when it opens
  (chosen line by line, so a late-written old line never hides a recent one),
  and afterwards every line recorded since, each once, as long as the journal still holds
  it: the 400-row bound drops the oldest rows, so a line recorded and evicted between two
  refreshes is never drawn. Ordinary sessions' chats show none.
  The lines come from one bounded fleet journal, `<state root>/fleet/events.jsonl`, with one
  writer: each lifecycle verb appends one row after its effect is proved, and the journal keeps
  the newest 400 rows (append and trim are one locked, atomic replace). The journal is hostile
  input: a row that is not whole, repeats an earlier row's `ref` or fails the session-name grammar
  is skipped and counted in a coverage row (`fleet — 2 unreadable lines skipped`), never drawn.
  The feed is observability, so its failure only prints a warning and never blocks the verb.
  Two residuals: a crash between a verb's effect and its row, and a journal lock not taken
  within the store's wait, lose that one event (a retry never writes it twice), and a purge,
  which leaves no per-session record, shows in this feed only.
- **Coverage rows** for anything it cannot read: a torn or absent transcript,
  an unsupported harness, an unreadable journal, skipped journal lines.
- `--all` shows every assistant reply of the lead pair, answers to agents
  included, and reads OpenCode and Antigravity replies too. In an
  orchestrator's chat it also draws the raw relay answer lines (above).
- **Needs you**, after the lane: see [below](#needs-you).

## Long turns

A turn of more than thirty rows, as the pane draws them, shows its first 24 and a
fold line, `... N more lines (/more n)`; thirty rows or fewer show whole. Only an
input-taking chat whose input AND output are terminals folds: it counts rows by
asking tmux for its pane's width (plain text too, wrapped like the dressed look),
while a pipe, a file, a redirected `--follow --input`, a one-shot print and
`--follow` without a terminal print every turn whole. A fold must save at least one
rendered row: it folds only when the 24 shown rows plus the rows its own line
takes (the line wraps in a narrow pane) are fewer than the turn's rows, else the
turn shows whole; at normal widths that is still every turn of more than thirty rows. `/more n`
prints turn `n` whole, header and every row; it writes no event, is
repeatable, and works in a read-only chat too. A handle names one fold of this
chat: a number it never drew, a turn a rewritten journal has since moved, or one no
longer in the read is refused by name. The rows come through the same
neutraliser as every other row; `/more` takes ASCII digits only (`/more` alone or
`/more x` is refused as `/more takes one fold number`). A decision card, standing or
closed, folds after its options are split onto their own lines.

`/board` prints the orchestrator's board, the record in the chat session's directory:
the header `BOARD  updated HH:MM:SS <zone>` (your clock, UTC when tmux gives
none), then each section that holds items with its heading, its items by id and
each item's links on rows of their own, unwrapped (the chat wraps them). It
prints `no board set` when none exists and `board unreadable: <why>` when the
record is damaged, never a guess. It writes no event, no draft and no file, and
works in a read-only chat too. One line under the board, above the live part, shows the
backlog when it holds items: `BACKLOG  <n> parked, oldest <date>`, the count and the UTC
date the longest-parked item was parked, never an item's text (a backlog that cannot be
read says `BACKLOG unreadable: <why>`). `/board backlog` lists the backlog alone, with no
live part: that count line, then one `<id>  <date>  <text>` row per item, each link on a row
of its own, or `no backlog set`. Any other word, `/board x` or `/board backlog x`, prints
`refused: /board takes no argument but backlog` and clears the submitted line, which is not
kept for a command that only reads. The chat reads the board and never writes it: the orchestrator seat sets it with
its `desk` helper ([Orchestrator board](app.md#orchestrator-board)).

Below the board, `/board` prints the live part, also when no board is set. ae
computes it from the fleet's own records, not from the orchestrator, and reads
the fleet at most once a minute per chat. It starts with `LIVE  as of HH:MM:SS
<zone>`, with ` (partial)` appended when a source could not be read. When
`desk check` can establish a positive count of obligations missing from the
desk across the fleet, the first row shows `unboarded: N, oldest <age>`.
Incomplete evidence or a count of zero omits the row. Each running session
follows with `running workers: N` (its seats other than `main`
that declared `working`) and `open asks to you: N` (open asks whose target is
you on a chat bridge or the console). Then one row per seat gives its
observed condition, age and detail when it has one, with a `declared` suffix
for its work state. Otherwise the row gives the declaration and its age and
reason. Rows keep their declared-state order, with waits first.
One row per open ask to you follows. A
session whose record cannot be read shows `unavailable: <why>`, never a zero.

## Needs you

The conversation stays the lead pair's, but the section that follows it lists
EVERY roster seat, workers included, whose attention verdict says you are
needed. The verdict is the one `ae list` reads, kept to the reasons that need you
(dead, `waiting-user`, `blocked`, an escalated `waiting-agent`, a usage limit, a
throttle); a stale seat and unanswered asks are not listed, and the chat derives none
of its own. A row reads

```
  scout · blocked · /open scout · human prompt since 17:50:00 (10m)
    Trust this folder?
```

the seat (`(lead pair)` marks the pair), its reason, the `/open` that shows
its pane, where the verdict comes from (`declared`, the alert's action, `no pane
carries <slot>`, or `source unattributed`) with its time and age, and the
declaration's reason or the alert's words on a line of their own. Rows sort by
the reason's rank as `ae list` ranks it, then oldest first.

Doubt is shown, never hidden. A verdict standing on a fact ae cannot trust adds
`· stale: <cause>`; a seat with no verdict but such a fact is counted under one
line per cause, `unverified: <cause> · <n> seats: <names>`. The causes, in
precedence: `watchdog off` (no beat), `watchdog beat unreadable`, `watchdog
silent since <time>` (no beat for three default verdict intervals, 180 s),
`tmux did not list the panes`, `pane unproven`, `journal partial, <n> lines
unread`. Residual: a watchdog started with a custom `--interval` is judged by
the default, because the override is not recorded.

The header counts the seats with a real verdict and says when it was read,
`-- needs you: 2 seats · as of 18:02:11`; the `unverified` lines carry their
own counts and never join the header's number. In a pane the section takes at
most a third of the height; without a pane size (a pipe, `theme = off`) it
shows twelve lines at most. The `unverified` lines get that room first, then
the seat rows in rank order; a row short of room keeps its seat line and drops
its detail, and the header says `<k> more: ae list` for the seats it left out.
Each row is clipped to the pane's width when the chat knows it. The section
prints again only when what you must act on changes: which seats have a real
verdict, a seat's verdict, or its source. Ages, since stamps, last-beat
stamps, proof words and record positions never replay it. A newly doubted
cause prints one dim notice naming the seats, `stale: watchdog silent · 2
seats: lead, idle`; recovery prints nothing. A need that clears prints `--
needs you: nothing standing (as of …)` once, an unreadable meta or journal,
or a damaged meta that may have lost a seat, prints one warning that keeps
the rows shown earlier standing, and a first read with nothing standing
prints nothing. After the host slept — a wall-clock gap past 60 s between
reads — the watchdog gets 180 s of awake time before its silence is doubt
again; a missing or unreadable beat is never graced.

## Look

On a terminal the chat is drawn like a group chat. Each speaker keeps one
colour from the session's own palette: you, the lead seat, the other lead-pair
seat, and ae itself (`said ae`, coverage rows, `-- closed:` and the rewrite
notice, all dim). A bar (`▌`, or `|` when `icons` is off) runs down the left of
every message, its header in the speaker's colour after a dim time; headers of
`you → <seat>` are bold, and a sent ask's header ends in a dim `· sent`. Status
lines are green (`sent`, only for an ask whose row never shows), amber
(`uncertain`, `no record of`, `the draft is kept`) or red (`not delivered`,
`refused`), and the input prompt wears your colour. Times and the day divider
use the viewer's zone: the chat asks
the session's tmux once for `#{t/f/%z:start_time}` and keeps only a `[+-]HHMM`
answer (`# 2026-10-03 +0200`); any other answer, or a tmux without that
modifier, keeps `UTC`. A zone change mid-session (daylight saving) is not
followed.

The chat wraps what it prints to its pane's width. Each pass it asks tmux for
`#{pane_width}` of its own pane; with a known width, every header, body and
status row breaks at the last space that fits (else between characters), and
every row it makes starts with the entry's bar in the speaker's colour, after
the same indent (a line's own leading spaces, tabs spent as spaces to the next
stop of eight, give way first in a narrow pane). Width is counted
conservatively, ASCII one cell, a tab eight, any other character two, so a row
never overflows and accented Latin may wrap early. When tmux gives no width (no
tmux pane, no answer) the chat stays dressed but unwrapped and the terminal
soft-wraps it, the continuation rows without a bar. Rows already printed are
never reflowed when the pane is resized; the next pass wraps new rows at the
new width. Only a pane narrower than 3 cells can overflow, a row then holding
the bar and one character.

Colour comes only from ae's own printing: every record byte is neutralised
before an escape is added, and no escape is written inside a message except
the link pairs of [Links](#links). When
stdout is a pipe or a file, the output is exactly the plain text above, in
UTC, and the chat asks tmux for none of look, zone or pane width; with
`[workspace] theme = off` on a terminal it reads the look, finds it undrawn, and
prints the same plain text without asking for the zone or the width. The colours are
the palette's accents drawn on the terminal's own background, which ae cannot
see; against the palette's `base` every hue clears 3.0:1, and on Darcula the
`working`, `stale`, `dim` and `done` hues stay under the 4.5:1 text bar (`dim`
also on palettes `a` and `b`).

## Links

A web URL (`http://` or `https://`) or a repo-style path in a turn is a real
terminal hyperlink. While ae or tmux captures the mouse a plain click goes to
tmux or ae, not to the terminal; the modifier that reaches the terminal differs
per terminal (Ghostty on macOS: Shift+Cmd+click; Ubuntu's default terminal:
Ctrl+click), see the table under [Links in the app](app.md#links).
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

Only the chat's text is linked, and only on a terminal whose look is drawn.
Piped, redirected or `theme = off` output is the plain text, byte for byte. The
visible text, the wrapping and the fold counts are the same with or without a
link, and a link a wrap cuts is two links with one id, so a terminal that
lights a link under the mouse lights both rows. Every body is neutralised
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
Following a link inside ae (a reader pane, memos, request threads) is not part
of this.

## Keys

`prefix h` opens (or returns from) a `chat` window running
`ae chat <session> --follow`; `prefix H` jumps to the lead pane. The window
carries `@ae_console` (the session uuid). Its pane sets `@ae_chat_idle` to `draft` while an
editor holds unsent text, `kept` while records already keep all of that text, `yes` when ae can
safely restart the chat and `no` otherwise.
The watchdog sees no agent in this window. `remain-on-exit` keeps a chat that stopped following
(a replaced session) on screen with its reopen hint; `prefix h` respawns it.
A launch opens the window itself, at the session's first index. Attaching or
switching to the session lands on that chat while it is live there, and on
the lead pane once it has exited or is gone. `ae rename` restarts an idle chat or app under the new name.
If the window holds a draft or cannot prove it is idle, rename keeps it open and
names the pane. The window follows the session id so you can send your draft.
Send or clear the draft first. Then close and reopen the window to refresh its title.
If an idle window cannot restart, ae closes it and rename exits 1.
A launch whose chat cannot open still starts, says so once and journals
`chat-window-failed`. Residual: a card can outlive input typed in its pane, because
only the watchdog daemon ends a wait on pane input.

## Reading back

`ae chat` has no scroll view of its own, so in the chat window tmux holds the
place you read. Scrolling up with the mouse wheel, or `prefix [`, opens tmux
copy mode, and new entries do not move that view. In copy mode your keys go to
tmux, so leave it before you type: `q` leaves it and shows the newest entries. To
read and type at the same time on an ae-owned server, press `prefix v`. A
[reader pane](reference/commands.md#hotkey-and-mouse) opens above the chat with a
frozen snapshot of its history, and the keyboard stays in the composer. The wheel
scrolls the reader, new entries appear only in the chat below, and `prefix v`
closes the reader. For one live view that stays where you scrolled it while you
type, use [`ae app`](app.md).

## Input

The row above the seat prompt names the target session. Its label uses that
session's colour. The orchestrator label uses an accent and carries the
`[orchestrator]` marker even with `theme = off`. The chat prints one `Target:`
line when its session gains or loses the orchestrator role.

In an ordinary session, the first Enter warns when an ask contains a whole board
ID such as `D44`, or another running session's full name of at least three
characters. The warning says `D44 is a board ID` or `docs is also a session`.
Enter again after the warning sends to this chat's session. Esc
keeps the draft open for editing. Any draft edit resets the confirmation.
When the warning offers `Alt+o` (Option as Meta), that key sends the ask to the
orchestrator's lead. The composer stays in the current session. A refusal
before the ask reaches the pane returns the draft to the composer. If delivery
is uncertain, recovery stays in the recipient's session. Check the
orchestrator's pane before resending.

The window runs `--input` behind a fixed `stty` wrapper, which sets `-icrnl` so Enter reads as CR and `^J` as LF. Outside that wrapper (a cooked terminal, ICRNL on) Enter arrives as LF, a newline: `ae chat --input` there never sends, so use the chat window or `ae app`. Only the owner chat
(first live stamped pane) asks, another is read-only and takes only `/open` and `/more`. A line asks the
speaker, `@<seat> text` either lead-pair seat, `/close` withdraws your newest open ask,
`/close <id>` a named one (ids are not drawn, a script may still name one) and
prints `closed <id>: <the ask's first words>`, `!<command>` runs that line as your
own command ([Run a command](#run-a-command)), other `/word`s are refused (the
refusal names `@<seat> /word`, which sends one, and a `!` line the same way), ten asks
open at most (an eleventh waits, `waiting: cap-full`). A refused line (a refused command, a read-only chat) stays in the
composer, ahead of anything typed since. A lead pair changed since
opening is refused: `C-c`, then `prefix h`, restarts it. No terminal: `input off`.
A line never waits in the composer for its seat: Enter hands it to this chat's
[waiting lines](#waiting-lines), also while an [`ae app`](app.md#ownership) is
sending to the session. A `/close` of an open ask while an app is sending (or an
older core's app writes to it)
is refused at once with `an ae app is writing to <session> (held at <session>:<window>)`, or `(holder unknown)` when the app left no record that reads:
the owner chat tries the app's writer lease inside its admission and drops it.
`/open <seat>` selects any roster seat's pane, see [Open](#open).
Recorded asks show their header (`· sent` once it went through) and body before
any other submit result. If the row stays missing for two readable passes, the
result prints on a line of its own;
unknown results and refusals print immediately.

The speaker is the seat of the last `@<seat> text` line that asked (`@<main> text`
included); it is the prompt (`to <speaker>> `) and where an unprefixed line goes.
A refused line, `/close` and a demotion change nothing about the speaker; a restarted chat
speaks to the main seat (the speaker is process memory only).

An unprefixed line of one letter or digit asks first while another seat of the lead
pair has a standing decision card:
`colead is asking. Enter sends 1 to lead, Esc keeps the text; @colead 1 answers colead`.
The next `Enter` sends it to the speaker.

The composer shows the whole draft wrapped at the pane's width: the prompt on
the first row, the rest indented under it, each pasted line break its own row.
Rows break at the last space that fits; a word longer than a row splits by
character. Wrapping changes only the display, never the bytes Enter sends.
It grows to ten rows (fewer in a short pane); a longer draft shows the window
that holds the cursor's row, with the rows cut off named as `… +N lines above`
and `… +N lines below`, markers included in the ten. Lane output prints above it — ae
takes away exactly the composer's rows, prints, and draws it again — and a resize
is honoured at the next paint. The size comes from tmux (80x24 when it will not
say); every non-ASCII character counts as two cells, so a row breaks early, never
late, and no row is wider than the pane. Residual: after the pane narrows ae finds
the composer's top on the screen by its target label or prompt. When the composer was drawn in six
columns or fewer, or the draft itself spells the prompt where tmux split a row,
ae may erase too few rows and leave stale composer rows until they scroll away;
it never erases lane output, never draws a row wider than the pane and never
touches the draft.

Keys edit at a cursor, which the terminal cursor shows where the next character
goes. `/help` lists the commands. Left and Right move one character (a byte that is not UTF-8 is its own),
Home and End — also `^A` and `^E` — go to the start or end of the current line
between line breaks. Up and Down move one line at the same column, stopping at
the end of a shorter line. Delete and Backspace erase the character at or before it, and
typed or pasted text goes in at it byte for byte, even where it completes a
character with the bytes after it; the next arrow or erase key then acts from
the end of that character. A cursor before a line break at the end of a full
row is drawn on that row's last cell. `^U` clears the whole draft, wherever the
cursor is, `^W` erases the word before the cursor (back to whitespace), `Alt+Backspace` (`ESC DEL`, Option as Meta) the one before it up to a non-letter, non-digit, and `^K` the rest of the cursor's line (its line break when nothing is left on it); `^Y` puts what `^U`, `^W`, `Alt+Backspace` or `^K` last took back at the cursor, once (the newest erase wins; a send ends it). Insert, PgUp, PgDn and modified navigation keys are
consumed and do nothing; `^V` reads a clipboard image; any other plain control byte is a literal draft byte.
`^V` in the owner chat inserts the clipboard image as an attachment token at the
cursor, with spaces where needed. The draft shows it as `[Image #N]` (N counts on
from the highest image the draft holds); it is one unit: the cursor never sits
inside it, one Left, Right, Delete or Backspace passes or erases it whole, and
`^U`, `^W`, `Alt+Backspace` and `^K` take it with their text and `^Y` brings it
back. Enter sends it as `[Image #N: "/abs/path"]`, so the seat gets the absolute
path to read; the stored ask keeps that path, and the chat's history
shows the label `[Image #N]` only. Typing `[Image #1]` yourself is plain text, and
so is a pasted or typed path. A byte `0xFF` from outside the draft becomes U+FFFD.
Images live at 0600 under the session's `messages/`; one erased from the draft
before a send is removed with it (`^U` then `^Y` keeps it), and a sent one stays.
A draft holds at most 32 attachments and the resolved line stays within the cap.
The chat does not turn a pasted file path into a token (the app does, see
[app](app.md)); it stays literal text.
macOS uses osascript; Linux needs wl-paste on Wayland or xclip otherwise.
Only PNG up to 20 MiB is accepted. A failed or eight-second read prints its
refusal and keeps the draft. Typing continues during a read; another `^V` is ignored.
During the read, Enter and `Alt+o` keep your draft and cursor in place.
Press Enter again when the image appears.
Claude seats can read images by path (verified); other clients are unverified.
See [image paste #228](https://github.com/clemens33/ae/issues/228).
Inside a bracketed paste every byte stays literal, an Enter included, except that a
CR or CRLF becomes one line break (LF). Enter sends; `^J` and Alt+Enter put a line
break in the draft instead. Shift+Enter is Enter: through tmux the terminal sends it
as a plain CR, and telling it apart needs the app to request extended keys (which
re-encodes `^C`, `^U`, `^A`, `^E`) and a tmux `extended-keys` option ae does not set.
Residuals: an Esc and an Enter that arrive in one terminal read are read as Alt+Enter,
and a chat window started by an older core has Enter and `^J` as the same byte until
`prefix h` reopens it (the window sets `-icrnl`, so Enter reads as CR and `^J` as LF).

Press `Alt+y` to copy the whole draft without sending it. The copy preserves
line breaks, tabs and spaces, includes offscreen text and uses attachment
labels. Other control characters become U+FFFD. On macOS, the terminal must
send Option as Meta for `Option+y`. The chat prints the result above the
composer. In tmux the copy loads its paste buffer and requests a terminal
clipboard copy for the client showing the chat. An empty draft reports
`nothing to copy: the draft is empty`.

To copy part of the visible draft while typing, hold Shift and drag in the
terminal, then use its Copy action. Shift bypasses tmux's mouse handling in
[Ghostty](https://ghostty.org/docs/config/reference#mouse-shift-capture) on
macOS and Linux and in
[GNOME Terminal](https://help.gnome.org/gnome-terminal/txt-select-text.html)
on Linux. You can also use tmux copy mode with `prefix [`, or a plain drag
with the default tmux mouse bindings. Leave copy mode to resume typing.

An ask whose submit could not be verified shows `uncertain: check … pane`,
and keeps its recovery draft. Seats with no modelled input box (Gemini,
Antigravity, Grok, OpenCode, unknown tools) show this on every send; the active
composer stays ready for the next line. Telegram says `pasted … submit not
confirmed`. Check the seat before resending: the message may already have arrived.

Each writing process keeps its own recovery record, protected by a lifetime
lock even while it browses. A live window's kept line stays in that window.
An unsent text from the app without a seat prefix says
`unsent text from an earlier window · Enter restores · Esc discards`.
When writing starts, a line from an earlier process is offered only if its
lifetime lock proves that process gone. Unknown liveness skips the record.
A chat that a launch or a restore opens takes no kept line until a client shows its pane
(`@ae_chat_parked`). A control-mode client does not count. Until then plain `ae` offers the line
in the app, and [`ae next`](reference/commands.md#ae-next-alias-ae-jump) names it.
A line that ae can prove was queued and never typed says `queued, never sent`. The proof is a
file `.queued.<record>` beside the record. ae removes it before it types the line. Without the
proof, the offer says `kept line from an earlier window; may already have been sent`.
Both offers show `Enter restores` and `Esc discards`. Enter fills the composer only; a
second fresh Enter sends. Other keys leave the offer standing. The offer
exclusively claims one line: another window cannot recover it while the
claimant lives, and quitting or crashing leaves it recoverable. Old unstamped
recovery files follow the same offer flow. A restart, including an installed
app following an upgrade, starts a new process identity.

When a chat becomes the owner it puts its own kept draft back in the composer
literally — a line kept after a refusal or an unconfirmed ask — under `Kept line,
maybe already sent: check <every lead-pair seat> panes (prefix H) before Enter`.
Nothing in it is read as a command until you press Enter; the file stays until an
ask is confirmed (`^U` clears the composer, not the file, so a later promotion
shows it again). A draft over 65536 bytes, a non-file or an unreadable one is
refused by name and not restored. A read-only chat restores nothing.
Residual: the draft keeps only the bytes you typed, not who they were for, so a
restored line without an `@<seat>` prefix goes to the speaker at that Enter — the
main seat after a restart — even if it was first asked of the other seat; the
banner names every lead-pair seat for that reason.

## Waiting lines

If a seat's input box holds unsent text, chat and Telegram name the seat and
say whether your message waits or delivery failed. Check the pane and send or
clear the text yourself. ae alerts you and never presses Enter on the unsent text.

The owner chat and an `ae app` keep each line you send until its seat takes
it. Enter binds the line to the seat the address names now (server, tmux
session, pane, slot, name and launch) and empties the composer. The window's
queue saves the line in a record of its own, `@<seat> <text>`, in the session's
directory, and then delivers it through the helpers' tracked path off the
window's own thread. Lines to one seat go one at a time, in Send order. A line
goes to the seat its Send bound or to none: a seat that was replaced, retired
or relaunched before the paste gets nothing, and the line comes back. A change
after the paste and before Enter presses no Enter: the outcome is unknown and
the lines to that seat pause (`paused: … (unknown)`).

A line to a seat at its usage limit is accepted. `ae chat` and `ae app` say
`lead is out of quota, resets 16:45; your message waits` when you send it, and the Telegram
answer ends with the same words; the time is left out when none is recorded.

Each waiting line shows one row, `@<seat>: <state>`. Only a paused row names
the line's id, because only a paused line needs one:

- `queuing…`: its record is being saved.
- `queued (<n> ahead, waiting: <why>)`: it waits. `<why>` is the first thing
  that holds it, for example `held` (another window holds the writer lease or
  the admission), `cap-full` (ten asks are open), `busy`, `draft`, `prompt` or
  `not-running`. In a Codex `sub-agent view`, ae holds the line until the main chat returns.
  ae refuses both forms of `ae interrupt` there. Return to the main chat before you interrupt.
  For `not-running`, the row adds `— waits for relaunch`.
  If the relaunch changes the launch identity, the line comes back.
  Read the returned line before you send it again. A `held` row that waits for an `ae app`'s writer lease adds
  ` · held at <session>:<window>` when that app left a record that reads, as in
  `queued (0 ahead, waiting: held) · held at work:0`. Only the writer lease's own
  refusal names it: a held admission alone, or a record that does not read, leaves
  the row as it was. Nothing is typed while it
  waits.
- `sending…`: its attempt runs.
- `Pasted, but ae could not verify the whole draft. ae pressed no Enter. Check the pane before retrying.`
  Inspect the draft and use `/close <id>` to release the queue. ae never repeats this paste automatically.
- `paused: the message before may have landed (uncertain|unknown) — check <seat>; /close <id> or /retry <id>`:
  an earlier line's outcome is not proven, so the lines behind it wait for you.
- `paused: the message may have landed in <seat>'s running turn (steered), so it is not resent — check <seat>; /close <id>`:
  the line was steered (below) and its receipt did not come. There is no `/retry`.
- `kept for the next start`: a quit stopped it.

A line to the orchestrator's main seat does not wait for a running turn when that
seat is codex 0.177.4 or 0.178.0 and its start recorded the keys ae needs. ae pastes the line
into the running turn with one Enter (a steer) and reads codex's own rollout for
the receipt. A line of 1000 characters or more, ae's frame included, waits:
`too long to steer, Codex busy`. One that the pane cannot show whole waits too:
`too long for this pane to steer, Codex busy`.

ae admits only codex releases whose steer was measured. With another release, or when
the start could not set its keys, the line waits for the turn to end, and ae says so:
`codex busy steer is off: <reason>; messages wait until the turn ends`
([what each reason means](troubleshooting.md#the-codex-busy-steer-is-off)). `ae chat`
prints it once; `ae app` and `ae web` keep it above the composer while the steer is off.
ae also waits while the bottom row of codex shows an active goal, Plan mode or another label it
has not measured.

Before the paste ae journals a marker. When a window dies between that marker and
the receipt, the message may or may not have landed, so ae never sends it again
and never offers it for editing. The chat, `ae app` and `ae web` then show one row
under its id, `you · paused <id>` in the chat, with the same words and the start of
the message. It comes from the journal alone, so it is also there after a restart
and after a resume that trims the journal. A read that finds such a marker while
another window still sends shows no new row until that send ends. When the journal
holds a damaged or unfinished record, or cannot be read, a row already shown stays
and the view names the gap: `interrupted sends — …`.

`/close <id>` ends the row. The message can turn out to be delivered before you
close it: then the row is gone and its ask stands in the chat. The first
`/close <id>` after a row was shown never withdraws that ask. It says
`<id> is no longer paused, so nothing was closed`, and a second one closes the ask.

A line that cannot be delivered comes back into the composer, ahead of anything
typed since, with one `<seat>: <why>` line. When a direct line (below) is
refused and its delivery recorded the refusal, the red `not delivered` stands
under that ask in the lane instead. A line sent with `Alt+o` names the
orchestrator in its outcome, `<orchestrator> · <outcome>`, or, when it is
refused on its way, `refused: orchestrator target <orchestrator> · <why>`.
Lines that come back together are one restore, in Send order, with one blank
line between them. Its record stays until your next Send replaces it: cleared
from the composer, the line comes back at the next empty entry with the
kept-line warning, ahead of any orphan offer.

- `/close <id>` withdraws a waiting line (ids are not drawn outside a paused row;
  a script may still name one): its record goes and the row says
  `withdrawn`. A bare `/close` withdraws the paused line first, else the newest
  waiting line, else your newest open ask. While a line is being delivered and
  none waits, a bare `/close` refuses: `the ask to <seat> is still being
  delivered; /close waits for it`.
- `/retry <id>` resumes a paused line whose outcome is unknown. It asks first:
  `/retry may paste a second copy if the first landed — Enter confirms, Esc keeps it paused`.
  An uncertain line has an ask row already, so it is refused: `an ask row for <id> exists; if it did not arrive, send it again as a new message`.
- `/quit` (the chat; the app quits with `^C` over an empty composer). The first
  quit stops every new line and waits up to 30 seconds for the lines being saved
  or sent: `quitting: waiting for <n> messages` (`1 message` for one). A second
  quit before that deadline does not shorten the wait. The chat leaves by itself
  once the records are saved and the running attempt ends, or at the deadline
  when every record is saved, and closes its window. When lines remain it says
  `<n> waiting messages not sent; kept for the next start`, with
  `; <r> may already have been sent` when an attempt was running. Each of these
  quit messages counts one in the singular.

  When a record is still unsaved at the deadline and you pressed only one quit,
  the chat stays: `not quitting: <n> sent lines are not saved yet; quit again to exit once they are saved`
  (`1 sent line is not saved yet; quit again to exit once it is saved` for one).
  It then leaves only after another quit, also when the save succeeds. A second
  quit, pressed before or after the deadline, keeps an unsaved line as the
  composer's own draft once the deadline has passed. It does so only for exactly
  one line whose save failed, while the composer is free (empty, with no
  recovered line offered or carried), and when the composer write succeeds.
  Otherwise the chat stays:
  `not quitting: <n> lines cannot be saved: <why>` (`1 line cannot be saved: <why>`
  for one).

A record that cannot be saved says `the message could not be saved: <why>` once
and is written again after 1, 2, 4, 8 and then every 16 seconds until a quit
starts. A seat with no modelled input box (Gemini, Antigravity, Grok,
OpenCode, unknown tools) gets a direct line: one attended attempt under the same
binding, never a wait. A direct line is refused while earlier lines to that seat
wait: `not sent: earlier messages to <seat> wait; /close them first`. The next
start offers the records of a window that is gone as kept lines, oldest first.
`ae stop` and `ae end` say what happens to such a line, and do not call it lost.

The queue leaves the [Telegram bridge](#telegram) unchanged: a phone message is
never a waiting line, and it keeps the bridge's at-least-once delivery with the
replay cases named there.

## Open

`/open <seat>` selects a seat's pane in this session, from the owner chat or a
read-only one; a read-only chat composes `/open` and `/more` lines and refuses
anything else. It types nothing into the pane and writes no record. ae proves the seat
against the meta and tmux at that moment — the roster still seats that name in
that slot, the session uuid still matches the chat's, exactly one live pane
carries the slot and the name, and the server lists that pane in this session
— then selects its window and pane behind a tmux guard that checks the session
id and uuid and the pane's slot, name and liveness again, so every client
viewing the session follows and none other moves.
`opened <seat> - prefix h returns` on success; `refused: /open <seat>: <why>;
nothing selected` when a proof or the guard fails; `uncertain: …` when tmux
does not confirm. The seats `/open` knows are those of the last settled read of
the meta and journal. A line with no name or more than one word is refused as
`refused: /open takes one agent name`, and another session's seat by name:
`refused: /open <session:agent> names another session; this chat opens its own
seats`. Residual: a pane whose window is also linked into another session is
refused as changed.

Both lead-pair seats — never a worker — are told in their context that a turn
whose first line is `⟦ae:msg from human:chat⟧` is the human's words, to be
answered once with the reply command it carries, and that text typed in their
pane is mirrored but not threaded, so what the human must see goes out by `say`.
The same context tells them how to shape that reply for a glance — answer first
in one short line, short lines, numbered lines for choices, only the
[Markdown subset](web.md#formatting) and no tables, images or HTML. A chat
ask's footer repeats the guidance in one line only when ae cannot prove that the
seat's running tool was started with it ([reply
contract](reference/helpers.md#reply-contract)). `ae web` shows that subset; this
chat prints an agent's turn without its marks, and a journal summary shown for a
missing body as it was written.
`human:chat` is display only: the journal still records the ask as
`console:local`, and older records show that spelling for the same route.

The reply itself must stand alone, because [Telegram](#telegram) carries text
only and never a file. A substantial report goes in one local, self-contained
file (HTML, SVG or PNG), and the reply adds its absolute path after the
answer. The path has no space, because [Links](#links) never links one. The
terminal link opens the file with the default application, usually the desktop
browser for an HTML file. An ask stored with the earlier footer still reads
back in the chat.

## Run a command

`!<command>` in the owner chat runs that one line as your own command, in the
session's recorded work dir. ae opens a tmux popup on the client whose active
pane is this chat (the most recently active one when several show it) —
`display-popup -EE -c <client> -d <work dir> -- <command>` — and prints
`! <command> - popup started`. The popup runs the line in the tmux server's
default shell and environment, closes when the command succeeds, and stays open
after a failure until you close it. ae writes no script text of its own: the line
goes to tmux as one argument, with one space added after a trailing `;`, which
tmux's own parse would otherwise take as a separator. The work dir is proven a
directory first, because tmux silently starts a popup whose directory is missing
in `$HOME`.

Nothing records the line: no journal row, no kept draft, no ask, no seat and no
Telegram message; the confirmation is printed in this pane only. A read-only chat
refuses it like any other line. A line holding a line break or another control
character (a tab is allowed) is refused as `refused: ! runs one line, without
control characters`, a bare `!` as `refused: nothing to run after !`, and the rest
as `refused: ! <command>: <why>` — the session records no work dir, its work dir
is gone, tmux did not answer, or no client (or two equally recent ones) shows this
pane. Every refusal keeps the line in the composer. To send a line that starts
with `!` to a seat, name the seat: `@<seat> !text` is an ordinary ask. Over
Telegram a `!` line is always an ordinary message.

Residuals: a popup or menu already open on that client swallows the new popup
silently, and `popup started` is printed all the same — as it is when tmux stops
answering between the client read and the popup; the popup's shell carries the
tmux server's environment, which may be older than your shell's; and the command
line is visible in `ps` while it runs.

## Telegram

For each new or changed DECIDE item, the phone shows the question and its options.
Tap an option once to send the answer to the orchestrator's lead. The bridge replies
with the option in words and its delivery status. To change the answer, type the
decision number and another option, for example `D33 1`. **Explain** asks the orchestrator's lead
at once. These [decision commands](reference/telegram.md#decision-commands)
always address the current orchestrator, even when you selected another session.

The Telegram bridge (`ae telegram`) is one more writer of this chat. A phone
message to a selected session (`/use <session>`, `@session`, or a reply to a
forwarded line) becomes a chat ask with the same admission and cap of ten open asks.
If you leave the seat unspecified, the bridge follows your newest open ask
if its seat can take the line, even while busy. Otherwise it applies the busy
and quota rules. Only `ae app` gives a single current `waiting-user` card priority.
A plain message with no selection asks the orchestrator seat the same way. It
never takes an `ae app`'s writer lease. It sends plain text: a seat's `say` and
reply go without their [Markdown marks](web.md#formatting), and a human's ask, a
relayed ask and ae's own lines go as written. By default, the phone receives the
proven orchestrator's chat, labelled `[session]`. Add sessions with
`[telegram] also`, or set `scope = all` to receive every running session's
chat. The bridge also uses the full scope when it cannot prove an orchestrator
seat. A reply to an ask sent from the phone can return from any session
while the bridge process remembers the ask. [Telegram scope settings](reference/telegram.md#setup)

Telegram delivers a seat's plain `say` without sound, even for an urgent report.
Every other message keeps the chat's usual sound settings.

An orchestrator's raw relay answer line (`reply <nonce> from <seat>: …`, see
[What it shows](#what-it-shows)) is not sent by default, under the same global
`[workspace] relay_replies` that hides it in the chat; `on` sends it as before.
Telegram and Teams skip the `routed to …` receipt only for the exact outcome `sent`.
Every other receipt and other `ae:` rows follow the chat scope.
The bridge applies the setting on each pass to sessions that record
`meta_agent=true`. It decides when the bridge scans a line: a line skipped
while hidden is past the cursor, so turning the setting on later does not
send it, and a line already sent stays sent.

Each bridge start fixes a cutoff ten minutes before it started. An older row is
not sent, even behind a valid cursor. It stays in the session journal, and
`~/.ae/telegram/backlog.log` and the startup notice count only older chat rows
that the bridge would otherwise forward. The bridge saves older phone text once
in `~/.ae/telegram/stale-inbound.jsonl` and asks you to resend it.
For a photo or [other listed content](reference/telegram.md#inbound-commands-chat--ae),
the bridge asks for text and skips the caption. Each album gets one notice per poll.
The bridge waits for Telegram to accept the inbound notice or the final give-up before it advances.
After a crash, the bridge uses the phone update id to find its recorded ask and skips the replay.
Delivery is at least once, never exactly once. Three windows can
repeat one message: a crash before the first outbound checkpoint can echo a
phone message back; a send Telegram accepted before its cursor was written is
sent again after a restart; and a turn pasted into a seat before its ask was
journaled is asked again.
