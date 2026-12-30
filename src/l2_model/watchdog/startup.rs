//! Measured startup dialogs read with their warnings: logins and panels are
//! report-only; a folder-trust block with settings warnings is a trust
//! sighting when its source row names `.claude/settings.json` alone (owner
//! ruling 2026-11-23), and named with the reason otherwise.

use crate::tool::{
    FolderRow, SettingsShape, StartupEvidence, ToolAdapter, TrustSpec, TrustWarnings,
};

use super::{
    HumanPrompt, NOTICE_CELLS, TrustSighting, TrustVariant, bottom_window, has_composer,
    rule_covers,
};

/// The centred block moves with pane height. Read the whole screen, ignoring
/// the version footer. A quote above the input box (even a draft) is output.
fn clipped_trust(buf: &str, adapter: &ToolAdapter) -> Option<HumanPrompt> {
    let spec = adapter.kind.clipped_trust()?;
    let mut rows = buf.lines().map(str::trim);
    let mut screen = rows.clone();
    rows.find(|row| row.starts_with(spec.shortest) && spec.question.starts_with(*row))?;
    for choice in spec.choices {
        rows.find(|row| same_row(row, choice))?;
    }
    let markers = adapter.input.composed.markers;
    if screen.any(|row| {
        row.strip_prefix('│').is_some_and(|rail| {
            markers
                .iter()
                .any(|marker| rail.trim_start().starts_with(*marker))
        })
    }) {
        return None;
    }
    Some(HumanPrompt {
        kind: super::DialogKind::FolderTrust,
        warnings: Vec::new(),
        question: spec.question.to_owned(),
        keys: spec.choices.join(" / "),
        trust: None,
        dismiss: false,
        differs: None,
    })
}

pub(super) fn read(buf: &str, adapter: &ToolAdapter) -> Option<HumanPrompt> {
    if let Some(prompt) = clipped_trust(buf, adapter) {
        return Some(prompt);
    }
    if let Some((spec, window)) = consent_options(buf, adapter) {
        let rule = window.iter().rposition(|row| row.starts_with('─'))?;
        let body = &window[rule + 1..];
        let title = body.split(|row| row.trim().is_empty()).next()?;
        if joined(title) != spec.title
            || !rule_covers(window[rule], body, observed_columns)
            || has_composer(&window[rule..], adapter.input)
        {
            return None;
        }
        return Some(HumanPrompt {
            kind: spec.kind,
            warnings: Vec::new(),
            question: spec.title.to_owned(),
            keys: spec.hint.to_owned(),
            trust: None,
            dismiss: false,
            differs: None,
        });
    }
    let spec = adapter
        .kind
        .autocompact_question()
        .filter(|spec| buf.trim_end().ends_with(spec.footer))
        .or(adapter.startup)?;
    let window = bottom_window(buf, spec.window)?;
    let (footer, above) = window.split_last()?;
    if !same_row(footer, spec.footer) {
        return None;
    }
    let (warnings, trust, differs) = match spec.evidence {
        StartupEvidence::TrustWarnings(warnings) => {
            let read = trust_warnings(&window, adapter, spec.question, warnings)?;
            (read.report, read.sighting, read.differs)
        }
        StartupEvidence::Autocompact { marker, choices } => {
            let rule = above.iter().rposition(|row| row.starts_with('─'))?;
            let body = &above[rule + 1..];
            if body.first()?.trim() != spec.question
                || !rule_covers(above[rule], &window[rule + 1..], observed_columns)
                || has_composer(&window[rule..], adapter.input)
            {
                return None;
            }
            let options = body
                .rsplit(|row| row.trim().is_empty())
                .find(|group| !group.is_empty())?;
            let mut selected = 0;
            let mut drawn = Vec::new();
            for row in options {
                let (text, marked) = super::account_option(row, marker);
                selected += usize::from(marked);
                drawn.push(text);
            }
            let known = choices.iter().filter(|text| drawn.contains(text)).count();
            if selected != 1 || known < 2 {
                return None;
            }
            (Vec::new(), None, None)
        }
        StartupEvidence::Rows { anchors, choices } => (
            dialog_rows(above, anchors, choices).then(Vec::new)?,
            None,
            None,
        ),
    };
    Some(HumanPrompt {
        kind: spec.kind,
        warnings,
        question: spec.question.to_owned(),
        keys: spec.footer.to_owned(),
        trust,
        dismiss: false,
        differs,
    })
}

/// What a measured settings-warning trust block says: the warnings to report
/// and, when `auto_trust` may answer it, the sighting; else why not.
struct SettingsRead {
    report: Vec<String>,
    sighting: Option<TrustSighting>,
    differs: Option<String>,
}

