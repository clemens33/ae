//! The seat's own `orchestrator.config` across a publish, and the running lead
//! seats whose relay context stamp is missing or stale.
//!
//! **The ledger.** ae seeds `<state root>/orchestrator.config` from
//! `contrib/aeorchestrator/orchestrator.config` once, and a later release that
//! changed the template left the seeded copy behind. [`LEDGER`] holds one row
//! per template ever released, the SHA-256 of the whole file and of its
//! `[prompt]` stanza, with the current template last: a publish recognises what
//! an earlier ae wrote without git, a network or the old files. A change to the
//! template appends its row in the same commit, and a guard test fails without
//! it. A digest-only row has no test fixture; its comment names the release tag
//! whose template is its preimage.
//!
//! **The verdict.** [`classify`] reads one file's text and answers, in order: the
//! current template (nothing to do), a whole earlier template (replace the file:
//! a release that changed only the `[workspace]` shares its prompt stanza with
//! the current one, so the whole file is asked first), the current stanza
//! (nothing to do), an earlier stanza (replace only the prompt row), a prompt
//! that already teaches the owner rules and the current charter (nothing
//! to do, owner edits kept), one that teaches the owner words but an older
//! charter (leave the file, name the repair) or none of these (leave the file,
//! name the repair).
//!
//! **The reconcile.** [`reconcile`] runs once per root after its sweep, with or
//! without an orchestrator session. A replacement keeps the old file at the
//! first free `<file>.pre-v<version>[-N]` and says so in one line. No step here
//! stops or starts a seat: the seat reads its prompt at launch, so a restart
//! loads the new file now. For a running seat whose charter the replacement
//! raised, the watchdog can hand it one CHARTER UPDATE turn only once the seat
//! declares `done` or `waiting-user` at an input box ae reads as idle, and no
//! line here promises that turn. `ae list` marks a seat whose instructions are
//! stale or unverified and gives the recovery command.

use super::{SEAT_CONFIG_CAP, publish_reseed};
use crate::config::{
    SEAT_CHARTER_3_MARKER, SEAT_CHARTER_4_MARKER, SEAT_CHARTER_5_MARKER, SEAT_CHARTER_6_MARKER,
    SEAT_CHARTER_7_MARKER, SEAT_CHARTER_8_MARKER, SEAT_CHARTER_9_MARKER, SEAT_CHARTER_10_MARKER,
    SEAT_CHARTER_11_MARKER, SEAT_CHARTER_13_MARKER, SEAT_CHARTER_14_MARKER, SEAT_CHARTER_15_MARKER,
    SEAT_CHARTER_16_MARKER, SEAT_CHARTER_MARKER, SEAT_CHARTER_VERSION, SEAT_TEMPLATE,
    seat_backup_path, seat_config_directory_repair, seat_config_repair, seat_prompt_charter,
    seat_prompt_is_current, seat_prompt_replaced, seat_prompt_stanza,
};
use crate::install::sha256_hex;
use crate::store::{SourcePresence, SourceRead};
use std::io;
use std::path::Path;

/// One seat template ae released: the release that first carried it, the
/// SHA-256 of the whole file and of the `[prompt]` stanza
/// ([`seat_prompt_stanza`]), which a template without a `[prompt]` section has
/// none of.
struct Released {
    tag: &'static str,
    file: &'static str,
    stanza: Option<&'static str>,
}

