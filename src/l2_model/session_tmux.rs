//! The launch operation's tmux argv — the sealed builder behind
//! [`crate::transport::run_tmux_op`].
//!
//! The tmux calls the launch path makes: `new-session`, `set-environment`,
//! `split-window`, `new-window`,
//! `respawn-pane`, `select-layout`, `select-pane`, `select-window`, `set-hook`,
//! `bind-key`, `unbind-key`, `set-window-option`.
//!
//! Same shape as [`crate::git`] and for the same reason: the inner vector of
//! [`TmuxArgv`] is private to this module, so no other module can hand the
//! process door an arbitrary tmux command line. Every operation is a variant
//! here, and the variants are the whole surface.
//!
//! Options that a typed builder already covers — pane/window/session
//! `set-option` — are NOT re-spelled here: they go through
//! [`crate::transport::publish_option`], which is the existing door.

use std::path::{Path, PathBuf};

use crate::inventory::ServerId;
use crate::meta::Selector;
use crate::tmux::{
    FOCUS_HOOK, MOUSE_DOWN_STATUS_MENU_ACTION, MOUSE_STATUS_PICKER, MOUSE_STATUS_SESSION,
    MOUSE_STATUS_SETTINGS, MOUSE_STATUS_WINDOW, hotkey_console_shell, hotkey_picker_shell,
    hotkey_reader_shell, mouse_dispatch_literal, server_args, session_target,
    status_picker_command, status_settings_command, tmux_current_format_double_quote,
};

/// The `-P -F` format every pane-creating call here prints.
const PANE_ID_FORMAT: &str = "#{pane_id}";
const STOCK_RIGHT_CLICK_MENU_KEYS: [&str; 5] = [
    "MouseDown3Pane",
    "M-MouseDown3Pane",
    "MouseDown3StatusLeft",
    "M-MouseDown3Status",
    "M-MouseDown3StatusLeft",
];

/// The main layout must never collapse a zoomed pane back into its window.
const LEAD_PAIR_NOT_ZOOMED: &str = "#{==:#{window_zoomed_flag},0}";

/// The resize hook's second guard: no pane in the target window carries the
/// reader stamp. `P:` loops the window's panes, so the loop is empty exactly
/// while no reader exists — and a reader pane's stamp is the only fact read.
const LEAD_PAIR_NO_READER: &str = "#{==:#{P:#{@ae_reader_src}},}";

fn lead_pair_layout_command(pane: &str) -> String {
    format!("select-layout -t {pane} main-vertical")
}

/// The resize hook's condition: unzoomed AND no reader in the window, so a
/// resize can never reflow the reader into the main pane (and closing the
/// reader lets the next resize restore the plain pair).
fn lead_pair_resize_condition() -> String {
    format!("#{{&&:{LEAD_PAIR_NOT_ZOOMED},{LEAD_PAIR_NO_READER}}}")
}

fn lead_pair_layout_if_unzoomed_command(pane: &str) -> String {
    format!(
        "if-shell -F -t {pane} '{}' '{}'",
        lead_pair_resize_condition(),
        lead_pair_layout_command(pane)
    )
}

/// A tmux argv minted ONLY by this module's [`argv`] builder.
pub(crate) struct TmuxArgv(Vec<String>, Option<Vec<String>>);

const GHOSTTY_HYPERLINKS: &str = "xterm-ghostty:hyperlinks";

/// The four spellings tmux resolves to `kill-server`: the name and each of its
/// prefixes that no other command shares (`kill-se` and `kill-s` also match
/// `kill-session`, so tmux rejects them). An alias is matched on the whole first
/// word, so a prefix the guard does not name would still end the server.
const KILL_SERVER_SPELLINGS: [&str; 4] = ["kill-server", "kill-serve", "kill-serv", "kill-ser"];

/// The alias value that refuses a spelling: its first word is not a command,
/// so tmux answers `unknown command: <this text>` on stderr, exits 1 and runs
/// nothing. Inert text: no shell, no process, no format (`#`), no separator
/// (`;`), no escape (`\`, `$`). The exit status is part of the contract: a
/// reaper that reads a refused `kill-server` as success would call a live
/// server dead.
const KILL_SERVER_REFUSAL: &str =
    r#""ae: kill-server refused on an ae server. Stop one session with: ae stop NAME""#;

impl TmuxArgv {
    /// The argv for the transport door to spawn.
    pub(crate) fn as_args(&self) -> &[String] {
        &self.0
    }

    /// A plain query and complete line whose absence permits this write.
    pub(crate) fn if_missing_line(&self) -> Option<(Self, &'static str)> {
        self.1
            .as_ref()
            .map(|query| (Self(query.clone(), None), GHOSTTY_HYPERLINKS))
    }
}

/// Where a split goes, relative to its target pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Split {
    /// `-h` — side by side.
    Horizontal,
    /// `-v` — stacked.
    Vertical,
    /// `-v -b` — stacked, the new pane ABOVE.
    VerticalBefore,
}

