//! Explicit, one-shot upload. The journal is a receipt, never an upload queue.
use super::{Api, Board, Credentials, DeskFailure, Settings, board_outcome, bridge, read_bounded};
use crate::{doors, inventory, meta, store, topic};
use std::fmt::Write as _;
use std::io::Read as _;
use std::path::Path;

type Check<T> = Result<T, &'static str>;
const POLICY: &str = "topic refused by [telegram] allowed_file_topics";
const SEAT: &str = "prove a lead-pair seat here on its recorded server";
const LIMIT: u64 = 10_000_000;

pub(super) fn allowed(raw: &str) -> Option<Vec<String>> {
    let inner = raw.trim().strip_prefix('"')?.strip_suffix('"')?;
    inner
        .split(',')
        .map(|word| {
            let tag = word.trim();
            let slug = tag.strip_prefix('#')?;
            (topic::is_slug(slug) && !slug.bytes().all(|c| c.is_ascii_digit()))
                .then(|| tag.to_owned())
        })
        .collect()
}

pub(crate) struct Caller {
    pub root: Option<std::path::PathBuf>,
    pub observed: Option<(crate::tmux::ObservedViewer, inventory::ServerId)>,
    pub liveness: fn(&Path) -> Option<bool>,
    pub census: bridge::Census,
}

fn authority(
    dir: &Path,
    caller: Caller,
) -> Check<(crate::requests::Viewer, Settings, bridge::Paths)> {
    let root = caller.root.ok_or(SEAT)?;
    let (mut pane, server) = caller.observed.ok_or(SEAT)?;
    let session = pane.session.as_deref().ok_or(SEAT)?;
    let viewer = crate::requests::Viewer::from_pane(&pane, session);
    let slot = viewer.slot.as_str();
    let bytes = meta::read_bytes(dir).map_err(|_| SEAT)?;
    let record = meta::Meta::parse(std::str::from_utf8(&bytes).map_err(|_| SEAT)?);
    let meta::ServerSelector::Positive(selector) = record.server_selector() else {
        return Err(SEAT);
    };
    let crate::tmux::OptionReading::Set(uuid) = &pane.session_uuid else {
        return Err(SEAT);
    };
    let socket = pane
        .socket_path
        .take()
        .filter(|s| !s.is_empty())
        .ok_or(SEAT)?;
    let mut sockets = crate::fleet_read::SocketPaths::for_caller(&server, Some(socket));
    let pair = record.layout() == Some("lead-pair");
    if !crate::config::is_session_name(session)
        || inventory::Roots::under(&root).sessions().join(session) != dir
        || !store::node_meta(dir).is_ok_and(|m| m.is_dir())
        || meta::sole_value(&bytes, "session") != Some(session.as_bytes())
        || !sockets.proven_same(&server, &inventory::ServerId::Selected(selector))
        || record.session_id() != Some(uuid.as_str())
        || !crate::roster::in_lead_pair(slot, pair)
        || record
            .anomalies()
            .iter()
            .any(crate::roster::roster_doubting)
        || !record
            .roster()
            .iter()
            .any(|entry| entry.slot == slot && entry.name == viewer.display)
    {
        return Err(SEAT);
    }
    let paths = bridge::Paths::under(root);
    let settings = super::load_settings(&paths.config, &paths.home)
        .map_err(|_| "files need Telegram credentials. Teams cannot send them")?;
    if !settings.enabled
        || (caller.liveness)(dir) == Some(false)
        || !bridge::file_scope(&paths, dir, &settings.outbound, caller.census)
    {
        return Err("Telegram is disabled, stopped or outside scope");
    }
    Ok((viewer, settings, paths))
}

fn safe(path: &Path, home: &Path) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    if name.starts_with('.')
        || !matches!(
            path.extension().and_then(|e| e.to_str()),
            Some("html" | "md")
        )
    {
        return false;
    }
    path.ancestors().all(|node| {
        let key = node.file_name().unwrap_or_default();
        let key = key.to_string_lossy().to_ascii_lowercase();
        let parent = node.parent();
        if node != path
            && node.parent().is_some()
            && !store::node_meta(node).is_ok_and(|m| m.is_dir())
        {
            return false;
        }
        if key.starts_with('.') {
            return key == ".local"
                && parent != Some(home)
                && parent != doors::home().as_deref()
                && !matches!(
                    parent.and_then(Path::parent).and_then(Path::to_str),
                    Some("/Users" | "/home")
                );
        }
        if node != path {
            return !matches!(
                key.as_str(),
                "library"
                    | "keychains"
                    | "credentials"
                    | "secrets"
                    | "secret"
                    | "passwords"
                    | "private_keys"
            );
        }
        "credential secret password keychain private_key id_rsa id_ed25519 token."
            .split_whitespace()
            .all(|word| !key.contains(word))
    })
}

