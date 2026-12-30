# Suspected login expiry fixtures

Nobody has captured an expired login yet. Every `reconstructed` file is made
from another screen, and the words of the error are the only observed
login-expiry evidence.

## Claude Code 2.1.330

Both files without a version in their name are RECONSTRUCTED. We adapted the
open composer, foreground, position and lack of a done row from the measured
Claude Code 2.1.330 401 fixture in ../claude-composer/. The empty cursor uses
the 2.1.330 idle fixture. The rule is shortened and history is omitted. Neither
example is a capture of an expired login or a captured third-party session.
There is no credential, identity, original history, or session data here.

## Claude Code 2.1.358

The two `claude-401-*` files are real: the visible screen with its colors at
80x24 and 40x23, captured on 2026-12-30 with a scratch home, a dummy login and
a local stub that answers 401. Only the plan name is changed, to `Claude Pro`.
The error has the sign `∷`, is italic, and wraps with an indent of two.

The two `claude-login-expired-*-2.1.358-reconstructed` files are RECONSTRUCTED
from them: the words of the known error replace the 401 error, wrapped as
2.1.358 wraps, and blank rows fill what the shorter error leaves. That an
expired login looks like the 401 error is INFERRED.

## The fakes

The response fake reads only the rig's scratch fixture. The tmux shim forwards
all operations to the test's own tmux and can fail captures of one named pane.
