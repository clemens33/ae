//! Chat shows a readable interpretation of the advertised reply subset.
use ae::console::{
    lane::{Item, Kind, Lane},
    view::{Printed, Style},
};
use ae::theme::Look;

#[test]
fn webmd_plain_and_dressed_chat_keep_readable_reply_text() {
    let body = concat!(
        "### Readable heading\n\n",
        "**favoured** and *ordinary* plus `inline token`.\n\n",
        "1. first numbered choice\n2. second numbered choice\n\n",
        "- bullet choice\n\n",
        "```text\n**literal code**\n```",
    );
    let lane = Lane {
        items: vec![Item {
            micros: 1_759_500_000_000_000,
            kind: Kind::Said { who: "lead".into() },
            body: body.into(),
            record: None,
        }],
        coverage: vec![],
    };
    let look = Look::read("on", "neutral", "on", "on");
    for style in [Style::PLAIN, Style::resolve(true, Some(look), None, "lead")] {
        let got = Printed::styled(style).step(&lane, 0, true);
        for words in [
            "Readable heading",
            "favoured",
            "ordinary",
            "inline token",
            "first numbered choice",
            "second numbered choice",
            "bullet choice",
            "**literal code**",
        ] {
            assert!(got.contains(words), "{words:?} missing in {got:?}");
        }
        for marker in [
            "### ",
            "**favoured**",
            "*ordinary*",
            "`inline token`",
            "```",
        ] {
            assert!(!got.contains(marker), "raw delimiter {marker:?} in {got:?}");
        }
    }
}
