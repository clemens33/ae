# Teams bridge

> One daemon per state root connects ae to one Teams channel through a gateway. It is off by default. A human starts it once with `ae teams start`. After that, session launches, the watchdog and `ae upgrade` keep it running from the recorded source.

The commands are in [`ae teams`](commands.md#ae-teams).

## The recorded source

`ae teams start` records the config and the home it ran from in `<ae-home>/teams/source`:

```text
v1<TAB><config><TAB><home><LF>
```

- Each path is absolute UTF-8 of at most 1024 bytes, without a tab, a line feed or another control character. Spaces and other Unicode characters are allowed.
- Only `ae teams start` writes the file. A typed `--config` or `--home` moves it. The global config of the command line never moves it.
- `ae teams stop`, `ae teams status` and `ae teams resolve` use the recorded source. When a typed path differs from it, they refuse and change no file.
- `start`, `stop` and `resolve` resolve the source again after they take the control lock. When another start moved the source while they waited, they act on the moved source. `resolve` then loads its settings from the moved source, and a typed path that matched the old source refuses.
- A source file that is damaged, a link, a directory or larger than 4096 bytes is never followed or repaired. `start`, `stop` and `resolve` refuse with "the bridge source is unreadable", `status` shows the intent as unknown, and nothing starts the bridge automatically. Remove the file by hand, then run `ae teams start`.
- A daemon reads the source again before it publishes its owner record and before each turn. When the source names another config or home, or the intent cannot be read, the daemon exits before any further gateway call. When the intent is off, it exits with 0.

A start writes the source while it holds the owner lock, before it opens the bridge state. The write syncs the file and its directory. If the state cannot be opened, the source stays recorded and the intent stays unchanged. If the intent cannot be written, the source stays recorded and nothing starts. The message says which step failed.

When the owner lock is held and no source is recorded, a start refuses: a bridge may run from paths that nobody recorded. Run `ae teams stop`, then `ae teams start`.

## First activation

A new `[teams]` section with `enabled = true` does not start the bridge by itself. The first start is always the explicit `ae teams start`. Session launches, the watchdog revive and `ae upgrade` do nothing without a recorded source.

## Automatic start, revive and upgrade

- **Session launch.** After the session is up, the launch starts the daemon on its own tmux server when the recorded config is enabled and no daemon owns the state root. It takes the control lock without a wait and does not wait for the daemon's record.
- **Watchdog revive.** Each watchdog runs the same check on the Telegram revive throttle (120 seconds by default). Two revives start one daemon: the first writes `<ae-home>/teams/spawning`, and for 10 seconds a second revive on any server spawns nothing, while the first daemon takes the owner lock.
- **Upgrade.** `ae upgrade` restarts a proven daemon once per state root, after the session sweep, on its recorded server, with the new binary and the recorded source. It does this also when no session was relinked. It does this for the default state root and for every named instance root, also one with no session. A stopped or disabled bridge stays as it is. When the recorded settings do not load, the running daemon stays and the note says why.
- **Restart of the machine.** The stale owner record names a server that is gone, and the lock is free. The first launch starts the daemon again.
- None of these paths releases a halt. Only a human `ae teams start` on a stopped bridge releases Send, Target and Account.
- A lasting refusal (settings that do not load, an intent that cannot be read, an owner lock that cannot be probed, a session that tmux could not start) writes one line to `<ae-home>/teams/alerts`. A line that cannot be appended is tried again on the next tick. A session launch also prints the refusal; a damaged source or a state path that is not a directory shows only there, in `ae teams status` and in `ae doctor`. The file `<ae-home>/teams/revive-told` keeps the told refusals until a proven daemon runs again.
- `AE_NO_AUTOSTART=1` suppresses both the launch start and the revive. Set it in the environment of the tmux server, because the watchdog reads its own environment.

When the worker cannot write its durable state, the daemon exits with one line on its pane. The kernel frees the owner lock, and the next launch or revive starts it again.

## The ask horizon

A daemon carries owner messages that are newer than its start time minus 10 minutes. An older message is disposed as stale, with one notice. After an outage longer than that window, a restarted daemon does not carry older messages: ask again in the channel.

One exception: an inbound root that the bridge held behind an unresolved post routes whatever its age once the post is resolved. The exemption ends for a root that a complete scan no longer lists or that it disposes of.

## Outages

The bridge keeps one connectivity episode across connect failures, timeouts, transport errors and server errors. The episode starts at the first such failure, and it survives a restart of the daemon. A send that could not connect opens it, and so does a send answered with a server error. A send that got no answer after its request may have left (a timeout or a transport error) does not open it: that post stays ambiguous, waits as below, and the next list or profile call shows a real outage.

- While the episode is open, the bridge sends no ordinary post, and the outbound pass waits. Only a successful list or profile call closes the episode. A 401, a refused call or a rate answer does not close it. In outbound-only mode the profile call is the proof.
- When the episode closes after 10 minutes or more, the bridge posts "ae bridge was unreachable from hh:mmZ to hh:mmZ; catching up" before any other post. Times are UTC. A shorter episode owes no post. The post is owed even when no failure fell after the 10 minutes, so it can come without a local row.
- Every ordinary post and every outbound row waits until that post is done. A post the gateway refuses twice as invalid is skipped with one alerts line, and then the rows go. An ambiguous post waits until a scan finds it, or, in outbound-only mode, for one hour, then it goes again under a new nonce. The owner can also settle it by hand with [`ae teams resolve`](commands.md#an-unresolved-post-ae-teams-resolve). A resolution does not lift an open episode or an owed recovery post: the later posts and rows still wait for both.
- The orchestrator seat gets one local row "Teams gateway unreachable since hh:mmZ" at the first failure 10 minutes or more after the start. ae delivers it the way the watchdog tells a seat, never as owner input, and pins the seat's session incarnation. A refusal before any input is tried again, at most three times. When the delivery cannot be proven, alerts say so once. When no seat is proven, alerts say so once and the row waits for the next failure. An episode that closes first never delivers a late row.
- `ae teams status` and `ae doctor` show a `reach` line: `reach: ok (last ok hh:mmZ)`, `reach: unreachable since hh:mmZ (last ok hh:mmZ|never)`, or `reach: unknown`. The last ok time is the last successful worker operation: a list, a profile check or a send. A profile check inside a list or a send is not a separate operation.

## Trip notes

After the release that adds the recorded source, run this once on each machine where the bridge already runs:

```bash
ae teams stop
ae teams start
```

The second command records the source. Without it, launches, the revive and `ae upgrade` leave the bridge alone, and `ae upgrade` prints a note that names these two commands.

To clear a send halt while away, the orchestrator runs `ae teams stop`, then `ae teams start`.
