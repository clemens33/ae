# Instance cards

Use a private repository on GitHub.com to see several ae installations in one
Telegram `/board`. Each installation updates the body of one issue. The issue
number identifies that installation. Readers treat the body as data.

## Enrol each installation

1. Create a private repository with issues enabled. Reserve one empty issue per
   installation. Leave the bodies empty. Keep other writers away from these issues.
2. Install the GitHub CLI and sign in to github.com with `gh auth login`.
   Use a login that can read the repository and read and write issues. Check the
   active login with `gh auth status --hostname github.com`. ae runs the configured
   executable with only HOME and a system PATH, from `/`. Use the default stored
   login. Shell tokens and custom configuration directories do not apply.
3. Put both sections below in the global ae config. Choose the same repository
   and ordered list everywhere. Give each installation its own name.
   Restart the enabled Telegram or Teams bridge after setup.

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

## What other readers can see

By default the issue holds the name, revision, UTC time, ae version, awake
hours, number of decisions and number of sessions waiting for you.
With `text = on`, ae also sends short decision IDs and text. It omits text
that trips the secret scan or resembles a link, path or mention. The count
still includes that decision. Check your board before you grant text.
A scan can miss private details. Everyone with repository access can read
the card. GitHub retains issue edit history even after you turn text off.

## Read the list

Either bridge can publish. A shared lock and a saved time admit one turn
per installation every five minutes. Each call to `gh api` has 15 seconds.
A failed turn waits for the next turn. With both bridges stopped, the local
card stays at its last revision. On Telegram, `/board` reads the local cache.
The age measures time since this reader first observed a higher revision.
An old card can reflect a sleeping reader, a stopped bridge or a network gap.
Run `ae doctor` for the local check. Neither command contacts GitHub.

If the active login lacks access, check the account and repository permissions.
For an unreachable service, the reported time marks the first failed turn.
The local `cards/state` records reserved revisions and the cache. To move the
same installation, stop both bridges and preserve its state and permissions.
A higher revision on your own issue stops writes. Check for a second writer.
Keep the state when you edit the roster. A peer keeps its age and highest
revision while its name and issue number stay together in the same repository.
For a new writer name, issue number or repository, reserve a new blank issue.
If the state is damaged, stop both bridges and move the file aside only after
you exclude other writers. Check the issue history and clear your own dedicated
issue before you restart. A fresh state cannot take over a populated issue.
The first revision starts at the UTC second. A backward clock can leave old
peer revisions ahead. Correct the clock before you enrol again.

To stop sharing, set `cards = off` under `[features]`. The setting defaults
to off. Existing issue bodies and their history remain on GitHub.