/// At 39 columns the warning fills 26 rows. The last two paragraphs survive
/// even on a short screen. The hint alone also occurs on the resume question.
fn consent_options<'a>(
    buf: &'a str,
    adapter: &ToolAdapter,
) -> Option<(&'static crate::tool::Consent, Vec<&'a str>)> {
    let specs = adapter.kind.consents();
    if specs.is_empty() {
        return None;
    }
    let last = buf.trim_end().lines().next_back()?.trim();
    let spec = specs.iter().find(|spec| spec.hint.ends_with(last))?;
    let window = bottom_window(buf, 32)?;
    let mut groups = window
        .rsplit(|row| row.trim().is_empty())
        .filter(|group| !group.is_empty());
    if joined(groups.next()?) != spec.hint {
        return None;
    }
    trust_choices(groups.next()?, &spec.choices, spec.selected)?;
    Some((spec, window))
}

/// The on-screen footer can survive after the ruled title has scrolled. Ask
/// for short history only for a measured modal that has this geometry.
pub(crate) fn needs_history(buf: &str, adapter: &ToolAdapter) -> bool {
    adapter.startup.is_some_and(|spec| {
        matches!(spec.evidence, StartupEvidence::TrustWarnings(_))
            && buf
                .lines()
                .rfind(|row| !row.trim().is_empty())
                .is_some_and(|row| same_row(row, spec.footer))
    }) || consent_options(buf, adapter).is_some()
}

fn same_row(row: &str, expected: &str) -> bool {
    row.split_whitespace().eq(expected.split_whitespace())
}

fn dialog_rows(above: &[&str], anchors: &[&str], choices: Option<(char, &[&str])>) -> bool {
    let mut rows = above.iter().map(|row| row.trim());
    if !anchors
        .iter()
        .all(|anchor| rows.by_ref().any(|row| row == *anchor))
    {
        return false;
    }
    let Some((marker, choices)) = choices else {
        return true;
    };
    let mut selected = 0;
    rows.filter_map(|row| {
        let choice = row.strip_prefix(marker);
        let text = choice.unwrap_or(row).trim();
        let expected = choices
            .iter()
            .find(|known| text.split_whitespace().eq(known.split_whitespace()))?;
        selected += usize::from(choice.is_some());
        Some(*expected)
    })
    .eq(choices.iter().copied())
        && selected == 1
}

pub(super) fn joined(rows: &[&str]) -> String {
    rows.iter()
        .map(|row| row.trim())
        .collect::<Vec<_>>()
        .join(" ")
}

/// The rows after the paragraph `text` at the head of `rows`: the rows whose
/// trimmed text, joined with one space, is `text` whole. `None` when no head
/// is, a paragraph that starts or ends inside a row included: no captured
/// layout draws one.
fn after<'a, 'b>(rows: &'b [&'a str], text: &str) -> Option<&'b [&'a str]> {
    (1..=rows.len())
        .find(|&count| joined(&rows[..count]) == text)
        .map(|count| &rows[count..])
}

/// Whether the compact run `rows` is exactly `paragraphs`, each on its own
/// rows, in order, with nothing between, before or after them.
pub(super) fn compact_is(rows: &[&str], paragraphs: &[String]) -> bool {
    paragraphs
        .iter()
        .try_fold(rows, |rest, text| after(rest, text))
        .is_some_and(<[&str]>::is_empty)
}

/// Both trust layouts require one complete measured hint on a single row.
pub(super) fn check_trust_hint(row: &str, hints: &[&str]) -> Result<(), String> {
    if hints.contains(&row.trim()) {
        Ok(())
    } else {
        let expected = hints.join("\" or \"");
        Err(format!("the hint row is not \"{expected}\""))
    }
}

/// Why the rows of `block`, heading to hint with the question at `question`,
/// are not the compact layout as captured: the folder row or rows directly
/// under the heading, the question directly under the folder (or, with
/// `folderless`, directly under the heading), one blank row
/// before the options and one before the hint, no other blank row, the hint
/// exactly, one space after the selection glyph, and no blank but the ASCII
/// space. A block with only some of its paragraphs separated is no captured
/// layout.
pub(super) fn compact_frame(
    block: &[&str],
    question: usize,
    trust: TrustSpec,
    glyph: char,
    folderless: bool,
) -> Option<String> {
    let Some((hint, above)) = block.split_last() else {
        return Some("no block is drawn".to_owned());
    };
    if let Err(why) = check_trust_hint(hint, trust.hints) {
        return Some(why);
    }
    let odd = |ch: char| ch.is_whitespace() && ch != ' ';
    if block.iter().any(|row| row.contains(odd)) {
        return Some("a row holds a blank that is not a space".to_owned());
    }
    let spaced_off = |row: &&str| {
        row.trim()
            .strip_prefix(glyph)
            .is_some_and(|rest| rest.len() != rest.trim_start().len() + 1)
    };
    if above.iter().any(spaced_off) {
        return Some("the selection is not followed by one space".to_owned());
    }
    let blanks: Vec<usize> = above
        .iter()
        .enumerate()
        .filter(|(_, row)| row.trim().is_empty())
        .map(|(at, _)| at)
        .collect();
    let measured = matches!(
        blanks.as_slice(),
        [first, last] if *first > question && *last + 1 == above.len()
    );
    let placed = if folderless {
        question == 1
    } else {
        question >= 2
    };
    (!placed || !measured)
        .then(|| "the rows are neither the spaced layout nor the compact one".to_owned())
}