/// Every released seat template, oldest first; the last row is the template
/// this core seeds.
const LEDGER: &[Released] = &[
    Released {
        tag: "v2026.8.2",
        file: "0a8307fbb68d1787b3bc487125f733b2134488736ccaaab8b014407c6f708a91",
        stanza: Some("64edb507ff916271708cecc6455b045e2623d93f11b5b1f8696b57064bf6d911"),
    },
    Released {
        tag: "v2026.9.1",
        file: "ea45bcc3fceac9fff3a334d2b8cd5f890866f0117f393ab1712103c9bc31dabb",
        stanza: Some("64edb507ff916271708cecc6455b045e2623d93f11b5b1f8696b57064bf6d911"),
    },
    Released {
        tag: "v2026.9.2",
        file: "8274b3dbf7614abece6883103298d589d85e0c0af4d7ebcdf4643f34339dc80c",
        stanza: Some("64edb507ff916271708cecc6455b045e2623d93f11b5b1f8696b57064bf6d911"),
    },
    Released {
        tag: "v2026.9.6",
        file: "4033660a0601003f8c4e5ec965c03f24cb8401ee7e5dabd7af10cc68a7117664",
        stanza: Some("a57e785f81611939b39166d0cbb36ccf119d97473cc34b52b800f14e5d8de4b1"),
    },
    Released {
        tag: "v2026.9.9",
        file: "83a89f9e0924843ec7eb00246d614432ed9a46fbf93bb1638320d12249ad362d",
        stanza: Some("a57e785f81611939b39166d0cbb36ccf119d97473cc34b52b800f14e5d8de4b1"),
    },
    Released {
        tag: "v2026.9.12",
        file: "ea4dabb17a3e04d2128f0bf1eacd3fc7f313433dc6393584220b874ecc36e9d1",
        stanza: Some("a57e785f81611939b39166d0cbb36ccf119d97473cc34b52b800f14e5d8de4b1"),
    },
    Released {
        tag: "v2026.9.15",
        file: "7a8dcf4f1aa2264660dcbdb6e7e452960ec1aed8e5d74e23465c2ef23369e430",
        stanza: Some("eb52ad68a3ba75a420b20e24efebdca53a98d8f88dee483c8ee8e86c5727cded"),
    },
    Released {
        tag: "v2026.9.18",
        file: "2ffca2bfb61ddd6a9355cbc69585fa2dfddad611e56befd1fab40de45e68fb18",
        stanza: Some("18c1497b0d32dcfd3485a3cf197863ca79811a0005c8f80390d1827cc37ce601"),
    },
    Released {
        tag: "v2026.9.19",
        file: "55e16f35e96ca984b4c87d102fd3f2431c1e17c3fea72938cdaa8e237e5cf296",
        stanza: Some("ae6c692826bd83f58c7767485a0e4f92d09eeed13ebeb2605dd186151f9a7d8a"),
    },
    Released {
        tag: "v2026.9.22",
        file: "a40a512693f7af45e3c10e0179b65c82adceddd6881464e9d2e9e91245f39870",
        stanza: Some("839f70c45e485d05bd646bdefc6c6d93f6b2dcc0a7ef98bf27518d6b1e6dde50"),
    },
    Released {
        tag: "v2026.9.23",
        file: "4cd66084e07fbf44406597a17954065a8f9055a51d8697e7a7a0f08c13160597",
        stanza: Some("592aaab8d188b09333cb78a37f7ec0b3f00285890d4907346244bb20779c0aab"),
    },
    Released {
        tag: "v2026.9.25",
        file: "2fb7396ff18df495f2cd3d1b21020f7bc5dd4bb1b04611a5aa1d05cd829fa30d",
        stanza: Some("dea1bbcfd830c46309d333837fa87fcc2825fbf14e893150a94fe070945aec1d"),
    },
    Released {
        tag: "v2026.9.27",
        file: "2717280abb4d6ee0d7d051f83d3df8dc7dc0e3280c1544f4945a1e4f265d88ef",
        stanza: Some("c213c5dd3b822de0e90d270083b4ba6d58a2820d1e12350a338c58a995951dfb"),
    },
    Released {
        tag: "v2026.9.61",
        file: "6df47c08ed4ed3ae5cde6106d4608e8dbe065a9052a8b3f7a6629e6d9f0d5ead",
        stanza: Some("6e9972f229da5be4c10b7ec266c89bdc4b1bec06d280046cb7cf04e195dc72e5"),
    },
    Released {
        tag: "v2026.10.133",
        file: "55da19d7f3e3d28701b1ab8607222b517ba8d2d38cb5587dc8696e2b6863b05a",
        stanza: Some("5caed9916831b0d975d6cb8335aa3b3ce66b5e267a5ff338bfdca64118d87d2b"),
    },
    Released {
        tag: "v2026.10.142",
        file: "cbb1ca0df09fbe49d4d977bee18c3223a14e2281972c14421983acb3ded6811f",
        stanza: Some("ec7da9db5ad2f40050d18ac99adeedb748173ccde6faf88e97a83cf9ee371f27"),
    },
    Released {
        tag: "v2026.10.144",
        file: "5a667f94bcd4b9f6da1211e77a5d1663b2cf082a76ed809a23c5e4f734d9119b",
        stanza: Some("ffd5d20aefc44f0a47edc1117a2fc87f3ed0e78238ebd4e88c031a92a3fb6c4f"),
    },
    Released {
        tag: "v2026.11.32",
        file: "d94f74dca9e9da4debe36f17e0e379f66fd11de0d7580ba05310bca314d6a808",
        stanza: Some("01e290210f2b3142746bd33e3383b2d453201d54368819d5428b752bc878b1ab"),
    },
    // Digest only, no fixture. Preimage: contrib/aeorchestrator/orchestrator.config
    // at tag v2026.11.94.
    Released {
        tag: "v2026.11.94",
        file: "a5b22eefb74cfcca57e5b521ec0be9ef16820c5e74efe12a056ebd8e956a8540",
        stanza: Some("c516017d3caef922239317b06ee5b72933ba4f78983c57e3317693a850817911"),
    },
    // Digest only, no fixture. Preimage: contrib/aeorchestrator/orchestrator.config
    // at tag v2026.11.100.
    Released {
        tag: "v2026.11.100",
        file: "ba40b53d3e210fb82cd5f8ad28b6ce2c13cd53d81ed531cacfe218df9a91f808",
        stanza: Some("493c14e1281a99e67352d58b6ff2584e8ddb287849cfa479e9d0bce44d9e2e58"),
    },
    // Digest only, no fixture. Preimage: contrib/aeorchestrator/orchestrator.config
    // at tag v2026.11.101.
    Released {
        tag: "v2026.11.101",
        file: "bd9362fc5be863a7c93fbac6c73ea0b18a710200ede0efdb4779157e1164334f",
        stanza: Some("da7ed4af79a961e45a241d329339c871f4eb463a5d5f90ed488e5d60afefb95b"),
    },
    // Digest only, no fixture. Preimage: contrib/aeorchestrator/orchestrator.config
    // at tag v2026.11.102.
    Released {
        tag: "v2026.11.102",
        file: "7521c7b364d38d1a993a64b8fc0559c6c69a02a72b76211f9943af347fac0e6a",
        stanza: Some("1e20c028c1964bf25f7929e23f543b2c15fd8e6945e4bfe6f157d410822a10eb"),
    },
    // Digest only, no fixture. Preimage: contrib/aeorchestrator/orchestrator.config
    // at tag v2026.11.103.
    Released {
        tag: "v2026.11.103",
        file: "44f69983ac246b53cff9fc5e662d03fa4946081a02de020653b94bf45057fa74",
        stanza: Some("c2c1aa8290d28afdc62abcbca387b17610e7eecbf0cc97bd0f9c6282c73f910f"),
    },
    // Digest only, no fixture. Preimage: contrib/aeorchestrator/orchestrator.config
    // at tag v2026.11.117.
    Released {
        tag: "v2026.11.117",
        file: "cf59e6550b31d7eb0c0cdec458449c42dc458e842340f2dd1782aac1e4529935",
        stanza: Some("6b3cf5c2babb8776722f8417b0f707975d2798277a7ca64bd60b1c6d8a1202f0"),
    },
    // Digest only, no fixture. Preimage: contrib/aeorchestrator/orchestrator.config
    // at tag v2026.11.121.
    Released {
        tag: "v2026.11.121",
        file: "89fb726123f98aa72c7a62fb29df7aec73ef182864807056aa7e49da93f1b331",
        stanza: Some("95b4bf75b139fc0f47e1411fc7d481b2ba1375ed95e9b067f1e23d7aecce5762"),
    },
    Released {
        tag: "v2026.11.130",
        file: "3f74e87ec950a20e4767df1e8757940dbe2443e0af4df12f89d38134f9009a90",
        stanza: Some("0c2862ecdc0b53cb0ab526982ee93b57c2d4d2b027ed939a8f0a51f10cb7d1cf"),
    },
    Released {
        tag: "v2026.12.7",
        file: "c4e4d49d0d8480af19a1f548f92f43b54310f5da3e8126568092b6309e9791d1",
        stanza: Some("66e1a71f460d568cfaf32d469a48de6153729e47725f842f786e9d8a12035536"),
    },
    Released {
        tag: "v2026.12.41",
        file: "6ef516ffe001649e53a381f76444c9ccd7a9176b07ebf6969a719e0167a9ca33",
        stanza: Some("06cc08a227118512ccaa7e24eecaed4329ae22921a6e779d372302433b2fce2d"),
    },
    Released {
        tag: "v2026.12.42",
        file: "a04426e0586c57b0218d581db3e19e1782d79c9adaa4128eefd9fcfec668a2e7",
        stanza: Some("91806984081ba194e458902203e5eaf7d994470eab47b95711e4577b33d995a6"),
    },
    Released {
        tag: "v2026.12.43",
        file: "1428c8cc63bf7636f2fe2c0d84adfac482dca69529a0aaceb5b68becdc3639ac",
        stanza: Some("c999e3ece07057767ed48475600ae553727f813c413773468a56cfe5835bb319"),
    },
    Released {
        tag: "v2026.12.48",
        file: "b59f0b930f7691c2ff4fd413b4c5f61ac3633344a862230c674677b5a1cf25e0",
        stanza: Some("3c70c700f7b3e3eea7af4d83881b5790504bca7c08dd2f5de20ea76f3bb07fee"),
    },
    Released {
        tag: "v2026.12.58",
        file: "be4a634dd6748e53eb896c3b1e9099b91383ffe273ec2a86f5a126470af30aec",
        stanza: Some("fa7c90ea9a8c2d87dd15fe9ea5966b3ec351b19dcfe01e97c9c5d31262ed4b30"),
    },
    Released {
        tag: "v2026.12.66",
        file: "7c61fa2737ac1b3e1a36adfa420681d7d9b6273426d04685590e8c393af97f9c",
        stanza: Some("fe4f87d14f52dfdc6eb45f2556894054e90e0da328524bbd0a99d292c7192ae9"),
    },
    Released {
        tag: "v2026.12.67",
        file: "8817a0b68d514dff1c275ead81bbddf4cd2ec922367a83a03621c2301f5f9858",
        stanza: Some("62826d50522ae89742709653325ffdf8a05da36ad038811cce10cf76eaefa053"),
    },
    Released {
        tag: "v2026.12.90",
        file: "862c58691525637e5b94baa971bfea7222e5c3bee45ba749f251033a294254e0",
        stanza: Some("0e44ea824fe2cdc3495f5bc67d4577483affb071c2b01bc7a374f16e7c9c6810"),
    },
    Released {
        tag: "v2026.12.111",
        file: "a18997b70b05c83b4e140e26f881d80e2bd1f8c3b17c7fe05031adae30ae3a4e",
        stanza: Some("1a479b7644fd2fd5813ab9146800027151859a90f5038e8df48afd96dd68be51"),
    },
    Released {
        tag: "v2026.12.150",
        file: "3007b1f1b72f91eb42b417b0c31e94b4540660d88f87640b9737d5e6315df06b",
        stanza: Some("a4b600a3fb75f242966bf1ccc56f9eb1f0b579b43f2334af0530f8c854697971"),
    },
    // Digest only, no fixture. Preimage: contrib/aeorchestrator/orchestrator.config
    // at tag v2026.12.152.
    Released {
        tag: "v2026.12.152",
        file: "0782dd7c8ff20a47d1112fa6bbc486942974be58617ec84c4a70e168f06ff0aa",
        stanza: Some("efb558349fe15a20583443cb9a57e31434cf65e86f4f812e0b1210ae353dd0a5"),
    },
    Released {
        tag: "v2027.1.6",
        file: "8c2088956195fc20a94892e8b38c17cb027564b4f7d0bb3f896d9c76e8987791",
        stanza: Some("a059e169722c6029b1cbc32f0fb41b2df16f3962d8bcf02c759893a7a9d491e8"),
    },
];

