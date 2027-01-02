# Events

`~/.ae/sessions/<name>/events.jsonl` is ae's single durable record of what happened. Mutating helpers and ae internals write structured events; inspection helpers (`peek`, `agents`, `requests`, `events-tail`, `watchdog status`) read but don't write. The watchdog reads events to enforce its done-invalidation contract; `requests` derives `pending` (annotated `accepted` by an `accept`), `replied`, `cancelled` and `retired` state from them. Append-only, one JSON object per line.

## Producers and consumers

Single writer, single file, multiple readers. The writer is the ae core, reached through whichever helper link the agent called. Writes are lock-serialized and append-only; readers take no lock, so each one follows [the contract for a read during an append](#reading-while-a-writer-appends).

```mermaid
flowchart LR
    subgraph Writers
        direction TB
        SH[send]
        RLH[relay]
        AKH[ask / review]
        RPH[reply]
        MDH[mark-done]
        MEH[memo]
        SPH[spawn / retire]
        LP1["watchdog<br/>nudge / alert /<br/>throttled / limit /<br/>throttle-cleared / recover"]
        IH[interrupt / focus]
    end
    EE["ae core emit<br/>(JSON escape,<br/>lock + append)"]
    FILE[(events.jsonl)]
    subgraph Readers
        direction TB
        LP2["watchdog<br/>done epoch,<br/>throttle detection"]
        REQ["requests helper"]
        ET["_events pane<br/>events-tail"]
    end

    SH --> EE
    RLH --> EE
    AKH --> EE
    RPH --> EE
    MDH --> EE
    MEH --> EE
    SPH --> EE
    LP1 --> EE
    IH --> EE
    EE --> FILE
    FILE -.tac scan.-> LP2
    FILE -.tac scan.-> REQ
    FILE -.tail -F.-> ET
```

Inspection helpers (`peek`, `agents`, `requests`, `events-tail`, `watchdog status`) read but don't write. Mutating helpers and the watchdog write through the core's single emit choke point.

## Reading while a writer appends

A writer holds `<events.jsonl>.lock` and appends whole LF-terminated lines. A reader takes no lock, so a read can end inside the line being written, also when those bytes already parse as JSON or stop inside a UTF-8 character. **An unterminated last line is not yet written.** `event_text::complete_prefix` is the one cut and `event_text::unterminated` the one test. Cut before parsing: `event_text::reversed`, the `tac` order, keeps a remainder and joins it to the newest complete line.

- **A reader that reports what it finds** reads the complete prefix: `state`, `requests`, the reply and request lookups, `events-tail`, the session views, the usage and task reports and the archive preview. The next read takes the new line.
- **A reader that must prove an absence before something is permitted** treats an unterminated journal as unknown and holds or refuses, unless the complete lines already settle the question: nothing owed at a retire, nothing inbound before an effort restart, a relay claim or request that reads as absent, no owner exchange before a move. The handover preflight holds on every unterminated journal, also behind a recorded request, because each route from it appends.
- **A strict reader whose refusal is the safe answer** keeps it: console admission, stored owner words, relay verification, the auto-trust and dismissal proofs, and the desk check.
- **Under the journal lock** no ae writer can be inside a line, so an unterminated one there is crash residue, and nothing about it changes. The append checks that refuse it still do (close, the relay claim, the auto-trust reservation, send recovery). A plain append still writes at the end of the file and can join the next line onto it. Only the writes that already end a torn line before they add one repair it (the effort episode's end record, the fleet journal's bounded append).
- **Unchanged without the lock:** reply admission still reads the journal as it is, and so does a first `accept` with the asker's journal of another session. Neither treats an unterminated journal as unknown. Their retirement check parses complete lines only, so a `retire` in an unterminated last line does not refuse. The readers that already skipped an unterminated line without turning that into a permission keep doing so (the End, rename and restore session reads, the watchdog's fact readers).
- **A damaged complete line** makes the session's seat states unknown. `list`, `next` and
  `brief` warn once per journal on stderr. The `requests` table warns and uses the other
  records. `ae doctor` gives the first physical line number and the parser's reason.
  Blank lines still count toward line numbers. Other readers keep their own rules.
- **A followed journal** (`events::Cursor`, `events::Held`) stops before the tail.
- **Copies keep bytes.** Archive publication copies the journal as it is. The statistics store counts the unterminated last line of an ended archive, which no writer can finish.

## Schema

Every event has these keys; `target`, `ref`, and `summary` are optional and omitted when empty.

```json
{
  "ts":      "2026-05-19T07:29:45Z",        // ISO 8601 UTC, second precision
  "actor":   "lead",                        // bare name of the emitter (or 'watchdog', 'human')
  "action":  "done",                        // event type — see below
  "target":  "coworker",                    // bare name of the recipient when applicable
  "ref":     "ae-20260519T072100Z-abc123",  // polysemous — see action table
  "summary": "action-specific payload view", // optional; usually flattened and truncated
  "schema_version": 1                        // journal schema, written last; absent reads as v0
}
```

`ref` carries different correlation values depending on `action`:

- `ask` / `review` / `assign` / `reply` — the request id pairing an opening with its reply.
- `memo` — the topic the memo was filed under.
- `recover` — the captured session id (Codex/Gemini/OpenCode UUID).
- Other actions — usually absent.

String values are JSON-escaped: `\"` `\\` `\n` `\t` `\r`, and every control character (C0, DEL, C1) is written as a `\u00XX` escape. Rendering is the core's (`src/l0_base/json.rs`); the flat schema stays cheap for any reader to parse a line at a time.

### Routing-key fields

