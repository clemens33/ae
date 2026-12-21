# Claude copy-session prompt fixture

`claude-copy-session-account-2026-12-21-80col.txt` is the prompt Claude Code 2.1.353
draws when a conversation carried to another account is resumed there (an ae
reseat from one Claude account to another), 80 columns, captured 2026-12-21 on a
disposable seat. The account addresses are replaced by `user@example.com`.

| Row | Meaning |
|---|---|
| `✻ Sautéed for 2s · done 12:11 PM` | the finished turn above the prompt |
| 80 × `▔` | the prompt's own full-width rule |
| `This session belongs to another account` | its title |
| `Started as …` / `Logged in as …` | the two accounts |
| `❯ Exit Claude Code` | the DEFAULT selection: a bare Enter exits the tool |
| `Change login` / `Copy to user@example.com and continue` | the other two options |
| `enter to confirm · esc to exit` | the key hint, the LAST non-blank row |

**Load-bearing:** the watchdog names this prompt as a question for the owner
(`DialogKind::AccountSession`) whichever option is selected, and ae answers none
of it: no delivery types into it, and no key is sent. The organization variant
(four options, a "don't ask again" row) is not measured as text.