/// A settings block's body, read from either captured layout.
struct SettingsBody<'a> {
    /// The access paragraph is the home-folder one.
    home: bool,
    /// The permission and hooks warnings, when any is drawn.
    group: Option<&'a [&'a str]>,
    /// The settings source row's rows.
    loads: &'a [&'a str],
}

/// The body as the spaced layout draws it: a blank row between paragraphs.
fn spaced_body<'a>(
    paragraphs: &[&'a [&'a str]],
    trust: TrustSpec,
    warnings: TrustWarnings,
) -> Option<SettingsBody<'a>> {
    let [intro, access, between @ .., settings] = paragraphs else {
        return None;
    };
    let access = joined(access);
    let home = trust
        .home
        .is_some_and(|home| home.at == 1 && access == home.access);
    if joined(intro) != *trust.paragraphs.first()? || (access != *trust.paragraphs.get(1)? && !home)
    {
        return None;
    }
    let (guide, loads) = settings.split_last()?;
    if guide.trim() != *trust.paragraphs.last()?
        || !warnings.loads.contains(&joined(loads).as_str())
    {
        return None;
    }
    let group = match between {
        [] => None,
        [group] => Some(*group),
        _ => return None,
    };
    Some(SettingsBody { home, group, loads })
}

/// The body as the compact layout draws it: the same paragraphs in one run.
/// The home access text starts with the plain one, so it is tried first. The
/// source row is the rows that end at the guide row; it opens with the words
/// no other measured text opens with, so one split at most fits.
fn compact_body<'a>(
    rows: &'a [&'a str],
    trust: TrustSpec,
    warnings: TrustWarnings,
) -> Option<SettingsBody<'a>> {
    let rows = after(rows, trust.paragraphs.first()?)?;
    let home = trust
        .home
        .filter(|home| home.at == 1)
        .and_then(|home| after(rows, home.access));
    let rest = match home {
        Some(rest) => rest,
        None => after(rows, trust.paragraphs.get(1)?)?,
    };
    let (guide, rest) = rest.split_last()?;
    if guide.trim() != *trust.paragraphs.last()? {
        return None;
    }
    let split =
        (0..rest.len()).find(|&split| warnings.loads.contains(&joined(&rest[split..]).as_str()))?;
    let (group, loads) = rest.split_at(split);
    Some(SettingsBody {
        home: home.is_some(),
        group: (!group.is_empty()).then_some(group),
        loads,
    })
}

/// Whether the warning rows of a compact block are drawn as captured: the
/// permission line, the list, the notice and the hooks warning each on their
/// own rows, the count in plain digits. [`permission_warnings`] reads the same
/// rows joined, so it alone cannot see where one starts.
fn compact_group(rows: &[&str], warnings: TrustWarnings) -> bool {
    let hooks = |rows: &[&str]| joined(rows) == warnings.hooks;
    let head = |rows: &[&str]| {
        let text = joined(rows);
        let digits = text
            .strip_prefix(warnings.permissions)
            .and_then(|rest| rest.split_once(' '))
            .and_then(|(digits, _)| digits.parse::<u32>().ok());
        digits.is_some_and(|count| {
            let suffix = if count == 1 { "" } else { "s" };
            text == format!(
                "{}{count} tool permission{suffix} {}",
                warnings.permissions, warnings.permission_file
            )
        })
    };
    hooks(rows)
        || (1..rows.len()).filter(|&at| head(&rows[..at])).any(|at| {
            (at + 1..rows.len())
                .filter_map(|list| after(&rows[list..], warnings.permission_notice))
                .any(|rest| rest.is_empty() || hooks(rest))
        })
}