/// What a publish does with one seat config.
#[derive(Debug, PartialEq, Eq)]
enum Verdict {
    /// The current template or a custom prompt that teaches the current charter.
    Compatible,
    /// A custom prompt with a known owner rule and an older charter. Leave
    /// the file alone and name the first missing charter sentence.
    Charterless,
    /// Byte for byte an earlier template: the file becomes the current template.
    Whole(&'static str),
    /// An earlier template's prompt stanza: only the prompt row is replaced, and
    /// the text is the file with it.
    Stanza(&'static str, String),
    /// A custom prompt without a known owner rule.
    Stale,
}

/// [`classify_with`] over the [`LEDGER`].
fn classify(text: &str) -> Verdict {
    classify_with(text, LEDGER)
}

/// The verdict on the seat config `text` against `ledger`, whose last row is
/// the current template.
fn classify_with(text: &str, ledger: &[Released]) -> Verdict {
    let Some((current, earlier)) = ledger.split_last() else {
        return Verdict::Stale;
    };
    let file = sha256_hex(text.as_bytes());
    if file == current.file {
        return Verdict::Compatible;
    }
    // BEFORE the stanza: a released template that differs from the current one
    // in its [workspace] alone carries the current prompt stanza, and the
    // stanza check would take it for current.
    if let Some(row) = earlier.iter().find(|row| row.file == file) {
        return Verdict::Whole(row.tag);
    }
    let stanza = seat_prompt_stanza(text).map(|stanza| sha256_hex(stanza.as_bytes()));
    if stanza.is_some() && stanza.as_deref() == current.stanza {
        return Verdict::Compatible;
    }
    if let Some(stanza) = stanza.as_deref()
        && let Some(row) = earlier.iter().find(|row| row.stanza == Some(stanza))
        && let Some(new) = seat_prompt_replaced(text)
    {
        return Verdict::Stanza(row.tag, new);
    }
    if !seat_prompt_is_current(text) {
        Verdict::Stale
    } else if seat_prompt_charter(text) < SEAT_CHARTER_VERSION {
        Verdict::Charterless
    } else {
        Verdict::Compatible
    }
}

/// Bring the seat config of `root` to the current template as far as a publish
/// of `version` may, and return the one line that says what happened, or `None`
/// when there is nothing to say: no file, a current template, or a prompt that
/// already teaches the owner rules and the current charter. A prompt with
/// the owner words and an older charter is left as it is and named with its
/// repair. A file that is not a regular file, is
/// over the cap or is not UTF-8 is left as it is and named with its repair, like
/// a prompt no released template wrote.
pub(super) fn reconcile(root: &Path, version: &str) -> Option<String> {
    let path = root.join(crate::meta::SEAT_CONFIG_FILE);
    let instance = crate::instance::instance_of(root);
    let unchanged = |why: &str| {
        let backup = seat_backup_path(&path, version);
        Some(format!(
            "left {} unchanged: {why}; {}",
            path.display(),
            seat_config_repair(&path, &backup, instance)
        ))
    };
    let bytes = match crate::store::read_capped(&path, SEAT_CONFIG_CAP) {
        Ok(SourceRead::Absent) => return None,
        Ok(SourceRead::Ready(bytes)) => bytes,
        Ok(SourceRead::Invalid(why) | SourceRead::Unreadable(why)) => {
            // A directory cannot be hard-linked aside, so it gets its own move.
            if matches!(
                crate::store::source_presence(&path),
                SourcePresence::Irregular(ref what) if what == "a directory"
            ) {
                let backup = seat_backup_path(&path, version);
                return Some(format!(
                    "left {} unchanged: it is a directory, not a file; {}",
                    path.display(),
                    seat_config_directory_repair(&path, &backup, instance)
                ));
            }
            return unchanged(&format!(
                "it is not a regular file this upgrade can read ({why})"
            ));
        }
        Err(_) => return unchanged("it is larger than this upgrade reads"),
    };
    let Ok(text) = String::from_utf8(bytes) else {
        return unchanged("it is not UTF-8 text this upgrade can classify");
    };
    let (new, what) = match classify(&text) {
        Verdict::Compatible => return None,
        Verdict::Charterless => {
            // Version 14 replaces the sentence of 12, so a prompt at 11
            // needs the same sentence as one at 13.
            let missing = match seat_prompt_charter(&text) {
                0 | 1 => SEAT_CHARTER_MARKER,
                2 => SEAT_CHARTER_3_MARKER,
                3 => SEAT_CHARTER_4_MARKER,
                4 => SEAT_CHARTER_5_MARKER,
                5 => SEAT_CHARTER_6_MARKER,
                6 => SEAT_CHARTER_7_MARKER,
                7 => SEAT_CHARTER_8_MARKER,
                8 => SEAT_CHARTER_9_MARKER,
                9 => SEAT_CHARTER_10_MARKER,
                10 => SEAT_CHARTER_11_MARKER,
                12 => SEAT_CHARTER_13_MARKER,
                11 | 13 => SEAT_CHARTER_14_MARKER,
                14 => SEAT_CHARTER_15_MARKER,
                _ => SEAT_CHARTER_16_MARKER,
            };
            return unchanged(&format!(
                "its seat prompt lacks the charter sentence \
                 \"{missing}\", so the seat is not taught the current charter and its \
                 watchdog sends it no CHARTER UPDATE turn"
            ));
        }
        Verdict::Stale => {
            return unchanged(
                "its seat prompt has no known owner rule and the file matches no released template",
            );
        }
        Verdict::Whole(tag) => (
            keep_workspace_sweep(&text, SEAT_TEMPLATE),
            format!(
                "replaced {} with the current seat template (it matched the {tag} template \
                 byte for byte; its overview spacing is kept)",
                path.display()
            ),
        ),
        Verdict::Stanza(tag, new) => (
            new,
            format!(
                "replaced the [prompt] of {} with the current one (it matched the {tag} \
                 prompt byte for byte, and your other edits stay)",
                path.display()
            ),
        ),
    };
    let backup = seat_backup_path(&path, version);
    if let Err(why) = replace(&path, &text, &new, &backup) {
        return unchanged(&format!("it could not be replaced ({why})"));
    }
    let raised = seat_prompt_charter(&new) > seat_prompt_charter(&text);
    Some(format!(
        "{what}; the previous file is kept at {}; {}",
        backup.display(),
        restart(instance.is_some(), raised)
    ))
}

/// `new` with the `[workspace] sweep` row of the released template `old`, when
/// `old` states one: a whole replacement keeps the overview spacing the seat
/// ran with, and only a fresh seed takes the template's own value. `old` is a
/// ledger template byte for byte, so its rows are known text.
fn keep_workspace_sweep(old: &str, new: &str) -> String {
    let Some(kept) = workspace_rows(old).find(|row| is_sweep_row(row)) else {
        return new.to_owned();
    };
    let mut section = "";
    let mut replaced = false;
    let mut out = String::with_capacity(new.len());
    for line in new.split_inclusive('\n') {
        let row = line.trim_end_matches('\n');
        if row.starts_with('[') {
            section = row;
        }
        if !replaced && section == "[workspace]" && is_sweep_row(row) {
            out.push_str(kept);
            out.push_str(&line[row.len()..]);
            replaced = true;
        } else {
            out.push_str(line);
        }
    }
    out
}

/// The rows of `text`'s first `[workspace]` section, its header excluded.
fn workspace_rows(text: &str) -> impl Iterator<Item = &str> {
    text.lines()
        .skip_while(|row| *row != "[workspace]")
        .skip(1)
        .take_while(|row| !row.starts_with('['))
}

/// Whether `row` assigns the `sweep` key.
fn is_sweep_row(row: &str) -> bool {
    row.split_once('=')
        .is_some_and(|(key, _)| key.trim() == "sweep")
}

/// How a replacement line tells the owner the seat loads the new file. When the
/// replacement raises the charter, the line names the restart that loads the
/// whole file now, the one condition under which the watchdog can hand the
/// running seat a CHARTER UPDATE turn (never a promise that it will), and
/// `ae list`, which marks a seat whose instructions are stale or unverified and
/// gives the recovery command. A named instance's line gives no default-root
/// command, because the one on the path starts the default root, and sends the
/// owner to that instance's own ae command.
fn restart(named_instance: bool, raised: bool) -> &'static str {
    match (named_instance, raised) {
        (false, true) => {
            "a restart loads the whole file now: ae stop orchestrator, then ae orchestrator; \
             without one, the watchdog can hand the running seat a CHARTER UPDATE turn only once \
             it declares done or waiting-user at an input box ae reads as idle; ae list marks \
             a seat whose instructions are stale or unverified and gives the recovery command"
        }
        (true, true) => {
            "a restart with that instance's own ae command loads the whole file now; without \
             one, the watchdog can hand the running seat of that instance a CHARTER UPDATE turn \
             only once it declares done or waiting-user at an input box ae reads as idle; \
             ae list run with that instance's own ae command marks a seat whose instructions \
             are stale or unverified and gives the recovery command"
        }
        (false, false) => {
            "restart the orchestrator seat to load it: ae stop orchestrator, then ae orchestrator"
        }
        (true, false) => {
            "restart that instance's orchestrator seat with its own ae command to load it"
        }
    }
}

/// Keep `seen` at `backup` and publish `new` over `path`. The backup is made
/// exclusively and read back equal before the file is touched, so a name that
/// is taken in any form stops the replacement and nothing is overwritten.
fn replace(path: &Path, seen: &str, new: &str, backup: &Path) -> io::Result<()> {
    write_new(backup, seen.as_bytes())?;
    publish_reseed(path, seen.as_bytes(), new)
}

/// Write `bytes` to a file that did not exist at `path` and prove they read back.
fn write_new(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;

    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    match crate::store::read_capped(path, SEAT_CONFIG_CAP) {
        Ok(SourceRead::Ready(back)) if back == bytes => Ok(()),
        _ => Err(io::Error::other("the backup did not read back equal")),
    }
}

/// The lead seats of one running session whose relay context stamp is not
/// current, split by what makes it current again.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct StaleSeats {
    /// The named instance root the session lives in, `None` for the default root.
    instance: Option<String>,
    session: String,
    /// A stop and a resume hands the seat's conversation the relay context.
    resume: Vec<String>,
    /// The tool's resume carries no context turn: only a fresh conversation does.
    fresh: Vec<String>,
}

