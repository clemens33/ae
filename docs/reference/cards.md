# Several machines

Send `/board` in Telegram and get one list for all your machines: how many
decisions are open on each one, and how many sessions need you. This is off
until you switch it on.

Use a private repository on GitHub.com to see several ae installations in one
Telegram `/board`. Each installation updates the body of one issue, its instance
card. The issue number identifies that installation. Readers treat the body as data.

## Enrol each installation

1. Create a private repository with issues enabled. Reserve one empty issue per
   installation. Leave the bodies empty. Keep other writers away from these issues.
2. Install the GitHub CLI and sign in to github.com with `gh auth login`.
   Use a login that can read the repository and read and write issues. Check the
   active login with `gh auth status --hostname github.com`. ae runs the configured
   executable with only HOME and a system PATH, from `/`. Use the default stored
   login. Shell tokens and custom configuration directories do not apply.
   On Linux the bridge can lose access to the desktop keyring because it
   clears the session bus address. Check the login from the bridge account.
   Keep cards off if the CLI cannot reach its stored credentials securely.
3. Put both sections below in the global ae config. Choose the same repository
   and ordered list everywhere. Give each installation its own name.
   A running bridge or session watchdog reads the change within five minutes.
   Without either, start a bridge or run `ae watchdog start` for a session.

```ini
[features]
cards = on

[cards]
name = alpha
repo = example/private-board
instances = alpha:12, beta:13
awake = 08:00-20:00
text = off
gh = /usr/bin/gh
```

Use short names with letters, digits, underscores and hyphens. The roster
accepts up to 12 unique names and issue numbers. Give `awake` in UTC. The
window can cross midnight. It describes expected working hours. Publication
continues outside the window. If you omit `gh`, ae looks for
`/opt/homebrew/bin/gh`, then `/usr/bin/gh`. For another installation, give the
absolute path to a trusted executable. Do not select a program from a checkout.

If you edit `repo`, `name` or your own issue number after setup, see
[Changing the identity](#changing-the-identity).

## What other readers can see

By default the issue holds the name, revision, UTC time, ae version, awake
hours, number of decisions and number of sessions waiting for you.
With `text = on`, ae puts the whole card in one code block and includes
decision IDs and text. The block keeps links and mentions literal on GitHub.
ae omits the entire decision text if it trips the secret scan or contains a
backtick, a control character or a directional mark. Each `/` or `~` must
immediately follow a letter, a number or one of `: / . - _ )`.
The count still includes omitted decisions. Check your board before you
enable text.
A scan can miss private details. Everyone with repository access can read
the card. GitHub retains issue edit history even after you turn text off.

## Read the list

Either bridge can publish, and so can the watchdog of any running session. A
machine without a bridge therefore needs a running session whose watchdog runs.
The watchdog runs by default. It does not run after `ae watchdog stop` or with
`watchdog = false`. A shared lock and a saved time admit one turn per
installation every five minutes. Each call to `gh api` has 15 seconds. A failed
turn waits for the next turn.

The watchdog starts each turn as a process of its own. If you stop the session
or upgrade ae, that process finishes its turn. With `AE_NO_AUTOSTART=1` nothing
publishes. Without a running watchdog and without a bridge, the card stays at
its last revision, and the other machines see this one as quiet. `ae doctor`
says whether a watchdog publishes when it finds no running bridge.

On Telegram, `/board` reads the local cache.
The list shows up to three decisions per peer, each with at most 160 characters.
If the text fails the same checks or contains `@` or `://`, ae shows only the ID.
Telegram can still link a domain name or make a hashtag searchable.
Readers still count older cards without a code block and hide their text.
Upgrade all readers before you enable text. Older readers can reject the block.
When you stop sharing text, a higher revision replaces it in each reader's cache.
The age measures time since this reader first observed a higher revision.
An old card can reflect a sleeping reader, a stopped publisher or a network gap.
Run `ae doctor` to check the last confirmed publication of your own card.
It warns before the first confirmation and after 15 minutes without a new one.
Neither command contacts GitHub.

If the active login lacks access, check the account and repository permissions.
For an unreachable service, the reported time marks the first failed turn.
ae keeps the private upload in `cards/input` during the update. If the
publisher dies, the next enabled turn removes that file under the lock.
The local `cards/state` records reserved revisions and the cache. To move the
same installation, stop both bridges and all sessions of ae on it. Preserve its
state and permissions.
A higher revision on your own issue stops writes. Check for a second writer.
Keep the state when you edit the roster. A peer keeps its age and highest
revision while its name and issue number stay together in the same repository.

To stop sharing, set `cards = off` under `[features]`. The setting defaults
to off. Existing issue bodies and their history remain on GitHub.

## Changing the identity

After ae confirms your own card, both bridges check the repository,
installation name and own issue number in `[cards]` against `cards/state`, and
so does the watchdog. If any value differs, card updates pause before ae
contacts GitHub. `ae doctor` and `/board` report the mismatch. Restore the
original values to resume with the saved revision and peer cards. Before the
first confirmation, correct a typo directly in `[cards]`.

For an intended change, set `cards = off` on each installation that changes
identity, and wait four minutes for a turn that still runs. Move its
`cards/state` to a private backup. Reserve a new blank issue for it. Update
`repo`, `name` and `instances` as needed across the group. Then set `cards =
on`.

## Recover the state

If your own issue already holds a card under your name, you may have lost
`cards/state`, or a second machine may use the same name. A fresh state
cannot take over a populated issue.

1. Set `cards = off` and wait four minutes. Check the issue history and rule out
   another writer.
2. Move any damaged `cards/state` aside. Restore your saved state if you have it.
   ae refuses a backup whose revision is older than the card on the issue.
   To start fresh, clear only your own dedicated issue.
3. Set `cards = on`.

The first revision starts at the UTC second. A backward clock can leave old
peer revisions ahead. Correct the clock before you enrol again.

## When a card goes quiet

Each installation watches the previous entry in `instances`. The first watches
the last. A single installation watches nobody. Keep the order identical
everywhere. When the observer sleeps, that watch pauses.

The observer sends one line such as `no new card from beta since 12:00Z`.
The time is when it first saw the latest revision. The machine may still be
running. Three clocks must each reach 30 minutes:

- Time since the observer last saw a higher revision of that card.
- Time since the start of the peer's current awake window in UTC.
- Time with successful turns on the observer. A failed turn, a backward clock
  or a gap longer than 15 minutes restarts this clock.

After an alert, ae sends `new card from beta again` once when a higher revision
arrives with a timestamp within 30 minutes of the observer's clock. A higher
revision outside that range still raises the revision mark. An equal or lower
revision cannot signal a return. Keep both clocks accurate.

Telegram sends to the configured chat when enabled. Otherwise Teams posts to
the configured channel. Teams adds `[ae cards]` so the bridge recognizes its
own posts. Keep the selected bridge running. The watchdog sends no alert. It
keeps an owed line for the selected bridge, which then sends it within about
five minutes. Without a bridge a machine cannot report the quiet machine before
it. Put a machine without a bridge where you need no alert for the machine
before it in `instances`. The machine after it needs a bridge to report this
one. Bridges and watchdog share the pending line in `cards/state`. A failed
turn defers delivery. A fresh card cancels a pending silence alert. ae can
retry a definite refusal. It records the attempt before sending and skips
retries when the result is uncertain. A crash or a lost reply can therefore
cost you a notice.
