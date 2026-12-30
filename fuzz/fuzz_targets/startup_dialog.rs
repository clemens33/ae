#![no_main]

use ae::watchdog::{DialogKind, TrustVariant, human_prompt_class};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let pane = String::from_utf8_lossy(data);
    for bin in [
        "claude", "codex", "agy", "grok", "muse", "opencode", "gemini", "",
    ] {
        let Some(prompt) = human_prompt_class(&pane, bin) else {
            continue;
        };
        if prompt.kind == DialogKind::Login || bin == "muse" {
            assert!(prompt.trust.is_none());
        }
        if prompt.kind == DialogKind::Login || bin == "muse" || !prompt.warnings.is_empty() {
            assert!(!prompt.dismiss);
            for text in prompt
                .warnings
                .iter()
                .chain([&prompt.question, &prompt.keys])
            {
                assert!(text.chars().count() <= 160);
                assert!(!text.chars().any(|ch| ch.is_control() || ch == '\u{202e}'));
            }
        }
        if !prompt.warnings.is_empty() {
            assert_eq!(bin, "claude");
            assert_eq!(prompt.kind, DialogKind::FolderTrust);
            assert!(prompt.warnings.len() <= 3);
            // A settings block is answerable only with its own variant, a
            // source line that loads `.claude/settings.json` alone, and the
            // raw text of every warning it reports.
            if let Some(trust) = &prompt.trust {
                assert!(matches!(
                    trust.variant,
                    TrustVariant::Settings | TrustVariant::HomeSettings
                ));
                assert!(matches!(
                    trust.block.lines().last(),
                    Some(
                        "Trusting this folder loads .claude/settings.json."
                            | "Trusting this folder loads .claude/settings.json (runs commands)."
                    )
                ));
            }
        }
        // A sighting and a refusal exclude each other, for every tool.
        if let Some(trust) = &prompt.trust {
            assert!(matches!(bin, "claude" | "codex" | "agy"));
            assert_eq!(prompt.kind, DialogKind::FolderTrust);
            assert!(prompt.differs.is_none());
            assert!(!prompt.dismiss);
            assert!(trust.folder.starts_with('/'));
            let settings = matches!(
                trust.variant,
                TrustVariant::Settings | TrustVariant::HomeSettings
            );
            assert_eq!(settings, !prompt.warnings.is_empty());
            if settings {
                assert!(!trust.block.is_empty());
            } else if matches!(trust.variant, TrustVariant::Plain | TrustVariant::Home) {
                assert!(trust.block.is_empty());
            } else {
                // The question about a repository names a second folder.
                assert!(matches!(bin, "claude" | "codex"));
                assert!(trust.block.contains('/'));
            }
        }
    }
});