/// One tmux command the launch operation runs.
pub(crate) enum Op<'a> {
    /// Append Ghostty's measured hyperlink capability only when absent.
    EnsureHyperlinks,
    /// `show-options -s command-alias` — the listing the kill-server lock reads
    /// before it writes.
    ShowCommandAliases,
    /// Make `spelling` refuse: `set-option -s command-alias[<index>]` in place,
    /// or `set-option -sa command-alias` (tmux fills the first free index) when
    /// `index` is `None`.
    SetCommandAlias {
        index: Option<u32>,
        spelling: &'a str,
    },
    /// `new-session -d -s <name> -c <dir> -P -F '#{pane_id}'` — the session and
    /// its first pane, in one call, printing the pane id rather than asking for
    /// it afterwards.
    NewSession {
        /// The session name.
        name: &'a str,
        /// The first pane's working directory.
        work_dir: &'a str,
    },
    /// `new-session -d -s <name> -c <dir> <command…>` — a DAEMON's own session,
    /// which is not the launch's shape: no `-P -F`, because nothing reads a
    /// pane id back from it, and a command, because the session exists only to
    /// hold that process.
    NewDaemonSession {
        /// The session name — a constant here, never operator input.
        name: &'a str,
        /// The daemon's working directory.
        work_dir: &'a str,
        /// The command the session's one pane runs.
        command: &'a [String],
    },
    /// `set-environment -t <session> <key> <value>`.
    SetEnv {
        session: &'a str,
        key: &'a str,
        value: &'a str,
    },
    /// `set-environment -t <session> -u <key>` — the two Claude Code variables
    /// that stop it starting inside tmux.
    UnsetEnv { session: &'a str, key: &'a str },
    /// `split-window <dir> -t <target> -c <dir> -P -F '#{pane_id}' [command]`.
    SplitWindow {
        target: &'a str,
        work_dir: &'a str,
        split: Split,
        /// The command the new pane runs, or empty for a shell.
        command: &'a [String],
    },
    /// `new-window -d [-b] -t <target> [-n <name>] -c <dir> -P -F '#{pane_id}' [command]`.
    NewWindow {
        /// `<session>:` for "next free index", `<session>:99` for the pinned
        /// monitor window, `<session>:^` with `before` for the first index.
        target: &'a str,
        /// `-b`: insert BEFORE `target`, moving the windows from there up.
        before: bool,
        /// The window name, or empty for tmux's default.
        name: &'a str,
        /// The working directory, or empty to inherit.
        work_dir: &'a str,
        /// The command the new pane runs, or empty for a shell.
        command: &'a [String],
    },
    /// `respawn-pane -k [-c <dir>] -t <pane> <command…>` — replace a pane's
    /// process in place, preserving its pane id, its pane options and its
    /// window's layout. Used for the monitor panes, and by `reseat` to stop a
    /// seat's tool and leave the pane at a shell in the session's work dir.
    RespawnPane {
        pane: &'a str,
        /// The directory the replacement starts in, or empty to inherit.
        work_dir: &'a str,
        /// The command the new process runs, or empty for a shell.
        command: &'a [String],
    },
    /// `select-layout -t <target> <layout>`.
    SelectLayout { target: &'a str, layout: &'a str },
    /// `set-window-option -t <target> main-pane-width 50%` — the lead-pair
    /// window's persistent equal main columns.
    SetLeadPairWidth { target: &'a str },
    /// Apply `main-vertical` to the lead-pair window unless one of its panes
    /// is zoomed.
    SelectLeadPairLayout { pane: &'a str },
    /// `select-pane -t <pane>` — focus.
    SelectPane { pane: &'a str },
    /// `select-pane -t <pane> -d` — make a monitor pane read-only.
    DisablePane { pane: &'a str },
    /// `select-window -t <pane>` — the `focus` helper's window switch, which
    /// `select-pane` alone does not do.
    SelectWindow { pane: &'a str },
    /// `set-hook -t <pane> client-session-changed[0] <guarded focus command>` —
    /// keep a client's view on the lead pane whenever it enters this pane's
    /// session, while the pane still belongs to the captured session id.
    /// `set-hook` takes a target-PANE, so the pane id makes this session-scoped
    /// without a name target (and without prefix matching).
    ///
    /// With `chat` — the window-0 chat's pane and the session uuid it is
    /// stamped with — the hook decides when it FIRES: that pane while it is
    /// still a live, stamped pane of the session's first window (any of its
    /// panes, not only the active one), else the lead.
    SetClientSessionHook {
        session_id: &'a str,
        pane: &'a str,
        chat: Option<(&'a str, &'a str)>,
    },
    /// Remove the session-scoped focus hook when its pane or session identity
    /// cannot be proven. Both touch index 0 alone: the watchdog's wake owns
    /// index 9 of the same hook, and an unindexed write would clear it.
    UnsetClientSessionHook { target: &'a str },
    /// `set-hook -w -t <pane> window-resized <layout command>` — keep the
    /// lead-pair ratio when its window follows a client resize.
    SetLeadPairResizeHook { pane: &'a str },
    /// Replace tmux's root `MouseDown1Status` on an ae-owned server so a
    /// window-range click selects the window without firing the session hook.
    BindMouseDownStatus { picker: &'a str, settings: &'a str },
    /// Bind ae's root `MouseDown3Status` context menu on an ae-owned server.
    BindMouseDownStatusMenu {
        picker: &'a str,
        settings: &'a str,
        /// The words a menu row re-execs ae with.
        launcher: &'a [String],
        menu_mouse: bool,
        menu: bool,
    },
    /// Bind the keyboard-driven picker's root `MouseUp1Status` release.
    BindMouseUpStatus { picker: &'a str, settings: &'a str },
    /// Bind the keyboard-driven picker's root `MouseUp3Status` release.
    BindMouseUpStatusMenu {
        picker: &'a str,
        settings: &'a str,
        /// The words a menu row re-execs ae with.
        launcher: &'a [String],
        menu_mouse: bool,
    },
    /// Remove one stale root binding when the server capability changes.
    UnbindRootKey { key: &'a str },
    /// Bind the fleet picker to mnemonic `prefix a` on an ae-owned server.
    BindPickerHotkey { shell: &'a str },
    /// `split-window -v -b -d -l <size> -t <source> -P -F '#{pane_id}'` — the
    /// READER pane: above its source, detached so the source keeps the
    /// keyboard, no command so the pane's own shell stays under the read-only
    /// snapshot.
    SplitReader { source: &'a str, size: &'a str },
    /// `copy-mode -s <source> -t <target>` — the target shows a frozen
    /// snapshot of the source's screen and history.
    CopyModeFrom { source: &'a str, target: &'a str },
    /// `bind-key -T <table> Wheel{Up,Down}Pane send-keys -X -N 5
    /// scroll-{up,down}` — the ONE no-select mode-table wheel map, replacing
    /// stock's `select-pane; send-keys -X -N 5 scroll-*` pair so a wheel over
    /// a scrolled pane never moves the keyboard.
    BindModeWheel { table: &'a str, up: bool },
    /// `set-hook -p -t <reader> pane-mode-changed '<kill when the mode ends>'`
    /// — `q`/Escape in a focused reader closes it instead of leaving a shell.
    SetReaderCloseHook { reader: &'a str },
    /// Bind the reader toggle to mnemonic `prefix v` on an ae-owned server.
    BindReaderHotkey { shell: &'a str },
    /// Bind one prefix key to a background shell on an ae-owned server: the
    /// console keys (`prefix h` toggle, `prefix H` jump) and the orchestrator
    /// jump (`prefix O`).
    BindConsoleHotkey { key: &'a str, shell: &'a str },
    /// `last-window -t <session>:` — the console toggle's way back.
    LastWindow { session: &'a str },
    /// `swap-window -s <source> -t <target>` — exchange two windows' indices
    /// by window id; pane ids, window ids and names stay where they are. The
    /// console toggle's way of moving a legacy chat to the first index:
    /// `move-window` refuses an occupied index.
    SwapWindow { source: &'a str, target: &'a str },
    /// `rename-session -t <target> <name>` — `ae rename`'s tmux half.
    RenameSession { target: &'a str, name: &'a str },
    /// `set-window-option -t <target> <name> <value>` — the monitor window's
    /// `pane-border-status`.
    SetWindowOption {
        target: &'a str,
        name: &'a str,
        value: &'a str,
    },
    /// `capture-pane -p -J -S -<lines> -E - -t <pane>` — the `peek` helper.
    CapturePane { pane: &'a str, lines: u32 },
    /// A numbered peek can reach past blank rows into the oldest history.
    CaptureHistory { pane: &'a str },
    /// A tool taking over the terminal can enable bracketed paste, enter
    /// the alternate screen or hide the cursor. An unsupported flag is empty.
    InputFlags { pane: &'a str },
}

/// Build the argv for one operation, server selector first.
#[allow(
    clippy::too_many_lines,
    reason = "the tmux argv table: one match arm per operation, kept as one readable dispatch rather than fragmented into per-op builders"
)]
pub(crate) fn argv(server: &ServerId, op: &Op<'_>) -> TmuxArgv {
    let mut args = server_args(server);
    match *op {
        Op::EnsureHyperlinks => {
            args.extend(
                ["set-option", "-sa", "terminal-features", GHOSTTY_HYPERLINKS]
                    .map(ToOwned::to_owned),
            );
        }
        Op::ShowCommandAliases => {
            args.extend(["show-options", "-s", "command-alias"].map(ToOwned::to_owned));
        }
        Op::SetCommandAlias { index, spelling } => {
            match index {
                Some(index) => args.extend(
                    ["set-option".to_owned(), "-s".to_owned()]
                        .into_iter()
                        .chain(std::iter::once(format!("command-alias[{index}]"))),
                ),
                None => {
                    args.extend(["set-option", "-sa", "command-alias"].map(ToOwned::to_owned));
                }
            }
            args.push(format!("{spelling}={KILL_SERVER_REFUSAL}"));
        }
        Op::NewSession { name, work_dir } => {
            args.extend(crate::tmux::new_session_identity_args(name, work_dir));
        }
        Op::NewDaemonSession {
            name,
            work_dir,
            command,
        } => {
            args.extend(["new-session", "-d", "-s", name].map(ToOwned::to_owned));
            if !work_dir.is_empty() {
                args.extend(["-c", work_dir].map(ToOwned::to_owned));
            }
            args.extend(command.iter().cloned());
        }
        Op::SetEnv {
            session,
            key,
            value,
        } => {
            args.extend(["set-environment", "-t"].map(ToOwned::to_owned));
            args.push(session_target(session));
            args.extend([key, value].map(ToOwned::to_owned));
        }
        Op::UnsetEnv { session, key } => {
            args.extend(["set-environment", "-t"].map(ToOwned::to_owned));
            args.push(session_target(session));
            args.extend(["-u", key].map(ToOwned::to_owned));
        }
        Op::SplitWindow {
            target,
            work_dir,
            split,
            command,
        } => {
            args.push("split-window".to_owned());
            match split {
                Split::Horizontal => args.push("-h".to_owned()),
                Split::Vertical => args.push("-v".to_owned()),
                Split::VerticalBefore => {
                    args.push("-v".to_owned());
                    args.push("-b".to_owned());
                }
            }
            args.extend(["-t", target].map(ToOwned::to_owned));
            if !work_dir.is_empty() {
                args.extend(["-c", work_dir].map(ToOwned::to_owned));
            }
            args.extend(["-P", "-F", PANE_ID_FORMAT].map(ToOwned::to_owned));
            args.extend(command.iter().cloned());
        }
        Op::NewWindow {
            target,
            before,
            name,
            work_dir,
            command,
        } => {
            args.extend(["new-window", "-d"].map(ToOwned::to_owned));
            if before {
                args.push("-b".to_owned());
            }
            args.extend(["-t", target].map(ToOwned::to_owned));
            if !name.is_empty() {
                args.extend(["-n", name].map(ToOwned::to_owned));
            }
            if !work_dir.is_empty() {
                args.extend(["-c", work_dir].map(ToOwned::to_owned));
            }
            args.extend(["-P", "-F", PANE_ID_FORMAT].map(ToOwned::to_owned));
            args.extend(command.iter().cloned());
        }
        Op::RespawnPane {
            pane,
            work_dir,
            command,
        } => {
            args.extend(["respawn-pane", "-k"].map(ToOwned::to_owned));
            if !work_dir.is_empty() {
                args.extend(["-c", work_dir].map(ToOwned::to_owned));
            }
            args.extend(["-t", pane].map(ToOwned::to_owned));
            args.extend(command.iter().cloned());
        }
        Op::SelectLayout { target, layout } => {
            args.extend(["select-layout", "-t", target, layout].map(ToOwned::to_owned));
        }
        Op::SetLeadPairWidth { target } => {
            args.extend(
                ["set-window-option", "-t", target, "main-pane-width", "50%"]
                    .map(ToOwned::to_owned),
            );
        }
        Op::SelectLeadPairLayout { pane } => {
            args.extend(
                [
                    "if-shell",
                    "-F",
                    "-t",
                    pane,
                    LEAD_PAIR_NOT_ZOOMED,
                    &lead_pair_layout_command(pane),
                ]
                .map(ToOwned::to_owned),
            );
        }
        Op::SelectPane { pane } => {
            args.extend(["select-pane", "-t", pane].map(ToOwned::to_owned));
        }
        Op::DisablePane { pane } => {
            args.extend(["select-pane", "-t", pane, "-d"].map(ToOwned::to_owned));
        }
        Op::SelectWindow { pane } => {
            args.extend(["select-window", "-t", pane].map(ToOwned::to_owned));
        }
        Op::SetClientSessionHook {
            session_id,
            pane,
            chat,
        } => {
            let guard = format!("if-shell -F -t {pane} \"#{{==:#{{session_id}},{session_id}}}\"");
            let command = match chat {
                None => format!("{guard} \"select-window -t {pane} ; select-pane -t {pane}\""),
                Some((chat, uuid)) => format!(
                    "{guard} {{ if-shell -F -t '{session_id}:^' \
                     \"#{{P:#{{?#{{&&:#{{==:#{{pane_id}},{chat}}},#{{&&:#{{==:#{{@ae_console}},{uuid}}},#{{!=:#{{pane_dead}},1}}}}}},1,}}}}\" \
                     {{ select-window -t {chat} ; select-pane -t {chat} }} \
                     {{ select-window -t {pane} ; select-pane -t {pane} }} }}"
                ),
            };
            args.extend(["set-hook", "-t", pane, FOCUS_HOOK].map(ToOwned::to_owned));
            // ae's dictation sidecar moves no focus.
            args.push(format!(
                "if-shell -F '{}' {{ {command} }}",
                crate::tmux::control::HUMAN_CLIENT
            ));
        }
        Op::UnsetClientSessionHook { target } => {
            args.extend(["set-hook", "-u", "-t", target, FOCUS_HOOK].map(ToOwned::to_owned));
        }
        Op::SetLeadPairResizeHook { pane } => {
            args.extend(
                [
                    "set-hook",
                    "-w",
                    "-t",
                    pane,
                    "window-resized",
                    &lead_pair_layout_if_unzoomed_command(pane),
                ]
                .map(ToOwned::to_owned),
            );
        }
        Op::BindMouseDownStatus { picker, settings } => {
            args.extend(["bind-key", "-T", "root", "MouseDown1Status"].map(ToOwned::to_owned));
            args.extend(left_click_dispatch(picker, settings));
        }
        Op::BindMouseDownStatusMenu {
            picker,
            settings,
            launcher,
            menu_mouse,
            menu,
        } => {
            args.extend(["bind-key", "-T", "root", "MouseDown3Status"].map(ToOwned::to_owned));
            args.extend(right_click_dispatch(
                server, picker, settings, launcher, menu_mouse, menu,
            ));
        }
        Op::BindMouseUpStatus { picker, settings } => {
            args.extend(["bind-key", "-T", "root", "MouseUp1Status"].map(ToOwned::to_owned));
            args.extend(picker_click_dispatch(picker, settings));
        }
        Op::BindMouseUpStatusMenu {
            picker,
            settings,
            launcher,
            menu_mouse,
        } => {
            args.extend(["bind-key", "-T", "root", "MouseUp3Status"].map(ToOwned::to_owned));
            args.extend(right_click_dispatch(
                server, picker, settings, launcher, menu_mouse, true,
            ));
        }
        Op::UnbindRootKey { key } => {
            args.extend(["unbind-key", "-T", "root", key].map(ToOwned::to_owned));
        }
        Op::BindPickerHotkey { shell } => {
            args.extend(
                ["bind-key", "-T", "prefix", "a", "run-shell", "-b", shell].map(ToOwned::to_owned),
            );
        }
        Op::SplitReader { source, size } => {
            args.extend(
                [
                    "split-window",
                    "-v",
                    "-b",
                    "-d",
                    "-l",
                    size,
                    "-t",
                    source,
                    "-P",
                    "-F",
                    PANE_ID_FORMAT,
                ]
                .map(ToOwned::to_owned),
            );
        }
        Op::CopyModeFrom { source, target } => {
            args.extend(["copy-mode", "-s", source, "-t", target].map(ToOwned::to_owned));
        }
        Op::BindModeWheel { table, up } => {
            args.extend(["bind-key", "-T", table].map(ToOwned::to_owned));
            args.extend(
                [
                    if up { "WheelUpPane" } else { "WheelDownPane" },
                    "send-keys",
                    "-X",
                    "-N",
                    "5",
                    if up { "scroll-up" } else { "scroll-down" },
                ]
                .map(ToOwned::to_owned),
            );
        }
        Op::SetReaderCloseHook { reader } => {
            args.extend(
                ["set-hook", "-p", "-t", reader, "pane-mode-changed"].map(ToOwned::to_owned),
            );
            args.push(format!(
                "if-shell -F -t {reader} '#{{==:#{{pane_in_mode}},0}}' 'kill-pane -t {reader}'"
            ));
        }
        Op::BindReaderHotkey { shell } => {
            args.extend(
                ["bind-key", "-T", "prefix", "v", "run-shell", "-b", shell].map(ToOwned::to_owned),
            );
        }
        Op::BindConsoleHotkey { key, shell } => {
            args.extend(
                ["bind-key", "-T", "prefix", key, "run-shell", "-b", shell].map(ToOwned::to_owned),
            );
        }
        Op::LastWindow { session } => {
            args.extend(["last-window", "-t"].map(ToOwned::to_owned));
            args.push(format!("{}:", session_target(session)));
        }
        Op::SwapWindow { source, target } => {
            args.extend(["swap-window", "-s", source, "-t", target].map(ToOwned::to_owned));
        }
        Op::RenameSession { target, name } => {
            args.extend(["rename-session", "-t"].map(ToOwned::to_owned));
            args.push(session_target(target));
            args.push(name.to_owned());
        }
        Op::SetWindowOption {
            target,
            name,
            value,
        } => {
            args.extend(["set-window-option", "-t", target, name, value].map(ToOwned::to_owned));
        }
        Op::InputFlags { pane } => {
            args.extend(
                [
                    "display-message",
                    "-p",
                    "-t",
                    pane,
                    "#{bracket_paste_flag} #{alternate_on} #{cursor_flag}",
                ]
                .map(ToOwned::to_owned),
            );
        }
        Op::CapturePane { pane, .. } | Op::CaptureHistory { pane } => {
            args.extend(["capture-pane", "-p", "-J", "-S"].map(ToOwned::to_owned));
            args.push(if let Op::CapturePane { lines, .. } = op {
                format!("-{lines}")
            } else {
                "-".to_owned()
            });
            args.extend(["-E", "-", "-t", pane].map(ToOwned::to_owned));
        }
    }
    let query = matches!(op, Op::EnsureHyperlinks).then(|| {
        let mut query = server_args(server);
        query.extend(["show-options", "-sv", "terminal-features"].map(ToOwned::to_owned));
        query
    });
    TmuxArgv(args, query)
}

fn format_if(predicate: &str, yes: &str, no: &str) -> String {
    format!("#{{?{predicate},{yes},{no}}}")
}

fn mouse_dispatch(command: String) -> Vec<String> {
    ["run-shell", "-C", "-t", "{mouse}"]
        .map(ToOwned::to_owned)
        .into_iter()
        .chain(std::iter::once(command))
        .collect()
}

fn left_click_dispatch(picker: &str, settings: &str) -> Vec<String> {
    let session = format_if(
        MOUSE_STATUS_SESSION,
        "switch-client -c #{q:client_name} -t #{session_id}",
        "",
    );
    let window = format_if(
        MOUSE_STATUS_WINDOW,
        "select-window -t #{window_id}",
        &session,
    );
    let picker = format_if(MOUSE_STATUS_PICKER, picker, &window);
    mouse_dispatch(format_if(MOUSE_STATUS_SETTINGS, settings, &picker))
}

fn picker_click_dispatch(picker: &str, settings: &str) -> Vec<String> {
    let picker = format_if(MOUSE_STATUS_PICKER, picker, "");
    mouse_dispatch(format_if(MOUSE_STATUS_SETTINGS, settings, &picker))
}

fn fixed_mouse_shell_word(word: &str) -> String {
    mouse_dispatch_literal(&crate::words::shell_quote(word))
}

/// The clicked session's facts, captured by the mouse dispatch that draws its
/// menu. Each is spliced in AFTER every escaping layer, so the format itself
/// crosses no escape and the value it expands to crosses no format.
const CAPTURED: [(&str, &str); 7] = [
    ("AEMENUCLIENTNAME", "#{client_name}"),
    ("AEMENUCLIENTPID", "#{client_pid}"),
    ("AEMENUSESSIONNAME", "#{session_name}"),
    ("AEMENUSESSIONID", "#{session_id}"),
    ("AEMENUPANEID", "#{pane_id}"),
    ("AEMENUSERVERPID", "#{pid}"),
    ("AEMENUSERVERSTART", "#{start_time}"),
];

/// Replace every capture placeholder with the tmux format it stands for.
fn splice_captured(text: &str) -> String {
    let mut out = text.to_owned();
    for (placeholder, format) in CAPTURED {
        out = out.replace(placeholder, format);
    }
    out
}

/// The session-range action that delegates the root draw to the read-only
/// `_session-menu show`.
///
/// The seven captured facts are the SAME placeholders the native Stop row
/// used, each already one shell word; the show step reads the UUID option
/// itself through typed argv, so no mutable option value is ever spliced into
/// this binding. With a launcher present the binding draws NOTHING — the draw
/// happens inside `show`, against the live client and the state directory.
fn session_menu_show_command(launcher: &[String]) -> String {
    let mut argv: Vec<String> = launcher.to_vec();
    argv.extend([crate::cli::SESSION_MENU, crate::session_menu::SHOW].map(ToOwned::to_owned));
    for (flag, (placeholder, _)) in [
        "--client",
        "--client-pid",
        "--session",
        "--session-id",
        "--pane",
        "--server-pid",
        "--server-start",
    ]
    .into_iter()
    .zip(CAPTURED)
    {
        argv.push(flag.to_owned());
        argv.push(placeholder.to_owned());
    }
    let shell = argv
        .iter()
        .map(|word| crate::words::shell_quote(word))
        .collect::<Vec<_>>()
        .join(" ");
    let command = format!("run-shell -b {}", crate::tmux::tmux_double_quote(&shell));
    splice_captured(&mouse_dispatch_literal(&command))
}

/// The session-range action a right-click on a session's status range opens.
///
/// With a launcher, the whole draw is delegated to the read-only
/// `_session-menu show`, which proves the click and can render declared state.
/// Without one, the binding keeps today's direct draw byte for byte: the native
/// Flip row and nothing else.
fn session_menu_command(
    server: &ServerId,
    launcher: &[String],
    action: &str,
    menu_mouse: bool,
) -> String {
    if !launcher.is_empty() {
        return session_menu_show_command(launcher);
    }
    session_menu_native_command(server, action, menu_mouse)
}

/// The no-launcher direct draw: `-x C -y C` on the invoking client, `-t` the
/// clicked pane, the native Flip row as the only row.
///
/// Drawing it writes nothing: the Flip row keeps its own deferred guard, and
/// there is no ae row at all because there is no ae to re-exec.
fn session_menu_native_command(server: &ServerId, action: &str, menu_mouse: bool) -> String {
    let mut shell_words = vec![fixed_mouse_shell_word("tmux")];
    shell_words.extend(
        server_args(server)
            .iter()
            .map(|word| fixed_mouse_shell_word(word)),
    );
    shell_words.push(fixed_mouse_shell_word("display-menu"));
    if menu_mouse {
        shell_words.push(fixed_mouse_shell_word("-M"));
    }
    shell_words.extend(["-O", "-c"].map(fixed_mouse_shell_word));
    shell_words.push("#{q:client_name}".to_owned());
    shell_words.push(fixed_mouse_shell_word("-t"));
    shell_words.push(crate::words::shell_quote("#{pane_id}"));
    shell_words.push(fixed_mouse_shell_word("-T"));
    shell_words.push(crate::words::shell_quote("#{session_name}"));
    shell_words.extend(["-x", "C", "-y", "C"].map(fixed_mouse_shell_word));
    shell_words.extend(["Flip lead/colead panes", "f", action].map(fixed_mouse_shell_word));
    format!(
        "run-shell -b {}",
        tmux_current_format_double_quote(&shell_words.join(" "))
    )
}

fn right_click_dispatch(
    server: &ServerId,
    picker: &str,
    settings: &str,
    launcher: &[String],
    menu_mouse: bool,
    menu_enabled: bool,
) -> Vec<String> {
    let menu = if menu_enabled {
        session_menu_command(server, launcher, MOUSE_DOWN_STATUS_MENU_ACTION, menu_mouse)
    } else {
        String::new()
    };
    let session = format_if(MOUSE_STATUS_SESSION, &menu, "");
    let picker = format_if(MOUSE_STATUS_PICKER, picker, &session);
    mouse_dispatch(format_if(MOUSE_STATUS_SETTINGS, settings, &picker))
}

/// Words run by a status binding before the picker subcommand and client.
///
/// A published core always calls the public pointer, which survives pruning.
/// A checkout bakes every namespace door into the job because tmux owns the
/// job's environment and the last ae session to assert the binding wins.
pub(crate) fn picker_launcher(
    shape: &crate::shape::Shape,
    core: &Path,
    root: &Path,
    config: &Path,
    server: &ServerId,
) -> Vec<String> {
    if let Some(link) = shape.command_link() {
        return vec![link.display().to_string()];
    }
    let mut words = vec![
        "env".to_owned(),
        format!("AE_HOME={}", root.display()),
        format!("CONFIG_FILE={}", config.display()),
    ];
    match server {
        ServerId::Selected(Selector::Name(name)) => {
            words.push(format!("AE_TMUX_SERVER={name}"));
            words.push("AE_TMUX_SERVER_KIND=name".to_owned());
        }
        ServerId::Selected(Selector::Socket(path)) => {
            words.push(format!("AE_TMUX_SERVER={}", path.display()));
            words.push("AE_TMUX_SERVER_KIND=socket".to_owned());
        }
        ServerId::Ambient => {}
    }
    words.push(core.display().to_string());
    words
}

/// The launcher a PUBLISH binds: the command link the publish maintains when
/// it is there, else today's shape-derived form.
///
/// A publish runs as the downloaded core from its temp extraction, so the
/// running shape reads Checkout even for an installed home — binding that
/// shape's form would name a versioned core the version sweep later prunes.
/// The link exists exactly where a publish maintains one; a sandbox or
/// checkout publish without it keeps today's form.
pub(crate) fn publish_launcher(
    shape: &crate::shape::Shape,
    core: &Path,
    root: &Path,
    config: &Path,
    server: &ServerId,
) -> Vec<String> {
    if let Some(link) = publish_link(root) {
        return vec![link.display().to_string()];
    }
    picker_launcher(shape, core, root, config, server)
}

/// The command link a publish onto `root` maintains, when it is there: the one
/// fact that says the target is an installed home, whatever the running shape
/// reads. A sandbox or checkout publish without it has none.
pub(crate) fn publish_link(root: &Path) -> Option<PathBuf> {
    let link = crate::instance::user_home(root)?
        .join(".local")
        .join("bin")
        .join("ae");
    crate::lifecycle::path_exists(&link).then_some(link)
}

/// Whether `server` is the one the kill-server lock guards: the installed
/// instance's own, however a record spells it. A running server is recorded by
/// its socket path, not the name `ae` launched it under, so the proof is the
/// fleet's own socket-identity read ([`crate::fleet_read::SocketPaths`]); an
/// unanswered or unequal server is never guarded. Ambient is the user's tmux;
/// every other selected server is a checkout's, a test's or `ae-dev`'s, and
/// stays killable.
pub(crate) fn kill_lock_guards(
    server: &ServerId,
    sockets: &mut crate::fleet_read::SocketPaths,
) -> bool {
    let own = crate::instance::own_server();
    match server {
        ServerId::Ambient => false,
        ServerId::Selected(_) => *server == own || sockets.proven_same(server, &own),
    }
}

/// The query that reads `server`'s command aliases; `None` for the ambient
/// server, whose aliases belong to its user.
pub(crate) fn kill_lock_query(server: &ServerId) -> Option<TmuxArgv> {
    matches!(server, ServerId::Selected(_)).then(|| argv(server, &Op::ShowCommandAliases))
}

/// The writes that make every [`KILL_SERVER_SPELLINGS`] entry refuse, given the
/// `show-options -s command-alias` listing the query printed.
///
/// tmux resolves an alias by the LOWEST index whose name matches, so a user's
/// own entry for the same spelling would defeat the guard. Per spelling: the
/// lowest same-name entry is overwritten in place (same index, so a repeat is
/// byte-identical and grows nothing); none, and the guard is appended at the
/// first free index. An entry of any other name is never written, and there is
/// no fixed index to collide with one.
pub(crate) fn kill_lock_writes(server: &ServerId, listing: &str) -> Vec<TmuxArgv> {
    if matches!(server, ServerId::Ambient) {
        return Vec::new();
    }
    let entries: Vec<(u32, &str)> = listing.lines().filter_map(alias_entry).collect();
    KILL_SERVER_SPELLINGS
        .iter()
        .map(|spelling| {
            let index = entries
                .iter()
                .filter(|(_, name)| name == spelling)
                .map(|(index, _)| *index)
                .min();
            argv(server, &Op::SetCommandAlias { index, spelling })
        })
        .collect()
}

/// `(index, name)` of one `command-alias[<index>] [\"]<name>=<value>…` listing
/// line; `None` for any other line.
fn alias_entry(line: &str) -> Option<(u32, &str)> {
    let rest = line.trim_start().strip_prefix("command-alias[")?;
    let (index, rest) = rest.split_once(']')?;
    let rest = rest.trim_start();
    let rest = rest.strip_prefix('"').unwrap_or(rest);
    let (name, _) = rest.split_once('=')?;
    Some((index.parse().ok()?, name))
}

/// The server-global status bindings for a positively selected, ae-owned
/// server. Ambient means the user's own root table, which launch never writes.
pub(crate) fn status_bindings_argv(
    server: &ServerId,
    launcher: &[String],
    menu_mouse: bool,
) -> Vec<TmuxArgv> {
    match server {
        ServerId::Ambient => Vec::new(),
        ServerId::Selected(_) => {
            let picker = status_picker_command(launcher);
            let settings = status_settings_command(launcher);
            let hotkey = hotkey_picker_shell(launcher);
            let mut bindings = if menu_mouse {
                vec![
                    argv(
                        server,
                        &Op::BindMouseDownStatus {
                            picker: &picker,
                            settings: &settings,
                        },
                    ),
                    argv(
                        server,
                        &Op::BindMouseDownStatusMenu {
                            picker: &picker,
                            settings: &settings,
                            launcher,
                            menu_mouse,
                            menu: true,
                        },
                    ),
                    argv(server, &Op::BindPickerHotkey { shell: &hotkey }),
                    argv(
                        server,
                        &Op::UnbindRootKey {
                            key: "MouseUp1Status",
                        },
                    ),
                    argv(
                        server,
                        &Op::UnbindRootKey {
                            key: "MouseUp3Status",
                        },
                    ),
                ]
            } else {
                vec![
                    argv(
                        server,
                        &Op::BindMouseDownStatus {
                            picker: "",
                            settings: "",
                        },
                    ),
                    argv(
                        server,
                        &Op::BindMouseDownStatusMenu {
                            picker: "",
                            settings: "",
                            launcher,
                            menu_mouse,
                            menu: false,
                        },
                    ),
                    argv(
                        server,
                        &Op::BindMouseUpStatus {
                            picker: &picker,
                            settings: &settings,
                        },
                    ),
                    argv(
                        server,
                        &Op::BindMouseUpStatusMenu {
                            picker: &picker,
                            settings: &settings,
                            launcher,
                            menu_mouse,
                        },
                    ),
                    argv(server, &Op::BindPickerHotkey { shell: &hotkey }),
                ]
            };
            bindings.extend(
                STOCK_RIGHT_CLICK_MENU_KEYS.map(|key| argv(server, &Op::UnbindRootKey { key })),
            );
            // The mode-table wheel map and the reader toggle ride the SAME
            // server-global input map: launch and upgrade assert them, and
            // doctor judges them, all from this one list. Identical on both
            // capabilities — the no-select wheels do not differ by tmux floor.
            let reader_hotkey = hotkey_reader_shell(launcher);
            for table in ["copy-mode", "copy-mode-vi"] {
                bindings.push(argv(server, &Op::BindModeWheel { table, up: true }));
                bindings.push(argv(server, &Op::BindModeWheel { table, up: false }));
            }
            bindings.push(argv(
                server,
                &Op::BindReaderHotkey {
                    shell: &reader_hotkey,
                },
            ));
            bindings.extend(prefix_hotkeys(server, launcher));
            bindings.extend(view_return_bindings(server));
            bindings.push(argv(server, &Op::EnsureHyperlinks));
            bindings
        }
    }
}

/// The prefix keys that run a background verb for the pressing client: the
/// chat's `h` / `H` and the orchestrator jump's `O`.
fn prefix_hotkeys(server: &ServerId, launcher: &[String]) -> [TmuxArgv; 3] {
    let bind = |key, shell: String| argv(server, &Op::BindConsoleHotkey { key, shell: &shell });
    [
        bind("h", hotkey_console_shell(launcher, false)),
        bind("H", hotkey_console_shell(launcher, true)),
        bind("O", crate::tmux::hotkey_jump_shell(launcher)),
    ]
}

/// The `ae app` pane view's return keys: root-table binds gated on the
/// session's view marker, every other client keeping the key.
fn view_return_bindings(server: &ServerId) -> [TmuxArgv; 2] {
    crate::tmux::VIEW_RETURN_KEYS
        .map(|key| TmuxArgv(crate::tmux::view_return_bind_args(server, key), None))
}

/// One key-table entry `ae doctor` expects on an ae-owned server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ExpectedBinding {
    /// The key table tmux lists it under (`root`, `prefix`).
    pub table: String,
    /// The key name (`MouseDown1Status`, `a`).
    pub key: String,
    /// Whether the entry must be ABSENT — a binding the owner removes because
    /// it belongs to the other server capability.
    pub absent: bool,
    /// Whether the owner's command for this entry names the launcher. A
    /// launcher-less entry (the 3.4 Down pair, navigation only) is
    /// presence-checked; only a launcher-naming one can read as foreign.
    pub names_launcher: bool,
    /// The exact command ae binds, for a launcher-less entry whose command IS
    /// the whole contract: the mode-table wheel map. Doctor matches it exactly,
    /// so stock tmux's `select-pane` pair reads as not-ae instead of Intact.
    /// `None` keeps the presence-only rule.
    pub exact_command: Option<String>,
}

/// The launcher word the expected-set derivation binds with. Distinctive on
/// purpose: the owner's commands also carry the `ae`/`ae-more`/`ae-settings`
/// range names, so a short word like `ae` would read as "names the launcher"
/// on every binding — including the launcher-less 3.4 Down pair.
const SENTINEL_LAUNCHER: &str = "/sentinel/ae-doctor-launcher";

/// The key-table entries `ae doctor` expects on an ae-owned server of the
/// given capability — derived from [`status_bindings_argv`], never a second
/// list.
///
/// Present entries are the `bind-key` rows the owner asserts, each carrying
/// whether its command names the launcher. Absent entries are the owner's
/// `unbind-key` rows for a key ae itself binds under the other capability —
/// the stock-menu removals are hygiene, not ae behavior, so they expect
/// nothing. A bind added to the owner is expected here with no second edit;
/// `the_expected_set_tracks_the_owner` pins the per-capability contract, so
/// the change still lands as a review.
pub(crate) fn expected_status_bindings(menu_mouse: bool) -> Vec<ExpectedBinding> {
    // The server is a dummy and the launcher a sentinel: key names depend on
    // neither, and the sentinel says per binding whether the owner's command
    // names the launcher at all (a 3.4 Down bind carries navigation only).
    let server = ServerId::Selected(Selector::Name("ae".to_owned()));
    let launcher = vec![SENTINEL_LAUNCHER.to_owned()];
    let here = status_bindings_argv(&server, &launcher, menu_mouse);
    let other = status_bindings_argv(&server, &launcher, !menu_mouse);
    let (mut expected, unbound_here) = key_entries(&here);
    let (bound_other, _) = key_entries(&other);
    for (table, key) in unbound_here {
        let stale = expected
            .iter()
            .chain(bound_other.iter())
            .any(|entry| entry.table == table && entry.key == key);
        if stale {
            expected.push(ExpectedBinding {
                table,
                key,
                absent: true,
                names_launcher: false,
                exact_command: None,
            });
        }
    }
    expected
}

/// `(table, key)` pairs, in owner order.
type KeyPairs = Vec<(String, String)>;

/// The entries an argv set binds — each with whether its command names the
/// launcher — and the `(table, key)` pairs it unbinds, in owner order.
fn key_entries(argv: &[TmuxArgv]) -> (Vec<ExpectedBinding>, KeyPairs) {
    let mut bound = Vec::new();
    let mut unbound = Vec::new();
    let root = "root".to_owned();
    for words in argv.iter().map(TmuxArgv::as_args) {
        for (at, window) in words.windows(4).enumerate() {
            let [verb, flag, table, key] = [&window[0], &window[1], &window[2], &window[3]];
            // `-n KEY` is tmux's spelling of `-T root KEY`.
            let (table, key, tail) = match flag.as_str() {
                "-T" => (table, key, at + 4),
                "-n" => (&root, table, at + 3),
                _ => continue,
            };
            if verb == "bind-key" {
                let command = words
                    .iter()
                    .skip(tail)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(" ");
                let names_launcher = command.contains(SENTINEL_LAUNCHER);
                // The mode tables carry ae's whole command as the contract, so
                // their entries are matched exactly; everything else keeps the
                // launcher/presence rules above.
                let exact_command =
                    (table.starts_with("copy-mode") && !names_launcher).then_some(command);
                bound.push(ExpectedBinding {
                    table: table.clone(),
                    key: key.clone(),
                    absent: false,
                    names_launcher,
                    exact_command,
                });
            } else if verb == "unbind-key" {
                unbound.push((table.clone(), key.clone()));
            }
        }
    }
    (bound, unbound)
}

/// The `#{pane_id}` a `-P -F` run printed, or `None` when nothing usable came
/// back.
pub(crate) fn interpret_pane_id(succeeded: bool, stdout: &str) -> Option<String> {
    if !succeeded {
        return None;
    }
    let id = stdout.trim();
    (id.starts_with('%') && id.len() > 1).then(|| id.to_owned())
}

#[cfg(test)]
#[path = "session_tmux/o4jump_bind_spec.rs"]
mod o4jump_bind_spec;

#[cfg(test)]
#[path = "session_tmux/killlock_unit.rs"]
mod killlock_unit;

#[cfg(test)]
#[path = "../../tests/it/aeinstance_p1_launcher.rs"]
mod aeinstance_p1_launcher;

#[cfg(test)]
mod tests {
    use super::*;

    fn words(op: &Op<'_>) -> Vec<String> {
        argv(&ServerId::Ambient, op).as_args().to_vec()
    }

    /// A detached session has no client that gives it a size, and tmux then
    /// takes 80x24: too narrow for the seats beside each other.
    #[test]
    fn a_new_session_is_wide_enough_and_prints_its_full_identity_and_pane() {
        assert_eq!(
            words(&Op::NewSession {
                name: "s",
                work_dir: "/w"
            }),
            vec![
                "new-session",
                "-d",
                "-x",
                "200",
                "-y",
                "50",
                "-s",
                "s",
                "-c",
                "/w",
                "-P",
                "-F",
                "#{session_id} | #{session_created} | #{pid} | #{start_time} | #{pane_id}",
            ]
        );
    }

    #[test]
    fn a_new_window_inserts_before_its_target_only_when_asked() {
        let window = |before| {
            words(&Op::NewWindow {
                target: "=s:^",
                before,
                name: "chat",
                work_dir: "",
                command: &[],
            })
        };
        let tail = ["-t", "=s:^", "-n", "chat", "-P", "-F", "#{pane_id}"];
        assert_eq!(window(false), [&["new-window", "-d"][..], &tail].concat());
        assert_eq!(
            window(true),
            [&["new-window", "-d", "-b"][..], &tail].concat()
        );
    }

    #[test]
    fn the_watchdog_split_is_above_its_target() {
        let cmd = vec!["/m/watchdog".to_owned()];
        assert_eq!(
            words(&Op::SplitWindow {
                target: "%9",
                work_dir: "",
                split: Split::VerticalBefore,
                command: &cmd,
            }),
            vec![
                "split-window",
                "-v",
                "-b",
                "-t",
                "%9",
                "-P",
                "-F",
                "#{pane_id}",
                "/m/watchdog"
            ]
        );
    }

    #[test]
    fn a_monitor_respawn_kills_the_old_process_in_place() {
        let cmd = vec!["/m/events-tail".to_owned()];
        assert_eq!(
            words(&Op::RespawnPane {
                pane: "%9",
                work_dir: "",
                command: &cmd,
            }),
            vec!["respawn-pane", "-k", "-t", "%9", "/m/events-tail"]
        );
    }

    #[test]
    fn a_seat_respawn_names_its_directory_and_runs_the_default_shell() {
        // `reseat`'s stop: no command, so tmux starts the pane's default
        // shell, and `-c` is what leaves that shell in the session's own
        // working copy rather than wherever the dead tool had wandered.
        assert_eq!(
            words(&Op::RespawnPane {
                pane: "%3",
                work_dir: "/w/repo",
                command: &[],
            }),
            vec!["respawn-pane", "-k", "-c", "/w/repo", "-t", "%3"]
        );
    }

    #[test]
    fn a_capture_window_is_the_requested_line_count() {
        assert_eq!(
            words(&Op::CapturePane {
                pane: "%1",
                lines: 120
            }),
            vec![
                "capture-pane",
                "-p",
                "-J",
                "-S",
                "-120",
                "-E",
                "-",
                "-t",
                "%1"
            ]
        );
    }

    #[test]
    fn the_lead_pair_width_is_window_scoped_and_percentage_based() {
        assert_eq!(
            words(&Op::SetLeadPairWidth { target: "%1" }),
            vec!["set-window-option", "-t", "%1", "main-pane-width", "50%"]
        );
    }

    #[test]
    fn the_lead_pair_layout_is_applied_only_while_the_window_is_not_zoomed() {
        assert_eq!(
            words(&Op::SelectLeadPairLayout { pane: "%9" }),
            vec![
                "if-shell",
                "-F",
                "-t",
                "%9",
                "#{==:#{window_zoomed_flag},0}",
                "select-layout -t %9 main-vertical"
            ]
        );
    }

    #[test]
    fn a_session_with_a_window_zero_chat_lands_on_it_only_while_it_is_live() {
        const HUMAN: &str =
            "#{?#{&&:#{client_control_mode},#{==:#{client_termname},ae-dictation}},0,1}";
        let uuid = "0e3c0a4e-7f7e-4c8e-9a3b-2d1f00000001";
        let released = format!(
            "if-shell -F -t %9 \"#{{==:#{{session_id}},$7}}\" \
             {{ if-shell -F -t '$7:^' \
             \"#{{P:#{{?#{{&&:#{{==:#{{pane_id}},%3}},#{{&&:#{{==:#{{@ae_console}},{uuid}}},#{{!=:#{{pane_dead}},1}}}}}},1,}}}}\" \
             {{ select-window -t %3 ; select-pane -t %3 }} \
             {{ select-window -t %9 ; select-pane -t %9 }} }}"
        );
        assert_eq!(
            words(&Op::SetClientSessionHook {
                session_id: "$7",
                pane: "%9",
                chat: Some(("%3", uuid)),
            }),
            vec![
                "set-hook".to_owned(),
                "-t".to_owned(),
                "%9".to_owned(),
                "client-session-changed[0]".to_owned(),
                format!("if-shell -F '{HUMAN}' {{ {released} }}"),
            ]
        );
    }

    #[test]
    fn the_session_focus_hook_targets_the_lead_pane_and_keeps_its_command_one_argv_element() {
        assert_eq!(
            words(&Op::SetClientSessionHook {
                session_id: "$7",
                pane: "%9",
                chat: None,
            }),
            vec![
                "set-hook",
                "-t",
                "%9",
                "client-session-changed[0]",
                concat!(
                    "if-shell -F '#{?#{&&:#{client_control_mode},#{==:#{client_termname},ae-dictation}},0,1}' { ",
                    "if-shell -F -t %9 \"#{==:#{session_id},$7}\" \"select-window -t %9 ; select-pane -t %9\" }",
                )
            ]
        );
        assert_eq!(
            words(&Op::UnsetClientSessionHook { target: "=gone:" }),
            vec![
                "set-hook",
                "-u",
                "-t",
                "=gone:",
                "client-session-changed[0]"
            ]
        );
    }

    #[test]
    fn the_lead_pair_resize_hook_is_window_scoped_and_targets_the_lead_pane() {
        assert_eq!(
            words(&Op::SetLeadPairResizeHook { pane: "%9" }),
            vec![
                "set-hook",
                "-w",
                "-t",
                "%9",
                "window-resized",
                "if-shell -F -t %9 '#{&&:#{==:#{window_zoomed_flag},0},#{==:#{P:#{@ae_reader_src}},}}' 'select-layout -t %9 main-vertical'"
            ]
        );
    }

    /// The LAUNCH apply stays byte-identical: only the resize hook carries the
    /// reader guard, so a launch can never be blocked by a reader (ruling 1c).
    #[test]
    fn the_lead_pair_apply_is_unchanged_and_only_the_resize_hook_guards_the_reader() {
        assert_eq!(
            words(&Op::SelectLeadPairLayout { pane: "%9" }),
            vec![
                "if-shell",
                "-F",
                "-t",
                "%9",
                "#{==:#{window_zoomed_flag},0}",
                "select-layout -t %9 main-vertical"
            ]
        );
    }

    #[test]
    fn the_reader_ops_mint_the_exact_split_snapshot_wheel_and_hook_argv() {
        assert_eq!(
            words(&Op::SplitReader {
                source: "%3",
                size: "60%"
            }),
            vec![
                "split-window",
                "-v",
                "-b",
                "-d",
                "-l",
                "60%",
                "-t",
                "%3",
                "-P",
                "-F",
                "#{pane_id}"
            ]
        );
        assert_eq!(
            words(&Op::CopyModeFrom {
                source: "%3",
                target: "%7"
            }),
            vec!["copy-mode", "-s", "%3", "-t", "%7"]
        );
        assert_eq!(
            words(&Op::BindModeWheel {
                table: "copy-mode",
                up: true
            }),
            vec![
                "bind-key",
                "-T",
                "copy-mode",
                "WheelUpPane",
                "send-keys",
                "-X",
                "-N",
                "5",
                "scroll-up"
            ]
        );
        assert_eq!(
            words(&Op::BindModeWheel {
                table: "copy-mode-vi",
                up: false
            }),
            vec![
                "bind-key",
                "-T",
                "copy-mode-vi",
                "WheelDownPane",
                "send-keys",
                "-X",
                "-N",
                "5",
                "scroll-down"
            ]
        );
        assert_eq!(
            words(&Op::SetReaderCloseHook { reader: "%7" }),
            vec![
                "set-hook",
                "-p",
                "-t",
                "%7",
                "pane-mode-changed",
                "if-shell -F -t %7 '#{==:#{pane_in_mode},0}' 'kill-pane -t %7'"
            ]
        );
        assert_eq!(
            words(&Op::BindReaderHotkey { shell: "'/opt/ae'" }),
            vec![
                "bind-key",
                "-T",
                "prefix",
                "v",
                "run-shell",
                "-b",
                "'/opt/ae'"
            ]
        );
        assert_eq!(
            words(&Op::LastWindow { session: "demo" }),
            ["last-window", "-t", "=demo:"]
        );
        assert_eq!(
            words(&Op::SwapWindow {
                source: "@7",
                target: "@0"
            }),
            ["swap-window", "-s", "@7", "-t", "@0"]
        );
    }

    #[test]
    #[allow(
        clippy::too_many_lines,
        reason = "the two exact capability argv sets are one canonical binding contract"
    )]
    fn the_status_bindings_are_only_minted_for_an_ae_owned_server() {
        let server = ServerId::Selected(crate::meta::Selector::Name("ae".to_owned()));
        let bindings = status_bindings_argv(&server, &["/opt/ae".to_owned()], true);
        assert_eq!(
            bindings.len(),
            21,
            "mouse-aware servers assert Down bindings, remove every stock right-click menu, carry the wheel map, the reader, console and orchestrator-jump hotkeys and the pane view's return keys, and append Ghostty hyperlinks once"
        );
        for (bound, key) in bindings[18..].iter().zip(crate::tmux::VIEW_RETURN_KEYS) {
            assert_eq!(
                bound.as_args(),
                crate::tmux::view_return_bind_args(&server, key)
            );
        }
        assert_eq!(
            bindings[0].as_args(),
            [
                "-L",
                "ae",
                "bind-key",
                "-T",
                "root",
                "MouseDown1Status",
                "run-shell",
                "-C",
                "-t",
                "{mouse}",
                "#{?#{==:#{mouse_status_range},ae-settings},run-shell -b \"'/opt/ae' 'orchestrator' '--settings' '--client' #{q:client_name}\",#{?#{||:#{==:#{mouse_status_range},ae},#{==:#{mouse_status_range},ae-more}},run-shell -b \"'/opt/ae' 'orchestrator' '--popup' '--client' #{q:client_name}\",#{?#{==:#{mouse_status_range},window},select-window -t #{window_id},#{?#{==:#{mouse_status_range},session},switch-client -c #{q:client_name} -t #{session_id},}}}}"
            ]
        );
        assert_eq!(
            &bindings[1].as_args()[..10],
            [
                "-L",
                "ae",
                "bind-key",
                "-T",
                "root",
                "MouseDown3Status",
                "run-shell",
                "-C",
                "-t",
                "{mouse}",
            ]
        );
        let down_right = bindings[1].as_args().last().expect("binding command");
        assert!(down_right.starts_with("#{?#{==:#{mouse_status_range},ae-settings},"));
        assert!(down_right.contains("'--settings' '--client' #{q:client_name}"));
        assert!(down_right.contains("'--popup' '--client' #{q:client_name}"));
        assert!(down_right.contains("#{==:#{mouse_status_range},session}"));
        assert!(
            down_right.contains("'_session-menu' 'show'"),
            "the mouse-aware right-click delegates the draw to the read-only show: {down_right}"
        );
        assert!(
            !down_right.contains("'display-menu'"),
            "the binding no longer draws the root itself: {down_right}"
        );
        assert_eq!(down_right.matches("'--settings'").count(), 1);
        assert_eq!(down_right.matches("'--popup'").count(), 1);
        assert_eq!(
            bindings[2].as_args(),
            [
                "-L",
                "ae",
                "bind-key",
                "-T",
                "prefix",
                "a",
                "run-shell",
                "-b",
                "'/opt/ae' 'orchestrator' '--popup' '--client' #{q:client_name}",
            ]
        );
        assert_eq!(
            bindings[3].as_args(),
            ["-L", "ae", "unbind-key", "-T", "root", "MouseUp1Status"]
        );
        assert_eq!(
            bindings[4].as_args(),
            ["-L", "ae", "unbind-key", "-T", "root", "MouseUp3Status"]
        );
        for (binding, key) in bindings[5..10].iter().zip([
            "MouseDown3Pane",
            "M-MouseDown3Pane",
            "MouseDown3StatusLeft",
            "M-MouseDown3Status",
            "M-MouseDown3StatusLeft",
        ]) {
            assert_eq!(
                binding.as_args(),
                ["-L", "ae", "unbind-key", "-T", "root", key],
                "remove the stock right-click menu for {key}"
            );
        }
        for (index, (table, key, direction)) in [
            ("copy-mode", "WheelUpPane", "scroll-up"),
            ("copy-mode", "WheelDownPane", "scroll-down"),
            ("copy-mode-vi", "WheelUpPane", "scroll-up"),
            ("copy-mode-vi", "WheelDownPane", "scroll-down"),
        ]
        .iter()
        .enumerate()
        {
            assert_eq!(
                bindings[10 + index].as_args(),
                [
                    "-L",
                    "ae",
                    "bind-key",
                    "-T",
                    table,
                    key,
                    "send-keys",
                    "-X",
                    "-N",
                    "5",
                    direction
                ],
                "the no-select wheel map for {table} {key}"
            );
        }
        assert_eq!(
            bindings[14].as_args(),
            [
                "-L",
                "ae",
                "bind-key",
                "-T",
                "prefix",
                "v",
                "run-shell",
                "-b",
                "'/opt/ae' '_reader' '--client' #{q:client_name}",
            ],
            "the reader hotkey rides the same launcher boundary as the picker"
        );
        assert_eq!(
            bindings[17].as_args(),
            [
                "-L",
                "ae",
                "bind-key",
                "-T",
                "prefix",
                "O",
                "run-shell",
                "-b",
                "'/opt/ae' '_orchestrator-jump' '--client' #{q:client_name} --client-pid '#{client_pid}' \
                 --server-pid '#{pid}' --server-start '#{start_time}' \
                 --from '#{session_id}' '#{window_id}' '#{pane_id}'",
            ],
            "the orchestrator jump captures every fact of the press as a live format"
        );
        let keyboard = status_bindings_argv(&server, &["/opt/ae".to_owned()], false);
        assert_eq!(
            keyboard.len(),
            21,
            "keyboard-driven servers bind release, remove every stock right-click menu, carry the wheel map, the reader, console and orchestrator-jump hotkeys and the pane view's return keys, and append Ghostty hyperlinks once"
        );
        assert_eq!(
            keyboard[0].as_args(),
            [
                "-L",
                "ae",
                "bind-key",
                "-T",
                "root",
                "MouseDown1Status",
                "run-shell",
                "-C",
                "-t",
                "{mouse}",
                "#{?#{==:#{mouse_status_range},ae-settings},,#{?#{||:#{==:#{mouse_status_range},ae},#{==:#{mouse_status_range},ae-more}},,#{?#{==:#{mouse_status_range},window},select-window -t #{window_id},#{?#{==:#{mouse_status_range},session},switch-client -c #{q:client_name} -t #{session_id},}}}}"
            ]
        );
        assert_eq!(
            keyboard[1].as_args(),
            [
                "-L",
                "ae",
                "bind-key",
                "-T",
                "root",
                "MouseDown3Status",
                "run-shell",
                "-C",
                "-t",
                "{mouse}",
                "#{?#{==:#{mouse_status_range},ae-settings},,#{?#{||:#{==:#{mouse_status_range},ae},#{==:#{mouse_status_range},ae-more}},,#{?#{==:#{mouse_status_range},session},,}}}"
            ]
        );
        assert_eq!(
            keyboard[2].as_args(),
            [
                "-L",
                "ae",
                "bind-key",
                "-T",
                "root",
                "MouseUp1Status",
                "run-shell",
                "-C",
                "-t",
                "{mouse}",
                "#{?#{==:#{mouse_status_range},ae-settings},run-shell -b \"'/opt/ae' 'orchestrator' '--settings' '--client' #{q:client_name}\",#{?#{||:#{==:#{mouse_status_range},ae},#{==:#{mouse_status_range},ae-more}},run-shell -b \"'/opt/ae' 'orchestrator' '--popup' '--client' #{q:client_name}\",}}"
            ]
        );
        assert_eq!(
            &keyboard[3].as_args()[..10],
            [
                "-L",
                "ae",
                "bind-key",
                "-T",
                "root",
                "MouseUp3Status",
                "run-shell",
                "-C",
                "-t",
                "{mouse}",
            ]
        );
        let up_right = keyboard[3].as_args().last().expect("binding command");
        assert!(up_right.starts_with("#{?#{==:#{mouse_status_range},ae-settings},"));
        assert!(up_right.contains("'--settings' '--client' #{q:client_name}"));
        assert!(up_right.contains("'--popup' '--client' #{q:client_name}"));
        assert!(
            up_right.contains("'_session-menu' 'show'"),
            "a 3.4 release delegates the draw to the same read-only show: {up_right}"
        );
        assert!(
            !up_right.contains("'display-menu'"),
            "with a launcher the binding never draws the root itself: {up_right}"
        );
        assert_eq!(up_right.matches("'--settings'").count(), 1);
        assert_eq!(up_right.matches("'--popup'").count(), 1);
        assert_eq!(
            keyboard[4].as_args(),
            [
                "-L",
                "ae",
                "bind-key",
                "-T",
                "prefix",
                "a",
                "run-shell",
                "-b",
                "'/opt/ae' 'orchestrator' '--popup' '--client' #{q:client_name}",
            ]
        );
        for (binding, key) in keyboard[5..10].iter().zip([
            "MouseDown3Pane",
            "M-MouseDown3Pane",
            "MouseDown3StatusLeft",
            "M-MouseDown3Status",
            "M-MouseDown3StatusLeft",
        ]) {
            assert_eq!(
                binding.as_args(),
                ["-L", "ae", "unbind-key", "-T", "root", key],
                "remove the stock right-click menu for {key}"
            );
        }
        assert_eq!(
            keyboard[14].as_args(),
            [
                "-L",
                "ae",
                "bind-key",
                "-T",
                "prefix",
                "v",
                "run-shell",
                "-b",
                "'/opt/ae' '_reader' '--client' #{q:client_name}",
            ],
            "the reader hotkey is identical on both capabilities"
        );
        for (set, name) in [(&bindings, "mouse-aware"), (&keyboard, "keyboard-driven")] {
            for (at, key, jump) in [(15, "h", ""), (16, "H", " '--jump'")] {
                let want = format!(
                    "-L ae bind-key -T prefix {key} run-shell -b '/opt/ae' '_console'{jump} '--client' #{{q:client_name}}"
                );
                assert_eq!(
                    set[at].as_args().join(" "),
                    want,
                    "{name} console key {key}"
                );
            }
        }
        assert!(
            status_bindings_argv(&ServerId::Ambient, &["/opt/ae".to_owned()], true).is_empty(),
            "an ambient server's root table belongs to its user"
        );
    }

    /// One hyperlinks operation on a selected server, on both menu capabilities.
    /// It is not a key: `expected_status_bindings` stays the key identity.
    /// The entry is its own argv word and contains no comma, because a comma
    /// splits a `terminal-features` element. Ambient stays empty.
    #[test]
    fn the_selected_server_carries_one_ghostty_hyperlinks_op() {
        const ENTRY: &str = "xterm-ghostty:hyperlinks";
        let server = ServerId::Selected(crate::meta::Selector::Name("ae".to_owned()));
        for menu_mouse in [true, false] {
            let bindings = status_bindings_argv(&server, &["/opt/ae".to_owned()], menu_mouse);
            assert_eq!(bindings.len(), 21, "menu_mouse={menu_mouse}");
            let hits: Vec<_> = bindings
                .iter()
                .filter(|binding| binding.as_args().iter().any(|word| word == ENTRY))
                .collect();
            assert_eq!(hits.len(), 1, "menu_mouse={menu_mouse}");
            let op = hits[0].as_args();
            assert!(
                op.iter().all(|word| !word.contains(',')),
                "a comma splits a terminal-features element: {op:?}"
            );
            assert!(
                op.iter()
                    .all(|word| word != "bind-key" && word != "unbind-key"),
                "the feature is not a key binding: {op:?}"
            );
            assert!(
                expected_status_bindings(menu_mouse)
                    .iter()
                    .all(|entry| entry.key != "terminal-features"),
                "menu_mouse={menu_mouse}"
            );
        }
        for menu_mouse in [true, false] {
            assert!(
                status_bindings_argv(&ServerId::Ambient, &["/opt/ae".to_owned()], menu_mouse)
                    .is_empty(),
                "ambient is the user's server"
            );
        }
    }

    /// The context menu is centred on the CLIENT that asked for it, and the
    /// delegated `show` step draws it there. `M`/`S` put it at the mouse, which
    /// is the bottom status line the click happened on, and `0`/`S` is the
    /// fleet picker's own corner.
    #[test]
    fn the_session_context_menu_is_centred_on_its_client_and_the_picker_is_not() {
        let server = ServerId::Selected(crate::meta::Selector::Name("ae".to_owned()));
        let menu = session_menu_command(
            &server,
            &["/opt/ae".to_owned()],
            MOUSE_DOWN_STATUS_MENU_ACTION,
            true,
        );
        assert!(
            !menu.contains("'display-menu'"),
            "with a launcher the binding delegates the draw instead of drawing: {menu}"
        );
        assert!(
            !menu.contains("'-x' 'M'") && !menu.contains("'-y' 'S'"),
            "neither the mouse nor the status line positions the delegated root: {menu}"
        );
        // The show step draws centred through this exact argv builder.
        let drawn = crate::tmux::display_menu_centred_args(
            &ServerId::Ambient,
            "/dev/ttys004",
            "%12",
            &crate::session_menu::minimum_floor_menu(
                "aedev",
                Some(&crate::tmux::menu_run_shell_command(&["apply".to_owned()])),
            ),
            true,
        );
        assert!(
            drawn
                .windows(2)
                .any(|words| words == ["-c", "/dev/ttys004"]),
            "the draw names the invoking client: {drawn:?}"
        );
        assert!(
            drawn.windows(2).any(|words| words == ["-t", "%12"]),
            "the draw acts on the clicked pane: {drawn:?}"
        );
        assert!(
            drawn
                .windows(4)
                .any(|words| words == ["-x", "C", "-y", "C"]),
            "the draw centres on the client: {drawn:?}"
        );
        assert!(
            crate::tmux::display_menu_args(
                &server,
                &crate::tmux::Menu {
                    title: String::new(),
                    title_style: String::new(),
                    items: Vec::new(),
                },
                true
            )
            .windows(4)
            .any(|words| words == ["-x", "0", "-y", "S"]),
            "the fleet picker keeps its bottom-left button"
        );
    }

    /// The Flip row is built by `session_menu::root_menu` now; this binding
    /// test only says the delegated command does not carry it — the exact
    /// action word is pinned where the row is built.
    #[test]
    fn the_delegated_binding_carries_no_menu_row_of_its_own() {
        let server = ServerId::Selected(crate::meta::Selector::Name("ae".to_owned()));
        let menu = session_menu_command(
            &server,
            &["/opt/ae".to_owned()],
            MOUSE_DOWN_STATUS_MENU_ACTION,
            true,
        );
        assert!(
            !menu.contains("Flip lead/colead panes"),
            "the binding hands the whole draw over: {menu}"
        );
        assert!(
            crate::session_menu::root_menu(
                "aedev",
                &[],
                crate::session_menu::Destructive {
                    stop: Some(&crate::tmux::menu_run_shell_command(&["apply".to_owned()])),
                    end: None,
                },
            )
            .items
            .iter()
            .any(|item| item.label == crate::session_menu::FLIP_ROW_LABEL
                && matches!(
                    &item.action,
                    crate::tmux::MenuAction::Run(command)
                        if command == MOUSE_DOWN_STATUS_MENU_ACTION
                )),
            "the row builder holds the byte-identical action word"
        );
    }

    /// The Stop row now lives in the delegated root; what the BINDING must
    /// still guarantee is that it captures today's seven facts, never a user
    /// option and never an action word of its own.
    #[test]
    fn the_binding_keeps_todays_seven_facts_and_never_captures_a_user_option() {
        let server = ServerId::Selected(crate::meta::Selector::Name("ae".to_owned()));
        let menu = session_menu_command(
            &server,
            &["/opt/ae".to_owned()],
            MOUSE_DOWN_STATUS_MENU_ACTION,
            true,
        );
        assert!(
            menu.contains("'_session-menu' 'show'"),
            "the binding names the read-only show step: {menu}"
        );
        for (flag, format) in [
            ("--client", "#{client_name}"),
            ("--client-pid", "#{client_pid}"),
            ("--session", "#{session_name}"),
            ("--session-id", "#{session_id}"),
            ("--pane", "#{pane_id}"),
            ("--server-pid", "#{pid}"),
            ("--server-start", "#{start_time}"),
        ] {
            assert!(
                menu.contains(&format!("{flag}' '{format}'")),
                "{flag} is followed by {format} as its own word: {menu}"
            );
        }
        assert!(
            !menu.contains("AEMENU"),
            "no placeholder survives into the binding: {menu}"
        );
        assert!(
            !menu.contains("@ae_session_uuid"),
            "the binding must never splice the mutable option: {menu}"
        );
        assert!(
            !menu.contains("--uuid") && !menu.contains("--action"),
            "show mints no identity and takes no action: {menu}"
        );
    }

    /// A server ae may not bind gets no row that would re-exec ae at all, and
    /// the empty-launcher draw stays today's native menu byte for byte.
    #[test]
    fn a_menu_without_a_launcher_offers_only_the_native_flip() {
        let server = ServerId::Selected(crate::meta::Selector::Name("ae".to_owned()));
        let menu = session_menu_command(&server, &[], MOUSE_DOWN_STATUS_MENU_ACTION, true);
        assert!(
            !menu.contains("Stop session") && !menu.contains("_session-menu"),
            "no launcher, no ae row: {menu}"
        );
        assert!(menu.contains("'Flip lead/colead panes'"));
        assert!(
            menu.contains("'display-menu'"),
            "the no-launcher path keeps today's direct draw: {menu}"
        );
        assert!(
            menu.contains("'-x' 'C' '-y' 'C'"),
            "the direct draw keeps its centring: {menu}"
        );
    }

    #[test]
    fn picker_launcher_uses_the_public_pointer_or_bakes_the_checkout_namespace() {
        let installed = crate::shape::Shape::Installed {
            home: "/Users/me/.ae".into(),
            version_dir: "/Users/me/.ae/versions/2026.9.34".into(),
            version: "2026.9.34".to_owned(),
        };
        assert_eq!(
            picker_launcher(
                &installed,
                Path::new("/Users/me/.ae/versions/2026.9.34/ae-core"),
                Path::new("/ignored/state"),
                Path::new("/ignored/config"),
                &ServerId::Selected(Selector::Name("ignored".to_owned())),
            ),
            ["/Users/me/.local/bin/ae"]
        );

        let socket = ServerId::Selected(Selector::Socket("/tmp/private.sock".into()));
        assert_eq!(
            picker_launcher(
                &crate::shape::Shape::Checkout,
                Path::new("/work/ae/target/debug/ae"),
                Path::new("/tmp/custom-state"),
                Path::new("/tmp/custom-config"),
                &socket,
            ),
            [
                "env",
                "AE_HOME=/tmp/custom-state",
                "CONFIG_FILE=/tmp/custom-config",
                "AE_TMUX_SERVER=/tmp/private.sock",
                "AE_TMUX_SERVER_KIND=socket",
                "/work/ae/target/debug/ae",
            ]
        );
    }

    #[test]
    fn only_a_pane_id_is_a_pane_id() {
        assert_eq!(interpret_pane_id(true, "%12\n").as_deref(), Some("%12"));
        assert_eq!(interpret_pane_id(true, "no server\n"), None);
        assert_eq!(interpret_pane_id(false, "%12\n"), None);
    }

    /// PIN (b): the expected set per capability — keys, tables, absent flags,
    /// and whether the owner's command names the launcher. The 3.4 Down pair
    /// carries navigation only, so it is presence-checked. An owner change
    /// goes RED here for review.
    #[test]
    fn the_expected_set_tracks_the_owner() {
        let entry = |table: &str, key: &str, absent: bool, names_launcher: bool| ExpectedBinding {
            table: table.to_owned(),
            key: key.to_owned(),
            absent,
            names_launcher,
            exact_command: None,
        };
        let wheel = |table: &str, key: &str, direction: &str| ExpectedBinding {
            table: table.to_owned(),
            key: key.to_owned(),
            absent: false,
            names_launcher: false,
            exact_command: Some(format!("send-keys -X -N 5 {direction}")),
        };
        assert_eq!(
            expected_status_bindings(true),
            vec![
                entry("root", "MouseDown1Status", false, true),
                entry("root", "MouseDown3Status", false, true),
                entry("prefix", "a", false, true),
                wheel("copy-mode", "WheelUpPane", "scroll-up"),
                wheel("copy-mode", "WheelDownPane", "scroll-down"),
                wheel("copy-mode-vi", "WheelUpPane", "scroll-up"),
                wheel("copy-mode-vi", "WheelDownPane", "scroll-down"),
                entry("prefix", "v", false, true),
                entry("prefix", "h", false, true),
                entry("prefix", "H", false, true),
                entry("prefix", "O", false, true),
                entry("root", "F12", false, false),
                entry("root", "C-]", false, false),
                entry("root", "MouseUp1Status", true, false),
                entry("root", "MouseUp3Status", true, false),
            ]
        );
        assert_eq!(
            expected_status_bindings(false),
            vec![
                entry("root", "MouseDown1Status", false, false),
                entry("root", "MouseDown3Status", false, false),
                entry("root", "MouseUp1Status", false, true),
                entry("root", "MouseUp3Status", false, true),
                entry("prefix", "a", false, true),
                wheel("copy-mode", "WheelUpPane", "scroll-up"),
                wheel("copy-mode", "WheelDownPane", "scroll-down"),
                wheel("copy-mode-vi", "WheelUpPane", "scroll-up"),
                wheel("copy-mode-vi", "WheelDownPane", "scroll-down"),
                entry("prefix", "v", false, true),
                entry("prefix", "h", false, true),
                entry("prefix", "H", false, true),
                entry("prefix", "O", false, true),
                entry("root", "F12", false, false),
                entry("root", "C-]", false, false),
            ]
        );
    }
}
