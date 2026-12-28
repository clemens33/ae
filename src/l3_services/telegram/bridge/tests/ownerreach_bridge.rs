// Frozen ownerreach addendum. Include at EOF of tgorchonly_spec.rs.
//
// Oracle: ruling A1 of 28 December 2026 and the scope of the bridge. The producers are judged in
// `tests/it` (`ownerreach_*.rs`). This is the other half: the real pass over the sessions, the real
// scope and a loopback Telegram server.
//
// GREEN on `59d56f319`, as a guard on the change: the bridge itself needs none for A1.
mod ownerreach_bridge {
    use super::*;

    const NOTICE: &str = "@harbour:lead — its input box holds unsent text since 21:28 UTC. Check the pane and send or clear that text.";

    /// A row that ae writes for the owner.
    fn notice(reference: &str) -> String {
        let at = crate::time::Timestamp::from_epoch(1_798_405_200);
        let row = crate::tracked::chat_line_for(at, "watchdog", "", reference, NOTICE);
        row.trim_end().to_owned()
    }

    /// Kills: a scope that drops the rows of ae in the journal of the orchestrator, and one that
    /// sends such a row once for each session in it or again after a restart. The own journal of a
    /// session is on the phone only with `also`, so a producer that writes into both is heard twice.
    #[test]
    fn a_notice_in_the_journal_of_the_orchestrator_is_sent_once_in_each_scope() {
        for (tag, scope, is_covered) in [
            ("reach-default", "", false),
            ("reach-also", "also = harbour\n", true),
        ] {
            let root = SpecRoot::new(tag);
            let [orch, harbour] = ["orch", "harbour"].map(|name| root.join(name));
            let ids = [
                "01950000-0000-7000-8000-000000000071",
                "01950000-0000-7000-8000-000000000072",
            ];
            let world = SpecWorld {
                sessions: vec![
                    make_session("orch", orch.clone(), ids[0], true),
                    make_session("harbour", harbour.clone(), ids[1], false),
                ],
                seat: Seat::Held {
                    name: "orch".to_owned(),
                    dir: orch.clone(),
                },
            };
            let mut bridges = BTreeMap::new();
            append_event(&orch, &notice("box-1"));
            let sent = forward_with_config(&root, scope, &world, &mut bridges);
            assert_eq!(sent.len(), 1, "{tag}: one message: {sent:?}");
            assert!(sent[0].contains(NOTICE), "{tag}: {sent:?}");
            // Another pass, and another one after a restart of the bridge.
            for _ in 0..2 {
                let again = forward_with_config(&root, scope, &world, &mut bridges);
                assert!(again.is_empty(), "{tag}: once only: {again:?}");
                bridges.clear();
            }
            append_event(&harbour, &notice("box-2"));
            let own = forward_with_config(&root, scope, &world, &mut bridges);
            assert_eq!(own.len(), usize::from(is_covered), "{tag}: {own:?}");
        }
    }
}