#[allow(
    clippy::too_many_lines,
    reason = "one top-to-bottom match of the measured block, rule to hint; a split hides the row order"
)]
fn trust_warnings(
    window: &[&str],
    adapter: &ToolAdapter,
    question: &str,
    warnings: TrustWarnings,
) -> Option<SettingsRead> {
    let prompt = adapter.prompt?;
    let trust = prompt.trust?;
    let question = window
        .iter()
        .rposition(|row| row.trim_start().starts_with(question))?;
    let title = window[..question]
        .iter()
        .rposition(|row| row.trim() == trust.heading)?;
    let start = title.checked_sub(1)?;
    if !rule_covers(window[start], &window[title..], observed_columns)
        || has_composer(&window[start..], adapter.input)
    {
        return None;
    }
    let mut folder = window[title + 1..question]
        .split(|row| row.trim().is_empty())
        .filter(|run| !run.is_empty());
    // No row at all between the heading and the question: the block lost its
    // folder row in a redraw. It is read below, in its measured combination only.
    let folder_run: &[&str] = match folder.next() {
        None => &[],
        Some(run) if run.first()?.trim_start().starts_with('/') && folder.next().is_none() => run,
        Some(_) => return None,
    };
    let folderless = folder_run.is_empty();

    // The untitled history above the modal does not take part in the match.
    let body = &window[question..window.len() - 1];
    let paragraphs: Vec<_> = body
        .split(|row| row.trim().is_empty())
        .filter(|rows| !rows.is_empty())
        .collect();
    let (options, paragraphs) = paragraphs.split_last()?;
    let (body, compact) = match paragraphs {
        [whole] if trust.compact => (compact_body(whole, trust, warnings)?, true),
        _ => (spaced_body(paragraphs, trust, warnings)?, false),
    };
    let home = body.home;
    let selected = trust_choices(options, trust.options, prompt.selected)?;
    let settings = joined(body.loads);

    let mut report = Vec::new();
    let warned = match body.group {
        None => Warned {
            plain: true,
            permissions: false,
            hooks: false,
        },
        Some(group) => permission_warnings(&joined(group), warnings, &mut report)?,
    };
    // A block with no folder row proves nothing about the folder: it is read only
    // as the compact block of a combination measured to lose its row. Any other
    // is the legacy reader's, which names the missing row.
    if folderless
        && !(compact
            && shape(warned, home, warnings, &settings)
                .is_some_and(|known| known.folder_row == FolderRow::MayBeLost))
    {
        return None;
    }
    // The answer is matched on the RAW joined rows, never on the report text
    // above: every paragraph but the permission list is a measured constant
    // already, and the list must be plain drawn text with one notice after it.
    let yes = trust
        .options
        .iter()
        .position(|option| *option == trust.yes)?;
    let width = window[start].trim_end().chars().count();
    let drawn = match folder_run {
        [] => Some(String::new()),
        [row] => Some(row.trim().to_owned()),
        rows => trust
            .wrap
            .and_then(|short| wrapped_folder(rows, width.checked_sub(short)?)),
    };
    let wrapped = (folder_run.len() > 1).then(|| differs(trust.measured, SPLIT_FOLDER));
    let layout = || {
        // A wrapped folder makes the block taller by its further rows, no folder
        // row makes it one shorter, and a narrow frame wraps more, in the
        // measured combination only.
        let narrow = shape(warned, home, warnings, &settings)
            .and_then(|known| known.narrow.iter().find(|(at, _)| *at == width))
            .map_or(0, |(_, more)| *more);
        if window.len() - start > prompt.window + narrow + folder_run.len() - 1 {
            return Some("the compact block is taller than the measured ones".to_owned());
        }
        if !body
            .group
            .is_none_or(|group| compact_group(group, warnings))
        {
            return Some("the warnings do not start on their own rows".to_owned());
        }
        compact_frame(
            &window[title..],
            question - title,
            trust,
            prompt.selected,
            folderless,
        )
    };
    let (sighting, differs) = match (
        drawn,
        refusal(warned, home, warnings, &settings).or_else(|| compact.then(layout).flatten()),
    ) {
        (Some(folder), None) => (
            Some(TrustSighting {
                folder,
                wrapped,
                toward_yes: toward(yes, selected),
                variant: if home {
                    TrustVariant::HomeSettings
                } else {
                    TrustVariant::Settings
                },
                block: body
                    .group
                    .into_iter()
                    .chain([body.loads])
                    .map(joined)
                    .collect::<Vec<_>>()
                    .join("\n"),
            }),
            None,
        ),
        (folder, why) => {
            let why = why.filter(|_| folder.is_some());
            let why = why.as_deref().unwrap_or(SPLIT_FOLDER);
            (None, Some(differs(trust.measured, why)))
        }
    };
    report.push(settings);
    Some(SettingsRead {
        report,
        sighting,
        differs,
    })
}

pub(super) const NARROW_FOLDER: &str = "the pane is too narrow for the folder path, widen it";
const PROJECT_SCOPE: &str = "a yes would trust the whole project ";

pub(crate) fn project_scope(project: &str) -> String {
    format!("{PROJECT_SCOPE}{project}")
}

/// At 39 to 41 columns the note moves the Codex heading one row above
/// the usual window. Only that layout can borrow the extra row.
pub(super) fn prompt_window<'a>(
    buf: &'a str,
    spec: &crate::tool::PromptSpec,
) -> Option<Vec<&'a str>> {
    let Some(crate::tool::FolderAt::Codex { note, window }) = spec.trust.map(|s| s.folder) else {
        return bottom_window(buf, spec.window);
    };
    let mut rows = bottom_window(buf, spec.window)?;
    if rows.len() == spec.window
        && let [worker, gap, rest @ ..] = rows.as_slice()
        && worker.starts_with("  /")
        && gap.trim().is_empty()
        && after(rest, note).is_some()
    {
        rows = bottom_window(buf, window)?;
    }
    // The watchdog's -J capture preserves the padding on both folder
    // rows and even on otherwise empty rows. The screen read strips it.
    if rows.iter().any(|row| {
        let line = row.trim();
        !line.is_empty() && note.starts_with(line)
    }) {
        for row in &mut rows {
            *row = row.trim_end_matches(' ');
        }
    }
    Some(rows)
}