Messaging events (`send` / `relay` / `ask` / `review` / `reply`) also carry the sender's and recipient's **slot** and **session** when known — the churn-proof routing key that survives a display-name change (see [slot identity](../reference/helpers.md#slot-identity)). A refused `relay` row keeps the full exact text, in the caller only; a claimed relay's text is its `relay-attempt` body file:

```json
{
  "actor_slot":     "main",         // sender's slot: main | worker.<n> | spawned.<n>
  "actor_session":  "my-feature",   // sender's session
  "target_slot":    "worker.0",     // recipient's slot
  "target_session": "my-feature"    // recipient's session
}
```

Each is optional and omitted when empty. Readers that don't understand them ignore them; readers that do (`reply`, `requests`) prefer slot + session over the display name for pairing and delivery.

`ask`, `review` and `reply` also pin each routed end by its session's meta `session_id`: `actor_session_id` and `target_session_id`, written only beside a slot. A reader that knows its own session's id judges a pinned end BY THAT ID, so a request survives `ae rename` and a session that later takes the old name never answers it; against a legacy record the name is all the two share. A present but non-canonical id names nobody (`Identity::Unassociated`) and never falls back to the name. Every request reader takes the two ids through the strict event parser, never a scrape: a wrong type, a duplicate, or any line the schema refuses whose decoded JSON object names either key (escaped or not), is unusable; the older routing members keep their scrape. `reply` finds a pinned asker in the one session recording its id and refuses, naming the id, when none or several do. `ae rename` refuses while a pending request has an end matched by name alone in the renamed session. Named residual: the watchdog's done and wait folds and the chat's open asks stay name-only, because the records they judge carry no id — so a reply to an ask the seat opened BEFORE a rename does not end that seat's `waiting-agent` quiet.

### Incarnation fields

Additive facts that prove a pane's session across servers and tmux incarnations. Older events omit them; older readers ignore them. Empty values are unwritten.

```json
{
  "target_server":        "/tmp/tmux-501/default",  // #{socket_path} of the admitted target
  "target_pane":          "%9",                     // pane id of the admitted target
  "target_session_uuid":  "1b4e28ba-2fa1-11d2-883f-0016d3cc4321",
  "caller_server":        "/tmp/tmux-501/default",  // #{socket_path} of the calling pane
  "caller_pane":          "%3",
  "caller_session_uuid":  "1b4e28ba-2fa1-11d2-883f-0016d3cc4321"
}
```

`ask` / `review` write the **target** triple after proving pane UUID == target meta, re-observed after delivery. `reply` and `memo` write the **caller** triple, re-observed after the durable cut (`memo.tsv` append or reply delivery). If identity cannot be proved, or changes across the cut, the triple fields are omitted. When a session identity existed and correlation failed, the durable record names the failed leg in `identity_gap` (`CorrelationOutcome::name`: unreadable, vacant, mismatch, meta gaps). When there was **no session identity to correlate against** — the caller has no pane context, or neither the pane nor the `meta` records one — **no `identity_gap` key is written at all**: the question never arose, and an absent context is not a failed correlation. Nothing about identity is ever written to stderr — RECORD, DO NOT BROADCAST; the writer boundary has no error stream. This is plumbing for later consumers (`compactseats`, request waiters); it does not change `ae reboot`.

`requests` exposes the opening target triple as `recorded_target`. Two questions, never collapsed:

- `caller_matches_live` — is this record from the incarnation that is here NOW?
- `caller_matches_recorded_target` — is the responder the incarnation this request opened against?

Every `ask` / `review` also records `actor_launch_id` and `target_launch_id` when that endpoint has a seat token. Each token must be present and unchanged across delivery in the endpoint's UUID-matching meta; slotless actors and missing or damaged tokens get no guessed or empty key. The same opening line is mirrored. The strict reader retains absent, empty and valued tokens distinctly, rejects wrong types and duplicate keys, and older cores ignore these additive keys. A reply into an orchestrator role consumes one unique Pending opening, equal in both participant ledgers, and requires both current UUID/slot/launch bindings. Accept, withdraw and mirror repair share that strict fold; a repair exempts only its original closing line. Reseat/retire changes the binding; relaunch preserves it.

At rollout, legacy role-opened requests without both launch keys refuse with a report-to-own-lead instruction; ask again. An ordinary request also refuses accept with "asker session unproven" after its recorded asker UUID no longer belongs to any session, including after the asker session ends. Older cores ignore the additive launch keys. Plain-terminal or unstamped role-directed helpers (including goal writes, compact and spawn) refuse; owners use the role pane, ae chat, ae app or Telegram. Same-session monitor families still land by physical session membership. This is helper policy: raw tmux access, same-user meta/journal writes and a forged new session alias targeting a real role pane are named residuals.

**Acceptance and retirement.** A first `accept` of a pending request reads retirement from the helper's own journal. When the asker has a recorded seat in another session, it also reads that asker's journal. A journal proves a retirement only when its newest opening of the id matches the request and a later `retire` there ends the asker's or the target's seat. Both reads come before any write. When the journal of an asker in another session is missing, unreadable or invalid, the accept refuses and records nothing. A readable one with no opening line records here and copies nothing (exit 0). One with another request as the newest opening records here and reports the copy error (exit 1). The asker's own helper reads no target journal, so it does not see a retire recorded only there. A repeat skips the retirement check and records nothing new here. Where the other journal holds the request without the acceptance, the repeat writes the copy. It exits 1 when that journal cannot be read, holds another request under the id or refuses the write. Older openings have limits: without a recorded asker seat only the helper's journal is read, and without an asker session id the session is found by name.

### Body file

`body_file` is the path of the text a delivery stored under the session's `messages/` (`<ref>.<action>.<6 hex>.txt`, mode 0600), when it stored one: a `send` / `ask` / `review` / `interrupt` delivery, and a `reply` to `console:local`, which keeps its whole body (at most 65536 bytes) there. A string key, policed for duplicates like every known key; an older core steps over it as unknown data and keeps the record, summary included. `ae chat` reads it by NAME from its own session's `messages/`, never through the recorded directory, a link or a separator, and a body it cannot read shows as a named gap beside the 600-character summary.

A new `withdraw` can store `messages/<ref>.withdraw.<6 hex>.txt` before it tries the target lock.
The `cancel` record closes the request and carries no `body_file` for the notice.
ae reports the notice outcome on stderr and adds no `send` row.
An address refusal can leave a `refused` row.
If ae cannot confirm submission to a modelled composer, ae may write a `paste-receipt` in the target session's journal.
`resubmit` refuses this receipt because the notice lacks a delivery record that names the stored body.

`unverifiable` is a string reason why a delivery's submit could not be verified.
Its presence, even an empty string, makes a console ask's receipt `Uncertain`
and keeps its recovery draft. A wrong type or duplicate key invalidates the
record; an older core steps over the additive key as unknown data.

`outcome` is a `relay-result`'s transport word, as written: `sent`, `uncertain`
or `not-delivered`, judged by its reader. A wrong type or duplicate key
invalidates the record; an older core steps over the additive key.

`reason` is a not-delivered `relay-result`'s reason, as written:
`<class>: <sentence>`, the same text the relay's receipt prints last, one line
and at most 600 scalars. `relay --status` prints it with its controls
flattened and chooses no class again. Absence or an empty string prints
nothing. A wrong type or duplicate key invalidates the record; an older core
steps over the additive key.

`relay_origin` is the emitting orchestrator session's `session_id`, as written,
on a `console:local` ask. On its own it is audit data: the open-ask count, the
cap and `/close` ignore it. `ae chat` and `ae app` badge the ask
`via orchestrator <name>`, the name read at render time from the session whose
meta `session_id` equals it; no such session, or more than one, reads
`(name unavailable)`, and a value that is not a canonical UUID, the empty string
included, reads `(origin unreadable)`. The UUID itself is never shown. Presence
is kept as written; a wrong type or duplicate key invalidates the record, and an
older core steps over the additive key as unknown data.

`origin` is the label an `ae web` owner line records on its opening, exactly
`web:local`; the actor stays `console:local`. It is LENIENT and outside the
policed key set: a missing, repeated, non-string or other value reads as no
label and never costs the record. No authority check reads it; only
`requests --verify` prints it as its `origin:` line. An older core steps over
it as unknown data.

`forwarded` on an ask opening means the text cannot authorize an owner action.
The Telegram bridge writes `"forwarded":"telegram"` for another person's words and for text sent through a bot.
Any occurrence counts, even a repeated key or a damaged value. The ask still needs an answer.
Older writers omit the key. Authority checks read the opening, so typing the warning line has no effect on them.

`overview` is the key of the fleet overview a watchdog `sweep-nudge` or
`auto-reseat-notice` row carried: `<semantic hash>:<occurrence>`. It is LENIENT
and outside the policed key set like `origin`. The watchdog alone reads it, to
book an overview it left in the composer instead of pasting it again and to owe
its one note (`chat`, `ref` = `overview-unconfirmed:<key>`). An older core steps
over it as unknown data.

`relay_mode` is how the relay's opening named its owner section: `bound`,
`attested` or `interim`, as written. A reader of this core shows the sender of
a row that has both `relay_origin` and `relay_mode`, whatever the mode word, as
`ae/orchestrator` and never as the human; a row with `relay_origin` alone is a
legacy relay and keeps its old display. Only `bound` can verify
(`requests --verify`); an unknown word never does. `owner_input` is the id of
the human-opened ask a `bound` relay copied its quoted words from, and the
`relay-attempt` claim carries both keys. Presence is kept as written; a wrong
type or duplicate key invalidates the record, and an older core steps over both
additive keys as unknown data.

When a board choice approves a colead drop, the orchestrator writes `solo-approval` in its journal
before checking whether the colead can leave. The actor session UUID, `owner_input`, target session
name and target session UUID identify the approval. A retry can use it after a board edit. A newer
tap on the same decision supersedes it. Only the dispatch request spends the ask.

A bound colead drop records `solo <name>` in the orchestrator's `dispatch-request` and its outcome
in the paired `dispatch-result`. Both carry `owner_input` and `target_session_uuid`. The request
spends the ask for this session, even on failure. Only solo requests for distinct sessions may share it.

### Direct delivery

Before a Codex queue add, ae appends one `direct-pending` row in the recipient session.
The `outcome` field holds the generated client message id. The `summary` holds the conversation id.
`target_session_id`, `target_slot` and `target_launch_id` identify the seat at submission.
`ref` can also name a request that the message only mentions. Both clients record the command
in `direct_action`. Only a single `ask` or `review` value lets a proved loss close the request.
Older rows lack this field, so their loss leaves the request open. The row records ownership
and gives no proof of acceptance or delivery.

Before the same conversation resumes, ae matches the listed client ids to these rows.
Only a positive delete can close a pending request through `retire-request`.
A `direct-cleanup` row records which message ae removed or which one can still arrive.
A row missing from the queue can already have reached the conversation.

For Claude Code, ae writes `direct-pending` before it publishes a message in the recipient inbox.
`outcome` holds `<start uuid>:<message id>:<transcript byte offset>:<absolute account directory>`.
The directory can contain colons. The summary identifies the conversation. These fields let
ae check the original transcript even after the seat changes accounts or tools.
A matching plugin record proves delivery. A refusal or an unclaimed file after restart proves
loss. If the client claimed the message and proof is missing at restart, the result is
`uncertain`. The request stays open.
Both clients record the sending session id and slot and a screened, shortened notice in
`direct-pending.reason`. A proved late loss copies the notice to `direct-cleanup.reason` in the
sender session. The sender’s watchdog uses the message id in `outcome` to settle the notice once.
Uncertain results and cleanups for a retired sender carry no notice. The session id follows
a rename. If a complete search proves the sender session ended, ae records the loss in the
recipient journal and closes its copy if the message opened the request. An incomplete search
defers Claude cleanup.
After a Codex delete, ae keeps the client id in the recipient journal to prevent a later
drain from treating the removal as uncertain. If ae cannot write to the sender journal, it
still records the deletion and closes the local request if the deleted message opened it.

## Actions

| Action | Emitted by | Meaning |
|---|---|---|
| `direct-loss-notice` | watchdog | The sender learned of a confirmed queue loss. The reference is `lost-<message id>`. |
| `send` | `send` helper | One-way message between agents (or from human / watchdog). A `send` with `target` = `ae/orchestrator` and a `report-YYYYMMDDTHHMMSSZ-<8 hex>` `ref` is a report to the orchestrator: actor = the reporting seat of the lead pair, `summary` = the text as every summary is capped, `body_file` = its whole text, no paste. The watchdog's change pulse and `ae brief` take the first such row of each `ref` in the whole journal (`tracked::report_rows`), then keep those of the last 24 hours. |
| `relay` | `relay` helper | A relay refused before its claim, in the caller ledger: target + full text, no `ref`. |
| `relay-attempt` | `relay` helper | Caller ledger: the claim, durable before any target key; `ref` = the target ask's id, `body_file` the exact text. |
| `relay-result` | `relay` helper | Caller ledger: the claim's `outcome`, and for `not-delivered` its `reason`; the target journal holds the `console:local` ask with `relay_origin` and `relay_mode`. |
| `relay-cap-waiting` | `relay` helper, actor `ae:relay` | Target ledger: the full ask cap refused a relay of the owner's words (`--owner-input` or `--quote`, never `--interim-ruling`). `target` + `target_slot` = the addressed lead-pair seat; summary = the ids that filled the cap, oldest first, joined with `, `, and never a word of the relay. The same set in a row is recorded once. |
| `relay-cap-told` | watchdog | That seat was told of the set its summary repeats. Written once the turn was, or may have been, submitted. The same set is never told twice, and a seat hears of another set at the earliest 900 seconds after its last receipt. A resume trim keeps both rows by action alone. |
| `ask` | `ask` helper; `ae chat` input as `console:local` (stored; agents see it rendered as `human:chat`) | Tracked request expecting a reply. Carries `ref`. |
| `review` | `review` helper | Like `ask`, with the critical-review prompt template. Carries `ref`. |
| `assign` | `spawn` helper, inside the seat write | A spawn brief's tracked request: the spawner (`actor`, `actor_slot`, `actor_session`, `actor_session_id`, `actor_launch_id`) asks the new seat (`target`, `target_slot`, `target_session`, `target_session_id`) to do the task in `summary`. Carries `ref` (an `ae-` id). Appended before the roster row, the pane and the launch prompt exist. `assign_launch` names the new seat's first launch id, the `worker-birth` it joins, and `assign_role` / `assign_size` the class `spawn --role` / `--size` gave the task, each only when given (see [Task records](#task-records)). An older core steps over the unknown action and keeps the journal. |
| `reply` | `reply` helper | Reply to an `ask` / `review` / `assign`. Same `ref`. |
| `state` | `state` helper | Agent declares its work state — `working` / `waiting-user` / `waiting-agent` / `blocked` / `done` (in `ref`). The watchdog honors quiet states; a `waiting-agent` past its ceiling reads as `blocked`. A declaration also records `actor_launch_id`, the seat's `launch_id.<slot>`, on the `state` line and on the `done` line that follows it, once the caller is proved to be that seat: the meta's server, the seat's roster name and its `launch_id.<slot>` are pinned before the observation and read again after it (one record), the calling pane carries the session uuid of the meta, the caller's `@ae_slot`, session name and `@ae_agent` (the actor the line names, which is the roster name) in every sighting, and the same pane read from the server the meta records is the same pane (server socket, pane id and uuid). The member is optional: an older row without it is dated by the seat's `launch_time` baseline, as before, and a caller outside the session's server, a pane with another or no uuid, slot, session or agent, a roster that does not name the actor in that slot, a record that moved during the call, a launch id that is missing, empty, doubled or damaged, or an unreadable meta or doubtful roster writes none. `desk check` binds a `waiting-user` row by it, and `ae <name> --solo` reads the declaration of the colead by it. It changes no desk tick key: a display-only actor still keys by name. |
| `done` | `mark-done` helper | Completion / pause signal. `mark-done` is an alias for `state done`; both are read as `done`. |
| `chat` | `say` helper | Agent's free-text line to the human, forwarded by the Telegram bridge when a lead-pair seat (or the watchdog) wrote it. Text in `summary`. |
| `memo` | `memo add` helper | Append to shared session memory. |
| `desk` | `desk set` and `desk backlog set` helpers | The orchestrator seat replaced its board, or its backlog. `summary` holds the changed ids and the item count, as `+D3 -D1 ~R2 (12 items)` for the board and `backlog +B4 -B2 ~B1 (2 items)` for the backlog, never an item's text, link or parked date. Informational: the seat's own `desk` event ends no quiet state. |
| `spawn` | ae internal | A new agent joined the workspace. `summary` is its task text. A modern record carries `birth`, the link to its certificate. |
| `worker-birth` | ae internal | The durable birth certificate of one committed new worker. No summary; see [Worker birth records](#worker-birth-records). |
| `worker-fact` | ae internal | A later fact about a birth: `brief-failed` from `spawn` (actor the caller), `start-attempted` and `start-failed` from `_run` (actor `watchdog`). No summary; see [Worker birth records](#worker-birth-records). |
| `seat-launch` | `reseat`, inside the move | The configured facts of the launch a move published, chained to the launch it replaced. No summary; see [Task records](#task-records). |
| `retire` | ae internal | A spawned agent was removed. |
| `retire-request` | `retire --drop-owed` helper | The retiring caller closed one open request. `ref` names the request, `target_slot` and `target_session` route to the retired seat, and `target_session_id` pins its session when known. `summary` carries the reason. The target's journal records the closure before its `retire` event. A cross-session closure is also copied to the asker's journal when its opening still matches. |
| `focus` | `focus` helper | tmux focus switch (informational). |
| `interrupt` | `interrupt` helper | Cancel signal sent. |
| `nudge` | watchdog | Stale-agent status check. |
| `target-moved` | watchdog | A `waiting-agent --on B` seat was told B declared `done`/`blocked` or was retired. `target` = the waiter, `ref` = the decimal ordinal of B's transition within that wait, summary fixed `target done\|blocked\|retired` (B's reason is never journaled). One per ordinal; an `[unconfirmed]` or pre-paste-refused attempt counts toward `undelivered_max`. Ends no declaration; `src/l2_model/wait_on.rs::moved` folds it. |
| `host-suspended` | watchdog | The wall clock ran at least `3 × interval_secs` further than the monotonic clock between two verdict cycles: the host was suspended. No target, no ref; `ts` = the wake cycle; summary `suspended <S>s: wall clock +<W>s, monotonic clock +<M>s`. `watchdog::Suspensions` reads `S` (ASCII digits, at most 30 days; anything else subtracts nothing) as the span `[ts − S, ts]` and subtracts it from the wait clocks and the idle-nudge clock. A stalled watchdog advances both clocks and writes none. |
| `alert` | watchdog / ae internal | Attention required (dead, max-nudges, persistent throttle, missing pane). A dead alert (`agent process dead — dropped to shell`, optionally followed by `: <reason>` when the tool ends at startup, or `pane missing — agent no longer visible in session`) is written once per death episode: the journal fold that tells the spawner once also latches the human alert, across both legs and daemon restarts. It carries the seat's routing key (`target_slot` and `target_session`), as do `dead-cleared` and `pane-back`, so a display name that a different slot takes over later (the roster never holds one name twice at once) never inherits the old seat's episode, and the record pins the session id, so a session rename keeps the episode; an older dead alert without a key routes by display name and latches every seat of that name. |
| `throttled` | watchdog | First cycle of an upstream throttle streak. |
| `limit` | watchdog | First sight of a vendor limit or a changed account or billing refusal when the watchdog restarts. Reads as `attn:limit` (rank 3). The optional `ref` names the proven tool start (`<slot>:<launch>:<pid>`) for a drawn limit menu or a quote different from the seat's last `limit`. The first quote qualifies. See [Automatic reseat](reseat.md#automatic-reseat). |
| `alert-cleared` | watchdog | Retraction of a standing watchdog alert (a limit episode's release, a recovered stale alert, …). |
| `throttle-cleared` | watchdog | Throttle pattern no longer present. |
| `dead-cleared` | watchdog | The dead agent's process is positively back (re-run in place); retracts the `alert`. |
| `slim-notice-missed` | watchdog | Three attempts to tell the lead failed before submission. The summary keeps the worker name and count. The conversation id in `ref` closes the retries. |
| `slim-notice` | watchdog (via the `send` helper) | A slim worker's first request exceeded 30,000 input tokens for Claude or 20,000 for Codex. The lead receives the name and count. The conversation id in `ref` prevents a repeat across watchdog restarts. |
| `dead-notice` | watchdog (via the `send` helper) | The watchdog told the spawner of a dead seat (#211), or the other lead when a lead had no spawner. `target` = the recipient, `ref` = the dead seat's name, summary starts with `lead` for a lead. For a worker the summary is `worker <name> is DEAD — process dropped to shell` or `worker <name> is DEAD — pane gone`. One per death episode: the journal holds the episode TOLD from this record until a record ends it (`pane-back`, `dead-cleared`, the seat's own record, or a `spawn`, `reseat` or `_run` start record (`conversation-*`) addressed to it), so a restarted watchdog never repeats it. A refused paste books nothing; only a refusal the helper proves came before the paste (the `ae-send: retryable-before-submit` marker) is retried, to three tries in all. No alert meaning. |
| `dead-owner-notice` | watchdog | Receipt in the affected session after the watchdog appends a `chat` row as `ae:dead-lead` to the running orchestrator or the affected session. The summary repeats the row. When either lead's death episode ends, a new episode can trigger another row. |
| `owner-receipt` | watchdog | Receipt in the source session for one targetless owner `chat` in the proven orchestrator. The source keeps the episode ref. The destination key includes the source session id, the number of earlier receipts for that ref and the ref. A restart can recognize a delivered line even if the source append failed. The bridge forwards only the chat. |
| `pane-back` | watchdog | A seat the journal holds as told (`dead-notice`) stands live again: its foreground command is no shell, or its harness runs under the pane. Also booked when the human's standing dead alert for the episode is the pane-missing one and the harness runs under a pane of the seat again. `target` = the seat. It ends the death episode, so a later death is told again, and has NO alert meaning: unlike `dead-cleared` it retracts nothing, so a pane-missing alert stays as it was. A `dead-cleared` the daemon books itself writes no `pane-back`. |
| `dialog-stuck` | watchdog | A seat whose screen no frame grammar and no recognized-dialog reader can read opened a dialog-stuck episode: three consecutive unknown readings of one start of a Claude seat (`ToolKind::unknown_streak_counts`), a dispatched or automatic reseat refused on that unknown frame, silence past the seat's declared bound, or the orchestrator's own self-reseat held on it. On a Claude seat whose checked screen proves its live composer drawn or clipped (`deliver::region::composer_drawn`, `clipped`), busy or not, the streak and the bound open nothing; a refusal still opens. The full Stable target route (`target`, `target_slot`, `target_session`, `target_session_id`, `target_pane`); `ref` = the episode `dg-<YYYYMMDDTHHMMSSZ>-<8 hex>`; summary `cause=<unknown-3\|reseat-refused\|past-bound> start=<slot>:<launch>:<pid> start_at=<lstart> frame=<64 hex> profile=<key\|<long>\|<unreadable>\|->`. The frame is the SHA-256 of the visible rows, never their words. `src/l2_model/dialog.rs` folds it; a row breaking the grammar opens nothing. |
| `dialog-stuck-cleared` | watchdog | That episode closed: summary `why=recovered` (a known frame of the same start, or for an `unknown-3` or `past-bound` episode that drawn-composer proof of the same start; a `reseat-refused` episode stands on it) or `why=boundary` (another start). Same route; `ref` = the episode. Tells nobody. |
| `reseat-unknown-frame` | `reseat`, actor `ae/orchestrator` | A dispatched move refused because both readings of the running tool read unknown, in the target's journal with the full target route; `ref` = the judged start, summary `start_at=<lstart> frame=<64 hex\|->`. The dialog fold opens a `reseat-refused` episode from it for that very start and frame. |
| `dialog-stuck-notice` | watchdog | A lead-pair seat of this session was told of the orchestrator seat's own episode in another session (the orchestrator cannot hear its own). `target` + `target_slot` = the lead; `ref` = `<episode>#<slot>`; summary `source=<uuid> name=<name> agent=<agent>`. Written on a delivered or possibly delivered notice only, so a lead on a human prompt hears it later and a possibly submitted one is never retried. A resume trim keeps it while the source episode stands or its journal cannot be read. The owner hears of the same episode through one targetless `chat` row of the source's own watchdog, `ref` = the episode, text `dialog stuck: …`, which the bridges mirror. |
| `capture-refused` | capture | Another seat records the candidate id. The summary names the holder and id. ae records one refusal per slot and launch token. |
| `recover` | watchdog | Post-launch session id captured for a previously-pending slot. |
| `conversation-resumed` / `-unproven` / `-new` / `-lost-no-id` / `-lost-not-found` / `-lost-unreadable` / `-lost-taken` | `_run`, actor `watchdog` | Which conversation one tool start CHOSE, written before the exec: an exact resume the store probe proved, one no probe could check, a first start, or a fresh start passing over no recorded id, an id its store lacks, a store it could not read, or an id another seat records. `target` = the agent; `ref` = `<slot>:<launch_id>:<pid> <prior\|-> <id\|pending>`, the `_run` pid, the passed-over id (losses with an id only) and the id launched (`pending` until captured). A decision, never proof of context; `src/l2_model/conversation.rs` decodes it, a ref breaking the grammar is damage. A failed append is said on stderr and the tool still starts. The chat lane shows each loss; `ae list` shows the running start's choice (`conv:` cell, JSON `conversation`). A loss also ends the seat's own launch context with one `CONVERSATION:` line, except for a tool with no context channel and a failed opencode instruction-file write. |
| `instructions-proof` | `_run`, `_watchdog` | From `_run`: a start could neither write nor remove its proof file `policy.<slot>`, so the file on disk may speak of an earlier start. The start goes on and warned on stderr. From `_watchdog`: the claim of an update turn could not be settled. The summary names the receipt, the digest of the render and the start that the turn was claimed for. A start that took the seat meanwhile may read `current` although its conversation saw that render. `target` = the seat. Neutral to `alert_meaning`. |
| `seat-refresh` | `ae refresh`, actor `human` or `ae/orchestrator` | One step of a refresh of one seat. `ref` and `run` name the run, `target_slot`, `target_session`, `target_session_id`, `launch`, `start` and `conversation` the seat and its start, `handed` the digest of the instructions the resumed start got. `phase` is `stopping`, `resumed`, `compacting`, or an end: `done`, `refused` (nothing was stopped), `resume-failed` (the tool does not run) or `failed`, with `reason` = `<word>: <detail>`. A run without an end row was cut off; the next run of the seat names it and never continues it. The `seat-compact` rows of the refresh carry the same `run`. |
| `legacy-reap` | watchdog | At daemon start, the pre-rename reap's outcome: every legacy pane it found (reaped, or refused with why), or that the panes could not be listed. No `target`; neutral to `alert_meaning`. |
| `watchdog-start` | `ae watchdog start` or repair on reattach | Audit: `started`, `already running (pid …)` or `refused: …`. The actor is the agent name in its own session, `session:agent` across sessions or `human` for a caller without an agent stamp. ae uses `ae:upgrade` and `ae:rename` for restarts and `ae:reattach` for an automatic repair that attempts a start. No `target`; neutral to `alert_meaning`. Activity hides actors with the `ae:` prefix for these two actions. |
| `watchdog-stop` | `ae watchdog stop` | Audit: `stopped`, `not running` or `refused: …`. A refusal can follow a successful pane removal if the stop still needs a retry. Same caller and restart actors as `watchdog-start`. No `target`. Neutral to `alert_meaning`. Activity hides ae-driven stops. |
| `goal` | `goal` helper | The goal was set or cleared (`goal cleared`); an unchanged goal writes none. Carries `actor_slot`/`actor_session`/`actor_session_id` when the setter's pane was proven. Setters are serialized from the unchanged check through this record, so the newest names the published goal. Arms a goal notice. |
| `rename` | `ae rename` (actor `ae:rename`) | `<old> -> <new>`, in the renamed journal. A live rename writes one, after `workspace.md` is published. A stopped rename of a watched session writes one for each seat that still holds the text of the old name, with `target_slot`. Arms a rename notice. |
| `session-notice-attempt` | watchdog (notice leg) | One notice attempt to `target`/`target_slot`, summary `<rename\|goal> <launch_id>`, `ref` `sn-<stamp>-<hex>`. Journaled BEFORE the text is read from meta. |
| `session-notice` | watchdog (notice leg) | That attempt landed (`[unconfirmed]` prefix when the submit was not proven). Same `ref`. |
| `session-notice-failed` | watchdog (notice leg) | That attempt failed, `<kind> <reason>`: `storage`, `busy`, `paste`, `refused`, or `meta-unread` (the goal could not be read, nothing pasted). Same `ref`. |
| `session-notice-gave-up` | watchdog (notice leg) | The third failure of one kind since its source, on the third failed attempt's `ref`, `<kind> <launch_id>`; booked by a later leg if lost, never with a paste. Nothing more until a newer source. |

## Orchestrator restarts

The orchestrator's journal records each order as `orchestrator-restart` and
its outcome as `orchestrator-restart-result` with the same `ref`. An owner's
order uses the source input id. A peer order names the caller as
`<session>:<seat>` at the start of its summary, followed by the reason.
Its `ts` is the UTC second of the order. The peer forms of `ref` are

- `peer:<session uuid>:<server pid>:<server start>:<$session id>:<session created>:<order uuid>` for a live orchestrator.
- `peer:stopped:<order uuid>` for a stopped orchestrator.

The live form uses the orchestrator's uuid and tmux's `#{pid}`,
`#{start_time}`, `#{session_id}` (including `$`) and `#{session_created}`.
Both times are epoch seconds. Each order has a fresh uuid. The newest order
for that live start claims it until its matching result or 180 seconds,
whichever comes first. Future timestamps do not block a restart. The stop
checks the claim again while it holds both the lifecycle lock and the journal
lock. A missing or replaced claim cannot authorize a stop.

A damaged or unfinished row can hide an order. It blocks admission unless
a readable row over 180 seconds old follows it or the journal's last write
is over 180 seconds old or in the future. After admission the stop checks
for new damage after its own order.

The result of a successful peer restart of a live seat has `outcome=restarted`.
The `chat` notice by `ae:restart` counts these results in the last hour.
If the session starts but ae cannot prove the tool runs, the result records
`outcome=no-tool:peer:<session uuid>:<server pid>:<server start>:<$session id>:<session created>:`
for the **new** start. An immediate retry checks that order's tool again
under both locks. A tool that started late gets the usual age protection.

## A peer moves the orchestrator

When a lead or colead moves the orchestrator at its usage limit, the
orchestrator's journal records a `reseat` row with actor `<session>:<seat>`
and one `chat` notice by `ae:reseat`. Both name the caller, the limit,
the destination and the result. If the move fails after the tool stops,
ae writes both even when the pane never returns to an idle shell. A refusal
before the stop sends no notice.

## Session notices

`src/l4_orchestration/session_notice.rs` owns them. The pure fold judges each seat in journal ORDER: its
boundary is its newest `spawn` (by `target`), `reseat` or `relaunch` (by `target_slot`). A
reseat or relaunch counts only when its start opened a new conversation: `_run` journals its
conversation record before the launch record, so a `conversation-resumed` or
`conversation-unproven` record of the slot, the nearest one back to the previous launch record,
means the same conversation went on, with the text it opened under, and the launch is no
boundary. A conversation record is never a boundary itself, because `_run` captures its context
before it journals the record. With no boundary and one kept start journaled for the slot,
every source counts, because the `launch_time.<slot>` the resume stamped dates nothing. With
neither, a source counts only when STRICTLY newer than `launch_time.<slot>`. An attempt counts
only for the seat's current `launch_id`. A stopped rename's record reaches only the seat it
names, and only while the short line proves that seat's text under the old name: any other
seat holds the new text or gets the whole one. At a resume the full update waits for an owed
short line only while the session's watchdog is on. A rename is owed after the newest told rename
attempt; a goal (main and the lead-pair colead only, never to the seat that set it) after the
newest told attempt of either kind, because the rename text carries the goal. An attempt with
no ending is in flight for two daemon intervals, then retried (at-least-once). The daemon
triggers the send helper with `_AE_EVENT_ACTION=session-notice-due`; the leg folds again under
the target lock (tried without waiting), skips a busy, drafted, prompted or non-idle seat
writing nothing, and pastes a `⟦ae:ctx⟧` turn. Residual: a source landing between the
attempt and the paste is pasted next cycle, not this one.

## How `requests` reads events

`requests [mine|inbox|all] [--limit N]` walks `events.jsonl` backward via `tac` and collects:

- The latest `ask` / `review` / `assign` event per `ref` → request row. The archive digest's pending count still reads `ask` / `review` only: its fold has no `retire` or `retire-request` terminal, so it does not list assignments yet.
- The latest `reply` or authorized `cancel` event per `ref` → terminal row.
- The ledger's forward closure reading → whether an otherwise-pending valid row is `retired`. A `retire` closes by seat and a `retire-request` closes by request ID and target route. A reasoned closure displays the reason in the summary cell.

A request is `replied` only when the reply's `actor` equals the request's `target` AND the reply's `target` equals the request's `actor`. Stray reply events (wrong actor / wrong target) leave the request `pending`. An authorized withdrawal is `cancelled`; a request closed by either party's seat retirement is `retired`, not `replied`. Without the reply check a misrouted or manual reply could falsely close a request. A close whose opening is missing hides the row: a journal a past trim cut shows neither. `relay --status` of a claim that is missing says so (`no relay-attempt record names it`), and names the resume trim as the likely cause only when the journal holds at least 1000 parsed records.

`requests mine` and `requests inbox` use the last valid `retire` of the reader's slot in the local journal.
A retirement can carry just the slot. If it names a session, the session must match the journal's session.
The newest opening of each request id decides which seat sent or received it, in append order.
A rename, reseat or resume keeps the seat's history.
A foreign journal or a trim that removed the retirement leaves the rows visible as before.

Both views keep every pending row with its recorded names and mark work from an earlier seat in the summary.
They omit closed rows of earlier seats before counting the newest 10 closed rows of the current seat.
The footer counts each group of hidden rows and gives the command for the full history.
`--limit N` changes the closed count. `--limit 0` shows every row and marks earlier seats even on closed rows.
`requests all` uses the session history with the same default limit and no seat markers.

When the table cuts a summary, it prints one command after the rows.
`requests --show <id>` reads the newest opening and the closing record that the table selected.
It looks for each file by its request id, action and six hex digits in this session's `messages/`
and in the two sessions on that record. It ignores the recorded directory and refuses links.
If ae cannot read a stored text, it prints the journal summary and a note.
For a file above 65,536 bytes, it prints the summary and a `cat` command for the file.
If the table has no row for that id, `--show` exits 1 with empty stdout.
A damaged journal can hide a request. In that case the error on stderr includes
the same warning as the table. A successful lookup stays quiet about other lines.

The memory pack omits closed requests of earlier seats and marks their pending requests on the heading line.
The compaction checkpoint lists pending ids after the same retirement checks.
Session totals in `ae list` and `ae brief` still cover the whole journal.

The core's request lookup returns the matched request as a tab-separated row. When the event carries routing-key fields the row is seven columns — `action  actor  target  actor_slot  actor_session  target_slot  target_session` — and `reply` verifies the responder's live slot against `target_slot` + `target_session` before delivering, so identity survives a name change. An event without those fields yields a three-column row (`action  actor  target`) and pairing falls back to the display name. The sensor also carries the opening `target_server` / `target_pane` / `target_session_uuid` when present (`Request::recorded_target`); those members are not printed on the seven-column table.

## How `_agent_done_epoch` reads events

```bash
_agent_done_epoch <agent>
# Returns the epoch (unix seconds) of the agent's most recent done event,
# IF that done is the latest "relevant" event for the agent — meaning the
# agent is the actor or target of no newer event. Otherwise empty.
```

"Relevant" = `actor == agent` OR `target == agent` OR `target == @<this-session>:<agent>` (cross-session targeting). Scan is newest-first via `tac` and stops at the first relevant match. Unbounded by design so a `done` event stays valid however many unrelated events follow it.

## Reading events live

The hidden `ae-monitor` window has an `_events` pane running the `events-tail` helper. It prints a formatted column view with `MM-DDTHH:MM:SS` UTC timestamps:

```text
05-19T07:29:14  nudge    watchdog               → claude:lead          idle 90m, no recent ae activity
05-19T07:29:45  done     claude:lead                                   All ae streamline + throttle detection...
05-19T09:05:14  nudge    watchdog               → claude:lead          idle 95m, no recent ae activity
```

`peek _events [n]` for a snapshot from any pane.

## Schema stability

Adding new optional keys is fine — readers ignore unknown ones. Renaming or removing keys is breaking and needs its own migration story, not a version bump. The keys above are the stable surface.

### Schema version

Every record ae appends ends in `"schema_version":1`. A record without it is **v0**, written before the field existed. Existing records are never migrated: a resume's trim only drops older lines (re-terminating each kept one with LF, never dropping a [worker birth record](#worker-birth-records), and keeping, for every seat whose meta still holds an `effort.<slot>` record, every line the effort fold reads for that seat from the first `effort-episode` opening the record's episode on, or all of them when a shorter cut would fold differently, plus every damaged line the strict resume reader would doubt; so the resume and the watchdog fold the same episode the record was written under. Those lines survive every trim until the meta record clears, and a meta that exists but cannot be read skips the trim; the state of [open requests and relays](#what-a-resume-trim-keeps-open) stays too) and the archive copies bytes. One journal therefore holds v0 and v1 side by side, and every reader, ae's or a bridge's, accepts both.

- **One writer.** The store's two append functions stamp each complete LF-terminated record that is one JSON object without the member, by inserting it before the closing brace; every other byte passes through unchanged (torn tail, blank or non-object line, a record that already has it). A mirror repair copies a persisted original into the other ledger verbatim, unstamped, so both ledgers keep the same bytes.
- **Absent or `0` is v0.** One integer in `0..=4294967295` is that version. A string, float, negative, larger number, `null`, array, object, a repeated key or a non-object line reads *unreadable*. None of these costs the record: `schema_version` is not part of `Event`, no ae reader routes on it, and its presence or value never changes what a record means or whether a strict reader accepts the journal (`events::schema_version` is the reference reader).
- **A newer number is read, not rejected.** Within a version, changes are additive. A consumer that meets a version it does not know keeps reading the keys it knows and reports the version as unsupported instead of guessing.
- **Not the digest's number.** `ae list --json` has its own `schema_version` (the snapshot's shape, currently 2); the two move independently.

## What a resume trim keeps open

A resume caps the journal at its newest 1000 lines (`store::EVENTS_KEEP`). Besides the carve-outs above, the trim keeps the state of every open request and relay from the dropped region, in append order (`session::trimhold`, pure; the readers' own folds decide what is open).

- **Open request.** Pending for `requests`, or still in the chat's open asks. An open `assign` counts like an open `ask`. Its newest opening stays whatever its age, with every reply, cancel and accept after it. An opening that stays keeps the older openings of its id, so a reader that refuses a duplicated id still refuses it.
- **Open relay.** No `relay-result`, or a bound claim whose cited ask is open in the same journal. Its `relay-attempt` and its result stay, so `relay --status` and `requests --verify` still read it; the cited ask, without a result also an answered one, is one unit with the relay.
- **State pair.** A closed request is the newest opening plus the records its readers judge it by (the first reply or cancel, else the first accept; the first admitted answer, the first valid withdrawal). When one of them lies in the window, the others stay. A closed relay follows the same rule. A closed unit that lies whole in the dropped region may go, and so may extra replies.
- **Retire.** A dropped `retire` that ends a request whose opening the rule holds stays with it. A matching `retire-request` is a terminal record for that request's thread.
- **Damage.** A line that does not parse opens, closes and holds nothing. A journal that is not UTF-8 is a failed read: no trim runs.
- **Cap.** At most 4000 records (`EVENTS_HOLD_MAX`). Above it, follow-up replies and `relay-result` records go first, oldest first; then whole units, by their oldest held record. Records of another carve-out neither count nor go. A limit: an overflow can take an old duplicate opening while its twin stays in the window, so the refusal of a duplicated ask is not guaranteed past the cap.
- **Accepted asks (cap B).** The chat's cap counts open asks minus those their seat accepted (`chatasks::accepted_asks`: the first accept to the console after the newest console ask of the id that the chat's lane admits). With one opening per id the trim keeps that accept beside its ask, so a retained ask counts as before the trim. A limit: the 4000-record cap above can drop whole units, unaccepted asks included, and a dropped ask no longer counts. Another limit: when a seat `ask` or `review` of the same id follows the console ask and its accept, and all three lie in the dropped region, the trim keeps the openings and sheds the accept that precedes the newest opening, so the cap counts the console ask as not accepted. For a retained ask the count is more, never fewer, than before the trim, and the trim itself frees no slot wrongly. Only a hand-written journal holds one id twice.
- **Task history.** A second pass (`taskrec::hold`) spends only the room under the cap that the rules above left. First it keeps the start attempts of the producer's route inside the window of every task whose `assign` survives, a task at a time: the activations and every unmatched or competing start, the witnesses its attribution was judged by. Then it keeps whole closed tasks of the dropped region (opening, closure and witnesses), newest first. It adds a task only whole and unmarks nothing. A limit: without room for a task's witnesses the cut takes them, and a task they made incomplete can then read complete, because no other record marks that gap. `worker-birth`, `worker-fact` and `seat-launch` stay by action alone.
- **Busy steers.** A rule of its own (`trimhold::steers`), outside the cap and without a notice. An id of either origin keeps every `steer-input`, `steer-withdrawn` and `steer-closed` row, and its ask with the records that answered or closed it, while the fold (`tracked::steer_states`) reads it live or conflicting; while it is sent or closed and a waiting copy on disk has one of its digests; or while one of its steer rows lies in the window. A marker that names no id, or whose origin is malformed, stays. So does a line that is no record while a waiting copy exists or the copies cannot be read: it may be a marker, and while it stands no reader offers a copy. A row counts by its decoded action, whatever its spelling. The copies are read under the draft guard, taken before the journal lock and held until the cut is published. When the guard, the listing or one copy cannot be read, every sent and closed id stays.
- **Wake claims.** Every watchdog `scheduled-wake-due` and `scheduled-wake-skip` record with a `ref` stays while its own `ts` is at most 54 hours old, however many lines follow it, outside the cap and without a notice. A row can still pick a slot up to one local day old, and the server offset can move from +14:59 to -14:59, so 54 hours covers that span as long as the UTC clock does not step back. A clock that steps back after a record aged out can deliver its slot again. The hold has no count limit: a row due every minute can keep about 3240 records, and each kept record adds to every read of the journal.
- **Notice.** One line on the resume's error stream when something was held: `ae: resume kept <n> record(s) of open requests and relays that the trim would have cut`, plus `; the 4000-record cap dropped <k> older record(s)` when this publication dropped any. When the second pass kept records, the line ends `; it also kept <h> record(s) of task history`, or reads `ae: resume kept <h> record(s) of task history that the trim would have cut` alone.
- **Publication.** Under the journal lock: a new, exclusively created `events.jsonl.trim.<pid>`, then one rename. Any failure, a taken name included, leaves the journal as it was. So does a last line without its LF: the rewrite would end it and make a record of it. A second trim of an unchanged journal changes no byte while the same holds apply; a wake claim older than 54 hours no longer holds.

An older trim is not repaired: the records it cut stay gone.

## Worker birth records

`spawn` carries the task and ages out of the trim like any other line. `worker-birth` is what stays: one short record per committed new worker, written right after the launch is dispatched, where no rollback can follow.

```json
{"ts":"2026-11-01T10:00:00Z","actor":"lead","action":"worker-birth","target":"scout","target_slot":"spawned.3",
 "target_session_id":"<session uuid>","birth_v":1,"birth":"<first launch_id>","birth_tool":"claude",
 "birth_client":"claude-work","birth_model":"sonnet","birth_effort":"high","birth_profile":"sonnet5h","schema_version":1}
```

- **`birth`** is the seat's first `launch_id`. A journal record never rotates it, and a reseat's new launch id matches no birth.
- **Three flag states.** Model and effort are each independent: a value as written (`birth_model`, `birth_effort`), so an alias stays an alias; a fixed reason it is unproved (`birth_model_unproved`, `birth_effort_unproved`), when the command proves neither a value nor its absence; or neither member, which is proved absence.
- **Proved absence means no FLAG.** It never means a harness default or no model: a vendor default is never filled in, and an environment prefix with no flag stays absent for the model. No `birth_client` means no `[clients]` label expanded.
- **`birth_profile` is diagnostic.** Profiles are presets that change; they are not an identity to aggregate on.
- **Facts about the seat at birth, not today.** Later config edits, reseats and `/model` changes do not touch the record.
- **No task text.** No summary, body file, command, argv or path, ever.

Reason words are a closed v1 list, `birth::UNPROVED_WORDS`: `unsupported`, `not-simple`, `ambiguous-model`, `model-missing-value`, `ambiguous-effort`, `effort-missing-value`, `unknown-effort`, `env-effort`. A harness with no flag ae reads and a command that is no simple command are unproved, not absent. The words are fixed, so no value or command text reaches the wire.

`worker-fact` shares the frozen identity members and adds `fact` (`brief-failed`, `start-attempted`, `start-failed`, `observed`), `start`, `observed_source`, `observed_model` and `observed_effort`. Three kinds have writers. A spawn whose brief is never delivered appends `brief-failed` after its `spawn-failed`. `_run` appends `start-attempted` right before it execs the tool of a worker's first start (`Create` on a `spawned.*` slot whose launch id is a birth id), and `start-failed` when that exec returns; both carry `start`, `<slot>:<launch_id>:<pid>`. A reseat's `Create` carries its new launch id, so its facts match no birth and stay inert. A failed append is said on stderr, naming the kind, and never stops the spawn or the start. `observed` has no writer yet; `ae stats tasks` reads one (see [Task records](#task-records)).

`birth_v` is the family's own version. `birth_v`, `birth`, `target_session_id`, `target` and `target_slot` are frozen across versions; additive optional members keep `birth_v=1`, unknown members are inert, and a change of meaning bumps it. `events::schema_version` is not consulted.

| Record | Reads as |
|---|---|
| Supported version | `Birth` / `Fact` |
| Higher `birth_v`, valid `birth` | `Unsupported`, its identity usable |
| Absent, non-integer, below 1 or repeated `birth_v`; a repeated, wrong-typed, oversized or control-character member on either shape; an unknown v1 `fact`; an unknown reason word; a value and a reason for one flag | `Damage`, with whatever identity it still proves |
| `spawn` with a malformed `birth` | `Damage`, not legacy |
| `spawn` with no `birth` | not classified: legacy |

The resume trim keeps every parsed record of the family by action alone (the family is not the only carve-out: see [what a resume trim keeps open](#what-a-resume-trim-keeps-open)), so a newer core's record survives an older core's trim. The family is not activity: `last_active` steps over it, and it is not news against a quiet state.

## Task records

`ae stats tasks` folds one task record per `assign` id from records that already exist, plus a few additive members and one action. Nothing stores the task record itself; the journal is its only source.

- **`assign_launch`** on `assign` is the new seat's first `launch_id`, the same value as its `worker-birth` `birth`. It is a member an older core does not know, so it steps over it. `target_launch_id` is not used: it carries role authorization.
- **`assign_role`** and **`assign_size`** on `assign` are the task's class: one of `build`, `review`, `navigate`, `chore`, `research`, `judge`, and one of `S`, `M`, `L`. `spawn` writes each only when its flag names it. The two are read independently: a missing, repeated, non-string or unknown value is `unclassified` on its own axis and never costs the record. An older core steps over both.
- **`seat-launch`** is appended by a `reseat` before it tries to publish the move, one per attempt. It can therefore name a move that never landed, and a landed move can lack it, because a failed append only warns. It names the move, never the task.

```json
{"ts":"2026-12-03T10:00:00Z","actor":"lead","action":"seat-launch","target":"scout","target_slot":"spawned.3",
 "target_session":"<session>","target_session_id":"<session uuid>","seat_v":1,"seat_launch":"<new launch_id>",
 "seat_prior_launch":"<replaced launch_id>","seat_tool":"codex","seat_profile":"gpt55h","seat_model":"gpt-5.5",
 "seat_effort_unproved":"unsupported"}
```

| Member | Meaning |
|---|---|
| `seat_v` | The member set's version, 1. |
| `seat_launch` | The launch id the move minted to publish. |
| `seat_prior_launch` | The launch id the reseat proved for the seat before the stop; absent when the seat recorded none, and `ae stats tasks` does not use a record without it. It shows which launch the move set out to replace, not that the move landed. |
| `seat_tool`, `seat_client`, `seat_profile` | The tool class, `[clients]` label and profile of the command `_run` starts. |
| `seat_model`, `seat_effort` or `seat_model_unproved`, `seat_effort_unproved` | The CONFIGURED flags of that command, in the three flag states of [worker birth records](#worker-birth-records). Never the served model. |

The fact is appended before the move publishes the new launch id, so no start of that launch, by the move or by any other path, precedes it. A skipped or failed publication leaves the fact in place, and that move starts nothing. A later start of its launch is possible only when ae wrote the update but could not make it durable. It names the command the move resolved at admission, and every move starts on exactly that command (`reseat::start_seat`): a config edit made during the move's own stop applies at the next launch. The move holds the session's lifecycle lock from before the publish through the start, so no `relaunch` or session launch starts the launch in between. Retry boundary: when the move's start fails and a later `relaunch` starts the same launch, that relaunch reads the config again, and a config edited since the admission runs a command the fact does not name. A failed append prints one `ae: warning:` line and never stops the move; the view then reads the new launch's start as unmatched.

**Segments.** A task's first segment is the `worker-birth` whose `birth` equals the `assign`'s `assign_launch`, in the same session id (the birth id is unique, so the slot is not compared). An `assign` without the member (an older core) has one segment of unknown profile, model and effort; the view never guesses by slot. A later segment is a `seat-launch` whose `seat_prior_launch` is the previous segment's launch, ACTIVATED by a start attempt (`conversation-*` from `_run`, its `ref` slot and the record's `target_slot`, `target_session` and `target_session_id` all naming the producer) of its `seat_launch` inside the task window (after the opening, before the closure). Positions decide, never timestamps.

- When several facts name one prior launch (a failed publish and its retry), the uniquely activated one wins. Zero or several activated ones end the chain and mark the task `attribution_incomplete`.
- Each next fact must lie after the previous activation, and a launch id the chain already admitted ends it as incomplete, so a reordered or cyclic journal cannot loop.
- A start attempt of the producer inside the window whose launch the chain does not hold marks the task incomplete.
- A limit: when neither the `seat-launch` fact nor any start attempt of the new launch reached the journal, nothing witnesses the move, and the view keeps the earlier segment for the rest of the task.

**Served model.** A segment gets a served model only from a supported `worker-fact` of kind `observed` with an `observed_model` that meets all of these:

- its `target_session_id` is the opening's, its `target_slot` the task's and its `birth` the opening's `assign_launch`;
- it lies inside the task window (after the opening, before the closure);
- it carries a `start` key (`<slot>:<launch_id>:<pid>`) of that slot, whose launch is the launch of the segment in force at the fact's position.

A segment is in force from where it begins (the first from the opening, each later one from its activating start) until a start attempt of any other launch. That start is the next segment's, or one after which the running launch is unknown: competing moves that both started, or a start no record names. What was observed before it stands.

So a fact never backfills a later launch, none counts after its launch was replaced, and a fact without `start` counts for no segment: the birth id outlives every reseat, so only the start key proves which launch was seen. The latest counting fact of a segment wins, with its `observed_source`. `observed_effort` is not read. A fact that fails a condition changes nothing, the attribution included. No ae command writes `observed` yet.

**Outcomes.** The first closure of the request (`requests::ledger::request_closures`) decides: `reply` is `done`; `cancel` and `retire-request` are `cancelled`, with the closure's summary as the reason; a `retire` of either end is `unfinished`, naming `producer-retired` or `spawner-retired`. With no closure the task is `open` in a registered session and `unfinished` (`session-ended`, censored, no terminal time) in an ended archive. A closure stamped before its opening is clock-skewed: the outcome stands, the duration is unknown.

**Visibility.** A task is visible while its `assign` is. The resume trim's second pass (see [what a resume trim keeps open](#what-a-resume-trim-keeps-open)) keeps closed tasks only within the room the operational hold left, so an old task can still age out; a core before task records trims without that pass. Older cores read the journal unchanged. A core with task records and without the class reads `assign_launch` and `seat-launch` and steps over `assign_role` and `assign_size`. A core before task records also steps over `assign_launch` and the unknown `seat-launch` action, and its trim keeps the `seat-launch` record only as an ordinary line.

## Consuming the stream: snapshot + cursor

An external consumer reads two things and writes nothing: a **snapshot** for where things stand and the **journal from a cursor** for what happened since. Mutations go through the session helpers (`send`, `ask`, `reply`, `state`, …), which verify their caller and write the journal themselves. There is no socket and no daemon.

- **Snapshot.** `ae list --json` (the [digest](../reference/commands.md)) carries `generated_at` and per-field epochs. `generated_at` stamps when the document was built, not when each fact was observed: watchdog facts may be up to one interval *ahead* of it and others come from earlier samples, each under its own freshness rule. A fact ae cannot prove reads `unknown`. There is no per-fact observed-at and no journal cursor in the digest.
- **Cursor.** A position is the file's identity plus a byte offset just past the last *complete* LF-terminated record; never count a torn tail, the next append finishes it. `events::Cursor{generation, offset}` is the in-process form (generation 0 today). To follow, keep the bytes already consumed and prove on each read that the file still starts with exactly those (`events::Held`). Identity alone proves nothing: a same-inode rewrite keeps the inode.
- **Resync from a fresh snapshot** when the file is shorter than the offset, its identity changed, or the prefix differs. A resume trims an over-long journal by writing a new file and leaves a short one alone, so identity changes only when a trim succeeds; decide from the identity, size and prefix evidence, never from "a resume happened". A trim re-terminates every kept line with LF, so retained CRLF framing is not preserved.
- **Weak consumers.** One that keeps no prefix can compare a tail hash or suffix, but that only *detects* some rewrites; a match cannot show the bytes before it are unchanged. Treat it as incomplete detection: when continuity cannot be proven, take a fresh snapshot and replay, or accept that records may be missing and claim no continuity.
- **No atomicity.** The two are read at different instants. Read the cursor, then the snapshot, then replay from the cursor, and expect the replay to repeat facts the snapshot already shows.
- **Position, not key.** A record is identified by its byte range in a known file, never by `ts` and `ref`: `ts` has one-second precision and `ref` is polysemous (above), shared by `ask`, `accept` and `reply` on one request. Because the snapshot carries no cursor, overlap cannot be removed by a key. Refold from the journal, or apply an explicitly idempotent projection (for example the newest declared `state` per actor); never a blanket last-record-wins fold.

## Disk footprint

On resume, ae keeps the newest 1000 lines of `events.jsonl` plus the records listed under [What a resume trim keeps open](#what-a-resume-trim-keeps-open). Between resumes the file can grow by several megabytes.
