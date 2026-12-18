//! The profiles this release seeds: the one list behind the seeded config, `ae init` and a later
//! built-in profile layer. The seeded `[profiles]` rows are built from it at compile time, so
//! the text and the typed rows cannot drift.

/// One profile `ae init` may offer, tied to the client/executable whose discovery makes it
/// usable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Profile {
    /// Config key under `[profiles]`.
    pub name: &'static str,
    /// Executable looked up through doctor's PATH resolver; also its `[clients]` row.
    pub harness: &'static str,
    /// Model provider when the profile establishes one; `None` means an init proposal cannot
    /// prove provider diversity from the command alone.
    pub provider: Option<&'static str>,
}

macro_rules! seeds {
    ($(($name:literal, $harness:literal, $provider:expr, $command:literal),)+) => {
        /// The seeded profiles, in the order the config writes them.
        pub const PROFILE_CATALOG: &[Profile] = &[
            $(Profile {
                name: $name,
                harness: $harness,
                provider: $provider,
            },)+
        ];

        /// The seeded `[profiles]` rows, one `name = "command"` line each.
        macro_rules! seed_lines {
            () => {
                concat!($($name, " = \"", $command, "\"\n",)+)
            };
        }
        pub(crate) use seed_lines;
    };
}

seeds! {
    ("fable52md", "claude", Some("Anthropic"),
        "claude --permission-mode bypassPermissions --model claude-fable-5-2 --effort medium"),
    ("fable52h", "claude", Some("Anthropic"),
        "claude --permission-mode bypassPermissions --model claude-fable-5-2 --effort high"),
    ("opus55h", "claude", Some("Anthropic"),
        "claude --permission-mode bypassPermissions --model claude-opus-5-5 --effort high"),
    ("opus55x", "claude", Some("Anthropic"),
        "claude --permission-mode bypassPermissions --model claude-opus-5-5 --effort xhigh"),
    ("sonnet55x", "claude", Some("Anthropic"),
        "claude --permission-mode bypassPermissions --model claude-sonnet-5-5 --effort xhigh"),
    ("haiku55h", "claude", Some("Anthropic"),
        "claude --permission-mode bypassPermissions --model claude-haiku-5-5 --effort high"),
    ("astra63x", "codex", Some("OpenAI"),
        "codex --yolo -m gpt-6.3-astra -c model_reasoning_effort=xhigh"),
    ("astra63h", "codex", Some("OpenAI"),
        "codex --yolo -m gpt-6.3-astra -c model_reasoning_effort=high"),
    ("sol62x", "codex", Some("OpenAI"),
        "codex --yolo -m gpt-6.2-sol -c model_reasoning_effort=xhigh"),
    ("sol62h", "codex", Some("OpenAI"),
        "codex --yolo -m gpt-6.2-sol -c model_reasoning_effort=high"),
    ("terra61x", "codex", Some("OpenAI"),
        "codex --yolo -m gpt-6.1-terra -c model_reasoning_effort=xhigh"),
    ("luna6x", "codex", Some("OpenAI"),
        "codex --yolo -m gpt-6-luna -c model_reasoning_effort=xhigh"),
    ("sol62orch", "codex", Some("OpenAI"),
        "codex -m gpt-6.2-sol -c model_reasoning_effort=medium -a never"),
    ("luna6orch", "codex", Some("OpenAI"),
        "codex -m gpt-6-luna -c model_reasoning_effort=xhigh -a never"),
    ("grok47h", "grok", Some("xAI"),
        "grok --always-approve -m grok-4.7 --effort high"),
    ("gemini4neonh", "agy", Some("Google"),
        "agy --dangerously-skip-permissions --model gemini-4-neon-high"),
    ("gemini4hydrogenh", "agy", Some("Google"),
        "agy --dangerously-skip-permissions --model gemini-4-hydrogen-high"),
    ("opencode", "opencode", None,
        "opencode"),
    ("gemini", "gemini", None,
        "gemini"),
    ("emberx", "muse", Some("Meta"),
        "muse --provider meta --model muse-ember-1.0 --reasoning-effort xhigh --contributor-mode off --yolo"),
}