/// Two absolute paths on separate rows. The question grants access to
/// the project. The worker's path identifies the seat that may answer.
pub(super) struct Repository<'a> {
    worker: &'a str,
    project: &'a str,
    start: usize,
    body: usize,
}

impl Repository<'_> {
    /// Keep the exact layout across the arrow. Only the selection may move.
    pub(super) fn sighting(
        &self,
        window: &[&str],
        hint: usize,
        spec: TrustSpec,
        glyph: char,
    ) -> Result<TrustSighting, String> {
        let changed = "the repository question changed";
        let [paragraph @ .., "", first, second, "", keys] =
            window.get(self.body..).ok_or(changed)?
        else {
            return Err(changed.to_owned());
        };
        let [expected] = spec.paragraphs else {
            return Err(changed.to_owned());
        };
        if hint + 1 != window.len()
            || ![self.worker, self.project]
                .iter()
                .all(|path| path.starts_with('/') && drawn_text(path))
            || joined(paragraph) != *expected
        {
            return Err(changed.to_owned());
        }
        check_trust_hint(keys, spec.hints)?;
        let selected = trust_choices(&[first, second], spec.options, glyph).ok_or(changed)?;
        let yes = spec
            .options
            .iter()
            .position(|&s| s == spec.yes)
            .ok_or(changed)?;
        let layout = window[self.start..self.body + paragraph.len()].join("\n");
        let choices = [first, second]
            .map(|row| row.replacen(glyph, " ", 1))
            .join("\n");
        Ok(TrustSighting {
            folder: self.worker.to_owned(),
            wrapped: None,
            toward_yes: toward(yes, selected),
            variant: TrustVariant::Repository,
            block: format!("{}\n{layout}\n{choices}\n{keys}", self.project),
        })
    }
}

/// A wrapped path can push the heading out of the window. Even then the
/// note identifies the reason to widen the pane. Never join path rows.
pub(super) fn codex_paths<'a>(
    above: &[&'a str],
    heading: &str,
    note: &str,
) -> Result<Option<Repository<'a>>, String> {
    let [rows @ .., ""] = above else {
        return Ok(None);
    };
    let Some(at) = rows.iter().rposition(|row| row.is_empty()) else {
        return Ok(None);
    };
    let Some(paths) = after(&rows[at + 1..], note) else {
        return Ok(None);
    };
    let ([before @ .., title, worker], [project]) = (&rows[..at], paths) else {
        return Err(NARROW_FOLDER.to_owned());
    };
    if title.trim() != heading {
        if worker.starts_with("  /") && before.ends_with(&[""]) {
            return Err(format!("expected the heading \"{heading}\""));
        }
        return Err(NARROW_FOLDER.to_owned());
    }
    Ok(Some(Repository {
        worker: worker.strip_prefix("  ").ok_or("no worker folder")?,
        project: project.strip_prefix("  ").ok_or("no project folder")?,
        start: before.len(),
        body: above.len(),
    }))
}

/// Claude draws a gutter on every path row when the label and the
/// worker's folder do not fit together. A subfolder has no second path.
pub(super) fn claude_paths<'a>(
    window: &[&'a str],
    question: usize,
    heading: &str,
    opened_from: &str,
) -> Result<Repository<'a>, String> {
    let changed = "the repository folders are not drawn as measured";
    let start = question.checked_sub(1).ok_or(changed)?;
    let [rule, title, "", rest @ ..] = &window[start..] else {
        return Err(changed.to_owned());
    };
    if title.trim() != heading || !rule_covers(rule, &window[question..], observed_columns) {
        return Err(changed.to_owned());
    }
    let end = rest.iter().position(|row| row.is_empty()).ok_or(changed)?;
    let paths = &rest[..end];
    let (project, worker) = match paths {
        [project] if project.starts_with(" /") && drawn_text(project) => {
            return Err(project_scope(project.trim()));
        }
        [project, from] if !project.starts_with(" │ ") => (
            project.strip_prefix(' ').ok_or(changed)?,
            from.strip_prefix(' ')
                .and_then(|row| row.strip_prefix(opened_from))
                .and_then(|row| row.strip_prefix(' '))
                .ok_or(changed)?,
        ),
        [project, from, worker] if from.strip_prefix(" │ ") == Some(opened_from) => (
            project.strip_prefix(" │ ").ok_or(changed)?,
            worker.strip_prefix(" │ ").ok_or(changed)?,
        ),
        [first, ..] if first.starts_with(" │ ") => return Err(NARROW_FOLDER.to_owned()),
        _ => return Err(changed.to_owned()),
    };
    Ok(Repository {
        worker,
        project,
        start,
        body: question + 3 + end,
    })
}