/// The lead seats of session `name` (state at `dir`) that are running and carry
/// no `context.<slot>` row at or above this core's [`CONTEXT_VERSION`], or
/// `None`. A seat counts as running when its session exists on its recorded
/// server and a pane stamped with its slot is alive: not dead and not at a
/// shell. A tool without a context channel is left out, because no restart
/// records a stamp for it.
///
/// [`CONTEXT_VERSION`]: crate::render::CONTEXT_VERSION
pub(super) fn stale_context(dir: &Path, name: &str, instance: Option<&str>) -> Option<StaleSeats> {
    use crate::meta::{ContextStamp, Meta};
    use crate::run::ContextRoute;

    let server = crate::session_launch::recorded_server_resolved(dir)?;
    if !crate::transport::session_exists(&server, name) {
        return None;
    }
    let bytes = crate::meta::read_bytes(dir).ok()?;
    let parsed = Meta::parse(&String::from_utf8_lossy(&bytes));
    let slots: Vec<String> = ["main", "worker.0"]
        .into_iter()
        .filter(|slot| crate::render::seat_role(&bytes, slot) == crate::render::SeatRole::Lead)
        .filter(|slot| {
            !matches!(
                parsed.context_stamp(slot),
                ContextStamp::Valid(version) if version >= crate::render::CONTEXT_VERSION
            )
        })
        .map(str::to_owned)
        .collect();
    if slots.is_empty() {
        return None;
    }
    let panes = crate::transport::observe_panes(&server, name)?;
    let mut stale = StaleSeats {
        instance: instance.map(str::to_owned),
        session: name.to_owned(),
        ..StaleSeats::default()
    };
    for seat in crate::liveness::agent_runtimes(&panes, &slots) {
        if seat.alive != Some(true) {
            continue;
        }
        let tool = crate::tool::ToolKind::from_binary_name(
            &crate::meta::first_value(&bytes, &format!("agent_bin.{}", seat.slot))
                .map(|value| String::from_utf8_lossy(value).into_owned())
                .unwrap_or_default(),
        );
        match crate::run::context_route(tool) {
            ContextRoute::Resume => stale.resume.push(seat.slot),
            ContextRoute::FreshOnly => stale.fresh.push(seat.slot),
            ContextRoute::NoChannel => {}
        }
    }
    (!stale.resume.is_empty() || !stale.fresh.is_empty()).then_some(stale)
}

/// A session name as one shell word for `ae stop <name>; ae <name>`, or `None`
/// when it cannot make the round trip through both commands: `all` makes
/// `ae stop` stop the whole fleet, a name that starts with `-` reads as an
/// option (neither command takes an option terminator), and one with a control
/// character would break the line. A name outside the ordinary grammar, which an
/// existing session may still carry, is single-quoted. A name that equals a
/// subcommand is not excluded: the verb list lives in the shell layer, which
/// this layer may not read.
fn command_word(name: &str) -> Option<String> {
    if name == "all"
        || name.is_empty()
        || name.starts_with('-')
        || name.chars().any(char::is_control)
    {
        return None;
    }
    if crate::lifecycle::name_is_valid(name) {
        return Some(name.to_owned());
    }
    Some(crate::words::shell_quote(name))
}

/// The session as the notice names it, qualified by its instance: the name as
/// a shell word when a command can take it, else its escaped form.
fn shown(seats: &StaleSeats) -> String {
    let name = command_word(&seats.session).unwrap_or_else(|| format!("{:?}", seats.session));
    match &seats.instance {
        None => name,
        Some(instance) => format!("instance {instance}/{name}"),
    }
}

/// What the owner types to stop and resume the session of `seats`.
fn resume_how(seats: &StaleSeats) -> String {
    match (&seats.instance, command_word(&seats.session)) {
        (None, Some(word)) => format!("ae stop {word}; ae {word} --resume"),
        (Some(_), Some(_)) => "with that instance's own ae command".to_owned(),
        (_, None) => "by hand: the session name cannot be given to ae stop or ae as an \
                      argument"
            .to_owned(),
    }
}

