# Web

`ae web` shows the orchestrator's chat in a browser tab on the same machine. It is the app's chat
panel read the same way, not a second implementation: the page shows the same turns, the same
coverage lines as `ae app` shows for the orchestrator session. The standing line under the topic
list says when a send cannot work. While the orchestrator's codex busy steer is off, a line above
the composer says why ([what each reason means](troubleshooting.md#the-codex-busy-steer-is-off)).

## Start and stop

```text
$ ae web
ae web: http://127.0.0.1:7480/#c=<32 hex>
ae web: open it in a browser on this machine; Ctrl-C stops it
```

- `ae web` runs in the foreground and listens on `127.0.0.1` only. `--port N` picks another port
  (1..=65535). A busy port refuses the start: `ae web: port 7480 in use; not starting`, exit 1.
- One `ae web` runs per state root. A second one refuses with
  `ae web: another ae web runs for this state root`, exit 1. The lock is `<state root>/web/lock`.
  When `<state root>/web` is a link, the lock is taken through it, at `lock` in the directory the
  link leads to, and no sign-in is kept. `--sign-out` refuses before it enters that directory.
- Ctrl-C stops it. The listener's key and every link end with it. Recorded browser sessions do not:
  an open tab stays signed in when `ae web` starts again on the same port. A restarted `ae web`
  prints a new link for a tab that has no session ([Kept sign-ins](#kept-sign-ins)).
- `ae web --sign-out` forgets every kept session, then starts. No old tab is signed in afterwards.

## The link and the session

The printed link carries a one-time code in its fragment (`#c=`), which the browser never sends in
a request. The page takes the code, removes it from the address bar and trades it once for a
session secret, which it keeps in the tab's `sessionStorage`.

- A code is good for 10 minutes and for one exchange.
- A session lives while it is used: 12 idle hours end it, the hours `ae web` is not running
  included. At most 8 sessions live at once; a ninth ends the least recently used one. A recorded
  session outlives a restart and an upgrade ([Kept sign-ins](#kept-sign-ins)).
- A page without a live session shows `Sign in: open the newest link from ae web`, and the
  terminal that runs `ae web` prints a fresh link (`ae web: new link …`). The listener prints at
  most one fresh link per 10 s, and none while the code of an earlier fresh link is unredeemed and
  unexpired. The code printed at start never holds a fresh link back. So a client that keeps
  asking cannot fill the set of kept codes and push out the code the owner is about to use. An
  owner who lost both links waits up to 10 minutes for the next one, or restarts `ae web`.
- A page that gets a `401` on its poll stops asking: the refusal that told it already printed the
  link. It asks again only after a code is redeemed in that tab, by a link opened in the tab's
  address bar (the page takes the code from the fragment without a reload) or by a reload that
  carries the link. A tab opened with no session asks once. A tab opened with a code the listener
  refuses asks nothing more. A tab that an older `ae web` loaded keeps asking until it is
  reloaded once.

### A link from the app

`W`, or a click on `ae web` in the orchestrator panel header of `ae app`, asks the running `ae web`
of the app's state root to open the web view in your default browser, signed in
([App](app.md#orchestrator-panel)). The app never holds a link or a code, and it takes none from
you. On macOS it starts `ae web` first when none runs ([Started by the app](#started-by-the-app)).

- `ae web` serves a socket at `<state root>/web/link.sock`, mode 0600, in the directory that gives
  its group and others no access. One connection is one ask, and the asker sends nothing. The
  answer is one line: `opened`, `refused` or, from an `ae web` the app started, `quiet`. No link,
  no code and no port leave on that socket.
- On macOS `ae web` itself makes a one-time code and hands the link to `/usr/bin/osascript` on its
  standard input (`open location "…"`). The code has the same life as a printed one: 10 minutes
  and one exchange. It is in no argument list, file, journal, log or terminal. `ae web` opens at
  most once per 10 s, a failed opening included. A new code replaces an earlier one that nobody
  used, so asks never push out the code of a printed link. An opener that is still running after
  5 s counts as opened.
- On other systems `ae web` opens nothing: the opener there takes the link only as an argument,
  and other processes can read an argument list.
- `ae web` answers `refused` there, within 10 s of its last opening, and when the opener fails.
  An `ae web` that you started then prints a fresh link (`ae web: new link …`) in its own
  terminal, under the rule of [The link and the session](#the-link-and-the-session): at most one
  per 10 s, and none while the code of an earlier fresh link is unredeemed and unexpired. An
  `ae web` that the app started answers `quiet` instead and prints nothing.
- The app says on its hint row what happened: `ae web opened in your browser`,
  ``ae web is not running · start it with `ae web` ``,
  `open the newest link from the ae web terminal` or, from an `ae web` the app started,
  `ae web opened no browser · press W again in 10 s`. On macOS, with no `ae web` running, the app
  starts one first ([Started by the app](#started-by-the-app)).
- A state root whose `web` directory is a link gets no socket, as it keeps no sign-in. A state
  root whose path is too long for a socket address gets none either, and `ae web` says
  `ae web: the app cannot ask it to open a browser: …` once. An `ae web` that the app started
  stops there instead, as the app reaches it only through the socket.

### Started by the app

On macOS, `W` or a click on `ae web` in the app starts `ae web` when none runs for the app's state
root, and then asks it as above. A running `ae web` is reused: the app never starts a second one,
restarts it or changes its port.

- The app runs `ae web --from-app <attempt> --port 7480` in its own detached tmux session `ae-web`
  on the app's tmux server, through `/usr/bin/env` with the app's `HOME`. A checkout core also gets
  the app's `AE_HOME`, `CONFIG_FILE`, `AE_TMUX_SERVER` and `AE_TMUX_SERVER_KIND`, so it serves the
  same state root, and any of them the app does not have is unset. `<attempt>` is 16 random hex
  digits for this one start. The argument list holds paths, names and the port, never a link or a
  code.
- An `ae web --from-app` prints no link and no code anywhere: its startup line is
  `ae web: serving for ae app on 127.0.0.1:<port>; Ctrl-C stops it`, a page without a session
  prints no fresh link, and an ask it cannot open answers `quiet` instead of printing one. A tab
  without a session shows its no-session line: press `W` in the app again. It keeps
  `--from-app <attempt>` when it follows an upgrade. Everything else is `ae web` as usual: the lock,
  the port, the kept sign-ins and the socket.
- Before it starts anything, the app checks the state root's lock and the port. It then waits at
  most 10 s for a new socket at `<state root>/web/link.sock`, without connecting to it, because a
  connection is an ask. A start that ends before it serves writes its last line, without a link,
  to `<state root>/web/app-start-<attempt>` (mode 0600). The app reads only the file of its own
  attempt and removes it. The hint row then shows `ae web did not start: <that line>`.
- The started `ae web` outlives the app. It runs until it is stopped: attach to its session
  (`tmux -L ae attach -t '=ae-web'`) and press Ctrl-C, or end the session
  (`tmux -L ae kill-session -t '=ae-web'`). One `ae web` per state root still holds: a start by
  hand while it runs refuses as usual.
- A checkout core honours `AE_TEST_WEB_PORT` (a port in 1..=65535) for the port the app starts on,
  as a test seam. A published core always uses 7480.
- Linux starts nothing: its `ae web` could only print the link in its terminal, where other
  processes can read it.

### Kept sign-ins

`ae web` records its browser sessions in `<state root>/web/sessions`, so a tab whose session is
recorded survives a restart and an upgrade. A link code never does: a code that nobody used ends
with its listener.

- The file holds one line of header and at most 8 records of 76 bytes. A record is the HMAC-SHA256
  of the session secret under a fixed key and the second of the last use. The secret is 256 random
  bits, so the file signs nobody in, and neither the secret nor a link code is ever in it.
- The file has mode 0600 from before its first byte. The directory `<state root>/web` gives its
  group and others no access: `ae web` sets mode 0700 on a directory that does, and it keeps a
  stricter mode such as 0500. `ae web` writes a new file beside the old one, syncs it and renames it into place, so the
  file is the old set or the new set, never a part.
- A new session is written before the page gets its secret. A use is written at most every 290 s,
  and an upgrade writes the uses up to that moment before it replaces the process. A use after that
  write counts at the next one, and a sign-in that the replacement cuts off may be lost. Neither
  gives a session authority it lost. While these writes succeed, the wall clock is not stepped and
  the machine does not sleep, a restart ends a session at most 5 minutes early and never late. A
  use whose write fails is lost at a restart until a later write succeeds.
- `ae web` uses the file only as one whole: a regular file of mode 0600, owned by the user that owns
  the state root, at most 626 bytes, each record in shape. Any other file keeps nobody signed in,
  and one line says why, without a byte of the file:
  `ae web: kept sign-ins not used: <path> <why>`. A missing file says nothing. The same line tells a
  `web` directory that is a link, is owned by another user or cannot be made 0700, and a state root
  that others may write. A state root its group may write is accepted.
- When a new session cannot be written, `ae web` removes the old file. If it proves the file gone, it
  signs the tab in without a record and prints once
  `ae web: sign-ins are not kept: <operation>: <path>: <why>`. Such a session ends at a restart,
  except that a later write that succeeds records it with the others. If `ae web` cannot prove the
  file gone, the exchange answers `503` with `the sign-in cannot be recorded, retry`, the terminal
  shows `ae web: sign-in refused: <operation>: <path>: <why>`, the link stays good and every session
  lives on in this run. The page shows its no-session line then: open the same printed link again.
- `ae web --sign-out` removes the file and proves it gone before it listens:
  `ae web: every kept sign-in is forgotten`. A busy port after that still exits 1, and the sign-ins
  stay forgotten. When it cannot hold the directory (`open the directory`), take the lock
  (`take the lock`) or prove the file gone (for example `unlink` or `sync the directory`), it prints
  `ae web: cannot forget the kept sign-ins: <operation>: <path>: <why>`, exits 1 and listens to
  nothing. While another `ae web` runs for the state root, it prints
  `ae web: no kept sign-in was forgotten: stop that ae web first` and exits 1.
- The first upgrade from a core that keeps no sessions signs every tab out, because that core wrote
  no file.

## What the page shows

The page has no page-level header row. The standing line at the bottom of the left column, under
the topic list and always in view, says nothing about the orchestrator while a send can work.
`connecting` shows until the first state arrives. When the page has no route to send to, the line
shows one of four sentences in the need colour, and its tooltip adds what ae knows:

- `Cannot send: there is no orchestrator.` No session holds the role, and the tooltip reads
  `No ae session is the orchestrator.` The empty chat says
  `There is no orchestrator. To choose one, add orchestrator = <profile> under [roster] in ~/.ae/config, with a profile from [profiles]. Then run in a terminal: ae orchestrator`
- `Cannot send: the orchestrator is stopped.` The session that holds the role does not run, and
  the tooltip names that session with ae's reason: `Session <name> does not run: <reason>.`
- `Cannot send: ae cannot check the orchestrator.` ae cannot read the role or its session, and the
  tooltip gives ae's reason, after the session's name when ae knows it.
- `Cannot send: the orchestrator is not ready.` The session runs but ae finds no route to it, and
  the tooltip reads `ae cannot send to <name> now.`

Then come the version as `ae <version>` and the fleet line. On a narrow screen the line shows in
the **Topics** view.

The fleet line reads `Sessions S · Agents N · Working W`. If background seats
are present, it appends ` · Background B`.
`S` is the sessions that the fleet read proves running, each counted once, even with no live
agent. The orchestrator, a stopped session and a session whose liveness is unknown are not
counted. `N`, `W` and `B` count the agents the way the `ae app` sidebar summary does
([Layout](app.md#layout)). `N` is the live agents of the running sessions; the orchestrator, a
stopped session's saved seats and a dead seat are not counted. `W` counts working seats and
`B` counts background seats. `+?` follows each displayed count while a running session's agents
or a session's liveness are unknown. The line's title adds the remaining live agents and how many
sessions need you, with `at least` while the counts are partial. From a
topic panel of 336 px ([Column widths](#column-widths)) the line and the version share one row with
known counts at today's scale when there are no background seats. In a narrower panel, the default 232 px included, the version takes
a row of its own, and the line breaks only between its counts. A partial line or a three-digit count
may move the version to a second row in any width, and nothing is cut. `Sessions ?` means
that the listener has no fresh fleet counts: no read has finished yet, a source of the read
failed, or the newest read is older than 15 s. `ae web` reads the fleet every 5 s, but only while
a signed-in page has asked for `/api/state` within the last minute, and no answer waits for the
read. `GET /api/state` carries the counts as `fleet` (`sessions`, `agents`, `working`, `background`, `needy`,
`partial`, `dead`, `dead_total`), or `null`. `dead` names the first 20 dead seats of the running
sessions (`session`, `seat`), by the rule `ae list` marks them with, and `dead_total` counts them
all; a seat whose name `relaunch` would refuse is not among them. The `ae app` sidebar summary shows no session count; the `≡ N sessions` of
its orchestrator panel header is another count (every running session `ae list` reads, the
orchestrator included), so the two can differ.

The chat column in the middle shows turns oldest first. The **ae** row's chat shows the
newest 500 turns, then every message that stands paused
([waiting lines](chat.md#waiting-lines)), and adds one line per coverage gap. A topic's chat shows the newest 500 turns
tagged with the topic (see [Topic side panel](#topic-side-panel)) and no coverage gap. Those turns
can be older than all the turns of the **ae** row's chat. When older turns are left out, a
line at the top of the chat counts them. The page asks for changes every 2 s while it is visible
and every 30 s while it is hidden; an unchanged answer is a `304` and costs no render. One failed
poll shows nothing; the second in a row shows why at the top of the page. A poll with no answer
after 5 s is not waited for: the page says `no answer from ae since <HH:MM>` at once and keeps
polling. A poll that ae web
answers with a `401` breaks the run of failed polls, and a `401` for this tab's session shows the
no-session line at once. A card read that fails or has no answer in 10 s keeps the topic, its tag
and the draft, and says why there until a good read; while a poll's line shows, that note does not
show, and it does not come back by itself when the line goes. After a failed card read, each good
poll, even a `304`, reads the card again. Only a `404` shows All; its note says that the topic is
gone and shows also while a poll's line shows.

No text from an agent is ever shown as markup: an agent's turn shows a safe subset of Markdown
([Formatting](#formatting)) and every other text shows as it is written. Control characters are removed,
a turn's text is capped at 64 KiB and a speaker or qualifier at 200 characters. An `ae web` one-time
code in any served text, `#c=` followed by 32 or more hex digits, is shown as `#c=…`, so neither
`GET /api/state` nor `GET /api/topic/<slug>` carries it. The journals, transcripts and memos keep
their text unchanged.

While the chat shows its newest turn, it stays at the newest turn when a turn arrives, the window
is resized or a narrow screen switches views. Scrolled up, it stays where it is. When turns arrive
while it is scrolled up, a `↓ N new` button at the bottom of the chat, above the composer, counts
them, and nothing else moves. Pressing it shows the newest turn and hides the button; scrolling to
the bottom hides it too. Pressed from the keyboard, it gives the focus to the draft. In a topic's
chat only turns that the state brings are counted, not older turns that arrive with the topic's
card.

## Colour schemes

The page shows **Auto** and offers no choice of colours: light on a light system, dark on a dark
one, also when the system changes while the page is open.

`app.css` also holds three named schemes, which the `data-scheme` attribute of the root element
selects. The page sets no such attribute: they exist for a later settings entry.

- **Light** and **Dark** keep one of Auto's two looks, whatever the system says.
- **Darcula** takes its colours from the JetBrains Darcula editor theme, with the same editor
  background. In an agent's formatted turn the headings are yellow, bold text and list markers
  orange, italic text purple, code green and links blue. Your own turns have a blue background, and
  decision and needs-you turns a brown one.

As it loads, the page removes the `localStorage` entry `ae-web-scheme` and does not read it.

In every scheme each text and background pair of a chat role reaches 4.5:1. A control's edge on a
field and on the side columns, the focus ring on the side columns and the need bar of a board turn
reach 3:1 ([WCAG 2.2](https://www.w3.org/TR/WCAG22/#contrast-minimum)). The gate computes these
ratios from `app.css`.

## Formatting

An agent's turn (a transcript turn, an answer, a decision card, a `say`) shows a subset of
Markdown. Your own lines and ae's notices show as they are written. The subset:

- bold, italic and inline code;
- code blocks, fenced or indented;
- bullet lists and numbered lists, nested ones included; a numbered list keeps its first number;
- links to `http://` and `https://` addresses, written `[label](address)` or `<address>`;
- headings of levels 1 to 3, each shown as one emphasized line;
- paragraphs, every line break kept.

Everything else shows as the text it is: headings of levels 4 to 6, headings underlined with `===`
or `---`, quotes, tables, strikethrough, rules, HTML, images, reference-style links and a link to
any other destination, a relative path or a `javascript:` address among them. A refused link, image
or reference definition shows its whole source, and nothing in it is a link. A list or a quote that
holds a reference definition shows as its source too, and nothing in it is a link. A bare path or
web address elsewhere in the turn stays a link as [Links](#links) says.

The server reads the Markdown with the parser of the file reader (`pulldown-cmark`) and sends a
closed tree beside the row's text, in `md`. The page builds its own elements from that tree, puts
every string in as text and checks each address again, so no HTML of an agent reaches the page. A
turn shows as plain text instead when it uses nothing of the subset, when it nests deeper than 32
levels or makes more than 20 000 parts, or when its formatted strings would spell a one-time code
that the text masks. `GET /api/state` and `GET /api/topic/<slug>` each read, per answer, at most the
newest 4 MiB of agent turns that may hold Markdown; an older one shows as plain text, and shows no
link at all when it holds `](`, `]:` or `![`.

Telegram and the terminal chat show no formatting. They print an agent's turn without the marks of
the subset: the delimiters of bold, italic and code, the fence lines, the `#` of a heading and the
brackets of a link, so `[label](address)` reads `label (address)`. List markers and everything
outside the subset stay as written. `ae app` draws Markdown its own way
([app](app.md#reading-a-linked-file)).

## Links

A chat turn links what the `ae app` lane links ([Links](app.md#links)): a web URL (`http://` or
`https://`) and a path: `src/…`, `docs/…`, `tests/…` or `.local/…` against the work dir that the
orchestrator session's meta records, `~/…` against your home, and an absolute `/…` with at least
two segments. A `:line` or `:line:col` suffix stays in the text and out of the link. The server
finds the links with the app's own scanner in the text it serves, and `GET /api/state` and
`GET /api/topic/<slug>` carry them per row as `links`: each with its range in the row's text
(`from`, `to`, in UTF-16 code units) and its `href`. A turn with [formatting](#formatting) carries
the same links inside `md`. A link inside a refused Markdown link, image or reference definition is
not offered, nor one in a list or quote that holds such a definition.

A click opens the link in a new tab (`target="_blank"`, `rel="noopener noreferrer"`). The new tab
has no opener and no copy of the page's `sessionStorage`, so it never holds the session secret,
and its address carries no code. A file link opens `GET /file/<path>`, the absolute path
percent-encoded. That route needs no session and serves a path only when all of this holds:

- the path is, exactly, a path the scanner finds in a chat turn that the listener serves now, in
  the **ae** row's chat or in a topic's chat: a path that only turns outside all of those
  hold, or one that no turn holds, is refused (`404`);
- its folder, proven by its real path, lies under the work dir that the meta of a placed ae session
  of this state root records; your home and the folders above it never count, and a listener that
  cannot prove your home serves no file (`403`);
- the file is a regular file and at most 16 MiB: a symlink, a folder, a FIFO, a socket, a device,
  a missing or unreadable file gets `404`, a larger one `413`.

An `.html` or `.htm` file renders as a page with its own scripts and styles, without the content
security policy of every other answer. An image (`.png`, `.jpg`, `.jpeg`, `.gif`, `.webp`, `.svg`)
shows as itself. Any other file shows as raw text when it is UTF-8 without a NUL byte: Markdown is
not rendered. A PDF or any other file gets `415`. A refusal is one line of plain text that names
the path and the reason. The real-path proof and the read are two steps: a process of your user
that swaps the file or a folder between them can still change what the tab shows.

## Topic side panel

A panel on the left lists the topics. Its first row, **ae orchestrator** with a small chat-bubble icon in front, is the whole orchestrator chat without
a topic and is selected when the page loads. Below it come the heading **Topics** and these groups;
a topic is in the first one that fits, and an empty group is not shown:

1. **Needs you:** the state `needs`, or a DECIDE item that still needs you tags the topic: one
   without an answer, or whose answer did not reach the orchestrator. The topic leaves the group
   when no such item is left, unless its state is `needs`. A row under the topics says
   `1 decision without a topic` or `N decisions without a topic` for the ones that tag none; a press
   opens the **ae** row's panel. Dead seats stand here too,
   one row each: `<seat> · <session>`, then the way back, `ae @<session> relaunch <seat>`. The page
   runs no command: the row's text selects whole, so you can copy it. Past twenty, a line says
   `and N more`.
2. **Waiting for a reply:** your own open ask tags the topic and nothing in it needs you.
   The orchestrator owes you a reply.
3. **Moving:** the state `moving`.
4. **Pinned:** a pinned topic that fits no group above.
5. **Unreadable:** a filed topic (one with a title, a state or a review) whose state word cannot
   be read.
6. **Quiet, parked:** every other topic but a closed one.

A closed topic that is not pinned and that nothing waits on is in no group: the panel leaves it
out, and **All topics** lists it.

Inside a group the topic with the newest activity comes first: the later of its last review and the
newest chat turn that tags it. The last group starts folded. Its heading opens or folds it, and a
reload folds it again; while folded, it still shows the selected topic. A row shows the state dot,
the title in at most two lines (the row's tooltip has the whole title, the slug, the state and the
counts), the unread number and the number of DECIDE items that tag the topic and still need you
("1 decision"). Under the title it says how long the oldest of them waits: `waits 12 min`,
`waits 3 h`, `waits 2 days`. The row for decisions without a topic says the same, and so does each
open question on a card and under **Decisions**. The time runs from the moment the orchestrator put
the question on the board; a later change of its words does not restart it. Nothing shows in the
first minute, for a question you have answered, or when the orchestrator's event log does not prove
the time, for example for an old question whose record is gone or with a damaged log.
The count is at the right of the title's first line, under the unread number when the row shows
both. It is in the need colour, and in the text colour on a selected or hovered row. Opening the
last group scrolls it into view when it is cut off: whole when it fits, else its heading at the top.

Selecting a row shows the topic's chat, tags the draft and shows its card on the right. A topic in
the last group also opens from the **ae** row's panel, the Revisit line or the strip. A
selected topic stays selected when it moves to another group, also into the last one, for example
when its last wait ends. Closing is the exception (see **Closed topics**). The panel and the card
panel on the right have the same top edge, and the chat column takes the rest of the window (see
[Column widths](#column-widths)).
An agent's turn has no box: its text stands on the chat's own surface under its name. On a desktop
that text starts where the draft's text and the chip's name start, and the turn and the composer bar
share both edges. Your own turn is a box of at most 720 px at the right edge under its label, a line
of text is at most about 800 px long, and a short chat sits at the bottom, next to the composer. A
new day starts under its date between two thin rules, a decision that waits for you has a warm tint
with a mark at its left, and a receipt is one small line over the bar. The panel scrolls on its own.
A narrow screen (up to 759 px) shows one view at a time, chosen at the bottom: **Topics** (the
panel), **Chat** or **Overview** (with a topic selected, **Topic**). The page opens on Chat, and a
row press shows the chat.

The **Topics** navigation region gives each group a list named by its heading and marks the
current row. Tab and Shift+Tab move through the controls. Up and Down on a row move focus
between visible rows, including across groups. Enter and Space select a focused row or toggle the
last group when its button has focus.

- **Pins.** **☆ Pin** beside a topic's title on its card pins it, and **★ Pinned** unpins it. A
  pinned topic is marked with a star and stays out of the last group, whatever its state, until
  you unpin it. When you unpin the selected topic and no group above fits it, it stays selected
  until you select another one or it closes. At most 32 topics are pinned: then the button of
  another topic is disabled and the card says why. Your browser keeps the pins (see
  [Security](#security)). A pin can outlive its topic: when the limit is reached and no pinned
  topic shows, clearing the site's data in the browser frees the pins.
- **Closed topics.** A closed topic leaves the panel unless it is pinned or something waits on it
  (see **Needs you** and **Waiting for a reply**); **All topics** still lists it. When the selected topic closes with
  neither, the page shows **ae**, also when you had opened it from the last group. It also
shows **ae**
  when the last wait of a selected closed topic ends and the topic is not pinned. A topic that is
  already closed when you open it from **All topics** stays selected until you select another one.
- **Unread.** A row shows the number of turns with its tag that arrived since you last had the
  topic selected in this page; selecting it clears the number. Your own turns do not count. A tag
  that a turn gets after it arrived does not count either: a new topic can tag older turns. A turn
  that first shows up more than 120 s older than the newest one already seen is taken for an old
  one that came back and does not count, even when it is new. Your browser remembers what you have
  seen (see [Security](#security)), so the numbers come back after a reload, and turns that arrived
  while the page was closed count too. On the first visit nothing is unread. Selecting a topic in one
  tab clears its number in the others. Limits after a reload: a turn that is not newer than the last
  one you saw in its topic, by the second, loses its mark; an old turn that got its tag later can
  count; and past 200 topics the one whose last seen turn is the oldest can show its number again.
  The folded group shows no total. A **New messages** line marks the first unread reply when you
  open a topic or **ae**, or when a reply arrives while you scroll back. If you switch tabs or
  your phone sleeps, the line marks the first reply you missed when you return to the page.
  The line stays until you leave the chat or return to the page with more unread replies.
  **ae** remembers its own place only when you can see the newest turn.
  If you reload while scrolled up or while Topics covers **ae**, the line marks the first reply
  since you last saw the bottom. Opening a topic clears its number even if you scroll back.
- **Scrolling.** The panel scrolls by touch, with a trackpad or with the mouse wheel. The row you
  select scrolls into view, and stays in view when rows move around it. When you scroll away from
  it, the panel does not pull you back. With many topics, **All topics** and its search reach
  every one.
- **ae** shows the whole chat. Its panel holds the new-topic line first, then every DECIDE
  item under **Decisions**, then the Revisit line, **All topics** with a search over slug and title,
  and the desk's gaps. The new-topic line never moves; a decision that arrives moves the Revisit
  line down. **All topics** lists every topic: the side panel's topics in its order (its groups, the
  folded one too, each newest activity first) and also each closed topic that the panel leaves
  out. A decision that tags no topic is answered there. A tagged one shows its question when it
  offers options, else its text without the trailing tags, and a link to each tag's topic. A topic
  row there says `#<slug> · waits on you (N)` for the decisions that need you, else
  `#<slug> · waiting for a reply (N)` for your open asks. The suffix is absent if both counts are zero.
- A selected topic shows the chat turns tagged with it, and the right panel its card with the
  decisions that wait on it. A turn is tagged with each `#<slug>` of a desk topic in the first 512
  bytes of its text, read as the board reads tags; a tag cut off by that limit does not count.
  `GET /api/state` names them in each row's `tags`. The topic's chat shows its newest 500 tagged
  turns among all turns that `ae web` reads for the orchestrator chat (the journal and the
  conversations of the lane, so not every turn there ever was), oldest first. `GET
  /api/topic/<slug>` carries them as `turns`: `rows` as in the state and `cut`, the number of
  older tagged turns left out. When `cut` is above zero, the chat says `<n> older turns with
  #<slug> are not shown.` A topic with no tagged turn says `No messages with #<slug>.` Until the
  card arrives, the chat shows the tagged turns of the state. Every tagged turn of the state shows
  beside the card's turns, so a new turn shows also while the card cannot be read again. A turn
  that starts with the selected topic's tag shows its text without the tag and a colon right
  after it (`#<slug>: `), unless the tag is its whole text; under **ae** a leading tag is
  dim on an agent's turn. A turn's label leaves out the words its kind already says ("answers",
  "said", "to orchestrator") and keeps what follows them, and its time is on a 24-hour clock. While
  the card loads, the panel shows the topic's title and `#<slug> · <group>`.
- A legacy `#reserved` word at the end of a DECIDE item's text is inert: it names no topic and the page does not show it. `#reserved` anywhere else is an ordinary tag, and `reserved` is an ordinary topic slug.
- A tag of digits only, such as `#1` or `#42`, names a topic only when a memo record files that
  slug.

- A topic is a memo checkpoint under `topic-<slug>`, the slug `[a-z0-9][a-z0-9-]{0,47}`. One
  checkpoint line reads `title: Web UI | state: moving | what: … | last: … | next: … | src: … |
  close: …`; `\|` is a literal pipe and `\\` a backslash, other names are ignored. The states are
  `needs`, `moving`, `quiet`, `parked` and `closed`.
- Two more optional fields show how far a topic is and what runs for it now. `progress: 42` or
  `progress: 42%` is a whole number from 0 to 100 with at most one `%` after it; any other value
  (a sign, a space, a fraction, a number above 100, words) is no progress, and it never breaks the
  rest of the line. `running: login page (my-app); release (my-app)` is a list of items
  separated by `;`, each trimmed, empty ones dropped. The card keeps the first 6 items and counts
  the rest. A value that is no value is treated as not written: a newer checkpoint with it leaves
  the older value in place.
- Progress and running work are a checkpoint's own: like every field, each shows the newest
  record that carries it, and a newer checkpoint without the field leaves the older value in
  place. The age shown is the time of the record that carried the field, not of the topic's newest
  record: `as of 12 min`, then hours (`as of 3 h`) and days. A Moving topic shows a thin bar with
  its percent and that age under its row in the side panel; the card of any topic shows the bar,
  the percent and the age under **Progress**, and the list with its age and `+N more` under
  **Running**. A value older than 2 hours is muted and marked **stale**. The items are text, never
  markup. The page draws the age from its own clock and redraws it every 30 s without asking
  ae web for anything; a new value shows with the next poll, as every other field does, with no
  reload.
- Under **Running**, **Sessions** lists the first five distinct session names and counts the rest.
  Write `running: build (engine); review (hp/gate)`. A bare name means a local session.
  Use `host/name` for work on another machine, even if a local session has the same name.
  When the orchestrator saves the checkpoint, ae records the identity of each local session it can verify.
  The fleet watch checks that identity before showing **works**, **waits**, **needs you**, **stopped**,
  **rests** or **unknown**. The age shows the last recorded activity. A dash means the age is unavailable.
  Remote names, older checkpoints and sessions whose identity changed show text alone.
- The memos come from the orchestrator seat's session and from every kept archive that the seat
  published, renamed or not. Each field shows the newest record that carries it; later
  incarnations rank above earlier ones and, within one memo, later lines above earlier ones. The
  other records are the card's history, **Earlier records**, folded with their count until you
  open it, each shown as its fields, one `name: value` line per field.
- The card's title is its heading, and under it `#<slug> · <group> · <time>`. The time is that of
  the topic's newest record, on a 24-hour clock; its tooltip names that record's session and
  incarnation uuid. The title is no field again, and the state is a field only when it differs
  from the group (`needs` matches **Needs you**). A field or an earlier record shows its own time,
  muted, only when its record has another origin than the header's; its tooltip names the session.
- The card has sections, not boxes. Its title is 17 px in the strong ink, and each field's heading
  is a small muted word in sentence case. **Pin** is muted until the topic is pinned, then it has
  the link colour. **Earlier records** opens under a chevron, and a thin rule parts its records.
  A decision's question has no bar beside it. An ordinary option has a 1 px edge and no fill, the
  recommended one has the accent fill, and a thin rule parts one decision from the next.
- **Last reviewed** is the time of the topic's newest record, whatever it carries.
- A topic needs you when its state is `needs` or when a DECIDE item on the orchestrator's board
  that tags it with `#<slug>` has no answer, or an answer that did not reach the orchestrator. Your
  own open ask from `ae chat` that tags it makes it wait for a reply.
  The card of a tagged topic shows each DECIDE item that tags it with its answer (see
  [Owner lines](#owner-lines-from-the-desk)). Before you can close a topic with an answered
  decision, the orchestrator must remove that item from the board.
- A checkpoint without a readable state is shown as an unreadable checkpoint with its raw text.
- A memo over 8 MiB shows none of its topics, and the column names it until `ae web` restarts.
  Archives that are being written, damaged or not proven to come from the seat are not read.
  While at least one is damaged, a line under **All topics** counts all three kinds.

Clicking a row in **All topics** selects the topic. `GET /api/topic/<slug>` serves its card from
the same snapshot as the chat.

## Column widths

From 1100 px the topic panel is 232 px wide and the right panel 24% of the window between 280 and
360 px. A handle on the inner edge of each of the two resizes it: drag it with the mouse or a
finger, or move the focus to it and press Left or Right, which move the handle 16 px, or 64 px
with Shift. A double click on the handle, or Home on it, gives the column its default again. While
you drag a handle, its keys, a double click and other presses on it change nothing. The topic panel
takes 180 to 480 px and the right panel 240 to 560 px, and the chat column keeps at least 360 px.
On a window too narrow for both widths the right panel gives way first, and the widths come back
when the window has room. Below 1100 px both side columns are 240 px and have no handle, and below
760 px the page shows one view at a time. There the **Topics** tab at the bottom carries the number
of open needs, as does the **Overview** tab: the decisions that need you, the topics in state
`needs` without one and the dead seats. Your browser keeps each width you set (see
[Security](#security)).

## Revisit and the walk

The **ae** row's panel holds the Revisit line: one quiet topic by name, with its next step
(else its last state, else what it is), its last review time, **Open topic**, **Next** and **Walk
the quiet topics (n)**. On a narrow screen the same line also sits above the chat while
**ae** is selected. The shown topic lives only in the browser tab, and one that stops
being quiet falls back to the first. The Revisit line is a section of the panel with a small
heading, not a box. The walk is a dialog in the rail colour with a thin step bar in the moving
colour.

- Quiet topics are ordered by last review, the oldest first. A review time that is no
  `YYYY-MM-DDTHH:MM:SSZ` (empty or hand-edited) counts as the oldest, and equal times go by slug.
  `desk.revisit` of `GET /api/state` lists them in that order and each entry's `next` names the
  following slug, the last one pointing at the first, so Next wraps and a single topic points at
  itself.
- The walk shows one quiet topic at a time with its what, last and next, and **Keep**, **Ask for a
  next step**, **Close with one line**, **Skip** (only when the topic is no longer quiet) and
  **Stop**. A card has **Close with one line** too, the same dialog for one topic, for every Quiet,
  Moving or Parked topic. A topic under **Needs you** or **Waiting for a reply** (a request waits for you or for the
  orchestrator, or its state says it needs you), a closed one and an unreadable one cannot be
  closed. `GET /api/topic/<slug>` carries `verdict`: `null` for those, else the lines
  `keep`, `ask` and `close` (the start of the closing line, `#<slug> close `, ending in a space) and
  `reason_max`. The page reads the card again before each send; a topic that left the quiet group
  shows `no longer quiet` with Skip and Stop only.
- A verdict is one ordinary owner ask in the composer's own path (cap of ten open asks not yet accepted, claim,
  receipt): `#<slug> keep`, `#<slug> ask` or `#<slug> close <reason>`. The page holds no store
  of its own and the server never validates a verdict. The reason is trimmed and has 1 to
  `reason_max` (200) Unicode scalar values, with no control character and no line break, so a
  verdict stays one line. The page checks every input and cancels a paste with a line break.
- The orchestrator seat turns a verdict into a topic record and answers the ask: `review: keep` or
  `review: ask` moves the review time and nothing else, and `state: closed` with `close: <reason>`
  (and `review: close`) closes the topic. The record comes first, so the topic moves in one step.
  Until the ask is answered the topic shows under **Waiting for a reply** with an **Owed to you** wait, and
  it is not offered a second verdict. A reason that tags another topic (`#other`) also makes that
  topic wait until the answer.
- **This page does nothing visible until the orchestrator's charter teaches the topic records and
  the verdict lines.** The charter is not part of `ae web`. A seat that writes `status:` or prose
  in `state:` leaves every topic unreadable, so no topic is Quiet: the Revisit line, the strip
  above the chat and the walk do not appear. A seat without the verdict rule reads
  a verdict line as a plain chat message and writes no record.
- A server receipt settles a step. `sent` and `unknown: may have landed, not resent` are final:
  the walk shows the outcome and moves on, and the end screen lists each topic. A `refused`
  receipt stays on its topic with **Try again**, which sends a new draft; the owner may edit the
  reason first. A refusal is a definite answer of the server for that draft: nothing was sent. An
  absent answer is not one, see **Check again** below. A single close from a card dismisses its
  dialog on a `sent` receipt and leaves the result, `Closing line sent for #<slug>: …`, on that
  card as a status line. When the orchestrator changes while a step is open, the walk sends no new
  line: the open attempt still checks its own receipt with its first body, and every later step
  waits until the walk is opened again. With ten asks open the console refuses with
  `cap-full: 10/10 …` and the walk waits at that step: answer or withdraw one open ask, then press
  **Try again**.
- Without any receipt (about two minutes, or ae web not reachable) the step shows **Check again**,
  which posts the same body and draft id once more; when every post of that draft id was a `503`
  (see Sending), nothing was sent and the button reads **Send again**. Until a receipt arrives, **Stop**, Escape and a
  click outside the dialog do nothing. Reloading the page is the only other way out; it ends the
  walk and the page can no longer say what happened to that draft.

## Sending

The composer under the chat sends one owner ask to the orchestrator's main seat, the same ask `ae
chat` opens: it passes the console's own admission, so the cap of ten open asks not yet accepted holds, and a draft past it
waits `cap-full` until one is accepted or closed. Its opening also records `origin` as `web:local`, and the actor stays
`console:local`. The label grants nothing: no authority check reads it, and only
`requests --verify` prints it, as its `origin:` line
([origin on an event](internals/events.md)).

With a topic selected, a chip names the tag, and the draft is sent as `#<slug>: <draft>`; the
chip's **×** sends that one draft without it. While an attempt is open the chip shows the tag that
attempt carries. One draft is the exception: an exact selection of an offered option of a
board decision of this topic, such as `D12 1`, is sent bare with the decision's bind, as the answer
controls send it, because a tagged line is conversation and no seat can prove it as a board
answer. A decision that is already answered is sent bare without the bind: that line changes the
answer. Any other draft, a near miss such as `D12 1 please`, keeps its tag. The chip, the draft, **Attach image** and **Send** sit in one bar. The bar shows a
1 px focus ring while any of them has focus, and a halo only while the draft has it. Under keyboard
focus, the chip's **×** and **Send** also show their own 2 px ring. Tab from the draft reaches
**Send**, then **Attach image**. The draft grows with its lines up to 40%
of the window and then scrolls. Enter or **Send** sends; Alt+Enter
or Shift+Enter starts a new line. On a touch screen whose keyboard is open, Return starts a new line
and **Send** sends: the page takes the keyboard as open when more than 150 px of its height is gone.
A floating or split keyboard takes none, so Return sends there. No hint line names the keys. The placeholder names the route:
`Message ae` when the orchestrator's seat has its session's name, else
`Message <seat> in <session>`.
The bar has two rows: the draft over its full width, and under it the chip at the left, and
**Attach image** and **Send** at the right. An empty draft is one line and a long placeholder ends
in an ellipsis. On a desktop the bar is as wide as the messages and a slug longer than about 24
characters ends in an ellipsis; on a narrow screen it wraps, so the whole name shows. While the
draft is tagged, the name of **Send** is `Send to #<slug>`.
An Enter that confirms an input method's candidate never sends, a held Enter sends once, and Ctrl
or Cmd with Enter sends like Enter.

A draft belongs to the topic it was typed in, and **ae** has its own: selecting another topic
shows that one's draft and keeps the focus, and a reload keeps them all. While an attempt is open
or an image is being saved, the composer stays on that draft and its chip. A receipt that stays
over another topic's draft names its own first, `#<slug> ·`. A draft whose topic was renamed or
removed, or closed after you began it, moves below the **ae** draft, and a note there says so.

A paste (Cmd+V or Ctrl+V) of a clipboard image into the draft works like `^V` in the TUI chat
([chat](chat.md), "Input"). A paste that carries an image is the image, also when it carries
text as well; a paste without an image is an ordinary text paste. The page posts the image to
`POST /api/paste`, and ae web saves it with the TUI chat's own store: a PNG of at most 20 MiB,
mode 0600, under the orchestrator session's `messages/`. The draft then shows `[Image #N]` at
the caret, with a space where needed; N counts on from the highest image the draft holds. Only
the label the page put in is an image: a `[Image #N]` typed by hand stays text. The label is one
unit: Backspace at its end or Delete at its start erases it whole, Left and Right pass it, and a
caret put inside it moves after it. A send carries `[Image #N: "/abs/path"]`, so the seat reads
the absolute path, and the chat shows the label `[Image #N]` only.

**Attach image** (a paperclip) opens a file picker for PNG, JPEG, GIF and WebP images, several at a
time. Image files dropped on the composer go the same way; while files are dragged over it, the bar
shows a dashed accent border. A PNG goes up as it is. The page draws a JPEG, a GIF (its first
frame) or a WebP on a canvas and sends that PNG, so the 20 MiB limit applies to the PNG that is
sent. Each image gets its own label at the caret, in the order given, and the draft gets the focus
back. Any other file is refused with `<name> is not a PNG, JPEG, GIF or WebP image`. An image the
browser cannot read gives `<name> could not be read as an image`, and one over the limit
`<name> is over 20 MiB as a PNG`. A refused file does not stop the images after it. A file dropped
anywhere else on the page does nothing, and dragged text still drops into the draft as text. While
a send is open, while no orchestrator route is known and while an image is being saved, the button
is disabled and a drop does nothing.

An image erased from the draft before a send is removed at once (`POST /api/paste/drop`, which
removes only an image this listener saved and still remembers, the last 256); a sent one stays,
and so does one the listener no longer remembers. Another edit that breaks a label leaves its
rest as plain text and removes the image, and an undo brings back the text only. A draft holds
at most 32 images. A paste that is not a PNG, is over 20 MiB or would be the 33rd image shows
its reason (`clipboard image is not a PNG`, `clipboard image over 20 MiB`,
`draft already holds 32 attachments`), and the draft stays as it was. A paste is never
converted: a clipboard image that is not a PNG is refused. A pick or drop that would be the 33rd
image shows `draft already holds 32 attachments`, and no image after it goes in. One image is
saved at a time, and **Send** waits for it.

- Every request has a deadline: a state poll 5 s, a paste 60 s, every other request 8 s. A send
  with no answer in time is posted once more with the same body, and only then does the page say
  `no receipt yet: it may still land` and offer **Check again**.
- Every draft gets one draft id from `GET /api/nonce`. The page posts the text, the draft id and
  the route it shows (`POST /api/send`) and repeats that same post until it gets a receipt, so a
  lost answer or a restarted listener never sends the draft twice. While the server answers that
  the draft waits, the page keeps asking. When no answer at all comes in about two minutes, or ae
  web is not reachable, **Check again** posts the same body once more; the draft cannot change
  until an answer settles it. A `503` refuses a draft before the listener accepts it, so nothing
  was queued, claimed or typed, and it names its cause in `why` (`error` stays `busy, retry`):
  `ae web is switching to a new version`, `ae web is overloaded` (the acceptor's queue was full),
  `50 messages wait`, `1 MiB of messages wait`, `512 drafts and kept answers fill ae web, wait for room` or
  `an earlier message to <seat> waits and ae cannot read <seat>, withdraw it first`. The page
  shows the cause while it retries. If about two minutes of answers were `503` and every post of
  that draft id so far was a `503`, it ends with `not sent: <why>; nothing was typed; Send again
  sends it now` and the button reads **Send again**: the next press sends the same body and draft
  id, so the draft still goes at most once. If any post of that draft id drew a receipt, a `202`,
  another status or no answer at all (the network, a timeout), the draft may have been accepted:
  the page says `no receipt yet: it may still land` and keeps **Check again**.
- The receipt names the request id and one outcome: `sent`, `refused` with the console's words,
  or `unknown: may have landed, not resent` when input may have reached the seat. A sent or
  unknown draft leaves the composer; a refused one stays to be edited and sent as a new draft.
  The first key you press in the draft after a send clears a `Delivered` receipt or a waiting
  line; a refused or unknown receipt and an error line stay.
- The route is the orchestrator session, its lead pair and each seat's launch, signed with the
  listener's key. A draft is carried only to the route it was written against: when the role or
  the pair changed, the answer is `the orchestrator changed, reload` and nothing is sent.
- A draft id is good for 24 hours. An older one, or one from a stopped listener that never sent it,
  answers `expired draft id: send it as a new message`.
- A draft whose seat is not ready waits in the listener's memory, in post order per seat, as the
  owner chat's lines do ([waiting lines](chat.md#waiting-lines)). The answer while it waits is
  `202` with `state`, `id` (its request id) and `words`, and the page shows the words:
  - `queued (<n> ahead, waiting: <why>)`: nothing was typed for this attempt yet; after a
    confirmed Retry, the earlier paste may still have landed. `<why>` is what holds the seat
    (`busy`, `draft`, `prompt`, `held`, `cap-full`, to which the page adds `: ten lines have no
    answer`, and the other words of
    [A chat line stays queued or paused](troubleshooting.md#a-chat-line-stays-queued-or-paused)),
    `ready` before the first look, or `paused` behind a paused draft. For `draft`, the row
    asks you to check the pane and send or clear the unsent text. A `held` row adds
    ` · held at <session>:<window>` (`queued (0 ahead, waiting: held) · held at work:0`) when the
    session's writer lease is the lock held and its holder left a record that reads: a session
    name and a window number of at most 5 digits, never any other text. Only the
    writer lease's own refusal names it. A held admission alone, a record that does not read and
    the record that a free lease keeps from a holder that is gone leave the row bare, and the
    next attempt's outcome replaces any name.
  - `sending…`: this draft is being delivered now.
  - `Pasted, but ae could not verify the whole draft. ae pressed no Enter. Check the pane before retrying.`
    Inspect the pane. Choose Withdraw to release the queue. ae never repeats this paste automatically.
  - `paused: the message before may have landed (unknown|uncertain) — check <seat>; Withdraw or
    Retry`: its outcome is not proven, so it and every draft behind it wait for you.

  A waiting draft is tried again each time its seat reads ready: one empty, idle input box, never
  a press of Enter on text the box already holds. At most 50 drafts or 1 MiB wait in one listener,
  and with the answers it keeps for drafts that left without a claim at most 512; past that a
  send answers `busy, retry` with the cap in `why`, and the page retries it. A draft that waits 30 minutes,
  or whose seat changed state under delivery 20 times, is refused with those words, and so is
  every draft behind it (`not sent: an earlier message to <seat> failed`). A seat replaced,
  retired or relaunched before the draft reached it refuses it with
  `<seat> changed while waiting (<what>)`. A seat whose input box ae cannot read gets one attempt
  per draft, as before, and never waits: while a draft to it waits, a send to it answers
  `busy, retry`. A seat that cannot be found at the post refuses the draft at once, with no id.
- **Withdraw** (`POST /api/withdraw` with `{"nonce":"<draft id>"}`) takes back a queued or paused
  draft. The receipt is `refused` `withdrawn` when no attempt typed it, or `unknown`
  `withdrawn: it may have landed, not resent` when an earlier attempt may have typed it. A
  draft being delivered answers `being delivered now`. Every later post of that draft id
  answers the same receipt, and so does a later Withdraw or Retry of a draft that no longer
  waits.
- **Retry** (`POST /api/retry` with `{"nonce":"<draft id>","step":"ask"}`) asks first:
  `retry may paste a second copy if the first landed`. **Confirm** (`"step":"confirm"`) queues the
  draft again at its seat's head with the same request id; **Keep** (`"step":"keep"`) leaves it
  paused. A draft whose ask row exists but whose submit is not confirmed (`uncertain`) refuses a
  retry: if it did not arrive, send it again as a new message. Only a retry you confirm can paste
  twice; ae never does on its own. A retried draft that ends without `sent` is `unknown` and
  says `<what happened>: it may have landed, not resent`.
- Right before the first input, the send worker writes a claim for the draft id under
  `<state root>/web/claims/` (mode 0600, synced to disk) and settles it with the outcome
  afterwards. A draft that only waited has no claim. A claim without an outcome is never carried
  again by another listener: its retry answers unknown. When no claim can be written, nothing is
  sent and the next retry answers `refused` with the reason. Claims older than 7 days are
  removed.
- **Kept lines.** Before the listener answers that it accepted a draft, it writes the posted body
  to `<state root>/web/lines/<sha256 of the draft id>` (mode 0600, synced to disk). If it cannot,
  or if 512 records are kept already, it refuses the post with `not sent: ae web could not keep
  this line: <why>` and the text stays in the box. The record goes when the line is proven sent and
  on **Withdraw** or **Clear**. A record that can be read also goes after 7 days, and a damaged one
  stays until **Clear**. Known limit: a record that someone edits by hand while its line waits
  shows the edited text beside the controls of the queued one, and it goes when that one is sent.
  `GET /api/lines` lists the records, and the page shows them above the
  composer, each with its time and one of: the waiting words (with **Withdraw**, and **Retry** for
  a paused line); `queued, never sent`, only when no claim was ever written; `may already have been
  sent`; `not sent: <why>`; or `this kept line cannot be read`. `POST /api/clear` with
  `{"line":"<name>"}` removes a record that does not wait (`409` while it waits). Nothing is sent
  again by itself.
- A listener that stops sends no waiting draft later. The next listener answers `expired draft id:
  send it as a new message`, or `unknown` for a draft that had a claim, and the kept line says
  what is true of it.
- An installed `ae web` follows a change of the command link. When the link changes to another
  core and automatic upgrades are on, it replaces itself with that core on the same port once no
  draft is queued, paused or carrying. While a draft waits for its seat or is paused, the listener
  keeps serving and admitting sends, checks again every few seconds and does not replace itself,
  so withdraw or retry a paused draft to let the switch go on. With nothing queued or paused it
  turns sends away (`busy, retry`, `ae web is switching to a new version`) from that moment: while
  a sole carry in flight, which ends in seconds, finishes (a carry that ends paused makes it give
  up and admit sends again at once), and then through the replacement itself, until the new
  process serves or a failed replacement reopens admission. A different version that
  the link already named when the listener started is never followed. The new core has a new
  key, so it prints a new link, and a draft that was sent is answered from its claim. An open tab
  stays signed in ([Kept sign-ins](#kept-sign-ins)); an open walk says
  `The orchestrator changed since this opened`, because the key signs the routes. A failed
  switch is printed once per version
  (`ae web: cannot follow version <v>: <why>; still serving <old>`) and the old core keeps serving.

## Owner lines from the desk

Two more lines go to the orchestrator's main seat through the same send path, the same draft id and
the same admission as the composer, so the cap of ten open asks not yet accepted holds and a line past
it waits `cap-full`.

- **Answer a decision.** A DECIDE item is answered on the card of each topic it tags, or in the
  **ae** row's panel when it tags none. Each decision shows its board links (up to three).
  Web links open in a new tab. Absolute paths appear as text. The page sends one chat line,
  `D<n> <answer>`. For example, item `D67` and answer `1` send `D67 1`.
  - A text `Provider? 1) Stripe 2) Wait (recommend 2) #slug` offers the options as one choice. The options
    are numbered `1)` to at most `9)` in order, each at the start of a word, and `(recommend N)` or
    `(Empfehlung N)` may follow the last one. Trailing `#slug` words belong to no option. The
    answer is the chosen number. Each option is a button: one click on it sends it, and the
    recommended one is filled. There is no second step.
    The receipt and the matching chat line show the option in words, such as `D67: Stripe`.
    The chat shows the sent line `D67 1` again when the board no longer proves the choice,
    for example after a later choice on that item or after the orchestrator changes or removes it.
  - Any other text takes a typed answer of 1 to 120 Unicode scalar values, with no control
    character, line break or paragraph break, and no space at either end (the page trims it as
    Rust's `str::trim` does). Enter or **Answer** sends it; **Answer** stays off while nothing
    valid is typed.
  - `GET /api/state` names each item's `choices` (`null` for a typed answer); it carries no reserved field.
  - **Talk it over** sends a question or objection instead, as the ordinary chat line
    `#<slug> D<n>: <text>` (without `#<slug> ` there), with no decision proof.
    It does not answer the item.
- **Answered decisions.** A decision for which the journal proves a choice shows `Answered: 2)
  Wait` in place of its options. A post with its bind gets `409 D1 is answered: 2) Wait. Type D1
  <other number> to change it.`, the words of the Telegram bridge, and a post while another answer
  for it waits gets `409 D1 has a waiting answer: withdraw it first`. `D1 <n>` typed in the
  composer goes as that bare line, which changes the answer. An answer the orchestrator did not get,
  one pasted and held or discarded, still needs you: the card says so and the decision counts.
- **No orchestrator to send to.** Without a route to a proven orchestrator, the options, **Talk it
  over**, the talk line's **Send** and a card's **Close with one line** are off, and they say the
  composer's words, `No orchestrator to send to`. An open attempt keeps **Check again**.
- **Ask for a new topic.** The box at the top of the **ae** row's panel takes a title of 1 to
  80 scalar values and suggests a slug: umlauts folded, lowercase, every other run of characters one
  hyphen, at most 48 characters. **Edit slug** turns the slug into a field of its own, and it stays
  one. The line is `#<slug> new <title>`, shown before it is sent; Enter or **Ask** sends it. A slug
  that does not fit `[a-z0-9][a-z0-9-]*` or that is a topic already cannot be sent. After a receipt
  the page shows `asked for #<slug>` until the orchestrator has filed that topic (a row with a
  title, a state or a review; the bare row that the open ask itself makes does not count), or for 10
  minutes at most.
- **One action sends.** One click or Enter asks for a draft id and posts at once; there is no
  countdown and no Undo. A mis-click sends too: **Talk it over** or the orchestrator pane corrects
  it. The press is checked against the board as the page holds it (the decision with that text,
  the option offered, a route, a new topic's slug that has no row) and keeps the route it was made
  against; it never retargets. From the press until a receipt or a refusal the line's controls are
  off and a second press does nothing, so one press is one draft. The line's status shows
  `sending`, then the server's waiting words (`queued (<n> ahead, waiting: <why>)`, `sending…` or
  `paused: …`) or `busy, retrying`, then the receipt or the refusal verbatim. A queued or paused
  line shows **Withdraw**, and a paused one also **Retry**, as for the composer.
- **Keys in a line.** In the answer, talk, new-topic and closing-reason lines Enter sends. These
  lines hold one line only, so Alt+Enter and Shift+Enter do nothing there, and the browser never
  submits a line on its own.
- **Proof against the board.** The state names each decision with a `bind`, an HMAC under the
  listener's key over the item and its stored text. The post carries `decide:{item,bind}` and the
  line must be exactly `<item> <answer>`. The server refuses with `409 the decision changed,
  reload` and claims nothing when the board no longer holds the item with that text. The send
  worker proves it again beside the route, so a board replaced while the draft waited settles as
  changed and nothing reaches the seat. Both are point-in-time proofs: the board can still change
  between the last proof and the seat reading the line. A card whose text differs from the
  board's shows its text with its controls off until the next refresh. When the board changes while
  an answer is on its way, the new text shows no status of the old answer. An answer whose draft id
  arrives after the change is not posted. Each answer that was posted warns, on the new text, that
  an earlier answer may have reached the orchestrator, until the server refuses that answer; a
  refusal of one answer never ends another's warning.
- **Check again.** A lost receipt keeps the body and the draft id. **Check again** posts the same
  body once more and the claim answers with the outcome that landed.

The orchestrator charter now teaches these lines; that change waited for the owner's decision D20.
A web `sent` receipt confirms delivery to the orchestrator. The orchestrator removes a DECIDE item
only when its relay reports sent. On not-delivered or uncertain, it keeps the item, reports the
outcome, and does not resend automatically. An older charter may still read the lines as plain chat.

## Security

- The listener binds `127.0.0.1` alone and answers only the `Host` values `127.0.0.1:<port>`,
  `localhost:<port>` and `[::1]:<port>` (anything else: `421`). Each `POST` must carry the matching
  `Origin` (`403`). Every `/api/` route but the code exchange needs the session secret as a bearer
  header (`401`); no cookie exists, so another site's page cannot ride on a session. The file route
  `GET /file/<path>` needs no session; [Links](#links) says what it serves.
- The app's socket ([A link from the app](#a-link-from-the-app)) takes an ask from whoever may
  connect to it: your user and the superuser. Any such process can make `ae web` open a signed-in
  tab in your browser on macOS, or print a fresh link in its own terminal, which is the fallback
  on Linux. The answer is `opened`, `refused` or `quiet` and nothing else, so the socket gives the
  asker nothing to sign in with. A printed link is only as private as the terminal that runs
  `ae web`: a process that can read that terminal, as a tmux client can read a pane, reads the
  link. An `ae web` that the app started prints no link, so its tmux pane holds none.
- The page keeps five things in the browser. The session secret is in the tab's `sessionStorage`,
  as above. A composer draft that `ae web` does not hold, or an attempt with no answer, is there
  too, under `ae-web-draft`, until the listener has it or the tab closes. The listener keeps a line
  it accepted and has not proven sent on disk, readable by you only
  ([Sending](#sending)). The column widths you set ([Column widths](#column-widths)) are in `localStorage` under
  `ae-web-left-width` and `ae-web-right-width`, whole pixels in decimal digits and nothing else.
  The page reads them as untrusted: another value counts as none, one outside a column's limits
  shows as the nearer limit, and loading the page never rewrites them. The pins are in
  `localStorage` under the key `ae-web-pins`: a JSON list of topic slugs
  and nothing else, no chat, card or memo text. The browser keeps it for this profile and this
  address (host and port), also after `ae web` stops, so a later page served at the same address
  can read it, and a slug can give away what a topic is about. Clearing the site's data in the
  browser removes it. The page reads the list as untrusted: it takes only valid slugs, each once,
  at most 32. When the browser refuses to store the list, the pins live in that page only until
  it is reloaded, and the page stops reading and writing the stored list. What you have seen is in
  `localStorage` under the key `ae-web-seen`: a starting time, the time for **ae**, and for
  at most 200 topics the slug and the time of the newest turn when you last had that topic open.
  The browser stores no text there. An older entry without a time for **ae** keeps the topic
  marks. Then **ae** starts without a line. If the entry is missing or broken, nothing is unread.
- The kept sign-ins ([Kept sign-ins](#kept-sign-ins)) have these limits:
  - Another process of this machine that binds the port while `ae web` is down receives the session
    secret of an open tab that polls, and it can use that secret against the next `ae web` for up to
    12 idle hours. `ae web --sign-out` ends that.
  - When `web` is a link, `ae web` takes `<state root>/web/lock` through it: in the directory the link
    leads to, whoever owns it, it creates an empty `lock` when there is none, and it locks a regular
    `lock` that is there in place and leaves its bytes alone. The link, that
    directory and its path are trusted as before, for compatibility with the older core: whoever may
    write them can hold that lock or remove it. The risk is inherited, not new. `ae web` reads and
    writes no session record there, and `--sign-out` takes no lock there.
  - The path of the state root and its ancestors are trusted, as they are for all of ae. Whoever may
    write one of them can delete, rename or roll back `web`, also past a `--sign-out`, and the group
    of a group-writable state root is trusted the same way. `ae web` proves that the path names the
    directory it opened before and after each step, and it does not judge the ancestors.
  - "Owner" is the user that owns the state root. An `ae web` that another user runs, root with
    `sudo` included, therefore judges the files of the state root's owner, not its own.
  - Access control lists are not checked. A restored backup of `web` signs in the sessions it holds
    until their 12 idle hours end.
  - A running listener counts idle time on its monotonic clock, which does not count the time the
    machine sleeps, and a restart counts on the wall clock. A wall clock set forward ends kept
    sessions earlier. One set back, or a sleep before a write, extends them by that time. A record
    from the future is dropped.
- Agent text is never markup in the page: [Formatting](#formatting) names the closed subset, and
  the page makes no HTML from a string.
- Every answer carries `Cache-Control: no-store`, a content security policy without inline script
  or style, `nosniff`, `no-referrer` and same-origin opener and resource policies, and closes its
  connection. The one exception: an HTML file of the file route has no content security policy, so
  its scripts run in this origin. They have no session secret, so `/api/` refuses them, but they can
  read other files that the chat links.
- A request must arrive whole within 10 s and an answer must leave whole within 10 s; a slow
  client costs one of four readers for that long, and a full queue of 16 answers `503`.
- The listener reads only a target that is `/` followed by visible ASCII. That is close to
  [origin-form](https://www.rfc-editor.org/rfc/rfc9112#section-3.2.1), but a raw `#` passes. An
  absolute-form target such as `GET http://127.0.0.1:7480/ HTTP/1.1` gets `400`: a deliberate
  deviation from [RFC 9112 §3.2.2](https://www.rfc-editor.org/rfc/rfc9112#section-3.2.2), which
  asks a server to accept it, because no browser sends absolute-form to an origin. A `GET` whose
  `Content-Length` is positive gets `400`, or `413` when the length is over the 64 KiB body limit.
  Only `POST /api/paste` takes a body up to 20 MiB, and the listener reads such a body only after
  its `Host`, `Origin` and bearer passed.
- The page's icon is `/assets/icon.svg`, a static image served like the other files, so the
  browser asks for no `/favicon.ico` and logs no error for it. A `data:` icon would break the
  content security policy (`img-src 'self'`). Every form field has a name.
- The page's three library files (Preact 11.2.0, its hooks and htm 3.1.1) are vendored and pinned
  by SHA-256 in `src/l5_ui/web/assets/VENDOR.md`; there is no build step. Their licence texts
  (MIT for Preact, Apache-2.0 for htm) are served unchanged at `/assets/licenses.txt`, which needs
  no session.

## Browser smoke

The gate has no JavaScript engine, so it proves the wire and pins the page's sources, but it
never runs the page. `just web-smoke` does, on demand: it is a required receipt at a web freeze
and before each web release, and it is never part of `just test`, `just test-affected`, the Mac
subset, mutants or CI. The test (`tests/it/deliver/web_smoke.rs`) is `#[ignore]`d and runs only
when `AE_WEB_SMOKE=1`, which only the recipe sets.

A normal run continues after a failed stage. The log lists all failed stages at the end.
A stage that cannot run because its page or listener is gone also counts as a failure.
Any failure makes the command fail. A planted run stops at its first failure.

- The run starts one listener on `127.0.0.1` over a scratch state root whose orchestrator is the
  delivery tests' fake TUI, and one headless Chrome with a scratch profile and home. Chrome is the
  absolute path in `AE_WEB_SMOKE_CHROME`, else `/usr/bin/google-chrome` on Linux and
  `/Applications/Google Chrome.app/Contents/MacOS/Google Chrome` on macOS; the recipe never looks
  it up through `PATH`.
- It drives one tab over the DevTools protocol. Every click is a real pointer press and release
  at the control's centre, after a hit test proves the press lands on that control.
- Four cells, each a fresh load: 1440x900 light, 360x740 light, 360x740 dark and 1440x900 dark.
  Each cell checks that
  the modules load under the strict CSP header with no exception, console error, dialog or CSP
  violation (`modules`); that a topic titled `<img src=x onerror=alert(1)> & </p>` shows that
  literal text and the page holds no `img` and no inline script (`hostile-literal`); the scheme's
  page background (`theme`); and no horizontal scroll with the draft box inside the viewport
  (`fits`).
- A wide cell types a draft under All, clicks a topic row and checks that the card opens with that
  topic's own draft while All keeps the typed text (`draft-kept`), and that the composer keeps the
  focus (`focus-kept`). A narrow cell takes the same way through Overview, the topic and back to
  Chat (`draft-kept`).
- Every cell checks the Revisit line: the oldest quiet topic shows, Next cycles through the
  fixture's three quiet topics and wraps (`revisit`), and on a narrow screen the walk dialog fits
  the viewport with the focus on Keep (`walk-fits`).
- The 1440x900 dark cell selects **ae**, clicks Send and waits for the `Delivered` receipt with
  its request id in its tooltip;
  the fake TUI must have received the draft once (`sent`). It then walks the three quiet topics,
  each verdict reaching the fake TUI once as the exact line (`walk-keep`, `walk-ask`,
  `walk-close`), and runs the edge cases against a held send endpoint: no dismissal while a
  carry is open, an unknown receipt advancing, a cap refusal with Try again (`walk-dismissal`,
  `walk-cap`), the card's close button for ineligible topics (`walk-card`) and the reason's
  bounds, 200 accepted and 201, blank, line break and pasted line break refused (`walk-reason`).
- The same cell then checks three guards in one page (`guard-skip`, `guard-selection`,
  `guard-route`): a step without a receipt keeps **Check again** and its draft id when its topic
  leaves Quiet, so Skip, Escape and a click outside do nothing; the Revisit line keeps its topic
  when another one leaves and returns; and a changed orchestrator route stops new sends while the
  open attempt checks its receipt with its first body. The checks replace only the replies of
  `/api/send` and the route id of `/api/state`.
- After the four cells, one signed-out stage runs in the same tab. Each load is a full document
  load, and the page's own requests are counted by a script that runs first in each new document
  and counts the fetches the page makes to `/api/state` (the browser's resource timing does not
  list a refused fetch). A tab that
  holds a dead session secret asks `/api/state` once, shows the refusal and clears the secret, and
  then asks nothing for 12 s although three `visibilitychange` events wake it
  (`signed-out-quiet`). A tab with no session asks once, and one with a refused code asks nothing
  (`signed-out-bare`, `signed-out-code`). The three loads made the listener print exactly one
  fresh link (`signed-out-links`). That link's code, set in the halted tab's address bar as a
  fragment move, signs the tab in without a reload and brings the poll back
  (`signed-out-resume`).
- After the signed-out stage, a compose cell runs the owner lines on a second scratch listener, on
  the two phone sizes and then in 1440x900 dark (`s3a-*` checks): touch targets of at least 44 px
  and 16 px inputs, the line and slug rules against the same cases as the server, one press that
  sends once, a card that is behind the board, a board and a route that change while an answer is
  on its way to the listener, a lost receipt and Check again, the chip of a new topic and a cap
  refusal. While the
  new topic waits, the rows its open ask adds appear without moving its form or **Check again**.
- After the compose cell, the topic selection cases run on listeners of their own in 1440x900
  dark (`t1-*` and `tab-focus-kept`): which topics have a row, the chat each one shows, a row
  press that keeps the draft and its focus, choices with and without a recommendation, a legacy `#reserved`
  marker hidden from the text with live controls, an answer by one click on the recommended option beside a discussion, a
  board that changes under a choice,
  and tagged, untagged and verdict-like drafts as the fake TUI receives them.
- After the selection cases, the lifecycle cases run on a listener of their own, in 1440x900 dark
  and 360x740 dark (`t2-*`): the mouse wheel over the panel, the selected row in view and a
  scrolled panel left alone, unread counts across a new conversation, pins across a reload and
  another tab's write, a closed topic's row, and a damaged or hostile stored pin list.
- The side panel cases run on a listener of their own (`t4-*`): the groups (also under open
  asks and after one closes), their order and the fold, newest activity first, a long hostile title
  in two lines, the need colour and its contrast in both schemes, a topic opened from the folded
  group, the columns at 1440, 1000 and 760 px, and the three views at 360x740. The `t4c-*` cases
  end them: the selected topic that closes shows **ae**, and the one whose last wait ends stays
  selected in the folded group.
- The Topics accessibility cases follow (`t5-*`). They check the landmark and named
  lists in Chrome's accessibility tree, the fold and current row, and keyboard navigation and
  activation. They check focus when a row moves or leaves and when the draft has focus.
- The desktop polish cases finish the run on a listener of their own (`p1-*`): the chat's newest
  turn across a resize and a view switch, the opened last group in view, **All topics** in the
  panel's order with the one closed topic the panel leaves out, earlier records as fields, the
  card's provenance once, a name on every form field, and the send controls off without a proven
  orchestrator. Every cell's console check counts a `/favicon.ico` error like any other, and each
  wide cell checks the page's icon (`favicon`).
- The layout fit cases follow on a listener of their own (`p7-*`). At 360 and 759 px the three
  views stay as they were, the narrow composer bar keeps 12 px at each side and the chip is
  44 px high. At 3176, 1440 and 1920 px dark and 3176 and 1440 px light, the three columns fill the
  window, the agent's bubble shares both edges with the composer bar and the owner's its right
  edge, and under a long draft a 16-character tag shows whole with its **×** inside the chip. The
  chip has the draft's font and sits under the draft at the left, **Send** sits under the draft
  at the right, and no hint line shows at any width.
- The chat cases follow on a listener of their own (`pa-*`), with a journal ask, answer and said
  line, a two-turn topic and a long owner and agent turn. The words a kind already says and the
  selected topic's leading tag with its colon stay in the page but are not shown, so the turn
  starts with its first word, a leading tag under **ae** is dim on
  an agent's turn, and times read `20:15` and `00:14` under a 12-hour locale. At 1920 px a line
  holds 80 to 125 characters and the owner's bubble is at most 812 px wide. At 1588 x 671 the
  owner's bubble sits at the bar's right edge beside its label, the agent's keeps both edges and
  the topic's last turn ends at most 24 px above the composer. At 759 px the owner's bubble keeps
  its width. A topic without a turn names the newest-turn limit.
- The owner feedback cases follow (`p2-*`): the default side columns with one top edge that reach
  the window's edges, the chat between them, no header row, the standing line in view with `ae
  <version>`, Enter and the new-line keys in the composer, which names no keys, and in every
  one-line field, one press that sends once, and the composer bar with its chip and **Send** under
  the draft, its focus ring and growth.
- The file link cases follow on a listener of their own (`p5-*`): a chat turn with a file path, a
  web address and hostile markup shows two links and literal text (`p5-chat-file-link`), a click
  on the file link opens the report in a new tab that runs its own script and has no opener and
  no session (`p5-report-new-tab`), and of three closed topics the side panel shows only the
  pinned one and the waited-on one, while **All topics** lists all three (`p5-closed-topics`).
- The list and frame cases follow on a listener of their own (`pc-*`). At 1588 x 671 the
  **ae** row's panel shows the new-topic line, then two decisions, the first at most 140 px below the panel's top,
  then the Revisit line. A tagged decision shows its question or its text without the trailing
  tag, and its topic link is compact on a desktop and 44 px high on a phone. The search box lines
  up with the new-topic line, and an empty preview takes no room. The scroll bars are thin, and a disabled Send, Ask and
  Answer have no fill and muted text at 4.5:1. The title and the
  count of a Needs-you row with one decision share one line, with the count in the need colour at
  rest and in the text colour when hovered or selected. When the event log proves since when the
  decision waits, the row has a second line with that time.
- The plain label cases follow on a listener of their own (`pe-*`). At 1588 x 671 the side
  panel starts with the **ae** row, which is selected and shows the whole chat, then the
  **Topics** heading above the groups. The rows below the heading keep their size and sit at most
  40 px lower than without it, and the **ae** row does not move. The standing line says nothing
  about the orchestrator while a send can work, and
  a sent message shows **Delivered** with its request id only in the tooltip. A stopped and an
  absent orchestrator each show one `Cannot send:` sentence. At 360x740 the three views stay.
- The composer cases follow on a listener of their own (`pd-*`), with a 24-character tag
  and one agent turn. At 1588 x 671 and 1440 x 900 px dark and light and at 760 px, the empty
  composer is at most 100 px high: the draft is one line over the bar's full width, and under it
  the chip at the left and **Send** at the right share one centre. The bar keeps the agent turn's
  edges, and no hint line shows. At 760 px the tag and an enabled **Send** share that row. At 759
  and 360 px the draft takes the first row and the chip and **Send** the row under it, the field
  keeps its one-line minimum and its padding, the placeholder names the route, and no hint line
  shows. A three-line draft grows the field with the row under it kept in the bar, and a resize from 759 to 760 px and back
  keeps the one field, its draft, caret and focus.
- The restyle cases follow on a listener of their own (`rs-*`), at 1588 x 671 dark and light.
  The side columns have the rail colour and the chat and composer the reading colour, with no
  column border; the selected row has the selection tint and no left bar. The side column, the
  **All topics** panel and the draft use at most six font sizes, among them 12.5, 14 and 15 px;
  the group heads are in sentence case without letter spacing, and counts use tabular numbers.
  Each named colour pair reaches 4.5:1 for text and 3:1 for edges, focus and the moving dot, and
  so do the sampled labels, links, placeholders and disabled controls. Buttons and links show one
  2 px focus ring without a halo, the search field and the draft's bar a 1 px ring with a 3 px
  halo, and every ring reaches 3:1. The empty composer is at most 100 px high. A hovered
  **All topics** row has the soft fill and its time keeps 4.5:1.
- The chat restyle cases follow on a listener of their own (`rs-r2-*`), at 1588 x 671 dark and
  light, with a two-day transcript, a journal system line and a waiting decision. An agent's and
  a system turn have no border, shadow or fill of their own, and your own turn keeps its tinted
  10 px box at the bar's right edge. Each day label sits between two 1 px rules, and a waiting
  decision has the need tint with a 2 px mark. The empty composer is at most 100 px high with a
  1 px edge and a 10 px radius. The agent's text, its name, the draft and the chip's name start
  13 px in from the bar's edge, and the chip and **Send** have a 6 px radius with 14 px text on
  **Send**. A real send leaves a `Delivered` receipt, and a draft over the size limit a terminal
  error. Both receipts are 12.5 px lines without a bar, muted and in the need colour.
- The card restyle cases follow on a listener of their own (`rs-r3-*`), at 1588 x 671 dark and
  light, with two quiet topics, two option decisions and a text decision. The card's title is
  17 px, its field headings and the **Earlier records** count 12.5 px in sentence case, **Pin**
  is muted and borderless and has the link colour once pressed, the disclosure is a CSS chevron,
  and **Close with one line** has the soft fill and a 6 px radius. A question is 15 px without a
  bar, an option has a 1 px edge and a clear fill, the recommended one the accent fill, both
  14 px with a 6 px radius, and **Talk it over** is a 12.5 px link. A 1 px rule parts two
  decisions, a decision line in **All** is 14 px without a bar, and the blocked card's note is a
  12.5 px muted line. The Revisit line has no box, border or fill. The walk dialog has the rail
  colour, a 12 px radius and a 3 px step bar; its reason field has the field colour, 15 px text
  and a 1 px focus ring with a 3 px halo. At 360 and 759 px the selected view button has a 2 px
  stripe in the link colour, and the decision targets stay 44 px high with a 16 px answer field.
- The Markdown cases go on to the colour schemes (`webtheme-*`), at 1440 x 900 on a light and on a
  dark system: a fresh store shows **Auto** with no colour selector. The test then sets the root
  element's `data-scheme` itself: Light and Dark match Auto's colours on their own system, Darcula
  differs from Dark, and the rendered text of every chat role reaches 4.5:1. A stored
  `ae-web-scheme` value, a scheme's name or not, is gone after a reload while another key stays,
  and the page shows **Auto**. The 360 px **Topics** view has no selector. Screenshots of each
  scheme go to the run's `schemes/` directory.
- The session count cases follow on a listener of their own (`pf-*`), at 1588 x 671 dark with a
  kept 360 px topic panel, each with one fleet object in the state reply. Known counts read
  `Sessions 5 · Agents 28 · Working 9` in one row with the version, no taller than the old
  `Agents 28 · Working 9` line; one session, zero, partial (`+?` on all three) and three-digit
  counts read as the line above says, the fleet text on one line and nothing cut; a missing,
  failed or malformed count reads `Sessions ?`. A double click on the handle then gives the
  default 232 px: known, partial and three-digit counts keep each name on its number's line, the
  version sits below them and nothing is cut.
- The column width cases (`widths-*`) follow on a listener of their own, at 1440 x 900 px unless
  named: the default widths and the handles' roles and values; a press that does not move; mouse
  drags of both handles, a reload, and a double click that forgets one width and keeps the other;
  the arrow keys and Home; a drag that a second finger, another pointer's end, the keys and a
  double click leave alone; the limits at 1600 px; one page resized between 1600 and 1100 px with
  both kept widths at their most; stored values outside the limits or unreadable; kept widths at
  900, 760, 759 and 360 px; and one touch drag. Screenshots go to the run's `widths/` directory.
- Each cell leaves a screenshot, and the run its log, in `.local/web-smoke/<UTC stamp>/`.

`just web-smoke plant` serves `app.mjs` without the topic row's mousedown `preventDefault`, the
guard that keeps the focus in the draft. The recipe passes only when that run fails at
`focus-kept (1440x900 light)` and at no other check. `just web-smoke plant-walk` serves `app.mjs`
with the walk's Keep sending the Ask line and passes only when the run fails at `walk-keep
(1440x900 dark)` and at no other check. `just web-smoke plant-pick` serves `app.mjs` with the
recommended option sending nothing, and passes only when the run fails at `t1-pick-recommended
(1440x900 dark)` and at no other check. `just web-smoke
plant-tab` serves `app.mjs` without the side panel row's mousedown `preventDefault` and passes
only when the run fails at `tab-focus-kept (1440x900 dark)` and at no other check.