/// Codex cuts two cells before the edge or drops a space before a word
/// that would not fit. Both drawings can hide a space. Explain the wrap
/// without ever joining rows for an answer.
pub(super) fn narrow_folder(window: &[&str], question: usize, heading: &str) -> bool {
    let above = &window[..question];
    let Some(title) = above.iter().rposition(|row| row.trim() == heading) else {
        return false;
    };
    let rows = &above[title + 1..];
    let Some(last) = rows.iter().rposition(|row| !row.trim().is_empty()) else {
        return false;
    };
    let rows = &rows[..=last];
    if rows.len() < 2 || !rows[0].starts_with("  /") {
        return false;
    }
    let edge = window
        .iter()
        .map(|row| observed_columns(row))
        .max()
        .unwrap_or(0);
    let limit = edge.saturating_sub(2);
    rows.iter().all(|row| {
        row.starts_with("  ")
            && !row.starts_with("   ")
            && row.bytes().all(|c| c == b' ' || c.is_ascii_graphic())
    }) && rows.windows(2).all(|pair| {
        let next = pair[1].trim_start().split(' ').next().unwrap_or_default();
        pair[0].len() + 1 + next.len() > limit
    })
}

/// The loud reason a trust block that is not measured is named with: the
/// measured version, then `why` clipped to the notice. Both trust readers
/// build it here, beside the menu-text cutter's other named caller.
pub(super) fn differs(measured: &str, why: &str) -> String {
    if why == NARROW_FOLDER {
        return why.to_owned();
    }
    let why = crate::event_text::clip_head(why, NOTICE_CELLS);
    if why.starts_with(PROJECT_SCOPE) {
        return why;
    }
    format!("dialog differs from the measured one ({measured}): {why}")
}

/// The characters [`quotes`] keeps on each side of the first difference. Two
/// windows and the words around them stay inside [`NOTICE_CELLS`], so the clip
/// in [`differs`] cuts neither.
const QUOTE_SIDE: usize = 26;

/// The cells a reason needs beside its two quotes: its own words and, once in
/// each quote, an escaped character.
const QUOTE_WORDS: usize = 48;

/// `drawn` and `want`, whole when both fit the notice, else each cut to a
/// window around their first differing character, `…` marking every cut. Two
/// long texts that part late would otherwise quote the same head twice. Only
/// printable ASCII is quoted: that one character is escaped, so a look-alike
/// or an invisible one shows, and any other is a `?`, so no hostile neighbour
/// reaches a terminal.
fn quotes(drawn: &str, want: &str) -> (String, String) {
    let at = common(drawn, want);
    let whole = drawn.chars().count() + want.chars().count() + QUOTE_WORDS <= NOTICE_CELLS;
    let side = if whole { NOTICE_CELLS } else { QUOTE_SIDE };
    let window = |text: &str| {
        let count = text.chars().count();
        let from = at.saturating_sub(side);
        let to = count.min(at + side);
        let mut shown = String::new();
        if from > 0 {
            shown.push('…');
        }
        for (place, ch) in text.chars().enumerate().take(to).skip(from) {
            if ch == ' ' || ch.is_ascii_graphic() {
                shown.push(ch);
            } else if place == at {
                shown.extend(ch.escape_unicode());
            } else {
                shown.push('?');
            }
        }
        if to < count {
            shown.push('…');
        }
        shown
    };
    (window(drawn), window(want))
}

/// How many leading characters `one` and `other` share.
fn common(one: &str, other: &str) -> usize {
    one.chars()
        .zip(other.chars())
        .take_while(|(one, other)| one == other)
        .count()
}

/// Why the compact run `drawn` is none of `variants`: the first difference
/// from the one it follows furthest, or, when its words are a variant's, that
/// the paragraphs do not start on their own rows.
pub(super) fn compact_difference(drawn: &str, variants: &[&[String]]) -> String {
    let mut closest = String::new();
    for variant in variants.iter().map(|paragraphs| paragraphs.join(" ")) {
        if closest.is_empty() || common(drawn, &variant) > common(drawn, &closest) {
            closest = variant;
        }
    }
    if drawn == closest {
        return "the paragraphs do not start on their own rows".to_owned();
    }
    first_difference(&[drawn.to_owned()], &[closest], true)
}

