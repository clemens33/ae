//! X4. Codex 0.180.0 dialogs, including the wraps at 39 columns.
use super::codex_approval;

#[test]
fn hookstate165_codex_approval_is_the_open_dialog_at_the_bottom() {
    let pick = "› 1. Yes, proceed (y)";
    let end = "  Press enter to confirm or esc to cancel";
    let command = "  Would you like to run the following command?";
    let narrow = "  Would you like to run the following\n  command?";
    let patch = "  Would you like to make the\n  following edits?";
    let mcp = "  Allow the probe MCP server to run\n  tool \"touch\"?";
    let tool = "  › 1. Allow   Run the tool and continue";
    let submit = "  enter to submit | esc to cancel";
    for (ask, choice, footer) in [
        (command, pick, end),
        (narrow, "  1. Yes, proceed (y)\n› 2. Yes, always", end),
        (patch, pick, "  Press enter to confirm or esc to\n  cancel"),
        (mcp, tool, submit),
    ] {
        let frame = format!(
            "{ask}\n\n  Environment: local\n  Reason: Verify?\n\n  $ touch test\n\n{choice}\n  3. No\n\n{footer}\n"
        );
        assert!(codex_approval(&frame), "{frame}");
        for negative in [
            frame.replace(ask, "Would you like to grant these permissions?"),
            frame.replace(choice, ""),
            frame.replace(footer, ""),
            format!("{frame}───────\n› Ask Codex to do anything\n───────"),
        ] {
            assert!(!codex_approval(&negative), "{negative}");
        }
    }
}