fn read(path: &Path, home: &Path) -> Option<String> {
    use std::path::Component;
    if path.components().any(|c| c == Component::ParentDir) {
        return None;
    }
    let given = doors::cwd().join(path);
    let canonical = given.canonicalize().ok()?;
    if !safe(&given, home) || !safe(&canonical, home) {
        return None;
    }
    let mut data = String::new();
    // A same-user writer who swaps a parent twice during this call can evade these
    // path checks. Scanning, hashing and uploading all use just the held snapshot.
    let file = store::open_regular(&given).ok()?;
    let metadata = file.metadata().ok()?;
    if std::os::unix::fs::MetadataExt::nlink(&metadata) != 1
        || metadata.len() > LIMIT
        || !store::names_file(&canonical, &file).ok()?
    {
        return None;
    }
    (&file).take(LIMIT + 1).read_to_string(&mut data).ok()?;
    if data.trim().is_empty()
        || u64::try_from(data.len()).ok()? > LIMIT
        || data.chars().any(|c| c.is_control() && !c.is_whitespace())
        || given.canonicalize().ok()? != canonical
        || !store::names_file(&given, &file).ok()?
    {
        return None;
    }
    if given.extension()? == "html" {
        let prefix: String = data.trim_start().chars().take(32).collect();
        let start = prefix.to_ascii_lowercase();
        if !start.starts_with("<!doctype html") && !start.starts_with("<html") {
            return None;
        }
    }
    Some(data)
}

fn secret(creds: &Credentials, text: &str) -> bool {
    text.contains(creds.token.expose())
        || text.contains(creds.chat_id())
        || !crate::redact::redact_text(text).1.is_empty()
        || text.match_indices(':').any(|(at, _)| {
            let (left, right) = text.split_at(at);
            left.bytes().rev().take_while(u8::is_ascii_digit).count() >= 6
                && right
                    .bytes()
                    .skip(1)
                    .take_while(|c| c.is_ascii_alphanumeric() || b"_-".contains(c))
                    .count()
                    >= 30
        })
}

pub(crate) fn send(dir: &Path, tail: &[String], caller: Caller) -> Result<(), String> {
    let usage = "use --topic #slug --file report.html caption";
    let [flag, topic, option, file, words @ ..] = tail else {
        return Err(usage.into());
    };
    let text = words.join(" ");
    if flag != "--topic"
        || option != "--file"
        || text.trim().is_empty()
        || words
            .iter()
            .any(|word| matches!(word.as_str(), "--topic" | "--file"))
    {
        return Err(usage.into());
    }
    let (viewer, settings, paths) = authority(dir, caller)?;
    if !settings.file_topics.contains(topic) {
        return Err(POLICY.into());
    }
    let path = Path::new(file);
    let name = path.file_name().ok_or("unsafe name")?.to_string_lossy();
    let summary = format!("{topic} {text}");
    let caption = format!("[{}] {}\n{summary}", viewer.session, viewer.display);
    if caption.encode_utf16().count() > 1024 || caption.contains('\0') {
        return Err("invalid or long caption".into());
    }
    let data = read(path, &paths.home).ok_or("unsafe path, format or size")?;
    let legal = |c: char| c.is_ascii_alphanumeric() || "._-".contains(c);
    let filename = name.replace(|ch| !legal(ch), "_");
    let visible: [&str; 4] = [name.as_ref(), &filename, &caption, &data];
    if visible.iter().any(|s| secret(&settings.credentials, s)) {
        return Err("possible secret".into());
    }
    let id = format!("tgfile-{}", crate::launch::generate_uuid());
    let chat = settings.credentials.chat_id();
    let fields = [chat, &data, &caption, &filename];
    if fields.iter().any(|s| s.contains(&id)) {
        return Err("unsafe boundary".into());
    }
    let extras: [(&str, &str); 4] = [
        ("file_topic", topic.as_str()),
        ("file_name", filename.as_str()),
        ("file_bytes", &data.len().to_string()),
        ("file_sha256", &crate::install::sha256_hex(data.as_bytes())),
    ];
    let now = crate::time::Timestamp::now();
    let line =
        crate::tracked::extra_chat(now, &viewer.display, &viewer.slot, &id, &summary, &extras);
    store::open(dir)
        .append_event(&line)
        .map_err(|_| "journal unavailable")?;
    let api = Api::production(settings.credentials);
    upload(&api, &id, &filename, &caption, &data)
}

fn upload(api: &Api, id: &str, name: &str, caption: &str, data: &str) -> Result<(), String> {
    let token = api.credentials.token.expose();
    let chat = api.credentials.chat_id();
    let mut body = String::with_capacity(data.len());
    for (key, value) in [
        ("chat_id", chat),
        ("caption", caption),
        ("disable_notification", "true"),
    ] {
        write!(
            body,
            "--{id}\r\nContent-Disposition: form-data; name=\"{key}\"\r\n\r\n{value}\r\n"
        )
        .map_err(|_| "cannot build request")?;
    }
    write!(body,
        "--{id}\r\nContent-Disposition: form-data; name=\"document\"; filename=\"{name}\"\r\nContent-Type: application/octet-stream\r\n\r\n{data}\r\n--{id}--\r\n"
    ).map_err(|_| "cannot build request")?;
    let url = format!("{}/bot{token}/sendDocument", api.egress.base());
    let kind = format!("multipart/form-data; boundary={id}");
    let unknown = "delivery unknown. Check the chat before another attempt";
    let request = api
        .agent
        .post(&url)
        .config()
        .http_status_as_error(false)
        .build();
    let mut response = request
        .content_type(&kind)
        .send(body.as_str())
        .map_err(|_| unknown)?;
    let status = response.status().as_u16();
    let bytes = read_bounded(response.body_mut().as_reader()).map_err(|_| unknown)?;
    match board_outcome(status, &bytes, Board::Send) {
        Ok(_) => Ok(()),
        Err(DeskFailure::RetryAfter(seconds)) if seconds > 0 => {
            Err(format!("refused. Retry after {seconds}s"))
        }
        Err(DeskFailure::RetryAfter(_) | DeskFailure::Refused) => Err("refused".into()),
        _ => Err(unknown.into()),
    }
}