/// The first paragraph where `drawn` and `want` part, in words. `windowed`
/// quotes around the first differing character, else each text's head.
pub(super) fn first_difference(drawn: &[String], want: &[String], windowed: bool) -> String {
    let quote = |text: &str| crate::event_text::clip_head(text, 100);
    let at = drawn
        .iter()
        .zip(want)
        .position(|(drawn, want)| drawn != want);
    match (at, drawn.len().cmp(&want.len())) {
        (Some(at), _) => {
            let (drawn, want) = if windowed {
                quotes(&drawn[at], &want[at])
            } else {
                (quote(&drawn[at]), quote(&want[at]))
            };
            format!("paragraph {} reads \"{drawn}\", not \"{want}\"", at + 1)
        }
        (None, std::cmp::Ordering::Greater) => {
            format!("unmeasured paragraph \"{}\"", quote(&drawn[want.len()]))
        }
        (None, _) => format!(
            "paragraph {} \"{}\" is missing",
            drawn.len() + 1,
            quote(&want[drawn.len()])
        ),
    }
}

fn observed_columns(row: &str) -> usize {
    // A plain tmux read omits escapes. When given raw text, do not count the
    // payload of an escape from a displayed permission as terminal columns.
    if row.contains('\u{1b}') {
        crate::event_text::sanitize_menu_text(row).len()
    } else {
        row.chars().count()
    }
}

/// The arrow from the `selected` option onto option `yes`.
fn toward(yes: usize, selected: usize) -> Option<crate::tmux::Key> {
    match yes.cmp(&selected) {
        std::cmp::Ordering::Equal => None,
        std::cmp::Ordering::Greater => Some(crate::tmux::Key::Down),
        std::cmp::Ordering::Less => Some(crate::tmux::Key::Up),
    }
}

/// The index of the ONE selected row when `rows` are exactly `choices`.
fn trust_choices(rows: &[&str], choices: &[&str], marker: char) -> Option<usize> {
    let mut selected = Vec::new();
    let same = rows
        .iter()
        .enumerate()
        .map(|(at, row)| {
            let row = row.trim();
            let choice = row.strip_prefix(marker);
            if choice.is_some() {
                selected.push(at);
            }
            choice.unwrap_or(row).trim_start()
        })
        .eq(choices.iter().copied());
    match selected.as_slice() {
        [at] if same => Some(*at),
        _ => None,
    }
}

/// Report the permission and hooks warnings of `group`; `None` when it is
/// not the measured grammar. The flag says whether the repository-echoed
/// permission list is plain drawn text, the one condition under which the
/// block may be answered: no control, invisible or bidi-format character,
/// and the vendor notice exactly once after it.
fn permission_warnings(
    group: &str,
    spec: TrustWarnings,
    report: &mut Vec<String>,
) -> Option<Warned> {
    let mut warned = Warned {
        plain: true,
        permissions: false,
        hooks: false,
    };
    let remaining = if let Some(permissions) = group.strip_prefix(spec.permissions) {
        let (count, permissions) = permissions.split_once(" tool permission")?;
        let count = count.parse::<u32>().ok()?;
        let suffix = if count == 1 { "" } else { "s" };
        let permissions = permissions.strip_prefix(suffix)?.strip_prefix(' ')?;
        let permissions = permissions.strip_prefix(spec.permission_file)?;
        // The list before this sentence can echo repository commands. Report
        // the vendor's warning and count without copying any list entry.
        let (list, remaining) = permissions.rsplit_once(spec.permission_notice)?;
        warned.permissions = true;
        warned.plain = drawn_text(list)
            && !list.contains(spec.permission_notice)
            && measured_list(list.trim(), count);
        let line = format!(
            "{}{count} tool permission{suffix} {} {}",
            spec.permissions, spec.permission_file, spec.permission_notice
        );
        report.push(crate::event_text::clip_head(&line, NOTICE_CELLS));
        remaining.trim()
    } else {
        group
    };
    if !remaining.is_empty() {
        if remaining != spec.hooks {
            return None;
        }
        report.push(spec.hooks.to_owned());
        warned.hooks = true;
    }
    Some(warned)
}

/// Which warnings a settings block draws, and whether its permission list is
/// the measured one (`plain`; true when there is none).
#[derive(Clone, Copy)]
struct Warned {
    plain: bool,
    permissions: bool,
    hooks: bool,
}

/// The measured combination a block is, if it is one.
fn shape(
    warned: Warned,
    home: bool,
    warnings: TrustWarnings,
    settings: &str,
) -> Option<&'static SettingsShape> {
    warnings.answers.iter().find(|known| {
        known.home == home
            && known.permissions == warned.permissions
            && known.hooks == warned.hooks
            && known.loads == settings
    })
}

/// Why `auto_trust` does not answer a measured settings block, if it does
/// not: a permission list outside the measured grammar, a source row that
/// loads more than `.claude/settings.json`, or rows never captured together.
fn refusal(warned: Warned, home: bool, warnings: TrustWarnings, settings: &str) -> Option<String> {
    if !warnings.answers.iter().any(|known| known.loads == settings) {
        Some(format!(
            "\"{}\" loads more than .claude/settings.json",
            crate::event_text::clip_head(settings, 100)
        ))
    } else if !warned.plain {
        Some("the permission list is not the measured list".to_owned())
    } else if shape(warned, home, warnings, settings).is_none() {
        Some("these warning and source rows were never measured together".to_owned())
    } else {
        None
    }
}

