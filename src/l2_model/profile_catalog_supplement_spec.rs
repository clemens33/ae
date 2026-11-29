use super::{Fact, facts};
use crate::config::parse_identity;

#[test]
fn no_muse_provider_keeps_the_exact_native_model_claim() {
    let cfg = parse_identity(
        "[profiles]\n\
         absent = muse --model muse-spark-1.3\n\
         after_separator = muse --model muse-spark-1.3 -- --provider\n\
         similar_option = muse --model muse-spark-1.3 --providerish=google\n",
    )
    .expect("valid provider fixtures");

    for name in ["absent", "after_separator", "similar_option"] {
        let profile = facts(&cfg, name, None, None);
        assert_eq!(
            profile.model.known().map(String::as_str),
            Some("muse-spark-1.3"),
            "{name}"
        );
        assert!(matches!(profile.route, Fact::Unknown(_)), "{name}");
        assert_eq!(
            profile.identity.claimed_lab.known().map(String::as_str),
            Some("Meta"),
            "{name}"
        );
    }
}

#[test]
fn unreadable_explicit_muse_provider_cannot_claim_the_bare_model() {
    let cfg = parse_identity(
        "[profiles]\n\
         missing = muse --model muse-spark-1.3 --provider\n\
         empty = muse --model muse-spark-1.3 --provider=\n\
         next_flag = muse --model muse-spark-1.3 --provider --reasoning-effort max\n\
         repeated = muse --model muse-spark-1.3 --provider=meta --provider=google\n",
    )
    .expect("valid provider fixtures");

    for name in ["missing", "empty", "next_flag", "repeated"] {
        let profile = facts(&cfg, name, None, None);
        assert_eq!(
            profile.model.known().map(String::as_str),
            Some("muse-spark-1.3"),
            "{name}"
        );
        assert!(
            matches!(profile.identity.claimed_lab, Fact::Unknown(_)),
            "{name}"
        );
    }
}