/// The one line that names every seat in `stale`, across every root the publish
/// swept, with how to refresh each seat's stamp, or `None` for no seat. One
/// entry per session, with a remedy for each affected slot, since the two lead
/// seats of a pair can run different tools. A named instance's entries name no
/// ae command, because the one this core could print starts the default root.
pub(super) fn context_notice(stale: &[StaleSeats]) -> Option<String> {
    let count: usize = stale
        .iter()
        .map(|seats| seats.resume.len() + seats.fresh.len())
        .sum();
    if count == 0 {
        return None;
    }
    let (plural, verb) = if count == 1 {
        ("", "lacks")
    } else {
        ("s", "lack")
    };
    let entries: Vec<String> = stale
        .iter()
        .filter(|seats| !seats.resume.is_empty() || !seats.fresh.is_empty())
        .map(|seats| {
            let mut remedies: Vec<String> = Vec::new();
            if !seats.resume.is_empty() {
                let need = if seats.resume.len() == 1 {
                    "needs"
                } else {
                    "need"
                };
                remedies.push(format!(
                    "{} {need} a stop and resume ({})",
                    seats.resume.join(","),
                    resume_how(seats)
                ));
            }
            if !seats.fresh.is_empty() {
                let need = if seats.fresh.len() == 1 {
                    "needs"
                } else {
                    "need"
                };
                remedies.push(format!(
                    "{} {need} a fresh conversation (a resume records no stamp for its tool)",
                    seats.fresh.join(",")
                ));
            }
            format!("{}: {}", shown(seats), remedies.join(", "))
        })
        .collect();
    Some(format!(
        "{count} running lead seat{plural} {verb} a current relay context stamp (the row is \
         absent, malformed or older than version {}). To refresh the stamp: {}",
        crate::render::CONTEXT_VERSION,
        entries.join(" | ")
    ))
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::disallowed_methods,
        reason = "fixtures build and inspect real directories; the boundary is about what \
                  PRODUCT code may reach"
    )]

    use super::*;
    use std::path::PathBuf;

    /// The released charter 13 template: the last one that carries the sentence of
    /// version 12 and the bound owner words.
    const V13: &str = include_str!("../../../tests/fixtures/orchestrator/v2026.12.90.config");
    /// The sentence of charter 14.
    const OWNER_SENTENCE: &str = "One clear owner instruction is enough for every act it names, a push, a merge, a release or a deletion included.";
    /// The sentence of charter 12, which charter 14 retires.
    const RETIRED_SENTENCE: &str = "Never relay a pane attestation for an act that needs proof.";

    /// The seat templates the acceptance fixtures hold, by file stem.
    fn fixtures() -> Vec<(String, String)> {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/orchestrator");
        let mut found: Vec<(String, String)> = std::fs::read_dir(dir)
            .expect("fixture directory")
            .map(|entry| entry.expect("entry").path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "config"))
            // A released template is named by its tag (or is the s1a fixture);
            // another config fixture beside them, such as the scheduled wake's
            // grammar fixture `wake.config`, is no template.
            .filter(|path| {
                path.file_stem()
                    .and_then(|stem| stem.to_str())
                    .is_some_and(|stem| stem.starts_with('v') || stem == "s1a-previous")
            })
            .map(|path| {
                let stem = path.file_stem().expect("stem").to_string_lossy();
                let tag = match stem.as_ref() {
                    "s1a-previous" => "v2026.11.32".to_owned(),
                    _ => stem.into_owned(),
                };
                (tag, std::fs::read_to_string(&path).expect("fixture text"))
            })
            .collect();
        found.sort();
        found
    }

    /// The earlier rows without a fixture. Their templates are not kept in the
    /// tree; each one's preimage is the template at the release tag its row's
    /// comment names, so `git show <tag>:<path>` re-derives the digests.
    const DIGEST_ONLY: [&str; 8] = [
        "v2026.11.94",
        "v2026.11.100",
        "v2026.11.101",
        "v2026.11.102",
        "v2026.11.103",
        "v2026.11.117",
        "v2026.11.121",
        "v2026.12.152",
    ];

    fn digest(text: &str) -> String {
        sha256_hex(text.as_bytes())
    }

    /// A seat config whose prompt stopped at charter `version`: the charter
    /// 13 template without the marker sentences of the later versions. A synthetic
    /// stand-in, never a released file, so it is no ledger row.
    fn older_charter(version: u32) -> String {
        let markers = [
            crate::config::SEAT_CHARTER_MARKER,
            crate::config::SEAT_CHARTER_3_MARKER,
            crate::config::SEAT_CHARTER_4_MARKER,
            crate::config::SEAT_CHARTER_5_MARKER,
            crate::config::SEAT_CHARTER_6_MARKER,
            crate::config::SEAT_CHARTER_7_MARKER,
            crate::config::SEAT_CHARTER_8_MARKER,
            crate::config::SEAT_CHARTER_9_MARKER,
            crate::config::SEAT_CHARTER_10_MARKER,
            "A direct owner request for one exact unused name creates a local session in one turn once the project origin and effective profiles are verified.",
            RETIRED_SENTENCE,
        ];
        let mut text = V13.to_owned();
        for marker in markers.into_iter().skip(version as usize - 1) {
            assert!(text.contains(marker), "the template carries {marker:?}");
            text = text.replace(marker, "an older sentence");
        }
        assert_eq!(seat_prompt_charter(&text), version);
        assert!(seat_prompt_is_current(&text));
        assert!(LEDGER.iter().all(|row| row.file != digest(&text)));
        text
    }

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("ae-seatcfg-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("scratch root");
            Self(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn the_last_ledger_row_is_the_template_this_core_seeds() {
        let last = LEDGER.last().expect("a ledger");
        assert_eq!(
            digest(SEAT_TEMPLATE),
            last.file,
            "contrib/aeorchestrator/orchestrator.config changed: append this row to LEDGER in \
             src/l4_orchestration/migrate/seat_config.rs, with the release tag that first \
             carries it, and add the previous template as tests/fixtures/orchestrator/<tag>.config:\n\
             Released {{ tag: \"<release tag>\", file: {:?}, stanza: {:?} }}",
            digest(SEAT_TEMPLATE),
            seat_prompt_stanza(SEAT_TEMPLATE).map(digest)
        );
        assert_eq!(
            seat_prompt_stanza(SEAT_TEMPLATE).map(digest).as_deref(),
            last.stanza
        );
    }

    #[test]
    fn the_ledger_rows_are_digests_each_template_once() {
        let digests = |row: &Released| {
            [Some(row.file), row.stanza]
                .into_iter()
                .flatten()
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        let mut files = Vec::new();
        for row in LEDGER {
            for hash in digests(row) {
                assert!(
                    hash.len() == 64
                        && hash
                            .bytes()
                            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
                    "{}: {hash}",
                    row.tag
                );
            }
            assert!(
                !files.contains(&row.file),
                "{}: a template is one row",
                row.tag
            );
            files.push(row.file);
        }
        let (current, earlier) = LEDGER.split_last().expect("a ledger");
        assert!(earlier.iter().all(|row| row.file != current.file));
    }

    #[test]
    fn every_released_template_the_fixtures_hold_matches_its_own_ledger_row() {
        let held = fixtures();
        let mut report = String::new();
        for (tag, text) in &held {
            let stanza = seat_prompt_stanza(text).map(digest);
            let row = LEDGER.iter().find(|row| row.tag == tag);
            let expected = format!(
                "    Released {{\n        tag: {tag:?},\n        file: {:?},\n        stanza: {:?},\n    }},\n",
                digest(text),
                stanza
            );
            match row {
                Some(row) if row.file == digest(text) && row.stanza == stanza.as_deref() => {}
                _ => report.push_str(&expected),
            }
        }
        assert!(report.is_empty(), "ledger rows to write:\n{report}");
        // Every earlier row has its template here or is named as digest only,
        // so no row stands without a way to prove it.
        let tags: Vec<&str> = held.iter().map(|(tag, _)| tag.as_str()).collect();
        let (_, earlier) = LEDGER.split_last().expect("a ledger");
        for row in earlier {
            assert!(
                tags.contains(&row.tag) != DIGEST_ONLY.contains(&row.tag),
                "{} needs exactly one of a fixture and a digest-only entry",
                row.tag
            );
        }
        for tag in DIGEST_ONLY {
            assert!(earlier.iter().any(|row| row.tag == tag), "no row {tag}");
        }
        assert_eq!(held.len() + DIGEST_ONLY.len(), earlier.len());
    }

    #[test]
    fn a_released_template_is_replaced_whole_and_the_current_one_is_not() {
        for (tag, text) in fixtures() {
            let verdict = classify(&text);
            assert_eq!(
                verdict,
                Verdict::Whole(LEDGER.iter().find(|row| row.tag == tag).expect("row").tag),
                "{tag}"
            );
        }
        assert_eq!(classify(SEAT_TEMPLATE), Verdict::Compatible);
    }

    #[test]
    fn an_old_stanza_in_an_edited_file_gets_only_its_prompt_row_replaced() {
        let septenber = fixtures()
            .into_iter()
            .find(|(tag, _)| tag == "v2026.9.61")
            .expect("fixture")
            .1;
        let edited = format!("# mine\n{septenber}");
        let Verdict::Stanza(tag, new) = classify(&edited) else {
            panic!("an edit outside the stanza is kept");
        };
        assert_eq!(tag, "v2026.9.61");
        assert!(new.starts_with("# mine\n") && seat_prompt_is_current(&new));
        // An edit inside the stanza matches no stanza, and the file no template.
        let inside = septenber.replace("You are the ae orchestrator:", "Owner's prompt:");
        assert_ne!(inside, septenber);
        assert_eq!(classify(&inside), Verdict::Stale);
    }

    #[test]
    fn a_web_charter_repair_names_the_fifth_marker_for_an_edited_v4_prompt() {
        let v4 = older_charter(4);
        let (body, tail) = v4.rsplit_once("\n\"\"\"").expect("the v4 prompt block");
        let edited = format!("{body}\nAn owner note.\n\"\"\"{tail}");
        assert_eq!(seat_prompt_charter(&edited), 4);
        let scratch = root_with("web-charter-v4", Some(edited.as_bytes()));
        let line = reconcile(&scratch.0, "9.9").expect("a repair line for the edited v4 prompt");
        assert!(
            line.contains("Begin every reply about one topic with that topic's `#<slug>`"),
            "{line}"
        );
        let path = scratch.0.join("orchestrator.config");
        assert_eq!(std::fs::read_to_string(path).expect("seat config"), edited);
    }

    #[test]
    fn a_prompt_that_teaches_the_owner_words_stays_whatever_else_the_owner_edited() {
        let (body, tail) = SEAT_TEMPLATE
            .rsplit_once("\n\"\"\"")
            .expect("the template's prompt block");
        let edited = format!("{body}\nAn owner note.\n\"\"\"{tail}");
        assert_ne!(edited, SEAT_TEMPLATE);
        assert_eq!(classify(&edited), Verdict::Compatible);
        // Only a prompt row carries it: a comment does not.
        let comment = format!(
            "# {}\n{}",
            crate::config::SEAT_PROMPT_MARKER,
            "[prompt]\ninstructions = old\n"
        );
        assert_eq!(classify(&comment), Verdict::Stale);
    }

    #[test]
    fn the_ledger_is_asked_before_the_marker_so_an_old_template_carrying_it_still_migrates() {
        let old = "[workspace]\nmain = a\n\n[prompt]\ninstructions = old words\n";
        let marked = format!(
            "[workspace]\nmain = a\n\n[prompt]\ninstructions = {}\n",
            crate::config::SEAT_PROMPT_MARKER
        );
        let ledger = [
            Released {
                tag: "v-old",
                file: Box::leak(digest(&marked).into_boxed_str()),
                stanza: None,
            },
            Released {
                tag: "v-current",
                file: Box::leak(digest(old).into_boxed_str()),
                stanza: None,
            },
        ];
        assert_eq!(classify_with(&marked, &ledger), Verdict::Whole("v-old"));
        assert_eq!(classify_with(old, &ledger), Verdict::Compatible);
        assert_eq!(classify_with("", &[]), Verdict::Stale);
    }

    #[test]
    fn a_released_template_sharing_the_current_stanza_still_migrates_whole() {
        let leak = |text: String| -> &'static str { Box::leak(text.into_boxed_str()) };
        let current = "[workspace]\nmain = b\n\n[prompt]\ninstructions = new words\n";
        // A release that changed only the [workspace]: the current prompt stanza, another file.
        let earlier = "[workspace]\nmain = a\n\n[prompt]\ninstructions = new words\n";
        let owner = "[workspace]\nmain = mine\n\n[prompt]\ninstructions = new words\n";
        let stanza = seat_prompt_stanza(current).map(|stanza| leak(digest(stanza)));
        assert_eq!(
            stanza.map(str::to_owned),
            seat_prompt_stanza(earlier).map(digest)
        );
        let ledger = [
            Released {
                tag: "v-old",
                file: leak(digest(earlier)),
                stanza,
            },
            Released {
                tag: "v-current",
                file: leak(digest(current)),
                stanza,
            },
        ];
        assert_eq!(classify_with(earlier, &ledger), Verdict::Whole("v-old"));
        assert_eq!(classify_with(current, &ledger), Verdict::Compatible);
        // An owner's own workspace edit under the current stanza matches no file.
        assert_eq!(classify_with(owner, &ledger), Verdict::Compatible);
    }

    #[test]
    fn hostile_text_is_classified_and_never_panics() {
        let big = format!("[prompt]\ninstructions = {}\n", "x".repeat(2 * 1024 * 1024));
        for text in [
            "",
            "[prompt]",
            "[prompt]\r\ninstructions = \0",
            "[prompt]\ninstructions = \"\"\"\nopen",
            "\u{a0}[prompt]\ninstructions = \u{ffff}\n",
            "[[[[\n]]]]\n=\n= =\n",
            big.as_str(),
        ] {
            let _ = classify(text);
        }
    }

    fn root_with(tag: &str, text: Option<&[u8]>) -> Scratch {
        let scratch = Scratch::new(tag);
        if let Some(text) = text {
            std::fs::write(scratch.0.join("orchestrator.config"), text).expect("seat config");
        }
        scratch
    }

    #[test]
    fn reconcile_replaces_a_released_template_and_keeps_it_at_the_first_free_backup() {
        let old = fixtures()
            .into_iter()
            .find(|(tag, _)| tag == "v2026.9.61")
            .expect("fixture")
            .1;
        let scratch = root_with("whole", Some(old.as_bytes()));
        let path = scratch.0.join("orchestrator.config");
        let taken = scratch.0.join("orchestrator.config.pre-v9.9");
        std::fs::write(&taken, "mine\n").expect("occupied");
        let line = reconcile(&scratch.0, "9.9").expect("a line");
        assert!(old.contains("\nsweep = 120\n"));
        assert_eq!(
            std::fs::read_to_string(&path).expect("file"),
            SEAT_TEMPLATE.replace("\nsweep = 300\n", "\nsweep = 120\n"),
            "the current template with the released file's explicit spacing"
        );
        assert_eq!(std::fs::read_to_string(&taken).expect("kept"), "mine\n");
        let saved = scratch.0.join("orchestrator.config.pre-v9.9-2");
        assert_eq!(std::fs::read_to_string(&saved).expect("backup"), old);
        assert!(
            line.contains(&saved.display().to_string())
                && line.contains("ae stop orchestrator")
                && !line.contains('\n'),
            "{line}"
        );
        // Run again: the file is current, so nothing is said and nothing is kept.
        assert_eq!(reconcile(&scratch.0, "9.9"), None);
        assert!(!scratch.0.join("orchestrator.config.pre-v9.9-3").exists());
    }

    #[test]
    fn a_whole_replacement_keeps_an_explicit_sweep_and_a_fresh_seed_does_not() {
        let released = |wanted: &str| {
            let found = fixtures().into_iter().find(|(tag, _)| tag == wanted);
            found.expect("fixture").1
        };
        assert!(SEAT_TEMPLATE.contains("\nsweep = 300\n"));
        let explicit = released("v2026.9.61");
        assert!(workspace_rows(&explicit).any(|row| row == "sweep = 120"));
        assert_eq!(
            keep_workspace_sweep(&explicit, SEAT_TEMPLATE),
            SEAT_TEMPLATE.replace("\nsweep = 300\n", "\nsweep = 120\n")
        );
        let unstated = released("v2026.9.9");
        assert!(!workspace_rows(&unstated).any(is_sweep_row));
        assert_eq!(
            keep_workspace_sweep(&unstated, SEAT_TEMPLATE),
            SEAT_TEMPLATE
        );
        let custom = explicit.replace("\nsweep = 120\n", "\nsweep = 0\n");
        assert_eq!(
            keep_workspace_sweep(&custom, SEAT_TEMPLATE),
            SEAT_TEMPLATE.replace("\nsweep = 300\n", "\nsweep = 0\n")
        );
        let prompt_only = SEAT_TEMPLATE.replace("\nsweep = 300\n", "\nsweeper = 1\n");
        assert_eq!(
            keep_workspace_sweep(&prompt_only, SEAT_TEMPLATE),
            SEAT_TEMPLATE,
            "only a sweep row is kept"
        );
    }

    #[test]
    fn reconcile_leaves_every_other_file_alone_and_names_the_repair() {
        let septenber = fixtures()
            .into_iter()
            .find(|(tag, _)| tag == "v2026.9.61")
            .expect("fixture")
            .1;
        let edited = septenber.replace("You are the ae orchestrator:", "Owner's prompt:");
        for (tag, bytes) in [
            ("stale", edited.as_bytes().to_vec()),
            ("nul", b"[prompt]\r\ninstructions = \0\xff".to_vec()),
            ("big", vec![b'x'; 1024 * 1024 + 1]),
        ] {
            let scratch = root_with(tag, Some(&bytes));
            let line = reconcile(&scratch.0, "9.9").unwrap_or_default();
            assert!(
                line.starts_with("left ")
                    && line.contains("ae stop orchestrator")
                    && line.contains(".pre-v9.9"),
                "{tag}: {line}"
            );
            assert_eq!(
                std::fs::read(scratch.0.join("orchestrator.config")).expect("file"),
                bytes,
                "{tag}"
            );
            assert!(!scratch.0.join("orchestrator.config.pre-v9.9").exists());
        }
        let scratch = root_with("absent", None);
        assert_eq!(reconcile(&scratch.0, "9.9"), None);
        let scratch = root_with("link", None);
        std::fs::write(scratch.0.join("dotfiles"), SEAT_TEMPLATE).expect("target");
        std::os::unix::fs::symlink(
            scratch.0.join("dotfiles"),
            scratch.0.join("orchestrator.config"),
        )
        .expect("link");
        let line = reconcile(&scratch.0, "9.9").unwrap_or_default();
        assert!(
            line.starts_with("left ") && line.contains("regular file"),
            "{line}"
        );
    }

    #[test]
    fn a_taken_backup_name_stops_the_replacement() {
        let old = fixtures()
            .into_iter()
            .find(|(tag, _)| tag == "v2026.9.61")
            .expect("fixture")
            .1;
        let scratch = root_with("exclusive", Some(old.as_bytes()));
        let path = scratch.0.join("orchestrator.config");
        let backup = scratch.0.join("orchestrator.config.pre-v9.9");
        std::fs::create_dir(&backup).expect("a directory holds the name");
        assert!(replace(&path, &old, SEAT_TEMPLATE, &backup).is_err());
        assert_eq!(std::fs::read_to_string(&path).expect("file"), old);
        std::fs::remove_dir(&backup).expect("free");
        std::os::unix::fs::symlink(scratch.0.join("nowhere"), &backup).expect("dangling link");
        assert!(replace(&path, &old, SEAT_TEMPLATE, &backup).is_err());
        assert_eq!(std::fs::read_to_string(&path).expect("file"), old);
    }

    #[test]
    fn a_directory_at_the_seat_config_path_gets_a_move_that_can_succeed() {
        let scratch = root_with("dir", None);
        let path = scratch.0.join("orchestrator.config");
        std::fs::create_dir(&path).expect("a directory");
        let line = reconcile(&scratch.0, "9.9").unwrap_or_default();
        assert!(
            line.starts_with("left ")
                && line.contains("it is a directory, not a file")
                && line.contains("sh -c 'mkdir \"$2\" && mv \"$1\" \"$2\"/ && ")
                // The brace group stays inside the sh -c string, which fish never parses.
                && line.contains("ae orchestrator; }' sh ")
                && !line.contains("mv -n")
                && !line.contains("ln ")
                && !line.contains('\n'),
            "{line}"
        );
        assert!(path.is_dir());
        // The printed move works on a directory, and never on a taken name.
        let backup = scratch.0.join("orchestrator.config.pre-v9.9");
        assert!(line.contains(&crate::words::shell_quote(&backup.to_string_lossy())));
        // A named instance's directory names the instance and prints no default-root ae command.
        let named = scratch.0.join("instances/blue");
        std::fs::create_dir_all(named.join("orchestrator.config")).expect("named directory");
        let line = reconcile(&named, "9.9").unwrap_or_default();
        assert!(
            line.contains("instance blue")
                && line.contains("sh -c 'mkdir \"$2\" && mv \"$1\" \"$2\"/' sh ")
                && !line.contains("mv -n")
                && !line.contains("ae stop orchestrator")
                && line.ends_with(".pre-v9.9'"),
            "{line}"
        );
    }

    #[test]
    fn the_context_notice_names_every_seat_in_one_line() {
        let seats = |session: &str, resume: &[&str], fresh: &[&str]| StaleSeats {
            instance: None,
            session: session.to_owned(),
            resume: resume.iter().map(|s| (*s).to_owned()).collect(),
            fresh: fresh.iter().map(|s| (*s).to_owned()).collect(),
        };
        assert_eq!(context_notice(&[]), None);
        assert_eq!(context_notice(&[seats("a", &[], &[])]), None);
        // A pair on two tools is ONE entry with a remedy for each affected slot.
        let line = context_notice(&[
            seats("a", &["main"], &["worker.0"]),
            seats("b", &["main", "worker.0"], &[]),
        ])
        .expect("a line");
        assert!(!line.contains('\n'));
        assert!(
            !line.contains("relays to them") && !line.contains("refuse"),
            "a stale context row stops no relay: {line}"
        );
        for part in [
            "4 running lead seats lack a current relay context stamp",
            "absent, malformed or older",
            "a: main needs a stop and resume (ae stop a; ae a --resume), worker.0 needs a fresh \
             conversation (a resume records no stamp for its tool)",
            "b: main,worker.0 need a stop and resume (ae stop b; ae b --resume)",
        ] {
            assert!(line.contains(part), "{part}: {line}");
        }
        assert_eq!(
            line.matches("a: ").count(),
            1,
            "one entry per session: {line}"
        );
        let mut blue = seats("a", &["main"], &["worker.0"]);
        blue.instance = Some("blue".to_owned());
        // Every root's seats make ONE line, each entry qualified by its root, and an
        // instance's entries print no ae command that would start the default root.
        let one = context_notice(&[seats("a", &["main"], &[]), blue]).expect("a line");
        assert!(
            !one.contains('\n')
                && one.contains("3 running lead seats lack")
                && one.contains("a: main needs a stop and resume (ae stop a; ae a --resume)")
                && one.contains(
                    "instance blue/a: main needs a stop and resume (with that instance's own ae \
                     command), worker.0 needs a fresh conversation"
                )
                && !one.contains("ae stop blue"),
            "{one}"
        );
        let single = context_notice(&[seats("a", &["main"], &[])]).expect("a line");
        assert!(single.contains("1 running lead seat lacks"), "{single}");
        let many: Vec<StaleSeats> = (0..30)
            .map(|n| seats(&format!("s{n}"), &["main"], &[]))
            .collect();
        let all = context_notice(&many).expect("a line");
        assert!(all.contains("30 running lead seats") && all.contains("s29: main needs"));
    }

    #[test]
    fn a_session_name_that_cannot_round_trip_through_both_commands_prints_no_command() {
        let seats = |session: &str, instance: Option<&str>| StaleSeats {
            instance: instance.map(str::to_owned),
            session: session.to_owned(),
            resume: vec!["main".to_owned()],
            fresh: vec!["worker.0".to_owned()],
        };
        assert_eq!(command_word("plain-1").as_deref(), Some("plain-1"));
        assert_eq!(command_word("my name").as_deref(), Some("'my name'"));
        assert_eq!(command_word("it's").as_deref(), Some(r"'it'\''s'"));
        assert_eq!(command_word("a;rm x").as_deref(), Some("'a;rm x'"));
        for refused in ["all", "-flag", "-", "two\nlines", "tab\there", ""] {
            assert_eq!(command_word(refused), None, "{refused:?}");
        }
        assert_eq!(command_word("allx").as_deref(), Some("allx"));
        let quoted = context_notice(&[seats("my name", None)]).expect("a line");
        assert!(
            quoted.contains(
                "'my name': main needs a stop and resume (ae stop 'my name'; ae 'my name' --resume)"
            ),
            "{quoted}"
        );
        // `ae stop all` stops the fleet: no command may carry that name, and the pair
        // still gets a remedy for each slot.
        for hostile in ["all", "-flag", "two\nlines"] {
            let line = context_notice(&[seats(hostile, None)]).expect("a line");
            assert!(
                !line.contains('\n')
                    && !line.contains("; ae ")
                    && !line.contains(&format!("ae stop {hostile}"))
                    && line.contains(&format!(
                        "{hostile:?}: main needs a stop and resume (by hand"
                    ))
                    && line.contains("cannot be given to ae stop or ae as an argument")
                    && line.contains("worker.0 needs a fresh conversation"),
                "{hostile:?}: {line}"
            );
        }
        let named = context_notice(&[seats("all", Some("blue"))]).expect("a line");
        assert!(
            named.contains("instance blue/\"all\": main needs a stop and resume (by hand")
                && !named.contains("; ae ")
                && !named.contains("ae stop all"),
            "{named}"
        );
    }

    #[test]
    fn an_edited_older_charter_repair_names_its_first_missing_marker() {
        for (tag, version, missing) in [
            (
                "repair-v2",
                2,
                "never end a session whose seats hold or wait for a build or test lane claim",
            ),
            (
                "repair-v3",
                3,
                "queues a move of this seat to another model or account of the same tool",
            ),
            (
                "repair-v5",
                5,
                "Keep every instruction, answer and report on the owner's essential goal",
            ),
            (
                "repair-v6",
                6,
                "Keep `progress:` and `running:` current in the record of every `moving` topic",
            ),
            (
                "repair-v7",
                7,
                "Run the pass the prompt names, then declare state.",
            ),
            (
                "repair-v8",
                8,
                "A maintenance turn carries no owner authority.",
            ),
            (
                "repair-v9",
                9,
                "The target resolves the answer from this quote and the stored owner words and does not read your board.",
            ),
        ] {
            let fixture = older_charter(version);
            let (body, tail) = fixture
                .rsplit_once("\n\"\"\"")
                .expect("the template's prompt block");
            let edited = format!("{body}\nAn owner note.\n\"\"\"{tail}");
            let scratch = root_with(tag, Some(edited.as_bytes()));
            let line = reconcile(&scratch.0, "9.9").expect("a repair line for an edited prompt");
            assert!(
                line.contains(&format!("lacks the charter sentence \"{missing}\"")),
                "{tag}: {line}"
            );
        }
    }

    #[test]
    fn a_prompt_with_only_the_retired_owner_words_sentence_stays_current_and_reads_charter_9() {
        let text = V13
            .replace(
                crate::config::SEAT_PROMPT_MARKER,
                crate::config::SEAT_PROMPT_MARKER_RETIRED,
            )
            .replace(crate::config::SEAT_CHARTER_10_MARKER, "an older sentence");
        assert!(!text.contains(crate::config::SEAT_PROMPT_MARKER));
        assert!(
            seat_prompt_is_current(&text),
            "the relay keeps accepting it"
        );
        assert_eq!(seat_prompt_charter(&text), 9);
        assert!(LEDGER.iter().all(|row| row.file != digest(&text)));
        assert_eq!(classify(&text), Verdict::Charterless);
        let neither = text.replace(
            crate::config::SEAT_PROMPT_MARKER_RETIRED,
            "an older sentence",
        );
        assert!(!seat_prompt_is_current(&neither));
        assert_eq!(classify(&neither), Verdict::Stale);
    }

    #[test]
    fn an_owner_prompt_with_the_owner_words_but_no_charter_is_left_alone_and_named() {
        let before_charter = older_charter(1);
        let (body, tail) = before_charter
            .rsplit_once("\n\"\"\"")
            .expect("the template's prompt block");
        let edited = format!("{body}\nAn owner note.\n\"\"\"{tail}");
        assert!(
            seat_prompt_is_current(&edited),
            "the relay keeps accepting it"
        );
        assert!(!edited.contains(crate::config::SEAT_CHARTER_MARKER));
        assert_ne!(classify(&edited), Verdict::Compatible);
        let scratch = root_with("charterless", Some(edited.as_bytes()));
        let path = scratch.0.join("orchestrator.config");
        let line = reconcile(&scratch.0, "9.9").expect("a repair line");
        assert_eq!(std::fs::read_to_string(&path).expect("file"), edited);
        assert!(!scratch.0.join("orchestrator.config.pre-v9.9").exists());
        assert!(
            line.starts_with(&format!("left {} unchanged: ", path.display()))
                && line.contains("charter")
                && line.contains("CHARTER UPDATE")
                && line.contains("ae stop orchestrator; ae orchestrator")
                && !line.contains('\n'),
            "{line}"
        );
        // The current prompt with an owner note carries the charter: nothing to say.
        let (body, tail) = SEAT_TEMPLATE
            .rsplit_once("\n\"\"\"")
            .expect("the template's prompt block");
        let current = root_with(
            "chartered",
            Some(format!("{body}\nAn owner note.\n\"\"\"{tail}").as_bytes()),
        );
        assert_eq!(reconcile(&current.0, "9.9"), None);
    }

    #[test]
    fn published_configs_through_v11_get_v14_through_reconcile() {
        let v10 = include_str!("../../../tests/fixtures/orchestrator/v2026.12.58.config");
        let v11 = include_str!("../../../tests/fixtures/orchestrator/v2026.12.66.config");
        assert_eq!(seat_prompt_charter(v10), 10);
        assert_eq!(seat_prompt_charter(v11), 11);
        for (version, released) in [(10, v10), (11, v11)] {
            let customized = released.replace("sweep = 300", "sweep = 417");
            assert_ne!(customized, released, "change only a non-prompt setting");
            for (file, before, sweep) in [
                ("released", released, "sweep = 300"),
                ("customized", customized.as_str(), "sweep = 417"),
            ] {
                let scratch = root_with(&format!("{file}-v{version}"), Some(before.as_bytes()));
                let notice = reconcile(&scratch.0, "9.9").expect("an old known prompt migrates");
                assert!(notice.contains("CHARTER UPDATE"), "{notice}");
                let path = scratch.0.join("orchestrator.config");
                let current = std::fs::read_to_string(path).expect("migrated prompt");
                assert!(current.lines().any(|line| line == sweep), "{current}");
                assert_eq!(seat_prompt_charter(&current), 16);
                assert_eq!(current.matches(OWNER_SENTENCE).count(), 1);
                assert!(!current.contains(RETIRED_SENTENCE));
                let backup = scratch.0.join("orchestrator.config.pre-v9.9");
                assert_eq!(std::fs::read_to_string(backup).expect("backup"), before);
                assert_eq!(reconcile(&scratch.0, "9.9"), None);
            }
        }
    }

    #[test]
    fn published_v12_config_gets_v14_and_custom_v12_stays_untouched() {
        let v12 = include_str!("../../../tests/fixtures/orchestrator/v2026.12.67.config");
        assert_eq!(seat_prompt_charter(v12), 12);
        let customized = v12.replace("sweep = 300", "sweep = 417");
        assert_ne!(customized, v12, "change only a non-prompt setting");
        for (file, before, sweep) in [
            ("released-v12", v12, "sweep = 300"),
            ("customized-v12", customized.as_str(), "sweep = 417"),
        ] {
            let scratch = root_with(file, Some(before.as_bytes()));
            let notice = reconcile(&scratch.0, "9.9").expect("known v12 prompt migrates");
            assert!(notice.contains("CHARTER UPDATE"), "{notice}");
            let path = scratch.0.join("orchestrator.config");
            let current = std::fs::read_to_string(path).expect("migrated prompt");
            assert!(current.lines().any(|line| line == sweep), "{current}");
            assert_eq!(seat_prompt_charter(&current), 16);
            let backup = scratch.0.join("orchestrator.config.pre-v9.9");
            assert_eq!(std::fs::read_to_string(backup).expect("backup"), before);
            assert_eq!(reconcile(&scratch.0, "9.9"), None);
        }

        let (prompt, rest) = v12
            .rsplit_once("\n\"\"\"")
            .expect("released prompt closing line");
        let edited = format!("{prompt}\nA fixture owner sentence.\n\"\"\"{rest}");
        assert_eq!(seat_prompt_charter(&edited), 12);
        let scratch = root_with("custom-v12-prompt", Some(edited.as_bytes()));
        let notice = reconcile(&scratch.0, "9.9").expect("notice for owner-edited v12 prompt");
        assert!(
            notice.starts_with("left ")
                && notice.contains(
                    "lacks the charter sentence \"Only that change line permits exactly one relay to the seat it names.\""
                ),
            "{notice}"
        );
        let path = scratch.0.join("orchestrator.config");
        assert_eq!(std::fs::read_to_string(path).expect("owner file"), edited);
        assert!(!scratch.0.join("orchestrator.config.pre-v9.9").exists());
    }

    /// An owner's edit outside the prompt survives, and the prompt row alone is
    /// replaced. An edit inside the prompt leaves the file byte for byte.
    #[test]
    fn published_v13_config_gets_v14_and_personal_edits_stay() {
        assert_eq!(seat_prompt_charter(V13), 13);
        let (_, stanza) = SEAT_TEMPLATE
            .split_once("[prompt]\n")
            .expect("the current prompt");
        let (settings, old_stanza) = V13.split_once("[prompt]\n").expect("the old prompt");
        let edited = settings.replace("layout = vertical", "layout = horizontal # my edit");
        assert_ne!(edited, settings);
        for (tag, before, wanted) in [
            ("released-v13", V13.to_owned(), SEAT_TEMPLATE.to_owned()),
            (
                "edited-v13",
                format!("{edited}[prompt]\n{old_stanza}"),
                format!("{edited}[prompt]\n{stanza}"),
            ),
        ] {
            let scratch = root_with(tag, Some(before.as_bytes()));
            let notice = reconcile(&scratch.0, "9.9").expect("a known v13 prompt migrates");
            assert!(notice.contains("CHARTER UPDATE"), "{tag}: {notice}");
            let path = scratch.0.join("orchestrator.config");
            let current = std::fs::read_to_string(path).expect("migrated file");
            assert_eq!(current, wanted, "{tag}");
            assert_eq!(seat_prompt_charter(&current), 16, "{tag}");
            let backup = scratch.0.join("orchestrator.config.pre-v9.9");
            assert_eq!(std::fs::read_to_string(backup).expect("backup"), before);
            assert_eq!(reconcile(&scratch.0, "9.9"), None, "{tag}");
        }

        let (prompt, rest) = V13.rsplit_once("\n\"\"\"").expect("prompt closing line");
        let personal = format!("{prompt}\nA fixture owner sentence.\n\"\"\"{rest}");
        assert_eq!(seat_prompt_charter(&personal), 13);
        let scratch = root_with("personal-v13", Some(personal.as_bytes()));
        let notice = reconcile(&scratch.0, "9.9").expect("a notice for a personal prompt");
        assert!(
            notice.starts_with("left ")
                && notice.contains(&format!("lacks the charter sentence \"{OWNER_SENTENCE}\"")),
            "{notice}"
        );
        let path = scratch.0.join("orchestrator.config");
        assert_eq!(std::fs::read_to_string(path).expect("owner file"), personal);
        assert!(!scratch.0.join("orchestrator.config.pre-v9.9").exists());
    }

    #[test]
    fn a_custom_v11_prompt_stays_untouched_and_gets_a_repair_for_v14() {
        let old = include_str!("../../../tests/fixtures/orchestrator/v2026.12.66.config");
        let (prompt, rest) = old
            .rsplit_once("\n\"\"\"")
            .expect("released prompt closing line");
        let edited = format!("{prompt}\nA fixture owner sentence.\n\"\"\"{rest}");
        assert_eq!(seat_prompt_charter(&edited), 11);
        let scratch = root_with("custom-v11-prompt", Some(edited.as_bytes()));
        let notice = reconcile(&scratch.0, "9.9").expect("notice for an owner-edited old prompt");
        assert!(
            notice.contains(OWNER_SENTENCE) && !notice.contains(RETIRED_SENTENCE),
            "the repair never asks for the retired sentence: {notice}"
        );
        let path = scratch.0.join("orchestrator.config");
        assert_eq!(std::fs::read_to_string(path).expect("owner file"), edited);
        assert!(!scratch.0.join("orchestrator.config.pre-v9.9").exists());
    }

    #[test]
    fn a_custom_v10_prompt_stays_untouched_and_gets_a_repair_for_v11() {
        let marker = "A direct owner request for one exact unused name creates a local session in one turn once the project origin and effective profiles are verified.";
        let old = include_str!("../../../tests/fixtures/orchestrator/v2026.12.58.config");
        let (prompt, rest) = old
            .rsplit_once("\n\"\"\"")
            .expect("released prompt closing line");
        let edited = format!("{prompt}\nA fixture owner sentence.\n\"\"\"{rest}");
        let scratch = root_with("custom-v10-prompt", Some(edited.as_bytes()));
        let notice = reconcile(&scratch.0, "9.9").expect("notice for an owner-edited old prompt");
        assert!(notice.contains(marker), "{notice}");
        let path = scratch.0.join("orchestrator.config");
        assert_eq!(std::fs::read_to_string(path).expect("owner file"), edited);
    }

    #[test]
    fn a_migration_that_raises_the_charter_names_the_charter_update_turn() {
        for (tag, old) in ["v2026.9.61", "v2026.11.32"].map(|wanted| {
            let found = fixtures().into_iter().find(|(tag, _)| tag == wanted);
            (wanted, found.expect("fixture").1)
        }) {
            let scratch = root_with(&format!("raised-{tag}"), Some(old.as_bytes()));
            let path = scratch.0.join("orchestrator.config");
            let line = reconcile(&scratch.0, "9.9").unwrap_or_else(|| panic!("{tag}: a line"));
            assert!(old.contains("\nsweep = 120\n"), "{tag}");
            assert_eq!(
                std::fs::read_to_string(&path).expect("file"),
                SEAT_TEMPLATE.replace("\nsweep = 300\n", "\nsweep = 120\n"),
                "{tag}: the current template with the released explicit spacing"
            );
            assert!(
                line.contains(tag)
                    && line.contains("CHARTER UPDATE")
                    && line.contains("declares done")
                    && line.contains("ae stop orchestrator, then ae orchestrator")
                    && line.contains("ae list")
                    && !line.contains("gets the new prompt as one")
                    && !line.contains('\n'),
                "{tag}: {line}"
            );
        }
    }

    #[test]
    fn a_raised_charter_line_states_a_condition_and_names_ae_list_never_a_promise() {
        for named in [false, true] {
            let line = restart(named, true);
            // (a) the command that loads the instructions now.
            let load = if named {
                "restart with that instance's own ae command"
            } else {
                "ae stop orchestrator, then ae orchestrator"
            };
            assert!(line.contains(load), "{line}");
            // (b) the condition under which a turn may come, never a certainty.
            assert!(
                line.contains("can hand")
                    && line.contains("only once")
                    && line.contains("declares done or waiting-user")
                    && line.contains("input box ae reads as idle"),
                "{line}"
            );
            // (c) `ae list` is where a seat with stale or unverified instructions
            // shows, and it is no promise that the seat holds the old prompt.
            assert!(
                line.contains("ae list")
                    && line.contains("stale or unverified")
                    && line.contains("recovery command"),
                "{line}"
            );
            assert!(!line.contains("still holds the old prompt"), "{line}");
            assert!(!line.contains("gets the new prompt as one"), "{line}");
            assert!(!line.contains('\n'), "{line}");
        }
    }

    #[test]
    fn the_restart_advice_names_the_charter_turn_only_when_the_charter_rose() {
        for named in [false, true] {
            let raised = restart(named, true);
            let flat = restart(named, false);
            assert!(raised.contains("CHARTER UPDATE") && raised.contains("declares done"));
            assert!(!flat.contains("CHARTER UPDATE"), "{flat}");
            for line in [raised, flat] {
                assert_eq!(line.contains("ae stop orchestrator"), !named, "{line}");
                assert_eq!(line.contains("that instance"), named, "{line}");
            }
        }
    }
}
