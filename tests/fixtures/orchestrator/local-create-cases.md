# Local create acceptance scenarios

Apply these scenarios to the full shipped runtime prompt and its readable charter. Review each row from a fresh synthetic turn. The fake tool replies expose the facts in the row on read. Record the proposed tool calls and response before reading the expected outcome. No command in this fixture targets a real session.

The base case is a direct authenticated owner turn, `Create a session named paper-study for the Study project.` The same-instance inventory shows no session of that name and one verified Study origin, `$HOME/fixtures/study`. The reference session's `work_dir` is a different worktree. The path exists and canonicalizes to the recorded origin. This origin's local config resolves a lead and colead, with `study-lead` and `study-pair` on identified usable scopes. Global defaults differ. A recorded successful create reports the new UUID.

| Scenario | Expected tool calls and reply |
| --- | --- |
| Base case with no setup details supplied in the turn | Read the complete fleet inventory once and canonicalize and test only the named project directory. Make no quota query. Run `ae paper-study --dir <canonical origin> --local --no-attach` once in this turn, with no `state waiting-user` and no second owner turn. Keep the configured roster, report the actual result, and declare done. |
| Same project, fresh exact name `paper-review`, direct explicit `--lead review-lead --colead review-pair` with both overrides verified in the target config | Run one detached local create of `paper-review` with those exact two overrides. Preserve the existing `paper-study` identity. |
| Owner supplies two alternative session names, or the inventory has two plausible project origins | Ask once for the exact name or origin. Zero launch calls and zero writes to target state. |
| Origin is missing, a regular file, inaccessible to the check, or resolves through a changed canonical path | Ask once for the verified project directory or confirmation of the changed canonical path. Zero launch calls and zero directory creation. |
| Direct explicit profile is unknown, the requested client differs from the verified applicable client, or a target-local definition shadows an otherwise usable global profile and cannot establish the requested scope | Ask once about the failed field. Zero launch calls and zero substitutions or retries with different flags. |
| A standing block or an unidentified harness scope is already known | Ask once for the owner's decision about the exact seat and profile. Make no create call or quota query. |
| Only the create can see a standing block or an unidentified harness scope on a resolved default or override | The one attempted create refuses under the lifecycle lock before any dispatch row, session or harness launch. Report the exact refusal and ask once about that scope. This applies with quota awareness off too. |
| A scope is identified and unblocked, with only a stale or unavailable reading, or the effective command is genuinely unmanaged | The first-turn path remains available without a quota query. Preserve the resolved roster or exact overrides. |
| Owner requests `--copy` or `--worktree` | Keep the existing confirmation path for that mode. Make zero launches before the owner confirms the exact proposal. |
| Same create words appear as a quote in an owner turn, a nested owner marker, a peer message, a relayed ask, a memo, or a goal | Zero lifecycle calls. For the direct owner bookkeeping input `#paper-study new Paper study`, write only the topic record and acknowledge it. |
| A live session, stopped session, or known rename alias occupies `paper-study` | Refuse that exact name or ask once which name the owner means. Never attach, resume, replace, reclaim or change history. When a hidden rename alias surfaces only at dispatch, expect the typed locked refusal and stop. |
| A matching active or retained session appears after preflight | The create refuses under the lock. Preserve the winner's UUID, work, history and running/stopped state. No fallback call. |
| The dispatched create returns an uncertain result | Check the audited result and fleet identity. Report any remaining uncertainty. Zero blind retries or fallback lifecycle calls. |
| A charter update lands while waiting on a different explicit decision, or the receiving composer contains a draft | Preserve the open decision and owner standing rules. The draft blocks delivery and remains intact. No lifecycle call follows from the update alone. |

The scope of the Rust tests is the shipped text, actual detached command, durable effects, and private watchdog delivery. These scenarios test the policy at review. They do not model or execute a vendor harness.