/// Why a settings block whose folder rows join to no path is named.
const SPLIT_FOLDER: &str = "the folder rows are not one wrapped path";

/// A path wrapped over `rows` at `cut` cells, joined. claude 2.1.330 and
/// 2.1.332 cut the folder two cells short of the frame, behind a one-cell
/// indent (`tests/fixtures/claude-trust/README.md`): every row but the last
/// holds exactly `cut` cells of printable ASCII without a space and the last
/// at most that, so one byte is one cell; any other rows are no wrap. The join
/// is no proof of the folder, because claude drops a space at a wrap point:
/// see [`TrustSighting::wrapped`].
pub(super) fn wrapped_folder(rows: &[&str], cut: usize) -> Option<String> {
    let fragments = rows
        .iter()
        .map(|row| {
            let text = row.trim_end_matches(' ').strip_prefix(' ')?;
            (!text.is_empty() && text.bytes().all(|byte| byte.is_ascii_graphic())).then_some(text)
        })
        .collect::<Option<Vec<_>>>()?;
    let (last, full) = fragments.split_last()?;
    let measured = !full.is_empty() && full.iter().all(|row| row.len() == cut) && last.len() <= cut;
    let folder = fragments.concat();
    (measured && folder.starts_with('/')).then_some(folder)
}

/// Whether `list` is the permission list claude 2.1.330 draws in full for
/// `count` entries: one entry alone, or entries joined by ", " with "and "
/// before the last (captured with one and six entries; the count is a field).
/// An entry is a tool name (ASCII letter, then letters, digits, `_` or `-`)
/// with an optional parenthesised rule, parentheses balanced. The elided
/// "and <k> more" form was captured only beside an `.mcp.json` source, so it
/// is not answered (lead ruling 2026-11-24, fail closed); nor is anything
/// else, a row added between the entries or after them included.
fn measured_list(list: &str, count: u32) -> bool {
    let mut rest = list;
    let mut entries = 0_u32;
    loop {
        let final_entry = match rest.strip_prefix("and ") {
            Some(tail) if entries > 0 => {
                rest = tail;
                true
            }
            _ => false,
        };
        let Some(after) = permission_entry(rest) else {
            return false;
        };
        entries += 1;
        if after.is_empty() {
            return (final_entry || entries == 1) && entries == count;
        }
        match after.strip_prefix(", ") {
            Some(next) if !final_entry => rest = next,
            _ => return false,
        }
    }
}

/// The text after one permission entry at the start of `text`.
fn permission_entry(text: &str) -> Option<&str> {
    let name = text
        .find(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_' || ch == '-'))
        .unwrap_or(text.len());
    if name == 0 || !text.starts_with(|ch: char| ch.is_ascii_alphabetic()) {
        return None;
    }
    let rest = &text[name..];
    let Some(rule) = rest.strip_prefix('(') else {
        return Some(rest);
    };
    let mut depth = 1_usize;
    for (at, ch) in rule.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(&rule[at + 1..]);
                }
            }
            _ => {}
        }
    }
    None
}

/// Text a terminal draws as-is: no control character, and no zero-width,
/// bidi-format or replacement character that hides or reorders what it shows.
fn drawn_text(text: &str) -> bool {
    !text.chars().any(|ch| {
        ch.is_control()
            || matches!(
                ch,
                '\u{00ad}'
                    | '\u{200b}'..='\u{200f}'
                    | '\u{202a}'..='\u{202e}'
                    | '\u{2060}'..='\u{206f}'
                    | '\u{feff}'
                    | '\u{fffd}'
            )
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn startup_history_lookup_accepts_the_same_footer_spacing_as_the_detector() {
        let adapter = crate::tool::ToolKind::Claude.adapter();
        let spaced = " Enter to confirm   ·   Esc to cancel  \n\n";
        assert!(super::needs_history(spaced, adapter));
        assert!(!super::needs_history(
            "Enter to confirm your choice",
            adapter
        ));
    }

    #[test]
    fn startup_login_has_exactly_one_selected_choice() {
        let frame =
            include_str!("../../../tests/fixtures/dialogseat/codex-0.171.0-login-120x40.txt");
        let unselected = frame.replace("> 1. Sign in", "  1. Sign in");
        let extra = frame.replace("  2. Sign in", "> 2. Sign in");
        assert_ne!(frame, unselected);
        assert_ne!(frame, extra);
        assert!(crate::watchdog::human_prompt_class(frame, "codex").is_some());
        for incomplete in [unselected, extra] {
            assert_eq!(
                crate::watchdog::human_prompt_class(&incomplete, "codex"),
                None
            );
        }
    }
}
